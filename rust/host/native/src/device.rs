//! A completed TLS proof identifies one certificate. A new pairing takes effect only on reconnect.
use crate::{
    Service, bulk,
    operations::grant,
    pairing::{json_answer, pair},
    route,
};
use anyhow::{Result, ensure};
use butterpollo_session::state::Client;
use butterpollo_stream::{invites, tls};
use rubylight_native::{
    Answer, Connection, Request, Stream,
    wire::{
        VERSION,
        hello::{BulkHello, ClientHello, HostHello, role},
        record::{self, Urgent},
        stream::{self, close, method},
    },
};
use serde_json::json;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio::time::{Instant, interval, timeout, timeout_at};

const UNKNOWN_TIME: Duration = Duration::from_secs(15);
const APPROVAL_TIME: Duration = Duration::from_secs(300);

pub(crate) struct Event {
    expires: Instant,
    bytes: Vec<u8>,
}
impl Event {
    pub fn new(record: Urgent<'_>) -> Result<Self> {
        let mut bytes = Vec::new();
        ensure!(record.encode_into(&mut bytes));
        Ok(Self {
            bytes,
            expires: Instant::now() + Duration::from_secs(3),
        })
    }
}

#[derive(Clone)]
pub(super) struct Device {
    pub service: Arc<Service>,
    pub connection: Connection,
    pub peer: tls::Connection,
    id: Option<String>,
    pub link: Option<Arc<crate::media::Link>>,
}

