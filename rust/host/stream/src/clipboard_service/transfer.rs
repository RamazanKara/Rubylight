//! A copy between the PC and a device while it runs: it shares the file-transfer pacer, shows its
//! progress over the stream, and ends within [`REFRESH`] once the device may not go on. At most one
//! slice is taken ahead, so a slow or cancelled paste never queues a whole file on the host.

use super::{CopyError, clipboard_device, image_access};
use crate::{
    state::Shared,
    stream::clipboard_blobs::{CLIPBOARD_BLOBS, CopyProgress},
    tls::Connection,
};
use butterpollo_input_policy::couch_menu::{Frame, Shared as Overlay};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};
use tokio::{sync::SemaphorePermit, time::Sleep};
use tokio_util::bytes::Bytes;

pub const SLICE: usize = 64 * 1024;
pub(crate) const SHOW_AFTER: Duration = Duration::from_millis(400);
pub(crate) const REFRESH: Duration = Duration::from_millis(250);

/// The bytes come from and go to whoever carries them: [`Self::poll_access`], then [`Self::add`] when
/// [`Self::is_empty`], then [`Self::poll_slice`].
pub struct RunningCopy {
    host: Shared,
    device: String,
    tail: Bytes,
    waiting: Option<Pin<Box<Sleep>>>,
    progress: CopyProgress,
    next_update: Instant,
    shown: Option<(Arc<Overlay>, Arc<Frame>)>,
    upload: bool,
    access: Option<Access>,
    /// When to check the access again, even while nothing arrives or the pacer holds a slice.
    tick: Option<Pin<Box<Sleep>>>,
}

/// What a running transfer must still have.
pub struct Access {
    pub connection: Connection,
    /// The clipboard's files or their list, rather than an image.
    pub file: bool,
    /// The part of a paste that an upload is for.
    pub ticket: Option<String>,
    /// Held as long as the transfer runs.
    pub permit: Option<SemaphorePermit<'static>>,
}

/// The device may not go on with this transfer, and why.
#[derive(Debug)]
pub struct Ended(pub CopyError);

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("clipboard access ended")
    }
}

impl std::error::Error for Ended {}

impl RunningCopy {
    pub(crate) fn new(host: &Shared, device: &str, progress: CopyProgress, upload: bool) -> Self {
        Self {
            host: host.clone(),
            device: device.to_owned(),
            tail: Bytes::new(),
            waiting: None,
            next_update: progress.started + SHOW_AFTER,
            progress,
            shown: None,
            upload,
            access: None,
            tick: None,
        }
    }

    pub fn while_allowed(&mut self, access: Access) {
        self.access = Some(access);
    }

    fn check(&self) -> Result<(), Ended> {
        let Some(access) = &self.access else {
            return Ok(());
        };
        let device = clipboard_device(&self.host, &access.connection, self.upload, access.file);
        if !matches!(device, Ok(id) if id == self.device) {
            return Err(Ended(CopyError::NotAllowed));
        }
        if !access.file {
            image_access(&self.host, self.progress.total).map_err(Ended)?;
        }
        // A newer copy, on either side, gives the older paste up.
        if let Some(ticket) = &access.ticket
            && CLIPBOARD_BLOBS
                .chunk_progress(&self.device, ticket)
                .is_err()
        {
            return Err(Ended(CopyError::NotFound));
        }
        Ok(())
    }

    /// Fails once the device may not go on. Wakes the task for the next check.
    pub fn poll_access(&mut self, cx: &mut Context<'_>) -> Result<(), Ended> {
        while self
            .tick
            .as_mut()
            .is_none_or(|tick| tick.as_mut().poll(cx).is_ready())
        {
            self.check()?;
            self.tick = Some(Box::pin(tokio::time::sleep(REFRESH)));
        }
        Ok(())
    }

    /// Whether everything that arrived was passed on.
    pub fn is_empty(&self) -> bool {
        self.tail.is_empty()
    }

    /// How many bytes arrived and were not passed on yet.
    pub fn buffered(&self) -> u64 {
        self.tail.len() as u64
    }

    pub fn add(&mut self, data: Bytes) {
        self.tail = data;
    }

    /// The next slice of what arrived, when the pacer lets it go.
    pub fn poll_slice(&mut self, cx: &mut Context<'_>) -> Poll<Bytes> {
        let count = self.tail.len().min(SLICE);
        if self.waiting.is_none() {
            let delay = self.host.file_transfers.pace(&self.host, count as u64);
            self.progress.arrived(delay);
            if !delay.is_zero() {
                self.waiting = Some(Box::pin(tokio::time::sleep(delay)));
            }
        }
        if let Some(wait) = &mut self.waiting {
            ready!(wait.as_mut().poll(cx));
            self.waiting = None;
        }
        self.progress.done += count as u64;
        self.update();
        Poll::Ready(self.tail.split_to(count))
    }

    fn update(&mut self) {
        let now = Instant::now();
        if now < self.next_update {
            return;
        }
        self.next_update = now + REFRESH;
        if !self.progress.update_due(now, REFRESH) {
            return;
        }
        let Some(stream) = crate::pc_access::own_streams(&self.host, &self.device)
            .into_iter()
            .next()
        else {
            return;
        };
        if let Some((old, frame)) = &self.shown
            && !Arc::ptr_eq(old, &stream.couch_menu)
        {
            old.progress(None, Some(frame));
            self.shown = None;
        }
        let Some(frame) = crate::couch_menu::clipboard_progress(
            &self.host,
            &stream,
            self.upload,
            self.progress.done,
            self.progress.total,
        ) else {
            return;
        };
        let frame = Arc::new(frame);
        if stream.couch_menu.progress(Some(frame.clone()), None) {
            self.shown = Some((stream.couch_menu.clone(), frame));
        }
    }
}

impl Drop for RunningCopy {
    fn drop(&mut self) {
        let Some((overlay, frame)) = self.shown.take() else {
            return;
        };
        if self.progress.done < self.progress.total && self.tail.is_empty() {
            // Bridge successive range requests. Never clear a newer transfer.
            let frame = Arc::downgrade(&frame);
            tokio::spawn(async move {
                tokio::time::sleep(SHOW_AFTER).await;
                if let Some(frame) = frame.upgrade() {
                    overlay.progress(None, Some(&frame));
                }
            });
        } else {
            overlay.progress(None, Some(&frame));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    #[tokio::test]
    async fn clipboard_progress_moves_off_an_earlier_monitor() {
        let f = Fixture::new();
        let device = f.client(u32::MAX);
        let monitor = f.session(device.clone(), Role::RemoteMonitor);
        let mut progress = CopyProgress::new(100);
        progress.started -= SHOW_AFTER;
        let mut copy = RunningCopy::new(&f.host, &device.uuid, progress, false);
        copy.update();
        assert!(monitor.couch_menu.frame().is_some());
        let game = f.session(device, Role::Stream);
        tokio::time::sleep(REFRESH).await;
        copy.update();
        assert!(monitor.couch_menu.frame().is_none());
        assert!(game.couch_menu.frame().is_some());
    }
}
