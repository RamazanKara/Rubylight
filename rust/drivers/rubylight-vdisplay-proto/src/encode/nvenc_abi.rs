//! Pure `#[repr(C)]` NVIDIA NVENC ABI layout (SDK 11.0–13.0) shared between `rubylight-vdisplay`
//! and host ABI-verification tests against `rust/windows/abi/include/nvEncodeAPI.h`.
//!
//! Every struct size, alignment, field offset, GUID, and constant in this module is checked
//! against bindgen-generated `butterpollo_win_abi::nvenc` in `butterpollo-win-graphics` unit tests
//! so the offline WDK driver workspace needs no C headers or bindgen dependency.

use core::ffi::c_void;

/// `GUID` matching Windows `GUID` / `nvEncodeAPI.h` `GUID`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const CODEC_H264_GUID: Guid = Guid {
    data1: 0x6bc8_2762,
    data2: 0x4e63,
    data3: 0x4ca4,
    data4: [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf],
};
pub const CODEC_HEVC_GUID: Guid = Guid {
    data1: 0x790c_dc88,
    data2: 0x4522,
    data3: 0x4d7b,
    data4: [0x94, 0x25, 0xbd, 0xa9, 0x97, 0x5f, 0x76, 0x03],
};
pub const CODEC_AV1_GUID: Guid = Guid {
    data1: 0x0a35_2289,
    data2: 0x0aa7,
    data3: 0x4759,
    data4: [0x86, 0x2d, 0x5d, 0x15, 0xcd, 0x16, 0xd2, 0x54],
};
pub const H264_PROFILE_HIGH_GUID: Guid = Guid {
    data1: 0xe7cb_c309,
    data2: 0x4f7a,
    data3: 0x4b89,
    data4: [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10],
};
pub const H264_PROFILE_HIGH_444_GUID: Guid = Guid {
    data1: 0x7ac6_63cb,
    data2: 0xa598,
    data3: 0x4960,
    data4: [0xb8, 0x44, 0x33, 0x9b, 0x26, 0x1a, 0x7d, 0x52],
};
pub const HEVC_PROFILE_MAIN_GUID: Guid = Guid {
    data1: 0xb514_c39a,
    data2: 0xb55b,
    data3: 0x40fa,
    data4: [0x87, 0x8f, 0xf1, 0x25, 0x3b, 0x4d, 0xfd, 0xec],
};
pub const HEVC_PROFILE_MAIN10_GUID: Guid = Guid {
    data1: 0xfa4d_2b6c,
    data2: 0x3a5b,
    data3: 0x411a,
    data4: [0x80, 0x18, 0x0a, 0x3f, 0x5e, 0x3c, 0x9b, 0xe5],
};
pub const HEVC_PROFILE_FREXT_GUID: Guid = Guid {
    data1: 0x51ec_32b5,
    data2: 0x1b4c,
    data3: 0x453c,
    data4: [0x9c, 0xbd, 0xb6, 0x16, 0xbd, 0x62, 0x13, 0x41],
};
pub const AV1_PROFILE_MAIN_GUID: Guid = Guid {
    data1: 0x5f2a_39f5,
    data2: 0xf14e,
    data3: 0x4f95,
    data4: [0x9a, 0x9e, 0xb7, 0x6d, 0x56, 0x8f, 0xcf, 0x97],
};
pub const PRESET_P1_GUID: Guid = Guid {
    data1: 0xfc0a_8d3e,
    data2: 0x45f8,
    data3: 0x4cf8,
    data4: [0x80, 0xc7, 0x29, 0x88, 0x71, 0x59, 0x0e, 0xbf],
};
pub const PRESET_P2_GUID: Guid = Guid {
    data1: 0xf581_cfb8,
    data2: 0x88d6,
    data3: 0x4381,
    data4: [0x93, 0xf0, 0xdf, 0x13, 0xf9, 0xc2, 0x7d, 0xab],
};
pub const PRESET_P3_GUID: Guid = Guid {
    data1: 0x3685_0110,
    data2: 0x3a07,
    data3: 0x441f,
    data4: [0x94, 0xd5, 0x36, 0x70, 0x63, 0x1f, 0x91, 0xf6],
};
pub const PRESET_P4_GUID: Guid = Guid {
    data1: 0x90a7_b826,
    data2: 0xdf06,
    data3: 0x4862,
    data4: [0xb9, 0xd2, 0xcd, 0x6d, 0x73, 0xa0, 0x86, 0x81],
};

