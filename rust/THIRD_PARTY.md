# Third-party code

On 2027-01-02 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added opt-in OpenXR headset support (`client/openxr/` and `client/app/src/openxr/`, off in default builds and never linked into Apple targets). The EGL3 / `SurfaceTexture` OES-to-2D fallback (`GlSurfaceTextureFallback.java`), GLES swapchain format selection (`client/openxr/src/gles_fallback.rs`), display refresh rate chooser (`client/openxr/src/rate.rs`), controller-to-gamepad/pointer logic (`client/openxr/src/input.rs`), and Horizon OS / Quest / Android XR manifest overlay (`client/app/src/openxr/AndroidManifest.xml`) are ported from [Moonlight XR](https://github.com/Gilleece/moonlight-android-xr) (commit `c5f4d08`, Sean Gilleece and Moonlight Android contributors, GPL-3.0-only). The `XR_FB_passthrough` lifecycle (`client/openxr/src/passthrough.rs`) is ported from [ALVR](https://github.com/alvr-org/ALVR) (commit `d20d507`, MIT) and [WiVRn](https://github.com/WiVRn/WiVRn) (commit `acfb0a1`, Guillaume Meunier and Patrick Nicolas, GPL-3.0-or-later). Opt-in `-Popenxr=true` builds bundle the Khronos OpenXR Android Loader (`org.khronos.openxr:openxr_loader_for_android:1.1.49`, Apache-2.0). See [NOTICE](../NOTICE) for file-by-file credits.

On 2027-01-02 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) adapted `getAvailableApis` feature discovery and EMSS/socket mappings in `client/tizen/app/{tizen-tv-quirks.js,tizen-emss-host.js,tizen-wasm-runtime.js}` from Samsung Electronics' Tizen TV WebAssembly Emscripten library (`library_tizen_tv_wasm.js`, `library_tizen_emss.js`, `library_tizen_sockfs.js`, Copyright 2020 Samsung Electronics, MIT / UIUC-NCSA), and uses `rusty-opus` 1.2.4 (BSD-3-Clause) in `client/tizen/wasm/src/audio_pipeline.rs`. See [NOTICE](../NOTICE).

On 2027-01-02 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added the user-mode UMDF2 HID minidriver (`rubylight_vhid`) for DualSense, DualSense Edge, and Steam Deck controllers. Its DualSense Edge descriptor, Steam Deck feature replies, sealed shared-memory channel layout, and UMDF2 `mshidumdf` structure were adapted from [Punktfunk](https://git.unom.io/unom/punktfunk) (`packaging/windows/drivers/{pf-gamepad,pf-umdf-util}`, `crates/host/pf-driver-proto`, `crates/host/pf-inject`, Copyright (c) 2026 unom - Enrico Bühler, [MIT](../third-party/licenses/punktfunk-LICENSE-MIT.txt) OR Apache-2.0), built on Microsoft's [windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs) (Copyright (c) Microsoft Corporation, [MIT](../third-party/licenses/windows-drivers-rs-LICENSE-MIT.txt) OR Apache-2.0) against the public Windows `mshidumdf` ABI (no MS-PL code from `Windows-driver-samples` is copied), paired with DualSense descriptors from [Nonary/libvirtualgamepad](https://github.com/Nonary/libvirtualgamepad) (Copyright (c) 2026 Chase Payne, [MIT](../third-party/licenses/libvirtualgamepad-LICENSE.txt)) and Rubylight's security hardening. See [NOTICE](../NOTICE) for the exact files and changes.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) ported Samsung Tizen EMSS codec profile/level selection, audio track configuration and packet timing into `client/tizen/wasm/src/emss.rs`, and zero-timestamp phantom gamepad slot filtering into `client/tizen/app/tizen-input.js`, from [Moonlight Tizen](https://github.com/brightcraft/moonlight-tizen) (`wasm/wasmplayer.cpp`, `wasm/main.cpp`, and `wasm/gamepad.cpp` PR #192, GPL-3.0, Moonlight Tizen and Moonlight ChromeOS contributors). See [NOTICE](../NOTICE).

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added timing report support to Nightjar's Moonlight Android paths (Cameron Gutman and contributors, GPL-3.0) and the host's PyroWave sender (joemossjr16). [NOTICE](../NOTICE) lists the files.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) shared the Nightjar input drain derived from [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c), Cameron Gutman and contributors, GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2027-01-01 [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added optional native Play to Nightjar’s Android launch, roaming, recovery, shared audio and session paths from [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) and [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c), Cameron Gutman and contributors, GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) moved Nightjar's GF(2^8) repair code to the shared client engine. Its nanors (Joseph Calderon, MIT) and moonlight-common-c (Cameron Gutman and contributors, GPL-3.0) credits are in [NOTICE](../NOTICE).

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added USB identification to the virtual Steam Deck controller and filtered host controllers in Nightjar. The existing controller code uses [InputPlumber](https://github.com/ShadowBlip/InputPlumber) (GPLv3), [SDL](https://github.com/libsdl-org/SDL) (zlib) and [Moonlight Qt](https://github.com/moonlight-stream/moonlight-qt) by Cameron Gutman and contributors (GPL-3.0). See [NOTICE](../NOTICE).

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) kept the HTTPS peer address for Nightjar controller routing. Its HTTP client is based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0).

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) adapted [Material Design product sounds by Google](https://m2.material.io/design/sound/sound-resources.html), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), for Nightjar. [NOTICE](../NOTICE) lists the recordings and changes.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) shared the game stream's fold handling, window sizing and keyboard with Work on Android, based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) (Cameron Gutman and contributors, GPL-3.0) and [Moonlight V+](https://github.com/qiin2333/moonlight-vplus/pull/863) (qiin2333 and contributors, GPL-3.0). See [NOTICE](../NOTICE) for the files.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added the request for Steam update status to Nightjar. The existing HTTP launch code is based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors, GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) and contributor Skakrolik (#596) added a GitHub-build-only Bluetooth HID rumble fallback for Android 12+ devices where Android offers no vibrator for a Bluetooth controller (`client/app/src/main/java/com/limelight/binding/input/haptics/BluetoothHidRumbleCompanion.java`, `BluetoothHidRumbleReports.java`, `BluetoothRumbleTest.java`). The `BluetoothHidHost` `sendData`/`setReport` transport follows [Moonlight V+](https://github.com/qiin2333/moonlight-vplus) (`AndroidBluetoothHidHostTransport.kt`, qiin2333 and contributors, GPL-3.0) and [Starwire](https://github.com/SicarioGaming/Starwire) (`BluetoothHidHostLink.java` and `SendForm.java`, SicarioGaming and contributors, GPL-3.0). The Xbox Wireless Controller, 8BitDo Ultimate 3 and 8BitDo Ultimate 2.4G commands and their 20 ms pace are ported from [moonlight-tcl](https://github.com/pabragin/moonlight-tcl) (commit `441c630`, Copyright (C) 2026 Pavel Bragin, GPL-3.0; 8BitDo Ultimate 2.4G command by antoniskoutsouras). GitHub builds use [LSPosed AndroidHiddenApiBypass 6.2](https://github.com/LSPosed/AndroidHiddenApiBypass) (Copyright (C) 2021-2025 LSPosed, Apache-2.0, [text](https://www.apache.org/licenses/LICENSE-2.0); omitted from Google Play store builds via `-PgithubUpdates=false`). PlayStation Bluetooth output report layouts (`0x11` and `0x31`) and `0xA2` CRC-32 follow Linux `drivers/hid/hid-playstation.c` and [SDL](https://github.com/libsdl-org/SDL) (zlib); additional Xbox Bluetooth product IDs follow Linux `drivers/hid/hid-microsoft.c` and [xpadneo](https://github.com/atar-axis/xpadneo). See [NOTICE](../NOTICE) for the files.

On 2026-12-31 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added the height channels of 7.1.4 to Nightjar's spatial sound on Apple devices, following [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt) ([pull request 351](https://github.com/qiin2333/moonlight-qt/pull/351), commit `5e602f6e`, sirius128, qiin2333 and contributors, GPL-3.0). See [NOTICE](../NOTICE) for the files.

On 2026-12-31 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) let Nightjar's desktop stream close its sound output while it is muted in the background, following [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt) ([pull request 384](https://github.com/qiin2333/moonlight-qt/pull/384), commit `f7e56b97`, Yundi339, qiin2333 and contributors, GPL-3.0). See [NOTICE](../NOTICE) for the files.