impl Device {
    pub(super) fn current<T>(&self, read: impl FnOnce(&Client) -> T) -> Option<T> {
        let paired = self.service.h.paired.read().ok()?;
        let client = paired.client_by_certificate(self.peer.certificate.as_deref()?)?;
        (!invites::invited_expired(client)).then(|| read(client))
    }
    fn playing(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.current().is_some())
    }
    pub(super) fn peer(&self) -> tls::Connection {
        let mut peer = self.peer.clone();
        if self.playing() {
            // Access checks concern the request's own authenticated QUIC
            // path, including a file child while media proof is pending.
            peer.peer = butterpollo_stream::network::udp_peer(self.connection.remote_address());
        }
        peer
    }
    fn enabled(&self) -> bool {
        self.id.is_some() && self.current(|c| Some(&c.uuid) == self.id.as_ref()) == Some(true)
    }
    pub fn authorized(&self) -> bool {
        self.enabled()
            && (self.playing()
                || self.peer.peer
                    == butterpollo_stream::network::udp_peer(self.connection.remote_address()))
    }

    async fn invalidated(&self) -> u32 {
        let mut tick = interval(Duration::from_millis(200));
        loop {
            tick.tick().await;
            if self.playing() {
                if !self.viewer() {
                    return close::REVOKED;
                }
                continue;
            }
            if let Some(code) = invalidation(
                self.peer.peer,
                butterpollo_stream::network::udp_peer(self.connection.remote_address()),
                self.id.is_none() || self.enabled(),
            ) {
                return code;
            }
        }
    }

    async fn hello(
        &self,
        events: mpsc::Sender<Event>,
    ) -> Result<(Stream, Option<crate::media::Guard>, bulk::Binding)> {
        let mut urgent = self.connection.accept().await?;
        ensure!(urgent.kind() == stream::URGENT);
        let mut bytes = vec![];
        let record = urgent.read_record(&mut bytes).await?;
        let mut reply = HostHello {
            version: VERSION,
            ..Default::default()
        };
        let mut media = None;
        let paired = self.id.is_some();
        if paired {
            ensure!(self.authorized());
            reply.run = self.service.run;
            reply.nonce = rand::random();
            reply.permissions = self.current(|c| c.perm).unwrap_or_default();
        }
        let binding = if let Some(bulk) = BulkHello::decode(record) {
            ensure!(paired);
            self.service.parents.attach(self, bulk)?
        } else {
            let hello = ClientHello::decode(record).ok_or_else(|| anyhow::anyhow!("bad hello"))?;
            ensure!(
                hello.version == VERSION
                    && matches!(hello.role, role::PLAY | role::SPEAKERS | role::MICROPHONE)
            );
            if paired {
                if let Some(hub) = &self.service.hub {
                    media = hub.admit(self, hello, &mut reply, events)?;
                }
                self.service.parents.register(self, media.as_ref())?
            } else {
                bulk::Binding::Unpaired
            }
        };
        if paired {
            self.connection.paired();
        }
        bytes.clear();
        ensure!(reply.encode_into(&mut bytes));
        urgent.write_record(&bytes).await?;
        Ok((urgent, media, binding))
    }

    pub fn viewer(&self) -> bool {
        self.authorized()
            && butterpollo_stream::device_access::status_client(&self.service.h, &self.peer())
                .is_ok_and(|client| client.perm & butterpollo_stream::device_access::VIEW != 0)
    }

    async fn control(
        &self,
        urgent: Stream,
        tx: mpsc::Sender<Event>,
        mut rx: mpsc::Receiver<Event>,
    ) -> Result<()> {
        let (mut reader, mut writer) = urgent.split_urgent()?;
        let read = async {
            let mut bytes = vec![];
            loop {
                let record = match reader.read_record(&mut bytes).await {
                    Ok(record) => record,
                    Err(error) => return Err::<(), anyhow::Error>(error.into()),
                };
                if let Some(link) = &self.link {
                    link.received_control();
                }
                let kind = record.kind;
                if kind & record::ACTION == 0 {
                    continue;
                }
                let refused = match (&self.link, Urgent::decode(record)) {
                    (Some(link), Some(action)) if self.viewer() => link.action(action).err(),
                    (Some(_), Some(_)) => Some(record::reason::NO_RIGHT),
                    _ => Some(record::reason::UNKNOWN),
                };
                if let Some(reason) = refused {
                    tx.try_send(Event::new(Urgent::Refused { kind, reason })?)?;
                }
            }
        };
        let check_view = || -> Result<()> {
            if self.link.is_some() && !self.viewer() {
                // Commit the denial before serve sees the initial address
                // again, even if the invalidation timer lost this race.
                self.connection.close(close::REVOKED);
                anyhow::bail!("view permission revoked");
            }
            Ok(())
        };
        let write = async {
            let mut tick = interval(Duration::from_millis(200));
            loop {
                tokio::select! {
                    _=tick.tick(),if self.link.is_some()=>check_view()?,
                    event=rx.recv()=>{
                        let Some(event)=event else {return Ok::<_,anyhow::Error>(())};
                        check_view()?;
                        ensure!(event.expires>Instant::now());
                        timeout_at(event.expires,writer.write_record(&event.bytes)).await??;
                    }
                }
            }
        };
        tokio::select! {result=read=>result,result=write=>result}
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
        // Ready before admission publishes the link. At most 16 urgent
        // records (1 KiB each) for 3 s, without parking a media worker.
        let (tx, rx) = mpsc::channel(16);
        let (urgent, media, binding) = tokio::select! {
            hello=timeout(Duration::from_secs(10),self.hello(tx.clone()))=>hello??,
            _=evicted(&mut exit)=>return Ok(()),
            code=self.invalidated()=>{self.connection.close(code);return Ok(())},
        };
        let mut caller = self.clone();
        if let bulk::Binding::Child(link, receive_kib) = binding {
            caller.link = link;
            return tokio::select! {
                code=caller.invalidated()=>{self.connection.close(code);Ok(())},
                result=bulk::serve(&caller, urgent, receive_kib)=>result,
            };
        }
        caller.link = media.as_ref().map(|guard| guard.link.clone());
        tokio::select! {
            code=caller.invalidated()=>{self.connection.close(code);Ok(())},
            result=caller.control(urgent, tx, rx)=>result,
            result=caller.requests(exit,expires)=>result,
        }
    }

    async fn requests(&self, mut exit: Option<Exit>, mut expires: Instant) -> Result<()> {
        if self.id.is_some() {
            let mut active = tokio::task::JoinSet::new();
            let (send, commands) = tokio::sync::mpsc::channel(16);
            let publisher = crate::push::serve(self, commands);
            tokio::pin!(publisher);
            loop {
                tokio::select! {
                    result=&mut publisher=>return result,
                    _=active.join_next(),if !active.is_empty()=>{},
                    next=self.connection.incoming(), if active.len()<16=>{
                        let next=next?;
                        let device=self.clone();
                        let send=send.clone();
                        active.spawn(async move{device.paired_request(next.await?,send).await});
                    }
                }
            }
        }
        loop {
            let incoming = async {
                let mut stream = self.connection.accept().await?;
                if stream.kind() != stream::REQUEST {
                    stream.reset(close::NOT_ALLOWED);
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                let request = stream
                    .read_request_if(
                        |kind| {
                            matches!(
                                kind,
                                method::IDENTIFY
                                    | method::PAIR_START
                                    | method::PAIR_FINISH
                                    | method::PAIR_APPROVAL
                            )
                        },
                        |_, _| Ok(0),
                    )
                    .await?;
                Ok::<_, std::io::Error>((stream, request))
            };
            let next = tokio::select! {
                result=timeout_at(expires,incoming)=>result?,
                _=evicted(&mut exit)=>return Ok(()),
            };
            let Ok((stream, request)) = next else {
                tokio::task::yield_now().await;
                continue;
            };
            let method = request.method;
            let answer = if matches!(method, method::PAIR_START | method::PAIR_APPROVAL) {
                match self.service.limits.approvals.try_acquire() {
                    Ok(_slot) => {
                        drop(exit.take());
                        let answer = timeout(APPROVAL_TIME, self.dispatch(request)).await??;
                        exit = Some(self.service.limits.unknown(self.peer.peer.ip()));
                        if answer.status == 200 {
                            expires = Instant::now() + UNKNOWN_TIME;
                        }
                        answer
                    }
                    Err(_) => json_answer(429, json!({"paired":false})),
                }
            } else {
                self.dispatch(request).await?
            };
            // An approval can finish after the unknown device's read deadline.
            // Deliver even a refusal, without extending its window to start another request.
            let delivery = stream.delivery();
            timeout(Duration::from_secs(3), async {
                stream.answer(method, &answer).await?;
                ensure!(delivery.await);
                Ok::<_, anyhow::Error>(())
            })
            .await??;
            if Instant::now() >= expires {
                return Ok(());
            }
        }
    }

    pub(super) async fn grant_changed(
        &self,
        before: [u8; 32],
        check: fn(&Self) -> Result<[u8; 32]>,
    ) {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if check(self).ok() != Some(before) {
                return;
            }
        }
    }

    async fn paired_request(
        &self,
        mut stream: Stream,
        commands: tokio::sync::mpsc::Sender<crate::push::Command>,
    ) -> Result<()> {
        if matches!(stream.kind(), stream::TEXT | stream::STATE)
            && let Some(link) = &self.link
        {
            return link.input_records(stream).await;
        }
        if stream.kind() != stream::REQUEST {
            stream.reset(close::NOT_ALLOWED);
            return Ok(());
        }
        let mut bulk = None;
        let request = stream
            .read_request_if(
                |kind| {
                    matches!(
                        kind,
                        method::ROUTE
                            | method::OPERATION
                            | method::IDENTIFY
                            | method::SUBSCRIBE
                            | method::UNSUBSCRIBE
                            | method::LAUNCH
                            | method::RESUME
                            | method::END
                            | method::PLAN
                            | method::FETCH
                            | method::TEST
                    )
                },
                |kind, json| {
                    if kind != method::ROUTE {
                        return Ok(0);
                    }
                    let (limit, large) = route::request_limit(json)?;
                    if large {
                        let key =
                            crate::operations::device_key(self).map_err(|_| close::NOT_ALLOWED)?;
                        bulk = Some(Arc::new(
                            self.service.limits.large(key).ok_or(close::LIMIT)?,
                        ));
                    }
                    Ok(limit)
                },
            )
            .await?;
        if let Some(link) = &self.link {
            link.received_control();
        }
        let method = request.method;
        if matches!(method, method::SUBSCRIBE | method::UNSUBSCRIBE) {
            if let Err(err) = commands.try_send((stream, request)) {
                err.into_inner().0.reset(close::LIMIT);
            }
            return Ok(());
        }
        let mut caller = self.clone();
        caller.peer = self.peer();
        caller.peer.second_screen = match method {
            method::ROUTE => {
                let meta = rubylight_native::wire::route::RouteRequest::decode(&request.json)
                    .map_err(|code| anyhow::anyhow!("invalid route ({code})"))?;
                butterpollo_stream::paired_https::second_screen_query(
                    meta.target.split_once('?').map(|(_, q)| q),
                )
            }
            method::OPERATION => {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Query {
                    #[serde(default)]
                    second_screen: bool,
                }
                let Ok(query) = serde_json::from_slice::<Query>(&request.json) else {
                    timeout(
                        Duration::from_secs(3),
                        stream.answer(method, &json_answer(400, json!({}))),
                    )
                    .await??;
                    return Ok(());
                };
                query.second_screen
            }
            _ => false,
        };
        let before = grant(&caller)?;
        let end = tls::ConnectionEnd::default();
        let answer = if method == method::FETCH {
            caller
                .link
                .as_ref()
                .map_or_else(|| json_answer(403, json!({})), |link| link.fetch(&request))
        } else if method == method::ROUTE
            || (caller.link.is_some() && crate::launch::handles(method))
        {
            let device = caller.clone();
            let notify = end.clone();
            let cancelled = stream.cancelled();
            let reservation = bulk.clone();
            // The operation may finish after the connection is lost. A peer explicitly
            // cancelling this stream instead cancels just its request.
            let task = self.service.spawn(async move {
                let _reservation = reservation;
                tokio::select! {
                    biased;
                    _=cancelled=>Ok(None),
                    _=device.grant_changed(before, grant)=>Ok(None),
                    answer=device.service.operations.dispatch(&device,request,notify)=>answer.map(Some),
                }
            });
            let Some(answer) = task.await?.transpose()?.flatten() else {
                return Ok(());
            };
            answer
        } else {
            caller.dispatch(request).await?
        };
        if grant(&caller)? != before {
            stream.reset(close::REVOKED);
            end.finish(false);
            return Ok(());
        }
        let delivery = stream.delivery();
        let sent = tokio::select! {
            biased;
            _ = caller.grant_changed(before, grant) => false,
            _ = tokio::time::sleep(Duration::from_secs(30)) => false,
            sent = async {stream.send_answer(method, &answer).await.is_ok() && delivery.await} => sent,
        };
        if !sent {
            stream.reset(close::CANCELLED);
        }
        end.finish(sent);
        Ok(())
    }

    async fn dispatch(&self, request: Request) -> Result<Answer> {
        let paired = self.id.is_some();
        ensure!(
            self.peer.peer
                == butterpollo_stream::network::udp_peer(self.connection.remote_address())
                && (!paired || self.authorized())
        );
        Ok(match request.method {
            method::OPERATION if paired => self.service.operations.status(self, &request).await?,
            method::IDENTIFY => json_answer(
                200,
                json!({"paired":paired,"id":self.service.h.paired.read().unwrap().unique_id}),
            ),
            method::PAIR_START | method::PAIR_APPROVAL | method::PAIR_FINISH if !paired => {
                pair(&self.service, &self.peer, request).await?
            }
            method if paired && crate::launch::handles(method) && !self.viewer() => json_answer(
                403,
                json!({
                    "reason":"forbidden", "message":"This device cannot view streams."
                }),
            ),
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
        peer: butterpollo_stream::network::udp_peer(connection.remote_address()),
        tls: true,
        certificate: Some(certificate.to_vec()),
        second_screen: false,
    };
    let mut device = Device {
        service,
        connection,
        peer,
        id: None,
        link: None,
    };
    device.id = device.current(|c| c.uuid.clone());
    let code = tokio::select! {
        biased;
        _=device.connection.closed()=>return,
        _=device.run()=>invalidation(
            device.peer.peer,butterpollo_stream::network::udp_peer(device.connection.remote_address()),
            device.id.is_none() || device.enabled(),
        ).unwrap_or(close::DONE),
    };
    device.connection.close(code);
}

fn invalidation(initial: SocketAddr, current: SocketAddr, enabled: bool) -> Option<u32> {
    if !enabled {
        Some(close::REVOKED)
    } else if crate::canonical(initial) != crate::canonical(current) {
        Some(close::AGAIN)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_revocation_precedes_a_changed_address() {
        let a = "127.0.0.1:1".parse().unwrap();
        let b = "127.0.0.2:2".parse().unwrap();
        assert_eq!(invalidation(a, b, false), Some(close::REVOKED));
    }
    #[test]
    fn address_changes_request_a_fresh_path_without_revoking_the_pairing() {
        let a = "127.0.0.1:1".parse().unwrap();
        let b = "127.0.0.1:2".parse().unwrap();
        let mapped = "[::ffff:127.0.0.1]:1".parse().unwrap();
        assert_eq!(invalidation(a, mapped, true), None);
        let local = crate::local_address("[::]:1".parse().unwrap(), None, a).unwrap();
        assert_eq!(local, a);
        assert_eq!(invalidation(a, b, true), Some(close::AGAIN));
        assert_eq!(invalidation(a, a, false), Some(close::REVOKED));
        assert_eq!(invalidation(a, a, true), None);
    }
}
