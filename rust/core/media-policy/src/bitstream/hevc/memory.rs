//! What an HEVC decoder keeps as references, followed from the slice headers
//! alone (H.265 8.3.1 and 8.3.2), for streams of one layer that begin again
//! only with an IDR picture. A picture predicted from one that is not there is
//! an error; one that is only listed may be missing, as the standard has it.
use super::super::rbsp::{Reader, Result, Unsupported, ceil_log2, unescape, units};
use super::{
    HEADER_LIMIT, Pps, Rps, Sps, picture_parameter_set, sequence_parameter_set, short_term_set_into,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    frame: u64,
    order: i64,
}

/// The reference pictures after a picture, and what the next one is read by.
#[derive(Clone, Debug, Default)]
pub struct State {
    kept: Vec<Kept>,
    /// The order of prevTid0Pic; `None` before the first keyframe.
    previous: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Slice {
    order: i64,
    /// Listed pictures that are there, and whether this one is predicted from them.
    listed: Vec<(Kept, bool)>,
    follows: bool,
}

#[derive(Default)]
pub struct Memory {
    sps: Vec<Option<Sps>>,
    pps: Vec<Option<Pps>>,
    pub state: State,
}

impl Memory {
    pub fn holds(&self, frame: u64) -> bool {
        self.state.kept.iter().any(|kept| kept.frame == frame)
    }

    /// The orders of the pictures kept here and not in `other`.
    pub fn beyond(&self, other: &Self) -> Vec<i64> {
        let kept = self.state.kept.iter();
        let beyond = kept.filter(|kept| !other.holds(kept.frame));
        beyond.map(|kept| kept.order).collect()
    }

    /// Decodes the headers of wire frame `frame` and returns the pictures it is predicted from.
    pub fn decode(&mut self, frame: u64, bytes: &[u8]) -> Result<Vec<u64>> {
        let mut first: Option<Slice> = None;
        for (start, end) in units(bytes) {
            let nal = &bytes[start..end];
            if nal.len() < 3 {
                continue;
            }
            match (nal[0] >> 1) & 63 {
                kind @ 0..=31 => {
                    let Some(slice) = self.slice(kind, nal)? else {
                        continue;
                    };
                    if *first.get_or_insert_with(|| slice.clone()) != slice {
                        return Err(Unsupported("slices of one picture disagree"));
                    }
                }
                33 => {
                    let (rbsp, _) = unescape(&nal[2..], usize::MAX);
                    let (id, sps, _) = sequence_parameter_set(&rbsp)?;
                    self.sps.resize_with(self.sps.len().max(id + 1), || None);
                    self.sps[id] = Some(sps);
                }
                34 => {
                    let (rbsp, _) = unescape(&nal[2..], usize::MAX);
                    let (id, pps) = picture_parameter_set(&rbsp)?;
                    self.pps.resize_with(self.pps.len().max(id + 1), || None);
                    self.pps[id] = Some(pps);
                }
                _ => {}
            }
        }
        let slice = first.ok_or(Unsupported("no slice in the picture"))?;
        let state = &mut self.state;
        state.kept.clear();
        state
            .kept
            .extend(slice.listed.iter().map(|(kept, _)| *kept));
        state.kept.push(Kept {
            frame,
            order: slice.order,
        });
        if slice.follows {
            state.previous = Some(slice.order);
        }
        let used = slice.listed.iter().filter(|(_, used)| *used);
        Ok(used.map(|(kept, _)| kept.frame).collect())
    }

    /// `None` for a dependent slice segment, which has no header of its own.
    fn slice(&self, kind: u8, nal: &[u8]) -> Result<Option<Slice>> {
        if nal[0] & 1 != 0 || nal[1] != 1 {
            return Err(Unsupported("layered HEVC"));
        }
        let idr = kind == 19 || kind == 20;
        if !idr && kind > 1 {
            return Err(Unsupported("HEVC slice type"));
        }
        let (rbsp, _) = unescape(&nal[2..], HEADER_LIMIT);
        let mut reader = Reader::new(&rbsp);
        let first = reader.flag()?;
        if idr {
            reader.skip(1)?;
        }
        let pps = reader.ue_max(63, "PPS id")? as usize;
        let pps = self.pps.get(pps).and_then(Option::as_ref);
        let pps = pps.ok_or(Unsupported("slice before its PPS"))?;
        let sps = self.sps.get(pps.sps).and_then(Option::as_ref);
        let sps = sps.ok_or(Unsupported("slice before its SPS"))?;
        if !first {
            if pps.dependent_slices && reader.flag()? {
                return Ok(None);
            }
            reader.skip(sps.address_bits as usize)?;
        }
        if idr {
            return Ok(Some(Slice {
                order: 0,
                listed: Vec::new(),
                follows: true,
            }));
        }
        reader.skip(pps.extra_bits)?;
        reader.ue_max(2, "slice type")?;
        if pps.output_flag {
            reader.skip(1)?;
        }
        if sps.separate_colour_plane {
            reader.skip(2)?;
        }
        let previous = self.state.previous;
        let previous = previous.ok_or(Unsupported("picture before a keyframe"))?;
        let period = 1i64 << sps.lsb_bits;
        // The value nearest the previous picture; half a period away counts as ahead.
        let low = i64::from(reader.bits(sps.lsb_bits)?);
        let ahead = (low - previous).rem_euclid(period);
        let order = if ahead > period / 2 {
            previous + ahead - period
        } else {
            previous + ahead
        };
        let mut own = Rps::default();
        let short_term = if reader.flag()? {
            let index = reader.bits(ceil_log2(sps.sets.len() as u32))? as usize;
            sps.sets
                .get(index)
                .ok_or(Unsupported("short-term set index"))?
        } else {
            let count = sps.sets.len();
            short_term_set_into(&mut reader, count, count, &sps.sets, &mut own)?;
            &own
        };
        let kept = &self.state.kept;
        let mut listed = Vec::new();
        let mut list = |found: Option<Kept>, used: bool| match found {
            Some(kept) => {
                listed.push((kept, used));
                Ok(())
            }
            None if used => Err(Unsupported("a reference that is not there")),
            None => Ok(()),
        };
        for &(delta, used) in short_term.deltas() {
            let wanted = order + i64::from(delta);
            list(kept.iter().find(|kept| kept.order == wanted).copied(), used)?;
        }
        if sps.long_term {
            let mut cycles = 0;
            for index in 0..reader.ue_max(32, "long-term pictures")? {
                let low = i64::from(reader.bits(sps.lsb_bits)?);
                let used = reader.flag()?;
                let whole = reader.flag()?;
                if whole {
                    let more = i64::from(reader.ue_max(1 << 24, "MSB cycle")?);
                    cycles = if index == 0 { more } else { cycles + more };
                }
                let named = |kept: &&Kept| {
                    if whole {
                        kept.order == order - order.rem_euclid(period) - cycles * period + low
                    } else {
                        kept.order.rem_euclid(period) == low
                    }
                };
                let mut found = kept.iter().filter(named);
                let one = found.next().copied();
                if found.next().is_some() {
                    return Err(Unsupported("long-term reference not unique"));
                }
                list(one, used)?;
            }
        }
        Ok(Some(Slice {
            order,
            listed,
            // TRAIL_N: later pictures do not count from it.
            follows: kind == 1,
        }))
    }
}
