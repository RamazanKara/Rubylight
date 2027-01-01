//! A quit followed immediately by a launch can keep the virtual panel connected.
//! There is no primary helper, sleep assertion or published lease during this gap.

use super::*;

// Leave time in the owner command for retirement and a fresh display on failure.
pub(super) const RESIZE: Duration = Duration::from_millis(700);
const RELAUNCH: Duration = Duration::from_millis(250);

pub(super) struct Idle<P: Platform> {
    key: Identity,
    client: Identity,
    view: View,
    display: P::Display,
    until: Instant,
}

impl<P: Platform> Idle<P> {
    pub(super) fn new(key: Identity, client: Identity, live: Live<P>, now: Instant) -> Self {
        Self {
            key,
            client,
            view: live.view,
            display: live.native.display,
            until: now + RELAUNCH,
        }
    }

    fn retire(self, owner: &mut Owner<P>) {
        owner.retiring.push(Retiring {
            identity: self.key,
            id: self.view.id,
            serial: self.view.serial,
            phase: Retirement::Deferred {
                display: self.display,
                hold: None,
                until: owner.platform.now() + RETIRE_HOLD,
            },
        });
    }
}

impl<P: Platform> Owner<P> {
    pub(super) fn expire_idle(&mut self) {
        if let Some(idle) = self.idle.take() {
            if self.stopping || self.platform.now() >= idle.until || !self.platform.can_relaunch() {
                idle.retire(self);
            } else {
                self.idle = Some(idle);
            }
        }
    }

    pub(super) fn reclaim(
        &mut self,
        key: Identity,
        (client, device): (Option<Identity>, Option<Identity>),
        mode: Timing,
        look: Look,
    ) -> Option<View> {
        let idle = self.idle.take()?;
        let View { id, serial, .. } = idle.view;
        let reusable = idle.key == key
            && Some(idle.client) == client
            && idle.view.users == 0
            // Programs that run already would not learn of the other brightness.
            && idle.view.look.hdr == look.hdr
            && (!look.hdr || self.platform.has_hdr(id) == Some(true))
            && self.platform.now() < idle.until
            && self.platform.can_relaunch()
            && self.platform.online().is_ok_and(|list| {
                list.iter()
                    .any(|d| d.id == id && d.vendor == VENDOR && d.serial == serial)
            })
            && self.platform.visible(id)
            && self.shows(id, idle.view.mode, idle.view.look.dense);
        let Some(hold) = reusable.then(|| self.platform.hold().ok()).flatten() else {
            idle.retire(self);
            return None;
        };
        let native = Native {
            id,
            serial,
            display: idle.display,
            hold,
        };
        // The descriptor is fixed. apply replaces the sole timing and HiDPI setting,
        // exactly as it does on a new panel.
        let until = self.platform.now() + RESIZE;
        if (mode, look) != (idle.view.mode, idle.view.look)
            && let Err(error) = self
                .platform
                .apply(&native.display, mode, look)
                .and_then(|()| self.await_mode(&native, mode, look.dense, until))
        {
            tracing::warn!(%error, "recreating the virtual display after a refused mode change");
            self.retire(key, native);
            return None;
        }
        let reached = self.reached(id, mode, look);
        if reached.hdr != look.hdr {
            self.retire(key, native);
            return None;
        }
        let view = View {
            mode,
            look: reached,
            client,
            last: device,
            users: 1,
            ..idle.view
        };
        self.live.insert(key, Live::new(native, view, device));
        tracing::info!("reused the previous stream's virtual display");
        Some(view)
    }
}
