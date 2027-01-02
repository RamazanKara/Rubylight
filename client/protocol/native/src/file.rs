//! One streaming ROUTE per FILE. Only a successful producer sends FIN. Dropping
//! an unfinished producer must reset it, including on panic or task cancellation.
pub mod pace;
use crate::{
    Connection, Stream,
    wire::{
        hello::{BulkHello, HostHello},
        route::{FileAnswer, RouteRequest},
        stream::{self, AnswerHead, FileHead, RequestHead, close, method},
    },
};
use std::{io, time::Duration};

/// Per paired device, across all of its connections to this listener.
pub const FILES: usize = 4;
pub const IDLE: Duration = Duration::from_secs(60);
pub const STALL: Duration = Duration::from_secs(18);
pub const CHUNK: usize = 64 << 10;
pub const CREDIT: u64 = 4 * CHUNK as u64;

/// Only the paired body handlers. Encoded path separators, empty path
/// components, and arbitrary GETs or changes cannot enter through FILE.
pub fn supported(verb: &str, target: &str) -> bool {
    let path = target.split('?').next().unwrap_or_default();
    let path = path.strip_prefix('/').unwrap_or(path);
    let id = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
    };
    let components: Vec<_> = path.split('/').collect();
    match (verb, components.as_slice()) {
        ("POST", ["api", "native", "v1", "stream", "timing", "transfer"])
        | (
            "GET",
            ["appasset"]
            | ["api", "native", "v1", "files"]
            | ["api", "native", "v1", "files", "content"],
        )
        | ("POST", ["api", "native", "v1", "files"] | ["api", "v1", "clipboard", "blob"])
        | ("POST", ["actions", "clipboard"]) => true,
        ("GET", ["actions", "clipboard"]) => crate::routes::lookup(verb, target).is_none(),
        ("GET", ["api", "native", "v1", "folders", key, "entries"])
        | ("GET" | "PUT", ["api", "native", "v1", "folders", key, "content"])
        | ("GET", ["api", "native", "v1", "dvr", "clips", key, "content"])
        | ("GET", ["api", "native", "v1", "hub", "covers", key])
        | ("GET", ["api", "v1", "clipboard", "blob", key])
        | ("POST", ["api", "v1", "file-transfer", "chunk", key]) => id(key),
        ("GET", ["api", "v1", "file-transfer", offer, index]) => id(offer) && id(index),
        _ => false,
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Connection {
    /// Separate label from the media exporter. The host checks both the
    /// parent's live mapping and the exact proven peer certificate.
    pub fn bulk_hello(&self) -> io::Result<BulkHello> {
        let mut first = [0; 32];
        self.0
            .export_keying_material(&mut first, b"EXPORTER-Rubylight-Bulk-v1", crate::wire::ALPN)
            .map_err(|_| invalid())?;
        Ok(BulkHello {
            first,
            receive_kib: 0,
        })
    }

    pub async fn bind_bulk(&self, parent: &Self, run: [u8; 16]) -> io::Result<Stream> {
        self.bind_bulk_sized(parent, run, 0).await
    }
    pub async fn bind_bulk_sized(
        &self,
        parent: &Self,
        run: [u8; 16],
        receive_kib: u32,
    ) -> io::Result<Stream> {
        if self.peer_certificate()? != parent.peer_certificate()? || parent.close_reason().is_some()
        {
            return Err(invalid());
        }
        let mut stream = self.open(stream::URGENT).await?;
        let mut bytes = vec![];
        BulkHello {
            receive_kib,
            ..parent.bulk_hello()?
        }
        .encode_into(&mut bytes);
        stream.write_record(&bytes).await?;
        HostHello::decode(stream.read_record(&mut bytes).await?)
            .filter(|reply| {
                reply.version == crate::wire::VERSION && reply.run == run && run != [0; 16]
            })
            .ok_or_else(invalid)?;
        self.paired();
        Ok(stream)
    }

    pub async fn file(&self, route: &RouteRequest) -> io::Result<File> {
        let file = self.open_file().await?;
        file.start(route).await
    }
    /// Opening a stream sends only its type. It is safe to retry this
    /// part on an expired child, before committing any request bytes.
    pub async fn open_file(&self) -> io::Result<File> {
        File::new(self.open(stream::FILE).await?)
    }
}

impl File {
    pub async fn start(mut self, route: &RouteRequest) -> io::Result<Self> {
        let json = route.encode_file().map_err(|_| invalid())?;
        let file = &mut self;
        let head = RequestHead {
            method: method::ROUTE,
            json: json.len() as u32,
            ..Default::default()
        };
        file.write(&head.encode()).await?;
        file.write(json.as_bytes()).await?;
        if route.bytes == 0 {
            file.finish()?;
        }
        Ok(self)
    }
}

pub enum Response {
    Credit(FileHead),
    Answer(u16, FileAnswer),
}

pub struct File {
    inner: Stream,
    finished: bool,
}

impl Drop for File {
    fn drop(&mut self) {
        if !self.finished {
            self.inner.reset(close::CANCELLED);
        }
    }
}

impl File {
    pub fn new(mut inner: Stream) -> io::Result<Self> {
        if inner.kind() != stream::FILE {
            inner.reset(close::NOT_ALLOWED);
            return Err(invalid());
        }
        Ok(Self {
            inner,
            finished: false,
        })
    }

    pub fn reset(&mut self, code: u32) {
        self.finished = true;
        self.inner.reset(code);
    }

    pub fn cancelled(&self) -> impl Future<Output = ()> + Send + use<> {
        self.inner.cancelled()
    }
    pub fn delivery(&self) -> impl Future<Output = bool> + Send + use<> {
        self.inner.delivery()
    }

    pub async fn request(&mut self) -> io::Result<RouteRequest> {
        let mut raw = [0; stream::REQUEST_HEAD_BYTES];
        self.inner.read(&mut raw).await?;
        let head = RequestHead::decode_file(&raw)
            .filter(|h| h.flags == 0 && h.method == method::ROUTE && h.operation == 0)
            .ok_or_else(invalid)?;
        let json = self.inner.bytes(head.json as usize).await?;
        let route = RouteRequest::decode_file(&json).map_err(|_| invalid())?;
        if !supported(&route.verb, &route.target)
            || (route.verb == "GET" && route.bytes != 0)
            || (route.target.trim_start_matches('/').split('?').next()
                == Some("api/native/v1/stream/timing/transfer")
                && route.bytes > 16384)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if route.bytes == 0 {
            self.eof().await?;
        }
        Ok(route)
    }

    pub async fn credit(&mut self, offset: u64, bytes: u64) -> io::Result<()> {
        self.credit_with(offset, bytes, pace::Pressure::Idle).await
    }
    pub async fn credit_with(
        &mut self,
        offset: u64,
        bytes: u64,
        pressure: pace::Pressure,
    ) -> io::Result<()> {
        let mut data = [0; stream::ANSWER_HEAD_BYTES + stream::FILE_HEAD_BYTES];
        data[..stream::ANSWER_HEAD_BYTES].copy_from_slice(
            &AnswerHead {
                status: 100,
                flags: 0,
                json: 0,
            }
            .encode(),
        );
        data[stream::ANSWER_HEAD_BYTES..].copy_from_slice(
            &FileHead {
                transfer: pressure as u64,
                offset,
                bytes,
            }
            .encode(),
        );
        self.write(&data).await
    }

    pub async fn answer(&mut self, status: u16, answer: &FileAnswer) -> io::Result<()> {
        let json = answer.encode().ok_or_else(invalid)?;
        let head = AnswerHead {
            status,
            flags: 0,
            json: json.len() as u32,
        };
        self.write(&head.encode()).await?;
        self.write(json.as_bytes()).await
    }

    pub async fn response(&mut self) -> io::Result<Response> {
        let mut raw = [0; stream::ANSWER_HEAD_BYTES];
        self.inner.read(&mut raw).await?;
        let head = AnswerHead::decode(&raw, method::ROUTE)
            .filter(|h| h.flags == 0)
            .ok_or_else(invalid)?;
        if head.status == 100 && head.json == 0 {
            let mut raw = [0; stream::FILE_HEAD_BYTES];
            self.inner.read(&mut raw).await?;
            let credit = FileHead::decode(&raw)
                .filter(|h| {
                    h.transfer <= pace::Pressure::Busy as u64 && (1..=CREDIT).contains(&h.bytes)
                })
                .ok_or_else(invalid)?;
            return Ok(Response::Credit(credit));
        }
        if head.status < 200 {
            return Err(invalid());
        }
        let json = self.inner.bytes(head.json as usize).await?;
        Ok(Response::Answer(
            head.status,
            FileAnswer::decode(&json).ok_or_else(invalid)?,
        ))
    }

    pub async fn read(&mut self, data: &mut [u8]) -> io::Result<Option<usize>> {
        self.inner.recv.read(data).await.map_err(Into::into)
    }

    pub async fn eof(&mut self) -> io::Result<()> {
        if self.read(&mut [0]).await?.is_some() {
            return Err(invalid());
        }
        Ok(())
    }

    pub async fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.inner.send.write_all(data).await.map_err(Into::into)
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.inner.send.finish().map_err(io::Error::other)?;
        self.finished = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_is_not_a_second_control_channel() {
        for target in [
            "/launch",
            "/api/native/v1/session/end",
            "/api/native/v1/folders/%2f/content",
            "/api/native/v1/folders/%2f/entries",
            "/api/native/v1/dvr",
            "/api/native/v1/folders",
            "/api/v1/clipboard/blob/../x",
            "//appasset",
        ] {
            for verb in ["GET", "POST", "PUT", "DELETE"] {
                assert!(!supported(verb, target), "{verb} {target}");
            }
        }
        assert!(supported(
            "PUT",
            "/api/native/v1/folders/d/content?path=a%2Fb"
        ));
        assert!(supported("GET", "/api/native/v1/files"));
        assert!(supported(
            "GET",
            "/api/native/v1/folders/d/entries?path=a%2Fb"
        ));
        assert!(!supported("DELETE", "/api/native/v1/files"));
        assert!(!supported("POST", "/api/native/v1/folders/d/entries"));
    }

    #[tokio::test]
    async fn file_credit_and_early_drop_are_not_a_clean_fin() {
        let (server, client) = crate::tests::pair(false);
        let (host, peer) = crate::tests::connect(&server, &client).await;
        assert_eq!(host.bulk_hello().unwrap(), peer.bulk_hello().unwrap());
        let route = RouteRequest {
            verb: "POST".into(),
            target: "/api/native/v1/files".into(),
            bytes: 1 << 31,
            ..Default::default()
        };
        let mut send = peer.file(&route).await.unwrap();
        let mut recv = File::new(host.accept().await.unwrap()).unwrap();
        assert_eq!(recv.request().await.unwrap(), route);
        recv.credit(0, CHUNK as u64).await.unwrap();
        assert!(
            matches!(send.response().await.unwrap(),Response::Credit(h) if h.bytes==CHUNK as u64)
        );
        send.write(&[1]).await.unwrap();
        assert_eq!(recv.read(&mut [0]).await.unwrap(), Some(1));
        drop(send);
        assert!(recv.eof().await.is_err());
    }
}
