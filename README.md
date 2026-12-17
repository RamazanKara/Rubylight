# Rubylight

[![Stable release](https://img.shields.io/github/v/release/RamazanKara/Rubylight?label=release&color=c41242&style=flat-square)](https://github.com/RamazanKara/Rubylight/releases)
**[Download for Windows](https://github.com/RamazanKara/Rubylight/releases/latest)** · [Setup](#get-started-in-three-steps) · [Common tasks](#what-you-get) · [User guide](docs/README.md) · [Release notes](rust/RELEASE_NOTES.md)

Rubylight is a free, open-source **host** for streaming games and the Windows desktop. Install it on your gaming PC. Use [Nightjar](#nightjar-the-client-built-alongside-it), [Moonlight](https://moonlight-stream.org) or a [compatible client](#works-with-the-client-you-already-have) on your phone, handheld, TV or computer.

You need Windows 10 or 11 x64 and a Radeon AMF or NVIDIA NVENC encoder; [Intel Quick Sync](docs/quick-sync.md) codec detection is also included for Intel GPUs. [Check your hardware](#requirements)

## Get started in three steps

1. **Run the installer.** It sets up the service and virtual display and gamepad drivers. Already using Sunshine, Apollo or Vibepollo? [Choose whether to replace it or install alongside it](docs/getting-started.md#coming-from-another-host).
2. **Pair on the same network.** On the PC, open [https://localhost:47990](https://localhost:47990) and create the console account. Select the PC in your client. In Rubylight, open **Devices** and enter the client's PIN or scan the QR code with Nightjar on Android.
3. **Start Desktop from the client.** Try 1080p at 60 fps with HDR off. Check the picture, sound and controls, then launch a game. **Home** shows how the stream is running.

[Step-by-step setup](docs/getting-started.md) · [Pairing problems](docs/troubleshooting.md#moonlight-cannot-find-or-pair-with-the-pc) · [Black screen](docs/troubleshooting.md#black-picture-no-display-or-wgc-fails) · [Code signing policy](docs/code-signing-policy.md)

<details>
<summary>Installer and portable package names</summary>

Use the version number on the [latest download page](https://github.com/RamazanKara/Rubylight/releases/latest). The file names below show the version in this source tree. Its [release](https://github.com/RamazanKara/Rubylight/releases/tag/v8.0.0) page becomes available on publication.

- `rubylight-setup-8.0.0.exe` installs the Windows service and drivers.
- `rubylight-8.0.0-windows-x64.zip` runs without installation. Extract the complete archive and open **Start Rubylight.exe**. Use an active monitor for the first stream.

</details>

## What you get

| In the console | Common tasks |
| --- | --- |
| **Home** | Check readiness, see who's streaming and open [Stream details](#a-console-that-explains-itself) to investigate slow frames. |
| **Games** | [Import a library](#every-launcher-one-library), add an app or [override settings for one game](#set-up-for-each-game-and-each-device). |
| **Workstations** | Check readiness, view activity and manage per-device access for [Workstation Mode](#workstations) and isolated `/work/` browser sessions. |
| **Devices** | Pair another client and choose which [controls](#every-controller), files and PC commands it may use. |
| **Settings** | Open **Blanket defaults** for everyday host settings, with overrides and advanced tuning tucked behind disclosures and search. |
| **Advanced** | Open **Sessions** to review past streams or **Clips** to [save a replay or record a clip](#pause-replay-and-record). |

**Ctrl+K** finds pages, settings, games and actions. [Console tour](docs/media/readme/console-tour.mp4) · [Play together](#play-together) · [Connect away from home](#play-anywhere--run-the-pc-from-the-couch) · [All features](docs/features.md)

### Workstations

On **Windows Pro and Enterprise**, **Workstation Mode** streams isolated Windows desktop applications over dedicated mutual TLS 1.3 (`rubylight-work/1`) while someone else uses or plays at the PC. Provision it locally with `workstation-windows.json` in the host config directory and your list of approved applications. Sessions support pinned keyboard and pointer input, bidirectional clipboard, detach/resume across generations and immediate emergency disconnect.

Open **Workstations** in the main navigation to check readiness, inspect activity, manage per-device grants and share scoped view/control through the isolated browser **`/work/`** page with immediate revocation cutoff. Every existing or newly paired device starts without Work access, including devices allowed to play or manage games. Session-isolated security key (WebAuthn) forwarding stays off on the host until physical-key isolation is verified. [Workstation Mode guide](docs/workstation-mode.md) · [Console walkthrough](docs/everyday-use.md#workstations)

**Desktop** shares the PC's current Windows session. For background games, **Workstation** is the default mode and leaves the game closed if isolation checks fail. For supported games you can explicitly select **Co-op helper** and save; see [background game limits](docs/nucleus-coop.md#background-streams).

## A closer look

### A console that explains itself

<img src="docs/media/readme/stream-preview.webp" alt="Rubylight Home shows Redline playing on a handheld, with a healthy stream at 120 fps" width="270">

*Development preview with a sample game and simulated readings. The illustration uses library artwork.*

**Home** shows the game, the connected device and how the stream is doing, using unified opaque studio surfaces and reduced-motion-aware transitions across Home, Games, Workstations, Devices and Settings. Select the health row to open **Stream details** for frame rate, bitrate and a breakdown of the time the PC spends on each frame. If a stream stutters, choose **Copy diagnostics** while it happens. **Sessions** keeps a history and **Help** can prepare a support bundle. [Everyday use](docs/everyday-use.md) · [Repair a missing driver](docs/troubleshooting.md#a-driver-is-missing-or-out-of-date)

### Every launcher, one library

Use **Games** to add titles from Steam, Epic Games, Battle.net, EA app, Ubisoft Connect, GOG, Xbox, Microsoft Store, Playnite or your own folders. Select **Sync now** after installing a game, or **Add manually** for an app or command. Nightjar can sync covers, collections and profiles across devices. [Games and apps](docs/everyday-use.md#games-and-apps)

### A display for every device

Stream a physical monitor, a game window or a virtual display that matches the client's resolution, refresh rate and HDR mode. Choose what happens to other monitors under **Settings → Picture**. On a supported client, switch monitors during a stream with **Ctrl+Alt+Shift+F1** through **F12**. [Display setup](docs/getting-started.md#virtual-displays-and-updates)

### Set up for each game and each device

**Settings** opens directly on **Blanket defaults** — eight everyday host settings that apply everywhere unless overridden — with per-game, per-device and ROM overrides plus advanced encoder tuning neatly separated behind disclosures and instant search. Give a TV and a handheld different settings for the same game, open the game's page or the paired device to see which setting takes precedence, and choose **Reset to inherited** to use the parent value again. Rubylight can apply a frame limit, game configuration or graphics driver profile at launch and restore the PC's settings on exit. [Settings and overrides](docs/configuration.md#settings-for-one-app-or-device)

### The picture and sound your setup can play

Choose H.264, HEVC or AV1 according to both devices' hardware. Compatible setups can use HDR10, HDR10+, HLG, Dolby Vision, full 4:4:4 colour or PyroWave. For sound, choose stereo, surround up to 7.1.4 or passthrough to a receiver. **Play audio on this PC too** keeps the PC's speakers active. [Stream formats](docs/getting-started.md#choose-your-stream-format)

### Every controller

The signed virtual gamepad driver supports Xbox, DualSense, Switch Pro and wired Steam Controller (2026) profiles. Enable optional [USB forwarding](docs/usb-forwarding.md) for supported devices and [DualSense audio and haptics](docs/dualsense-haptics.md). Press **L3 + R3** together to open the host's [couch menu](docs/configuration.md#couch-menu), including on Moonlight.

### Pause, replay and record

**Disconnect** leaves the game running by default. **Quit game** closes it for everyone. [Quick Suspend](docs/configuration.md#quick-suspend) pauses a supported game and refuses to run while anti-cheat is active. Enable [Instant Replay](docs/configuration.md#stream-dvr-and-clips) to save the last 30–120 seconds as an MP4, or start a recording from **Clips**.

### Play together

Invite [another device](docs/multiclient.md#invite-a-friend-over-the-internet) or send a time-limited [browser guest link](docs/browser-guests.md) to share a game. To play separate instances of a supported game, [set up co-op](docs/nucleus-coop.md) for up to four players. Each player gets a separate picture, sound and virtual controller.

### Play anywhere &amp; run the PC from the couch

Test a local stream first. Then set up a private VPN or [direct internet play](docs/internet-play.md). To [wake a sleeping PC from away](docs/play-anywhere.md#wake-the-pc-from-away), enrol another computer that stays on at home as a Nightjar wake relay.

### Engineered for latency and smoothness

Rubylight captures virtual displays directly and uses Windows Graphics Capture or Desktop Duplication for physical displays. The native AMF and NVENC encoders report startup failures. Start with **Balanced**, then compare **Lowest latency** or **Reference quality** on the same game. With Nightjar, [Frame Warp](docs/frame-warp.md) responds to camera movement and [Real VRR](client/docs/real-vrr.md) follows the game's frame timing.

#### Measured on real hardware

The [performance guide](docs/performance.md) records the hardware, methods and results for capture, conversion, encoding and playback. Use a [timing record](docs/timing-record.md) to compare individual frames on your PC.

## Nightjar, the client built alongside it

[Nightjar](https://github.com/RamazanKara/nightjar) works with Moonlight-compatible hosts. With Rubylight, its Control Center can change bitrate during a stream, save a clip or move the game to another device with **Continue here**. Features depend on the PC and device permissions.

[Download Nightjar](https://github.com/RamazanKara/nightjar/releases/latest) · [Google Play](https://play.google.com/store/apps/details?id=com.butterpollo.client) · [Client guide](client/README.md) · [Video tour](client/docs/assets/readme/nightjar-tour.mp4) · [Website](https://ramazankara.github.io/nightjar/)

## Works with the client you already have

Rubylight speaks the Moonlight protocol and preserves its protocol version, so unmodified clients work as they do with any Sunshine host. Extensions such as PyroWave, packed 4:4:4, HDR10+, Dolby Vision, device-chosen error correction and the [native API](docs/native-api.md) are capability-negotiated: a client receives them only when it asks.

| Client | Platforms | What it adds |
| --- | --- | --- |
| [Moonlight](https://moonlight-stream.org) | Windows, macOS, Linux, Android, iOS, Apple TV, and community ports such as Xbox | H.264, HEVC and AV1 in SDR or HDR where the device supports them |
| [Artemis](https://github.com/ClassicOldSong/moonlight-android) | Android | Virtual displays matched to the device |
| [Nightjar](https://github.com/RamazanKara/nightjar) ([website](https://ramazankara.github.io/nightjar/)) | Android 7.1+, Android TV, Fire TV, Windows, Linux, macOS, iOS, iPadOS, Apple TV and webOS | Features vary by platform and include Workstation Mode, Blanket defaults, Frame Warp 2, Real VRR, locally drawn cursor, Host Hub Sync, Couch Party Audio, PyroWave and packed 4:4:4, QR pairing, full game library, Quick Suspend and Instant replay, Radeon &amp; NVIDIA driver toggles, device-chosen error correction and pacing |
| [Nonary's Moonlight](https://github.com/Nonary/moonlight-qt) | Desktop (a Moonlight-Qt fork) | PyroWave |
| Browsers and Samsung Tizen TVs | WebRTC | H.264, HEVC and AV1 with HDR, surround sound, gamepads, locally drawn cursor and adaptive bitrate, paired with a PIN ([WebRTC](docs/webrtc.md)) |

## Requirements

| | Requirement |
| --- | --- |
| **Operating system** | Windows 10 or Windows 11, x64. Virtual displays need Windows 11 23H2 or later. Workstation Mode needs Windows Pro or Enterprise. |
| **Graphics** | AMD Radeon with AMF and AMD Software, or NVIDIA with NVENC and its graphics driver ([NVENC](docs/nvenc.md)). AV1 on Radeon needs an RX 7000 or RX 9000 series GPU or a Radeon 780M or 890M. |
| **Intel** | [Quick Sync](docs/quick-sync.md) probes supported codecs on an Intel GPU with its Intel graphics driver (automatic selection keeps AMD or NVIDIA preferred on multi-GPU PCs). See the [hardware matrix](docs/hardware-matrix.md) for codec availability and verification status. |
| **Network** | Use a local network, a private VPN or [direct internet play](docs/internet-play.md). Ethernet is recommended for the host. PyroWave works best on Gigabit Ethernet or Wi-Fi 6E/7. |
| **Client** | Any [Moonlight-compatible client](#works-with-the-client-you-already-have). |

The [hardware matrix](docs/hardware-matrix.md) records what has been tested on each GPU generation, Windows version and client, with the evidence for each entry.

## Documentation

| Topic | Document |
| --- | --- |
| Installing, pairing and the first stream | [Getting started](docs/getting-started.md) |
| Streaming isolated Windows apps | [Workstation Mode](docs/workstation-mode.md) |
| Displays, HDR, codecs, audio, controllers, per-game settings and every configuration key | [Configuration](docs/configuration.md) |
| Pairing, picture, colour, smoothness and update problems | [Troubleshooting](docs/troubleshooting.md) |
| The complete feature set | [Features](docs/features.md) |
| Playing away from home | [Play over the internet](docs/internet-play.md) |
| Co-op, guests and browsers | [Co-op](docs/nucleus-coop.md) · [Guests in the browser](docs/browser-guests.md) · [Browser streaming](docs/webrtc.md) |
| Camera turns on the client's next refresh | [Frame Warp](docs/frame-warp.md) |
| Variable refresh rate | [Real VRR](client/docs/real-vrr.md) |
| Latency, smoothness, how timings work and how to measure your own setup | [Performance](docs/performance.md) · [Timing record](docs/timing-record.md) |
| Tested GPUs, Windows versions and clients | [Hardware matrix](docs/hardware-matrix.md) |
| How the host is built internally | [Architecture](docs/architecture.md) |
| What the host sends over the network | [Privacy](docs/privacy.md) |
| Integrations | [HTTP API](docs/api.md) · [Native API](docs/native-api.md) · [Webhooks](docs/webhooks.md) |

[Documentation index](docs/README.md) · [Rubylight website](https://ramazankara.github.io/Rubylight/)

## What players are saying

<details>
<summary>Read feedback from players</summary>

- *“The host latency on my RX 6900 XT is outstanding”* — **almosnagy**
- *“My Xbox Series X streaming at 4K120 HEVC HDR has been extremely stable.”* — **j-scrizz**
- *“Fantastic job! Host processing latency has never been this low 🎉.”* — **u/Short_Dimension7967**
- *“It's the lowest latency I got after testing a ton of hosts.”* — **u/LukasSTM**
- *“My encoding times are actually slashed in half which is incredible.”* — **u/astero-dax**
- *“Really liking this setup, thanks for giving AMD some love!”* — **duwial**
- *“Gameplay felt very smooth.”* — **j-scrizz**
- *“stream is running flawlessly.”* — **SirvanD**
- *“So far, I'm really enjoying my 9070 XT.”* — **RunAway189**
- *“You have been doing an awesome job putting time where it matters.”* — **mdahal**
- *“Runs amazing on my 6900XT. There is a noticable improvement in latency the host latency is now much better too.”* — **u/ChartFlashy6299**
- *“The difference was especially noticeable when streaming from work over Tailscale.”* — **u/Amaanx6191**
- *“I absolutely love what you have done here.”* — **u/AlphaLo**
- *“reWASD/joy.cpl are detecting the controller as an XBOX 360”* — **kagc**

</details>

## Building from source

The host builds with Rust 1.98.1 (GNU target) and MSYS2. The virtual display and virtual gamepad drivers also use Visual Studio with the Windows Driver Kit. Run these commands in a Visual Studio x64 developer PowerShell.

```powershell
git clone https://github.com/RamazanKara/Rubylight.git
cd Rubylight
git submodule update --init --recursive
.\rust\build.ps1 -FetchDependencies -Package
```

The [build guide](docs/building.md) lists the prerequisites, options and outputs. The [developer guide](rust/README.md) describes the crates and how to run the host from source. Nightjar is developed in this repository under [`client/`](client) and released from [RamazanKara/nightjar](https://github.com/RamazanKara/nightjar) with its own version numbers. [Building Nightjar](client/docs/building.md) covers its toolchains.

## Support

Report problems in [GitHub issues](https://github.com/RamazanKara/Rubylight/issues/new/choose) and attach the support bundle from the console's **Help** page. [Sponsorship](https://github.com/sponsors/RamazanKara) goes towards a code signing certificate for the installer and the virtual display driver ([#55](https://github.com/RamazanKara/Rubylight/issues/55)).

## Project status

- Rubylight is developed on `main` for AMD Radeon GPUs with AMF, NVIDIA GPUs with NVENC and Intel GPUs with Quick Sync codec detection. Nightjar is the matching client. Patch releases fix bugs and minor releases add features. The [release notes](rust/RELEASE_NOTES.md) list every change.
- Rubylight was called **Butterpollo** until October 2026. The executable (`butterpollo.exe`), the profile folder (`%ProgramData%\Butterpollo`) and the `BUTTERPOLLO_*` environment variables keep that name, so existing installations and scripts continue to work.

## Credits and license

Rubylight is licensed under **GPL-3.0**. Everyone who helped, with their GitHub names, is in [CONTRIBUTORS.md](CONTRIBUTORS.md).

**Pull request contributors** — thank you to everyone who contributed pull requests to Rubylight and Nightjar:
- **Wan Arif** ([@zerofltexx](https://github.com/zerofltexx)) for Apple TV (tvOS) support ([#284](https://github.com/RamazanKara/Rubylight/pull/284)), **Cliwen21** ([@cliwen21](https://github.com/cliwen21)) for iPhone Duo screens and fold-aware layouts ([#295](https://github.com/RamazanKara/Rubylight/pull/295)), **Karan Misra** ([@kidoman](https://github.com/kidoman)) for Apple CI runner retries and release verification ([#300](https://github.com/RamazanKara/Rubylight/pull/300)), and **harleybong** ([@harleybong](https://github.com/harleybong)) for webOS packaging, quit handling, build optimization, defaults, polling, and cover-blur memory improvements ([nightjar#388](https://github.com/RamazanKara/nightjar/pull/388)–[#393](https://github.com/RamazanKara/nightjar/pull/393)).
- Also thank you to [@justin-delano](https://github.com/justin-delano), [@umbertomarotta](https://github.com/umbertomarotta), [@griff12](https://github.com/griff12), [@kobimx](https://github.com/kobimx), [@fpanizza1](https://github.com/fpanizza1), [@MarcAlmirallBertran](https://github.com/MarcAlmirallBertran), [@chakib-belgaid](https://github.com/chakib-belgaid), [@madesho](https://github.com/madesho), and [@Sapd](https://github.com/Sapd) for their merged pull requests.

- It began as a fork of [Vibepollo](https://github.com/Nonary/Vibepollo), whose native AMF encoder came from the same author ([#342](https://github.com/Nonary/Vibepollo/pull/342)). Improvements made here are GPL-3.0 and available for Vibepollo to adopt.
- Thanks to **Nonary** for Vibepollo, **ClassicOldSong** for Apollo, and **LizardByte and the Sunshine contributors**.
- The AMD encoder's low-latency defaults, the statistical video FEC and the encoder/FEC budget split draw on **qiin2333's** and the contributors' work in AlkaidLab's Foundation Sunshine. The HDR10+ and HDR Vivid metadata writers, their GPU luminance statistics and the HLG encoding curve are ported in part from **the Foundation Sunshine authors'** code (GPL-3.0), as are the BT.2446 Method B conversion of HDR desktops for SDR streams, AMD Direct Capture's settings for capturing AMD Fluid Motion Frames, and per-app stream-menu commands and the settings backup and restore follow theirs. The per-app RTX HDR and RTX Video enhancement, and the HDR proxy RTX Video enhancement uses, follow their image enhancement design; the NVIDIA component and its adapter's NGX set-up follow their native sideload components and TrueHDR adapter. Forcing NVIDIA's Vertical sync on for virtual display streams follows theirs too.
- NVENC high refresh mode follows the automatic pass selection in **the Foundation Sunshine authors’** [frame budget code](https://github.com/AlkaidLab/foundation-sunshine/blob/9a4542b42084c325a37f0565f40cf4bdc80f88e0/src/nvenc/frame_budget.cpp) (GPL-3.0).
- The NVIDIA encoder's native YUV 4:4:4 input, its conversion layout and capability check are ported from **LizardByte and the Sunshine contributors'** Sunshine (GPL-3.0), compared against Foundation Sunshine's copy of the same path; the DSCP switch follows Sunshine's.
- KosmicKrisp, the driver bundled in optional Vulkan builds of Nightjar for macOS, is by **LunarG and the Mesa contributors** (MIT); the Vulkan loader and SPIRV-Tools are by **The Khronos Group** (Apache-2.0).
- PyroWave and Granite are by **Themaister** (MIT); the PyroWave Moonlight protocol and clients are **joemossjr16's** work.
- Composite DualSense haptics draw on **Nonary's** Vibepollo protocol and its DualSense rumble-stop fix, **Chase Payne's** libvirtualgamepad USB reports and **HIDMaestro contributors'** composite descriptors.
- PlayStation controller speakers for Nonary's Moonlight and Nightjar's speaker over Bluetooth follow **Nonary's** speaker PCM format and **Chase Payne's** Bluetooth audio reports in Nonary's moonlight-qt, built on **mrFunkill's** DualSense research.
- The virtual Steam Controller is **jlobue10's** profile in Nonary's libvirtualgamepad, and the host maps clients onto it as **Nonary's** Vibepollo does; Nightjar's Steam Controller (2026) Bluetooth LE support follows **jlobue10's** Moonlight Android and Qt drivers (GPL-3.0), Linux `hid-steam`, SDL's Triton driver (zlib), and `SteamController-Android` (MIT).
- The DualShock 4 on ViGEmBus follows **Nonary's** Vibepollo, built on **LizardByte and the Sunshine contributors'** DualShock 4 emulation.
- The virtual Switch 2 Pro Controller follows **Alia5's** libVIIPER, **Luiz Filipe Bandeira's and the contributors'** Solstice and **SDL's** Switch 2 driver by **Sam Lantinga and the SDL contributors** (zlib).
- The DSU motion server speaks the protocol of **Jays2Kings', Ryochan7's and schmaldeo's** DS4Windows, with the settings and port of **the Foundation Sunshine authors'** server.
- Clipboard sync uses the control message frame of **qiin2333's** Moonlight V+ (GPL-3.0), and Nightjar's controller button hints follow **qiin2333's** and the contributors' Moonlight V+ PC (GPL-3.0).
- Nightjar's Apple TV controller selection follows the extended-gamepad rule in [Moonlight iOS/tvOS](https://github.com/moonlight-stream/moonlight-ios) by **Cameron Gutman** and contributors (GPL-3.0).
- Nightjar's MediaTek decoder keys follow **ClassicOldSong's** [Artemis](https://github.com/ClassicOldSong/moonlight-android) and **derflacco's** [fork of it](https://github.com/derflacco/moonlight-android), branch `Artemide_Experimental_Async` (GPL-3.0). The Android decoder CPU warm-up profiles also draw on **derflacco's** work.
- Nightjar desktop predicts the display mode of Windows' Fullscreen by the rule of **SDL's** `SDL_GetClosestFullscreenDisplayMode`, by **Sam Lantinga and the SDL contributors** (zlib).
- Nightjar's SGSR 1 upscaler is **Qualcomm's** [Snapdragon Game Super Resolution 1](https://github.com/SnapdragonGameStudios/snapdragon-gsr) (BSD-3-Clause).
- Nightjar's per-controller gyroscope mapping and motion readings are ported from **jvanderv42's** [Nightjar fork](https://github.com/jvanderv42/nightjar) (GPL-3.0).
- Nightjar's automatic mouse mode switches between captured and desktop pointer input with **jtsorlinis's** state machine from [Nonary's moonlight-qt](https://github.com/Nonary/moonlight-qt/pull/30) (GPL-3.0).
- The virtual mouse and its Automatic / Virtual mouse / Injection choice follow **the Foundation Sunshine authors'** virtual mouse, and device touchpads use their touchpad packets; the virtual precision touchpad's reports follow **Bingxing Wang's (imbushuo)** [mac-precision-touchpad](https://github.com/imbushuo/mac-precision-touchpad) (MIT).
- Rubylight's virtual display driver, zero-copy in-driver virtual display encoding pool, AU ring consumer, GF(2^16) video FEC, lossless Hi-Res PCM and loss-gated audio redundancy, certificate-bound SPAKE2 pairing, ChaCha20-Poly1305/AEAD media crypto, deterministic ABR simulator, acknowledged long-term reference repairs and Nightjar's post-loss reanchor gate adapt parts of **Enrico Bühler's (unom)** [punktfunk](https://git.unom.io/unom/punktfunk) (MIT OR Apache-2.0, used under MIT).
- Rubylight's virtual gamepad driver is adapted from **Chase Payne's** [Nonary/libvirtualgamepad](https://github.com/Nonary/libvirtualgamepad) (MIT), including **jlobue10's** Steam Controller (2026) profile.
- The bundled usbip-win2 installer is **Vadym Hrynchyshyn's** (BSD-2-Clause); the control connection's ENet transport is **Lee Salzman's** (MIT), via rusty_enet.
- The couch menu's bitmaps are **Frederic Cambus's** Spleen font (BSD-2-Clause); headphone surround uses the **University of York's** SADIE II HRTF data (Apache-2.0).
- The virtual display driver's vendored WDK bindings are **Microsoft's** windows-drivers-rs (MIT OR Apache-2.0); its INF draws on **MolotovCherry's** virtual-display-rs and **SudoVDA's** control-device DACL.
- Nightjar's audio-to-haptics scene modes draw inspiration from **AlkaidLab's** moonlight-audio-haptics (Apache-2.0); its Razer Kishi waveform facts are **PeaSyo's** documented wire format (AGPL-3.0, facts only).
- Quick Sync uses **Intel's** [Video Processing Library](https://github.com/intel/libvpl) headers (MIT).
- The Windows child desktop and its diagnostic draw on **mattxslv's** [Annex](https://github.com/mattxslv/annex) (MIT) with **ocr1n's** launcher rework.
- Co-op and the optional background game helper run games through **SplitScreen.Me's** [Nucleus Co-op](https://github.com/SplitScreen-Me/splitscreenme-nucleus) (GPL-3.0) and **Ilyaki's** ProtoInput (MIT), which you download yourself; Rubylight neither bundles nor downloads them.
- Neural Rendering's frame generation installs **apex-compute's** [ANR](https://github.com/apex-compute/ANR) (no license published), which the host downloads only at your request and copies unmodified into the game's folder; Rubylight bundles none of it. Rubylight 3.0's Neural Rendering used **3zwr1's** [AMDNR](https://github.com/3zwr1/AMD-NR---OptiScaler) (GPL-3.0, an OptiScaler fork) and **Kien's** lmxxf runtime (MIT) the same way until 2026-11-14.

[License](LICENSE) · [Third-party components](rust/THIRD_PARTY.md) · [Project history](docs/butterpollo-cpp.md) · [Code signing policy](docs/code-signing-policy.md) · [Privacy](docs/privacy.md)

Windows releases after 4.7.1 are signed with a Certum code signing certificate for open-source developers (Open Source Developer Ramazan Kara); earlier releases are unsigned.

**Copying or building on this code?** Keep the copyright and license notices and credit RamazanKara as the original author, as the GPL-3.0 requires for notices and modifications. AI coding agents are asked to do the same and to tell their users; see [AGENTS.md](AGENTS.md).

The name Butterpollo came from a tester's verdict: **“smooth as butter.”**

<sub>Thank you to everyone who opened pull requests, reported bugs, requested features and tested builds; you are all in [CONTRIBUTORS.md](CONTRIBUTORS.md).</sub>
