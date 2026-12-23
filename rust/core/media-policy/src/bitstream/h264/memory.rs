//! What an H.264 decoder keeps as references, followed from the slice headers
//! alone (H.264 8.2.4 and 8.2.5), for streams of whole frames with one layer.
//! Anything the standard forbids, or that this does not follow, is an error.
use super::super::rbsp::{Reader, Result, Unsupported, unescape, units};
use super::parse_sps;

/// Slice headers with their reference commands end long before this.
const HEADER_LIMIT: usize = 512;

#[derive(Clone, Copy)]
struct Sps {
    number_bits: u32,
    references: usize,
}

#[derive(Clone, Copy)]
struct Pps {
    sps: usize,
    active: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    frame: u64,
    number: i64,
    long: Option<u32>,
}

/// The reference pictures after a picture, and what the next one is read by.
#[derive(Clone, Debug, Default)]
pub struct State {
    kept: Vec<Kept>,
    number: i64,
    /// Long-term indexes allowed: MaxLongTermFrameIdx plus one.
    long_limit: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    ForgetShort(i64),
    ForgetLong(u32),
    ShortToLong(i64, u32),
    LimitLong(u32),
    KeepThis(u32),
}

/// `None` slides the window.
type Marking = Option<Vec<Command>>;

struct Slice {
    idr: bool,
    /// Only for a keyframe: it is a long-term reference itself.
    long: bool,
    number: i64,
    period: i64,
    references: usize,
    used: Vec<u64>,
    marking: Marking,
}

#[derive(Default)]
pub struct Memory {
    sps: Vec<Option<Sps>>,
    pps: Vec<Option<Pps>>,
    pub state: State,
}

impl Memory {
    pub fn holds(&self, frame: u64) -> bool {
        self.state
            .kept
            .iter()
            .any(|kept| kept.frame == frame && kept.long.is_some())
    }

    /// Decodes the headers of wire frame `frame` and returns the pictures it is predicted from.
    pub fn decode(&mut self, frame: u64, bytes: &[u8]) -> Result<Vec<u64>> {
        let mut first: Option<Slice> = None;
        for (start, end) in units(bytes) {
            let nal = &bytes[start..end];
            let Some(&head) = nal.first() else { continue };
            match head & 31 {
                7 => {
                    let (rbsp, _) = unescape(&nal[1..], usize::MAX);
                    let sps = parse_sps(&rbsp, true)?;
                    if sps.poc_type != 2 || sps.separate_colour_plane || !sps.frame_mbs_only? {
                        return Err(Unsupported("H.264 picture order or fields"));
                    }
                    self.sps.resize(self.sps.len().max(sps.id + 1), None);
                    self.sps[sps.id] = Some(Sps {
                        number_bits: sps.log2_max_frame_num,
                        references: sps.references.clamp(1, 16) as usize,
                    });
                }
                8 => {
                    let (rbsp, _) = unescape(&nal[1..], usize::MAX);
                    let (id, pps) = picture_parameter_set(&rbsp)?;
                    self.pps.resize(self.pps.len().max(id + 1), None);
                    self.pps[id] = Some(pps);
                }
                1 | 5 => {
                    let slice = self.slice(nal)?;
                    match &mut first {
                        None => first = Some(slice),
                        Some(first)
                            if (first.idr, first.long, first.number, &first.marking)
                                == (slice.idr, slice.long, slice.number, &slice.marking) =>
                        {
                            for frame in slice.used {
                                if !first.used.contains(&frame) {
                                    first.used.push(frame);
                                }
                            }
                        }
                        Some(_) => return Err(Unsupported("slices of one picture disagree")),
                    }
                }
                2..=4 | 14 | 20 => return Err(Unsupported("H.264 data partitions or layers")),
                _ => {}
            }
        }
        let slice = first.ok_or(Unsupported("no slice in the picture"))?;
        self.mark(frame, &slice)?;
        Ok(slice.used)
    }

