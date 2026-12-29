include!("../assets/version_info.rs");

/// Every function under the name and the number it has in `xinput1_4.dll` and `xinput1_3.dll`
/// of Windows, and the name it has in `src/api.rs`. Those without a name are asked for by
/// number: SDL and many engines read the Guide button through 100 and the pad's model through
/// 108. Windows' 1.3 lacks 10, 104 and 108 and its 1.4 lacks 6, and neither has another
/// function on a number here.
const EXPORTS: [(Option<&str>, u16, &str); 14] = [
    (Some("XInputGetState"), 2, "own_pad_get_state"),
    (Some("XInputSetState"), 3, "own_pad_set_state"),
    (Some("XInputGetCapabilities"), 4, "own_pad_get_capabilities"),
    (Some("XInputEnable"), 5, "own_pad_enable"),
    (
        Some("XInputGetDSoundAudioDeviceGuids"),
        6,
        "own_pad_get_dsound_audio_device_guids",
    ),
    (
        Some("XInputGetBatteryInformation"),
        7,
        "own_pad_get_battery_information",
    ),
    (Some("XInputGetKeystroke"), 8, "own_pad_get_keystroke"),
    (
        Some("XInputGetAudioDeviceIds"),
        10,
        "own_pad_get_audio_device_ids",
    ),
    (None, 100, "own_pad_get_state_ex"),
    (None, 101, "own_pad_wait_for_guide_button"),
    (None, 102, "own_pad_cancel_guide_button_wait"),
    (None, 103, "own_pad_power_off_controller"),
    (None, 104, "own_pad_get_base_bus_information"),
    (None, 108, "own_pad_get_capabilities_ex"),
];

/// `xinput9_1_0.dll` of Windows has four functions, on numbers of its own. A program that asks
/// that library by number must not get another function, so `butterpollo-own-pad-xinput-9`
/// builds the same code with these.
const EXPORTS_9_1_0: [(Option<&str>, u16, &str); 4] = [
    (Some("XInputGetCapabilities"), 2, "own_pad_get_capabilities"),
    (
        Some("XInputGetDSoundAudioDeviceGuids"),
        3,
        "own_pad_get_dsound_audio_device_guids",
    ),
    (Some("XInputGetState"), 4, "own_pad_get_state"),
    (Some("XInputSetState"), 5, "own_pad_set_state"),
];

// The library's version information names the release, and each function gets the name and
// the number it has in the XInput library of Windows the package stands in for.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../assets/version_info.rs");
    let nine = std::env::var("CARGO_PKG_NAME").is_ok_and(|package| package.ends_with("-9"));
    // The other library ships under two names, so its resource names no file.
    let (file, exports) = if nine {
        (Some("xinput9_1_0.dll"), &EXPORTS_9_1_0[..])
    } else {
        (None, &EXPORTS[..])
    };
    let rc = write_resource(
        "own-pad-xinput",
        file,
        "",
        "Rubylight XInput library for a game's own controller",
        true,
    );
    embed_resource::compile_for_cdylib(&rc, embed_resource::NONE)
        .manifest_optional()
        .unwrap();

    // Rust exports each function under its own name without a number. These are second
    // exports of the same functions, which is all a game ever asks for.
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let mut definitions = String::from("EXPORTS\n");
    for &(name, number, function) in exports {
        let unnamed = format!("Number{number}");
        let export = name.unwrap_or(&unnamed);
        let hidden = if name.is_none() { "NONAME" } else { "" };
        if msvc {
            let hidden = if hidden.is_empty() { "" } else { ",NONAME" };
            println!("cargo:rustc-cdylib-link-arg=/EXPORT:{export}={function},@{number}{hidden}");
        } else {
            definitions += &format!("    {export} = {function} @{number} {hidden}\n");
        }
    }
    if !msvc {
        let file = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("numbers.def");
        std::fs::write(&file, definitions).unwrap();
        println!("cargo:rustc-cdylib-link-arg={}", file.display());
    }
}
