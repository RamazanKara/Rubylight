//! What the stand-in runtime writes when it is told which references to keep and use: HEVC
//! headers as an Intel chip writes them (its parameter sets, recorded from UHD Graphics), with the
//! rest of each picture made up. It can go wrong in every way a driver might.

use super::*;
use std::cell::RefCell;

const HEVC: &[u8] = include_bytes!(
    "../../../../../../core/media-policy/src/bitstream/fixtures/intel-hevc-repair.bin"
);

/// One picture as it was really made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::qsv) struct Made {
    /// The runtime's own count since it opened.
    pub order: u32,
    /// The one picture it is predicted from.
    pub from: Option<u32>,
    pub references: u16,
    /// It came with a list of references.
    pub listed: bool,
}

thread_local! {
    static MADE: RefCell<Vec<Made>> = const { RefCell::new(Vec::new()) };
}

/// The pictures made since the last call, sent or not.
pub(in crate::qsv) fn made() -> Vec<Made> {
    MADE.take()
}

#[derive(Clone, Copy)]
struct Kept {
    order: u32,
    number: u32,
    slot: Option<u16>,
}

#[derive(Default)]
pub(super) struct Stream {
    kept: Vec<Kept>,
    order: u32,
    /// Pictures since the keyframe.
    number: u32,
    repairs: u32,
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, count: u32, value: u32) {
        self.0
            .extend((0..count).rev().map(|at| (value >> at) & 1 == 1));
    }
    fn ue(&mut self, value: u32) {
        let length = 32 - (value + 1).leading_zeros();
        self.put(length - 1, 0);
        self.put(length, value + 1);
    }
    /// A unit with this header and content, some picture data behind it.
    fn unit(mut self, header: &[u8]) -> Vec<u8> {
        self.put(1, 1);
        while !self.0.len().is_multiple_of(8) {
            self.put(1, 0);
        }
        let mut unit = [&[0, 0, 1], header].concat();
        let mut zeros = 0;
        let bytes = self.0.chunks(8);
        let bytes = bytes.map(|byte| {
            byte.iter()
                .fold(0, |value, bit| (value << 1) | u8::from(*bit))
        });
        for byte in bytes.chain([0x5a; 24]) {
            if zeros >= 2 && byte <= 3 {
                unit.push(3);
                zeros = 0;
            }
            unit.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        unit
    }
}

/// The parameter sets at the start of the recording.
fn parameter_sets() -> &'static [u8] {
    let mut at = 0;
    loop {
        let start = at + 3;
        if (HEVC[start] >> 1) & 63 < 32 {
            return &HEVC[..at];
        }
        let next = HEVC[start..].windows(3).position(|at| at == [0, 0, 1]);
        at = start + next.unwrap();
    }
}

impl Stream {
    /// Init and Reset count from zero again.
    pub(super) fn begin(&mut self) {
        self.order = 0;
        self.number = 0;
        self.kept.clear();
    }

    /// A picture of an encoder with one reference, which is always the one before.
    pub(super) fn plain(&mut self, idr: bool, references: u16) {
        let made = Made {
            order: self.order,
            from: (!idr).then(|| self.order.saturating_sub(1)),
            references,
            listed: false,
        };
        MADE.with_borrow_mut(|all| all.push(made));
        self.order += 1;
    }

