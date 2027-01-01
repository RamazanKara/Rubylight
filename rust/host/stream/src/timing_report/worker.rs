//! No worker or timer until Start. Discard, the deadline and loss of the
//! stream all disarm the tap independently of the paired connection.
use super::*;
use crate::state::Host;

pub(super) fn live(h: &Shared, j: &Job) -> bool {
    j.session.upgrade().is_some_and(|s| {
        !s.stopping()
            && !s.timing_report.disconnected.load(Acquire)
            && s.timing_report.attachment.load(Acquire) == j.status.attachment
            && h.sessions
                .lock()
                .unwrap()
                .active
                .get(&j.status.stream)
                .is_some_and(|current| Arc::ptr_eq(current, &s))
    })
}

pub(super) fn run(host: Weak<Host>, session: Arc<Session>, id: u64, window: capture::Window) {
    butterpollo_win_io::background_write::lower_current_thread();
    let mut meta = archive::Meta {
        connection: if session.launch.transport == Transport::Native {
            2
        } else {
            1
        },
        resumed: session.launch.options.resumes_game,
        ..Default::default()
    };
    let mut session = Some(session);
    let mut window = Some(window);
    let mut check = Instant::now();
    loop {
        let Some(h) = host.upgrade() else { return };
        let reports = &h.timing_reports;
        let mut jobs = reports.jobs.lock().unwrap();
        let Some(i) = jobs.iter().position(|j| j.status.handle == id) else {
            return;
        };
        let j = &mut jobs[i];
        let now = Instant::now();
        if j.stopped.is_some_and(|at| now >= at + PICKUP)
            || (now >= check && !granted(&h, &j.device, &j.cert))
        {
            jobs.remove(i);
            reports.notify();
            return;
        }
        if now >= check {
            check = now + Duration::from_secs(1);
        }
        if let Some(s) = &session {
            if now >= j.start + PICKUP {
                j.stop(j.start + PICKUP, 2);
            } else if !live(&h, j) {
                j.stop(now, 3);
            }
            let w = window.as_mut().unwrap();
            let at = j.stopped.unwrap_or(now);
            if let Some(reset) = j.reset.take() {
                w.reset.get_or_insert(reset);
            }
            w.collect(s, id, at, j.stopped.is_some());
            if j.status.origins.iter().ne(w.origins.iter()) {
                j.status.origins = w.origins.iter().copied().collect();
                reports.notify();
            }
            if j.stopped.is_some() {
                let key = |(_, r): &(i64, rubylight_native_api::timing_report::Host)| {
                    (r.segment, r.picture)
                };
                j.status.first = w.rows.front().map(key);
                j.status.last = w.rows.back().map(key);
                meta.elapsed = (at - j.start).as_micros() as i64;
                meta.overflow = s.timing_report.lost();
                meta.stop = j.status.stop;
                session = None;
                j.status.phase = if j.status.consent == Some(true) {
                    Phase::Waiting
                } else {
                    j.status.partial = if j.status.consent == Some(false) {
                        2
                    } else {
                        1
                    };
                    Phase::Preparing
                };
                reports.notify();
            }
        }
        if j.status.phase == Phase::Preparing {
            let upload = j.upload.take();
            meta.partial = j.status.partial;
            #[cfg(test)]
            {
                meta.fail_allocation = std::mem::take(&mut j.fail_allocation);
            }
            drop(jobs);
            drop(h);
            let result = archive::build(window.as_ref().unwrap(), upload.as_ref(), meta);
            let Some(h) = host.upgrade() else { return };
            let mut jobs = h.timing_reports.jobs.lock().unwrap();
            let Some(j) = jobs.iter_mut().find(|j| j.status.handle == id) else {
                return;
            };
            match result {
                Ok(bytes) => {
                    j.bytes = bytes;
                    j.status.phase = Phase::Ready;
                    window = None;
                }
                Err(_) => {
                    j.upload = upload;
                    j.status.phase = Phase::Failed;
                }
            }
            h.timing_reports.notify();
            continue;
        }
        let wait = if j.stopped.is_none() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(1)
        };
        drop(jobs);
        drop(h);
        thread::park_timeout(wait);
    }
}
