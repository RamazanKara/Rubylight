//! Keep borrowed I/O on the caller. A separate worker owns file QUIC.
mod pictures;
mod pool;
use crate::play::Route;
use nightjar_engine::http::{
    Error,
    page::{
        Peer,
        file::{self, Call},
    },
    transport::{self, Response, Throttle},
};
pub(crate) use pictures::Pictures;
use pool::{Pool, Worker};
use rubylight_native::{
    Connection,
    file::{CHUNK, Response as Reply, STALL},
    wire::route::{FILE_HEADERS, FileAnswer, RouteRequest},
};
use std::{
    io,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Semaphore, mpsc as buffers, oneshot, watch},
    time::timeout,
};

struct Files {
    pool: Arc<Pool>,
    owner: std::sync::Mutex<Option<Worker>>,
    slots: Arc<Semaphore>,
    lifetime: watch::Sender<()>,
}

pub(super) fn register(
    peer: Arc<Peer>,
    play: Option<(Arc<Route>, Arc<Pictures>)>,
    mut config: rubylight_native::quinn::ClientConfig,
    parent: &Connection,
    run: [u8; 16],
) -> (impl Drop + use<>, watch::Receiver<()>) {
    let name = transport::tls_server_name(&peer.host, parent.remote_address())
        .to_str()
        .into_owned();
    let (route, pictures) = play.unzip();
    let play = route.is_some();
    if !play {
        config.transport_config(Arc::new(Route::default()).transport(true));
    }
    let pool = Arc::new(Pool {
        route,
        pictures,
        config,
        parent: parent.clone(),
        name,
        run,
        child: Default::default(),
    });
    let (lifetime, drained) = watch::channel(());
    let entry = file::register(
        peer,
        play,
        Arc::new(Files {
            pool,
            owner: Default::default(),
            slots: Arc::new(Semaphore::new(rubylight_native::file::FILES)),
            lifetime,
        }),
    );
    (entry, drained)
}

enum Event {
    Read(usize, Vec<u8>, oneshot::Sender<Vec<u8>>),
    Head(u16, FileAnswer),
    Data(usize, Vec<u8>),
    End(io::Result<()>),
}

#[cfg(windows)]
mod wait {
    use std::{ffi::c_void, ptr::null, time::Duration};

    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    const INFINITE: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateWaitableTimerExW(
            attrs: *const c_void,
            name: *const u16,
            flags: u32,
            access: u32,
        ) -> isize;
        fn SetWaitableTimer(
            timer: isize,
            due: *const i64,
            period: i32,
            completion: *const c_void,
            arg: *const c_void,
            resume: i32,
        ) -> i32;
        fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    struct Timer(isize);
    impl Timer {
        fn new() -> Option<Self> {
            // SAFETY: null attributes/name create a private unnamed timer handle owned by Self.
            let handle = unsafe {
                let hi = CreateWaitableTimerExW(
                    null(),
                    null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                );
                if hi != 0 {
                    hi
                } else {
                    CreateWaitableTimerExW(null(), null(), 0, TIMER_ALL_ACCESS)
                }
            };
            (handle != 0).then_some(Self(handle))
        }

