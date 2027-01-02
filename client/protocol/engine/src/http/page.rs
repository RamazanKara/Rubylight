//! A paired, bounded request on the visible PC page. The facade installs its transport only
//! when the app actually opens one. Pairing, launch, probes, upgrades and bulk transfers stay
//! on their own paths. Keep the existing HTTPS request intact until the transport accepts it.

pub mod file;

use super::{
    Client, Error,
    transport::{Body, Cancel, Host, Request, Response},
};
use std::sync::OnceLock;

/// An IO failure after dispatch, distinct from a failure to reach the PC. An outbox
/// must never submit that change again under a fresh operation number.
#[derive(Debug)]
struct OutcomeUnknown;

impl std::fmt::Display for OutcomeUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The PC did not confirm whether it made the change.")
    }
}

impl std::error::Error for OutcomeUnknown {}

pub fn unknown_outcome() -> Error {
    Error::Io(std::io::Error::other(OutcomeUnknown))
}

pub fn may_have_changed(error: &Error) -> bool {
    matches!(error, Error::Io(e) if e.get_ref().is_some_and(|e| e.is::<OutcomeUnknown>()))
}

/// The complete pairing and destination. Concurrent pool borrowers can share a page only
/// when both certificates and the screen match.
#[derive(PartialEq, Eq)]
pub struct Peer {
    pub host: Host,
    pub base: u16,
    pub https: u16,
    pub pin: Vec<u8>,
    pub device: Vec<u8>,
    pub second: bool,
    unique_id: String,
}

impl Peer {
    /// A native refresh carries the same identity and second-screen parameters as a poll.
    pub fn get_target(&self, path: &str) -> String {
        super::target(path, None, &self.unique_id, self.second, "")
    }
}

pub struct Call<'a> {
    pub peer: Peer,
    pub method: &'a str,
    pub request: &'a Request<'a>,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<Body<'a>>,
    pub cancel: &'a Cancel,
}

pub trait Transport: Sync {
    fn status(&self, peer: &Peer) -> Option<super::ServerInfo>;

    /// None authorizes HTTPS. An accepted operation with a missing reply must return Some(Err).
    fn send(&self, call: Call<'_>) -> Option<Result<Response, Error>>;
}

pub static TRANSPORT: OnceLock<&'static dyn Transport> = OnceLock::new();

impl<P> Client<P> {
    pub fn page_peer(&self) -> Option<Peer> {
        let state = self.state.lock().unwrap();
        Some(Peer {
            host: self.host.clone(),
            base: self.http_port,
            https: state.https_port,
            pin: state.server_certificate.clone()?,
            device: self.identity()?.certificate_der().to_vec(),
            second: self.second_screen,
            unique_id: self.unique_id.clone(),
        })
    }

    pub(super) fn page_request(
        &self,
        method: &str,
        request: &Request<'_>,
        headers: &[(&str, &str)],
        body: Option<Body<'_>>,
    ) -> Option<Result<Response, Error>> {
        let path = request.target.split('?').next().unwrap_or_default();
        let clipboard = path == "actions/clipboard"
            && ((method == "GET"
                && request
                    .target
                    .split_once('?')
                    .is_none_or(|(_, query)| query.split('&').next() != Some("type=text")))
                || body.is_some_and(|b| {
                    b.bytes.len() > rubylight_protocol::clipboard_sync::MAX_PAYLOAD_BYTES
                }));
        let folder_entries = method == "GET"
            && path
                .strip_prefix("api/native/v1/folders/")
                .and_then(|rest| rest.strip_suffix("/entries"))
                .is_some_and(|id| !id.is_empty() && !id.contains('/'));
        if (clipboard
            || path.starts_with("api/native/v1/hub/covers/")
            || path.starts_with("api/v1/file-transfer/chunk/")
            || (method == "GET" && path == "api/native/v1/files")
            || folder_entries)
            && let Some(result) = self.bulk_buffered(request, method, headers, body, &self.cancel)
        {
            return Some(result);
        }
        let transport = TRANSPORT.get()?;
        request.tls.as_ref()?;
        let peer = self.page_peer()?;
        if peer.https != request.port {
            return None;
        }
        transport.send(Call {
            peer,
            method,
            request,
            headers,
            body,
            cancel: &self.cancel,
        })
    }