pub const NV_ENC_SUCCESS: i32 = 0;
pub const NV_ENC_ERR_UNSUPPORTED_PARAM: i32 = 12;
pub const NV_ENC_ERR_INVALID_VERSION: i32 = 15;
pub const NV_ENC_ERR_NEED_MORE_INPUT: i32 = 17;
pub const NV_ENC_ERR_ENCODER_BUSY: i32 = 18;

pub const NV_ENC_DEVICE_TYPE_DIRECTX: u32 = 0;
pub const NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX: u32 = 0;
pub const NV_ENC_BUFFER_USAGE_INPUT_IMAGE: u32 = 0;
pub const NV_ENC_MEMORY_HEAP_SYSMEM_CACHED: u32 = 2;

pub const NV_ENC_BUFFER_FORMAT_ARGB: u32 = 0x0100_0000;
pub const NV_ENC_BUFFER_FORMAT_ABGR10: u32 = 0x2000_0000;

pub const NV_ENC_PARAMS_RC_CBR: u32 = 2;
pub const NV_ENC_MULTI_PASS_DISABLED: u32 = 0;
pub const NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY: u32 = 3;
pub const NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME: u32 = 1;
pub const NV_ENC_MV_PRECISION_QUARTER_PEL: u32 = 3;
pub const NV_ENC_PIC_STRUCT_FRAME: u32 = 1;
pub const NV_ENC_PIC_TYPE_I: u32 = 2;
pub const NV_ENC_PIC_TYPE_IDR: u32 = 3;
pub const NV_ENC_PIC_FLAG_FORCEIDR: u32 = 0x2;
pub const NV_ENC_PIC_FLAG_OUTPUT_SPSPPS: u32 = 0x4;
pub const NV_ENC_BIT_DEPTH_8: u32 = 8;
pub const NV_ENC_BIT_DEPTH_10: u32 = 10;

pub const NV_ENC_CAPS_WIDTH_MAX: u32 = 16;
pub const NV_ENC_CAPS_HEIGHT_MAX: u32 = 17;
pub const NV_ENC_CAPS_SUPPORT_DYN_BITRATE_CHANGE: u32 = 20;
pub const NV_ENC_CAPS_SUPPORT_REF_PIC_INVALIDATION: u32 = 28;
pub const NV_ENC_CAPS_ASYNC_ENCODE_SUPPORT: u32 = 30;
pub const NV_ENC_CAPS_SUPPORT_YUV444_ENCODE: u32 = 33;
pub const NV_ENC_CAPS_SUPPORT_10BIT_ENCODE: u32 = 39;

/// NVENC API `(major, minor)` version and structure-version macro (`NVENCAPI_STRUCT_VERSION`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ApiVersion(pub u8, pub u8);

impl ApiVersion {
    pub const CANDIDATES: [Self; 5] = [
        Self(13, 0),
        Self(12, 2),
        Self(12, 1),
        Self(12, 0),
        Self(11, 0),
    ];

    #[must_use]
    pub const fn packed(self) -> u32 {
        (self.0 as u32) | ((self.1 as u32) << 24)
    }

    #[must_use]
    pub const fn structure(self, revision: u32, extended: bool) -> u32 {
        self.packed() | (revision << 16) | (7 << 28) | if extended { 1 << 31 } else { 0 }
    }

    #[must_use]
    pub const fn modern_depth(self) -> bool {
        self.0 > 12 || (self.0 == 12 && self.1 >= 2)
    }

    #[must_use]
    pub const fn function_list(self) -> u32 {
        self.structure(2, false)
    }

