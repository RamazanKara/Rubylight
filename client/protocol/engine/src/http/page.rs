//! A paired, bounded request on the visible PC page. The facade installs its transport only
//! when the app actually opens one. Pairing, launch, probes, upgrades and bulk transfers stay
//! on their own paths. Keep the existing HTTPS request intact until the transport accepts it.

use super::{
    Client, Error,
    transport::{Body, Cancel, Host, Request, Response},
};
use std::sync::OnceLock;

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
        let transport = TRANSPORT.get()?;
        // Never lose a precondition or custom header on the way to a handler.
        if !headers.is_empty() || request.tls.is_none() {
            return None;
        }
        let peer = self.page_peer()?;
        if peer.https != request.port {
            return None;
        }
        transport.send(Call {
            peer,
            method,
            request,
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
