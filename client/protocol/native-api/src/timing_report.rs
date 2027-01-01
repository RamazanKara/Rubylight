//! Timing report v1. The transfer and the archive have the same closed numeric
//! vocabulary. Never forward a CSV line, JSON object or a device label.
use serde::{Deserialize, Serialize};
use std::fmt::Write;

pub const MAJOR: u8 = 1;
pub const WINDOW_US: i64 = 120_000_000;
pub const DEADLINE_US: i64 = 1_800_000_000;
pub const MAX_PICTURES: usize = 120 * 480;
pub const MAX_SECONDS: usize = 121;
pub const MAX_CLOCKS: usize = 480;
pub const PICTURE_BYTES: usize = 15 << 18;
pub const ZIP_BYTES: usize = 8 << 20;
pub const CHUNK_ROWS: usize = 64;
const STAMP: (i64, i64) = (-2_000_000, DEADLINE_US + 10_000_000);
const COUNT: (i64, i64) = (0, u32::MAX as i64);
const CODE: (i64, i64) = (0, 255);
const FLAG: (i64, i64) = (0, 1);
const SEGMENT: (i64, i64) = (0, 65535);

macro_rules! row {
    ($name:ident { $($required:ident : $bound:expr),+ } $($field:ident : $range:expr),*) => {
        #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $required:i64,)+
            $(#[serde(skip_serializing_if="Option::is_none")]
            pub $field:Option<i64>,)*
        }
        impl $name {
            #[cfg(test)]
            #[allow(dead_code)]
            fn maximum()->Self { Self { $($required:$bound.1,)+ $($field:Some($range.1),)* } }
            pub fn valid(&self) -> bool {
                true $(&& ($bound.0..=$bound.1).contains(&self.$required))+
                $(&& self.$field.is_none_or(|v| ($range.0..=$range.1).contains(&v)))*
            }
            pub fn header() -> String {
                [$(stringify!($required),)+ $(stringify!($field),)*].join(",")+"\n"
            }
            pub fn line(&self) -> String {
                self.try_line().expect("space for one timing row")
            }
            pub fn try_line(&self) -> Result<String,std::collections::TryReserveError> {
                let cells=[$(Some(self.$required),)+ $(self.$field,)*];
                let mut text=String::new();
                // Sign and digits of i64::MIN plus a separator per field.
                text.try_reserve_exact(21*cells.len())?;
                for cell in cells {
                    if let Some(value)=cell { write!(text,"{value}").unwrap(); }
                    text.push(',');
                }
                text.pop();
                text.push('\n');
                Ok(text)
            }
        }
    };
}

// Picture numbers are relative to the negotiated origin, wrapping on the wire.
// Host outcome 1 sent, 2 skipped, 3 abandoned. Source 1 capture, 2 game.
row!(Host {segment:SEGMENT,picture:COUNT,outcome:(1,3)}
    game_us:STAMP,source:CODE,present_us:STAMP,acquired_us:STAMP,published_us:STAMP,
    claimed_us:STAMP,submitted_us:STAMP,first_unit_us:STAMP,encoded_us:STAMP,
    packetized_us:STAMP,prepared_us:STAMP,first_sent_us:STAMP,last_sent_us:STAMP,
    bytes:COUNT,kind:CODE,early_blocks:COUNT,data:COUNT,parity:COUNT);
// Device outcome 1 shown, 2 dropped, 3 repeated, 4 submitted, 5 skipped.
// render_us requires a render callback. Handoff alone is never a display stamp.
row!(Device {segment:SEGMENT,picture:COUNT,outcome:(1,5)}
    first_packet_us:STAMP,assembled_us:STAMP,decoder_in_us:STAMP,decoder_out_us:STAMP,
    target_us:STAMP,release_us:STAMP,handoff_us:STAMP,render_us:STAMP,
    queue:SEGMENT,repaired:SEGMENT,missing:SEGMENT,evidence:CODE,reason:CODE);
