//! The page or player lends its pinned endpoint. The worker keeps all local
//! I/O and callbacks. Only QUIC and bounded handoffs run on the socket thread.
use nightjar_engine::http::{
    Error,
    page::{
        Peer,
        file::{self, Call},
    },
    transport::{self, Response, Throttle},
};
use rubylight_native::{
    Connection, Stream,
    file::{CHUNK, Response as Reply, STALL},
    quinn::Endpoint,
    wire::route::{FILE_HEADERS, FileAnswer, RouteRequest},
};
use std::{
    io,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Handle,
    sync::{Mutex, OwnedSemaphorePermit, Semaphore, oneshot},
    time::timeout,
};

struct Child {
    connection: Connection,
    _urgent: Stream,
}
struct Pool {
    parent: Connection,
    endpoint: Endpoint,
    name: String,
    run: [u8; 16],
    child: Mutex<Option<Child>>,
}
struct Files {
    pool: Arc<Pool>,
    owner: Handle,
}

pub(super) fn register(
    peer: Arc<Peer>,
    play: bool,
    endpoint: &Endpoint,
    parent: &Connection,
    run: [u8; 16],
) -> impl Drop + use<> {
    let name = transport::tls_server_name(&peer.host, parent.remote_address())
        .to_str()
        .into_owned();
    let pool = Arc::new(Pool {
        endpoint: endpoint.clone(),
        parent: parent.clone(),
        name,
        run,
        child: Mutex::default(),
    });
    file::register(
        peer,
        play,
        Arc::new(Files {
            pool,
            owner: Handle::current(),
        }),
    )
}

impl Pool {
    async fn get(&self) -> io::Result<Connection> {
        let mut slot = self.child.lock().await;
        if self.parent.close_reason().is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if let Some(child) = slot
            .as_ref()
            .filter(|c| c.connection.close_reason().is_none())
        {
            return Ok(child.connection.clone());
        }
        let pending = self
            .endpoint
            .connect(self.parent.remote_address(), &self.name)
            .map_err(io::Error::other)?;
        let connection = Connection::new(pending.await?)?;
        let urgent = connection.bind_bulk(&self.parent, self.run).await?;
        *slot = Some(Child {
            connection: connection.clone(),
            _urgent: urgent,
        });
        Ok(connection)
    }
}

enum Event {
    Read(usize, oneshot::Sender<Vec<u8>>),
    Head(u16, FileAnswer),
    Data(Vec<u8>, OwnedSemaphorePermit),
    End(io::Result<()>),
}

