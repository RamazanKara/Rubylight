//! Raw C ABI bindings (AMF, NVENC, Intel VPL, CUDA, PyroWave) and precompiled HLSL shaders.
#![cfg(windows)]

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms
)]
pub mod amf {
    include!(concat!(env!("OUT_DIR"), "/amf.rs"));
}

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    clippy::all,
    clippy::undocumented_unsafe_blocks
)]
pub mod nvenc {
    include!(concat!(env!("OUT_DIR"), "/nvenc.rs"));
    include!(concat!(env!("OUT_DIR"), "/nvenc_guids.rs"));
}

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    clippy::all,
    clippy::undocumented_unsafe_blocks
)]
pub mod cuda {
    include!(concat!(env!("OUT_DIR"), "/cuda.rs"));
}

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    clippy::all,
    clippy::undocumented_unsafe_blocks
)]
pub mod qsv {
    include!(concat!(env!("OUT_DIR"), "/qsv.rs"));
}

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports
)]
pub mod pyrowave {
    include!(concat!(env!("OUT_DIR"), "/pyrowave.rs"));
}

/// Precompiled DXBC shaders for colour conversion and RTX Video, plus the colour source fallback.
pub mod shaders {
    include!(concat!(env!("OUT_DIR"), "/shader_bytecode.rs"));

    pub const COLOR_HLSL: &str = include_str!("shaders/color.hlsl");

    pub mod fixed;
}

#[cfg(test)]
#[path = "../build_shaders.rs"]
mod build_shaders;

#[cfg(test)]
mod tests {
    use super::shaders;

    #[test]
    fn qsv_onevpl_bindings_expose_documented_abi_constants() {
        use super::qsv::*;
        assert_eq!(mfxStatus_MFX_ERR_NONE, 0);
        assert_eq!(mfxStatus_MFX_ERR_MORE_DATA, -10);
        assert_eq!(mfxStatus_MFX_ERR_DEVICE_LOST, -13);
        assert_eq!(MFX_FOURCC_NV12.to_le_bytes(), *b"NV12");
        assert_eq!(MFX_FOURCC_P010.to_le_bytes(), *b"P010");
        assert!(std::mem::size_of::<mfxFrameInfo>() > 0);
        let _ = (
            MFX_CODEC_AVC,
            MFX_CODEC_HEVC,
            MFX_CODEC_AV1,
            mfxHandleType_MFX_HANDLE_D3D11_DEVICE,
            MFX_IOPATTERN_IN_SYSTEM_MEMORY,
        );
    }

    #[test]
    fn precompiled_shaders_embed_valid_dxbc() {
        let compute = shaders::shader_bytecode(b"yuv420_cs\0", b"cs_5_0\0")
            .expect("compute shader bytecode embedded");
        assert!(compute.starts_with(b"DXBC"), "expected DXBC magic header");
        assert!(shaders::shader_bytecode(b"missing\0", b"cs_5_0\0").is_none());
        for (entry, target) in [
            (&b"vertex\0"[..], &b"vs_5_0\0"[..]),
            (&b"prepare\0"[..], &b"ps_5_0\0"[..]),
            (&b"resolve\0"[..], &b"ps_5_0\0"[..]),
        ] {
            let code = shaders::rtx_video_shader_bytecode(entry, target)
                .expect("RTX Video shader bytecode embedded");
            assert!(code.starts_with(b"DXBC"), "expected DXBC magic header");
        }
        assert!(shaders::rtx_video_shader_bytecode(b"missing\0", b"ps_5_0\0").is_none());
    }

    /// Intel's compiler for the UHD 620 takes about five seconds on a fast PC for the 19,091
    /// instructions of `yuv420_cs`, inside a stream's first picture, and under one for each of
    /// these. The largest has 3,264: well above the limit, look for code that a loop or a branch
    /// now copies.
    #[test]
    fn a_shader_for_one_kind_of_stream_stays_small() {
        for shader in shaders::fixed::ALL {
            let code = shaders::shader_bytecode(shader.name.as_bytes(), b"cs_5_0\0")
                .unwrap_or_else(|| panic!("{} embedded", shader.name));
            let word = |at: usize| u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
            // The first word of the container's statistics counts the instructions.
            let count = (0..word(28) as usize)
                .map(|part| word(32 + 4 * part) as usize)
                .find(|&at| &code[at..at + 4] == b"STAT")
                .map(|at| word(at + 8))
                .expect("statistics");
            assert!(count <= 4_000, "{}: {count} instructions", shader.name);
        }
    }

    #[test]
    fn a_stream_and_its_capture_find_their_shader() {
        let find = |from: [u32; 2], pixel, hdr, tone_map| {
            let config = [from[0], from[1], 1920, 1080, pixel, hdr, 0, 0];
            shaders::fixed::find(&config, tone_map).map(|f| f.name.trim_end_matches('\0'))
        };
        let same = [1920, 1080];
        assert_eq!(find(same, 0, 0, 0), Some("yuv420_sdr_bgra8_cs"));
        // The tone mapping has nothing to do for an 8-bit capture or an HDR stream.
        assert_eq!(find(same, 0, 0, 1), Some("yuv420_sdr_bgra8_cs"));
        assert_eq!(find(same, 2, 1, 1), Some("yuv420_pq_hdr10_cs"));
        assert_eq!(find(same, 1, 0, 1), Some("yuv420_sdr_scrgb_mapped_cs"));
        assert_eq!(
            find([1920, 1200], 1, 2, 0),
            Some("yuv420_hlg_scrgb_scaled_cs")
        );
        // Refused by the converter before it asks for a shader.
        assert_eq!(find(same, 2, 0, 0), None);
    }

    /// How often a compiled shader has the instruction `opcode` (`D3D10_SB_OPCODE_TYPE`).
    fn instructions(dxbc: &[u8], opcode: u32) -> usize {
        const CUSTOM_DATA: u32 = 53;
        let word = |at: usize| u32::from_le_bytes(dxbc[at..at + 4].try_into().unwrap());
        // The container's header names each part's offset; a part is its name, its size, its data.
        let code = (0..word(28) as usize)
            .map(|part| word(32 + 4 * part) as usize)
            .find(|&at| &dxbc[at..at + 4] == b"SHEX")
            .expect("a shader model 5 program");
        // Version, length in words, then the instructions.
        let (mut at, end) = (code + 16, code + 8 + 4 * word(code + 12) as usize);
        let mut found = 0;
        while at < end {
            let token = word(at);
            found += usize::from(token & 0x7ff == opcode);
            let words = match token & 0x7ff {
                CUSTOM_DATA => word(at + 4),
                _ => (token >> 24) & 0x7f,
            };
            at += 4 * (words as usize).max(1);
        }
        found
    }

    /// `load_pixel` runs for every source pixel a picture is scaled from. Its line for composed
    /// HDR10 codes is 66 of the 625 `if`s in this shader. Without its `[branch]` they are gone
    /// (559), and every picture, whatever its format, pays for one more power calculation per
    /// source pixel: 0.4 to 0.5 ms a picture on a Radeon 780M. The count only stands for that: a
    /// lower one says to measure, and an equal one does not prove that nothing got slower.
    #[test]
    fn the_colour_conversion_keeps_its_real_branches() {
        const IF: u32 = 31;
        let conversion = shaders::shader_bytecode(b"yuv420_cs\0", b"cs_5_0\0").unwrap();
        let branches = instructions(conversion, IF);
        assert!(branches >= 600, "{branches} real branches");
    }
}