row!(Clock {
    segment: SEGMENT,
    at_us: STAMP,
    offset_us: (-DEADLINE_US, DEADLINE_US),
    rtt_us: (0, 60_000_000),
    age_us: COUNT,
    uncertainty_us: COUNT
});
// side 0 host, 1 device. Rates and refresh in millihertz, loads in percent.
row!(Second {segment:SEGMENT,side:FLAG,at_us:STAMP}
    requested_width:SEGMENT,requested_height:SEGMENT,requested_rate_mhz:COUNT,
    width:SEGMENT,height:SEGMENT,rate_mhz:COUNT,refresh_mhz:COUNT,vrr:FLAG,hdr:FLAG,
    capture:CODE,display:CODE,conversion:CODE,codec:CODE,depth:CODE,chroma:CODE,slices:SEGMENT,
    backend:CODE,hardware:FLAG,pacing:CODE,source:COUNT,claimed:COUNT,sent:COUNT,received:COUNT,
    decoded:COUNT,shown:COUNT,queue_peak:COUNT,late:COUNT,replaced:COUNT,recovery:COUNT,
    link:CODE,requested_kbps:COUNT,kbps:COUNT,limiter:CODE,packet_size:SEGMENT,rtt_us:COUNT,
    jitter_us:COUNT,queue_us:COUNT,grants:COUNT,drops:COUNT,lost:COUNT,unrepaired:COUNT,
    parity:COUNT,resends:COUNT,key_requests:COUNT,audio_block_us:COUNT,buffer_target_us:COUNT,
    buffer_us:COUNT,underruns:COUNT,concealed:COUNT,mute:FLAG,av_drift_us:STAMP,
    input_p50_us:COUNT,input_p95_us:COUNT,input_p99_us:COUNT,ack_p50_us:COUNT,ack_p95_us:COUNT,
    retries:COUNT,applied:COUNT,cpu:(0,100),gpu:(0,100),thermal:CODE,battery:(0,10),
    charging:FLAG,age_us:COUNT,flags:SEGMENT);

impl Clock {
    /// client = host + offset. Private local origins never enter the ZIP.
    pub fn rebase(&mut self, host_base: i64, client_base: i64) -> Option<()> {
        self.at_us = self.at_us.checked_sub(client_base)?;
        self.offset_us = self
            .offset_us
            .checked_add(host_base)?
            .checked_sub(client_base)?;
        self.uncertainty_us = self.uncertainty_us.max(self.rtt_us.checked_add(1)? / 2);
        self.valid().then_some(())
    }
}

/// Private exchange only. Never a member of the archive.
pub const MAX_ORIGINS: usize = 64;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Origin {
    pub segment: i64,
    pub wire: u32,
    pub epoch: u16,
    pub path: u32,
    pub base_us: i64,
    pub at_us: i64,
}

/// A request on either paired transport. Status can discover the caller's
/// only foreground stream. Every mutation names that exact stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u8,
    pub stream: String,
    pub attachment: u64,
    pub handle: u64,
    pub action: Action,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status,
    Wait { revision: u64 },
    Start,
    Consent { include: bool },
    Reset { segment: i64 },
    Stop,
    Append(Chunk),
    HostOnly,
    Retry,
    Fetch { offset: u32 },
    Discard,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chunk {
    pub index: u32,
    #[serde(default)]
    pub pictures: Vec<Device>,
    #[serde(default)]
    pub clocks: Vec<Clock>,
    #[serde(default)]
    pub seconds: Vec<Second>,
    /// Present only on the last chunk, including a zero-loss transfer.
    pub finished: Option<u32>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Recording,
    Draining,
    Waiting,
    Preparing,
    Ready,
    Failed,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub stream: String,
    pub attachment: u64,
    pub revision: u64,
    pub handle: u64,
    pub phase: Phase,
    pub consent: Option<bool>,
    pub elapsed_ms: u32,
    pub remaining_ms: u32,
    pub stop: u8,
    pub partial: u8,
    pub host_only: bool,
    pub origins: Vec<Origin>,
    pub first: Option<(i64, i64)>,
    pub last: Option<(i64, i64)>,
    pub next: u32,
    pub bytes: u32,
}
/// Maximum complete JSON request, including the private stream identifier.
pub const CHUNK_BYTES: usize = 16 * 1024;