    #[must_use]
    pub const fn open_session_ex(self) -> u32 {
        self.structure(1, false)
    }

    #[must_use]
    pub const fn caps(self) -> u32 {
        self.structure(1, false)
    }

    #[must_use]
    pub const fn preset(self) -> u32 {
        self.structure(if self.modern_depth() { 5 } else { 4 }, true)
    }

    #[must_use]
    pub const fn config(self) -> u32 {
        self.structure(
            if self.modern_depth() {
                9
            } else if self.0 == 11 {
                7
            } else {
                8
            },
            true,
        )
    }

    #[must_use]
    pub const fn initialize(self) -> u32 {
        self.structure(
            if self.modern_depth() {
                7
            } else if self.0 == 12 && self.1 == 1 {
                6
            } else {
                5
            },
            true,
        )
    }

    #[must_use]
    pub const fn register_resource(self) -> u32 {
        self.structure(
            if self.modern_depth() {
                5
            } else if self.0 == 11 {
                3
            } else {
                4
            },
            false,
        )
    }

    #[must_use]
    pub const fn map_input(self) -> u32 {
        self.structure(4, false)
    }

    #[must_use]
    pub const fn create_bitstream(self) -> u32 {
        self.structure(1, false)
    }

    #[must_use]
    pub const fn picture(self) -> u32 {
        self.structure(
            if self.modern_depth() {
                7
            } else if self.0 == 11 {
                4
            } else {
                6
            },
            true,
        )
    }

    #[must_use]
    pub const fn lock_bitstream(self) -> u32 {
        self.structure(if self.modern_depth() { 2 } else { 1 }, true)
    }

    #[must_use]
    pub const fn reconfigure(self) -> u32 {
        self.structure(if self.modern_depth() { 2 } else { 1 }, true)
    }

    #[must_use]
    pub const fn event_params(self) -> u32 {
        self.structure(1, false)
    }
}

pub type NvEncodeApiCreateInstanceFn =
    unsafe extern "system" fn(*mut NvEncodeApiFunctionList) -> i32;

/// `NV_ENCODE_API_FUNCTION_LIST` (`nvEncodeAPI.h`, 2552 bytes, align 8).
#[repr(C)]
pub struct NvEncodeApiFunctionList {
    pub version: u32,
    pub reserved: u32,
    pub nv_enc_open_encode_session:
        Option<unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32>,
    pub nv_enc_get_encode_guid_count:
        Option<unsafe extern "system" fn(*mut c_void, *mut u32) -> i32>,
    pub nv_enc_get_encode_profile_guid_count:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut u32) -> i32>,
    pub nv_enc_get_encode_profile_guids:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut Guid, u32, *mut u32) -> i32>,
    pub nv_enc_get_encode_guids:
        Option<unsafe extern "system" fn(*mut c_void, *mut Guid, u32, *mut u32) -> i32>,
    pub nv_enc_get_input_format_count:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut u32) -> i32>,
    pub nv_enc_get_input_formats:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut u32, u32, *mut u32) -> i32>,
    pub nv_enc_get_encode_caps:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut NvEncCapsParam, *mut i32) -> i32>,
    pub nv_enc_get_encode_preset_count:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut u32) -> i32>,
    pub nv_enc_get_encode_preset_guids:
        Option<unsafe extern "system" fn(*mut c_void, Guid, *mut Guid, u32, *mut u32) -> i32>,
    pub nv_enc_get_encode_preset_config:
        Option<unsafe extern "system" fn(*mut c_void, Guid, Guid, *mut NvEncPresetConfig) -> i32>,
    pub nv_enc_initialize_encoder:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncInitializeParams) -> i32>,
    pub nv_enc_create_input_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_destroy_input_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_create_bitstream_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncCreateBitstreamBuffer) -> i32>,
    pub nv_enc_destroy_bitstream_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_encode_picture:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncPicParams) -> i32>,
    pub nv_enc_lock_bitstream:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncLockBitstream) -> i32>,
    pub nv_enc_unlock_bitstream: Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_lock_input_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_unlock_input_buffer:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_get_encode_stats: Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_get_sequence_params:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_register_async_event:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncEventParams) -> i32>,
    pub nv_enc_unregister_async_event:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncEventParams) -> i32>,
    pub nv_enc_map_input_resource:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncMapInputResource) -> i32>,
    pub nv_enc_unmap_input_resource:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_destroy_encoder: Option<unsafe extern "system" fn(*mut c_void) -> i32>,
    pub nv_enc_invalidate_ref_frames: Option<unsafe extern "system" fn(*mut c_void, u64) -> i32>,
    pub nv_enc_open_encode_session_ex:
        Option<unsafe extern "system" fn(*mut NvEncOpenSessionExParams, *mut *mut c_void) -> i32>,
    pub nv_enc_register_resource:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncRegisterResource) -> i32>,
    pub nv_enc_unregister_resource:
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>,
    pub nv_enc_reconfigure_encoder:
        Option<unsafe extern "system" fn(*mut c_void, *mut NvEncReconfigureParams) -> i32>,
    pub reserved1: *mut c_void,
    pub nv_enc_create_mv_buffer: *mut c_void,
    pub nv_enc_destroy_mv_buffer: *mut c_void,
    pub nv_enc_run_motion_estimation_only: *mut c_void,
    pub nv_enc_get_last_error_string: *mut c_void,
    pub nv_enc_set_io_cuda_streams: *mut c_void,
    pub nv_enc_get_encode_preset_config_ex: Option<
        unsafe extern "system" fn(*mut c_void, Guid, Guid, u32, *mut NvEncPresetConfig) -> i32,
    >,
    pub nv_enc_get_sequence_param_ex: *mut c_void,
    pub nv_enc_restore_encoder_state: *mut c_void,
    pub nv_enc_lookahead_picture: *mut c_void,
    pub reserved2: [*mut c_void; 275],
}

