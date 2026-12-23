//! Repairs a loss from an older picture the client still has, instead of with a keyframe.
//!
//! The encoder keeps a few long-term references and is told with every picture which one to
//! predict from: the picture before, or after a loss a kept one the client decoded. Intel's
//! runtime may ignore such a wish without a word (its HEVC encoder drops the oldest kept picture
//! when it is not told to forget one for each new one, and then predicts from a lost one), so
//! every picture's header is read before it is sent ([`ClientView`]). One the client could not
//! decode is thrown away and the same picture encoded again as a keyframe, which is what every
//! loss got before; after the second one this encoder repairs nothing any more.
//!
//! Only for clients that report lost pictures: for all others nothing here runs. How the pictures
//! are named follows Intel's documentation, "Long-term reference frame" and "Reference list
//! selection": <https://intel.github.io/libvpl/>.

use super::{config::Wishes, session::RawFrame};
use crate::frame_pool;
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    bitstream::{ClientView, RepairHeaders, Unsupported, h264_reference_recovery_into},
    encoder_policy,
    ltr::{Counter, Plan, References, Repair},
    rtsp::Negotiated,
};

/// The keyframe and two that are renewed in turn: with only one of those, a loss is often reported
/// after it was renewed.
const KEPT: usize = 3;

/// The reference pictures to ask the encoder for, if this client and the settings allow repairs.
/// `amd_ltr_frames = 0` turns them off here as well.
pub(super) fn references(stream: &Negotiated, tuning: &Config) -> Option<u32> {
    if stream.codec > 1 {
        return None;
    }
    let kept = encoder_policy::amf_ltr_frames(tuning, stream).min(KEPT);
    (kept >= 2).then_some(kept as u32 + 1)
}

/// A picture the encoder keeps: its wire frame number and the encoder's own count.
#[derive(Clone, Copy)]
struct Kept {
    frame: u64,
    order: u32,
}

struct Way {
    references: References,
    headers: RepairHeaders,
    view: ClientView,
    /// What each slot holds in the encoder, whether or not the client has it.
    slots: [Option<Kept>; KEPT],
}

pub(super) struct Repairs {
    way: Option<Way>,
    codec: u8,
    next_frame: u64,
    /// Pictures that were not what was asked for.
    wrong: u32,
    /// The encoder dropped a picture it was to keep, and the log says so.
    dropped: bool,
}

/// What is asked of the encoder with one picture.
pub(super) struct Ask {
    plan: Plan,
    order: u32,
    keyframe: bool,
}

/// What a picture that is sent is for the client.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Role {
    pub(super) repair: bool,
    pub(super) kept: bool,
}

/// The client could not decode this picture: it needs a keyframe in its place.
#[derive(Debug)]
pub(super) struct NeedsKeyframe;

impl Repairs {
    /// `references`: how many the encoder has.
    pub(super) fn new(codec: u8, references: u32) -> Self {
        let mut repairs = Self {
            way: None,
            codec,
            next_frame: 1,
            wrong: 0,
            dropped: false,
        };
        repairs.begin(references);
        repairs
    }

    /// Another encoder goes on in the same stream, with a keyframe.
    pub(super) fn begin(&mut self, references: u32) {
        let kept = (references as usize).saturating_sub(1).min(KEPT);
        self.way = (|| {
            if kept < 2 || self.wrong >= 2 {
                return None;
            }
            let mut references =
                References::new(kept, Counter::for_codec(self.codec)).filling_first();
            // The rate control holds a repair to the size of any other picture, however old its
            // reference is.
            references.repair_whatever_it_costs();
            Some(Way {
                references,
                headers: RepairHeaders::for_codec(self.codec)?,
                view: ClientView::for_codec(self.codec)?,
                slots: [None; KEPT],
            })
        })();
    }

    pub(super) fn on(&self) -> bool {
        self.way.is_some()
    }

    pub(super) fn pending(&self) -> bool {
        self.way
            .as_ref()
            .is_some_and(|way| way.references.invalidation_pending())
    }

    pub(super) fn set_next_frame(&mut self, frame: u64) {
        self.next_frame = frame.max(1);
    }

    pub(super) fn acknowledge(&mut self, repair: &Repair) {
        if let Some(way) = &mut self.way {
            way.references.acknowledge_all(repair);
        }
    }

    /// The client lost wire frames `first..=last`. False asks for a keyframe.
    pub(super) fn invalidate(&mut self, first: u64, last: u64) -> bool {
        let Some(way) = &mut self.way else {
            return false;
        };
        let view = &way.view;
        if way.references.keep(|frame| view.kept(frame)) && !self.dropped {
            self.dropped = true;
            tracing::warn!(
                "Intel Quick Sync does not keep every picture it is asked to; a loss may need a keyframe"
            );
        }
        way.references.invalidate(first, last)
    }