    pub(super) fn paired_send(
        &self,
        request: &Request<'_>,
        body: Option<Body<'_>>,
    ) -> Result<Response, Error> {
        let method = if body.is_some() { "POST" } else { "GET" };
        self.paired_request(method, request, &[], body)
    }

    pub(super) fn paired_request(
        &self,
        method: &str,
        request: &Request<'_>,
        headers: &[(&str, &str)],
        body: Option<Body<'_>>,
    ) -> Result<Response, Error> {
        self.page_request(method, request, headers, body)
            .unwrap_or_else(|| {
                super::transport::send_request(method, request, &self.cancel, headers, body)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HostClient, transport::Timeouts};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingBulk(Arc<AtomicUsize>);

    impl file::Transport for CountingBulk {
        fn send(&self, _call: file::Call<'_, '_>) -> Result<Response, Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Response {
                status: 200,
                reason: "OK".into(),
                content_type: None,
                headers: vec![],
                body: vec![],
            })
        }
    }

    #[test]
    fn clipboard_text_get_stays_on_request_while_image_uses_bulk() {
        let identity = Arc::new(crate::http::identity::tests::fixture());
        let cert = identity.certificate_der().to_vec();
        let client = HostClient::new("127.0.0.1", 47989, identity).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.server_certificate = Some(cert);
            state.https_port = 47984;
        }
        let peer = Arc::new(client.page_peer().unwrap());
        let bulk_calls = Arc::new(AtomicUsize::new(0));
        let _guard = file::register(peer, false, Arc::new(CountingBulk(bulk_calls.clone())));
        let tls = client.tls().unwrap();
        let make = |target: &'static str| Request {
            host: &client.host,
            port: 47984,
            target,
            tls: Some(tls.clone()),
            timeouts: Timeouts {
                connect: std::time::Duration::from_secs(1),
                read: Some(std::time::Duration::from_secs(1)),
            },
            body_limit: 1024,
        };

        // GET /actions/clipboard?type=text stays off the bulk transport (goes to REQUEST).
        let text_get = make("actions/clipboard?type=text&uniqueid=abc");
        let _ = client.page_request("GET", &text_get, &[], None);
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 0);

        // GET /actions/clipboard?type=image uses the bulk transport.
        let image_get = make("actions/clipboard?type=image&uniqueid=abc");
        assert!(client.page_request("GET", &image_get, &[], None).is_some());
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 1);

        // Small POST /actions/clipboard stays off bulk; oversized POST uses bulk.
        let small = Body {
            content_type: "text/plain",
            bytes: b"hello",
        };
        let _ = client.page_request("POST", &text_get, &[], Some(small));
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 1);

        let large_bytes = vec![b'a'; rubylight_protocol::clipboard_sync::MAX_PAYLOAD_BYTES + 1];
        let large = Body {
            content_type: "text/plain",
            bytes: &large_bytes,
        };
        assert!(
            client
                .page_request("POST", &text_get, &[], Some(large))
                .is_some()
        );
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 2);

        // Unbounded directory listings go over bulk FILE; bounded DVR/folder routes stay on REQUEST.
        let files_list = make("api/native/v1/files?uniqueid=abc");
        assert!(client.page_request("GET", &files_list, &[], None).is_some());
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 3);

        let folder_entries = make("api/native/v1/folders/docs/entries?path=a%2Fb&uniqueid=abc");
        assert!(
            client
                .page_request("GET", &folder_entries, &[], None)
                .is_some()
        );
        assert_eq!(bulk_calls.load(Ordering::Relaxed), 4);

        for (verb, target) in [
            ("GET", "api/native/v1/folders?uniqueid=abc"),
            ("GET", "api/native/v1/dvr?uniqueid=abc"),
            ("GET", "api/native/v1/dvr/clips?limit=50&uniqueid=abc"),
            ("POST", "api/native/v1/dvr/clip?uniqueid=abc"),
            ("POST", "api/native/v1/dvr/record?uniqueid=abc"),
            ("DELETE", "api/native/v1/dvr/clips/clip-1?uniqueid=abc"),
        ] {
            let req = make(target);
            let _ = client.page_request(verb, &req, &[], None);
            assert_eq!(
                bulk_calls.load(Ordering::Relaxed),
                4,
                "{verb} {target} must not use bulk FILE"
            );
        }
    }
}