impl NvEncodeApiFunctionList {
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            version: 0,
            reserved: 0,
            nv_enc_open_encode_session: None,
            nv_enc_get_encode_guid_count: None,
            nv_enc_get_encode_profile_guid_count: None,
            nv_enc_get_encode_profile_guids: None,
            nv_enc_get_encode_guids: None,
            nv_enc_get_input_format_count: None,
            nv_enc_get_input_formats: None,
            nv_enc_get_encode_caps: None,
            nv_enc_get_encode_preset_count: None,
            nv_enc_get_encode_preset_guids: None,
            nv_enc_get_encode_preset_config: None,
            nv_enc_initialize_encoder: None,
            nv_enc_create_input_buffer: None,
            nv_enc_destroy_input_buffer: None,
            nv_enc_create_bitstream_buffer: None,
            nv_enc_destroy_bitstream_buffer: None,
            nv_enc_encode_picture: None,
            nv_enc_lock_bitstream: None,
            nv_enc_unlock_bitstream: None,
            nv_enc_lock_input_buffer: None,
            nv_enc_unlock_input_buffer: None,
            nv_enc_get_encode_stats: None,
            nv_enc_get_sequence_params: None,
            nv_enc_register_async_event: None,
            nv_enc_unregister_async_event: None,
            nv_enc_map_input_resource: None,
            nv_enc_unmap_input_resource: None,
            nv_enc_destroy_encoder: None,
            nv_enc_invalidate_ref_frames: None,
            nv_enc_open_encode_session_ex: None,
            nv_enc_register_resource: None,
            nv_enc_unregister_resource: None,
            nv_enc_reconfigure_encoder: None,
            reserved1: core::ptr::null_mut(),
            nv_enc_create_mv_buffer: core::ptr::null_mut(),
            nv_enc_destroy_mv_buffer: core::ptr::null_mut(),
            nv_enc_run_motion_estimation_only: core::ptr::null_mut(),
            nv_enc_get_last_error_string: core::ptr::null_mut(),
            nv_enc_set_io_cuda_streams: core::ptr::null_mut(),
            nv_enc_get_encode_preset_config_ex: None,
            nv_enc_get_sequence_param_ex: core::ptr::null_mut(),
            nv_enc_restore_encoder_state: core::ptr::null_mut(),
            nv_enc_lookahead_picture: core::ptr::null_mut(),
            reserved2: [core::ptr::null_mut(); 275],
        }
    }
}

