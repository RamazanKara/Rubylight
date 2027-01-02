//! Keep the old socket pair and publication lock through the check.
//! Only PATH replies arriving on the two proposed sockets can complete it.
use super::*;
use rubylight_wire::native_media::Candidate;
use tokio::{net::UdpSocket as AsyncUdp, sync::mpsc as async_queue};

pub(super) const SIZE: usize = datagram::MIN_DATAGRAM + datagram::PATH_BYTES;

struct Check {
    request: Path,
    id: Candidate,
    challenge: Option<u64>,
    moved: bool,
}

fn transient_error(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    if matches!(
        error.kind(),
        WouldBlock
            | Interrupted
            | TimedOut
            | ConnectionRefused
            | ConnectionReset
            | ConnectionAborted
            | NetworkUnreachable
            | HostUnreachable
            | NetworkDown
            | AddrNotAvailable
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        error.raw_os_error(),
        Some(10049 | 10050 | 10051 | 10052 | 10054 | 10064 | 10065)
    ) {
        return true;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if matches!(error.raw_os_error(), Some(102 | 112)) {
        return true;
    }
    #[cfg(target_vendor = "apple")]
    if matches!(error.raw_os_error(), Some(52 | 64)) {
        return true;
    }
    false
}

impl Check {
    fn issue(
        seal: &Sealer,
        remote: SocketAddr,
        class: Class,
        token: [u8; 16],
        pair: bool,
    ) -> io::Result<Self> {
        let id = if pair {
            seal.first_of_pair(remote)
        } else {
            seal.candidate(remote)
        }
        .map_err(|_| io::ErrorKind::NotConnected)?;
        Ok(Self {
            request: Path {
                step: Step::Probe,
                class,
                token,
            },
            id,
            challenge: None,
            moved: false,
        })
    }

    fn new(seal: &Sealer, remote: SocketAddr, class: Class, token: [u8; 16]) -> io::Result<Self> {
        Self::issue(seal, remote, class, token, false)
    }

    fn first_of_pair(
        seal: &Sealer,
        remote: SocketAddr,
        class: Class,
        token: [u8; 16],
    ) -> io::Result<Self> {
        Self::issue(seal, remote, class, token, true)
    }

    fn send(&self, udp: &UdpSocket, seal: &Sealer) -> io::Result<()> {
        if self.moved {
            return Ok(());
        }
        let mut bytes = packet(self.request);
        let mut batch = seal
            .claim_for(&self.id, 1)
            .map_err(|_| io::ErrorKind::NotConnected)?;
        batch
            .seal(&mut bytes)
            .map_err(|_| io::ErrorKind::NotConnected)?;
        match udp.send_to(&bytes, batch.destination()) {
            Ok(_) => Ok(()),
            Err(error) if transient_error(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn reply(&mut self, data: &mut [u8], sockets: &Sockets) -> bool {
        let Some((id, path)) = sockets.receive.lock().unwrap().path(data) else {
            return false;
        };
        self.accept(id, path)
    }

    fn accept(&mut self, id: u64, path: Path) -> bool {
        if path.class != self.request.class || self.moved {
            return false;
        }
        match path.step {
            Step::Challenge if self.challenge.is_none() => {
                self.challenge = Some(id);
                self.request.step = Step::Confirm;
                self.request.token = path.token;
                true
            }
            Step::Moved if self.challenge == Some(id) && self.request.token == path.token => {
                self.moved = true;
                false
            }
            _ => false,
        }
    }
}

pub(super) fn packet(path: Path) -> [u8; SIZE] {
    let mut bytes = [0; SIZE];
    let body = HEADER_BYTES + datagram::PART_HEAD_BYTES;
    bytes[HEADER_BYTES..body].copy_from_slice(
        &PartHead {
            kind: kind::PATH,
            ..Default::default()
        }
        .encode(),
    );
    bytes[body..body + datagram::PATH_BYTES].copy_from_slice(&path.encode());
    bytes
}

impl Sockets {
    pub(in crate::play) fn local(&self) -> SocketAddr {
        self.seal
            .lock()
            .unwrap()
            .1
            .local_addr()
            .expect("bound Play socket")
    }

    pub(in crate::play) fn restore(
        &self,
        endpoint: &Endpoint,
        connection: Option<&Connection>,
        host: SocketAddr,
    ) -> io::Result<()> {
        if let Some(fallback) = self.fallback.lock().unwrap().take() {
            fallback.stop();
        }
        if self.on_old.load(Ordering::Acquire) {
            return Ok(());
        }
        if !self.cids.lock().unwrap().take(connection, 1) {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let socket = self.seal.lock().unwrap().1.try_clone()?;
        rubylight_native::rebind(
            endpoint,
            socket,
            Arc::new(Rest {
                host,
                ring: self.sound_wake.clone(),
                checking: None,
            }),
        )?;
        self.on_old.store(true, Ordering::Release);
        Ok(())
    }

    pub(in crate::play) async fn migrate(
        &self,
        endpoint: &Endpoint,
        connection: Option<&Connection>,
        remote: SocketAddr,
        local: SocketAddr,
    ) -> io::Result<()> {
        if self.spare_cids(connection) == 0 {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let bind = |bytes, qos| {
            net::bind_udp_sized(
                net::with_port(local, 0),
                bytes,
                qos,
                self.location,
                true,
                |_| {},
            )
        };
        let (rest, pictures) = loop {
            let attempt = (|| -> io::Result<_> {
                let (rest, _) = bind(256 << 10, Qos::Audio)?;
                rest.set_nonblocking(true)?;
                let pictures = if self.split {
                    let (video, buffer) = bind(4 << 20, Qos::Video)?;
                    video.set_nonblocking(true)?;
                    Some((AsyncUdp::from_std(video.try_clone()?)?, video, buffer))
                } else {
                    None
                };
                Ok((rest, pictures))
            })();
            match attempt {
                Ok(bound) => break bound,
                Err(error) if transient_error(&error) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => return Err(error),
            }
        };
        let (next, mut answers) = async_queue::channel(8);
        let hook = Arc::new(Rest {
            host: remote,
            ring: self.sound_wake.clone(),
            checking: Some(next),
        });
        let began = now_us();
        let rebind = |min_required: u64| -> io::Result<()> {
            if !self.cids.lock().unwrap().take(connection, min_required) {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            if !self.on_old.load(Ordering::Acquire) {
                let old_socket = self.seal.lock().unwrap().1.try_clone()?;
                let old_hook = Arc::new(Rest {
                    host: remote,
                    ring: self.sound_wake.clone(),
                    checking: None,
                });
                let fallback = rubylight_native::rebind_keeping(
                    endpoint,
                    rest.try_clone()?,
                    hook.clone(),
                    old_socket,
                    old_hook,
                )?;
                if let Some(previous) = self.fallback.lock().unwrap().replace(fallback) {
                    previous.stop();
                }
            } else {
                rubylight_native::rebind(endpoint, rest.try_clone()?, hook.clone())?;
            }
            self.on_old.store(false, Ordering::Release);
            Ok(())
        };
        rebind(1)?;
        let token = crypto::random();
        let (mut video, mut control) = {
            let pair = self.seal.lock().unwrap();
            let video = pictures
                .as_ref()
                .map(|_| Check::first_of_pair(&pair.0, remote, Class::Pictures, token))
                .transpose()?;
            (video, Check::new(&pair.0, remote, Class::Rest, token)?)
        };
        // A confirm can beat Quinn's first packet on a fast LAN. Retry
        // promptly, then keep the two sockets below the 32 replies per
        // second limit while noticing a returning line within 100 ms.
        let mut retry = tokio::time::Instant::now();
        let mut delay = Duration::from_millis(25);
        let mut buf = [0; FIRST_DATAGRAM];
        while !control.moved || video.as_ref().is_some_and(|p| !p.moved) {
            tokio::select! {
                _=tokio::time::sleep_until(retry)=> {
                    retry=tokio::time::Instant::now()+delay;
                    delay=(delay*2).min(Duration::from_millis(100));
                    let pair = self.seal.lock().unwrap();
                    control.send(&rest,&pair.0)?;
                    if let (Some(check),Some((_,socket,_)))=(&video,&pictures) {
                        check.send(socket,&pair.0)?;
                    }
                }
                Some(mut d)=answers.recv()=>{
                    if control.reply(&mut d.bytes[..d.size],self) {
                        // Only the first authenticated Rest challenge can
                        // reach here. If Quinn's original PING went down
                        // with the line, prompt it once on this same socket
                        // instead of waiting for the backed-off PTO.
                        if self.route.silent.load(Ordering::Acquire)
                            && d.at.saturating_sub(began) >= 500_000
                            && self.route.last_ack.load(Ordering::Acquire) < began
                        {
                            // Keep at least one spare CID in reserve; if spares
                            // are low, skip the optional prompt rather than risking
                            // DCID reuse on a later hop or restore.
                            let _ = rebind(2);
                            retry = retry.min(tokio::time::Instant::now() + Duration::from_millis(25));
                        }
                        control.send(&rest,&self.seal.lock().unwrap().0)?;
                    }
                }
                got = async { pictures.as_ref().unwrap().0.recv_from(&mut buf).await }, if video.as_ref().is_some_and(|p| !p.moved) => {
                    let (n, from) = match got {
                        Ok(pair) => pair,
                        Err(error) if transient_error(&error) => {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    if from != remote {
                        continue;
                    }
                    let check = video.as_mut().unwrap();
                    if n == SIZE && check.reply(&mut buf[..n], self) {
                        check.send(&pictures.as_ref().unwrap().1, &self.seal.lock().unwrap().0)?;
                    }
                }
            }
        }
        let pictures = match pictures {
            Some((reader, socket, buffer)) => {
                drop(reader);
                socket.connect(remote)?;
                Some((socket, buffer))
            }
            None => None,
        };
        let mut pair = self.seal.lock().unwrap();
        pair.0
            .commit_pair(control.id, video.as_ref().map(|v| &v.id))
            .map_err(|_| io::ErrorKind::NotConnected)?;
        pair.1 = rest;
        if let Some(fallback) = self.fallback.lock().unwrap().take() {
            fallback.stop();
        }
        self.on_old.store(true, Ordering::Release);
        self.receive.lock().unwrap().reset_path();
        if let Some((socket, buffer)) = pictures {
            self.files
                .moved(&socket, buffer.map_or(0, |b| b.granted_kib()));
            self.picture_wake.set(socket);
        }
        drop(pair);
        self.route.move_files(local, self.location);
        Ok(())
    }
}

#[test]
fn forged_moved_never_publishes_a_socket() {
    let host = SocketAddr::from(([127, 0, 0, 1], 90));
    let connection = |role| {
        native_media::connection(Zeroizing::new([12; 32]), MediaSuite::Aes128Gcm, role, host)
    };
    let (client, opener) = connection(StreamRole::Client);
    let (sender, _) = connection(StreamRole::Host);
    let mut receiver = Receiver::new(opener);
    let mut check = Check::new(&client, host, Class::Rest, [0; 16]).unwrap();
    let mut reply = Path {
        step: Step::Challenge,
        class: Class::Rest,
        token: [55; 16],
    };
    assert!(check.accept(0, reply));
    reply.step = Step::Moved;
    let mut valid = packet(reply);
    sender.seal(&mut valid).unwrap();
    let mut forged = valid;
    forged[SIZE - 1] ^= 1;
    assert!(receiver.path(&mut forged).is_none());
    check.accept(1, reply);
    check.accept(
        0,
        Path {
            token: [42; 16],
            ..reply
        },
    );
    check.accept(
        0,
        Path {
            class: Class::Pictures,
            ..reply
        },
    );
    assert!(!check.moved);
    let (id, moved) = receiver.path(&mut valid).unwrap();
    check.accept(id, moved);
    assert!(check.moved);
}

#[tokio::test]
async fn review_m1_transient_udp_error_retries_within_window() {
    let closed = UdpSocket::bind("127.0.0.1:0").unwrap();
    let remote = closed.local_addr().unwrap();
    drop(closed);

    let (client_seal, client_open) = native_media::connection(
        Zeroizing::new([33; 32]),
        MediaSuite::Aes128Gcm,
        StreamRole::Client,
        remote,
    );
    let (host_seal, mut host_open) = native_media::connection(
        Zeroizing::new([33; 32]),
        MediaSuite::Aes128Gcm,
        StreamRole::Host,
        SocketAddr::from(([127, 0, 0, 1], 1)),
    );
    let init_pic = client_seal.candidate(remote).unwrap();
    let mut dummy = [0u8; SIZE];
    client_seal
        .claim_for(&init_pic, 1)
        .unwrap()
        .seal(&mut dummy)
        .unwrap();
    host_open.open(&mut dummy).unwrap();
    client_seal.commit_pictures(&init_pic).unwrap();

    let old_rest = UdpSocket::bind("127.0.0.1:0").unwrap();
    old_rest.set_nonblocking(true).unwrap();
    let old_pic = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (ring, rest_rx) = mpsc::sync_channel(128);
    let endpoint = rubylight_native::endpoint(
        old_rest.try_clone().unwrap(),
        None,
        Arc::new(Rest {
            host: remote,
            checking: None,
            ring: ring.clone(),
        }),
    )
    .unwrap();
    let picture_wake = net::NextSocket::default();
    picture_wake.prepare(&old_pic).unwrap();
    let sockets = Sockets {
        inputs: None,
        voice: Default::default(),
        motors: Default::default(),
        pictures: Mutex::new(Some(old_pic)),
        files: Arc::new(crate::file::Pictures::new(None, 0).unwrap()),
        route: Arc::new(super::roam::Route::default()),
        location: StreamLocation::Local,
        split: true,
        buffer: None,
        rest: Mutex::new(rest_rx),
        picture_wake,
        sound_wake: ring,
        receive: Mutex::new(Receiver::new(client_open)),
        seal: Mutex::new((client_seal, old_rest)),
        fallback: Mutex::new(None),
        on_old: AtomicBool::new(true),
        cids: Mutex::new(CidBudget::default()),
    };

    let responder = tokio::spawn(async move {
        // Leave the port closed long enough for initial Probe(s) to trigger ICMP
        // Port Unreachable (ConnectionRefused / WSAECONNRESET).
        tokio::time::sleep(Duration::from_millis(150)).await;
        let udp = AsyncUdp::bind(remote).await.unwrap();
        let mut buf = [0u8; FIRST_DATAGRAM];
        let mut cands: std::collections::HashMap<SocketAddr, (Candidate, [u8; 16])> =
            Default::default();
        let mut moved = 0u8;
        while moved < 2 {
            let (n, from) = udp.recv_from(&mut buf).await.unwrap();
            let Ok(opened) = host_open.open(&mut buf[..n]) else {
                continue;
            };
            let Some((_, Part::Path(path))) = Part::decode(opened.part, datagram::Side::Client)
            else {
                continue;
            };
            let (cand, challenge) = cands.entry(from).or_insert_with(|| {
                let c = host_seal.candidate(from).unwrap();
                (c, [if path.class == Class::Pictures { 7 } else { 8 }; 16])
            });
            let step = match path.step {
                Step::Probe => Step::Challenge,
                Step::Confirm if path.token == *challenge => {
                    moved += 1;
                    Step::Moved
                }
                _ => continue,
            };
            let mut reply = packet(Path {
                step,
                class: path.class,
                token: *challenge,
            });
            host_seal
                .claim_for(cand, 1)
                .unwrap()
                .seal(&mut reply)
                .unwrap();
            udp.send_to(&reply, from).await.unwrap();
        }
    });

    let result = tokio::time::timeout(
        Duration::from_secs(3),
        sockets.migrate(
            &endpoint,
            None,
            remote,
            SocketAddr::from(([127, 0, 0, 1], 0)),
        ),
    )
    .await
    .unwrap();
    responder.abort();
    assert!(result.is_ok(), "transient ICMP aborted migrate: {result:?}");
    for kind in [
        io::ErrorKind::WouldBlock,
        io::ErrorKind::Interrupted,
        io::ErrorKind::ConnectionRefused,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::NetworkUnreachable,
        io::ErrorKind::HostUnreachable,
    ] {
        assert!(transient_error(&kind.into()), "{kind:?}");
    }
    #[cfg(windows)]
    {
        assert!(transient_error(&io::Error::from_raw_os_error(10052)));
        assert!(transient_error(&io::Error::from_raw_os_error(10054)));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        assert!(transient_error(&io::Error::from_raw_os_error(102)));
        assert!(transient_error(&io::Error::from_raw_os_error(112)));
    }
    assert!(!transient_error(&io::ErrorKind::PermissionDenied.into()));
}

#[tokio::test]
async fn review_l1_rapid_rebinds_never_reuse_quic_dcid() {
    use nightjar_engine::http::identity::tests::{fixture, fixture_host};
    use std::sync::atomic::AtomicBool;

    type SeenDcids = Arc<Mutex<Vec<(SocketAddr, Vec<u8>)>>>;
    let drop_replies = Arc::new(AtomicBool::new(false));
    let seen_dcids: SeenDcids = Default::default();

    let (server, _pc) = crate::tests::pair();
    let server_addr = server.local_addr().unwrap();

    let relay = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
    let relay_addr = relay.local_addr().unwrap();
    let relay = Arc::new(relay);
    let upstream = Arc::new(AsyncUdp::bind("127.0.0.1:0").await.unwrap());
    upstream.connect(server_addr).await.unwrap();
    let last_client: Arc<Mutex<Option<SocketAddr>>> = Default::default();

    let fwd = tokio::spawn({
        let relay = relay.clone();
        let upstream = upstream.clone();
        let seen = seen_dcids.clone();
        let drop_replies = drop_replies.clone();
        let last_client = last_client.clone();
        async move {
            let mut buf = [0u8; 2048];
            loop {
                let (n, from) = relay.recv_from(&mut buf).await.unwrap();
                *last_client.lock().unwrap() = Some(from);
                if drop_replies.load(Ordering::Acquire) && n >= 9 && (buf[0] & 0x80) == 0 {
                    // 1-RTT QUIC short header: byte 0 flags, bytes 1..9 are 8-byte DCID.
                    seen.lock().unwrap().push((from, buf[1..9].to_vec()));
                }
                let _ = upstream.send(&buf[..n]).await;
            }
        }
    });
    let rev = tokio::spawn({
        let relay = relay.clone();
        let upstream = upstream.clone();
        let drop_replies = drop_replies.clone();
        let last_client = last_client.clone();
        async move {
            let mut buf = [0u8; 2048];
            loop {
                let n = upstream.recv(&mut buf).await.unwrap();
                if drop_replies.load(Ordering::Acquire) {
                    continue;
                }
                let client = *last_client.lock().unwrap();
                if let Some(client) = client {
                    let _ = relay.send_to(&buf[..n], client).await;
                }
            }
        }
    });

    let old_rest = UdpSocket::bind("127.0.0.1:0").unwrap();
    old_rest.set_nonblocking(true).unwrap();
    let (ring, rest_rx) = mpsc::sync_channel(64);
    let ep = rubylight_native::endpoint(
        old_rest.try_clone().unwrap(),
        None,
        Arc::new(Rest {
            host: relay_addr,
            checking: None,
            ring: ring.clone(),
        }),
    )
    .unwrap();
    let cfg = rubylight_native::client_config(
        crate::identity(&fixture()),
        Some(fixture_host().certificate_der()),
        false,
    )
    .unwrap();
    let connecting = ep.connect_with(cfg, relay_addr, "127.0.0.1").unwrap();
    let (client_conn, _server_conn) = tokio::join!(connecting, async {
        server.accept().await.unwrap().await.unwrap()
    });
    let client_conn = Connection::new(client_conn.unwrap()).unwrap();
    // Wait until the server's initial 4 NEW_CONNECTION_ID frames arrive.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while client_conn.new_connection_ids() < 4 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(client_conn.new_connection_ids() >= 4);

    let (sealer, opener) = native_media::connection(
        Zeroizing::new([44; 32]),
        MediaSuite::Aes128Gcm,
        StreamRole::Client,
        relay_addr,
    );
    let sockets = Sockets {
        inputs: None,
        voice: Default::default(),
        motors: Default::default(),
        pictures: Mutex::new(None),
        files: Arc::new(crate::file::Pictures::new(None, 0).unwrap()),
        route: Arc::new(super::roam::Route::default()),
        location: StreamLocation::Local,
        split: false,
        buffer: None,
        rest: Mutex::new(rest_rx),
        picture_wake: net::NextSocket::default(),
        sound_wake: ring,
        receive: Mutex::new(Receiver::new(opener)),
        seal: Mutex::new((sealer, old_rest)),
        fallback: Mutex::new(None),
        on_old: AtomicBool::new(true),
        cids: Mutex::new(CidBudget::new(client_conn.new_connection_ids())),
    };

    // Cut server -> client replies so no NEW_CONNECTION_ID can replenish spares.
    drop_replies.store(true, Ordering::Release);
    let mut exhausted = 0usize;
    for _ in 0..6 {
        let res = tokio::time::timeout(
            Duration::from_millis(40),
            sockets.migrate(
                &ep,
                Some(&client_conn),
                relay_addr,
                SocketAddr::from(([127, 0, 0, 1], 0)),
            ),
        )
        .await;
        if let Ok(Err(err)) = res
            && err.kind() == io::ErrorKind::ResourceBusy
        {
            exhausted += 1;
        }
    }
    // At least the 5th and 6th attempts must refuse to rebind once spares hit 0.
    assert!(
        exhausted >= 2,
        "expected CID budget exhaustion on attempts 5..6, got {exhausted}"
    );
    // Restore must also refuse to rebind while spares == 0.
    assert_eq!(
        sockets
            .restore(&ep, Some(&client_conn), relay_addr)
            .unwrap_err()
            .kind(),
        io::ErrorKind::ResourceBusy
    );

    let captured = seen_dcids.lock().unwrap().clone();
    fwd.abort();
    rev.abort();
    let mut by_dcid: std::collections::HashMap<Vec<u8>, SocketAddr> = Default::default();
    for (addr, dcid) in captured {
        if let Some(prev) = by_dcid.insert(dcid.clone(), addr) {
            assert_eq!(
                prev, addr,
                "QUIC DCID {dcid:02x?} reused across addresses {prev} and {addr}"
            );
        }
    }
    assert!(
        by_dcid.len() >= 4,
        "expected 4 distinct QUIC DCIDs across initial 4 spares, saw {}",
        by_dcid.len()
    );
}
