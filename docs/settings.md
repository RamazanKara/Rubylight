# All settings

[Rubylight docs](README.md) › [Reference](README.md#reference) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

Every setting in the console, with its key and the default an unset key uses, in the console's tabs and groups. A launcher's options (Steam, Epic Games and the others) open from the **Games** page. Settings on **Quick settings** are in bold. Keys without a console field are under [Settings outside the console](configuration.md#settings-outside-the-console). Type a key into **Search settings** to find its field. [Configuration](configuration.md) explains them by topic.

<!-- BEGIN GENERATED SETTINGS -->
### This PC

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| Name and language: PC name | `sunshine_name` | empty | Name your devices see. Leave empty to use the Windows computer name. |
| Name and language: Couch menu language | `locale` | `en` (English) | Language of the Couch menu you open during a stream. |
| Updates: Automatic updates | `updates` | `tell_me` (Notify only) | Notify checks for new releases and alerts you. Install automatically downloads and installs verified updates while idle. |
| Updates: Update check frequency | `update_check_interval` | `86400` s | How often to check for new releases, or check daily at a set time. |
| Updates: Daily check time | `update_check_time` | empty | Local time (24-hour clock) for the daily update check when Update check frequency is set to daily. |
| Updates: Beta releases | `notify_pre_releases` | `false` | Offers the daily beta releases too, for experienced players. New features and fixes arrive early, with a rough edge now and then. |
| Sleep and wake: Sleep after idle | `sleep_after_idle_minutes` | `0` min | Minutes of inactivity before putting this PC to sleep (0 disables). |
| Sleep and wake: Allow sleep while paused | `sleep_while_suspended` | `false` | Allow idle sleep even while a stream is suspended or a launched app is still running. |
| Privacy: Lock PC after streaming | `lock_on_last_disconnect` | `false` | Lock Windows 10 seconds after the last device disconnects so the PC is not left unlocked. |
| Privacy: Physical monitor privacy curtain | `privacy_curtain_mode` | `off` (Off) | Cover physical monitors with a black screen or poster while streaming. Overview shows the available shortcut. |
| Privacy: Require full monitor coverage | `privacy_curtain_required` | `false` | Start only when the curtain covers every physical monitor. End the stream if coverage is lost for three seconds, including when someone dismisses the curtain at the PC. |
| Privacy: Privacy poster image | `privacy_curtain_image` | empty | Local PNG, JPEG, or BMP image shown on physical monitors in Privacy poster mode. Falls back to a built-in dark poster if empty or unreadable. |
| Tray: System tray icon | `system_tray` | `true` | Show a Rubylight icon in the Windows system tray with a quick link to this console. |
| Tray: Hide tray stop controls | `hide_tray_controls` | `false` | Hide Disconnect, Restart, and Quit from the tray menu so local users cannot stop Rubylight from the tray. |
| Hardware metrics: Hardware metrics | `hardware_metrics` | `true` | Allow streaming clients to display this PC's CPU and GPU load, temperatures, and power in their overlay. |
| Hardware metrics: Metrics update interval | `hardware_metrics_interval` | `1000` ms | Minimum interval between hardware metric updates, from 500 to 10000 ms. |
| Hardware metrics: Metrics filter | `hardware_metrics_selection` | none | Limit which hardware sensors are sent. Leave empty to send all supported metrics. |
| Stream tips: Stream tips | `stream_tips` | `true` | When a device keeps losing frames, Home lowers its bitrate on Auto and offers Undo. With a fixed bitrate, you choose whether to apply the tip. |
| Webhooks: Webhooks | `webhooks` | `[]` | URLs notified when devices pair, apps start or stop, and streams begin or end. |

### Picture

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| **Preset: Stream preset** | `stream_preset` | `balanced` (Balanced) | Balance delay and picture quality. Your custom settings take priority. |
| Streamed display: Physical display | `output_name` | empty | Physical monitor to stream when not using a virtual display (empty uses primary). Supports `window:<hwnd>/<pid>@<display>` for automated testing. |
| **Streamed display: Virtual display** | `virtual_display_mode` | empty (Automatic (per device on Win 11 23H2+)) | Stream a virtual display in your device's resolution and refresh rate instead of one of this PC's monitors. |
| **Streamed display: Monitor layout while streaming** | `virtual_display_layout` | `exclusive` (Exclusive (monitors off)) | Exclusive turns physical monitors off during the stream so games open on the virtual display. Extend keeps your monitors on. |
| Streamed display: Virtual display scaling | `dd_virtual_display_scale` | `0` (Keep) | Windows text and app scaling for virtual displays. Client display scaling requests take priority (set Nightjar to "PC's own" to use this). |
| Streamed display: Your own virtual display sizes | `virtual_display_sizes` | none | Add sizes a game can choose on the virtual display, such as 1280 × 1024 for an older game. They count from the next stream. |
| Streamed display: Physical monitor action | `dd_configuration_option` | `verify_only` (Verify monitor is on) | Controls how Rubylight adjusts physical monitors when streaming one directly. Changes revert when the stream ends. |
| Streamed display: Display rotation | `dd_rotation_option` | `disabled` (Keep current) | Match device rotates the streamed display to match portrait or landscape clients automatically. Restores physical monitors after streaming. |
| Streamed display: Fixed rotation angle | `dd_manual_rotation` | `0` (0°) | Clockwise rotation angle applied to the streamed display when Display rotation is set to Choose below. |
| **Resolution and refresh rate: Display resolution** | `dd_resolution_option` | `auto` (Match device) | Match device switches the streamed display to the device's resolution and restores it afterward. |
| Resolution and refresh rate: Fixed resolution | `dd_manual_resolution` | empty | WIDTHxHEIGHT, for example 2560x1440. The width can be 320 to 7680 and the height 200 to 4320. |
| Resolution and refresh rate: Display refresh rate | `dd_refresh_rate_option` | `auto` (Match stream) | Match stream sets the streamed display to the client's requested frame rate and restores it afterward. |
| Resolution and refresh rate: Fixed refresh rate | `dd_manual_refresh_rate` | empty | Required when Display refresh rate is set to Fixed refresh rate (empty fails streams). Enter Hz, such as 60 or 59.94. |
| Resolution and refresh rate: Fallback stream mode | `fallback_mode` | `1920x1080x60` | Fallback resolution and FPS (WIDTHxHEIGHTxFPS) when a client omits them. |
| Resolution and refresh rate: Max encode resolution | `max_stream_resolution` | `native` | Cap encoded video resolution (`native` or WIDTHxHEIGHT from 320x200 to 7680x4320). |
| **HDR: Windows HDR mode** | `dd_hdr_option` | `auto` (Match stream) | Controls Windows HDR switching on the streamed display: `auto` (match stream), `force_on`, `force_off`, or `disabled` (do not change). |
| HDR: Virtual display peak brightness | `hdr_peak_brightness` | `1000` nits | HDR peak brightness (in nits) reported by virtual displays. Match your client screen's maximum brightness. |
| HDR: Prefer 10-bit SDR over HDR | `prefer_sdr_10bit` | `false` | When a client requests HDR, send 10-bit SDR instead for smoother gradients without enabling HDR mode. |
| HDR: Vulkan HDR on virtual displays | `vulkan_hdr_layer` | `true` | Registers a Vulkan layer so Vulkan games can output HDR on virtual displays. |
| HDR: Use PC HDR calibration on virtual display | `virtual_display_hdr_calibration` | `false` | Apply your physical monitor's Windows HDR Calibration profile to virtual displays. Leave off since client screens differ from your PC monitor. |
| HDR: HDR dynamic metadata | `hdr_dynamic_metadata` | `true` | Embed per-scene HDR10+ brightness metadata so compatible HDR displays tone-map more accurately. Turn off if brightness flickers. |
| HDR: HDR-to-SDR tone mapping | `hdr_sdr_tone_map` | `false` | Preserve bright HDR highlights when streaming an HDR desktop to an SDR device. Makes whites slightly dimmer and adds minor GPU load. |
| HDR: HDR picture | `hdr_picture` | `windows` (As Windows reports it) | How to read a game's HDR picture: `windows` (as Windows reports it) or `hdr10` (as HDR10, for games that turn HDR on through the graphics card). |
| RTX HDR: RTX HDR | `rtx_hdr` | `false` | Convert SDR games to HDR via NVIDIA RTX HDR by default unless overridden per device, app, or stream. |
| RTX HDR: RTX HDR brightness | `rtx_hdr_sdr_brightness` | `0` | Boost SDR brightness in RTX HDR streams (0-100). |
| RTX HDR: RTX HDR contrast | `rtx_hdr_contrast` | `0` | RTX HDR contrast (-100 to 100; per-game NVIDIA profile overrides). |
| RTX HDR: RTX HDR saturation | `rtx_hdr_saturation` | `0` | RTX HDR saturation (-100 to 100; per-game NVIDIA profile overrides). |
| RTX HDR: RTX HDR mid-tones | `rtx_hdr_middle_gray` | `50` | RTX HDR mid-tone brightness (10-100; per-game NVIDIA profile overrides). |
| RTX Video enhancement: RTX Video enhancement | `rtx_video` | `false` | Sharpen and enhance stream video before encoding using NVIDIA RTX Video. Adds delay to every picture, more at higher resolutions. |
| RTX Video enhancement: Enhancement strength | `rtx_video_intensity` | `100` (Level 4 (Ultra)) | NVIDIA RTX Video quality tier. Higher levels clean up compression and sharpen more at higher GPU load; Off leaves pictures unchanged. |
| RTX Video enhancement: Processing scale | `rtx_video_scale` | `100` % | Percentage of stream resolution processed by RTX Video (50 to 100%). Lower values reduce the delay and GPU load while preserving native sharpness. |
| Bitrate and network: Maximum bitrate | `max_bitrate` | `0` Mbps | Set a limit in Mbps or use 0 to let each device choose. |
| Bitrate and network: Error correction (FEC) | `fec_percentage` | `20` % | Extra recovery data sent to repair lost network packets. Higher values handle packet loss better but reduce video quality at the same bitrate. |
| Bitrate and network: Packet pacing | `packet_pacing` | `auto` | Controls how evenly video packets are spaced on the network. Set a fixed Mbps limit only for networks that drop traffic bursts. |
| **Bitrate and network: Bitrate** | `bitrate_adaptation` | `on` | Automatically lowers bitrate on congestion and restores it when stable: `off`, `on` (packet loss), or `delay` (packet loss + rising latency). See [Adaptive bitrate](configuration.md#adaptive-bitrate). |
| Frame limiter: Frame limiter | `frame_limiter_enable` | `auto` (Automatic (virtual displays)) | Caps games at the stream's frame rate with RivaTuner Statistics Server (RTSS). Automatic does this on virtual displays only. |
| Frame limiter: Custom frame rate limit | `frame_limiter_fps_limit` | `0` fps | Fixed frame rate limit applied while streaming. Set to 0 to match the stream's frame rate automatically (supports decimals like 59.94). |
| Frame limiter: Virtual display refresh rate | `virtual_display_refresh` | `legacy` (2× stream rate) | Virtual display refresh mode: `legacy` (2× stream rate, default), `enabled` (4×), `480hz` (fixed 480 Hz), `vrr` (fixed 1000 Hz), or `disabled` (match stream rate and turn off automatic FPS capping). Arbitrary Hz values such as `120hz` are unsupported; use `disabled` to match the stream rate or `legacy` for 2×. |
| Stream DVR and clips: Instant replay & clips | `dvr_enabled` | `false` | Keep the last moments of a stream in memory so you can save them as a clip, or record from now on. |
| Stream DVR and clips: Replay buffer length | `dvr_ring_seconds` | `60` (60 seconds) | Seconds of recent gameplay kept in RAM for Instant replay (subject to Replay buffer memory limit). Use 30 seconds on PCs with 16 GB RAM or less. |
| Stream DVR and clips: Replay buffer memory limit | `dvr_max_ram_mb` | `512` MiB | Maximum RAM reserved for the instant replay buffer (128 to 2048 MiB). Raise for longer replays at high 4K bitrates. |
| Stream DVR and clips: Clips storage limit | `dvr_quota_gb` | `20` GiB | Maximum disk space for saved clips. When full, the oldest replay clips are deleted while manual recordings are kept. |
| Stream DVR and clips: Clips folder | `dvr_directory` | empty | Folder where saved clips and recordings are stored. Leave empty for the default clips folder next to Rubylight's config. |
| After a stream: On device disconnect | `dd_disconnect_behavior` | `restore` | Restore displays after the delay (`restore`) or keep the stream display active while paused (`keep_while_paused`). |
| After a stream: Paused display timeout | `dd_paused_virtual_display_timeout_secs` | `7200` s | Seconds to keep a disconnected virtual display active while paused (0 keeps until app exits). |
| After a stream: Keep monitors off while paused | `dd_hold_layout_while_paused` | `false` | With Exclusive layout, keep physical monitors off while a device is disconnected until reconnect or timeout. |
| After a stream: Display restore delay | `dd_config_revert_delay` | `3000` ms | Wait time after disconnect before restoring your monitors, allowing quick reconnects without screen flicker. |
| After a stream: Excluded displays | `dd_snapshot_exclude_devices` | none | JSON list of display device IDs skipped when restoring the saved layout. |
| After a stream: Emergency restore hotkey | `dd_snapshot_restore_hotkey` | empty | Keyboard shortcut (for example, Ctrl+Alt+Shift+F9) that ends all streams and restores your monitors if displays ever get stuck. |
| Remote monitors: Remote Monitor app entry | `enable_remote_monitor` | `true` | Show Remote Monitor in the app list so a device can act as an extra, view-only display. Turn it off to remove the entry and refuse new Remote Monitor sessions. |
| Remote monitors: Mute remote monitors | `remote_monitor_mute_audio` | `false` | Send video and input without audio when a device connects as an extra remote monitor. |
| Remote monitors: Remove remote monitor | `remove_remote_monitor` | `never` | Choose when to remove a remote monitor from Windows: never, when the stream ends, or immediately on disconnect. |
| Frame pacing: Frame pacing | `frame_pacing` | `arrival` (On arrival (lowest latency)) | On arrival encodes each frame immediately for lowest latency. Fixed grid encodes on a fixed timer, which adds delay. |
| Frame pacing: Display phase lock | `phase_lock` | `true` | Sync host capture timing to the client's display refresh so frames arrive right before scanout. Turn off if a client's refresh is unstable. |
| Frame pacing: Constant frame rate | `minimum_fps_target` | Automatic | Constant repeats pictures at the stream’s frame rate, even in slower games. It uses more bandwidth and power. |
| RTSS: RTSS install folder | `rtss_install_path` | empty | Folder where RivaTuner Statistics Server (RTSS) is installed. Leave empty to auto-detect in Program Files. |
| RTSS: RTSS sync mode | `rtss_frame_limit_type` | `auto` (Automatic) | RTSS frame-limiting timing mode (`auto` picks NVIDIA Reflex on NVIDIA virtual displays, Front edge sync on other virtual displays, and Asynchronous on physical displays; explicit choices override it). |

### Expert

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| Capture: D3D12 for virtual displays | `virtual_display_d3d12` | `auto` (Automatic) | Keeps a stream smoother while a game uses the whole graphics card. If streams with a virtual display stutter or stay black, try D3D12, copy only first, then D3D11. |
| Encoder: Video encoder | `encoder` | `auto` (Automatic) | Warning: selecting an encoder your GPU lacks causes all streams to fail. Automatic picks your GPU's native encoder (AMD AMF, NVIDIA NVENC or Intel Quick Sync). |
| Encoder: Graphics card | `adapter_name` | empty | GPU used for capture and video encoding. Automatic uses the GPU driving the streamed display. |
| Encoder: Static area sharpening | `encoder_focus` | `off` (Off) | Allocate extra bitrate to static regions such as text and HUDs. See [Encoder focus](configuration.md#encoder-focus). |
| Encoder: Prepare Intel pictures beside the game | `quicksync_d3d12_conversion` | `false` | Converts pictures for Quick Sync apart from the game's graphics work. See [Conversion beside the game](quick-sync.md#conversion-beside-the-game). |
| Encoder: Graphics card device ID | `adapter_pnp_id` | empty | Windows device instance ID for picking between identical GPUs; takes precedence over Graphics card name. |
| Encoder: High GPU priority for capture | `capture_gpu_priority` | `true` | Lets capture and colour conversion go ahead of a game that fills the GPU. Turn it off if the GPU is busy or the picture flickers while a still desktop is streamed. |
| Encoder: GPU priority of the stream | `stream_gpu_priority` | `auto` (Automatic) | Linux: lets a PyroWave stream keep up while a game fills the graphics card; the game then draws fewer frames. Choose Normal if the game matters more. It counts from the next stream. See [Linux setup](linux.md#picture-and-latency). |
| Capture: Capture target | `capture_window` | `display` (Entire display) | Stream the whole display, only the launched app's window, or the window while focused and the display in the background (`window_focus`). See [The app's window in place of a display](configuration.md#the-apps-window-in-place-of-a-display). |
| Capture: Window capture area | `capture_window_frame` | `full` (Full window) | Capture the full window including borders, or only the inner client content. |
| Capture: When app window closes | `capture_window_closed` | `display` (Show display) | Action when a captured app window closes for more than 5 seconds. The stream always ends when the process exits. |
| Capture: Capture method | `capture` | `auto` (Automatic) | Automatic uses direct driver push on virtual displays and WGC on physical monitors (falling back to Desktop Duplication on stalled exclusive fullscreen). AMD Direct Capture (`amd`) reads Radeon output directly. |
| Capture: Target executable | `capture_window_exe` | empty | Restrict window capture to a specific executable name (such as game.exe). Leave empty to match any window launched by the app. |
| Capture: Window title filter | `capture_window_title` | empty | Restrict window capture to windows whose title contains this text (case-insensitive). Leave empty to match any title. |
| Codecs: HEVC (H.265) codec | `hevc_mode` | `0` (Enabled) | Allow clients to stream with HEVC (H.265) and HDR over HEVC when your GPU supports them. |
| Codecs: AV1 codec | `av1_mode` | `0` (Enabled) | Allow clients to stream with AV1 and HDR over AV1 when your GPU supports them. |
| AMD AMF: Encoding profile | `amd_usage` | `ultralowlatency` (Ultra low latency) | Ultra low latency keeps the encoder queue short. Other profiles can improve quality at the cost of extra delay. |
| AMD AMF: Quality preset | `amd_quality` | `speed` (Speed) | Balances encode speed against image quality. Speed gives lowest latency; Quality slows 4K encoding significantly, especially on AV1. |
| AMD AMF: Rate control | `amd_rc` | `vbr_latency` (Latency-constrained VBR) | Unsupported modes can prevent a stream from starting. Leave this on Latency-constrained VBR for low delay. |
| AMD AMF: Peak bitrate multiplier | `amd_peak_bitrate_ratio` | `0` (Driver default) | An unsupported peak can prevent streaming. Allow a higher bitrate for busy scenes only if your network has room for bursts. |
| AMD AMF: Rate-control buffer (VBV) | `amd_vbv_buffer_frames` | `0` (Driver default) | An unsupported buffer size can prevent streaming. A smaller buffer reduces bitrate spikes at the cost of picture quality. |
| AMD AMF: Max frame size | `amd_max_frame_size` | `auto` (Automatic (follow network)) | Limit the size of individual frames, including recovery keyframes. Tighter limits reduce bursts and can soften busy scenes. |
| AMD AMF: Quality VBR target | `amd_qvbr_quality_level` | `0` | Target quality level for Quality VBR from 1 (lowest) to 51 (highest). Set to 0 for driver default. |
| AMD AMF: Pre-analysis | `amd_preanalysis` | `false` | Unsupported drivers can refuse the stream. Pre-analysis can improve bitrate allocation but adds delay on 8-bit SDR streams. |
| AMD AMF: Adaptive quantization (VBAQ) | `amd_vbaq` | empty (Default (HEVC/AV1 on, H.264 off)) | Gives smooth areas more bits to reduce blocking. Default enables it for HEVC/AV1 and disables it for H.264. |
| AMD AMF: Strict buffer limits (HRD) | `amd_enforce_hrd` | `auto` (Default) | Default limits bitrate spikes in constant bitrate modes only. This can reduce picture quality in busy scenes. |
| AMD AMF: Long-term reference frames | `amd_ltr_frames` | `4` frames | Keep older frames to recover from packet loss with less data. Set this to 0 if a device freezes during recovery. |
| AMD AMF: High-motion quality boost | `amd_high_motion_quality_boost` | `auto` (Driver default) | Asks the AMD driver to improve detail during fast motion where supported. |
| AMD AMF: SmartAccess Video | `amd_smart_access_video` | `auto` (Driver default) | Forcing this on can prevent streaming on unsupported systems. Compatible AMD GPUs can share the encoding work. |
| AMD AMF: Split-frame encoding | `amd_split_frame` | `auto` (Automatic) | Split HEVC and AV1 frames across dual encoder engines on supported AMD GPUs. |
| AMD AMF: AV1 latency mode | `amd_av1_latency_mode` | `auto` (Driver default) | Lower latency can increase power use. Leave this on Driver default unless AV1 encoding falls behind. |
| AMD AMF: AV1 screen content tools | `amd_av1_screen_content` | `auto` (Driver default) | An unsupported choice can prevent AV1 streaming. Turn on screen content tools to improve text and desktop detail. |
| AMD AMF: AV1 tiles | `amd_av1_tiles` | `0` (Automatic) | An unsupported tile count can prevent AV1 streaming. Automatic follows the client request up to four tiles per frame. |
| AMD AMF: Realtime GPU priority | `amd_realtime_gpu_priority` | `false` | Request realtime WDDM process priority and global-realtime D3D12/Vulkan queues on AMD GPUs. Off by default (high priority). |
| NVIDIA NVENC: Quality preset | `nvenc_preset` | `1` (P1 (fastest)) | Higher presets (P1-P7) improve compression at the same bitrate but add encode latency. P1 is fastest. |
| NVIDIA NVENC: Rate control | `nvenc_rate_control` | `cbr` (Constant bitrate) | Constant bitrate (CBR) keeps network traffic steady. Variable bitrate (VBR) lets complex scenes burst higher, which can drop packets on weak links. |
| NVIDIA NVENC: VBR target quality | `nvenc_target_quality` | `0` | Target quality for Variable bitrate (lower is sharper and uses more bandwidth). Set to 0 for automatic. |
| NVIDIA NVENC: Peak bitrate multiplier | `nvenc_peak_bitrate_ratio` | `1.5` (1.5× stream bitrate) | Maximum bitrate burst allowed in Variable bitrate mode. Higher values improve busy scenes but create larger network bursts. |
| NVIDIA NVENC: Multi-pass encoding | `nvenc_twopass` | `quarter_res` (Quarter resolution) | A second pass helps control bitrate spikes but uses more GPU time. Try Off or Quarter resolution below 120 fps if the encoder falls behind. |
| NVIDIA NVENC: Spatial adaptive quantization | `nvenc_spatial_aq` | `true` | Give smooth areas more bits to reduce visible blocking. Turn this off if you need more detail in textured areas. |
| NVIDIA NVENC: Temporal adaptive quantization | `nvenc_temporal_aq` | `false` | Allocates extra bits to parts of the picture that stay static across frames. Unsupported GPUs ignore it with a warning. |
| NVIDIA NVENC: Split-frame encoding | `nvenc_split_encode` | `auto` (Automatic) | Splits HEVC and AV1 frames across multiple NVENC engines for higher speed. Turn off or use Driver decides if seams appear at low bitrates. |
| NVIDIA NVENC: Maximum GPU clocks while streaming | `nvenc_latency_over_power` | `true` | Keep GPU clocks high for Rubylight when the GPU is lightly loaded. This can increase power use. |
| NVIDIA NVENC: Force VSync on virtual display | `nvidia_virtual_display_vsync` | `false` | Temporarily enables NVIDIA global VSync during virtual display streams to fix skipped frames (such as with DLSS frame generation). Restart running games. |
| NVIDIA NVENC: Frame size headroom (%) | `nvenc_vbv_increase` | `0` % | Allows single frames to exceed the average bitrate budget by this percentage. Improves busy scenes but can cause packet loss on weaker networks. |
| NVIDIA NVENC: Weighted prediction | `nvenc_weighted_prediction` | `false` | Improve fades and lighting transitions on supported GPUs. Requires Direct3D 11 and can prevent split-frame encoding. |
| NVIDIA NVENC: Insert filler data | `nvenc_insert_filler_data` | `false` | Pad simple frames to keep a constant bitrate. Leave this off to save bandwidth when the picture barely changes. |
| NVIDIA NVENC: H.264 minimum QP | `nvenc_min_qp_h264` | `0` (off) | Minimum quantization parameter for H.264 (0-51; 0 disables). |
| NVIDIA NVENC: HEVC minimum QP | `nvenc_min_qp_hevc` | `0` (off) | Minimum quantization parameter for HEVC (0-51; 0 disables). |
| NVIDIA NVENC: AV1 minimum QP | `nvenc_min_qp_av1` | `0` (off) | Minimum quantization parameter for AV1 (0-255; 0 disables). |
| NVIDIA NVENC: Realtime GPU priority (HAGS) | `nvenc_realtime_hags` | `true` | Keeps the stream fast and even beside a game that fills the GPU, with hardware GPU scheduling (HAGS) on. It can cost the game a few fps and make other programs stutter or freeze. |
| NVIDIA NVENC: Prepare NVIDIA 10-bit 4:4:4 beside the game | `nvenc_cuda_444_compute` | `true` | Converts native 10-bit 4:4:4 pictures apart from the game's graphics work. See [10-bit 4:4:4 beside the game](nvenc.md#10-bit-444-beside-the-game). |

### Sound & controls

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| **Sound: Stream audio** | `stream_audio` | `true` | Send this PC's audio to the client device. Turn off for video-only remote monitor streams. |
| Sound: Keep PC audio playing | `play_audio_on_pc` | `false` | Keep audio playing on this PC's speakers while streaming instead of muting them with virtual speakers. |
| Sound: Audio source | `audio_capture_mode` | `system` (System audio) | Stream all PC sound, the launched game, or the frontmost app on each streamed display. |
| Voice chat: Leave voice chat out | `voice_chat_exclusion` | `false` | Play the selected apps on the PC while the stream keeps game and desktop sound. Chat needs a separate playback device. |
| Voice chat: Voice chat apps | `voice_chat_apps` | `["Discord.exe", "TeamSpeak.exe", "Mumble.exe"]` | These apps play on the PC only. Others appear here while they play sound. |
| Audio devices: Audio output device | `audio_sink` | empty | Windows playback device to capture when PC audio stays active or no virtual speakers are used. System default follows Windows. |
| Audio devices: Virtual audio device | `virtual_sink` | empty | Virtual speakers set as the Windows default during a stream so your PC stays silent. Automatic uses Steam Streaming Speakers. |
| Audio devices: Capture without switching default | `audio_sink_capture_only` | `false` | Capture the chosen Audio output device without making it the Windows default. Only apps routed to that device will be heard. |
| Audio devices: Follow default audio device | `auto_capture_sink` | `true` | Automatically switch capture if the Windows default playback device changes mid-stream. |
| Sound: Night mode | `audio_night_mode` | `false` | Reduces loud spikes and boosts quiet dialogue for comfortable low-volume listening. |
| Sound: Headphone surround | `audio_headphone_surround` | `false` | Converts PC surround sound into directional stereo audio for headphones. Turn off when using speakers. |
| **Microphone: Device microphone** | `stream_mic` | `true` | Allow streaming devices to send their microphone to this PC. Devices only transmit audio when mic forwarding is turned on there. |
| Microphone: Virtual microphone | `microphone_device` | `auto` (Automatic) | Automatic uses Steam Streaming Microphone when available. Rubylight needs USB audio support in Setup and works without Steam. |
| **Input devices: Keyboard input** | `keyboard` | `true` | Allow connected devices to send keyboard input to this PC. |
| **Input devices: Mouse input** | `mouse` | `true` | Allow connected devices to control the mouse on this PC. Also required for pen and touch input. |
| **Input devices: Controller input** | `controller` | `true` | Allow connected devices to use virtual game controllers on this PC. |
| Input devices: Remote Input app entry | `enable_input_only_mode` | `false` | Add a Remote Input entry to the app list so devices can send keyboard, mouse, and controller input without video. |
| Keyboard: Keyboard layout | `keyboard_layout` | `client` | Layout used to translate incoming keys to scan codes. Use client to match the device, us for US English, or an 8-digit Windows layout ID. |
| Keyboard: Keyboard driver mode | `keyboard_mode` | `auto` (Automatic) | Virtual keyboard also works in games that ignore software input. |
| Keyboard: Send hardware scan codes | `always_send_scancodes` | `true` | Send physical key scan codes instead of virtual keys, which many games require. Turn off only if a device types wrong characters. |
| Keyboard: Right Alt as Windows key | `key_rightalt_to_key_win` | `false` | Map the right Alt key to the Windows key for devices without one. Disables right Alt / AltGr typing. |
| Keyboard: Key repeat delay | `key_repeat_delay` | `250` ms | Delay in milliseconds before a held key starts repeating. Set to 0 to disable key repeat. |
| Keyboard: Key repeat rate | `key_repeat_frequency` | `30.0` Hz | Number of repeats per second while holding a key. Decimals allowed; 0 uses the default. |
| Keyboard: Auto-open device keyboard | `keyboard_follows_focus` | `true` | Automatically open the client's on-screen keyboard when a text field is focused on this PC and hide it afterward. |
| Keyboard: Send text context for suggestions | `text_input_surrounding_text` | `false` | Share text around the cursor with the client's keyboard for autocomplete. Never reads password fields. |
| Keyboard: Keyboard shortcut for Guide button | `guide_button_hotkey` | Off (`""`) | Optional keyboard key or chord (`F13`, `ScrollLock`, `Ctrl+Alt+G`, etc.) bound to the virtual controller's Guide/Home button. |
| Mouse, pen and touch: Touch input mode | `touch_mode` | `client` (Native touch) | Send client touch input directly to Windows, or emulate a mouse or trackpad for games that lack touch support. Requires Native pen and touch. |
| Mouse, pen and touch: High-resolution scrolling | `high_resolution_scrolling` | `true` | Forward smooth, fine-grained scroll wheel steps. Turn off if older apps scroll too fast. |
| Mouse, pen and touch: Native pen and touch | `native_pen_touch` | `true` | Send stylus and touchscreen input directly to Windows as native pen and touch events. Turn off to fall back to mouse emulation. |
| Mouse, pen and touch: Mouse driver mode | `mouse_mode` | `auto` (Automatic) | How mouse movement is sent to Windows: auto (Virtual mouse when the Rubylight input driver or usbip-win2 is installed), virtual_mouse, or injection. |
| Mouse, pen and touch: Native touchpad gestures | `native_touchpad` | `true` | Forward client touchpad input as a Windows precision touchpad for native scrolling and gestures. |
| Mouse, pen and touch: Stylus barrel roll | `pen_barrel_roll` | `true` | Forward stylus rotation angle for pens and devices that report barrel roll. Requires Native pen and touch. |
| Mouse, pen and touch: Touch sensitivity | `touch_sensitivity` | `100` % | How fast two fingers scroll in Mouse and Trackpad mode, and how fast a swipe moves the pointer in Trackpad mode. |
| Mouse, pen and touch: Touch gestures | `touch_gestures` | `true` | In Mouse or Trackpad touch mode, use two fingers to scroll and two-finger tap to right-click. |
| Mouse, pen and touch: Client-rendered cursor | `client_cursor` | `true` | Let the client draw the mouse cursor locally for zero cursor lag. Works on Rubylight's virtual displays and with Desktop Duplication; otherwise the cursor stays in the video. |
| Controllers: Virtual controller type | `gamepad` | `auto` (Automatic) | Virtual controller model shown to games. Automatic matches each device's controller; USB/IP and ViGEmBus types require their respective drivers. |
| Controllers: Stick touch from movement | `steam_stick_touch_threshold` | `10` % | Stick movement that counts as touch on a virtual Steam Controller. 0 disables simulated touch. Real touch still works. |
| Controllers: Xbox compatibility in SDL games | `sdl_gamepad_compatibility` | `auto` (Automatic) | Disable SDL Raw Input for games Rubylight starts with 1–4 virtual Xbox One or Xbox Series controllers. On also covers later connections. Off keeps the game's defaults. |
| Controllers: Emulator motion server (DSU) | `enable_dsu_server` | `false` | Expose controller gyro, buttons, and touch to emulators via DSU/Cemuhook on this PC only. Turn off unless you use emulators. |
| Controllers: Controller vibration | `forward_rumble` | `true` | Send game rumble and vibration effects back to the client controller. |
| Controllers: Host audio-to-haptics | `audio_haptics` | `false` | Convert game bass and impacts into DualSense haptics when a game sends no rumble of its own; this host setting is separate from the client's audio-to-haptics. Applies immediately. |
| Controllers: Audio haptics strength | `audio_haptics_strength` | `100` % | Intensity of audio-driven haptics (0 disables). Values above 100% boost quiet effects but may clip loud hits. |
| Controllers: Use DualSense for gyro and touchpads | `auto_dualsense_features` | `true` | When Virtual controller type is Automatic, emulate a DualSense if the controller has motion sensors or a touchpad so games can use them. Turn off for Xbox-only games. |
| Controllers: Back button clicks touchpad | `ds4_back_as_touchpad_click` | `true` | When using DualShock 4 (ViGEmBus), pressing Back also clicks the touchpad for controllers that lack a touchpad button. |
| Controllers: Hold Back for Guide | `back_button_timeout` | Off (`-1`) | Hold the configured Guide button or chord (`guide_button_chord`, Back/Select by default) for this many milliseconds (0-60000) to emulate Guide/Home; -1 disables. |
| Controllers: Guide button trigger | `guide_button_chord` | `back` | Controller button or `+`-joined chord (default `back`, e.g. `lb+rb+y` or `r4`) held for `back_button_timeout` ms to emulate Guide/Home. |
| Controllers: Motion server port | `dsu_server_port` | `26760` | UDP port for the DSU motion server (1024-65535). Requires a restart. |
| Controllers: Allow LAN access to motion server | `dsu_server_lan` | `false` | Warning: unauthenticated. Allows emulators on other PCs on your local network to read controller input over DSU. |
| Couch menu: Couch menu | `couch_menu` | `true` | On-screen overlay menu rendered by this PC so any client can change audio and stream options mid-game. |
| Couch menu: Couch menu triggers | `couch_menu_open_with` | `controller,keyboard,touch` | Enabled ways to open the couch menu (controller, keyboard, touch). Omit the setting to enable all three or use a lone comma to disable all three. |
| Couch menu: Controller shortcut | `couch_menu_controller_chord` | `l3+r3` | Controller buttons held together to open the couch menu, joined with `+` (default `l3+r3`). |
| Couch menu: Controller hold duration | `couch_menu_hold_ms` | `1000` ms | How long to hold the controller shortcut before opening the Couch menu (300 to 3000 ms). |
| Couch menu: Corner hold duration | `couch_menu_corner_hold_ms` | `1500` ms | How long to hold the top-left corner with touch, pen, or mouse before opening the Couch menu (500 to 3000 ms). |
| Couch menu: Keyboard shortcut | `couch_menu_keyboard_chord` | `ctrl+alt+backspace` | Keyboard shortcut for the couch menu (`ctrl+alt+backspace`, `ctrl+alt+home`, `ctrl+alt+end`, or `ctrl+alt+insert`). |
| Couch menu: Couch menu text size | `couch_menu_text_scale` | `auto` (Automatic) | Couch menu text size (`auto`, `small`, `normal` or `large`); Automatic follows the stream size. |
| Steam Deck and back grips: Steam Deck controller mode | `steam_deck_controller` | `auto` (Automatic) | Automatic passes a Steam Deck through natively when Steam is running so Steam Input works, and uses a virtual controller otherwise. |
| Steam Deck and back grips: Back grip L4 | `back_grip_l4` | `none` (Nothing) | Button mapped to the upper-left back paddle on Steam Deck, Xbox Elite, or DualSense Edge controllers. |
| Steam Deck and back grips: Back grip R4 | `back_grip_r4` | `none` (Nothing) | Button mapped to the upper-right back paddle on Steam Deck, Xbox Elite, or DualSense Edge controllers. |
| Steam Deck and back grips: Back grip L5 | `back_grip_l5` | `none` (Nothing) | Button mapped to the lower-left back paddle on Steam Deck, Xbox Elite, or DualSense Edge controllers. |
| Steam Deck and back grips: Back grip R5 | `back_grip_r5` | `none` (Nothing) | Button mapped to the lower-right back paddle on Steam Deck, Xbox Elite, or DualSense Edge controllers. |
| USB devices: USB devices | `usb_forwarding` | `false` | Your devices can use a wheel, stick or drive plugged into them on this PC while they stream. Set it up once under Devices. |
| USB devices: Max USB devices | `usb_max_devices` | `8` | Maximum number of forwarded USB devices connected to this PC at the same time. |
| USB devices: Allow USB network adapters | `usb_network_adapters` | `false` | A network adapter from another device can redirect this PC's whole internet traffic. Leave it off unless you need one here. |
| Virtual speakers: Keep virtual speakers default | `keep_sink_default` | `true` | Switch back to virtual speakers if Windows or another app changes the default audio device mid-stream. |
| Virtual speakers: Keep virtual speakers while paused | `hold_sink_while_paused` | `true` | If you disconnect during a game, the virtual speakers stay and your PC is silent. Its own speakers come back as soon as someone uses its keyboard, mouse or touchscreen. |
| Virtual speakers: Auto-install Steam audio drivers | `install_steam_audio_drivers` | `true` | With Steam installed, Rubylight adds Steam Streaming Speakers when it starts, so your first stream has sound. Steam Streaming Microphone follows once a device sends its microphone. |
| Key remapping: Key remapping | `keybindings` | none | Remap incoming keys using paired Windows virtual-key codes in JSON, such as ["0x10", "0xA0"]. |

### Games

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| App behavior: Confirm takeover from other devices | `remote_takeover_confirm` | `always` (Always (quit and replace)) | Require a second confirmation within 60 seconds before another paired device can quit or replace the running game. |
| App behavior: Quit game when everyone leaves | `terminate_on_pause` | `false` | Closes the running game when the last device disconnects (unsaved progress may be lost). Keep off to resume later. |
| App behavior: Delay before quitting the game | `terminate_on_pause_delay_minutes` | `0` min | Minutes Quit game when everyone leaves waits after the last device disconnects, and a returning device cancels it. Set to 0 to close at once. |
| App behavior: App shutdown timeout | `exit_timeout` | `10` s | Seconds an app gets to exit cleanly when you quit it before Rubylight forces it closed. Set to 0 to force-close immediately. |
| App behavior: Game exit grace delay | `game_exit_grace_secs` | `5` s | Seconds to wait after a tracked game exits on its own before ending the stream. Set to 0 to end immediately. |
| App behavior: Pause games | `quick_suspend` | `off` (Off) | Allow devices to pause a running game's process and resume it later, even from another device. Disabled automatically when anti-cheat is detected. |
| App behavior: Launch curtain | `launch_curtain` | `false` | Show the game's cover art on Nightjar while launching instead of the desktop and splash screens, and bring the game window to front. |
| App behavior: Run games in a private Gamescope display | `gamescope` | `false` | Leave the desktop free while you play at the streaming device’s resolution. Requires Gamescope, PipeWire and libei, and a launcher that can run in the private display. |
| App behavior: Gamescope to use | `gamescope_provider` | `auto` (Automatic) | Automatic uses Rubylight’s own Gamescope when it is installed, for HDR and even frame timing. Choose the system’s if a game has trouble with it. |
| App behavior: Close idle Steam before a Gamescope game | `gamescope_close_steam` | `false` | Ask Steam to exit so the private display can start it. Leave off to keep Steam open on the desktop. |
| App behavior: Steam profile for Gamescope | `gamescope_steam_profile` | empty | Give private Steam games their own sign-in and downloads, separate from the desktop. Enter a profile name to use native Steam with Bubblewrap, or leave blank for the desktop account. Controllers can affect both games. |
| App behavior: Open Steam Big Picture for Steam games | `steam_big_picture` | `false` | Enter Steam Big Picture before launching Steam library games and exit it cleanly when the game closes. Leave off for desktop Steam. |
| App behavior: Steam account | `steam_account` | empty | Steam restarts with this account before a Steam game starts, which can take a minute. Usually set for one device under Devices, or for one game. |
| App behavior: Bring back the earlier Steam account | `steam_account_return` | `true` | Two minutes after the last stream, Steam restarts with the account it had before a device changed it. |
| Library sync: Auto-sync libraries | `library_auto_sync` | `true` | Automatically check enabled game launchers and folders for new or removed games. When off, update manually with Sync now. |
| Library sync: Remove uninstalled games | `library_autosync_remove_uninstalled` | `true` | Automatically remove synced entries when a game is uninstalled. Games you added or edited yourself are never removed. |
| Library sync: Sync all installed games | `library_sync_all_installed` | `true` | Import every installed game from supported launchers. Turn off to sync only your most recently played games. |
| Library sync: Recent games limit | `library_recent_games` | `10` | Maximum number of recently played games to import when Sync all installed games is off (0 disables). |
| Library sync: Recent games max age | `library_recent_max_age_days` | `30` days | Only import games played within this many days. Set to 0 to include all games regardless of last played date. |
| Playnite: Playnite integration | `playnite_enabled` | `true` | Sync and launch games through Playnite using the Rubylight Playnite plugin. Turning off stops Playnite-linked games from launching. |
| Playnite: Included categories | `playnite_sync_categories` | none | Additional Playnite categories to sync as a JSON list, e.g. ["Couch", "Racing"]. |
| Playnite: Excluded games | `playnite_exclude_games` | none | JSON list of Playnite game IDs to exclude from sync. Deleting a game on the Games page also excludes it. |
| Playnite: Remove unplayed after (days) | `playnite_autosync_delete_after_days` | `14` days | Automatically remove synced Playnite apps that are not played within this many days. Set to 0 to keep indefinitely. |
| Playnite: Playnite Fullscreen app | `playnite_fullscreen_entry_enabled` | `auto` (Automatic) | Automatic adds Playnite Fullscreen when Rubylight finds Playnite. You can play without a plugin. |
| Playnite: Included library plugins | `playnite_sync_plugins` | none | Additional Playnite library plugin IDs to sync as a JSON list. |
| Playnite: Excluded categories | `playnite_exclude_categories` | none | JSON list of Playnite category names to exclude from sync. |
| Playnite: Excluded library plugins | `playnite_exclude_plugins` | none | JSON list of Playnite library plugin IDs to exclude from sync. |
| Playnite: Replace older recent games | `playnite_autosync_require_replacement` | `true` | Keep the recent-games list at a fixed size by removing older synced games when new ones are added. |
| Game folders: Game folders | `library_local_folders` | none | Folders containing one game per subfolder (such as D:\Games) for games not managed by a launcher. |
| Game folders: Excluded folders | `library_local_exclude` | none | Subfolders inside your Game folders to skip during scanning, by name or full path. |
| ROM folders: ROM folder profiles | `library_rom_profiles` | none | Emulator profiles that scan folders for matching ROM files and add them to your library. Playnite sync remains separate. |
| Covers: SteamGridDB API key | `steamgriddb_api_key` | none | Automatically fetch cover art from SteamGridDB for apps without covers. Sends app names or Steam IDs to SteamGridDB. |
| Play together: Background game mode | `background_mode` | `workstation` (Work) | How a game plays for a device while someone else uses this PC. Work runs it in a Windows session of its own once set up; Co-op helper plays the games it supports. |
| Play together: Co-op helper folder | `nucleus_path` | empty | Folder containing the unpacked co-op helper 2.4.2 (under C:\Program Files) required for multi-instance co-op and for background games when you select Co-op helper. |
| Play together: Max co-op players | `nucleus_coop_players` | `4` | Maximum players in a co-op session (1 to 4). The PC starts one copy of the game per player, even if fewer devices join, so choose as many as play. |
| Play together: When another device joins the running game | `guest_join` | `off` (Off (join normally)) | Controls whether another paired device joining an active game becomes a guest (`off`, `ask`, or `allow`). |
| Play together: Default guest permissions | `guest_permission` | `controller` (Controller only) | Default input access for guests unless changed per guest. Controller is safest for co-op; full input allows operating Windows. |
| Lossless Scaling: Lossless Scaling path | `lossless_scaling_path` | empty | Path to LosslessScaling.exe or its install folder. Leave empty to auto-detect in Steam and standard locations. |
| Commands around every app: Global prep commands | `global_prep_cmd` | none | Commands run before any app starts (do) and after it exits (undo). If a do command fails, the app will not launch. |
| Commands around every app: Global pause/resume commands | `global_state_cmd` | none | Commands run whenever any stream resumes (do) or pauses (undo), before the app's own state commands. |
| Commands from devices: Quick PC commands | `server_cmd` | none | Custom commands devices with PC commands permission can run from their stream menu ([stream menu commands](configuration.md#stream-menu-commands)). |

Earlier releases kept these five options once for each launcher, under `<launcher>_auto_sync`, `<launcher>_autosync_remove_uninstalled`, `<launcher>_sync_all_installed`, `<launcher>_recent_games` and `<launcher>_recent_max_age_days` (`steam`, `epic`, `battlenet`, `microsoft`, `ea`, `ubisoft`, `gog`, `library_local` and `playnite`). Rubylight folds them into the shared settings when it loads a configuration: the shared value is the one every launcher agreed on, and a launcher whose value differed keeps its own key, which the sync still reads in place of the shared value. Saving a different value for a shared setting applies it to every launcher again.

#### Launcher options (on the Games page)

The Games tab lists these as one row, Game sources, with a link to the Games page; a link to a launcher's group, or to one of these settings, opens the group in full, and a changed one shows by itself.

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| Steam options: Steam library | `steam_enabled` | `true` | Sync installed Steam games and cover art into your library, and end the stream when the game exits. |
| Steam options: Include Steam tools & DLC | `steam_include_tools` | `false` | Also import Steam tools, runtimes, and redistributables alongside games. |
| Steam options: Include non-Steam shortcuts | `steam_include_shortcuts` | `false` | Also import non-Steam games and shortcuts added to Steam. |
| Steam options: Excluded games | `steam_exclude_games` | none | JSON list of Steam app IDs or game names to exclude from sync, e.g. ["570", {"name": "Dota 2"}]. |
| Epic Games options: Epic Games library | `library_epic_enabled` | `true` | Sync installed Epic Games titles and cover art into your library, and end the stream when the game exits. |
| Epic Games options: Excluded games | `epic_exclude_games` | none | JSON list of Epic Games names or IDs to exclude from sync, e.g. [{"name": "Fortnite"}]. |
| Battle.net options: Battle.net library | `library_battlenet_enabled` | `true` | Sync installed Battle.net games into your library and end the stream when the game exits. |
| Battle.net options: Excluded games | `battlenet_exclude_games` | none | JSON list of Battle.net game names or IDs to exclude from sync, e.g. [{"name": "Overwatch 2"}]. |
| Microsoft Store and Xbox options: Microsoft Store and Xbox library | `library_microsoft_enabled` | `true` | Sync installed Xbox app and Microsoft Store games into your library and end the stream when the game exits. |
| Microsoft Store and Xbox options: Excluded games | `microsoft_exclude_games` | none | JSON list of Microsoft Store or Xbox game names or IDs to exclude from sync, e.g. [{"name": "Halo Infinite"}]. |
| EA app options: EA app library | `library_ea_enabled` | `true` | Sync installed EA app games into your library and end the stream when the game exits. |
| EA app options: Excluded games | `ea_exclude_games` | none | JSON list of EA app game names or IDs to exclude from sync, e.g. [{"name": "Apex Legends"}]. |
| Ubisoft Connect options: Ubisoft Connect library | `library_ubisoft_enabled` | `true` | Sync installed Ubisoft Connect games into your library and end the stream when the game exits. |
| Ubisoft Connect options: Excluded games | `ubisoft_exclude_games` | none | JSON list of Ubisoft Connect game names or IDs to exclude from sync, e.g. [{"name": "Assassin's Creed Mirage"}]. |
| GOG options: GOG library | `library_gog_enabled` | `true` | Sync installed GOG Galaxy and standalone GOG games into your library and end the stream when the game exits. |
| GOG options: Excluded games | `gog_exclude_games` | none | JSON list of GOG game names or IDs to exclude from sync, e.g. [{"name": "Cyberpunk 2077"}]. |

### Network

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| Pairing: Allow pairing | `enable_pairing` | `true` | Allow new devices to pair with this PC. Already paired devices continue working when turned off. |
| Pairing: Full-screen pairing PIN prompt | `pairing_pin_popup` | `false` | Show a full-screen PIN prompt on this PC when a local network device asks to pair, navigable by keyboard, touch, or gamepad. |
| Discovery and internet: Automatic port forwarding | `upnp` | `false` | Forward streaming ports automatically through UPnP, PCP, or NAT-PMP for remote play. [Play over the internet](configuration.md#play-over-the-internet) |
| Discovery and internet: Play over the internet | `internet_play` | `false` | Let paired Nightjar devices connect over the internet without port forwarding using STUN and a public DHT. Requires a restart. [Play over the internet](configuration.md#play-over-the-internet) |
| Discovery and internet: Local network discovery | `enable_discovery` | `true` | Broadcast this PC on your local network (mDNS) so clients find it automatically. When off, add this PC by IP address. |
| Discovery and internet: STUN servers | `internet_play_stun_servers` | empty | Comma-separated STUN servers (host:port) for public IP detection. Empty uses built-in defaults. Requires a restart. |
| Discovery and internet: Remote wake relay | `away_wake_relay` | `false` | Allow an always-on paired Nightjar device on your LAN to wake this PC over the internet. Requires Play over the internet. [Away wake relay](configuration.md#away-wake-relay) |
| Streams: Local network encryption | `lan_encryption_mode` | `0` (Off) | Encrypts stream traffic on your local network (including a system Tailscale VPN). Off avoids extra CPU work on slower clients; Required blocks unencrypted clients. |
| Streams: Internet encryption | `wan_encryption_mode` | `1` (Optional (when supported)) | Encrypts streams outside your local network. Off sends unencrypted video over the internet; Required blocks clients without encryption. |
| Streams: Disconnect timeout | `ping_timeout` | `10000` ms | How long to wait without a response from a client before ending its stream. Longer waits survive brief drops but hold sessions open longer. |
| Streams: Prioritize stream traffic (DSCP) | `dscp_tagging` | `true` | Marks local stream packets so supported routers and Wi-Fi prioritize video and audio. Turn off if your router stutters or drops marked packets. |
| WebRTC: WebRTC server | `webrtc_server` | `false` | Allow local TVs and browsers using the Moonlight WebRTC protocol to connect. Off by default because setup traffic is unencrypted. |
| WebRTC: WebRTC signaling port | `webrtc_port` | `8000` | TCP port used by WebRTC clients for connection setup. Discovery always uses UDP 8000. |
| WebRTC: WebRTC media port | `webrtc_media_port` | `8001` | UDP port for WebRTC video, audio, and input. Change only if another program uses it. |
| File transfer: File transfer | `file_transfer` | `false` | Allow paired devices to upload and download files on this PC. Requires per-device upload or download permission. |
| File transfer: File transfer folder | `file_transfer_dir` | empty | Folder used for uploads and downloads. Leave empty to use Downloads\Rubylight. |
| File transfer: Max file size | `file_transfer_max_mb` | `4096` MiB | Maximum allowed size for uploaded files. Larger uploads are rejected before transfer starts. |
| File transfer: Transfer speed limit while streaming | `file_transfer_stream_mbps` | `50` Mbit/s | Caps combined upload and download speed during active streams so file transfers do not cause stutter. Set to 0 for unlimited speed. |
| Shared folders: Shared folders | `shared_folders` | none | PC folders that paired devices can browse and access. Grant access per device on the Devices page. |
| Clipboard: Clipboard images | `clipboard_image` | `true` | Allow devices with clipboard permission to copy and paste images in addition to text. |
| Clipboard: Max clipboard image size | `clipboard_image_max_mb` | `16` MiB | Maximum PNG size allowed for clipboard image sync in either direction. |
| Ports and addresses: Base port | `port` | `47989` | Starting network port used by Moonlight and Rubylight services. Change only if another program conflicts; moves this console's port too. |
| Ports and addresses: IP protocol | `address_family` | `ipv4` (IPv4 only) | Choose IPv4 only, IPv6 only, or IPv4 and IPv6. Ignored when a specific Listen address is set. |
| Ports and addresses: Listen address | `bind_address` | empty | Restrict connections and discovery to one local IP address on this PC. Leave empty to listen on all network interfaces. |

### Advanced

| Setting | Key | Default | What it does |
| --- | --- | --- | --- |
| Console: Web console access | `origin_web_ui_allowed` | `lan` (Local network) | Controls which networks can open this console and its API. Local network is recommended; Any network exposes the console to the internet. |
| Console: Trusted web origins | `csrf_allowed_origins` | none | Extra web origins allowed to modify settings when accessing this console through a reverse proxy. |
| Console: Sign-in token lifetime | `session_token_ttl_seconds` | `7200` s | How long a console sign-in token lasts before automatic browser renewal. |
| Console: Remembered sign-in duration | `remember_me_refresh_token_ttl_seconds` | `604800` s | How long Keep me signed in stays active in a browser (up to 366 days). Lower on shared PCs. |
| Logging: Log level | `min_log_level` | `info` (Information) | Detail level written to the Rubylight log. Applies immediately; use Debug when reporting issues. |
| Logging: Log file path | `log_path` | `logs/butterpollo.log` | File path for the Rubylight log. Relative paths are stored inside the configuration folder. |
| AI troubleshooting: Let an AI assistant find stream problems | `mcp_troubleshooting_enabled` | `false` | An assistant on this PC may ask to read stream measurements and suggest settings. You allow each request here for one hour and apply every change yourself. |
| MCP computer use: Allow MCP Computer Use | `mcp_computer_use_enabled` | `false` | Let an AI assistant on this PC ask to see the screen and use the keyboard and mouse (MCP). Leave off unless you use one. |
| MCP computer use: Require approval per MCP session | `mcp_require_session_approval` | `true` | Require explicit human approval before an MCP client can send input. Leave on unless running trusted unattended local automation. |
| MCP computer use: MCP panic takeover hotkey | `mcp_panic_hotkey` | `Ctrl+Alt+Esc` | Global shortcut that immediately kills MCP control and releases all held keys and buttons. Leave blank to restore Ctrl+Alt+Esc. |
| MCP computer use: MCP human takeover cooldown | `mcp_human_takeover_cooldown_ms` | `5000` ms | Milliseconds to pause MCP control after local mouse or keyboard input preempts it (500 to 60000 ms). |
| MCP computer use: MCP max actions per second | `mcp_max_actions_per_sec` | `10` | Maximum input actions per second an MCP client may execute (1 to 60). Lower values make agent actions easier to monitor and stop. |
| MCP computer use: Prefer isolated Spectator virtual display for MCP | `mcp_spectator_virtual_display` | `true` | Prefer an isolated Spectator virtual display for MCP sessions so agents do not disturb your primary desktop monitor. |
<!-- END GENERATED SETTINGS -->