#[repr(C)]
pub struct NvEncOpenSessionExParams {
    pub version: u32,
    pub device_type: u32,
    pub device: *mut c_void,
    pub reserved: *mut c_void,
    pub api_version: u32,
    pub reserved1: [u32; 253],
    pub reserved2: [*mut c_void; 64],
}

impl NvEncOpenSessionExParams {
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            version: 0,
            device_type: 0,
            device: core::ptr::null_mut(),
            reserved: core::ptr::null_mut(),
            api_version: 0,
            reserved1: [0; 253],
            reserved2: [core::ptr::null_mut(); 64],
        }
    }
}

#[repr(C)]
pub struct NvEncCapsParam {
    pub version: u32,
    pub caps_to_query: u32,
    pub reserved: [u32; 62],
}

impl NvEncCapsParam {
    #[must_use]
    pub const fn new(version: u32, caps_to_query: u32) -> Self {
        Self {
            version,
            caps_to_query,
            reserved: [0; 62],
        }
    }
}

#[repr(C)]
pub struct NvEncEventParams {
    pub version: u32,
    pub reserved: u32,
    pub completion_event: *mut c_void,
    pub reserved1: [u32; 254],
    pub reserved2: [*mut c_void; 64],
}

impl NvEncEventParams {
    #[must_use]
    pub fn new(version: u32, completion_event: *mut c_void) -> Self {
        Self {
            version,
            reserved: 0,
            completion_event,
            reserved1: [0; 254],
            reserved2: [core::ptr::null_mut(); 64],
        }
    }
}

#[repr(C)]
pub struct NvEncRegisterResource {
    pub version: u32,
    pub resource_type: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub sub_resource_index: u32,
    pub resource_to_register: *mut c_void,
    pub registered_resource: *mut c_void,
    pub buffer_format: u32,
    pub buffer_usage: u32,
    pub p_input_fence_point: *mut c_void,
    pub chroma_offset: [u32; 2],
    pub chroma_offset_in: [u32; 2],
    pub reserved1: [u32; 244],
    pub reserved2: [*mut c_void; 61],
}

impl NvEncRegisterResource {
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            version: 0,
            resource_type: 0,
            width: 0,
            height: 0,
            pitch: 0,
            sub_resource_index: 0,
            resource_to_register: core::ptr::null_mut(),
            registered_resource: core::ptr::null_mut(),
            buffer_format: 0,
            buffer_usage: 0,
            p_input_fence_point: core::ptr::null_mut(),
            chroma_offset: [0; 2],
            chroma_offset_in: [0; 2],
            reserved1: [0; 244],
            reserved2: [core::ptr::null_mut(); 61],
        }
    }
}

#[repr(C)]
pub struct NvEncMapInputResource {
    pub version: u32,
    pub sub_resource_index: u32,
    pub input_resource: *mut c_void,
    pub registered_resource: *mut c_void,
    pub mapped_resource: *mut c_void,
    pub mapped_buffer_fmt: u32,
    pub reserved1: [u32; 251],
    pub reserved2: [*mut c_void; 63],
}

impl NvEncMapInputResource {
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            version: 0,
            sub_resource_index: 0,
            input_resource: core::ptr::null_mut(),
            registered_resource: core::ptr::null_mut(),
            mapped_resource: core::ptr::null_mut(),
            mapped_buffer_fmt: 0,
            reserved1: [0; 251],
            reserved2: [core::ptr::null_mut(); 63],
        }
    }
}

#[repr(C)]
pub struct NvEncCreateBitstreamBuffer {
    pub version: u32,
    pub size: u32,
    pub memory_heap: u32,
    pub reserved: u32,
    pub bitstream_buffer: *mut c_void,
    pub bitstream_buffer_ptr: *mut c_void,
    pub reserved1: [u32; 58],
    pub reserved2: [*mut c_void; 64],
}