On 2026-12-31 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) ported the joining of AV1 frames that arrive in two parts for Apple's decoder from [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt) ([pull request 168](https://github.com/qiin2333/moonlight-qt/pull/168), commit `2a2b9a8d`, `app/streaming/video/av1obu.cpp`, qiin2333 and contributors, GPL-3.0) to Nightjar. See [NOTICE](../NOTICE) for the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated Balanced timing in Nightjar's `MediaCodecVsyncPacer.java`, based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors, GPL-3.0.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated Android performance hints in Nightjar's video path from [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors and [MoreOrLessSoftware's Vulkan renderer](https://github.com/MoreOrLessSoftware/moonlight-android), both GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated Android stream startup and timing file writes in Nightjar's [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) code by Cameron Gutman and contributors, GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated heat handling in the Nightjar streaming activity and video paths based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors and [joemossjr16's PyroWave renderer](https://github.com/joemossjr16/artemis-android-pyrowave), both GPL-3.0. [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added HEVC startup feedback to Nightjar's video receive and control paths, based on [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c) by Cameron Gutman and contributors (GPL-3.0). [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) updated camera input in Nightjar's `GameOnscreenControls.java`, based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0).

On 2026-12-30 [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated USB receiver detection, display reports, decoder timing, surface timestamp limits and reporting, stall recovery and rotation in Nightjar, based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0). [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) corrected display timing in Nightjar’s video path based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0). [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) connected rear touch controls to Nightjar's stream and gamepad handling based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0). [NOTICE](../NOTICE) lists the files.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added Apple TV output at 120 Hz to Nightjar. Finding the TV's modes, selecting one and setting it back in `client/protocol/desktop-media/src/ios_bridge/tv_mode.m` are adapted from [Moonlight 120Hz](https://github.com/lajoerkk/moonlight-120hz/tree/9397c4cb32b2d4619e8ce38739a5aaed34737852) by Lauri Erkkilä (lajoerkk), a fork of [Moonlight iOS/tvOS](https://github.com/moonlight-stream/moonlight-ios) by Diego Waxemberg, Cameron Gutman and contributors, both GPL-3.0. Slowie (dwojc6) brought it to Nightjar. [NOTICE](../NOTICE) names the source file.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated camera cutout handling and Control Center navigation in Nightjar's stream activity, based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors (GPL-3.0). [NOTICE](../NOTICE) lists the changed files.

On 2026-12-28 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) added optional private network transports shared with Nightjar. [Tailscale tsnet v1.106.8](https://github.com/tailscale/tailscale/tree/v1.106.8/tsnet) comes from Tailscale Inc. and contributors (BSD-3-Clause). [ZeroTier Sockets](https://github.com/zerotier/libzt/blob/a707ea6ae0910efdc1125d04758c411e2e9ea4f9/LICENSE.txt) and the [pinned core](https://github.com/zerotier/ZeroTierOne/blob/c53c6bd9c320ea839c525972d8afba448a58606e/LICENSE.txt) are by ZeroTier, Inc. and contributors. Their version-specific BSL change licenses are Apache-2.0 effective 2026-01-01 and 2025-01-01 respectively. The [2026-12-28 patch](../client/protocol/traverse/libzt/rubylight.patch) adds a service teardown query in `src/Controls.cpp` and updates Windows SDK library selection and Android callback options in `CMakeLists.txt`. It also checks the Windows socket ABI in `src/Sockets.cpp` and handles Unicode state paths in `src/NodeService.cpp` and the core's `osdep/OSUtils.cpp` and `osdep/OSUtils.hpp`. On 2026-12-29 Rubylight added per-interface socket binding and managed IPv4 subnet routing in `src/Sockets.cpp`, `src/NodeService.cpp`, `src/VirtualTap.cpp` and `src/VirtualTap.hpp`. No commercial controller is bundled. The [source archive](../client/protocol/traverse/libzt/SOURCES.md) contains the SDK build inputs, Go packages, patch and build scripts. The [build recipes](../client/protocol/traverse/) generate binary-specific notices for Go dependencies, lwIP and the other embedded libraries. See [NOTICE](../NOTICE).

On 2026-12-30 [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added webOS timing tests in `client/protocol/webos/src/phase.rs`. Kamil Postrożny adapted [Moonshine’s phase controller](https://github.com/hgaiser/moonshine/blob/ae28881d7e1cf08d7b2550f34c10b164fe6112b1/src/session/stream/control/phase_lock.rs) by Hans Gaiser for the simulated host. See [NOTICE](../NOTICE) and the [BSD-2-Clause license](../client/CONTRIBUTORS.md#lg-tv-display-timing-tests).

On 2026-12-28 Nightjar added an ARM glibc 2.24 build of these SDKs for webOS, Apple frameworks for iOS, iPadOS and tvOS (omitting UPnP and NAT-PMP), and [Project Nayuki’s QR Code generator](https://www.nayuki.io/page/qr-code-generator-library) 1.8.0 for TV sign-in. The host console uses the same crate for its pairing QR code (`rust/host/web/Cargo.toml`, `rust/host/web/src/web/clients.rs`). Its complete MIT license is below and in [Nightjar’s credits](../client/CONTRIBUTORS.md).

Rubylight is GPL-3.0-only. Its administration console is a Svelte application served by the Rust host; the bundle includes the Svelte runtime (MIT License, Svelte Contributors), and the console's npm dependencies and their versions are recorded in `rust/web/package-lock.json`. The website's are in `www/package-lock.json`: they build its pages and are in no release. The search in its help pages runs Pagefind (MIT, Copyright (c) Pagefind, https://github.com/Pagefind/pagefind) in the visitor's browser, and its container image adds nginx with its JavaScript and Brotli modules (BSD-2-Clause) from Alpine Linux's packages. Rust package names, versions, license declarations and repositories are recorded in the packaged `rust-dependencies.json`; exact versions and registry checksums are in `Cargo.lock`. The exception is rusty_enet 0.4.0 (ENet 1.3.18, MIT), vendored with changes including the reliable window reserve for input in `client/protocol/vendor/rusty_enet` (listed in its `Cargo.toml`, notice in `NOTICE`), which has no registry checksum there. Source is available in the corresponding repository checkout. Allowed Rust dependency licenses are listed in `deny.toml`, including `MPL-2.0` (`attohttpc`, `option-ext`), `CDLA-Permissive-2.0` (`webpki-roots`), and `OFL-1.1` / `Ubuntu-font-1.0` (`epaint_default_fonts`).

On 2026-12-28 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated the Nightjar video paths based on [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman and contributors, [MoreOrLessSoftware's Vulkan renderer](https://github.com/MoreOrLessSoftware/moonlight-android) and [joemossjr16's PyroWave renderer](https://github.com/joemossjr16/artemis-android-pyrowave) (GPL-3.0). The SGSR shader retains Qualcomm Innovation Center's BSD-3-Clause license. See `NOTICE` for the affected files.

[Nonary's Sunshine Playnite Connector](https://github.com/Nonary/Vibepollo/releases/tag/2.0.0) (GPL-3.0) ships as source with Rubylight. On 2026-12-26 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) added a file play action flag to SunshinePlaynite.psm1 and updated extension.yaml through rust/release/playnite_action.py. On 2026-12-27 the same script added rust/release/playnite_started.ps1 to the module to report the selected action on game start and reconnect and updated extension.yaml. On 2026-12-28 Rubylight added the store game ID to library snapshots in SunshinePlaynite.psm1 through the same script.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) extended Nightjar's desktop quick wheel, based on [Moonlight V+](https://github.com/qiin2333/moonlight-vplus) by qiin2333 and contributors (GPL-3.0), to the Steam Controller (2026). See [NOTICE](../NOTICE) for files and HID credits.

On 2026-12-26 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) adapted Jonathan LoBue's Steam Controller (2026) settings and disconnection handling from [jlobue10/moonlight-android](https://github.com/jlobue10/moonlight-android) and [jlobue10/moonlight-qt](https://github.com/jlobue10/moonlight-qt) (both GPL-3.0) for Nightjar. The latter also supplied the Linux wired interface rule. The wired descriptor fixture in `client/protocol/desktop-media/src/steam_controller_2026/tests.rs` comes from [Nonary/libvirtualgamepad](https://github.com/Nonary/libvirtualgamepad) (`captures/sc26-report-descriptor-1.hex`, MIT, Copyright (c) 2026 Chase Payne). See `NOTICE` for the affected files.

On 2026-12-27 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) added Steam Machine receiver support to Nightjar using the receiver IDs, interface numbers and compact report layout documented in [SDL](https://github.com/libsdl-org/SDL/tree/f00dc919ca35b9756316e86c4777392de442f9b2/src/joystick) (Sam Lantinga, Valve Corporation and contributors, zlib). The 8BitDo receiver changes extend the [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) USB drivers (Cameron Gutman and contributors, GPL-3.0). See NOTICE for the files.

On 2027-01-01 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added a second paired QUIC connection for the existing clipboard sync bodies from [Foundation Sunshine](https://github.com/AlkaidLab/foundation-sunshine) and [moonlight-qt](https://github.com/qiin2333/moonlight-qt), both GPL-3.0. See [NOTICE](../NOTICE) for the contributors and files.

Clipboard images are decoded and encoded with the `png` crate 0.18 (MIT OR Apache-2.0, image-rs contributors, https://github.com/image-rs/image-png) and the DEFLATE crates it brings: `fdeflate` (MIT OR Apache-2.0), `miniz_oxide` (MIT OR Zlib OR Apache-2.0), `adler2` (0BSD OR MIT OR Apache-2.0) and `simd-adler32` (MIT). It was chosen over the `image` crate, which would add decoders the host never uses; it is pure Rust and fuzzed upstream, and `butterpollo-core`'s `clipboard_image` bounds every image's dimensions and pixel count before it allocates them.

Nightjar desktop's native bitstream layer (`client/protocol/desktop-media/src/native_decode/`, Phases 1–2 of `docs/designs/30-native-desktop-decoders.md`) parses H.264, HEVC and AV1 parameter sets and headers through cros-codecs 0.0.6 (BSD-3-Clause, Copyright 2022 The ChromiumOS Authors, https://github.com/google/crosvm/tree/main/media/libcros_codecs), used with default features only so no VA-API/V4L2 backend code is linked. Its LICENSE ships with the crate; the recorded notice follows.

```
Copyright 2022 The ChromiumOS Authors

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software without
   specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

The negotiated HEVC intra-refresh policy follows Eftimin70's Xbox workaround and the verified finite-GOP/CTB-row configuration in [Nonary/vibeshine commit 5671498](https://github.com/Nonary/vibeshine/commit/5671498664f5a8f14e959d4ba05904f11c92525c). Rubylight's Rust implementation adds paired-setting verification and restores its previous policy when the driver rejects the workaround. Startup and recovery keyframe requests remain enabled. This adaptation remains under GPL-3.0-only.

Per-app stream-menu commands (`rust/core/input-policy/src/menu_commands.rs`, the app key `menu-cmd`) follow [AlkaidLab/foundation-sunshine](https://github.com/AlkaidLab/foundation-sunshine)'s menu commands (`src/process.cpp`, `src/nvhttp/apps.cpp`, GPL-3.0, the Foundation Sunshine authors); the undo that runs when the app closes is Rubylight's. Settings backup and restore (`rust/core/session/src/settings_backup.rs`, `rust/host/stream/src/settings_backup.rs`, the tray's **Back up settings** and **Restore settings...**) follow its tray export, import and restore (v2025.1011.143611, pull request 248, GPL-3.0); the archive format, its checks and the staged restore are Rubylight's.

Forcing NVIDIA's global Vertical sync on while a stream shows the virtual display (`nvidia_virtual_display_vsync`, `rust/host/stream/src/radeon_session/release.rs`) follows [AlkaidLab/foundation-sunshine PR #1155](https://github.com/AlkaidLab/foundation-sunshine/pull/1155), commit 04d9188, its `nvenc_vdd_force_vsync` (GPL-3.0, the Foundation Sunshine authors); it runs on Rubylight's own driver-settings journal and restore.

The statistical video FEC (`rust/core/media-policy/src/statistical_fec.rs`) is ported from [AlkaidLab/foundation-sunshine](https://github.com/AlkaidLab/foundation-sunshine) commit 880f1ef, `src/streaming/fec.cpp` and `docs/dynamic-fec.zh-CN.md`; the encoder/FEC budget split in `Session::encoder_bitrate` follows its `src/video.cpp`. Both are GPL-3.0 and remain so here. Its native YUV 4:4:4 path for NVENC (commit `79423092eda6ccd011e58d04236c8f16e02765c5`, `src/nvenc/common_impl/` and the `convert_yuv444_*` shaders) was compared with LizardByte Sunshine's, where that path originates and from which Rubylight's is ported (next paragraph).

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) corrected pen tilt in `rust/linux/io/src/input/touch_pen.rs` following [Sunshine's Linux pen axes](https://github.com/LizardByte/Sunshine/blob/a991a9622cd01f06217d32e1a129b6601b8683e6/src/platform/linux/input/inputtino_pen.cpp) (LizardByte and contributors, GPL-3.0).

The `dscp_tagging` switch (`rust/core/media-policy/src/stream_policy.rs`, default on) follows [LizardByte/Sunshine#6067](https://github.com/LizardByte/Sunshine/pull/6067) (GPL-3.0, LizardByte and the Sunshine contributors).

HDR desktops streamed as SDR use ITU-R BT.2446-1 Method B. The Windows shader in `rust/windows/abi/src/shaders/color.hlsl`, shared CPU reference in `rust/core/media-policy/src/hdr/color.rs` and tests in `rust/windows/graphics/src/color.rs` are ported from `MethodBScRgbToSdr`, `LimitSdrGamut` and `test_hdr_encoding.cpp` of [AlkaidLab/foundation-sunshine PR #1387](https://github.com/AlkaidLab/foundation-sunshine/pull/1387), commit 9d761ba. GPL-3.0, Copyright (c) Foundation Sunshine authors.

On 2026-12-24 Rubylight adapted that conversion and the Foundation Sunshine HLG curve (commit 880f1ef) for `rust/linux/graphics/src/encoder/tone.rs` and `rust/linux/encode/csrc/rgb.glsl`. The shared reference also supplies the linear-light blend in `rust/linux/graphics/src/cursor.rs`. See [NOTICE](../NOTICE) for the upstream files.

AMD Direct Capture (`capture = amd`, `rust/windows/graphics/src/capture/amd_direct.rs`) follows Foundation Sunshine's `src/platform/windows/display_amd.cpp` with the AFMF capture fixes of commits 02d41dc (#151) and 804ad30 (#175). GPL-3.0, Copyright (c) Foundation Sunshine authors. The vendored AMF header `DisplayCapture.h` is AMD's (MIT), from the same AMF release as the others in `rust/windows/abi/include/AMF`.

NVENC variable bitrate and its bounds, fixed split counts and the frame budget guard in Rubylight follow the [Foundation Sunshine authors’ NVENC code](https://github.com/AlkaidLab/foundation-sunshine/tree/9a4542b42084c325a37f0565f40cf4bdc80f88e0/src/nvenc) (GPL-3.0). NVENC high refresh two-pass (`nvenc_twopass = below_120` in `rust/core/media-policy/src/nvenc.rs`) adapts the HEVC and AV1 single-pass rule in [Foundation Sunshine’s `resolve_two_pass`](https://github.com/AlkaidLab/foundation-sunshine/blob/9a4542b42084c325a37f0565f40cf4bdc80f88e0/src/nvenc/frame_budget.cpp#L61-L69) (Foundation Sunshine authors, GPL-3.0), comparing the negotiated rate in millihertz.

The NVIDIA encoder's native YUV 4:4:4 path is ported from [LizardByte/Sunshine](https://github.com/LizardByte/Sunshine) commit `ec2676b60bb8220a1807fc761bc2157e5e6dba63` (GPL-3.0, LizardByte and the Sunshine contributors): the input formats, 8-bit AYUV through an `R8G8B8A8_UINT` view and 10-bit as three `R16_UINT` planes stacked in one texture and copied through CUDA (`src/nvenc/nvenc_utils.cpp`, `nvenc_d3d11_native.cpp`, `nvenc_d3d11_on_cuda.cpp`, `src/platform/windows/display_vram.cpp`; here `rust/core/media-policy/src/nvenc.rs` and `rust/windows/graphics/src/gpu_color.rs`), the conversion shaders' output layout (`include/convert_yuv444_ps_base.hlsl`, `convert_yuv444_planar_vs.hlsl`; here the `yuv444_*` entries of `rust/windows/abi/src/shaders/color.hlsl`) and the YUV 4:4:4 capability check (`validate_encoder_capabilities` in `src/nvenc/nvenc_base.cpp`; here `rust/windows/graphics/src/nvenc/config.rs`). It remains GPL-3.0 here.

The virtual Switch 2 Pro Controller (`rust/core/input-policy/src/switch2.rs`) was written on 2026-11-13 from [Alia5/VIIPER](https://github.com/Alia5/VIIPER) commit `20aa112` (`device/ns2pro`, GPL-3.0): its USB descriptors, input report layouts, the bulk commands and their replies and the flash contents follow it. The Moonlight-to-Switch 2 button and motion mapping follows [eqnx-emu/Solstice](https://github.com/eqnx-emu/Solstice) commit `c9fdf3bc` (GPL-3.0, a Sunshine fork by Luiz Filipe Bandeira and contributors), and the axis scales, stick calibration, initialisation sequence, HD rumble encoding and motion timestamps follow SDL 3's `SDL_hidapi_switch2.c` at commit `fff6448` ([libsdl-org/SDL](https://github.com/libsdl-org/SDL), zlib license, Copyright (C) 1997-2026 Sam Lantinga; no SDL source is copied).

The DSU (cemuhook) motion server (`rust/core/input-policy/src/dsu.rs`, `rust/host/stream/src/dsu.rs`) follows the protocol of DS4Windows' DSU server, `DS4Control/UdpServer.cs` at [schmaldeo/DS4Windows](https://github.com/schmaldeo/DS4Windows) commit `ecae27a` (GPL-3.0, Jays2Kings, Ryochan7, schmaldeo and contributors), including its axis conventions (`DS4Sixaxis.cs`). Its setting names, default port 26760 and listening on every interface follow [AlkaidLab/foundation-sunshine](https://github.com/AlkaidLab/foundation-sunshine)'s `src/platform/windows/dsu_server.cpp` (GPL-3.0).

External SDKs are not a port of the original host:

- AMF headers 1.5.3 (MIT, Copyright Advanced Micro Devices, Inc.) are vendored unchanged apart from line endings in `rust/windows/abi/include/AMF`, with their license headers; see its README. The AMF runtime is loaded from the installed AMD graphics driver. SDK: https://github.com/GPUOpen-LibrariesAndSDKs/AMF.
- Native NVENC/CUDA ABI headers are vendored unchanged from FFmpeg/nv-codec-headers n13.0.19.1 (commit `88fee5c37318c991a8762d423530f91681e32e3a`), Video Codec SDK 13.0 headers. Their permission/copyright notices remain in the headers and are copied into the package. Only installed Windows system driver DLLs are loaded; no NVIDIA import library, CUDA toolkit or previous host implementation is linked. Source: https://github.com/FFmpeg/nv-codec-headers/tree/n13.0.19.1.
- PyroWave `a32b05e03d70826b19d4d11ff74fe166ed74371b`, API 1.0.0 (bitstream v1, frozen 2026-10-03 and identical on the wire to the `186f0393` bitstream Vibepollo 2.0 and its clients use); Granite `53090429539bf3404250d18fe58db971f0907c04`. `rust/tools/build_pyrowave.sh` builds the pinned upstream SDK and applies the patches in `rust/codec-patches/pyrowave`: Vibepollo 2.0's 4:4:4 payload sizing (0002) and short-decoder-block check (0003), from Punktfunk's patches 0001 and 0008 (see [PyroWave patches from Punktfunk](#pyrowave-patches-from-punktfunk)), plus incremental-distortion rate allocation and band-weighted detail preservation (0006, ported from [Nonary/Vibepollo](https://github.com/Nonary/Vibepollo) commits `83a96230`, `64d6d880`, and `2bec54f9`, GPL-3.0). Nightjar's PyroWave SDK (`client/app/src/main/jni/pyrowave-renderer/patches/0006-decoder-skip-empty-detail-bands.patch`) adds the empty detail-band skip optimization ported from [Nonary/moonlight-qt](https://github.com/Nonary/moonlight-qt) commit `0feb43f9` (GPL-3.0). The feasible-only critical FEC parity reservation (`rust/core/media-policy/src/pyrowave.rs`), negotiated capture-timing video frame header and capture-clock probes (`0x5510`/`0x5511`), `<HostPlatform>` `/serverinfo` element, and client-selected Dolby AC-3 / E-AC-3 quality negotiation (`rust/core/media-policy/src/audio_passthrough.rs`, `rust/host/gamestream/src/rtsp_server.rs`, `rust/host/stream/src/launch/negotiate.rs`) follow [Nonary/Vibepollo](https://github.com/Nonary/Vibepollo) (`2.23.1`/`2.24.0`), [Nonary/vibeshine](https://github.com/Nonary/vibeshine) (`2.23.0`, `2.25.1`, PR `#430`), and [Nonary/moonlight-qt](https://github.com/Nonary/moonlight-qt) (GPL-3.0). The encoder buffer-pool patch (Vibepollo's 0001, Punktfunk's 0004) is no longer needed: upstream now keeps those buffers in each frame context. Punktfunk's global-priority queue patch (0005) is not needed either: `pyrowave_create_device_by_compat` takes the priority, which the host sets to HIGH or REALTIME. Their source patches are retained; packaged `pyrowave-build-info.txt` records revisions and patches. MIT notices are included for PyroWave/Granite/volk. Source: https://github.com/Themaister/pyrowave/tree/a32b05e03d70826b19d4d11ff74fe166ed74371b.
- KosmicKrisp and the Vulkan loader (Nightjar for macOS, Apple silicon): `libvulkan_kosmickrisp.dylib` is Mesa 26.2.7's KosmicKrisp Vulkan-on-Metal driver by LunarG and the Mesa contributors (MIT; https://archive.mesa3d.org/mesa-26.2.7.tar.xz), built by `client/protocol/desktop-media/macos-vulkan.sh`, with SPIRV-Tools `vulkan-sdk-1.4.357.0` (Apache-2.0) linked statically and built against SPIRV-Headers `vulkan-sdk-1.4.357.0` (Khronos MIT-style license). `libvulkan.1.dylib` is the Khronos Vulkan loader `vulkan-sdk-1.4.357.0` (Apache-2.0). `libpyrowave-shared.dylib` is the PyroWave SDK with Granite and volk (MIT), with `client/scripts/pyrowave-macos/granite-0001-macos-sleep.patch` modifying Granite's `util/timer.cpp` to build on macOS. License texts: `third-party/licenses` and `Nightjar.app/Contents/Resources/Licenses`. Sources: https://gitlab.freedesktop.org/mesa/mesa/-/tree/mesa-26.2.7/src/kosmickrisp, https://github.com/KhronosGroup/SPIRV-Tools, https://github.com/KhronosGroup/SPIRV-Headers, https://github.com/KhronosGroup/Vulkan-Loader.
- The Opus DLL comes from MSYS2 UCRT64. Its installed license notice, and those of the GCC and winpthreads runtimes, are copied into the package. MSYS2 source/build recipes: https://github.com/msys2/MINGW-packages.
- FFmpeg 8.1.3 (LGPL 2.1 or later) for audio passthrough: `rust/tools/build_ffmpeg.sh` builds `avcodec-62.dll` and `avutil-60.dll` from the official source release (SHA-256 `7138d28c96d9d3e3af4ee3d8cad72741f8ffb40da90c1112235dea3ecd3178a3`) with only the AC3 and E-AC3 encoders, decoders and parser, never `--enable-gpl` or `--enable-nonfree`, and checks that they import only Windows DLLs and each other (avutil links MinGW-w64's winpthreads statically; its notice is copied into the package with the runtimes' above). The host loads them at run time (`rust/windows/graphics/src/ffmpeg.rs`) and offers only Opus and PCM without them, so a user can swap in their own build of the same version. `COPYING.LGPLv2.1`, FFmpeg's `LICENSE.md` and `build-info.txt` (source checksum, configure line, compiler) are copied into the package under `licenses/ffmpeg`. Source: https://ffmpeg.org/releases/ffmpeg-8.1.3.tar.xz.
- FFmpeg 9.1 (LGPL 2.1 or later) and x264 (GPL-2.0-or-later, commit `b35605ace3ddf7c1a5d67a2eb553f034aef41d55`) in the Linux packages: `rust/tools/build_codecs_linux.sh` builds both from the official sources (FFmpeg SHA-256 `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433`) as static libraries, FFmpeg with only the VA-API and NVENC encoders, AC3 and E-AC3, the H.264 decoder and the VA-API filters, never `--enable-gpl` or `--enable-nonfree`. On 2026-12-24 [RamazanKara's Rubylight project](https://github.com/RamazanKara/Rubylight) changed FFmpeg's `libavcodec/vaapi_encode_h265.c` to align HEVC pictures to AMD's 64x16 blocks, so that the header crops them to the right size. On 2026-12-29 it changed `libavcodec/vaapi_encode.c` and `vaapi_encode.h` to give the driver a new bitrate and buffer size with the next picture instead of only with a keyframe, and to say so in the read-only option `rubylight_live_rate`. The script holds the changes. `packaging/linux/package.sh` links them into the host, which is GPL-3.0-only. Their licence texts and `build-info.txt` (sources, configure lines, compiler, the changes) are installed under `/usr/share/licenses/rubylight/codecs`. Copies built with `packaging/linux/build.sh` or the Arch recipe use the distribution's libraries. Sources: https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz, https://code.videolan.org/videolan/x264.
- Rubylight's first-party UMDF2 VHF virtual gamepad and input driver (`rust/drivers/rubylight-vgamepad` and `rust/drivers/rubylight-vgamepad-proto`) is adapted from [Nonary/libvirtualgamepad](https://github.com/Nonary/libvirtualgamepad) (commit `93dc007`, MIT, Copyright (c) 2026 Chase Payne, including jlobue10's Steam Controller 2026 profile and NKRO keyboard + Consumer Control HID descriptors) and built from source with `rubylight-vgamepad`'s INF, shipping with `third-party/licenses/libvirtualgamepad-LICENSE.txt` and `licenses/rubylight-gamepad-MIT.txt`. Its fixed 4 ms Steam Controller state report cadence follows jlobue10's libvirtualgamepad change ([fork PR #53](https://github.com/jlobue10/libvirtualgamepad/pull/53), MIT), ported on 2026-12-26. Live bidirectional image and OS clipboard file sync (`client/protocol/core/src/clipboard_sync/offers.rs`, `rust/host/stream/src/stream/clipboard_blobs.rs`, `rust/host/stream/src/stream/clipboard_sync.rs`, `client/protocol/desktop-media/src/clipboard_files.rs`) follows the `KIND_REF`/`KIND_FILES`/`KIND_FILE_CHUNK_REQ` wire conventions, token-grouped compound bursts, pixel-hash echo suppression, and Wayland data-control design of [AlkaidLab/foundation-sunshine](https://github.com/AlkaidLab/foundation-sunshine) (`#633`, `#1385`) and [qiin2333/moonlight-qt](https://github.com/qiin2333/moonlight-qt) (`#75`, `#211`, `#214`, `#306`, `#317`, `#335`), both GPL-3.0. Setup removes earlier prebuilt virtual gamepad installations once Rubylight's device starts (`rust/setup/src/libvirtualgamepad.rs`). `nefconc.exe` (https://github.com/nefarius/nefcon) and the Sunshine Playnite Connector plugin (GPL-3.0, https://github.com/Nonary/Vibepollo) come from the pinned Vibepollo 2.0.0 release (SHA-256 `7b3500ec0c774644ce5a435a48f61c046c48494d0f18b67afa0b3561931794b7`). Its host mapping onto Steam Controller (`rust/core/input-policy/src/steam_pad.rs`) follows Vibepollo 2.0.6's `docs/steam_controller.md` (GPL-3.0); Nightjar's Bluetooth LE Steam Controller (2026) support (`28de:1303` desktop HID-over-GATT and Android Valve GATT service) follows [jlobue10/moonlight-android](https://github.com/jlobue10/moonlight-android) (GPL-3.0), [jlobue10/moonlight-qt-arm](https://github.com/jlobue10/moonlight-qt-arm) (GPL-3.0), Linux `hid-steam` (GPL-2.0+), SDL `SDL_hidapi_steam_triton.c` (zlib), and `SteamController-Android` (MIT). Rubylight no longer ships the libvirtualdisplay virtual display driver; setup removes it from earlier installations. No ViGEmBus driver or client code is included.
- NVIDIA RTX Video SDK 1.1.0 (NVIDIA RTX Video SDK License, proprietary), only in the NVIDIA component (`rust/build.ps1 -Nvidia`; unsigned, `rubylight-nvidia-component-<version>.zip` on each release, downloaded only at the user's request): archive SHA-256 `abf4f34e2b5a618e355b0d5a0365d8ecc3db4396e756e4c850a867e1ae2ed69e` from NVIDIA NGC. The adapter `rust/truehdr-runtime` (`butterpollo_truehdr.dll`, GPL-3.0, ours) links NVIDIA's NGX import library, and the component ships `nvngx_truehdr.dll` and `nvngx_vsr.dll` unmodified beside it with the SDK licence. The signed build contains none of it ([code signing policy](../docs/code-signing-policy.md#the-nvidia-component)). The per-application design of the image enhancements, the pre-encode slot RTX HDR takes first, and the scaled bilinear downsample proxy and matched-sample residual resolve for RTX Video enhancement (`rust/core/media-policy/src/nvidia_enhance.rs`, `rust/host/stream/src/nvidia_enhance.rs`, `rust/windows/graphics/src/rtx_video.rs`, `rust/windows/abi/src/shaders/rtx_video.hlsl`) follow [AlkaidLab/foundation-sunshine](https://github.com/AlkaidLab/foundation-sunshine)'s `src/platform/windows/image_enhancement/` (including `dlss_nr/hdr_filter.cpp`, GPL-3.0, Foundation Sunshine authors); the NVIDIA component's design (`rust/core/media-policy/src/nvidia_component.rs`, `rust/host/stream/src/nvidia_component.rs`, `rust/windows/graphics/src/nvidia_enhance.rs`) follows its `docs/native_sideload_components.md`, and the adapter's NGX set-up (data and feature paths, multithread protection, scratch-memory check, 400 to 2000 nit peak) its `src/platform/windows/image_enhancement/rtx_hdr/adapter/src/truehdr_adapter.cpp`.
- usbip-win2 0.9.8.1 (BSD-2-Clause, Copyright 2021-2026 Vadym Hrynchyshyn), https://github.com/vadimgrn/usbip-win2/tree/v.0.9.8.1. The original `USBip-0.9.8.1-x64.exe` is bundled unchanged with SHA-256 `38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a`. Its Authenticode signature is verified before packaging and installation. It contains the upstream Microsoft-signed drivers and original bundled runtime/license materials. The full BSD notice is shipped in `drivers/usbip/LICENSE.txt` and `licenses/usbip-win2.txt`. Rubylight's optional setup wrapper was added on 2026-10-13; the third-party installer is not modified or re-signed.
- MacUSBIP (BSD-2-Clause, Copyright 2026 Tarek Wasfy), https://github.com/tarekwasfy01/MacUSBIP. Not bundled, downloaded, linked or copied from: on a Mac the user installs its app `USBIP Client.app`, and the host runs that app's `--usbip-cli attach` once per controller after checking its bundle identifier (`com.tarekwqasfy.usbip`) and Developer ID team (`9NND3237CS`). Tried with 0.1.58.
- Windows GPU, audio, input, service and security APIs are imported through Microsoft's Rust `windows` crate. Vulkan headers define the PyroWave ABI; Vulkan is supplied by the installed graphics driver.
- The macOS host calls Apple's ScreenCaptureKit, VideoToolbox, Core Audio, CoreGraphics, CoreMedia, CoreVideo, Metal and Foundation through the [objc2](https://github.com/madsmtm/objc2) crates (`objc2-*`, `block2`, `dispatch2`; Zlib, Apache-2.0 or MIT; `objc2` itself MIT, Mads Marquart and contributors). The frameworks are part of macOS and are not shipped.
- The host compiles its embedded HLSL GPU conversion shaders through Windows' D3DCompiler API. These shaders are part of Rubylight's source; the Windows compiler and GPU driver remain system dependencies.

The standalone C programs under `rust/tests` are independent interoperability fixtures. Moonlight-common-c, nanors, FFmpeg decoding, OpenSSL and Opus are used by these fixtures and are not compiled as original host implementation code.

## Composite DualSense haptics

The USB/IP audio and haptics implementation was adapted to Rust on 2026-10-13 from [Nonary/Vibepollo 8b3ea1c4](https://github.com/Nonary/Vibepollo/tree/8b3ea1c4a41c383752475ffa551168a16b024d48), under GPL-3.0-or-later (used here under GPLv3). USB descriptors, reports and calibration derive from [Nonary/libvirtualgamepad 9edbce11](https://github.com/Nonary/libvirtualgamepad/tree/9edbce11ad71e9455867c356c8368a6b39fa2242), by Chase Payne, and HIDMaestro's composite profile under the MIT terms below. Its rumble stop on an unflagged zero-motor output report follows [Vibepollo 7a5bb9ca](https://github.com/Nonary/vibeshine/commit/7a5bb9cabc02b8baf177ad135489b35a8da1ce7e) (GPL-3.0), ported on 2026-11-09. Windows packages bundle the optional usbip-win2 installer described above, shared by native Steam Deck controllers and composite DualSense haptics.

MIT License

Copyright (c) 2026 Chase Payne
Copyright (c) 2026 HIDMaestro Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Dolby Vision RPUs from dovi_tool

The Dolby Vision profile 8.1 RPU writer in `rust/core/media-policy/src/dovi.rs` follows the syntax, default values and L1 limits of the `dolby_vision` crate 3.4.0 of [dovi_tool](https://github.com/quietvoid/dovi_tool/tree/libdovi-3.4.0) (`rpu/rpu_data_header.rs`, `rpu/rpu_data_mapping.rs`, `rpu/vdr_dm_data.rs`, `rpu/profiles/profile81.rs`, `rpu/extension_metadata/blocks`), used here under the MIT License. No dovi_tool code or crate is compiled in.

MIT License

Copyright (c) 2026 quietvoid

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Intel Video Processing Library

The Quick Sync bindings use [Intel's VPL headers](https://github.com/intel/libvpl) in `rust/windows/abi/include/vpl`, Copyright (c) 2020 Intel Corporation. See the [MIT license](../third-party/licenses/libvpl-LICENSE.txt). The Intel graphics runtime is supplied separately.

## Annex

The Windows child desktop in `rust/windows/io/src/workstation/desktop.rs`, shared with `rust/probes/src/workstation/connect.rs`, adapts Rubylight's earlier ActiveX viewer from [Annex](https://github.com/mattxslv/annex), Copyright (c) 2026 mattxslv, with [ocr1n's launcher rework](https://github.com/mattxslv/annex/pull/2). See the [MIT license](../third-party/licenses/annex-LICENSE.txt).

## mac-precision-touchpad

The virtual precision touchpad (`PrecisionTouchpad` in `rust/core/input-policy/src/virtual_hid/touchpad.rs` and `PTP_CERTIFICATION_BLOB` in `rust/core/input-policy/src/virtual_hid/descriptors.rs`) follows the report layout and the certification feature report of imbushuo's [mac-precision-touchpad](https://github.com/imbushuo/mac-precision-touchpad) SPI driver (`AmtPtpDeviceSpiKm/Hid.h`), whose SPI part is under the MIT License (the project's USB drivers are GPL-2.0 and nothing is taken from them). The full text is in `third-party/licenses/mac-precision-touchpad-LICENSE.txt`.

```
Copyright © 2018 Bingxing Wang

Permission is hereby granted, free of charge, to any person obtaining a copy of this
software and associated documentation files (the “Software”), to deal in the Software
without restriction, including without limitation the rights to use, copy, modify,
merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice shall be included in all copies
or substantial portions of the Software.

THE SOFTWARE IS PROVIDED “AS IS”, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

## PlayStation controller speaker

The speaker PCM message `0x5602` and the 20-byte speaker binding (input packet `0x55000009`) follow Nonary's wire format and rules in [Nonary/moonlight-common-c pull request 2](https://github.com/Nonary/moonlight-common-c/pull/2) (`src/ControllerSpeakerPcm.h`, merge `8101f711`) and [Nonary/vibeshine pull request 337](https://github.com/Nonary/vibeshine/pull/337) (`src/controller_speaker_pcm.h` and `docs/controller_speaker_pcm.md`, merge `c90dadd2`), both GPL-3.0-or-later; `client/protocol/core/src/ps_speaker_pcm.rs`, `rust/core/input-policy/src/ps_speaker.rs`, `client/protocol/gamestream/src/control/ps_speaker.rs` and `client/protocol/engine/src/input/speaker.rs` are Rubylight's own Rust implementation of it. Nightjar desktop's DualSense speaker over Bluetooth (`client/protocol/desktop-media/src/dualsense_bt_audio.rs`: report `0x36`'s layout, the 512-to-480 frame resampling and the Opus settings) is ported from [Nonary's moonlight-qt fork](https://github.com/Nonary/moonlight-qt) by Chase Payne, `app/streaming/input/dualsensebtaudio.h` at commit [`b72d0c2`](https://github.com/Nonary/moonlight-qt/commit/b72d0c205ac0ecf8ddcb126b36c9324f9e8f77c3) (GPL-3.0-or-later, used here under GPL-3.0), whose protocol research is mrFunkill's [decky-dualsense-wired](https://github.com/mrFunkill/decky-dualsense-wired/blob/main/research/FINDINGS.md). Its checksum is the standard CRC-32, written independently. Its paired haptics for Macs (two blocks in report `0x32`, 2026-12-31) are own code after the finding, measurements and patch by Benja444 in [nightjar issue 540](https://github.com/RamazanKara/nightjar/issues/540), who took the double block from [P5M for Mac](https://github.com/beecrepaldi-afk/P5M-mac) by beecrepaldi-afk (AGPL-3.0, commit `a977169`; no code copied); the layout is a fact read from [DS5Dongle](https://github.com/awalol/DS5Dongle) (MIT, Copyright (c) 2026 awalol, commit `eccac8c`; no code copied). The licence text is the repository's `LICENSE`.

## Nightjar desktop's Fullscreen mode rule from SDL

The desktop Settings screen predicts the display mode Windows' Fullscreen takes by SDL 3's `SDL_GetClosestFullscreenDisplayMode` (`src/video/SDL_video.c`, SDL 3.4.20, [libsdl-org/SDL](https://github.com/libsdl-org/SDL), zlib license, Copyright (C) 1997-2026 Sam Lantinga): `closest_fullscreen_mode` in `client/protocol/desktop-ui/src/ui/settings/choices.rs` follows its loop over the display's modes. The zlib notice is quoted with the port in that file and kept in `third-party/licenses/SDL-LICENSE.txt`.

Nightjar Android's `DualSenseReport.java` (`client/app/src/main/java/com/limelight/binding/input/driver/DualSenseReport.java`, from SDL's `SDL_hidapi_ps5.c`) and `SwitchProReport.java` (`client/app/src/main/java/com/limelight/binding/input/driver/SwitchProReport.java`, from SDL's `SDL_hidapi_switch.c`) are likewise adapted from [SDL](https://github.com/libsdl-org/SDL) (zlib license, Copyright (C) 1997-2026 Sam Lantinga); their in-file notices keep the SDL terms, also kept in `third-party/licenses/SDL-LICENSE.txt`. The player colours in `client/protocol/desktop-config/src/pads_view.rs` (`resting_light`) are `SDL_hidapi_ps5.c`'s too.

Nightjar's Linux and macOS builds carry SDL's driver for the GameSir G7 Pro 8K's HID mode as a patch to SDL 3.4.20 (`client/protocol/vendor/sdl3-src/patches/gamesir-hid.patch`): `src/joystick/hidapi/SDL_hidapi_gamesir.c` and the places that name it, from [SDL](https://github.com/libsdl-org/SDL)'s main branch at commit `1c9049e0e` (zlib license, Copyright (C) 1997-2026 Sam Lantinga), by Sam Lantinga, chenzw, walle and XRenWu. Changed on 2026-12-24 for SDL 3.4.20 and limited to that controller; the file keeps SDL's notice.

Nightjar's Linux and macOS builds carry [SDL](https://github.com/libsdl-org/SDL)'s fix for detecting the 8BitDo Ultimate 2 Wireless Controller when hotplugging over Bluetooth (`client/protocol/vendor/sdl3-src/patches/8bitdo-reconnect.patch`): `src/joystick/hidapi/SDL_hidapi_8bitdo.c` from commit `68c1e451a05e060d94f7884549cbd206d5fdefeb` (zlib license, Copyright (C) 1997-2026 Sam Lantinga), by Sam Lantinga. Changed on 2026-12-28 for SDL 3.4.20 and limited to that controller; the file keeps SDL's notice.

Nightjar's table of USB devices (`client/protocol/policy/src/usb_devices/models.rs`, written on 2026-12-31) knows racing wheels, flight sticks and throttles by the product IDs in [SDL](https://github.com/libsdl-org/SDL)'s `src/joystick/SDL_joystick.c` (zlib license, Copyright (C) 1997-2026 Sam Lantinga and contributors); their names were checked against the public [USB ID list](http://www.linux-usb.org/usb.ids) (Stephen J. Gowdy and contributors).

Nightjar's [Apple controller patch](../client/protocol/vendor/sdl3-src/patches/mfi-back-buttons.patch) changes `src/joystick/apple/SDL_mfijoystick.m` in [SDL 3.4.20](https://github.com/libsdl-org/SDL) (zlib, Copyright (C) 1997-2026 Sam Lantinga). NickMagic25 added mappings for back buttons and extra bumpers on 2026-12-26. The original notice remains in the source and in `third-party/licenses/SDL-LICENSE.txt`.

Nightjar's [Apple TV HDR patch](../client/protocol/vendor/sdl3-src/patches/tvos-pq-present.patch) changes `src/render/metal/SDL_render_metal.m` in [SDL 3.4.20](https://github.com/libsdl-org/SDL) (zlib, Copyright (C) 1997-2026 Sam Lantinga). NickMagic25 added HDR10 presentation on 2026-12-26. [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) updated SDR restoration and error handling on 2026-12-27 and added half-float HDR output for older Apple TV GPUs on 2027-01-01. The original notice remains in the source and in `third-party/licenses/SDL-LICENSE.txt`.

Nightjar's [Apple TV Back patch](../client/protocol/vendor/sdl3-src/patches/tvos-back-leaves.patch) changes `src/video/uikit/SDL_uikitview.m` in [SDL 3.4.20](https://github.com/libsdl-org/SDL) (zlib, Copyright (C) 1997-2026 Sam Lantinga). freender let Back go on to tvOS on 2026-12-27. On 2026-12-28, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) limited forwarding to remote Back and paired releases with presses. The original notice remains in the source and in `third-party/licenses/SDL-LICENSE.txt`.

Nightjar's [Siri Remote keys patch](../client/protocol/vendor/sdl3-src/patches/tvos-remote-keys.patch) changes `src/video/uikit/SDL_uikitview.m` and `src/events/SDL_touch.c` in [SDL 3.4.20](https://github.com/libsdl-org/SDL) (zlib, Copyright (C) 1997-2026 Sam Lantinga). NickMagic25 adapted it on 2026-12-27 (#413). On 2026-12-28, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) adapted it to follow `tvos-back-leaves.patch` and retain Back ownership. The original notice remains in the source and in `third-party/licenses/SDL-LICENSE.txt`.

Nightjar's [Apple TV keyboard patch](../client/protocol/vendor/sdl3-src/patches/tvos-keyboard-text.patch) changes `src/video/uikit/SDL_uikitviewcontroller.m` in the same SDL. cliwen21 wrote it on 2026-12-30 (#477). On 2026-12-31, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) kept its placeholder from reaching the PC, and on 2027-01-01 made Delete in an empty password field one key press. The original notice remains there too.

Nightjar's [Siri Remote swipe patch](../client/protocol/vendor/sdl3-src/patches/tvos-remote-swipe.patch) changes `src/video/uikit/SDL_uikitview.m` in the same SDL. cliwen21 wrote it on 2026-12-29 (#479). On 2026-12-31, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) adapted it to follow the mark on the remote's buttons and marked cancelled presses. The original notice remains there too.

Nightjar's [iOS/tvOS CoreAudio session patch](../client/protocol/vendor/sdl3-src/patches/ios-audio-session-close.patch) changes `src/audio/coreaudio/SDL_coreaudio.m` in [SDL 3.4.20](https://github.com/libsdl-org/SDL) (zlib, Copyright (C) 1997-2026 Sam Lantinga). On 2026-12-28, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) excluded the closing device from `CountOpenAudioDevices`, skipped category switching when no devices remain open so `AVAudioSession` deactivates cleanly, and added `SDL_HINT_AUDIO_CATEGORY="external"` so SDL leaves an app-managed stream `AVAudioSession` untouched. The original notice remains in the source and in `third-party/licenses/SDL-LICENSE.txt`.

## Share on wired Xbox controllers from Linux's xpad driver

Nightjar Android's `SHARE_FROM_END` (`client/app/src/main/java/com/limelight/binding/input/driver/XboxOneController.java`) states which wired Xbox controllers have a Share button in their input report, and where. These are facts read in the Linux kernel's `drivers/input/joystick/xpad.c` (android16-6.12, GPL-2.0-or-later, Copyright (c) 2002 Marko Friedemann and the authors named in that file). No code was copied.

## Nightjar's streaming engine, connectivity test and stage names from moonlight-common-c

On 2027-01-01 [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) added startup packet counts to Nightjar’s video receiver in `client/protocol/gamestream/src/session/video_recv.rs`.

Nightjar’s audio and video receive paths are ports of [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c) by Cameron Gutman and contributors (GPL-3.0). On 2026-12-24, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) updated audio startup and video packet counters. See the [modification notice](../NOTICE).

Nightjar's client connectivity test (`client/protocol/engine/src/connectivity.rs`) and its connection stage names and port flags (`client/app/src/main/java/com/limelight/nvstream/jni/PortFlags.java`) are ported from [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c) (`LiTestClientConnectivity`, `LiGetStageName`, `LiGetPortFlagsFromStage`, `LiGetPortFlagsFromTerminationErrorCode`, `LiStringifyPortFlags`) and shown as in [Moonlight Android](https://github.com/moonlight-stream/moonlight-android), both GPL-3.0 by Cameron Gutman and contributors. The Android app no longer carries the C library; the licence is GPL-3.0, as Rubylight's own (`LICENSE`).

## Nightjar gyroscope mapping from jvanderv42's fork

Nightjar's Apple TV controller filter (`client/protocol/desktop-media/src/gamepad.rs`) follows the extended-gamepad rule in [Moonlight iOS/tvOS](https://github.com/moonlight-stream/moonlight-ios/blob/master/Limelight/Input/ControllerSupport.m) by Cameron Gutman and contributors (GPL-3.0). Nightjar checks the SDL controller mapping for a shoulder button.

Nightjar's per-controller gyroscope mapping (axis choice, inversion and sensitivity, the Flydigi Apex 4 and Vader 4 Pro preset) and its in-stream motion readings are ported from [jvanderv42's Nightjar fork](https://github.com/jvanderv42/nightjar) at commit d0e14cf25 (GPL-3.0): `client/app/src/main/java/com/limelight/binding/input/GyroAxisTransformer.java`, `GyroMappingPreferences.java`, `GyroDiagnosticOverlay.java` and `client/app/src/main/java/com/limelight/preferences/GyroProfileEditor.java`. The desktop client's gyroscope axes and sensitivity (`client/protocol/desktop-media/src/gamepad.rs`) follow the same design. It remains under GPL-3.0.

## Nightjar's vibration frames for the Razer Kishi

`KishiFrames.java` and `KishiFrameHapticsSink.java` in `client/app/src/main/java/com/limelight/binding/input/haptics/` are Nightjar's own code, written on 2026-12-23 and 2026-12-24, except `frequencyIndex`, which is adapted from `RazerHaptics.java` of [DELOS](https://github.com/DELOS-STREAM/DELOS-android) (GPL-3.0, commit `7f6028b`). The bytes of a frame and the controller's behaviour are facts published by [rumblebridge](https://github.com/Mokomis/rumblebridge) (MIT, Copyright (c) 2026 Mokomis, commit `ee612c4`), [HapticBridge](https://github.com/Xuhk12426/HapticBridge) (MIT, Copyright (c) 2026 HapticBridge contributors, commit `59fc32c`), [moonlight-vplus-r](https://github.com/peterHPY/moonlight-vplus-r) by peterHPY (GPL-3.0, commit `3148262`) and [DELOS](https://github.com/DELOS-STREAM/DELOS-android) (GPL-3.0, commit `7f6028b`). `NOTICE` says what came from whom.

## Nightjar's VRR repeat timing

On 2026-12-27 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) adapted the first-packet check from [Nonary's moonlight-qt](https://github.com/Nonary/moonlight-qt/tree/064249bf8bb475c8580bc913a34aefb62ea8b811/app/streaming/video/ffmpeg-renderers) (Chase Payne and contributors, GPL-3.0). Nightjar uses the adjacent RTP timestamps and scan margins from `CompositionGapRefresh` and `VrrPacingWorker::notifyFrameStart` to veto a Wayland or Windows repeat when the next picture needs that scan. See [NOTICE](../NOTICE) for the files and the moonlight-common-c receiver credits.

## Nightjar's automatic mouse mode from Nonary's moonlight-qt fork

The state machine of Nightjar's automatic mouse mode, which switches between captured and desktop pointer input, is ported from jtsorlinis's [pull request 30](https://github.com/Nonary/moonlight-qt/pull/30) to [Nonary's moonlight-qt fork](https://github.com/Nonary/moonlight-qt) at commit `2a88ba569` (GPL-3.0): `app/streaming/input/cursormodepolicy.h` and its tests, `tests/input/tst_cursormodepolicy.cpp`, with the same thresholds. It is `Policy` in `client/protocol/policy/src/cursor_mode.rs`, shared by both apps (Android through `client/protocol/android/src/policy_input/cursor_mode.rs`), with its tests in `client/protocol/policy/src/cursor_mode/tests.rs`. Its echo suppression and the rest of automatic mouse mode are Nightjar's own. It remains under GPL-3.0.

## Nightjar plugin faces

On 2026-12-30 Rubylight contributors made and renamed static subsets of [Source Serif 4](https://github.com/adobe-fonts/source-serif) (2014 The Source Serif 4 Project Authors, 2014–2021 Adobe Systems Incorporated), [Nunito](https://github.com/googlefonts/nunito) (2014 The Nunito Project Authors), [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) (2020 The JetBrains Mono Project Authors) and [Pixelify Sans](https://github.com/eifetx/Pixelify-Sans) (2021 The Pixelify Sans Project Authors). The four faces and added symbols are under the SIL Open Font License 1.1 in [PluginFonts-OFL.txt](../client/app/src/main/assets/PluginFonts-OFL.txt). [The subset script](../client/scripts/plugin_fonts.py) records the source revision, weights, characters and added symbols.

## Nightjar backups

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated Nightjar's Android backup manager to save the local plugin choice in manual backups. The backup workflow in `client/app/src/main/java/com/limelight/backup/ClientBackupManager.java` follows [Moonlight V+](https://github.com/qiin2333/moonlight-vplus) by qiin2333 and contributors, commit 5840bab3, GPL-3.0.

## Nightjar's controller button hints from Moonlight V+ PC

Nightjar's button hints follow the connected controller: Xbox letters, PlayStation symbols or Switch labels. The styles and their labels are ported from [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt) (GPL-3.0, qiin2333 and contributors; `app/streaming/input/gamepadglyphs.h` and `SdlGamepadKeyNavigation::detectUiStyle`): `client/protocol/policy/src/input_glyphs.rs`, shared by both apps (Android through `client/protocol/android/src/policy_ui_70.rs` and `client/app/src/main/java/com/limelight/ui/InputSource.java`), and the desktop's drawing in `client/protocol/desktop-ui/src/glyphs.rs`. It remains under GPL-3.0.

## Nightjar's MediaTek decoder keys from Artemis and the derflacco fork

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) adapted the XRing HEVC options and fallback reported by KafuuChino657 in [Moonlight V+ #1062](https://github.com/qiin2333/moonlight-vplus/pull/1062) (qiin2333 and contributors, GPL-3.0) for Nightjar's opt-in decoder flags and benchmark. [NOTICE](../NOTICE) lists the files.

Nightjar's decoder low-latency setup and vendor key tables (`client/app/src/main/java/com/limelight/binding/video/MediaCodecHelper.java` and `VendorLowLatencyKeys.java`) follow [Artemis](https://github.com/ClassicOldSong/moonlight-android) (GPL-3.0, ClassicOldSong and contributors; the MediaTek flags are alonsojr1980's commits `b84a9ec1` and `f836c8d6`) and [derflacco's fork of it](https://github.com/derflacco/moonlight-android) (GPL-3.0), whose "Artemide" releases are built from its branch `Artemide_Experimental_Async`: the MediaTek preset set by decoder name, the operating rate without the real-time priority, and the Tegra keys. The MediaTek key list of Nightjar's preset is that of the branch's first configure try at its commit `32e38f0e` (its `359f83c3` removed the four skip and drop keys; its `8dc03f3f` had put one preset at boost and clock level 1 in place of a stronger and a milder one; the `pq` key never existed on that branch), with boost and clock level 1, without the `ultra-low-latency` key (the fork keeps it behind a setting) and the real-time priority, and with Nightjar's own `low-latency.mode.value`. The license text is the repository's `LICENSE`. It remains under GPL-3.0. Nightjar's TV display compatibility dot (`client/app/src/main/java/com/limelight/ui/CompositorHeartbeat.java` and its test `CompositorHeartbeatTest.java`) is ported from the fork's `app/src/main/java/com/limelight/ui/CompositorHeartbeat.java` and its test, branch `Artemide_Experimental_Async`, commit `784b4eca`, under the same license.

The base work and rest intervals for Balanced, Strong and Sustained and the battery temperature limits in `client/app/src/main/java/com/limelight/binding/video/DecoderCpuWarmup.java` follow [derflacco's CpuWarmUp.java](https://github.com/derflacco/moonlight-android/blob/bfdadbb88009c0369bc3bc66bd22ecbc63c9bbd0/app/src/main/java/com/limelight/perf/CpuWarmUp.java) (GPL-3.0). Nightjar keeps its own worker limits and foreground, thermal and Battery Saver checks.

The opt-in "Full frame rate" choice for MediaTek TVs (`VendorLowLatencyKeys.java`, `MediaCodecLowLatencyOptions.java`; added on 2026-12-24) sends the key set XT-Martinez published in [moonlight-android issue 1406](https://github.com/moonlight-stream/moonlight-android/issues/1406), which the `mtk-tv` profile of [Punktfunk](https://github.com/punktfunk/punktfunk) (`clients/android/native/src/codec_format.rs`, MIT OR Apache-2.0) sends too. No code was copied.

Leaving the HDR10+ SEI out of the frames a MediaTek Dolby Vision decoder gets (`HdrBitstream.java`), added on 2026-12-24, follows findings documented in [Kodi pull request 24584](https://github.com/xbmc/xbmc/pull/24584), [androidx/media issue 1895](https://github.com/androidx/media/issues/1895) and [pull request 3085](https://github.com/androidx/media/pull/3085). No code was copied.

The opt-in Fast V-Sync cooperative pacing loop (`client/app/src/main/java/com/limelight/binding/video/NanoPacer.java`), opt-in Immediate frame release (`releaseOutputBuffer(index, 0L)`), and opt-in MediaTek Boost keys (`media.low-latency.enable`, `vendor.low-latency.enable`, `ultra-low-latency`, `KEY_PRIORITY = 0`, and try 1 `vdec-lowlatency` in `MediaCodecLowLatencyOptions.java`) are adapted from `derflacco/moonlight-android` branch `Artemide_Experimental_Async` (`NanoPacer.java` commit `6796bc6c`, `MediaCodecHelper.java`/`MediaCodecDecoderRenderer.java` commit `bfdadbb8`, GPL-3.0).

On 2026-12-29 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo, GPL-3.0-only) adapted Nightjar's opt-in GitHub-only hardware keyboard accessibility service (`client/app/src/main/java/com/limelight/binding/input/KeyboardAccessibilityService.java` and `client/app/src/main/res/xml/keyboard_accessibility_service.xml`) from [Artemis](https://github.com/ClassicOldSong/moonlight-android) (branch `moonlight-noir`, commit `030c79fd9f`, axi, ClassicOldSong and contributors, GPL-3.0), omitting window-content retrieval, stripping the service in store builds, and gating interception strictly to focused streams with Send system keys enabled.

## XInput pad that works without focus

The gamepad driver's XInput pad (`rust/drivers/rubylight-vgamepad-proto/src/xinput/`, `rust/drivers/rubylight-vgamepad/driver/src/xinput.rs`, `rust/windows/io/src/input/xinput_pad.rs`) was written for Rubylight on 2026-12-22 and contains no copied code. The interface class, control codes, and request and reply layouts are facts documented by [HIDMaestro 5cf2311](https://github.com/hifihedgehog/HIDMaestro/tree/5cf2311) (MIT, Copyright (c) 2026 HIDMaestro Contributors; notice under [Composite DualSense haptics](#composite-dualsense-haptics)), [Punktfunk f09a232](https://github.com/punktfunk/punktfunk/tree/f09a232)'s `pf-xusb` (MIT OR Apache-2.0, Copyright (c) 2026 unom - Enrico Bühler; notice under [the ports from Punktfunk](#rubylight-74-transport-crypto-and-recovery-ports-from-punktfunk)), [Musa.Veil 491b3eb](https://github.com/MiroKaku/Musa.Veil/tree/491b3eb) (MIT) and [XInputHooker f31d644](https://github.com/nefarius/XInputHooker/tree/f31d644) (MIT, Copyright (c) 2016 Benjamin Höglinger). [NOTICE](../NOTICE) says which fact came from where.

On 2026-12-28 the pads of a stream at the PC became pads of the PC's own Windows session while a background game can start (`rust/windows/io/src/input/xinput_pad.rs`, `rust/windows/io/src/workstation/controllers/watch.rs`). Giving each player's controller to the session it plays in, so that every player is the first one there, is the idea of [Nonary's Multiseat](https://github.com/Nonary/Multiseat/tree/de43c95) for Amaterasu and Tsuki (Chase Payne). No code was taken from it: that repository states no licence for its host plugin.

## PyroWave patches from Punktfunk

The PyroWave SDK patches `0002-payload-data-444-sizing` and `0003-decoder-reject-short-block` in `rust/codec-patches/pyrowave` are adapted from patches 0001 and 0008 of [Punktfunk](https://git.unom.io/unom/punktfunk) (MIT OR Apache-2.0), used here under the MIT License. They are compiled into the shipped `libpyrowave-shared-1.dll`.

On 2026-12-27 Rubylight adapted Punktfunk (Copyright © 2026 unom - Enrico Bühler, MIT) for the same PyroWave and Granite revisions by Hans-Kristian Arntzen (MIT).

- `client/app/src/main/jni/pyrowave-renderer/patches/0007-decoder-bound-packet-storage.patch` adapts 0015, 0018 and 0019 for packet bounds and exception handling in `pyrowave_decoder.cpp` and `pyrowave_c.cpp`, with new tests in `pyrowave_c_test.cpp`.
- `rust/codec-patches/pyrowave/linux/0022-bound-encode-waits.patch` adapts 0022 for bounded Linux GPU readback in `pyrowave_c.cpp`.
- `rust/codec-patches/pyrowave/0007-encoder-slot-views.patch` adapts 0010 and 0023 in `pyrowave_c.cpp` for Windows D3D11 imports.
- `client/app/src/main/jni/pyrowave-renderer/patches/0008-renderer-fragment-views.patch` adapts 0012 for renderer-owned views in `pyrowave_c.cpp`, `renderer_slot.hpp` and `pyrowave_c_test.cpp`. The renderer integration is in `pyrowave_device.cpp`, `pyrowave_present.cpp` and `pyrowave_renderer_internal.h`.

## PyroWave allocation and completion fixes

On 2026-12-27 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) adapted the following [PyroWave](https://github.com/Themaister/pyrowave) changes, Copyright (c) 2025 Hans-Kristian Arntzen, under MIT.

- `client/app/src/main/jni/pyrowave-renderer/patches/0009-decoder-atomic-linear-images.patch` adapts [KafuuChino657's PR 39](https://github.com/Themaister/pyrowave/pull/39) in `pyrowave_decoder.cpp`.
- `rust/codec-patches/pyrowave/0008-encoder-quant-scratch.patch` adapts [gleb64's PR 37](https://github.com/Themaister/pyrowave/pull/37) in `pyrowave_encoder.cpp` to count rounded wavelet blocks.
- `rust/codec-patches/pyrowave/0009-check-encoder-completion.patch` and `client/app/src/main/jni/pyrowave-renderer/patches/0010-check-decoder-completion.patch` adapt [karsyboy's 4c614063](https://github.com/karsyboy/pyrowave/commit/4c614063) in `pyrowave_c.cpp` for submitted work and failed scaler calls.

## Nightjar's Android PyroWave renderer from artemis-android-pyrowave

Nightjar's Android PyroWave renderer is adapted from [joemossjr16/artemis-android-pyrowave](https://github.com/joemossjr16/artemis-android-pyrowave) at commit `387d3a5c` (GPL-3.0): `client/app/src/main/jni/pyrowave-renderer/pyrowave_device.cpp`, `pyrowave_hdr_timing.cpp`, `pyrowave_pipeline.cpp`, `pyrowave_present.cpp`, `pyrowave_probe.cpp`, `pyrowave_renderer.cpp` and `pyrowave_warp.cpp`, `pyrowave_renderer_internal.h` and `pyrowave_vulkan.h` in the same folder, and `PyroWaveDecoderRenderer.java` (`client/app/src/main/java/com/limelight/binding/video/PyroWaveDecoderRenderer.java`). The shipped notice is in `client/app/src/main/assets/pyrowave_notices.txt`.

## Nightjar's Vulkan renderer from Moonlight-X

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) updated motion cover timing in MoreOrLessSoftware's Moonlight-X Vulkan renderer and HDR10 presentation in the Moonlight Android video path by Cameron Gutman and contributors. See [NOTICE](../NOTICE) for the GPL-3.0 file credits.

On 2026-12-30 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) added Android HDR dataspace checks to the Moonlight-X and MediaCodec paths and corrected missing light levels in both the Moonlight-X and PyroWave renderers. It also removed unused capture-latency counters from the Moonlight-X port by MoreOrLessSoftware. The GPL-3.0 credits and affected files are in the [modification notice](../NOTICE).

On 2026-12-21, [RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) updated the frame pacer and HDR metadata queue. The [modification notice](../NOTICE) also covers the changes to the other ports in this profiling pass.

Nightjar's Vulkan renderer for MediaCodec streams is adapted from [MoreOrLessSoftware/moonlight-android](https://github.com/MoreOrLessSoftware/moonlight-android) at commit `3e6665e7d192ac5e7f639f8f8172cda04701924e` (GPL-3.0): the renderer files in `client/app/src/main/jni/vulkan` (including `frame_pacer` and `present_scheduler`) and `VulkanRendererBridge.java` (`client/app/src/main/java/com/limelight/binding/video/VulkanRendererBridge.java`), as `client/app/src/main/jni/vulkan/SOURCE` records. The shipped notice is in `client/app/src/main/assets/pyrowave_notices.txt`.

## Rubylight virtual display driver

`rust/drivers/rubylight-vdisplay` (the UMDF IddCx driver), `rust/drivers/rubylight-vdisplay-proto` (its host-driver protocol, used by the host), and the host's `idd-push` capture are based on punktfunk's `pf-vdisplay`, `wdk-iddcx`, `pf-umdf-util`, and `pf-driver-proto` by Enrico Bühler (unom), [punktfunk](https://git.unom.io/unom/punktfunk) (originally forked from 0.44.0 commit `c5ed113` on 2026-10-15) under MIT OR Apache-2.0 and kept under those licenses; the full texts are in `rust/drivers/rubylight-vdisplay/LICENSE-MIT` and `LICENSE-APACHE`. Rubylight keeps its own driver identity, control protocol, host-shared texture/fence ring, and opt-in hardware cursor separation. punktfunk's INF was itself adapted from [MolotovCherry/virtual-display-rs](https://github.com/MolotovCherry/virtual-display-rs) (MIT) and SudoVDA's control-device DACL. The driver workspace vendors [microsoft/windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs) 0.5.1 (`wdk-build`, `wdk-sys`; Copyright (c) Microsoft Corporation, MIT OR Apache-2.0) with punktfunk's added IddCx bindings. Their license texts are kept per crate in `rust/drivers/rubylight-vdisplay/vendor/wdk-sys/LICENSE-MIT` and `LICENSE-APACHE` and in `rust/drivers/rubylight-vdisplay/vendor/wdk-build/LICENSE-MIT` and `LICENSE-APACHE`.

MIT License

Copyright (c) 2026 unom - Enrico Bühler

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Rubylight 7.4 transport, crypto and recovery ports from Punktfunk

Rubylight 7.4's parity work ([design](../docs/designs/30-r71-parity.md)) ports or adapts parts of [Punktfunk](https://github.com/punktfunk/punktfunk) (upstream [git.unom.io/unom/punktfunk](https://git.unom.io/unom/punktfunk)) by Enrico Bühler (unom), version 0.48.0 at commit `f197660`. Punktfunk is licensed MIT OR Apache-2.0; Rubylight uses it under the MIT License below, and the ported code is distributed as part of Rubylight under GPL-3.0-only. Both upstream texts are kept in `third-party/licenses/punktfunk-LICENSE-MIT.txt` and `third-party/licenses/punktfunk-LICENSE-APACHE.txt`. `NOTICE` lists every part with its Punktfunk source files and the Rubylight files it lands in, and each ported file names Punktfunk in its header comment. In short:

| Area | Punktfunk source | Rubylight |
| --- | --- | --- |
| GF(2^16) video FEC | `crates/core/punktfunk-core/src/fec/gf16.rs`, `fec/mod.rs` | `client/protocol/core/src/fec_gf16.rs`, `client/protocol/gamestream/src/fec_gf16.rs`, `client/protocol/wire/src/fec.rs` (shared coder adapted 2026-12-21), `rust/core/media-policy/src/fec_gf16.rs` |
| Lossless 16/24-bit PCM, loss-gated audio redundancy | `crates/core/punktfunk-core/src/audio/pcm.rs`, `audio/recovery.rs` | `client/protocol/core/src/audio_ext.rs`, `rust/core/media-policy/src/audio_passthrough.rs` |
| Certificate-bound SPAKE2 PIN pairing, ChaCha20-Poly1305 session cipher | `crates/core/punktfunk-core/src/quic/pake.rs`, `quic/pairing.rs`, `crypto.rs` | `rust/core/crypto/src/spake2.rs`, `rust/core/crypto/src/aead_media.rs`, `client/protocol/wire/src/spake2.rs`, `client/protocol/wire/src/aead_media.rs` |
| Deterministic bitrate and pacing simulator | `crates/core/punktfunk-core/src/abr/sim/` | `rust/core/media-policy/src/abr_sim/`, also used by `rust/core/media-policy/src/native_sim/` since 2027-01-01; its wiring of the controllers moved to `rust/core/media-policy/src/picture_control.rs` on 2027-01-01 |
| Post-loss recovery gate, client-acknowledged long-term references | `crates/core/punktfunk-core/src/reanchor.rs`, `crates/client/punktfunk-ffi/src/reanchor.rs`, `crates/host/pf-encode-core` | `client/protocol/policy/src/reanchor_gate.rs`, `rust/core/media-policy/src/ltr.rs` |
| Reopening an AMD encoder before its unspent rate budget overflows (2026-12-28) | `crates/host/pf-encode-core/src/unspent.rs`, `crates/host/pf-encode-win/src/windows/amf.rs` | `rust/windows/graphics/src/amf/unspent.rs`, `amf.rs`, `amf/create.rs`, `amf/output.rs`, `amf/submit.rs` |
| Standalone Kodi/LibreELEC systemd handoff (2027-01-02; never linked into Apple targets) | `packaging/kodi/script.punktfunk/{session.sh,default.py}` | `client/kodi/addon/script.nightjar/{session.sh,default.py}` (MIT text bundled in `licenses/punktfunk-LICENSE-MIT.txt`) |

## Kodi / LibreELEC companion shared libraries

The standalone `script.nightjar` add-on (`client/kodi/companion_libs.json`, fetched by `client/kodi/scripts/fetch_companion_libs.py` with pinned SHA-256 checksums and loaded only by Nightjar via `LD_LIBRARY_PATH`, never by Kodi) packages Debian 12 (bookworm) binaries for libraries absent from stock LibreELEC 12.2.1:

- `libopus0` 1.3.1-3 (`libopus.so.0`, `aarch64` and `x86_64`) — Xiph.Org Foundation and contributors, BSD-3-Clause (`client/kodi/addon/script.nightjar/licenses/libopus0-copyright.txt`).
- `libva2` 2.17.0-1 (`libva.so.2`, `aarch64`) and `libva-drm2` 2.17.0-1 (`libva-drm.so.2`, `aarch64`) — Intel Corporation and contributors, MIT (`client/kodi/addon/script.nightjar/licenses/libva2-copyright.txt`, identical upstream copyright file for both packages).

On `x86_64`, LibreELEC 12.2.1 already ships `libva.so.2` and `libva-drm.so.2` matching its video drivers, so the `x86_64` add-on folder ships only `libopus.so.0` to avoid shadowing system `libva`. All bundled libraries require at most `GLIBC_2.34` (LibreELEC 12.2.1 ships `glibc 2.38`) and have no `libstdc++` dependency.

Dependencies these ports bring are recorded in `rust-dependencies.json` and `Cargo.lock`, not ported: `reed-solomon-simd` 3.1 (MIT, Anders Trier Olesen; a port of Christopher A. Taylor's Leopard-RS, BSD-3-Clause) for GF(2^16) in `rubylight-wire` (the `video-fec` feature used by `butterpollo-media-policy` and `nightjar-core`), `spake2` (MIT OR Apache-2.0) and `chacha20poly1305` (Apache-2.0 OR MIT). Punktfunk's vendored `fec-rs` (BSD-2-Clause, Hans Gaiser) is not used; Rubylight keeps its own GF(2^8) Reed-Solomon. The MIT notice under which Rubylight uses Punktfunk:

MIT License

Copyright (c) 2026 unom - Enrico Bühler

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## SADIE II HRTF data

Headphone surround renders with head-related impulse responses derived from the SADIE II database (subject D1, the Neumann KU100 dummy head, 48 kHz), Copyright 2018, University of York, AudioLab, Department of Electronic Engineering, licensed under the Apache License, Version 2.0: [Zenodo record 10886409](https://zenodo.org/records/10886409), file `D1_HRIR_SOFA.zip`. Rubylight changed them: it picked nine horizontal directions, applied diffuse-field equalization, made each filter minimum phase with its measured arrival time, symmetrized the left and right halves, trimmed the common onset and shortened them to 256 taps. `rust/tools/hrir/generate.py` makes `rust/core/media-policy/src/audio_dsp/hrir_sadie2_ku100_48k.bin` from the original download and records each step in its `.json` manifest; the upstream license is also in `rust/core/media-policy/src/audio_dsp/LICENSE-SADIE-II.txt`.

Citation: C. Armstrong, L. Thresh, D. Murphy and G. Kearney, "A Perceptual Evaluation of Individual and Non-Individual HRTFs: A Case Study of the SADIE II Database", Applied Sciences 8(11):2029, 2018, https://doi.org/10.3390/app8112029.

```text

                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      "License" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      "Licensor" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.

      "Legal Entity" shall mean the union of the acting entity and all
      other entities that control, are controlled by, or are under common
      control with that entity. For the purposes of this definition,
      "control" means (i) the power, direct or indirect, to cause the
      direction or management of such entity, whether by contract or
      otherwise, or (ii) ownership of fifty percent (50%) or more of the
      outstanding shares, or (iii) beneficial ownership of such entity.

      "You" (or "Your") shall mean an individual or Legal Entity
      exercising permissions granted by this License.

      "Source" form shall mean the preferred form for making modifications,
      including but not limited to software source code, documentation
      source, and configuration files.

      "Object" form shall mean any form resulting from mechanical
      transformation or translation of a Source form, including but
      not limited to compiled object code, generated documentation,
      and conversions to other media types.

      "Work" shall mean the work of authorship, whether in Source or
      Object form, made available under the License, as indicated by a
      copyright notice that is included in or attached to the work
      (an example is provided in the Appendix below).

      "Derivative Works" shall mean any work, whether in Source or Object
      form, that is based on (or derived from) the Work and for which the
      editorial revisions, annotations, elaborations, or other modifications
      represent, as a whole, an original work of authorship. For the purposes
      of this License, Derivative Works shall not include works that remain
      separable from, or merely link (or bind by name) to the interfaces of,
      the Work and Derivative Works thereof.

      "Contribution" shall mean any work of authorship, including
      the original version of the Work and any modifications or additions
      to that Work or Derivative Works thereof, that is intentionally
      submitted to Licensor for inclusion in the Work by the copyright owner
      or by an individual or Legal Entity authorized to submit on behalf of
      the copyright owner. For the purposes of this definition, "submitted"
      means any form of electronic, verbal, or written communication sent
      to the Licensor or its representatives, including but not limited to
      communication on electronic mailing lists, source code control systems,
      and issue tracking systems that are managed by, or on behalf of, the
      Licensor for the purpose of discussing and improving the Work, but
      excluding communication that is conspicuously marked or otherwise
      designated in writing by the copyright owner as "Not a Contribution."

      "Contributor" shall mean Licensor and any individual or Legal Entity
      on behalf of whom a Contribution has been received by Licensor and
      subsequently incorporated within the Work.

   2. Grant of Copyright License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      copyright license to reproduce, prepare Derivative Works of,
      publicly display, publicly perform, sublicense, and distribute the
      Work and such Derivative Works in Source or Object form.

   3. Grant of Patent License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      (except as stated in this section) patent license to make, have made,
      use, offer to sell, sell, import, and otherwise transfer the Work,
      where such license applies only to those patent claims licensable
      by such Contributor that are necessarily infringed by their
      Contribution(s) alone or by combination of their Contribution(s)
      with the Work to which such Contribution(s) was submitted. If You
      institute patent litigation against any entity (including a
      cross-claim or counterclaim in a lawsuit) alleging that the Work
      or a Contribution incorporated within the Work constitutes direct
      or contributory patent infringement, then any patent licenses
      granted to You under this License for that Work shall terminate
      as of the date such litigation is filed.

   4. Redistribution. You may reproduce and distribute copies of the
      Work or Derivative Works thereof in any medium, with or without
      modifications, and in Source or Object form, provided that You
      meet the following conditions:

      (a) You must give any other recipients of the Work or
          Derivative Works a copy of this License; and

      (b) You must cause any modified files to carry prominent notices
          stating that You changed the files; and

      (c) You must retain, in the Source form of any Derivative Works
          that You distribute, all copyright, patent, trademark, and
          attribution notices from the Source form of the Work,
          excluding those notices that do not pertain to any part of
          the Derivative Works; and

      (d) If the Work includes a "NOTICE" text file as part of its
          distribution, then any Derivative Works that You distribute must
          include a readable copy of the attribution notices contained
          within such NOTICE file, excluding those notices that do not
          pertain to any part of the Derivative Works, in at least one
          of the following places: within a NOTICE text file distributed
          as part of the Derivative Works; within the Source form or
          documentation, if provided along with the Derivative Works; or,
          within a display generated by the Derivative Works, if and
          wherever such third-party notices normally appear. The contents
          of the NOTICE file are for informational purposes only and
          do not modify the License. You may add Your own attribution
          notices within Derivative Works that You distribute, alongside
          or as an addendum to the NOTICE text from the Work, provided
          that such additional attribution notices cannot be construed
          as modifying the License.

      You may add Your own copyright statement to Your modifications and
      may provide additional or different license terms and conditions
      for use, reproduction, or distribution of Your modifications, or
      for any such Derivative Works as a whole, provided Your use,
      reproduction, and distribution of the Work otherwise complies with
      the conditions stated in this License.

   5. Submission of Contributions. Unless You explicitly state otherwise,
      any Contribution intentionally submitted for inclusion in the Work
      by You to the Licensor shall be under the terms and conditions of
      this License, without any additional terms or conditions.
      Notwithstanding the above, nothing herein shall supersede or modify
      the terms of any separate license agreement you may have executed
      with Licensor regarding such Contributions.

   6. Trademarks. This License does not grant permission to use the trade
      names, trademarks, service marks, or product names of the Licensor,
      except as required for reasonable and customary use in describing the
      origin of the Work and reproducing the content of the NOTICE file.

   7. Disclaimer of Warranty. Unless required by applicable law or
      agreed to in writing, Licensor provides the Work (and each
      Contributor provides its Contributions) on an "AS IS" BASIS,
      WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
      implied, including, without limitation, any warranties or conditions
      of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
      PARTICULAR PURPOSE. You are solely responsible for determining the
      appropriateness of using or redistributing the Work and assume any
      risks associated with Your exercise of permissions under this License.

   8. Limitation of Liability. In no event and under no legal theory,
      whether in tort (including negligence), contract, or otherwise,
      unless required by applicable law (such as deliberate and grossly
      negligent acts) or agreed to in writing, shall any Contributor be
      liable to You for damages, including any direct, indirect, special,
      incidental, or consequential damages of any character arising as a
      result of this License or out of the use or inability to use the
      Work (including but not limited to damages for loss of goodwill,
      work stoppage, computer failure or malfunction, or any and all
      other commercial damages or losses), even if such Contributor
      has been advised of the possibility of such damages.

   9. Accepting Warranty or Additional Liability. While redistributing
      the Work or Derivative Works thereof, You may choose to offer,
      and charge a fee for, acceptance of support, warranty, indemnity,
      or other liability obligations and/or rights consistent with this
      License. However, in accepting such obligations, You may act only
      on Your own behalf and on Your sole responsibility, not on behalf
      of any other Contributor, and only if You agree to indemnify,
      defend, and hold each Contributor harmless for any liability
      incurred by, or claims asserted against, such Contributor by reason
      of your accepting any such warranty or additional liability.

   END OF TERMS AND CONDITIONS

   APPENDIX: How to apply the Apache License to your work.

      To apply the Apache License to your work, attach the following
      boilerplate notice, with the fields enclosed by brackets "[]"
      replaced with your own identifying information. (Don't include
      the brackets!)  The text should be enclosed in the appropriate
      comment syntax for the file format. We also recommend that a
      file or class name and description of purpose be included on the
      same "printed page" as the copyright notice for easier
      identification within third-party archives.

   Copyright [yyyy] [name of copyright owner]

   Licensed under the Apache License, Version 2.0 (the "License");
   you may not use this file except in compliance with the License.
   You may obtain a copy of the License at

       http://www.apache.org/licenses/LICENSE-2.0

   Unless required by applicable law or agreed to in writing, software
   distributed under the License is distributed on an "AS IS" BASIS,
   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
   See the License for the specific language governing permissions and
   limitations under the License.
```

## Bundled components

These components ship with their license texts beside them: libadrenotools (BSD-2-Clause, Copyright (c) 2021 Billy Laws, https://github.com/bylaws/libadrenotools at `8fae8ce254dfc1344527e05301e43f37dea2df80`; text in `client/app/src/main/assets/pyrowave_notices.txt`), AMD FSR 1 (MIT, Copyright (c) 2021 Advanced Micro Devices, Inc.; text in `client/app/src/main/assets/NOTICE-FSR1.txt`; its WGSL port in the browser players is `rust/web/src/lib/webrtc/sharper.wgsl.ts`, with its text in `rust/web/public/licenses/FSR1-MIT.txt`, which host packages carry as `licenses/FSR1-MIT.txt`), the Figtree font (SIL Open Font License 1.1, Copyright 2022 The Figtree Project Authors, https://github.com/erikdkennedy/figtree; in Nightjar with its text in `client/app/src/main/assets/Figtree-OFL.txt`, in the web console as `rust/web/src/assets/fonts/Figtree.woff2` with its text in `rust/web/public/licenses/Figtree-OFL.txt`, and embedded in the host for the couch menu from `client/protocol/desktop/assets/Figtree-{400,600,700}.ttf`; host packages carry the text as `licenses/Figtree-OFL.txt`), and dav1d (BSD-2-Clause), whose COPYING is copied into desktop packages as `licenses-dav1d/COPYING` by `client/protocol/desktop-media/ffmpeg-decode-only.sh` and `macos-deps.sh`.

The couch menu draws its text with two crates, used unchanged: `ttf-parser` 0.25 (MIT OR Apache-2.0, the ttf-parser authors, https://github.com/harfbuzz/ttf-parser) reads Figtree's outlines and kerning, and `ab_glyph_rasterizer` 0.1 (Apache-2.0, Alex Butler, https://github.com/alexheretic/ab-glyph) fills them. The first forbids unsafe code. The second uses it only to call its line routine compiled for SSE 4.2 or AVX2 after checking the processor. Neither brings further dependencies.

### Nightjar software AV1 decoder

Nightjar uses [rav1d 1.1.0](https://github.com/memorysafety/rav1d/tree/782dab2135ea64a057c097088a13eb8ed3cc3320) by VideoLAN, the dav1d authors and Internet Security Research Group under the [BSD 2-Clause license](../client/protocol/vendor/rav1d/COPYING). The production sources in `client/protocol/vendor/rav1d` come from the crates.io archive with SHA-256 `1932f060d5e7bd49dc9f8b272c1dc5e9ce0ffe141c28be900265d3989b36c9ed`. On 2026-12-22 [RamazanKara's Rubylight project](https://github.com/RamazanKara/Rubylight) narrowed the portable CDEF filter's top and bottom row borrows at the left edge so they cannot overlap a neighbouring worker's write. On ARM64 iPhone, iPad and Apple TV builds it also stopped exporting dav1d's C names, so FFmpeg runs the dav1d linked beside it. The assembly kernels, thread settings and debug checks are unchanged.

### Nightjar's interface on LG TVs

Nightjar for webOS paints its interface with [egui_glow 0.37.0](https://github.com/emilk/egui/tree/0.37.0/crates/egui_glow) by Emil Ernerfeldt and the egui contributors, MIT OR Apache-2.0, used here under the [MIT license](../client/protocol/vendor/egui_glow/LICENSE-MIT). The sources in `client/protocol/vendor/egui_glow` come from the crates.io archive with SHA-256 `9275ca5cc35a6b7c94e0e8cedf22542f66cb0cf45ed8ab2657c78ff49fec7268`. On 2026-12-25 [RamazanKara's Rubylight project](https://github.com/RamazanKara/Rubylight) changed them for graphics chips that only have OpenGL ES 2.0: the shaders no longer compare a name such a chip leaves undefined, meshes are drawn with 16-bit indices where 32-bit ones are missing, and OpenGL ES 2.0 gets no vertex array objects. The example and its dependencies are left out.

### Nightjar's video decoder on LG TVs

`client/protocol/webos/src/vdec_guard.rs` is ported from [ss4s](https://github.com/mariotaku/ss4s)'s [`modules/webos/utils/m3_kadp_fix.c`](https://github.com/mariotaku/ss4s/blob/cb02e91bb744cc28761ffa6bb4f9ad1c74a3cffd/modules/webos/utils/m3_kadp_fix.c), commit `cb02e91bb744cc28761ffa6bb4f9ad1c74a3cffd`, by Ningyuan Li (mariotaku). It is under the LGPL-3.0 and conveyed here under the GPL-3.0, as section 2(b) of the LGPL allows. On 2026-12-29 [RamazanKara's Rubylight project](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) ported it to Rust. The port also looks the symbol up in locally opened libraries, ends the search with the function itself, unlocks every page of a match and restores its own protection, and flushes the instruction cache.

## ViGEmClient

`rust/windows/io/src/input/vigem.rs` ports the DeviceIoControl protocol and target lifecycle from [ViGEmClient](https://github.com/nefarius/ViGEmClient): `src/ViGEmClient.cpp`, `include/ViGEm/Common.h` and `include/ViGEm/km/BusShared.h`. It uses Windows APIs directly and does not link the C client. Controller mappings (`rust/windows/io/src/input/vigem/ds4.rs`) follow [Vibepollo's Windows input code](https://github.com/Nonary/Vibepollo/blob/master/src/platform/windows/input.cpp), under GPL-3.0: the DualShock 4 report with its touchpad, motion (with the inverse of ViGEmBus's calibration), battery, keepalive and lightbar is ported from commit `5e6ed8594184212d429bb093d7fd47904c9a6fa6`, which carries LizardByte Sunshine's DualShock 4 emulation (GPL-3.0). ViGEmBus itself is an optional, separately installed driver.

MIT License

Copyright (c) 2018 Benjamin Höglinger-Stelzer
Copyright (c) 2016-2019 Nefarius Software Solutions e.U. and Contributors
Copyright (c) 2017-2023 Nefarius Software Solutions e.U. and Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

The Linux host generates its KDE output protocol bindings from `kde-output-device-v2.xml`, `kde-output-management-v2.xml` and `kde-output-order-v1.xml` of KDE/plasma-wayland-protocols (MIT-CMU, https://github.com/KDE/plasma-wayland-protocols), kept unmodified in `rust/linux/desktop/protocols/` with their copyright notices, and takes `zkde_screencast_unstable_v1` from the `wayland-protocols-plasma` crate (MIT). `gamescope-pipewire.xml` there is Gamescope's (https://github.com/ValveSoftware/gamescope, Copyright © 2021 Valve Corporation, MIT), unmodified.

The optional full-screen pairing prompt loads the system's [SDL 3](https://github.com/libsdl-org/SDL)
at runtime using [sdl3-sys](https://codeberg.org/maia/sdl3-sys-rs) (zlib, Maia S Ravn).
The host package does not bundle SDL.

The Linux host integrates [Joar Fogler’s port](https://github.com/RamazanKara/Rubylight/pull/337) and
[ouryuk’s Gamescope](https://github.com/RamazanKara/Rubylight/pull/366) and
[stream cleanup changes](https://github.com/RamazanKara/Rubylight/pull/365) under GPL-3.0-only.
The Linux conversion shader uses the same Sunshine HLG curve as the Windows host. The separately
built DRM module is GPL-2.0-only. See [NOTICE](../NOTICE) for file credits and the
[Punktfunk](https://github.com/punktfunk/punktfunk) and [Moonshine](https://github.com/hgaiser/moonshine)
design references.

The macOS host (`rust/mac`, 2026-12-26) is [Karan Misra’s work](https://github.com/RamazanKara/Rubylight/pull/397)
under GPL-3.0-only. It shares and adapts files of the Linux host, and so builds on
the same work by [Joar Fogler](https://github.com/RamazanKara/Rubylight/pull/337) and
ouryuk ([#366](https://github.com/RamazanKara/Rubylight/pull/366),
[#365](https://github.com/RamazanKara/Rubylight/pull/365)) under GPL-3.0-only. How macOS’ private
virtual display classes behave was read, without copying code, in
[Chromium](https://chromium.googlesource.com/chromium/src) (BSD-3-Clause, The Chromium Authors),
[libvirtualdisplay](https://github.com/LizardByte/libvirtualdisplay) (MIT, LizardByte and contributors) and
[BetterDisplay’s](https://github.com/waydabber/BetterDisplay) public discussions. See
[NOTICE](../NOTICE).

## NVIDIA Optical Flow interface

Nightjar's `client/protocol/desktop-media/src/motion_search/nvof.rs` declares, in Rust, the types and functions of `nvOpticalFlowCommon.h` and `nvOpticalFlowD3D11.h`, interface 5.0 (2026-12-25). Neither header nor any NVIDIA library is shipped; `nvofapi64.dll` is loaded from the installed graphics driver.

MIT License

Copyright (c) 2018-2024 NVIDIA CORPORATION & AFFILIATES. All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Optional Linux Gamescope package

On 2026-12-27 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight)
(formerly Butterpollo, GPL-3.0-only) adapted [Punktfunk](https://github.com/punktfunk/punktfunk)
b8dac8a8, packaging/gamescope/patches. The [numbered patches](../packaging/gamescope/README.md)
credit Enrico Bühler (unom), luxus (0009) and Maxime Imperatori (0068).
On 2026-12-31 the patches in `window/` (0002, Enrico Bühler, and 0064, unom) followed from c3b4addc.
The single-stream adaptations use the [MIT licence](../third-party/licenses/punktfunk-LICENSE-MIT.txt),
Copyright (c) 2026 unom - Enrico Bühler.

The optional package builds [Gamescope 3.17.3](https://github.com/ValveSoftware/gamescope/tree/87b52b06af91aaf5339264a437ea97f070793c7e),
Copyright (c) 2013-2022 Valve Corporation and (c) 2022 NVIDIA Corporation,
under [BSD-2-Clause](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/LICENSE).
The staged package carries both notices and bundled dependency licences in
`share/licenses/rubylight-gamescope`.

## Nightjar Android TV and controller support

On 2026-12-28 Nightjar adapted TCL video handling, trigger effects, rumble throttling
and Xbox controller support from [moonlight-tcl](https://github.com/pabragin/moonlight-tcl)
by Pavel Bragin, a fork of Moonlight Android licensed under GPL-3.0. The
[NOTICE](../NOTICE) lists the affected files, original commits and related
moonlight-common-c fixes by Cameron Gutman.

## Nightjar's optional Radeon clock profile

On 2026-12-27 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) adapted the lifetime of an amdgpu context from [Nonary's moonlight-qt](https://github.com/Nonary/moonlight-qt/tree/bf826108c032e478c5e6724e370e18e8cfec4180/app/streaming) (`gpuperformancehold.cpp` and `.h`, Chase Payne and contributors, GPL-3.0). Nightjar's Rust implementation in `client/protocol/desktop-media/src/stream/gpu_clocks/hold.rs` opts into STANDARD on the mapped render node for 60 fps HEVC on battery-free desktops. See [NOTICE](../NOTICE) and [LICENSE](../LICENSE).

## Project Nayuki's QR Code generator

The host console's pairing QR code and Nightjar's TV sign-in use Project Nayuki's QR Code generator library (`qrcodegen`) 1.8.0 (MIT), https://www.nayuki.io/page/qr-code-generator-library.

QR Code generator library (Rust)

Copyright (c) Project Nayuki. (MIT License)
https://www.nayuki.io/page/qr-code-generator-library

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:
- The above copyright notice and this permission notice shall be included in
  all copies or substantial portions of the Software.
- The Software is provided "as is", without warranty of any kind, express or
  implied, including but not limited to the warranties of merchantability,
  fitness for a particular purpose and noninfringement. In no event shall the
  authors or copyright holders be liable for any claim, damages or other
  liability, whether in an action of contract, tort or otherwise, arising from,
  out of or in connection with the Software or the use or other dealings in the
  Software.

## Rubylight Quick Access panel

On 2026-12-29 [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) adapted the build, preview and panel conventions of its Nightjar Decky plugin (GPL-3.0-only, files in [NOTICE](../NOTICE)) for `rust/decky/`. Nightjar's architectural reference is [Punktfunk](https://git.unom.io/unom/punktfunk) (`clients/decky`, Copyright (c) 2026 unom - Enrico Bühler, MIT OR Apache-2.0). The plugin ZIP carries the notices for `@decky/api` and `react-icons` in `THIRD_PARTY_LICENSES.txt`.

## Native QUIC connection

2027-01-01 — [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight)
(formerly Butterpollo) uses [Quinn](https://github.com/quinn-rs/quinn) in
`client/protocol/native`. The crates `quinn`, `quinn-proto` and `quinn-udp`
offer MIT or Apache-2.0. All three carry this MIT notice.

Copyright (c) 2018 The quinn Developers

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