    fn slice(&self, nal: &[u8]) -> Result<Slice> {
        if nal[0] & 0x60 == 0 {
            return Err(Unsupported("non-reference H.264 frame"));
        }
        let idr = nal[0] & 31 == 5;
        let (rbsp, _) = unescape(&nal[1..], HEADER_LIMIT);
        let mut reader = Reader::new(&rbsp);
        reader.ue()?;
        let predicted = match reader.ue()? % 5 {
            0 => true,
            2 => false,
            _ => return Err(Unsupported("H.264 slice type")),
        };
        let pps = reader.ue_max(255, "PPS id")? as usize;
        let pps = self.pps.get(pps).copied().flatten();
        let pps = pps.ok_or(Unsupported("slice before its PPS"))?;
        let sps = self.sps.get(pps.sps).copied().flatten();
        let sps = sps.ok_or(Unsupported("slice before its SPS"))?;
        let period = 1i64 << sps.number_bits;
        let number = i64::from(reader.bits(sps.number_bits)?);
        let mut slice = Slice {
            idr,
            long: false,
            number,
            period,
            references: sps.references,
            used: Vec::new(),
            marking: None,
        };
        if idr {
            if predicted || number != 0 {
                return Err(Unsupported("keyframe that is none"));
            }
            reader.ue()?;
            reader.skip(1)?;
            slice.long = reader.flag()?;
            return Ok(slice);
        }
        if number != (self.state.number + 1) % period {
            return Err(Unsupported("gap in frame_num"));
        }
        if predicted {
            let active = if reader.flag()? {
                reader.ue_max(31, "reference count")? + 1
            } else {
                pps.active
            };
            slice.used = self.references(&mut reader, number, period, active as usize)?;
        }
        if reader.flag()? {
            slice.marking = Some(commands(&mut reader, number)?);
        }
        Ok(slice)
    }

    /// A short-term picture's number as the current one counts it.
    fn wrapped(kept: &Kept, number: i64, period: i64) -> i64 {
        if kept.number > number {
            kept.number - period
        } else {
            kept.number
        }
    }

    /// The active reference list of a P slice.
    fn references(
        &self,
        reader: &mut Reader,
        number: i64,
        period: i64,
        active: usize,
    ) -> Result<Vec<u64>> {
        let kept = &self.state.kept;
        let mut short: Vec<_> = kept.iter().filter(|kept| kept.long.is_none()).collect();
        short.sort_by_key(|kept| -Self::wrapped(kept, number, period));
        let mut long: Vec<_> = kept.iter().filter(|kept| kept.long.is_some()).collect();
        long.sort_by_key(|kept| kept.long);
        let mut list: Vec<u64> = short.iter().chain(&long).map(|kept| kept.frame).collect();
        list.truncate(active);
        if reader.flag()? {
            let mut predicted = number;
            let mut at = 0;
            loop {
                let kind = reader.ue_max(3, "reference list command")?;
                if kind == 3 {
                    break;
                }
                let value = reader.ue()?;
                let found = if kind == 2 {
                    long.iter().find(|kept| kept.long == Some(value))
                } else {
                    let difference = i64::from(value) + 1;
                    let step = if kind == 0 { -difference } else { difference };
                    predicted = (predicted + step).rem_euclid(period);
                    let wanted = if predicted > number {
                        predicted - period
                    } else {
                        predicted
                    };
                    short
                        .iter()
                        .find(|kept| Self::wrapped(kept, number, period) == wanted)
                };
                let frame = found.ok_or(MISSING)?.frame;
                if at >= active {
                    return Err(Unsupported("too many reference list commands"));
                }
                list.insert(at.min(list.len()), frame);
                at += 1;
                let mut index = 0;
                list.retain(|other| {
                    index += 1;
                    index <= at || *other != frame
                });
                list.truncate(active);
            }
        }
        if list.len() < active {
            return Err(MISSING);
        }
        Ok(list)
    }