impl NvEncCreateBitstreamBuffer {
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            version: 0,
            size: 0,
            memory_heap: 0,
            reserved: 0,
            bitstream_buffer: core::ptr::null_mut(),
            bitstream_buffer_ptr: core::ptr::null_mut(),
            reserved1: [0; 58],
            reserved2: [core::ptr::null_mut(); 64],
        }
    }
}

/// Byte-backed helper macros for large union/bitfield NVENC structs whose exact sizes and
/// field offsets are verified against `nvEncodeAPI.h` via `butterpollo-win-abi` unit tests.
macro_rules! raw_nvenc_struct {
    ($name:ident, $size:expr) => {
        #[repr(C, align(8))]
        #[derive(Clone, Copy)]
        pub struct $name {
            pub raw: [u8; $size],
        }

        impl $name {
            pub const SIZE: usize = $size;

            #[must_use]
            pub const fn zeroed() -> Self {
                Self { raw: [0u8; $size] }
            }

            #[inline]
            pub fn put_u32(&mut self, off: usize, val: u32) {
                self.raw[off..off + 4].copy_from_slice(&val.to_le_bytes());
            }

            #[inline]
            pub fn put_i32(&mut self, off: usize, val: i32) {
                self.raw[off..off + 4].copy_from_slice(&val.to_le_bytes());
            }

            #[inline]
            pub fn put_u64(&mut self, off: usize, val: u64) {
                self.raw[off..off + 8].copy_from_slice(&val.to_le_bytes());
            }

            #[inline]
            pub fn put_ptr(&mut self, off: usize, ptr: *mut c_void) {
                self.put_u64(off, ptr as usize as u64);
            }

            #[inline]
            pub fn put_guid(&mut self, off: usize, g: Guid) {
                self.raw[off..off + 4].copy_from_slice(&g.data1.to_le_bytes());
                self.raw[off + 4..off + 6].copy_from_slice(&g.data2.to_le_bytes());
                self.raw[off + 6..off + 8].copy_from_slice(&g.data3.to_le_bytes());
                self.raw[off + 8..off + 16].copy_from_slice(&g.data4);
            }

            #[inline]
            #[must_use]
            pub fn get_u32(&self, off: usize) -> u32 {
                u32::from_le_bytes(self.raw[off..off + 4].try_into().unwrap())
            }

            #[inline]
            #[must_use]
            pub fn get_u64(&self, off: usize) -> u64 {
                u64::from_le_bytes(self.raw[off..off + 8].try_into().unwrap())
            }

            #[inline]
            #[must_use]
            pub fn get_ptr(&self, off: usize) -> *mut c_void {
                self.get_u64(off) as usize as *mut c_void
            }

            #[inline]
            pub fn set_bits(&mut self, off: usize, bit: u32, width: u32, val: u32) {
                let mask = ((1u32 << width) - 1) << bit;
                let cur = self.get_u32(off);
                self.put_u32(off, (cur & !mask) | ((val << bit) & mask));
            }
        }
    };
}

raw_nvenc_struct!(NvEncPresetConfig, 5128);
raw_nvenc_struct!(NvEncConfig, 3584);
raw_nvenc_struct!(NvEncInitializeParams, 1800);
raw_nvenc_struct!(NvEncPicParams, 3360);
raw_nvenc_struct!(NvEncLockBitstream, 1544);
raw_nvenc_struct!(NvEncReconfigureParams, 1816);

/// Verified byte offsets inside [`NvEncPresetConfig`], [`NvEncConfig`],
/// [`NvEncInitializeParams`], [`NvEncPicParams`], [`NvEncLockBitstream`], and
/// [`NvEncReconfigureParams`] matching `rust/windows/abi/include/nvEncodeAPI.h`.
pub mod offsets {
    pub const PRESET_VERSION: usize = 0;
    pub const PRESET_CFG: usize = 8;