        fn sleep(&self, duration: Duration) -> bool {
            let ticks = i64::try_from((duration.as_nanos() / 100).max(1)).unwrap_or(i64::MAX);
            let due = -ticks;
            // SAFETY: `self.0` is a live waitable timer handle and `due` lives for the call.
            unsafe {
                SetWaitableTimer(self.0, &due, 0, null(), null(), 0) != 0
                    && WaitForSingleObject(self.0, INFINITE) == 0
            }
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: `self.0` is owned by Self and closed once on thread exit.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    thread_local! {
        static TIMER: Option<Timer> = Timer::new();
    }

    pub(super) fn sleep(duration: Duration) {
        let ok = TIMER.with(|timer| timer.as_ref().is_some_and(|t| t.sleep(duration)));
        if !ok {
            std::thread::sleep(duration);
        }
    }
}

#[cfg(not(windows))]
mod wait {
    pub(super) fn sleep(duration: std::time::Duration) {
        std::thread::sleep(duration);
    }
}

async fn exchange(
    pool: Arc<Pool>,
    route: RouteRequest,
    tx: &mpsc::Sender<Event>,
    mut spare: buffers::Receiver<Vec<u8>>,
) -> io::Result<()> {
    let mut checking = pool.route.as_ref().map(|r| r.checking.subscribe());
    use rubylight_native::file::pace::{Pressure, Turns};
    let mut turns = None;
    let (conn, file) = timeout(3 * super::CONNECT, pool.open()).await??;
    let mut stream = file.start(&route).await?;
    let send = |event| tx.send(event).map_err(|_| io::ErrorKind::Interrupted);
    let mut sent = 0;
    let mut upload = Vec::new();
    let declared = loop {
        match stream.response().await? {
            Reply::Credit(h) => {
                if h.offset != sent
                    || h.offset
                        .checked_add(h.bytes)
                        .is_none_or(|end| end > route.bytes)
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let pressure = match h.transfer {
                    0 => Pressure::Idle,
                    1 => Pressure::Playing,
                    _ => Pressure::Busy,
                };
                if let Some(feedback) = Route::file_delivery(&conn) {
                    feedback.set_pressure(pressure);
                    if h.transfer != 0 && turns.is_none() {
                        let shared = feedback.clone();
                        turns = Some(Turns::new(
                            feedback,
                            4096,
                            move || shared.pressure(),
                            wait::sleep,
                        )?);
                    }
                } else if h.transfer != 0 {
                    return Err(io::ErrorKind::NotConnected.into());
                }
                let mut left = h.bytes;
                while left > 0 {
                    let want = left.min(CHUNK as u64) as usize;
                    let (reply, data) = oneshot::channel();
                    send(Event::Read(want, upload, reply))?;
                    upload = data.await.map_err(|_| io::ErrorKind::Interrupted)?;
                    if let Some(checking) = &mut checking {
                        tokio::select! {
                            _ = pool.parent.closed() => return Err(io::ErrorKind::Interrupted.into()),
                            ready = checking.wait_for(|busy| !*busy) => {
                                ready.map_err(|_| io::ErrorKind::Interrupted)?;
                            }
                        }
                    }
                    let mut data = &upload[..want];
                    while !data.is_empty() {
                        let n = match turns.as_ref() {
                            Some(turns) => turns.take(data.len()).await?,
                            None => data.len(),
                        };
                        stream.write(&data[..n]).await?;
                        data = &data[n..];
                    }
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
    drop(upload);
    let mut available = 2;
    let mut received = 0u64;
    loop {
        let mut bytes = if available > 0 {
            available -= 1;
            vec![0; CHUNK]
        } else {
            spare.recv().await.ok_or(io::ErrorKind::Interrupted)?
        };
        let Some(n) = stream.read(&mut bytes).await? else {
            break;
        };
        received = received
            .checked_add(n as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        if declared.is_some_and(|len| received > len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        send(Event::Data(n, bytes))?;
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
        let owner = Worker::spawn(&self.owner, &self.pool.parent)?;
        let slots = self.slots.clone();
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
        let (recycle, spare) = buffers::channel(2);
        let lifetime = self.lifetime.clone();
        let task = owner.spawn(async move {
            // A hidden page retains its receiver until every caller drains.
            // Retiring a Play attachment drops the receiver immediately,
            // including while a route check has paused all upload writes.
            let work = async {
                // copy() observes cancellation and the stall limit even while
                // queued. Aborting this task also drops the waiting permit.
                let _slot = slots
                    .acquire_owned()
                    .await
                    .map_err(|_| io::ErrorKind::Interrupted)?;
                exchange(pool, route, &tx, spare).await
            };
            let result = tokio::select! {
                biased;
                _=lifetime.closed()=>Err(io::ErrorKind::ConnectionAborted.into()),
                result=work=>result,
            };
            let _ = tx.send(Event::End(result));
        });
        let result = copy(&mut call, rx, recycle);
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

fn stalled() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "File transfer stopped after 18 seconds without progress.",
    )
}

fn copy(
    call: &mut Call<'_, '_>,
    rx: mpsc::Receiver<Event>,
    recycle: buffers::Sender<Vec<u8>>,
) -> Result<Response, Error> {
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
                    return Err(stalled().into());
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
            Event::Read(n, mut data, send) => {
                let upload = call.upload.as_mut().unwrap();
                if throttle.is_none() {
                    throttle = Some(Throttle::start(
                        &mut |n, _| (call.progress)(n, total),
                        total.unwrap(),
                    ));
                }
                if data.len() < n {
                    data.resize(n, 0);
                }
                let mut at = 0;
                while at < n {
                    at += upload.read_slice(&mut data[at..n], done + at as u64, call.transfer)?;
                }
                if call.transfer.is_cancelled() || call.cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                send.send(data)
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                n
            }
            Event::Head(status, head) => {
                let length = head.bytes;
                let reply = response(status, head);
                (call.check)(&reply, length)?;
                if total == Some(0) && (200..300).contains(&status) {
                    (call.progress)(0, total);
                }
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
            Event::Data(n, bytes) => {
                if streaming {
                    call.chunk.as_mut().unwrap()(&bytes[..n])?;
                } else {
                    let reply = answer.as_mut().unwrap();
                    if n > call.request.body_limit.saturating_sub(reply.body.len()) {
                        return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
                    }
                    reply.body.extend_from_slice(&bytes[..n]);
                }
                // A closed channel means FIN has already arrived.
                let _ = recycle.try_send(bytes);
                if !streaming {
                    last = Instant::now();
                    continue;
                }
                n
            }
            Event::End(result) => {
                result.map_err(transfer_error)?;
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

fn transfer_error(error: io::Error) -> io::Error {
    use rubylight_native::{
        quinn::{ReadError, WriteError},
        wire::stream::close,
    };
    let code = error.get_ref().and_then(|inner| {
        match (
            inner.downcast_ref::<ReadError>(),
            inner.downcast_ref::<WriteError>(),
        ) {
            (Some(ReadError::Reset(code)), _) | (_, Some(WriteError::Stopped(code))) => {
                u32::try_from(code.into_inner()).ok()
            }
            _ => None,
        }
    });
    match code {
        Some(close::TIME) => stalled(),
        Some(close::REVOKED | close::NOT_ALLOWED) => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The PC no longer allows this transfer.",
        ),
        Some(close::LIMIT) => io::Error::new(
            io::ErrorKind::WouldBlock,
            "The PC has reached its transfer limit.",
        ),
        None if error.kind() == io::ErrorKind::ConnectionAborted => io::Error::new(
            error.kind(),
            "The connection changed during the file transfer. Please retry.",
        ),
        _ => io::Error::new(
            error.kind(),
            "The file transfer ended before the PC confirmed completion.",
        ),
    }
}

#[test]
fn reset_codes_take_precedence_over_elapsed_time() {
    use rubylight_native::{
        quinn::{ReadError, WriteError},
        wire::stream::close,
    };
    for (code, kind) in [
        (close::TIME, io::ErrorKind::TimedOut),
        (close::LIMIT, io::ErrorKind::WouldBlock),
        (close::REVOKED, io::ErrorKind::PermissionDenied),
    ] {
        assert_eq!(
            transfer_error(ReadError::Reset(code.into()).into()).kind(),
            kind
        );
        assert_eq!(
            transfer_error(WriteError::Stopped(code.into()).into()).kind(),
            kind
        );
    }
}
