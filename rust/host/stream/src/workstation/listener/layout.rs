//! Give Nightjar the windows that are open right now. A window that is still opening or
//! changing gets a moment. Without any window only this request is refused. The connection
//! with its sound, clipboard and files stays.

use super::*;
use butterpollo_session::workstation::supervisor::Application;
use std::collections::BTreeMap;

/// How long to wait for a window before a request is refused. A program often closes its
/// splash window a moment before the main one opens.
const WINDOW_SETTLE: Duration = Duration::from_secs(1);
const WINDOW_LOOK_INTERVAL: Duration = Duration::from_millis(50);
/// Nightjar keeps asking while no window is open. After this many refusals in a row, answer
/// at once, because nothing else on the connection is read while a request waits.
const SETTLING_REQUESTS: u8 = 3;

/// Nightjar's request for the current windows, from its arrival to the answer.
#[derive(Default)]
pub(super) struct LayoutRequest {
    waiting: Option<Waiting>,
    refused_in_a_row: u8,
}

struct Waiting {
    until: Instant,
    next_look: Instant,
}

impl LayoutRequest {
    pub(super) fn arrived(&mut self, now: Instant) {
        let settle = if self.refused_in_a_row < SETTLING_REQUESTS {
            WINDOW_SETTLE
        } else {
            Duration::ZERO
        };
        self.waiting = Some(Waiting {
            until: now + settle,
            next_look: now,
        });
    }

    pub(super) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub(super) fn look_due(&self, now: Instant) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|waiting| now >= waiting.next_look)
    }

    /// A look found no window. True if the request has waited long enough and is refused.
    pub(super) fn found_nothing(&mut self, now: Instant) -> bool {
        match &mut self.waiting {
            Some(waiting) if now < waiting.until => {
                waiting.next_look = now + WINDOW_LOOK_INTERVAL;
                false
            }
            Some(_) => {
                self.refused();
                true
            }
            None => false,
        }
    }

    pub(super) fn refused(&mut self) {
        self.waiting = None;
        self.refused_in_a_row = self.refused_in_a_row.saturating_add(1);
    }

    pub(super) fn answered(&mut self) {
        *self = Self::default();
    }
}

/// What the connection streams: one worker, application and sender for each window.
pub(super) struct Streams<'a, S: WindowSource<Encoded = AccessUnit> + Send + 'static> {
    pub workers: &'a mut Vec<FeedWorker<S>>,
    pub ids: &'a mut Vec<u64>,
    pub senders: &'a mut Vec<video::Sender>,
    pub audience: &'a mut Vec<(Viewer, Vec<video::Sender>)>,
}

/// What became of the streams after a look at the open windows.
pub(super) struct Arranged {
    /// There is a window to show.
    pub open: bool,
    /// Applications were added, removed or put in another order.
    pub changed: bool,
    /// Viewers have to subscribe again.
    pub viewers_cleared: bool,
    /// Why one of the listed windows did not open.
    pub unopened: Option<Cause>,
    /// Listed windows that aren't in the answer because they closed at both looks.
    pub left_out: Vec<u64>,
}

impl<S: WindowSource<Encoded = AccessUnit> + Send + 'static> Streams<'_, S> {
    /// Stream the windows that are open right now. One that closes while the others are opened
    /// is left out, because in the answer it would take their pictures along.
    pub(super) fn look<D: ChildDesktop>(
        &mut self,
        engine: &Engine<D>,
        m: &Attachment,
        open: &impl Fn(&mut Live<D>, Application) -> Result<Feed<S>, Cause>,
    ) -> Result<Arranged, Error> {
        let first = self.arrange(engine, m, open)?;
        if !first.open || self.drop_closed(engine).is_empty() {
            return Ok(first);
        }
        // It may be open again by now, or another window took its place. The others wait for
        // their pictures, so there is no third look.
        let second = self.arrange(engine, m, open)?;
        let left_out = self.drop_closed(engine);
        // A viewer must explicitly subscribe to the new layout.
        self.audience.clear();
        Ok(Arranged {
            open: !self.workers.is_empty(),
            changed: true,
            viewers_cleared: true,
            unopened: second.unopened,
            left_out,
        })
    }

    /// Let go of every window that closed or isn't allowed any more, and tell which ones.
    fn drop_closed<D: ChildDesktop>(&mut self, engine: &Engine<D>) -> Vec<u64> {
        let mut closed = Vec::new();
        for index in (0..self.workers.len()).rev() {
            let open = self.workers[index]
                .feed_mut()
                .is_some_and(|feed| feed.still_open(&*engine.live));
            if !open {
                closed.push(self.ids[index]);
                retire_worker(self.workers, self.ids, self.audience, index);
            }
        }
        if self.workers.is_empty() {
            self.senders.clear();
        }
        closed
    }