    pub const CFG_VERSION: usize = 0;
    pub const CFG_PROFILE_GUID: usize = 4;
    pub const CFG_GOP_LENGTH: usize = 20;
    pub const CFG_FRAME_INTERVAL_P: usize = 24;
    pub const CFG_FRAME_FIELD_MODE: usize = 32;
    pub const CFG_MV_PRECISION: usize = 36;
    pub const CFG_RC_PARAMS: usize = 40;
    pub const CFG_CODEC_CONFIG: usize = 168;

    pub const RC_VERSION: usize = CFG_RC_PARAMS;
    pub const RC_MODE: usize = CFG_RC_PARAMS + 4;
    pub const RC_AVG_BITRATE: usize = CFG_RC_PARAMS + 20;
    pub const RC_MAX_BITRATE: usize = CFG_RC_PARAMS + 24;
    pub const RC_VBV_SIZE: usize = CFG_RC_PARAMS + 28;
    pub const RC_VBV_INIT_DELAY: usize = CFG_RC_PARAMS + 32;
    pub const RC_BITFIELD1: usize = CFG_RC_PARAMS + 36;
    pub const RC_ZERO_REORDER_DELAY_BIT: u32 = 9;
    pub const RC_MULTI_PASS: usize = CFG_RC_PARAMS + 100;

    pub const H264_BITFIELD1: usize = CFG_CODEC_CONFIG;
    pub const H264_REPEAT_SPSPPS_BIT: u32 = 12;
    pub const H264_IDR_PERIOD: usize = CFG_CODEC_CONFIG + 8;
    pub const H264_MAX_REF_FRAMES: usize = CFG_CODEC_CONFIG + 60;
    pub const H264_SLICE_MODE: usize = CFG_CODEC_CONFIG + 64;
    pub const H264_SLICE_MODE_DATA: usize = CFG_CODEC_CONFIG + 68;
    pub const H264_VUI: usize = CFG_CODEC_CONFIG + 72;
    pub const H264_LTR_NUM_FRAMES: usize = CFG_CODEC_CONFIG + 184;
    pub const H264_CHROMA_FORMAT_IDC: usize = CFG_CODEC_CONFIG + 192;
    pub const H264_OUTPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 212;
    pub const H264_INPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 216;

    pub const HEVC_BITFIELD1: usize = CFG_CODEC_CONFIG + 16;
    pub const HEVC_REPEAT_SPSPPS_BIT: u32 = 7;
    pub const HEVC_CHROMA_FORMAT_IDC_BIT: u32 = 9;
    pub const HEVC_IDR_PERIOD: usize = CFG_CODEC_CONFIG + 20;
    pub const HEVC_MAX_REF_FRAMES: usize = CFG_CODEC_CONFIG + 32;
    pub const HEVC_LTR_NUM_FRAMES: usize = CFG_CODEC_CONFIG + 36;
    pub const HEVC_SLICE_MODE: usize = CFG_CODEC_CONFIG + 52;
    pub const HEVC_SLICE_MODE_DATA: usize = CFG_CODEC_CONFIG + 56;
    pub const HEVC_VUI: usize = CFG_CODEC_CONFIG + 64;
    pub const HEVC_OUTPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 200;
    pub const HEVC_INPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 204;

    /// Byte offsets within `NV_ENC_CONFIG_H264_VUI_PARAMETERS` (shared with HEVC VUI).
    pub const VUI_VIDEO_SIGNAL_TYPE_PRESENT: usize = 8;
    pub const VUI_VIDEO_FORMAT: usize = 12;
    pub const VUI_VIDEO_FULL_RANGE: usize = 16;
    pub const VUI_COLOUR_DESCRIPTION_PRESENT: usize = 20;
    pub const VUI_COLOUR_PRIMARIES: usize = 24;
    pub const VUI_TRANSFER_CHARACTERISTICS: usize = 28;
    pub const VUI_COLOUR_MATRIX: usize = 32;
    pub const VUI_CHROMA_SAMPLE_LOCATION_FLAG: usize = 36;
    pub const VUI_BITSTREAM_RESTRICTION_FLAG: usize = 48;

