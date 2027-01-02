//! Route a paired transfer before touching the reader or staging file. The
//! worker keeps its borrowed I/O and callbacks. Only a live, matching pairing
//! can take the request, and there is no replay once it does.
use super::{Client, Error, Peer};
use crate::http::{
    transport::{self, Body, Cancel, Request, Response, Upload},
    wire::Head,
};
use std::{
    io::Write,
    sync::{Arc, Mutex, Weak},
};

pub type Check<'a> = dyn FnMut(&Response, Option<u64>) -> Result<(), Error> + 'a;
pub type Chunk<'a> = dyn FnMut(&[u8]) -> Result<(), Error> + 'a;
type ImageHead<'a> = dyn FnMut(u16, &[(String, String)]) -> Result<(), Error> + 'a;
pub struct Call<'a, 'source> {
    pub request: &'a Request<'a>,
    pub cancel: &'a Cancel,
    pub transfer: &'a Cancel,
    pub method: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub upload: Option<Upload<'source>>,
    pub check: &'a mut Check<'a>,
    /// None collects a bounded answer. Errors are always collected.
    pub chunk: Option<&'a mut Chunk<'a>>,
    pub progress: &'a mut dyn FnMut(u64, Option<u64>),
}

pub trait Transport: Send + Sync {
    fn send(&self, call: Call<'_, '_>) -> Result<Response, Error>;
}

struct Entry {
    peer: Arc<Peer>,
    play: bool,
    transport: Arc<dyn Transport>,
}
static LIVE: Mutex<Vec<Weak<Entry>>> = Mutex::new(Vec::new());

/// Held only by the page/stream owner. Prefer a playing connection for its
/// live bandwidth feedback even when the host page is also open.
pub fn register(peer: Arc<Peer>, play: bool, transport: Arc<dyn Transport>) -> impl Drop {
    struct Guard(Arc<Entry>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let owner = Arc::downgrade(&self.0);
            LIVE.lock().unwrap().retain(|e| !e.ptr_eq(&owner));
        }
    }
    let entry = Arc::new(Entry {
        peer,
        play,
        transport,
    });
    LIVE.lock().unwrap().push(Arc::downgrade(&entry));
    Guard(entry)
}

impl<P> Client<P> {
    fn connection(&self, request: &Request<'_>) -> Option<Arc<dyn Transport>> {
        request.tls.as_ref()?;
        let entries = LIVE.lock().unwrap();
        if entries.is_empty() {
            return None;
        }
        let peer = self.page_peer()?;
        if peer.https != request.port || peer.host != *request.host {
            return None;
        }
        Some(
            entries
                .iter()
                .filter_map(Weak::upgrade)
                .filter(|e| *e.peer == peer)
                .max_by_key(|e| e.play)?
                .transport
                .clone(),
        )
    }

    pub(in crate::http) fn bulk_buffered(
        &self,
        request: &Request<'_>,
        method: &str,
        headers: &[(&str, &str)],
        body: Option<Body<'_>>,
        transfer: &Cancel,
    ) -> Option<Result<Response, Error>> {
        let connection = self.connection(request)?;
        let mut reader = body.map_or(&[][..], |b| b.bytes);
        let upload = body.map(|b| Upload {
            length: b.bytes.len() as u64,
            reader: &mut reader,
            method: "POST",
            content_type: b.content_type,
        });
        Some(connection.send(Call {
            request,
            method,
            headers,
            cancel: &self.cancel,
            transfer,
            upload,
            check: &mut |_, _| Ok(()),
            chunk: None,
            progress: &mut |_, _| {},
        }))
    }

    pub(in crate::http) fn bulk_get(
        &self,
        request: &Request<'_>,
        transfer: &Cancel,
    ) -> Result<Response, Error> {
        self.bulk_buffered(request, "GET", &[], None, transfer)
            .unwrap_or_else(|| transport::get_while_moving(request, &self.cancel, transfer))
    }

    pub(in crate::http) fn bulk_upload(
        &self,
        request: &Request<'_>,
        upload: Upload<'_>,
        progress: &mut dyn FnMut(u64, u64),
        transfer: &Cancel,
    ) -> Result<Response, Error> {
        let Some(connection) = self.connection(request) else {
            return transport::upload(request, &self.cancel, upload, progress, transfer);
        };
        connection.send(Call {
            request,
            cancel: &self.cancel,
            method: upload.method,
            headers: &[],
            transfer,
            upload: Some(upload),
            check: &mut |_, _| Ok(()),
            chunk: None,
            progress: &mut |n, t| progress(n, t.unwrap_or_default()),
        })
    }

