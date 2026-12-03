//! Embed Windows version resources for packaged and diagnostic probe binaries.
include!("../assets/version_info.rs");

// The packaged probes ship with release version info; the rest share one diagnostic resource.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../assets/version_info.rs");
    for bin in [
        "butterpollo-performance",
        "butterpollo-protocol-performance",
        "butterpollo-video-packet-performance",
    ] {
        let file = format!("{bin}.exe");
        let rc = write_resource(bin, Some(&file), "", "Rubylight diagnostic tool", false);
        embed_resource::compile_for(&rc, [bin], embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
    let rc = write_resource("probes", None, "", "Rubylight diagnostic tool", false);
    embed_resource::compile_for(
        &rc,
        [
            "amf_quality",
            "audio_probe",
            "gpu_load",
            "input_latency_probe",
            "look_probe",
            "motion_probe",
            "pyrowave_compatibility",
            "radeon_probe",
            "system_launch",
            "udp_pacing_probe",
            "udp_shaper",
            "webrtc_tone",
        ],
        embed_resource::NONE,
    )
    .manifest_optional()
    .unwrap();
}
