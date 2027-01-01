//! Present a PLAN result to the same rate controller that made the request.
//! Run even a query on the control worker: the caller may hold the session lock.
use super::{Active, Change, Live, Play, apply};
use nightjar_engine::{
    control::{ControlEvent, SendError},
    session::Shared,
};
use rubylight_protocol::rate_change::{Outcome, RateChangeRequest, RateChangeResult, Reason};
use std::sync::{Arc, atomic::Ordering};

impl Play {
    pub fn rate_change(
        &self,
        request: RateChangeRequest,
        session: Arc<Shared>,
    ) -> Result<(), SendError> {
        if !self.live.rate_change {
            return Err(SendError::Unsupported);
        }
        if !request.is_query() && !request.valid() {
            return Err(SendError::Invalid);
        }
        self.plans
            .try_send(Change::Rate(request, session))
            .map_err(|_| SendError::Stopped)
    }
}

pub(super) async fn change(
    live: &Live,
    active: &Active,
    request: RateChangeRequest,
    session: &Shared,
) {
    let p = &active.answer.plan.pictures[0];
    let mut result = RateChangeResult {
        serial: request.serial,
        bitrate_kbps: p.bitrate_kbps,
        fps_millihz: p.rate_millihz,
        bitrate: Outcome::UNCHANGED,
        fps: Outcome::UNCHANGED,
        own_kbps: if request.is_query() {
            p.bitrate_kbps
        } else {
            0
        },
    };
    if request.fps_millihz != 0 && request.fps_millihz != p.rate_millihz {
        result.fps = Outcome::refused(Reason::Disabled);
    }
    if request.bitrate_kbps != 0 && request.bitrate_kbps != p.bitrate_kbps {
        let mut plan = active.answer.plan.clone();
        plan.pictures[0].bitrate_kbps = request.bitrate_kbps;
        match apply(live, active, plan).await {
            Ok(answer) => {
                result.bitrate_kbps = answer.plan.pictures[0].bitrate_kbps;
                result.bitrate = if result.bitrate_kbps == request.bitrate_kbps {
                    Outcome::APPLIED
                } else {
                    Outcome::clamped(Reason::HostLimit)
                };
            }
            Err(_) => result.bitrate = Outcome::refused(Reason::Other),
        }
    }
    if !session.stopping.load(Ordering::Acquire) {
        session
            .listener
            .control_event(ControlEvent::RateChange(result));
    }
}
