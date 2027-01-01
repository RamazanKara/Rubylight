//! Clipboard HTTP bodies, sent and received as a running copy ([`RunningCopy`]) lets them go on.

use crate::{
    clipboard_service::transfer::{Access, Ended, RunningCopy},
    state::Shared,
    stream::clipboard_blobs::CopyProgress,
};
use axum::{
    body::{Body, Bytes, HttpBody},
    http::StatusCode,
};
use hyper::body::{Frame as HttpFrame, SizeHint};
use std::{
    pin::Pin,
    task::{Context, Poll, ready},
};

/// The body of a clipboard request or answer.
pub(super) struct Transfer {
    // Goes before the copy, which holds the turn to read a file.
    source: Body,
    copy: RunningCopy,
}

/// The answer to a body that failed: what [`Ended`] says, else 400.
pub(super) fn answer(error: &axum::Error) -> StatusCode {
    let mut cause = Some(error as &(dyn std::error::Error + 'static));
    while let Some(error) = cause {
        if let Some(Ended(error)) = error.downcast_ref() {
            return super::copy_status(error);
        }
        cause = error.source();
    }
    StatusCode::BAD_REQUEST
}

impl Transfer {
    pub(super) fn new(
        host: &Shared,
        device: &str,
        source: Body,
        progress: CopyProgress,
        upload: bool,
    ) -> Self {
        Self {
            source,
            copy: RunningCopy::new(host, device, progress, upload),
        }
    }

    pub(super) fn while_allowed(mut self, access: Access) -> Body {
        self.copy.while_allowed(access);
        Body::new(self)
    }

    pub(super) fn image(host: &Shared, device: &str, data: Bytes) -> Self {
        let progress = CopyProgress::new(data.len() as u64);
        Self::new(host, device, Body::from(data), progress, false)
    }
}

impl HttpBody for Transfer {
    type Data = Bytes;
    type Error = axum::Error;

    fn size_hint(&self) -> SizeHint {
        let mut hint = self.source.size_hint();
        let buffered = self.copy.buffered();
        if let Some(max) = hint.upper() {
            hint.set_upper(max.saturating_add(buffered));
        }
        hint.set_lower(hint.lower().saturating_add(buffered));
        hint
    }

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<HttpFrame<Bytes>, Self::Error>>> {
        let this = &mut *self;
        if let Err(ended) = this.copy.poll_access(cx) {
            return Poll::Ready(Some(Err(axum::Error::new(ended))));
        }
        if this.copy.is_empty() {
            let frame = match ready!(Pin::new(&mut this.source).poll_frame(cx)) {
                Some(Ok(frame)) => frame,
                other => return Poll::Ready(other),
            };
            match frame.into_data() {
                Ok(data) => this.copy.add(data),
                Err(other) => return Poll::Ready(Some(Ok(other))),
            }
        }
        this.copy
            .poll_slice(cx)
            .map(|slice| Some(Ok(HttpFrame::data(slice))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_service::transfer::{REFRESH, SHOW_AFTER, SLICE};
    use crate::state::test_support::Fixture;
    use butterpollo_input_policy::couch_menu::Shared as Overlay;
    use butterpollo_session::session::Role;
    use std::time::Instant;

    async fn read(body: &mut Body) -> Bytes {
        std::future::poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx))
            .await
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap()
    }

    #[tokio::test]
    async fn clipboard_pacing_uses_small_slices_even_when_unlimited() {
        let f = Fixture::new();
        let host = &f.host;
        let payload = Bytes::from(vec![18; SLICE * 5 + 7]);
        let limit = |value: &str| {
            host.config
                .write()
                .unwrap()
                .values
                .insert("file_transfer_stream_mbps".into(), value.into());
            host.file_transfers.clear_pacing_check_for_test();
        };
        limit("1");
        let mut stream = None;
        for rate in [None, Some(125_000), None] {
            if rate.is_some() {
                stream = Some(f.session(f.client(u32::MAX), Role::Stream));
                host.file_transfers.clear_pacing_check_for_test();
            } else if stream.is_some() {
                limit("0");
            }
            let mut body = Body::new(Transfer::image(host, "other device", payload.clone()));
            assert_eq!(body.size_hint().exact(), Some(payload.len() as u64));
            let first = read(&mut body).await;
            assert_eq!(first.len(), SLICE);
            assert_eq!(first.as_ptr(), payload.as_ptr());
            assert_eq!(host.file_transfers.pacer_rate_for_test(), rate);
            assert_eq!(
                body.size_hint().exact(),
                Some((payload.len() - SLICE) as u64)
            );
            if rate.is_none() {
                for expected in [SLICE, SLICE, SLICE, SLICE, 7] {
                    assert_eq!(read(&mut body).await.len(), expected);
                }
            }
        }
    }

    #[tokio::test]
    async fn clipboard_pacing_releases_the_read_slot_on_cancellation() {
        static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let f = Fixture::new();
        let len = 4 * SLICE;
        let copy = CopyProgress::new(len as u64);
        let body = Body::from(vec![42; len]);
        let stream = f.session(f.client(u32::MAX), Role::Stream);
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("file_transfer".into(), "true".into());
        let mut transfer = Transfer::new(&f.host, &stream.launch.client.uuid, body, copy, false)
            .while_allowed(Access {
                connection: f.connection(true),
                file: true,
                ticket: None,
                permit: Some(READS.try_acquire().unwrap()),
            });
        assert_eq!(read(&mut transfer).await.len(), SLICE);
        assert!(READS.try_acquire().is_err());
        stream.stop();
        tokio::time::sleep(REFRESH).await;
        assert!(
            std::future::poll_fn(|cx| Pin::new(&mut transfer).poll_frame(cx))
                .await
                .unwrap()
                .is_err()
        );
        drop(transfer);
        assert!(READS.try_acquire().is_ok());
    }

    #[tokio::test]
    async fn clipboard_pacing_stops_an_image_download_when_access_ends() {
        let f = Fixture::new();
        let stream = f.session(f.client(u32::MAX), Role::Stream);
        let mut body = Transfer::image(
            &f.host,
            &stream.launch.client.uuid,
            Bytes::from(vec![1; SLICE * 2]),
        )
        .while_allowed(Access {
            connection: f.connection(true),
            file: false,
            ticket: None,
            permit: None,
        });
        assert_eq!(read(&mut body).await.len(), SLICE);
        stream.stop();
        tokio::time::sleep(REFRESH).await;
        assert!(
            std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
                .await
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn clipboard_progress_survives_ticket_changes_and_clears_on_cancel() {
        let f = Fixture::new();
        let stream = f.session(f.client(u32::MAX), Role::Stream);
        let mut paste = CopyProgress::new(4 * SLICE as u64);
        paste.started -= SHOW_AFTER;
        paste.done = SLICE as u64;
        let next_ticket = paste.clone();
        let source = Body::from(vec![9; 3 * SLICE]);
        let mut body = Body::new(Transfer::new(
            &f.host,
            &stream.launch.client.uuid,
            source,
            paste,
            true,
        ));
        assert_eq!(read(&mut body).await.len(), SLICE);
        assert!(stream.couch_menu.frame().is_some());
        assert!(!Overlay::is_open(stream.couch_menu.load()));
        assert!(!next_ticket.update_due(Instant::now(), REFRESH));
        drop(body);
        assert!(stream.couch_menu.frame().is_none());
    }
}
