//! A completed TLS proof identifies one certificate. A new pairing takes effect only on reconnect.
use crate::{
    Service,
    pairing::{json_answer, pair},
};
use anyhow::{Result, ensure};
use butterpollo_session::state::Client;
use butterpollo_stream::{invites, tls};
use rubylight_native::{
    Answer, Connection, Request, Stream,
    wire::{
        VERSION,
        hello::{ClientHello, HostHello, role},
        record::{self, Urgent},
        stream::{self, close, method},
    },
};
use serde_json::json;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::time::{Instant, interval, timeout, timeout_at};

const UNKNOWN_TIME: Duration = Duration::from_secs(15);
const APPROVAL_TIME: Duration = Duration::from_secs(300);

pub(super) struct Device {
    pub service: Arc<Service>,
    pub connection: Connection,
    pub peer: tls::Connection,
    id: Option<String>,
}

impl Device {
    pub fn current(&self) -> Option<Client> {
        let paired = self.service.h.paired.read().ok()?;
        let client = paired.client_by_certificate(self.peer.certificate.as_deref()?)?;
        (!invites::invited_expired(client)).then(|| client.clone())
    }
    pub fn authorized(&self) -> bool {
        self.id.is_some()
            && self
                .current()
                .is_some_and(|c| Some(&c.uuid) == self.id.as_ref())
            && self.peer.peer == self.connection.remote_address()
    }

    async fn revoked(&self) {
        let mut tick = interval(Duration::from_millis(200));
        loop {
            tick.tick().await;
            if self.peer.peer != self.connection.remote_address()
                || (self.id.is_some() && !self.authorized())
            {
                return;
            }
        }
    }

    async fn hello(&self) -> Result<Stream> {
        let mut urgent = self.connection.accept().await?;
        ensure!(urgent.kind() == stream::URGENT);
        let mut bytes = vec![];
        let hello = ClientHello::decode(urgent.read_record(&mut bytes).await?)
            .ok_or_else(|| anyhow::anyhow!("bad hello"))?;
        ensure!(hello.version == VERSION && hello.role == role::PLAY);
        let mut reply = HostHello {
            version: VERSION,
            ..Default::default()
        };
        if self.id.is_some() {
            ensure!(self.authorized());
            reply.run = self.service.run;
            reply.nonce = rand::random();
            reply.permissions = self.current().map_or(0, |c| c.perm);
            self.connection.paired();
        }
        bytes.clear();
        ensure!(reply.encode_into(&mut bytes));
        urgent.write_record(&bytes).await?;
        Ok(urgent)
    }

    async fn control(&self, mut urgent: Stream) -> Result<()> {
        let mut bytes = vec![];
        loop {
            let kind = urgent.read_record(&mut bytes).await?.kind;
            if kind & record::ACTION != 0 {
                bytes.clear();
                ensure!(
                    Urgent::Refused {
                        kind,
                        reason: record::reason::UNKNOWN
                    }
                    .encode_into(&mut bytes)
                );
                urgent.write_record(&bytes).await?;
            }
        }
    }

    async fn run(&self) -> Result<()> {
        let limits = &self.service.limits;
        let ip = self.peer.peer.ip();
        let _paired = if self.id.is_some() {
            Some(
                limits
                    .paired
                    .admit(ip)
                    .ok_or_else(|| anyhow::anyhow!("paired limit"))?,
            )
        } else {
            None
        };
        let mut exit = self.id.is_none().then(|| limits.unknown(ip));
        let expires = Instant::now() + UNKNOWN_TIME;
        let urgent = tokio::select! {
            hello=timeout(Duration::from_secs(10),self.hello())=>hello??,
            _=evicted(&mut exit)=>return Ok(()),
        };
        tokio::select! {
            result=self.control(urgent)=>result,
            result=self.requests(exit,expires)=>result,
        }
    }

    async fn requests(&self, mut exit: Option<Exit>, mut expires: Instant) -> Result<()> {
        loop {
            let incoming = async {
                let mut stream = self.connection.accept().await?;
                if stream.kind() != stream::REQUEST {
                    stream.reset(close::NOT_ALLOWED);
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                let request = stream
                    .read_request(|kind, _| {
                        if self.id.is_none()
                            && !matches!(
                                kind,
                                method::IDENTIFY
                                    | method::PAIR_START
                                    | method::PAIR_FINISH
                                    | method::PAIR_APPROVAL
                            )
                        {
                            Err(close::NOT_ALLOWED)
                        } else {
                            Ok(0)
                        }
                    })
                    .await?;
                Ok::<_, std::io::Error>((stream, request))
            };
            let next = if exit.is_some() {
                tokio::select! {
                    result=timeout_at(expires,incoming)=>result?,
                    _=evicted(&mut exit)=>return Ok(()),
                }
            } else {
                incoming.await
            };
            let Ok((stream, request)) = next else {
                continue;
            };
            let method = request.method;
            let pairing = matches!(method, method::PAIR_START | method::PAIR_APPROVAL);
            let answer = if self.id.is_none() && pairing {
                match self.service.limits.approvals.try_acquire() {
                    Ok(_slot) => {
                        drop(exit.take());
                        let answer = timeout(APPROVAL_TIME, self.dispatch(request)).await??;
                        exit = Some(self.service.limits.unknown(self.peer.peer.ip()));
                        expires = Instant::now() + UNKNOWN_TIME;
                        answer
                    }
                    Err(_) => json_answer(429, json!({"paired":false})),
                }
            } else {
                self.dispatch(request).await?
            };
            if self.id.is_some() {
                ensure!(self.authorized())
            }
            let _ = timeout(Duration::from_secs(30), stream.answer(method, &answer)).await;
        }
    }

    async fn dispatch(&self, request: Request) -> Result<Answer> {
        let paired = self.id.is_some();
        ensure!(
            self.peer.peer == self.connection.remote_address() && (!paired || self.authorized())
        );
        Ok(match request.method {
            method::IDENTIFY => json_answer(
                200,
                json!({"paired":paired,"id":self.service.h.paired.read().unwrap().unique_id}),
            ),
            method::PAIR_START | method::PAIR_APPROVAL | method::PAIR_FINISH if !paired => {
                pair(&self.service, &self.peer, request).await?
            }
            method::LAUNCH | method::RESUME | method::END | method::PLAN | method::TEST => {
                json_answer(501, json!({"error":"not_yet"}))
            }
            _ => json_answer(403, json!({"error":"not_allowed"})),
        })
    }
}

type Exit = tokio::sync::oneshot::Receiver<()>;
async fn evicted(exit: &mut Option<Exit>) {
    if let Some(rx) = exit {
        let _ = rx.await;
    } else {
        std::future::pending::<()>().await
    }
}

pub(super) async fn serve(service: Arc<Service>, local: SocketAddr, connection: Connection) {
    let Ok(certificate) = connection.peer_certificate() else {
        return;
    };
    let peer = tls::Connection {
        local,
        peer: connection.remote_address(),
        tls: true,
        certificate: Some(certificate.to_vec()),
        second_screen: false,
    };
    let mut device = Device {
        service,
        connection,
        peer,
        id: None,
    };
    device.id = device.current().map(|c| c.uuid);
    let code = tokio::select! {
        biased;
        _=device.connection.closed()=>return,
        _=device.revoked()=>close::REVOKED,
        _=device.run()=>close::DONE,
    };
    device.connection.close(code);
}
