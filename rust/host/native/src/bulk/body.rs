//! The paired router drives the upload. One pull permits one slice, so a busy
//! disk, a refusal, or a cancelled request stops more credits at the source.
use crate::{device::Device, route::http_request};
use axum::{
    body::{Body, Bytes, HttpBody},
    http::{StatusCode, header},
    response::IntoResponse,
};
use butterpollo_stream::tls::ConnectionEnd;
use http_body::{Frame, SizeHint};
use rubylight_native::{
    file::{CHUNK, CREDIT, File, STALL},
    wire::{
        route::{FileAnswer, HEADERS, RouteRequest},
        stream::close,
    },
};
use std::{
    future::poll_fn,
    io,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use tower::ServiceExt;

type Pull = oneshot::Sender<Bytes>;

struct Upload {
    left: u64,
    request: mpsc::Sender<Pull>,
    pending: Option<oneshot::Receiver<Bytes>>,
}

impl HttpBody for Upload {
    type Data = Bytes;
    type Error = io::Error;

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        if self.left == 0 {
            return Poll::Ready(None);
        }
        if self.pending.is_none() {
            let (send, recv) = oneshot::channel();
            let _ = self.request.try_send(send);
            self.pending = Some(recv);
        }
        let result = ready!(Pin::new(self.pending.as_mut().unwrap()).poll(cx));
        self.pending = None;
        match result {
            Ok(bytes) => {
                self.left -= bytes.len() as u64;
                Poll::Ready(Some(Ok(Frame::data(bytes))))
            }
            Err(_) => {
                self.left = 0;
                Poll::Ready(Some(Err(io::ErrorKind::UnexpectedEof.into())))
            }
        }
    }
}

pub(super) async fn dispatch(
    device: &Device,
    file: &mut File,
    route: RouteRequest,
    end: ConnectionEnd,
    receive_kib: u32,
) -> Result<(), u32> {
    let length = route.bytes;
    let mut pace = super::pace::Pace::new(device, receive_kib);
    let (request, mut rx) = mpsc::channel(1);
    let source = Upload {
        left: length,
        request,
        pending: None,
    };
    let mut http =
        http_request(device, route, end, Body::new(source)).map_err(|_| close::FORMAT)?;
    let native = butterpollo_stream::file_transfers::NativeFile::default();
    http.extensions_mut().insert(native.clone());
    if !device.authorized() {
        return Err(close::REVOKED);
    }
    let route = device.service.router.clone().oneshot(http);
    tokio::pin!(route);
    let mut data = vec![0; length.min(CHUNK as u64) as usize];
    let (mut sent, mut granted) = (0u64, 0u64);
    // Keep polling the handler (including its rate, access and deadline
    // checks) during credit waits, reads and the final FIN. A short read
    // is a complete body frame, even when more credit is outstanding.
    let response = loop {
        let next = async {
            let Some(pull) = rx.recv().await else {
                return std::future::pending().await;
            };
            let mut pressure = super::pace::pressure(device);
            if pressure == rubylight_native::file::pace::Pressure::Idle {
                native.resume();
            } else {
                native.hold();
            }
            // Slide a bounded credit window as the consumer drains it.
            // While playing, issue smaller 64 KiB credits (and keep the
            // outstanding window at 64 KiB on low-RTT links, scaling up to
            // CREDIT on high-RTT links so BDP stays full) so Busy and
            // Play-start signals take effect within one chunk.
            let window = if pressure == rubylight_native::file::pace::Pressure::Idle {
                CREDIT
            } else {
                let rtt_us = device.connection.rtt().as_micros() as u64;
                (CHUNK as u64).max(rtt_us.saturating_mul(4).min(CREDIT))
            };
            let room = window.saturating_sub(granted - sent);
            if granted < length && room >= CHUNK as u64 / 2 {
                while pressure == rubylight_native::file::pace::Pressure::Hold {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    pressure = super::pace::pressure(device);
                }
                if pressure == rubylight_native::file::pace::Pressure::Idle {
                    native.resume();
                } else {
                    native.hold();
                }
                let slice = if pressure == rubylight_native::file::pace::Pressure::Idle {
                    room
                } else {
                    room.min(CHUNK as u64)
                };
                let bytes = slice.min(length - granted);
                progress(file.credit_with(granted, bytes, pressure)).await?;
                granted += bytes;
            }
            let want = (granted - sent).min(CHUNK as u64) as usize;
            let n = progress(file.read(&mut data[..want]))
                .await?
                .ok_or(close::FORMAT)?;
            if sent + n as u64 == length {
                progress(file.eof()).await?;
            }
            pull.send(Bytes::copy_from_slice(&data[..n]))
                .map_err(|_| close::CANCELLED)?;
            Ok::<_, u32>(n)
        };
        tokio::select! {
            biased;
            result=&mut route=>break result.unwrap(),
            result=next=> {
                let n=result?;
                sent+=n as u64;

            },
            _=tokio::time::sleep(STALL)=>return Err(close::TIME),
        }
    };
    drop(rx);
    // Never claim that a successful upload consumed an unread tail.
    let response = if response.status().is_success() && sent != length {
        StatusCode::BAD_REQUEST.into_response()
    } else {
        response
    };
    let (parts, mut body) = response.into_parts();
    let field = |name: &str| parts.headers.get(name)?.to_str().ok().map(str::to_owned);
    let bytes = match parts.headers.get(header::CONTENT_LENGTH) {
        Some(n) => Some(
            n.to_str()
                .ok()
                .and_then(|n| n.parse().ok())
                .ok_or(close::FORMAT)?,
        ),
        None => body.size_hint().exact(),
    };
    let answer = FileAnswer {
        bytes,
        kind: field("content-type"),
        headers: HEADERS
            .into_iter()
            .filter_map(|name| Some((name, field(name)?)))
            .collect(),
    };
    progress(file.answer(parts.status.as_u16(), &answer)).await?;
    let mut written = 0u64;
    while let Some(frame) = timeout(STALL, poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)))
        .await
        .map_err(|_| close::TIME)?
    {
        let data = frame
            .map_err(|_| close::CANCELLED)?
            .into_data()
            .map_err(|_| close::FORMAT)?;
        written = written.checked_add(data.len() as u64).ok_or(close::LIMIT)?;
        if bytes.is_some_and(|n| written > n) {
            return Err(close::FORMAT);
        }
        let mut left = &data[..];
        while !left.is_empty() {
            let n = pace.take(device, left.len().min(CHUNK)).await?;
            progress(file.write(&left[..n])).await?;
            left = &left[n..];
        }
    }
    if bytes.is_some_and(|n| n != written) {
        return Err(close::FORMAT);
    }
    Ok(())
}

async fn progress<T>(work: impl Future<Output = io::Result<T>>) -> Result<T, u32> {
    timeout(STALL, work)
        .await
        .map_err(|_| close::TIME)?
        .map_err(|_| close::CANCELLED)
}
