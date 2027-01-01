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
        if self.request.class == Class::Pictures {
            udp.send(&bytes)?;
        } else {
            udp.send_to(&bytes, batch.destination())?;
        }
        Ok(())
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

    pub(in crate::play) fn restore(&self, endpoint: &Endpoint, host: SocketAddr) -> io::Result<()> {
        let socket = self.seal.lock().unwrap().1.try_clone()?;
        rubylight_native::rebind(
            endpoint,
            socket,
            Arc::new(Rest {
                host,
                ring: self.sound_wake.clone(),
                checking: None,
            }),
        )
    }

    pub(in crate::play) async fn migrate(
        &self,
        endpoint: &Endpoint,
        remote: SocketAddr,
        local: SocketAddr,
    ) -> io::Result<()> {
        let bind = |bytes, qos| {
            net::bind_udp_sized(
                net::with_port(local, 0),
                bytes,
                qos,
                self.location,
                true,
                |_| {},
            )
            .map(|p| p.0)
        };
        let rest = bind(256 << 10, Qos::Audio)?;
        let pictures = if self.split {
            let video = bind(4 << 20, Qos::Video)?;
            video.connect(remote)?;
            video.set_nonblocking(true)?;
            Some((AsyncUdp::from_std(video.try_clone()?)?, video))
        } else {
            None
        };
        let (next, mut answers) = async_queue::channel(8);
        let hook = Arc::new(Rest {
            host: remote,
            ring: self.sound_wake.clone(),
            checking: Some(next),
        });
        let began = now_us();
        let rebind = || rubylight_native::rebind(endpoint, rest.try_clone()?, hook.clone());
        rebind()?;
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
                    if let (Some(check),Some((_,socket)))=(&video,&pictures) {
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
                            rebind()?;
                            retry = retry.min(tokio::time::Instant::now() + Duration::from_millis(25));
                        }
                        control.send(&rest,&self.seal.lock().unwrap().0)?;
                    }
                }
                n=async {pictures.as_ref().unwrap().0.recv(&mut buf).await}, if video.as_ref().is_some_and(|p|!p.moved)=>{
                    let n=n?;
                    let check=video.as_mut().unwrap();
                    if n==SIZE && check.reply(&mut buf[..n],self) {
                        check.send(&pictures.as_ref().unwrap().1,&self.seal.lock().unwrap().0)?;
                    }
                }
            }
        }
        let mut pair = self.seal.lock().unwrap();
        pair.0
            .commit_pair(control.id, video.as_ref().map(|v| &v.id))
            .map_err(|_| io::ErrorKind::NotConnected)?;
        pair.1 = rest;
        self.receive.lock().unwrap().reset_path();
        if let Some((reader, socket)) = pictures {
            drop(reader);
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
