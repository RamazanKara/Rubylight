//! LG's NDL DirectMedia (API v2, webOS 5 and later): the TV's hardware decoder fed with the
//! stream's bitstream, drawn on the video plane under Nightjar's window. Audio and video share one
//! load and one clock, as in ss4s's `ndl-webos5` module that moonlight-tv streams with.
//!
//! The declarations follow webosbrew's `NDL_directmedia_v2.h` and `NDL_directmedia_types.h`
//! after their correction of August 2026 (the sample rate order, the HDR struct's size and
//! `NDL_DirectMediaInit`'s single argument). The library is opened at run time.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use libloading::Library;

use crate::logf;

pub const VIDEO_H264: i32 = 1;
pub const VIDEO_H265: i32 = 2;
pub const VIDEO_AV1: i32 = 4;

const AUDIO_PCM: i32 = 1;
const PCM_RATE_48KHZ: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VideoInfo {
    width: c_int,
    height: c_int,
    kind: c_int,
    unknown1: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PcmInfo {
    kind: c_int,
    unknown1: c_int,
    format: *const c_char,
    layout: *const c_char,
    channel_mode: *const c_char,
    sample_rate: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct OpusInfo {
    kind: c_int,
    unknown1: c_int,
    channels: c_int,
    unknown2: c_int,
    sample_rate: f64,
    stream_header: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
union AudioInfo {
    kind: c_int,
    pcm: PcmInfo,
    opus: OpusInfo,
    padding: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DataInfo {
    video: VideoInfo,
    audio: AudioInfo,
}

// The TV's ABI (32-bit ARM): 16 bytes of video, a 32-byte union aligned for its double.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(std::mem::size_of::<DataInfo>() == 48);

/// `NDL_DIRECTVIDEO_HDR_INFO_T`, passed by value. Primaries in SMPTE ST 2086 order: green, blue,
/// red; the last three are H.265 VUI codes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrInfo {
    pub display_primaries_x0: u32,
    pub display_primaries_y0: u32,
    pub display_primaries_x1: u32,
    pub display_primaries_y1: u32,
    pub display_primaries_x2: u32,
    pub display_primaries_y2: u32,
    pub white_point_x: u32,
    pub white_point_y: u32,
    pub max_display_mastering_luminance: u32,
    pub min_display_mastering_luminance: u32,
    pub max_content_light_level: u32,
    pub max_pic_average_light_level: u32,
    pub transfer_characteristics: u32,
    pub color_primaries: u32,
    pub matrix_coeffs: u32,
}

const _: () = assert!(std::mem::size_of::<HdrInfo>() == 60);

type LoadCallback = extern "C" fn(c_int, i64, *const c_char);

struct Api {
    _lib: Library,
    init: unsafe extern "C" fn(*const c_char) -> c_int,
    quit: Option<unsafe extern "C" fn() -> c_int>,
    get_error: unsafe extern "C" fn() -> *const c_char,
    load: unsafe extern "C" fn(*mut DataInfo, Option<LoadCallback>) -> c_int,
    unload: unsafe extern "C" fn() -> c_int,
    video_play: unsafe extern "C" fn(*mut c_void, u32, i64) -> c_int,
    audio_play: unsafe extern "C" fn(*mut c_void, u32, i64) -> c_int,
    set_hdr_info: Option<unsafe extern "C" fn(HdrInfo) -> c_int>,
    /// How many decoded pictures wait in NDL's render buffer for their time (as ss4s reads it).
    render_buffer_length: Option<unsafe extern "C" fn(*mut c_int) -> c_int>,
    audio_support_multichannel: Option<unsafe extern "C" fn(*mut c_int) -> c_int>,
    has_register_callback: bool,
}

struct State {
    initialized: bool,
    /// The app id NDL was started with, to start it again.
    app_id: CString,
    loaded: bool,
    loaded_at: Instant,
    video: VideoInfo,
    channels: u8,
    hdr: Option<HdrInfo>,
}

pub struct Ndl {
    api: Api,
    state: Mutex<State>,
}

static FORMAT_S16LE: &CStr = c"S16LE";
static MODE_STEREO: &CStr = c"stereo";
static MODE_MONO: &CStr = c"mono";
static MODE_6CH: &CStr = c"6-channel";

/// NDL's load takes a callback for its player's events; Nightjar acts on none of them.
extern "C" fn load_callback(_kind: c_int, _value: i64, _text: *const c_char) {}

/// The TV's NDL, opened once; `Err` on a device or firmware without it.
pub fn ndl() -> Result<&'static Ndl, String> {
    static NDL: OnceLock<Result<Ndl, String>> = OnceLock::new();
    NDL.get_or_init(Ndl::open).as_ref().map_err(Clone::clone)
}

impl Ndl {
    fn open() -> Result<Self, String> {
        let mut last = String::new();
        for name in ["libNDL_directmedia.so.1", "libNDL_directmedia.so"] {
            // SAFETY: loading the TV's media library runs only its initialisers.
            let lib = match unsafe { Library::new(name) } {
                Ok(lib) => lib,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            // SAFETY: the NDL DirectMedia v2 exports, with the signatures documented above.
            let api = unsafe {
                macro_rules! need {
                    ($sym:literal) => {
                        *lib.get($sym).map_err(|e| format!("NDL lacks {}: {e}", stringify!($sym)))?
                    };
                }
                Api {
                    init: need!(b"NDL_DirectMediaInit\0"),
                    quit: lib.get(b"NDL_DirectMediaQuit\0").ok().map(|f| *f),
                    get_error: need!(b"NDL_DirectMediaGetError\0"),
                    load: need!(b"NDL_DirectMediaLoad\0"),
                    unload: need!(b"NDL_DirectMediaUnload\0"),
                    video_play: need!(b"NDL_DirectVideoPlay\0"),
                    audio_play: need!(b"NDL_DirectAudioPlay\0"),
                    set_hdr_info: lib.get(b"NDL_DirectVideoSetHDRInfo\0").ok().map(|f| *f),
                    render_buffer_length: lib
                        .get(b"NDL_DirectVideoGetRenderBufferLength\0")
                        .ok()
                        .map(|f| *f),
                    audio_support_multichannel: lib
                        .get(b"NDL_DirectAudioSupportMultiChannel\0")
                        .ok()
                        .map(|f| *f),
                    has_register_callback: lib
                        .get::<unsafe extern "C" fn()>(b"NDL_DirectAudioRegisterCallback\0")
                        .is_ok(),
                    _lib: lib,
                }
            };
            return Ok(Self {
                api,
                state: Mutex::new(State {
                    initialized: false,
                    app_id: CString::default(),
                    loaded: false,
                    loaded_at: Instant::now(),
                    video: VideoInfo::default(),
                    channels: 2,
                    hdr: None,
                }),
            });
        }
        Err(format!(
            "The TV's media library (NDL DirectMedia) could not be opened: {last}"
        ))
    }

    fn error(&self) -> String {
        // SAFETY: returns a NUL-terminated string owned by NDL, or null.
        let text = unsafe { (self.api.get_error)() };
        if text.is_null() {
            "unknown error".to_owned()
        } else {
            // SAFETY: as above.
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `NDL_DirectMediaInit` with the app id webOS gives the process (`APPID`).
    pub fn init(&self, app_id: &str) -> Result<(), String> {
        let mut state = self.lock();
        if state.initialized {
            return Ok(());
        }
        let id = std::env::var("APPID").unwrap_or_else(|_| app_id.to_owned());
        state.app_id = CString::new(id).unwrap_or_default();
        // SAFETY: a valid C string; NDL copies it.
        if unsafe { (self.api.init)(state.app_id.as_ptr()) } != 0 {
            return Err(format!("NDL could not start: {}", self.error()));
        }
        state.initialized = true;
        Ok(())
    }

    /// Stops and starts NDL again, for a load it refused.
    fn restart(&self, state: &mut State) -> bool {
        let Some(quit) = self.api.quit else {
            return false;
        };
        // SAFETY: plain calls; `app_id` is a valid C string.
        unsafe {
            quit();
            if (self.api.init)(state.app_id.as_ptr()) != 0 {
                logf!("ndl: restart failed: {}", self.error());
                state.initialized = false;
                return false;
            }
        }
        true
    }

    /// Whether the TV plays 6-channel PCM (webOS 7 and later, with a multichannel output).
    pub fn multichannel(&self) -> bool {
        if !self.api.has_register_callback {
            return false;
        }
        let Some(query) = self.api.audio_support_multichannel else {
            return false;
        };
        let mut supported: c_int = 0;
        // SAFETY: a writable int.
        let ok = unsafe { query(&mut supported) } == 0;
        ok && supported == 3
    }

    /// Loads (or reloads) the media for a picture of this size and codec and `channels` of 48 kHz
    /// s16 PCM.
    pub fn load(&self, width: i32, height: i32, codec: i32, channels: u8) -> Result<(), String> {
        let mut state = self.lock();
        state.video = VideoInfo {
            width,
            height,
            kind: codec,
            unknown1: 0,
        };
        state.channels = channels;
        self.reload(&mut state)
    }

    fn reload(&self, state: &mut State) -> Result<(), String> {
        if state.loaded {
            // SAFETY: plain call; NDL tolerates an unload of what it loaded.
            unsafe { (self.api.unload)() };
            state.loaded = false;
        }
        let mode = match state.channels {
            1 => MODE_MONO,
            6 => MODE_6CH,
            _ => MODE_STEREO,
        };
        let mut info = DataInfo {
            video: state.video,
            audio: AudioInfo { padding: [0; 32] },
        };
        info.audio.pcm = PcmInfo {
            kind: AUDIO_PCM,
            unknown1: 0,
            format: FORMAT_S16LE.as_ptr(),
            layout: std::ptr::null(),
            channel_mode: mode.as_ptr(),
            sample_rate: PCM_RATE_48KHZ,
        };
        // SAFETY: `info` is a complete DataInfo; the strings are 'static.
        let mut rc = unsafe { (self.api.load)(&mut info, Some(load_callback)) };
        if rc != 0 {
            // NDL can refuse a load ("player is not loaded", as at the first stream); a
            // restarted NDL takes it.
            if self.restart(state) {
                // SAFETY: as above.
                rc = unsafe { (self.api.load)(&mut info, Some(load_callback)) };
            }
            if rc != 0 {
                return Err(format!("The TV's decoder refused the stream: {}", self.error()));
            }
        }
        state.loaded = true;
        state.loaded_at = Instant::now();
        // Prime the audio pipeline with one silent sample frame, as ss4s does.
        let mut silence = vec![0u8; usize::from(state.channels) * 2];
        // SAFETY: a buffer of the stated size.
        unsafe { (self.api.audio_play)(silence.as_mut_ptr().cast(), silence.len() as u32, 0) };
        if let (Some(hdr), Some(set)) = (state.hdr, self.api.set_hdr_info) {
            // SAFETY: after a load, as the header asks.
            unsafe { set(hdr) };
        }
        Ok(())
    }

    /// Reloads with another audio channel count when the stream's differs from the load's.
    pub fn ensure_channels(&self, channels: u8) -> Result<bool, String> {
        let mut state = self.lock();
        if !state.loaded || state.channels == channels {
            return Ok(false);
        }
        state.channels = channels;
        self.reload(&mut state).map(|()| true)
    }

    fn pts(state: &State) -> i64 {
        state.loaded_at.elapsed().as_millis() as i64
    }

    pub fn play_video(&self, data: &[u8]) -> Result<(), String> {
        let state = self.lock();
        if !state.loaded {
            return Err("not loaded".into());
        }
        let pts = Self::pts(&state);
        drop(state);
        // SAFETY: NDL reads `data.len()` bytes and copies them before returning.
        let rc = unsafe { (self.api.video_play)(data.as_ptr().cast_mut().cast(), data.len() as u32, pts) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// The pictures waiting in NDL's render buffer, where this NDL tells.
    pub fn render_buffer(&self) -> Option<i32> {
        let get = self.api.render_buffer_length?;
        let mut length: c_int = 0;
        // SAFETY: NDL writes one int.
        (unsafe { get(&mut length) } == 0).then_some(length.max(0))
    }

    pub fn play_audio(&self, pcm: &[i16]) -> Result<(), String> {
        let state = self.lock();
        if !state.loaded {
            return Err("not loaded".into());
        }
        let pts = Self::pts(&state);
        drop(state);
        let bytes = std::mem::size_of_val(pcm) as u32;
        // SAFETY: as in `play_video`.
        let rc = unsafe { (self.api.audio_play)(pcm.as_ptr().cast_mut().cast(), bytes, pts) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// HDR10 metadata for the picture, or `None` when the stream leaves HDR (which reloads).
    pub fn set_hdr(&self, hdr: Option<HdrInfo>) {
        let mut state = self.lock();
        let had = state.hdr.is_some();
        state.hdr = hdr;
        if !state.loaded {
            return;
        }
        match (hdr, self.api.set_hdr_info) {
            (Some(info), Some(set)) => {
                // SAFETY: after a load.
                if unsafe { set(info) } != 0 {
                    logf!("ndl: the TV refused the HDR metadata: {}", self.error());
                }
            }
            (None, _) if had => {
                if let Err(e) = self.reload(&mut state) {
                    logf!("ndl: reload after HDR: {e}");
                }
            }
            _ => {}
        }
    }

    pub fn unload(&self) {
        let mut state = self.lock();
        state.hdr = None;
        if state.loaded {
            // SAFETY: plain call.
            unsafe { (self.api.unload)() };
            state.loaded = false;
        }
    }
}