    pub(super) fn picture(
        &mut self,
        mode: Mode,
        params: &mfxVideoParam,
        idr: bool,
        list: Option<&mfxExtAVCRefListCtrl>,
        surface_order: u32,
    ) -> std::result::Result<Vec<u8>, mfxStatus> {
        // SAFETY: Init stored parameters of an encoder.
        let codec = unsafe { params.__bindgen_anon_1.mfx.CodecId };
        assert_eq!(codec, config::codec_id(1).unwrap(), "only for HEVC");
        let order = self.order;
        self.order += 1;
        let named = |entries: &[mfxExtAVCRefListCtrl__bindgen_ty_1]| {
            let order = entries[0].FrameOrder;
            (order != MFX_FRAMEORDER_UNKNOWN as u32).then_some(order)
        };
        let from = list.and_then(|list| named(&list.PreferredRefList));
        let forget = list.and_then(|list| named(&list.RejectedRefList));
        let mut keep = list
            .filter(|list| named(&list.LongTermRefList).is_some())
            .map(|list| list.LongTermRefList[0].LongTermIdx);
        if let Some(list) = list {
            let own = named(&list.LongTermRefList).is_none_or(|kept| kept == order);
            let known = forget.is_none() || (from.is_some() && forget != from);
            if surface_order != order || !own || !known || list.NumRefIdxL0Active != 1 {
                return Err(mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR);
            }
        }
        let repair = !idr && from.is_some_and(|from| from + 1 != order);
        self.repairs += u32::from(repair);
        if repair && mode == Mode::RepairFails {
            return Err(mfxStatus_MFX_ERR_DEVICE_FAILED);
        }
        if mode == Mode::IgnoresMark {
            keep = None;
        }
        let ignored = repair
            && (mode == Mode::IgnoresReference
                || (mode == Mode::IgnoresReferenceOnce && self.repairs == 1));
        let from = from.filter(|_| !ignored);
        let unreadable =
            !idr && (mode == Mode::Unreadable || (repair && mode == Mode::UnreadableRepair));
        if idr {
            self.kept.clear();
            self.number = 0;
        } else {
            self.number += 1;
        }
        if repair && mode == Mode::OtherCommand {
            self.kept.retain(|kept| Some(kept.order) == from);
        }
        let (used, unit) = self.write(order, idr, from, forget, unreadable);
        self.kept.push(Kept {
            order,
            number: self.number,
            slot: keep,
        });
        MADE.with_borrow_mut(|made| {
            made.push(Made {
                order,
                from: used,
                references: references(params),
                listed: list.is_some(),
            });
        });
        let sets = if idr { parameter_sets() } else { &[] };
        Ok([sets, &unit].concat())
    }

    /// Keeps up to four pictures whatever their slots are, and drops the oldest unless it is told
    /// which one to forget.
    fn write(
        &mut self,
        order: u32,
        idr: bool,
        from: Option<u32>,
        forget: Option<u32>,
        unreadable: bool,
    ) -> (Option<u32>, Vec<u8>) {
        let mut bits = Bits::default();
        bits.put(1, 1);
        if idr {
            bits.put(1, 0);
            bits.ue(0);
            bits.ue(2);
            return (None, bits.unit(&[20 << 1, 1]));
        }
        self.kept.retain(|kept| Some(kept.order) != forget);
        while self.kept.len() > 4 {
            let short = self.kept.iter().position(|kept| kept.slot.is_none());
            self.kept.remove(short.unwrap_or(0));
        }
        let wished = self.kept.iter().find(|kept| Some(kept.order) == from);
        let used = wished.or(self.kept.last()).unwrap().order;
        assert!(used < order);
        bits.ue(0);
        bits.ue(0);
        bits.put(6, self.number % 64);
        bits.put(2, 0);
        let newest_first = || self.kept.iter().rev();
        let short = || newest_first().filter(|kept| kept.slot.is_none());
        let long = || newest_first().filter(|kept| kept.slot.is_some());
        bits.ue(short().count() as u32);
        bits.ue(0);
        let mut before = self.number;
        for kept in short() {
            bits.ue(before - kept.number - 1);
            bits.put(1, (kept.order == used).into());
            before = kept.number;
        }
        bits.ue(long().count() as u32);
        for kept in long() {
            bits.put(6, kept.number % 64);
            bits.put(1, (kept.order == used).into());
            bits.put(1, 0);
        }
        // Temporal prediction, no override, no difference for list 1, the first list, five
        // candidates, no quantizer change, no filter override.
        bits.put(7, 0b100_1110);
        let kind = if unreadable { 2 } else { 1 };
        (Some(used), bits.unit(&[kind << 1, 1]))
    }
}
