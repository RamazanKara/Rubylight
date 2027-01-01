//! The C side, `csrc/encode.h`, field by field.
use std::ffi::{c_char, c_int, c_void};

/// `RL_REFUSED`
pub const REFUSED: c_int = -0x7265;

#[repr(C)]
pub struct Settings {
    pub codec: *const c_char,
    pub device: *const c_char,
    pub preset: *const c_char,
    pub options: *const c_char,
    pub width: i32,
    pub height: i32,
    pub fps_num: i32,
    pub fps_den: i32,
    pub bitrate_kbps: i32,
    pub vbv_kbits: i32,
    pub slices: i32,
    pub threads: i32,
    pub references: i32,
    pub ten_bit: i32,
    pub yuv444: i32,
    pub whole_frames: i32,
    pub multipass: i32,
    pub split: i32,
    pub spatial_aq: i32,
    pub reserved: i32,
    pub primaries: i32,
    pub transfer: i32,
    pub matrix: i32,
    pub full_range: i32,
    pub hdr: i32,
    pub metadata: super::Hdr,
}
#[repr(C)]
#[derive(Default)]
pub struct Layer {
    pub rgba: *const u8,
    pub at: [i32; 2],
    pub size: [u32; 2],
}
#[repr(C)]
#[derive(Default)]
pub struct View {
    pub active: [u32; 4],
    pub white_nits: f32,
    pub source_pq: u32,
    pub tone_map_peak: u32,
    pub scale: u32,
    pub cursor: Layer,
    pub menu: Layer,
    pub revision: u64,
    pub packing: u32,
    pub visible: [u32; 2],
}
#[repr(C)]
pub struct DmaBuf {
    pub planes: i32,
    pub fds: [i32; 4],
    pub offsets: [u32; 4],
    pub strides: [u32; 4],
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub modifier: u64,
    pub view: View,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Plane {
    pub data: *mut u8,
    pub stride: i32,
}
#[repr(C)]
pub struct Piece {
    pub data: *const u8,
    pub size: usize,
    pub last: i32,
    pub keyframe: i32,
}
pub type Emit = unsafe extern "C" fn(*mut c_void, *const Piece);
#[repr(C)]
pub struct X264 {
    _private: [u8; 0],
}
#[repr(C)]
pub struct Av {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Warp {
    pub constants: [u32; 16],
    pub history_bytes: usize,
    pub thumbnail_bytes: usize,
    pub mask_bytes: usize,
    pub thumbnail: *mut u8,
    pub mask: *mut u32,
}

unsafe extern "C" {
    pub fn rl_gpu_node(node: *const c_char) -> u32;
    pub fn rl_gpu_failed(card: u32) -> c_int;
    pub fn rl_gpu_stale(card: u32) -> c_int;
    pub fn rl_gpu_sleep(preparing: c_int);
    pub fn rl_gpu_session(card: u32, open: c_int);
    pub fn rl_gpu_set_idle(card: u32, enable: c_int);
    pub fn rl_gpu_fail(card: u32);
    pub fn rl_gpu_any_failed() -> c_int;
    pub fn rl_probe_open(node: *const c_char, error: *mut c_char, room: usize) -> *mut c_void;
    pub fn rl_probe_issue(probe: *mut c_void) -> c_int;
    pub fn rl_probe_done(probe: *mut c_void) -> c_int;
    pub fn rl_convert_close(probe: *mut c_void) -> c_int;
    pub fn rl_warp_open(node: *const c_char) -> *mut Av;
    pub fn rl_warp_run(
        e: *mut Av,
        image: *const DmaBuf,
        pass: *const Warp,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_x264_open(settings: *const Settings, error: *mut c_char, room: usize) -> *mut X264;
    pub fn rl_x264_close(e: *mut X264);
    pub fn rl_x264_planes(e: *mut X264, planes: *mut Plane) -> c_int;
    pub fn rl_x264_focus(e: *const X264) -> c_int;
    pub fn rl_x264_encode(
        e: *mut X264,
        number: i64,
        keyframe: c_int,
        deltas: *mut f32,
        cells: usize,
        emit: Emit,
        context: *mut c_void,
    ) -> c_int;
    pub fn rl_x264_bitrate(e: *mut X264, kbps: i32, vbv_kbits: i32) -> c_int;
    pub fn rl_x264_invalidate(e: *mut X264, from: i64) -> c_int;

    pub fn rl_qp_open() -> *mut c_void;
    pub fn rl_qp_close(q: *mut c_void);
    pub fn rl_qp_read(
        q: *mut c_void,
        data: *const u8,
        bytes: usize,
        values: *mut u32,
        cells: usize,
    ) -> c_int;

    pub fn rl_priority_set(priority: c_int);
    pub fn rl_av_prepare(device: *const c_char, error: *mut c_char, room: usize) -> c_int;
    pub fn rl_av_prepare_conversion(
        device: *const c_char,
        hdr: c_int,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_vaapi_open(node: *const c_char, error: *mut c_char, room: usize) -> *mut c_void;
    pub fn rl_vaapi_close(device: *mut c_void);
    pub fn rl_av_open(
        settings: *const Settings,
        vaapi: *mut c_void,
        error: *mut c_char,
        room: usize,
    ) -> *mut Av;
    pub fn rl_av_hdr(e: *mut Av, metadata: *const super::Hdr);
    pub fn rl_vaapi_packed(
        device: *mut c_void,
        av1: i32,
        ten_bit: i32,
        width: i32,
        height: i32,
    ) -> c_int;
    pub fn rl_av_supports(e: *mut Av) -> c_int;
    pub fn rl_av_pipeline(e: *mut Av) -> c_int;
    pub fn rl_av_wait_inputs(e: *mut Av) -> c_int;
    pub fn rl_av_drain(
        e: *mut Av,
        emit: Emit,
        context: *mut c_void,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_av_close(e: *mut Av);
    pub fn rl_av_planes(e: *mut Av, planes: *mut Plane, error: *mut c_char, room: usize) -> c_int;
    pub fn rl_av_wave(
        e: *mut Av,
        image: *const DmaBuf,
        budget: usize,
        boundary: usize,
        bytes: *mut usize,
        count: *mut usize,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_av_packetize(
        e: *mut Av,
        boundary: usize,
        count: *mut usize,
        packets: *mut super::WavePacket,
        bytes: *mut u8,
        size: usize,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_av_can_repeat(e: *const Av) -> c_int;
    pub fn rl_av_check_import(
        e: *mut Av,
        image: *const DmaBuf,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    pub fn rl_av_encode(
        e: *mut Av,
        image: *const DmaBuf,
        number: i64,
        keyframe: c_int,
        repeat: c_int,
        emit: Emit,
        context: *mut c_void,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    #[cfg(test)]
    pub fn rl_av_close_codec(e: *mut Av);
    pub fn rl_av_live_bitrate(e: *const Av) -> c_int;
    pub fn rl_av_bitrate(
        e: *mut Av,
        kbps: i32,
        vbv_kbits: i32,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
    #[cfg(test)]
    pub fn rl_convert_once(
        s: *const Settings,
        bgr0: *const u8,
        width: c_int,
        height: c_int,
        view: *const View,
        out: *mut u8,
        length: usize,
        times: c_int,
        error: *mut c_char,
        room: usize,
    ) -> c_int;
}