    pub const AV1_BITFIELD1: usize = CFG_CODEC_CONFIG + 16;
    pub const AV1_CHROMA_FORMAT_IDC_BIT: u32 = 7;
    pub const AV1_IDR_PERIOD: usize = CFG_CODEC_CONFIG + 20;
    pub const AV1_MAX_REF_FRAMES: usize = CFG_CODEC_CONFIG + 32;
    pub const AV1_COLOR_PRIMARIES: usize = CFG_CODEC_CONFIG + 68;
    pub const AV1_TRANSFER_CHAR: usize = CFG_CODEC_CONFIG + 72;
    pub const AV1_MATRIX_COEFFS: usize = CFG_CODEC_CONFIG + 76;
    pub const AV1_COLOR_RANGE: usize = CFG_CODEC_CONFIG + 80;
    pub const AV1_OUTPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 112;
    pub const AV1_INPUT_BIT_DEPTH: usize = CFG_CODEC_CONFIG + 116;
    pub const AV1_LTR_NUM_FRAMES: usize = CFG_CODEC_CONFIG + 120;

    pub const INIT_VERSION: usize = 0;
    pub const INIT_ENCODE_GUID: usize = 4;
    pub const INIT_PRESET_GUID: usize = 20;
    pub const INIT_WIDTH: usize = 36;
    pub const INIT_HEIGHT: usize = 40;
    pub const INIT_DAR_WIDTH: usize = 44;
    pub const INIT_DAR_HEIGHT: usize = 48;
    pub const INIT_FPS_NUM: usize = 52;
    pub const INIT_FPS_DEN: usize = 56;
    pub const INIT_ASYNC: usize = 60;
    pub const INIT_ENABLE_PTD: usize = 64;
    pub const INIT_BITFIELD1: usize = 68;
    pub const INIT_ENCODE_CONFIG: usize = 88;
    pub const INIT_MAX_WIDTH: usize = 96;
    pub const INIT_MAX_HEIGHT: usize = 100;
    pub const INIT_TUNING_INFO: usize = 136;
    pub const INIT_BUFFER_FORMAT: usize = 140;

    pub const PIC_VERSION: usize = 0;
    pub const PIC_WIDTH: usize = 4;
    pub const PIC_HEIGHT: usize = 8;
    pub const PIC_PITCH: usize = 12;
    pub const PIC_FLAGS: usize = 16;
    pub const PIC_FRAME_IDX: usize = 20;
    pub const PIC_TIMESTAMP: usize = 24;
    pub const PIC_DURATION: usize = 32;
    pub const PIC_INPUT_BUFFER: usize = 40;
    pub const PIC_OUTPUT_BITSTREAM: usize = 48;
    pub const PIC_COMPLETION_EVENT: usize = 56;
    pub const PIC_BUFFER_FMT: usize = 64;
    pub const PIC_STRUCT: usize = 68;
    pub const PIC_TYPE: usize = 72;

    pub const LOCK_VERSION: usize = 0;
    pub const LOCK_BITFIELD1: usize = 4;
    pub const LOCK_OUTPUT_BITSTREAM: usize = 8;
    pub const LOCK_SLICE_OFFSETS: usize = 16;
    pub const LOCK_FRAME_IDX: usize = 24;
    pub const LOCK_HW_STATUS: usize = 28;
    pub const LOCK_NUM_SLICES: usize = 32;
    pub const LOCK_SIZE_BYTES: usize = 36;
    pub const LOCK_TIMESTAMP: usize = 40;
    pub const LOCK_BUFFER_PTR: usize = 56;
    pub const LOCK_PIC_TYPE: usize = 64;

    pub const RECFG_VERSION: usize = 0;
    pub const RECFG_INIT_PARAMS: usize = 8;
    pub const RECFG_BITFIELD1: usize = 1808;
    pub const RECFG_RESET_ENCODER_BIT: u32 = 0;
    pub const RECFG_FORCE_IDR_BIT: u32 = 1;
}