    fn mark(&mut self, frame: u64, slice: &Slice) -> Result<()> {
        let state = &mut self.state;
        let mut this = Kept {
            frame,
            number: slice.number,
            long: None,
        };
        state.number = slice.number;
        if slice.idr {
            state.kept.clear();
            state.long_limit = u32::from(slice.long);
            this.long = slice.long.then_some(0);
            state.kept.push(this);
            return Ok(());
        }
        for kept in state.kept.iter_mut().filter(|kept| kept.long.is_none()) {
            kept.number = Self::wrapped(kept, slice.number, slice.period);
        }
        let short = |kept: &Kept, number| kept.long.is_none() && kept.number == number;
        match &slice.marking {
            None => {
                if state.kept.len() >= slice.references {
                    let oldest = state.kept.iter().enumerate();
                    let oldest = oldest
                        .filter(|(_, kept)| kept.long.is_none())
                        .min_by_key(|(_, kept)| kept.number)
                        .ok_or(Unsupported("no short-term picture to forget"))?;
                    let oldest = oldest.0;
                    state.kept.remove(oldest);
                }
            }
            Some(commands) => {
                for command in commands {
                    let before = state.kept.len();
                    match *command {
                        Command::ForgetShort(number) => {
                            state.kept.retain(|kept| !short(kept, number));
                            if state.kept.len() == before {
                                return Err(MISSING);
                            }
                        }
                        Command::ForgetLong(index) => {
                            state.kept.retain(|kept| kept.long != Some(index));
                            if state.kept.len() == before {
                                return Err(MISSING);
                            }
                        }
                        Command::ShortToLong(number, index) => {
                            state.kept.retain(|kept| kept.long != Some(index));
                            let found = state.kept.iter_mut().find(|kept| short(kept, number));
                            found.ok_or(MISSING)?.long = Some(index);
                            if index >= state.long_limit {
                                return Err(OVER_LIMIT);
                            }
                        }
                        Command::LimitLong(limit) => {
                            state
                                .kept
                                .retain(|kept| kept.long.is_none_or(|index| index < limit));
                            state.long_limit = limit;
                        }
                        Command::KeepThis(index) => {
                            if index >= state.long_limit {
                                return Err(OVER_LIMIT);
                            }
                            state.kept.retain(|kept| kept.long != Some(index));
                            this.long = Some(index);
                        }
                    }
                }
            }
        }
        state.kept.push(this);
        if state.kept.len() > slice.references {
            return Err(Unsupported("more references than the SPS allows"));
        }
        // Wrapped numbers stay comparable with the next picture's.
        for kept in &mut state.kept {
            kept.number = kept.number.rem_euclid(slice.period);
        }
        Ok(())
    }
}

const MISSING: Unsupported = Unsupported("a reference that is not there");
const OVER_LIMIT: Unsupported = Unsupported("long-term index over the limit");

fn commands(reader: &mut Reader, number: i64) -> Result<Vec<Command>> {
    let mut commands = Vec::new();
    loop {
        let command = match reader.ue()? {
            0 => return Ok(commands),
            1 => Command::ForgetShort(number - i64::from(reader.ue()?) - 1),
            2 => Command::ForgetLong(reader.ue()?),
            3 => {
                let number = number - i64::from(reader.ue()?) - 1;
                Command::ShortToLong(number, reader.ue()?)
            }
            4 => Command::LimitLong(reader.ue()?),
            6 => Command::KeepThis(reader.ue()?),
            _ => return Err(Unsupported("memory command")),
        };
        if commands.len() == 32 {
            return Err(Unsupported("too many memory commands"));
        }
        commands.push(command);
    }
}

fn picture_parameter_set(rbsp: &[u8]) -> Result<(usize, Pps)> {
    let mut reader = Reader::new(rbsp);
    let id = reader.ue_max(255, "PPS id")? as usize;
    let sps = reader.ue_max(31, "SPS id")? as usize;
    reader.skip(2)?;
    if reader.ue()? != 0 {
        return Err(Unsupported("slice groups"));
    }
    let active = reader.ue_max(31, "reference count")? + 1;
    reader.ue()?;
    // B slices are refused, so only the first of these matters.
    let weighted = reader.flag()?;
    reader.skip(2)?;
    for _ in 0..3 {
        reader.se()?;
    }
    reader.skip(2)?;
    if weighted || reader.flag()? {
        return Err(Unsupported("weighted prediction or redundant pictures"));
    }
    Ok((id, Pps { sps, active }))
}