async fn exchange(
    pool: Arc<Pool>,
    route: RouteRequest,
    tx: &mpsc::Sender<Event>,
) -> io::Result<()> {
    let conn = timeout(super::CONNECT, pool.get()).await??;
    let mut stream = conn.file(&route).await?;
    let send = |event| tx.send(event).map_err(|_| io::ErrorKind::Interrupted);
    let mut sent = 0;
    let declared = loop {
        match stream.response().await? {
            Reply::Credit(h) => {
                if h.offset != sent || h.offset + h.bytes > route.bytes {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut left = h.bytes;
                while left > 0 {
                    let want = left.min(CHUNK as u64) as usize;
                    let (reply, data) = oneshot::channel();
                    send(Event::Read(want, reply))?;
                    let bytes = data.await.map_err(|_| io::ErrorKind::Interrupted)?;
                    stream.write(&bytes).await?;
                    left -= want as u64;
                    sent += want as u64;
                }
                if sent == route.bytes {
                    stream.finish()?;
                }
            }
            Reply::Answer(status, answer) => {
                if (200..300).contains(&status) && sent != route.bytes {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let bytes = answer.bytes;
                send(Event::Head(status, answer))?;
                break bytes;
            }
        }
    };
    // Two 64 KiB buffers, including the one being written by the app.
    let room = Arc::new(Semaphore::new(2));
    let mut received = 0u64;
    loop {
        let permit = room.clone().acquire_owned().await.unwrap();
        let mut bytes = vec![0; CHUNK];
        let Some(n) = stream.read(&mut bytes).await? else {
            break;
        };
        bytes.truncate(n);
        received = received
            .checked_add(n as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        if declared.is_some_and(|len| received > len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        send(Event::Data(bytes, permit))?;
    }
    if declared.is_some_and(|len| received != len) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

impl file::Transport for Files {
    fn send(&self, mut call: Call<'_, '_>) -> Result<Response, Error> {
        if call.cancel.is_cancelled() || call.transfer.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let headers = call
            .headers
            .iter()
            .map(|(key, value)| {
                let name = FILE_HEADERS
                    .into_iter()
                    .find(|name| name.eq_ignore_ascii_case(key))
                    .ok_or(io::ErrorKind::InvalidInput)?;
                Ok((name, (*value).to_owned()))
            })
            .collect::<io::Result<_>>()?;
        let route = RouteRequest {
            verb: call.method.into(),
            target: format!("/{}", call.request.target),
            headers,
            kind: call
                .upload
                .as_ref()
                .filter(|u| !u.content_type.is_empty())
                .map(|u| u.content_type.into()),
            bytes: call.upload.as_ref().map_or(0, |u| u.length),
        };
        let pool = self.pool.clone();
        let (tx, rx) = mpsc::channel();
        let task = self.owner.spawn(async move {
            let result = exchange(pool, route, &tx).await;
            let _ = tx.send(Event::End(result));
        });
        let result = copy(&mut call, rx);
        task.abort();
        call.transfer.waiting(None);
        result
    }
}

fn response(status: u16, answer: FileAnswer) -> Response {
    let mut headers: Vec<_> = answer
        .headers
        .into_iter()
        .map(|(name, v)| (name.to_owned(), v))
        .collect();
    if let Some(kind) = &answer.kind {
        headers.push(("content-type".into(), kind.clone()));
    }
    if let Some(n) = answer.bytes {
        headers.push(("content-length".into(), n.to_string()));
    }
    Response {
        status,
        reason: String::new(),
        content_type: answer.kind,
        headers,
        body: vec![],
    }
}

fn copy(call: &mut Call<'_, '_>, rx: mpsc::Receiver<Event>) -> Result<Response, Error> {
    let mut last = Instant::now();
    let mut waiting = false;
    let mut answer = None;
    let mut done = 0;
    let mut total = call.upload.as_ref().map(|u| u.length);
    let mut throttle = None;
    let mut streaming = false;
    loop {
        if call.cancel.is_cancelled() || call.transfer.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let event = match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe).into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last.elapsed() >= STALL {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "File transfer stopped after 18 seconds without progress.",
                    )
                    .into());
                }
                if !waiting && last.elapsed() >= Duration::from_secs(1) && total != Some(done) {
                    waiting = true;
                    call.transfer.waiting(Some(last));
                    (call.progress)(done, total);
                }
                continue;
            }
        };
        if waiting {
            call.transfer.waiting(None);
            (call.progress)(done, total);
            waiting = false;
        }
        let count = match event {
            Event::Read(n, send) => {
                let reader = &mut call.upload.as_mut().unwrap().reader;
                if throttle.is_none() {
                    throttle = Some(Throttle::start(
                        &mut |n, _| (call.progress)(n, total),
                        total.unwrap(),
                    ));
                }
                let mut data = vec![0; n];
                reader.read_exact(&mut data)?;
                send.send(data)
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                n
            }
            Event::Head(status, head) => {
                let length = head.bytes;
                let reply = response(status, head);
                (call.check)(&reply, length)?;
                streaming = call.chunk.is_some() && (200..300).contains(&status);
                if streaming {
                    total = length;
                    throttle = Some(Throttle::start(
                        &mut |n, _| (call.progress)(n, total),
                        total.unwrap_or(u64::MAX),
                    ));
                } else if length.is_some_and(|n| n > call.request.body_limit as u64) {
                    return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
                }
                answer = Some(reply);
                continue;
            }
            Event::Data(bytes, _permit) => {
                if streaming {
                    call.chunk.as_mut().unwrap()(&bytes)?;
                    bytes.len()
                } else {
                    let reply = answer.as_mut().unwrap();
                    if bytes.len() > call.request.body_limit.saturating_sub(reply.body.len()) {
                        return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
                    }
                    reply.body.extend_from_slice(&bytes);
                    last = Instant::now();
                    continue;
                }
            }
            Event::End(result) => {
                result.map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        "The file transfer ended before the PC confirmed completion.",
                    )
                })?;
                if streaming && total.is_none() {
                    (call.progress)(done, None);
                }
                return answer.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
        };
        last = Instant::now();
        done += count as u64;
        if throttle.as_mut().is_some_and(|t| t.due(done, last)) {
            (call.progress)(done, total);
        }
    }
}