    /// Stream exactly the listed windows, in that order. A window that already streams is
    /// kept. One that closes or changes while it is opened is left out, and the next layout
    /// tries it again. If none is open, the current streams go on as they are.
    fn arrange<D: ChildDesktop>(
        &mut self,
        engine: &Engine<D>,
        m: &Attachment,
        open: &impl Fn(&mut Live<D>, Application) -> Result<Feed<S>, Cause>,
    ) -> Result<Arranged, Error> {
        // The list can fail as a whole while a window closes or changes.
        let listed = engine.windows(m).map(|(_, apps)| apps);
        let unlisted = listed
            .is_none()
            .then(|| "its windows can't be listed or aren't approved".to_owned());
        let apps = &listed.unwrap_or_default();
        let before = self.ids.clone();
        let mut windows = BTreeMap::new();
        let mut unopened = open_windows(engine, m, apps, &before, &mut windows, open)?.or(unlisted);
        if windows.is_empty() && !apps.iter().any(|app| before.contains(&app.id)) {
            return Ok(Arranged {
                open: false,
                changed: false,
                viewers_cleared: false,
                unopened,
                left_out: Vec::new(),
            });
        }
        let mut feeds = Vec::with_capacity(self.workers.len());
        let stalled = drain_workers(self.workers, &mut feeds, self.ids, self.audience);
        windows.extend(std::mem::take(self.ids).into_iter().zip(feeds));
        if stalled {
            unopened = open_windows(engine, m, apps, &[], &mut windows, open)?;
        }
        for app in apps {
            if let Some(feed) = windows.remove(&app.id) {
                self.workers.push(FeedWorker::new(feed));
                self.ids.push(app.id);
            }
        }
        let removed = !windows.is_empty();
        for mut closed in windows.into_values() {
            closed.retire();
        }
        let changed = *self.ids != before;
        let viewers_cleared = stalled || removed || (changed && !self.senders.is_empty());
        if viewers_cleared {
            // A viewer must explicitly subscribe to the new layout.
            self.audience.clear();
        }
        if self.workers.is_empty() {
            self.senders.clear();
        }
        Ok(Arranged {
            open: !self.workers.is_empty(),
            changed: changed || stalled,
            viewers_cleared,
            unopened,
            left_out: Vec::new(),
        })
    }

    /// Stop every window, so the next request opens them all again.
    pub(super) fn retire_all(&mut self) {
        self.senders.clear();
        for index in (0..self.workers.len()).rev() {
            retire_worker(self.workers, self.ids, self.audience, index);
        }
    }
}

/// Open the windows of `apps` that are neither in `streaming` nor in `windows` yet. Tells why one
/// of them did not open.
fn open_windows<D: ChildDesktop, S: WindowSource<Encoded = AccessUnit>>(
    engine: &Engine<D>,
    m: &Attachment,
    apps: &[Application],
    streaming: &[u64],
    windows: &mut BTreeMap<u64, Feed<S>>,
    open: &impl Fn(&mut Live<D>, Application) -> Result<Feed<S>, Cause>,
) -> Result<Option<Cause>, Error> {
    let mut live = engine.live.lock().map_err(|_| Error::Unavailable)?;
    if !live
        .workstation()
        .is_some_and(|s| s.validate_attachment(m).is_ok())
    {
        return Err(Error::Denied);
    }
    let mut unopened = None;
    for &app in apps {
        if streaming.contains(&app.id) || windows.contains_key(&app.id) {
            continue;
        }
        match open(&mut live, app) {
            Ok(feed) => {
                windows.insert(app.id, feed);
            }
            Err(cause) => {
                tracing::debug!(app_id = app.id, cause, "workstation window did not open");
                if !session_healthy(&mut live, m) {
                    return Err(Error::Unavailable);
                }
                unopened = Some(format!("window {} did not open, {cause}", app.id));
            }
        }
    }
    Ok(unopened)
}

/// Refuse the waiting request and nothing else.
pub(super) fn refuse(socket: &mut ServerTransport, m: &Attachment) {
    let _ = socket.respond(|tls, r, _| {
        // Only an authenticated request gets a refusal.
        tls.receive(&m.workspace_token(), m.generation, r)?;
        Err::<(), Error>(Error::Unavailable)
    });
}

/// Whether a refused request left the connection as it was. The transport closes on any
/// failure other than a refusal.
pub(super) fn survived<D: ChildDesktop>(
    engine: &Engine<D>,
    socket: &ServerTransport,
    m: &Attachment,
) -> bool {
    socket.connection_id().strong_count() > 0
        && engine
            .live
            .lock()
            .is_ok_and(|mut live| session_healthy(&mut live, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_gives_windows_time_to_open_until_it_was_refused_a_few_times() {
        let start = Instant::now();
        let mut request = LayoutRequest::default();
        assert!(!request.is_waiting() && !request.look_due(start));
        for _ in 0..SETTLING_REQUESTS {
            request.arrived(start);
            assert!(request.look_due(start));
            assert!(!request.found_nothing(start));
            assert!(request.is_waiting() && !request.look_due(start));
            assert!(request.look_due(start + WINDOW_LOOK_INTERVAL));
            assert!(request.found_nothing(start + WINDOW_SETTLE));
            assert!(!request.is_waiting());
        }
        request.arrived(start);
        assert!(request.found_nothing(start));

        // A window opened in the meantime, so the next change gets time again.
        request.arrived(start);
        request.answered();
        assert!(!request.is_waiting());
        request.arrived(start);
        assert!(!request.found_nothing(start));
    }
}