    /// What to ask for with the next picture, the encoder's number `order`.
    pub(super) fn ask(&self, keyframe: bool, order: u32) -> Option<(Ask, Wishes)> {
        let way = self.way.as_ref()?;
        let mut plan = way.references.plan(self.next_frame, keyframe);
        let previous = (!keyframe).then(|| order.checked_sub(1)).flatten();
        let held = |slot: Option<usize>| slot.and_then(|slot| way.slots[slot]);
        let mut forget = held(plan.mark).map(|kept| kept.order);
        if !keyframe && forget.is_some() && forget == previous {
            // Never forget the picture this one is predicted from: the slot waits for its next turn.
            plan.mark = None;
            forget = None;
        }
        let wishes = Wishes {
            from: held(plan.reference).map(|kept| kept.order).or(previous),
            // H.264 replaces a slot by its number. Told to forget a picture, it would count back to
            // it with commands that a client which lost one cannot follow.
            forget: forget.filter(|_| self.codec == 1 && !keyframe),
            keep: plan.mark.map(|slot| (order, slot as u16)),
        };
        let ask = Ask {
            plan,
            order,
            keyframe,
        };
        Some((ask, wishes))
    }

    /// Reads the picture that came of `ask` and makes it what the client must get.
    pub(super) fn take(
        &mut self,
        ask: Option<Ask>,
        raw: &mut RawFrame,
        headroom: usize,
    ) -> Result<Role, NeedsKeyframe> {
        let (Some(way), Some(ask)) = (&mut self.way, ask) else {
            self.next_frame += 1;
            return Ok(Role::default());
        };
        let mut plan = ask.plan;
        if raw.idr && !ask.keyframe {
            // The encoder's own idea. It keeps no picture unasked.
            plan = way.references.plan(self.next_frame, true);
            way.slots = [None; KEPT];
        }
        match way.read(self.next_frame, &plan, raw, headroom) {
            Ok(rewritten) => {
                way.accept(self.next_frame, &plan, ask, raw);
                if let Some(rewritten) = rewritten {
                    frame_pool::give(std::mem::replace(&mut raw.bytes, rewritten));
                }
                self.next_frame += 1;
                Ok(Role {
                    repair: plan.after_invalidation,
                    kept: plan.mark.is_some(),
                })
            }
            // By itself it is right for every client.
            Err(error) if raw.idr => {
                self.stop(&error);
                self.next_frame += 1;
                Ok(Role::default())
            }
            Err(error) => {
                self.wrong += 1;
                // Nothing was lost so far, so this is about how the encoder writes.
                if plan.skipped == 0 || self.wrong >= 2 {
                    self.stop(&error);
                } else {
                    tracing::warn!(
                        %error,
                        frame = self.next_frame,
                        "Intel Quick Sync did not repair a loss as asked; the picture is encoded again as a keyframe"
                    );
                }
                Err(NeedsKeyframe)
            }
        }
    }

    /// No more repairs, whatever `error` was.
    pub(super) fn stop(&mut self, error: &dyn std::fmt::Display) {
        self.way = None;
        self.wrong = self.wrong.max(2);
        tracing::warn!(
            %error,
            frame = self.next_frame,
            "Intel Quick Sync does not repair losses as asked; from now on this encoder answers each with a keyframe"
        );
    }
}

impl Way {
    /// The bytes to send, if other than the encoder's.
    fn read(
        &mut self,
        frame: u64,
        plan: &Plan,
        raw: &RawFrame,
        headroom: usize,
    ) -> Result<Option<Vec<u8>>, Unsupported> {
        if let Some(first) = self.references.repairing_from()
            && !raw.idr
            && !self.view.missed(first)
        {
            return Err(Unsupported("the loss is too long ago"));
        }
        let sent = self.rewritten(plan.skipped, raw, headroom)?;
        let named = plan.reference.and_then(|slot| self.slots[slot]);
        self.view.picture(
            frame,
            &raw.bytes,
            sent.as_deref().unwrap_or(&raw.bytes),
            named.map(|kept| kept.frame),
        )?;
        Ok(sent)
    }

    fn rewritten(
        &mut self,
        skipped: u64,
        raw: &RawFrame,
        headroom: usize,
    ) -> Result<Option<Vec<u8>>, Unsupported> {
        let bytes = &raw.bytes;
        let changes = match &mut self.headers {
            RepairHeaders::H264(numbers) => numbers.plan_rewrite(bytes, skipped)? || raw.idr,
            RepairHeaders::Hevc(order) => {
                order.leave_out(self.view.lost_orders());
                order.plan_rewrite(bytes)?
            }
        };
        if !changes {
            return Ok(None);
        }
        let mut sent = frame_pool::take(bytes.len().saturating_add(64 + headroom));
        match &mut self.headers {
            RepairHeaders::H264(_) if raw.idr => h264_reference_recovery_into(bytes, &mut sent),
            RepairHeaders::H264(numbers) => numbers.apply_planned_into(bytes, &mut sent)?,
            RepairHeaders::Hevc(order) => order.apply_planned_into(bytes, &mut sent)?,
        }
        Ok(Some(sent))
    }

    fn accept(&mut self, frame: u64, plan: &Plan, ask: Ask, raw: &RawFrame) {
        self.references.accepted(frame, plan);
        self.references.encoded(raw.idr, raw.bytes.len());
        if raw.idr {
            self.slots = [None; KEPT];
        }
        if let Some(slot) = ask.plan.mark.filter(|_| ask.keyframe || !raw.idr) {
            self.slots[slot] = Some(Kept {
                frame,
                order: ask.order,
            });
        }
    }
}

#[cfg(test)]
mod tests;