    pub(in crate::http) fn bulk_download(
        &self,
        request: &Request<'_>,
        listed: u64,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64, u64),
        transfer: &Cancel,
    ) -> Result<Response, Error> {
        let Some(connection) = self.connection(request) else {
            return transport::download(request, &self.cancel, sink, progress, transfer);
        };
        self.read_file(
            connection,
            request,
            sink,
            &mut |n, t| progress(n, t.unwrap_or(listed)),
            transfer,
            true,
        )
    }

    pub(in crate::http) fn bulk_optional(
        &self,
        request: &Request<'_>,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        transfer: &Cancel,
    ) -> Result<Response, Error> {
        let Some(connection) = self.connection(request) else {
            return transport::download_optional(request, &self.cancel, sink, progress, transfer);
        };
        self.read_file(connection, request, sink, progress, transfer, false)
    }

    fn read_file(
        &self,
        connection: Arc<dyn Transport>,
        request: &Request<'_>,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        transfer: &Cancel,
        listed: bool,
    ) -> Result<Response, Error> {
        let response = connection.send(Call {
            request,
            cancel: &self.cancel,
            method: "GET",
            headers: &[],
            transfer,
            upload: None,
            check: &mut |r, len| {
                if listed && (200..300).contains(&r.status) && len.is_none() {
                    return Err(Error::Malformed(
                        "a download without a Content-Length".into(),
                    ));
                }
                Ok(())
            },
            chunk: Some(&mut |bytes| Ok(sink.write_all(bytes)?)),
            progress,
        })?;
        if (200..300).contains(&response.status) {
            sink.flush()?;
        }
        Ok(response)
    }

    pub(in crate::http) fn bulk_range(
        &self,
        request: &Request<'_>,
        headers: &[(&str, &str)],
        transfer: &Cancel,
        mut check: impl FnMut(&Head, u64) -> Result<(), Error>,
        mut chunk: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<Response, Error> {
        let Some(connection) = self.connection(request) else {
            return transport::download_checked(
                request,
                &self.cancel,
                headers,
                transfer,
                &mut |_, _| {},
                check,
                chunk,
            );
        };
        connection.send(Call {
            request,
            cancel: &self.cancel,
            method: "GET",
            headers,
            transfer,
            upload: None,
            check: &mut |r, len| {
                if (200..300).contains(&r.status) {
                    check(
                        &Head {
                            status: r.status,
                            headers: r.headers.clone(),
                            reason: String::new(),
                        },
                        len.ok_or_else(|| Error::Malformed("a range without a length".into()))?,
                    )
                } else {
                    Ok(())
                }
            },
            chunk: Some(&mut chunk),
            progress: &mut |_, _| {},
        })
    }

    pub(in crate::http) fn bulk_image(
        &self,
        request: &Request<'_>,
        check: &mut ImageHead<'_>,
        chunk: &mut Chunk<'_>,
    ) -> Result<(), Error> {
        let Some(connection) = self.connection(request) else {
            return transport::probe_stream(
                request,
                &self.cancel,
                None,
                &mut |s, h, _| check(s, h),
                chunk,
            )
            .map(drop);
        };
        connection
            .send(Call {
                request,
                cancel: &self.cancel,
                method: "GET",
                headers: &[],
                transfer: &Cancel::default(),
                upload: None,
                check: &mut |r, _| check(r.status, &r.headers),
                chunk: Some(chunk),
                progress: &mut |_, _| {},
            })
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HostClient, transport::Timeouts};

    struct PreHeadTransport;

    impl Transport for PreHeadTransport {
        fn send(&self, call: Call<'_, '_>) -> Result<Response, Error> {
            // Waiting progress fires before Head arrives (total = None).
            (call.progress)(0, None);
            (call.progress)(50, Some(100));
            let response = Response {
                status: 200,
                reason: "OK".into(),
                content_type: None,
                headers: vec![],
                body: vec![],
            };
            (call.check)(&response, Some(100))?;
            if let Some(chunk) = call.chunk {
                chunk(&[1u8; 4])?;
            }
            Ok(response)
        }
    }

    #[test]
    fn bulk_download_preserves_listed_total_before_head() {
        let identity = Arc::new(crate::http::identity::tests::fixture());
        let cert = identity.certificate_der().to_vec();
        let client = HostClient::new("127.0.0.1", 47989, identity).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.server_certificate = Some(cert);
            state.https_port = 47984;
        }
        let peer = Arc::new(client.page_peer().unwrap());
        let _guard = register(peer, false, Arc::new(PreHeadTransport));
        let tls = client.tls().unwrap();
        let request = Request {
            host: &client.host,
            port: 47984,
            target: "api/native/v1/files/content?name=a.bin",
            tls: Some(tls),
            timeouts: Timeouts {
                connect: std::time::Duration::from_secs(1),
                read: Some(std::time::Duration::from_secs(1)),
            },
            body_limit: 1024,
        };
        let mut sink = Vec::new();
        let mut seen = Vec::new();
        let cancel = Cancel::default();
        let resp = client
            .bulk_download(
                &request,
                100,
                &mut sink,
                &mut |done, total| seen.push((done, total)),
                &cancel,
            )
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(seen, [(0, 100), (50, 100)]);
    }
}
