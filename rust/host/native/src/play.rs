//! Only the configured Play socket can advertise a port. A punched socket has its own policy.

use super::{Listener, listen_on};
use axum::Router;
use butterpollo_stream::{
    host_warnings::{NATIVE_PORT, native_port_taken},
    network,
    state::Shared,
    stream::Media,
    webrtc_bridge::MAX_GUESTS,
    workstation::services,
};
use std::{io, net::IpAddr, sync::Arc};

/// Reserve even the seats whose sockets open only when somebody joins.
fn reserved(h: &Shared, port: u16, work: Option<u16>) -> Option<&'static str> {
    let config = h.config.read().unwrap();
    if config.webrtc_server() {
        let media = config.webrtc_media_port();
        if port == network::WEBRTC_DISCOVERY_PORT {
            return Some("WebRTC discovery");
        }
        if port == media {
            return Some("WebRTC media");
        }
        if (1..=MAX_GUESTS).contains(&port.saturating_sub(media)) {
            return Some("WebRTC guest seat");
        }
    }
    if config.dsu_server_port() == Some(port) {
        return Some("Controller motion");
    }
    (work == Some(port)).then_some("Work")
}

pub fn start_play(
    h: &Shared,
    bind: IpAddr,
    base: u16,
    media: Option<Arc<Media>>,
    router: impl FnOnce() -> Router,
) -> Option<Listener> {
    let port = super::configured_port(h, base)?;
    let work = services::provisioning(h)
        .ok()
        .filter(|p| p.enabled)
        .map(|p| p.port);
    start_on(h, bind, port, work, media, router)
}

fn port_taken(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrInUse || cfg!(windows) && error.raw_os_error() == Some(10013)
}

fn start_on(
    h: &Shared,
    bind: IpAddr,
    port: u16,
    work: Option<u16>,
    media: Option<Arc<Media>>,
    router: impl FnOnce() -> Router,
) -> Option<Listener> {
    if let Some(service) = reserved(h, port, work) {
        h.warnings.set(
            NATIVE_PORT,
            format!(
                "Nightjar's own connection can't start. UDP port {port} is reserved for {service}."
            ),
        );
        return None;
    }
    let socket = match network::udp((bind, port).into()) {
        Ok(socket) => socket,
        Err(error) => {
            let message = if error.downcast_ref::<io::Error>().is_some_and(port_taken) {
                native_port_taken(port, &error.to_string())
            } else {
                format!("Nightjar's own connection could not listen on UDP port {port}: {error}.")
            };
            h.warnings.set(NATIVE_PORT, message);
            return None;
        }
    };
    listen_on(h.clone(), socket, Arc::new(()), router(), true, media)
        .inspect_err(|error| {
            h.warnings.set(
                NATIVE_PORT,
                format!("Nightjar's own connection can't start: {error:#}"),
            );
        })
        .ok()
}

/// Owned by the accept thread, including when it exits before the server drops its handle.
pub(super) struct Listening(Shared, u16);

