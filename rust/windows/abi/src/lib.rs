//! Raw C ABI bindings (AMF, NVENC, CUDA, PyroWave) and precompiled HLSL shaders.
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
    unused_imports
)]
pub mod pyrowave {
    include!(concat!(env!("OUT_DIR"), "/pyrowave.rs"));
}

/// Precompiled DXBC shaders and HLSL source fallback for colour conversion and RTX Video.
pub mod shaders {
    include!(concat!(env!("OUT_DIR"), "/shader_bytecode.rs"));

    pub const COLOR_HLSL: &str = include_str!("shaders/color.hlsl");
    pub const RTX_VIDEO_HLSL: &str = include_str!("shaders/rtx_video.hlsl");
}

#[cfg(test)]
#[path = "../build_shaders.rs"]
mod build_shaders;

#[cfg(test)]
mod tests {
    use super::shaders;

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
}