impl Request {
    /// Deterministic across retries. The response cursor indexes these chunks,
    /// so never derive the split from transport state or a previous attempt.
    pub fn chunks(
        &self,
        pictures: &[Device],
        seconds: &[Second],
        clocks: &[Clock],
        lost: u32,
    ) -> Option<Vec<Chunk>> {
        if pictures.len() > MAX_PICTURES || seconds.len() > MAX_SECONDS || clocks.len() > MAX_CLOCKS
        {
            return None;
        }
        let envelope = Self {
            action: Action::Append(Chunk {
                index: u32::MAX,
                finished: Some(u32::MAX),
                ..Default::default()
            }),
            version: self.version,
            stream: self.stream.clone(),
            attachment: self.attachment,
            handle: self.handle,
        };
        let budget = CHUNK_BYTES.checked_sub(serde_json::to_vec(&envelope).ok()?.len())?;
        let mut chunks = Vec::new();
        let mut chunk = Chunk::default();
        let mut used = 0;
        let mut count = 0;
        let mut scratch = Vec::new();
        macro_rules! extend {
            ($rows:ident) => {
                for row in $rows {
                    scratch.clear();
                    serde_json::to_writer(&mut scratch, row).ok()?;
                    // Charge a comma even for the first row in each array.
                    let bytes = scratch.len() + 1;
                    if bytes > budget {
                        return None;
                    }
                    if count == CHUNK_ROWS || used + bytes > budget {
                        chunks.push(chunk);
                        chunk = Chunk {
                            index: chunks.len() as u32,
                            ..Default::default()
                        };
                        used = 0;
                        count = 0;
                    }
                    used += bytes;
                    count += 1;
                    chunk.$rows.push(*row);
                }
            };
        }
        extend!(pictures);
        extend!(seconds);
        extend!(clocks);
        chunk.finished = Some(lost);
        chunks.push(chunk);
        Some(chunks)
    }
}

pub const CONTROL: &str = "/api/native/v1/stream/timing";
pub const TRANSFER: &str = "/api/native/v1/stream/timing/transfer";
pub const FETCH_BYTES: usize = 16 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_report_rebases_both_clocks_and_keeps_real_zero() {
        let mut c = Clock {
            at_us: 9000,
            offset_us: 3040,
            rtt_us: 101,
            ..Clock::default()
        };
        c.rebase(6000, 9000).unwrap();
        assert_eq!(c.line(), "0,0,40,101,0,51\n");
        assert!(serde_json_for_test().is_err());
        assert!(
            !Device {
                outcome: 1,
                reason: Some(256),
                ..Default::default()
            }
            .valid()
        );
    }
    fn serde_json_for_test() -> Result<Device, serde_json::Error> {
        serde_json::from_str(r#"{"segment":0,"picture":0,"outcome":1,"name":"MARKER"}"#)
    }

    #[test]
    fn timing_report_maximum_row_chunks_fit_complete_json_requests() {
        let mut request = Request {
            version: MAJOR,
            stream: "x".repeat(128),
            attachment: u64::MAX,
            handle: u64::MAX,
            action: Action::Status,
        };
        let stamp = Some(DEADLINE_US + 10_000_000);
        let picture = Device {
            segment: 65535,
            picture: COUNT.1,
            outcome: 1,
            first_packet_us: stamp,
            assembled_us: stamp,
            decoder_in_us: stamp,
            decoder_out_us: stamp,
            target_us: stamp,
            release_us: stamp,
            handoff_us: stamp,
            render_us: stamp,
            queue: Some(65535),
            repaired: Some(65535),
            missing: Some(65535),
            evidence: Some(255),
            reason: Some(255),
        };
        let second = Second::maximum();
        let clock = Clock::maximum();
        assert!(picture.valid() && second.valid() && clock.valid());
        let chunks = request
            .chunks(&[picture; 128], &[second; 121], &[clock; 480], u32::MAX)
            .unwrap();
        assert_eq!(chunks.iter().map(|c| c.pictures.len()).sum::<usize>(), 128);
        assert_eq!(chunks.iter().map(|c| c.seconds.len()).sum::<usize>(), 121);
        assert_eq!(chunks.iter().map(|c| c.clocks.len()).sum::<usize>(), 480);
        assert_eq!(chunks.last().unwrap().finished, Some(u32::MAX));
        for (i, c) in chunks.into_iter().enumerate() {
            assert_eq!(c.index, i as u32);
            assert!(c.pictures.len() + c.seconds.len() + c.clocks.len() <= CHUNK_ROWS);
            request.action = Action::Append(c);
            assert!(serde_json::to_vec(&request).unwrap().len() <= 16384);
        }
    }
}
