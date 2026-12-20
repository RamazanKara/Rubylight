//! Generates the NVENC and CUDA bindings from the NVIDIA headers the Windows host vendors,
//! compiles the GPU program and links the Opus and libei libraries of the distribution.
//!
//! Adapted on 2026-12-19 from `rust/windows/abi/build.rs` of Rubylight, by RamazanKara
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const HEADERS: &str = "../../windows/abi/include";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    for (header, file, types, vars) in [
        ("nvEncodeAPI.h", "nvenc.rs", "NV.*|GUID|_GUID", "NV.*"),
        (
            "dynlink_cuda.h",
            "cuda.rs",
            "CU.*|CUDA.*|tcu.*",
            "CU.*|CUDA.*",
        ),
    ] {
        let path = format!("{HEADERS}/{header}");
        println!("cargo:rerun-if-changed={path}");
        bindgen::Builder::default()
            .header(path)
            .allowlist_type(types)
            .allowlist_var(vars)
            .blocklist_var("NV_ENC_.*_GUID")
            .opaque_type("_?NVENC_EXTERNAL_ME_(SB_)?HINT")
            .layout_tests(false)
            .derive_debug(false)
            .derive_default(true)
            .generate_comments(false)
            .generate()
            .expect("generate the NVIDIA bindings")
            .write_to_file(out.join(file))
            .expect("write the NVIDIA bindings");
    }
    fs::write(out.join("nvenc_guids.rs"), guids()).expect("write the NVENC GUIDs");
    gpu_program(&out.join("scale.ptx"));
    println!("cargo:rustc-link-lib=opus");
    println!("cargo:rustc-link-lib=ei");
}

/// Compiles scale.c to PTX, which the NVIDIA driver translates for its GPU. Needs no CUDA toolkit.
fn gpu_program(out: &Path) {
    const SOURCE: &str = "src/nvenc/scale.c";
    println!("cargo:rerun-if-changed={SOURCE}");
    let compiled = Command::new("clang")
        .args(["--target=nvptx64-nvidia-cuda", "-march=sm_52"])
        .args(["-nogpulib", "-nostdlib", "-ffreestanding"])
        .args(["-O2", "-Wall", "-Wextra", "-Werror", "-S", SOURCE, "-o"])
        .arg(out)
        .status()
        .expect("run clang");
    assert!(compiled.success(), "clang could not compile {SOURCE}");
}

/// The header's static GUIDs as constants, which bindgen would turn into symbols of a library
/// that is loaded at run time.
fn guids() -> String {
    let header = fs::read_to_string(format!("{HEADERS}/nvEncodeAPI.h")).expect("read the header");
    let mut guids = String::new();
    for item in header.split("static const GUID").skip(1) {
        let (name, value) = item.split_once('=').expect("a GUID has a value");
        let value = value.split(';').next().unwrap_or_default();
        let fields: Vec<_> = value
            .split(|c: char| matches!(c, '{' | '}' | ',') || c.is_whitespace())
            .filter(|field| !field.is_empty())
            .collect();
        assert_eq!(fields.len(), 11, "GUID {}", name.trim());
        writeln!(
            guids,
            "pub const {}: GUID = GUID {{ Data1: {}, Data2: {}, Data3: {}, Data4: [{}] }};",
            name.trim(),
            fields[0],
            fields[1],
            fields[2],
            fields[3..].join(",")
        )
        .expect("write to a string");
    }
    guids
}