impl Listening {
    pub(super) fn ready(h: Shared, port: u16) -> Self {
        h.warnings.clear(NATIVE_PORT);
        h.record_native_play_bind(port);
        Self(h, port)
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.withdraw_native_play_bind(self.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_stream::state::test_support::Fixture;
    use std::{net::Ipv4Addr, time::Duration};

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    fn warning(h: &Shared) -> Option<String> {
        h.warnings
            .snapshot()
            .into_iter()
            .find(|w| w.code == NATIVE_PORT)
            .map(|w| w.message)
    }

    async fn mapping_changed(h: &Shared) {
        tokio::time::timeout(Duration::from_secs(2), h.guest_net.mapping_changed())
            .await
            .expect("lease loop was not notified");
    }

    #[test]
    fn native_play_reserved_or_busy_port_gets_base_port_guidance() {
        assert!(port_taken(&io::Error::from(io::ErrorKind::AddrInUse)));
        assert_eq!(
            port_taken(&io::Error::from_raw_os_error(10013)),
            cfg!(windows)
        );
        assert!(!port_taken(&io::Error::from(
            io::ErrorKind::AddrNotAvailable
        )));
    }

    #[tokio::test]
    async fn native_play_old_listener_cannot_withdraw_a_replacement() {
        let f = Fixture::new();
        let old = Listening::ready(f.host.clone(), 47984);
        mapping_changed(&f.host).await;
        let new = Listening::ready(f.host.clone(), 48984);
        mapping_changed(&f.host).await;
        drop(old);
        assert_eq!(f.host.native_play_port(), Some(48984));
        drop(new);
        mapping_changed(&f.host).await;
        assert_eq!(f.host.native_play_port(), None);
    }

    #[tokio::test]
    async fn native_play_follows_the_socket_across_two_hosts_and_a_taken_port() {
        let a = Fixture::new();
        let b = Fixture::new();
        let first = start_on(&a.host, LOCAL, 0, None, None, Router::new).unwrap();
        let port = first.endpoint.local_addr().unwrap().port();
        assert_ne!(port, 0);
        assert_eq!(a.host.native_play_port(), Some(port));
        mapping_changed(&a.host).await;
        assert!(start_on(&b.host, LOCAL, port, None, None, Router::new).is_none());
        assert_eq!(b.host.native_play_port(), None);
        let message = warning(&b.host).unwrap();
        assert!(message.contains(&format!("UDP port {port}")));
        assert!(message.contains("Another program may be using the port"));
        let second = start_on(&b.host, LOCAL, 0, None, None, Router::new).unwrap();
        let other = second.endpoint.local_addr().unwrap().port();
        assert_ne!(port, other);
        assert_eq!(warning(&b.host), None);
        first.shutdown().await;
        mapping_changed(&a.host).await;
        assert_eq!(a.host.native_play_port(), None);
        assert_eq!(b.host.native_play_port(), Some(other));
        second.shutdown().await;
        assert_eq!(b.host.native_play_port(), None);
        assert_eq!(warning(&a.host), None);
    }

    async fn offers_play(f: &Fixture) -> bool {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use butterpollo_stream::{paired_https, tls};
        use tower::ServiceExt;
        let request = Request::get("/api/native/v1/capabilities")
            .extension(f.connection(true))
            .extension(tls::ConnectionEnd::default())
            .body(Body::empty())
            .unwrap();
        let reply = paired_https::router(f.host.clone(), butterpollo_web::native_api::router())
            .oneshot(request)
            .await
            .unwrap();
        assert!(reply.status().is_success());
        let body = to_bytes(reply.into_body(), 1 << 20).await.unwrap();
        let caps: serde_json::Value = serde_json::from_slice(&body).unwrap();
        caps["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "connection.native.v1")
    }

    #[tokio::test]
    async fn native_play_withdraws_when_accept_ends_before_handle_drop() {
        let f = Fixture::new();
        f.client(u32::MAX);
        assert!(!offers_play(&f).await);
        let listener = start_on(&f.host, LOCAL, 0, None, None, Router::new).unwrap();
        mapping_changed(&f.host).await;
        assert!(offers_play(&f).await);
        listener
            .endpoint
            .close(rubylight_native::wire::stream::close::DONE.into(), b"");
        mapping_changed(&f.host).await;
        assert_eq!(f.host.native_play_port(), None);
        assert!(!offers_play(&f).await);
        assert_eq!(warning(&f.host), None);
        drop(listener);
    }

    #[test]
    fn native_play_respects_other_services_before_binding_and_stays_silent_when_off() {
        let f = Fixture::new();
        let mut config = f.host.config.write().unwrap();
        for key in ["native_connection", "webrtc_server"] {
            config.values.insert(key.into(), "true".into());
        }
        drop(config);
        assert!(start_play(&f.host, LOCAL, 8005, None, || panic!("gate is off")).is_none());
        assert_eq!(warning(&f.host), None);
        for (port, name) in [
            (8000, "WebRTC discovery"),
            (8001, "WebRTC media"),
            (55421, "Work"),
        ]
        .into_iter()
        .chain((8002..=8005).map(|p| (p, "guest seat")))
        {
            assert!(
                start_on(&f.host, LOCAL, port, Some(55421), None, || panic!(
                    "reserved"
                ))
                .is_none()
            );
            let text = warning(&f.host).unwrap();
            assert!(
                text.contains(name) && text.contains(&port.to_string()),
                "{text}"
            );
            assert_eq!(f.host.native_play_port(), None);
        }
        assert_eq!(reserved(&f.host, 8006, None), None);
    }
}
