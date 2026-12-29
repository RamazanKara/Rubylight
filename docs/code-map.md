# Code map

[Rubylight docs](README.md) › [For developers](README.md#for-developers) · [Architecture](architecture.md) · [Build guide](building.md) · [Developer guide](../rust/README.md) · [Nightjar's map](../client/docs/code-map.md)

[Architecture](architecture.md) explains how a stream works. This page holds what the tree itself doesn't tell: where to start, which test is the narrowest, what goes together and what went wrong before. It is written for people and coding agents changing the host; Nightjar has [its own map](../client/docs/code-map.md).

What a file does stands in its own header, where `find` and `index` read it. `python tools/code_map.py check` fails when a file named here is gone, when a name in a link's text no longer occurs in the linked file, or when a table row grows past 750 characters. Correct the page in the change that moves the code.

## Look it up

| Question | Command |
| --- | --- |
| Where is the code for this? | `python tools/code_map.py find wake a sleeping PC` names the files to start with and the rows of these maps that fit; `--in client` searches one folder. For an exact name use `git grep` |
| What is in this folder? | `python tools/code_map.py index rust/host/stream/src/stream` prints lines, tests and the header sentence of each file; `--dirs` sums folders |
| What else changes when this file changes? | `python tools/code_map.py with rust/core/config/src/config.rs` |
| Where have bugs been found? | `python tools/code_map.py hot rust/windows` lists fix commits per file |
| Which checks cover my change? | `python3 tools/dev.py check --local --dry-run` or `tools\dev.ps1 check -Local -DryRun` |
| Where do I start a fix? | `python3 tools/dev.py plan controller deadzone` suggests files and tests. The diff selects checks. Add `--json` for scripts. |
| How do builders coordinate? | [Coordinate a batch](building.md#coordinate-a-batch) covers `tools/dev.py team`, reported usage and `tools/dev.py batch`. [Wait for changes](building.md#wait-for-changes) covers `tools/dev.py watch` and CI events. Test with `python3 -m unittest discover -s tools -p 'test_dev_*.py'`. |
| What did the last agent check? | `python3 tools/dev.py handoff --compact` checks the latest local results against this checkout. Add `--worktrees <dirs...>` for other local builders. Pass the run folder for an older run. On Linux, add [`--windows`](building.md#pick-up-a-check-run) with the matching Windows summary to see which platform checks remain. |
| Where did checks lose time? | `python3 tools/dev.py stats --since YYYY-MM-DD` counts stale runs, build-lock waits and [build regressions](building.md#pick-up-a-check-run). Add `--json` for cache and compilation metrics. Test with `python3 tools/test_dev_stats.py`, `python3 tools/test_dev_metrics.py` and `python3 tools/test_build_lock.py`. |
| How do I resume a batch? | [CI and the laptop](building.md#other-lanes-github-ci-and-the-laptop) describes `python3 tools/ci.py <branch> --resume`. Test with `python3 -m unittest discover -s tools -p 'test_ci*.py'`. |
| What still blocks a release? | `python3 tools/release_prep.py --status --flow` lists prerequisites and next steps for both repositories. [Release evidence and timing](../rust/release/README.md#resume-a-release) explains `--evidence` and `tools/build_times.py`. Test with `python3 -m unittest discover -s tools -p 'test_release*.py'` and `python3 tools/test_build_times.py`. |
| What depends on the GitHub owner? | `python3 tools/repo_references.py --group workflows` lists the automation references in both trees. [Review a repository move](building.md#review-a-repository-move) covers update URLs and the offline fork tests. |
| Check one folder? | `python3 tools/dev.py check --local --paths rust/core/session/src/library` accepts files and directories together |
| Run one Cargo command in a warm target slot? | `python tools/dev.py cargo -- <args>` ([dev_cargo.py](../tools/dev_cargo.py)) |
| Does the Windows code compile, asked on Linux or a Mac? | `python3 tools/dev.py wincheck` ([wincheck.py](../tools/wincheck.py)); stand-ins for its tools: [wincheck_standin.py](../tools/wincheck_standin.py), for the Windows SDK: `rust/windows/abi/include/check`; test: `tools/test_wincheck.py` |
| Does Nightjar's Rust code compile for a Mac, asked on Linux? | `python3 tools/dev.py maccheck` ([maccheck.py](../tools/maccheck.py)); test: `tools/test_maccheck.py` |
| Batch-edit or verify all locales? | `python tools/i18n.py check` (or `apply`, `rename`, `prune` with `tools/i18n_glossary.json`); the web console: `npm run texts check` in `rust/web/` |
| Read every text changed since a release? | `python tools/i18n_changed.py --out <folder>` writes one checklist per language ([i18n_changed.py](../tools/i18n_changed.py)); `--since <commit>` starts at the last read |
| Scaffold boilerplate or load a workflow skill? | `python tools/scaffold.py --help` and `.agents/skills/` |

Each Rust module opens with a `//!` header saying what it owns. The index is built from those headers: write one for a new module, and keep it true when a module's job changes.

## Crates

| Crate | Folder | Holds |
| --- | --- | --- |
| `rubylight-protocol` | `client/protocol/core/` | Wire formats shared with Nightjar, `no_std`: a module for each extension message, every message id in [`ids.rs`](../client/protocol/core/src/ids.rs). |
| `rubylight-wire`, `rubylight-native-api`, `rubylight-traverse` | `client/protocol/{wire,native-api,traverse}/` | Also shared: codecs, packet crypto and error correction; the types of the [native API](native-api.md); reaching a paired host from outside its network. |
| Private networks | `client/protocol/traverse/src/overlay.rs`, `overlay/routing.rs`, `overlay/zerotier.rs`, `overlay/tailscale.rs` | Paired provider sockets and selection. Test `-p rubylight-traverse overlay`. |
| `butterpollo-{crypto, config, media-policy, input-policy, session}` | `rust/core/` | Protocol, state and policy without a Windows call. Decisions are plain functions over plain values, tested on any OS. |
| `butterpollo-win-{abi, pnp, graphics, display, io}` | `rust/windows/` | Everything that calls Windows: C bindings and shaders (`abi/`), device health (`pnp/`), capture, conversion, encoding and Radeon control (`graphics/`), display layout and recovery (`display/`), audio, input, processes, network and tray (`io/`). |
| `butterpollo-{stream, webrtc, web}`, `butterpollo` | `rust/host/` | The running host asks core what to do. Cargo selects the Windows or Linux implementation. `rust/host/` itself is the thin binary. |
| `rubylight-linux-{desktop, display, vdisplay}` | `rust/linux/` | Compositor and window identity, display modes and privacy curtains, and the optional kernel display interface. |
| `rubylight-linux-{graphics, wlcapture, screencast, convert, encode}` | `rust/linux/` | Linux frame ownership, direct Wayland and PipeWire capture, Vulkan conversion, hardware and software encoding. |
| `rubylight-transport` | `rust/transport/` | UDP batch boundaries, retry deadlines, source-pinned replies and native Linux and Windows socket operations. Check with `cargo test -p rubylight-transport`. |
| `rubylight-linux-{io, limiter}` | `rust/linux/` | Audio, input, game launch, login sessions, networking and the in-game Vulkan layer. |
| `butterpollo-host-tests`, `rubylight-interop` | `tests/host/`, `tests/interop/` | Tests of the whole host, and of the host with Nightjar's engine. Both switch on the host crates' `test-support` feature. |
| console | `rust/web/` | The Svelte console, served by the host from files. |
| website | `www/` | rubylight.de: static pages built with Astro. `www/README.md` says how to work on it and how it goes online. Its addresses are in `www/src/i18n/routes.ts`, the help pages come from this repository's documents through `www/src/docs/`, the web server is in `www/deploy/`, `www/tools/verify.mjs` checks a finished build, and `www/tools/moved.mjs` makes the pages that stay at the old addresses on GitHub Pages. |
| `butterpollo-vulkan-layer` | `rust/vulkan-layer/` | Vulkan layer and HDR probe inside the games Rubylight starts. |
| `butterpollo-own-pad`, `butterpollo-own-pad-xinput`, `butterpollo-own-pad-xinput-9` | `rust/own-pad/`, `rust/own-pad-xinput/`, `rust/own-pad-xinput-9/` | The pads Rubylight's driver keeps to one Windows session, numbered as XInput players, and the XInput library that puts them in front of a background game. The last has no source: it builds the library with the function numbers of `xinput9_1_0.dll`. |
| service, setup, drivers, NVIDIA adapter | `rust/service/`, `rust/setup/`, `rust/drivers/`, `rust/truehdr-runtime/` | Workspaces or crates of their own. The adapter is an MSVC DLL between NVIDIA's NGX and the host, built by `build.ps1 -Nvidia`. |

A behaviour usually has three homes. `rust/core/media-policy/src/encoder_policy.rs` decides, `rust/windows/graphics/src/amf.rs` applies it and `rust/host/stream/src/stream.rs` calls both. Put the decision in core, where its test needs no hardware.

## A stream, hop by hop

| Step | Where |
| --- | --- |
| Launch or resume | [`launch`, `resume`, `start`, `launch_back_half`](../rust/host/stream/src/nvhttp/launch.rs), whose steps are in [`launch_steps.rs`](../rust/host/stream/src/nvhttp/launch_steps.rs); the settings in force for this app and device come from `rust/host/stream/src/stream/config.rs` |
| RTSP | `rust/host/stream/src/rtsp_server.rs` negotiates and calls [`Media`](../rust/host/stream/src/stream.rs)'s `start`; the extension lines it offers are [`describe_lines`](../rust/core/media-policy/src/extensions.rs) |
| Session thread | [`spawn_session`](../rust/host/stream/src/stream/video.rs), then [`start_media`, `spawn_audio`](../rust/host/stream/src/stream/video/setup.rs), the loop [`run`](../rust/host/stream/src/stream/video/run.rs) and `rust/host/stream/src/stream/video/teardown.rs` |
| Capture timings | [`ClaimSamples`](../rust/host/stream/src/stream/video/run/timings.rs) collects fresh claims, cursor-only counts and WGC timestamps before encoder submission. [`log_timings`](../rust/host/stream/src/stream/video/run/timings/report.rs) calculates percentiles on the reporting thread. Test with `python3 tools/dev.py cargo -- test --locked -p butterpollo-stream --lib stream::video::run::timings::tests`. |
| Capture | One worker for all streams that need the same picture (`CaptureKey`): `rust/host/stream/src/stream/capture_worker.rs`, handing out the newest frame through `rust/host/stream/src/stream/capture.rs`; the ways to capture are in `rust/windows/graphics/src/capture.rs` and `capture/`, the choice between them in `rust/core/media-policy/src/capture_policy.rs` |
| Convert | `rust/windows/graphics/src/compute.rs` (D3D12 compute), `rust/windows/graphics/src/gpu_color.rs` (D3D11), both from `rust/windows/abi/src/shaders/color.hlsl` |
| Encode | [`configure_encoder`](../rust/host/stream/src/stream.rs) selects the [Windows](../rust/windows/graphics/src/encoder.rs) or [Linux](../rust/linux/graphics/src/encoder.rs) encoder through [shared policy](../rust/core/media-policy/src/encoder_policy.rs). [`Encoded`](../rust/core/media-policy/src/encoded.rs), [buffer reuse](../rust/core/media-policy/src/frame_pool.rs) and [PyroWave framing](../rust/core/media-policy/src/pyrowave/encode.rs) are common. |
| Packetize, send | [`spawn`, `submit`](../rust/host/stream/src/video_send.rs), `rust/host/stream/src/pyrowave_send.rs` for PyroWave, `rust/host/stream/src/stream/slices.rs` for the inline path; formats in `rust/core/media-policy/src/packet.rs` |
| Control, input | `rust/host/stream/src/stream/control.rs` and `stream/control/` run ENet and dispatch each message by its id; injection is `rust/windows/io/src/input.rs` and `input/` |
| Audio | `rust/host/stream/src/stream/audio.rs`, `audio_encoder.rs` and `audio_sink.rs` beside it; capture is `rust/windows/io/src/audio.rs` |
| End | [`session_begin`, `session_teardown`](../rust/host/stream/src/session_control.rs) are the two points every start and end pass; states are [`Machine`](../rust/core/session/src/session_state.rs); [`stop_streams`](../rust/host/stream/src/nvhttp/quit.rs) ends from HTTP |

Threads carry these names in a debugger and in `rust/host/stream/src/stall_watch.rs` lines: `session`, `control`, `capture`, `gpu-recovery`, `video-packetize`, `video-send`, `pyrowave-packetize`, `pyrowave-send`, `audio`, `audio route`, `server commands`, `gamepads`, `session-journal`.

Deadlines, by name: [`ENCODER_RECOVERY`](../rust/host/stream/src/stream/video.rs), [`RECOVERY_RETRY`, `DISPLAY_RETURN_WAIT`, `CAPTURE_START_WAIT`](../rust/host/stream/src/stream.rs), [`TIMEOUT`](../rust/host/stream/src/stream/device_recovery.rs) for a lost GPU, [`ping_timeout`](../rust/host/stream/src/network.rs), [`UNATTENDED_SWEEP`](../rust/host/stream/src/stream/control.rs), [`TEARDOWN_WAIT`](../rust/host/stream/src/session_control.rs).

## Where to start

Most features keep one name through every layer: `git ls-files ':(icase)*privacy*curtain*'` lists the decision in core, the Windows half, the host's wiring, the API, the console and Nightjar's files. That holds for `dvr`, `frame_warp`, `nvidia_component`, `nvidia_enhance`, `radeon`, `lossless`, `nucleus`, `wake_relay`, `invites`, `internet_play`, `game_files`, `game_settings`, `settings_backup`, `screen_change`, `hdr_picture`, `roaming` and `doctor`, among others. Their tests carry the name too (`tests/host/tests/reconnect_tests/`, `tests/host/tests/nvhttp_parity/native_tests/`).

This table has the areas whose files are named differently, and what their headers don't say.

| Area | Start | Good to know |
| --- | --- | --- |
| Encoder | `rust/core/media-policy/src/encoder_policy.rs`, `rust/windows/graphics/src/encoder.rs`, `rust/host/stream/src/stream/video/run.rs` | One file and folder per maker beside `encoder.rs`: `amf`, `nvenc`, `qsv`, `pyrowave`. Which GPU: `rust/core/media-policy/src/encoder_gpu.rs`. Repairs after a loss without a keyframe: `rust/core/media-policy/src/ltr.rs` with `amf`, or with `qsv/repairs.rs`. |
| Capture | `rust/core/media-policy/src/capture_policy.rs`, `rust/core/media-policy/src/capture_policy/picture.rs`, `rust/windows/graphics/src/capture.rs`, `rust/host/stream/src/stream/capture_worker.rs` | One app's window instead of a display: `app_window`. The wait for the first frame: `rust/host/stream/src/stream/video/setup.rs` and `rust/core/media-policy/src/cold_launch.rs`. |
| Linux GPU priority | `rust/linux/encode/csrc/priority.c`, `rust/linux/encode/csrc/worker.c`, `rust/linux/encode/csrc/worker_main.c`, `rust/linux/encode/tests/priority.c` | Vulkan queue creation, PyroWave worker lifetime, refusal and crash tests. |
| Colour, HDR | `rust/core/media-policy/src/hdr.rs`, `rust/core/media-policy/src/hdr/color.rs`, `rust/linux/graphics/src/encoder/tone.rs`, `rust/linux/encode/csrc/rgb.glsl`, `rust/windows/graphics/src/gpu_color.rs`, `rust/windows/graphics/src/compute.rs` | Check both Windows converters using `color.hlsl` (D3D11 and D3D12) and Linux CPU and Vulkan output against the shared reference. A display's own HDR values come from `rust/windows/display/src/display/rubylight_vdd.rs`. |
| Displays | `rust/core/media-policy/src/display_policy.rs`, `rust/core/media-policy/src/display_swap_chain.rs` (D3D11 or D3D12; the log's copy times and the guard against slow copies: `display_copy_times.rs`; direct conversion and what a stream says about it: `display_conversion.rs`, `display_ring_ahead.rs`; the copy itself: `rust/drivers/rubylight-vdisplay/driver/src/copier.rs`), `rust/windows/display/src/display.rs`, `rust/host/stream/src/display_session.rs` | What a stream changes goes back through `rust/windows/display/src/display_recovery.rs`, after a crash too. |
| Pacing, bitrate, loss | `rust/core/media-policy/src/stream_policy.rs` (when a picture goes out; `still_refresh.rs` and `steady_game.rs`: when it goes out again), `rust/core/media-policy/src/network_pacing.rs` (its packets), `rust/host/stream/src/video_send.rs` | One file per rule in `media-policy/src/`. `abr_sim/` plays them against modelled links and compares with a checked-in baseline (test filter `abr_sim`), before any hardware. |
| Input, controllers | `rust/core/input-policy/src/input_policy.rs`, `rust/core/session/src/gamepad_thread.rs`, `rust/core/input-policy/src/usbip/attached.rs`, `rust/linux/io/src/input.rs`, `rust/windows/io/src/input.rs`, `rust/host/stream/src/stream/control.rs` | One file per controller family in `input-policy/src/`. A press with its release at once: `pad_taps.rs` there. Whom Windows' own Xbox filter hands a pad's reports to: `rust/windows/io/src/input/xinputhid_target.rs`. When virtual mouse, touchpad and keyboard leave after the last stream: `rust/core/input-policy/src/virtual_devices_end.rs`, done by `rust/windows/io/src/input/device_removal.rs`. PCs that crash once a mouse is removed: `rust/windows/io/src/input/mouse_removal.rs`. |
| Numbered input (0x5554) | `client/protocol/core/src/input_repeat.rs` (format, sender, receiver), `rust/host/stream/src/stream/control/input_repeat.rs` | Its datagrams come in through `rust/core/session/src/direct_input.rs` (keys, replay). Nightjar's sending half: `client/protocol/client/src/input/queue/repeat.rs`. |
| Couch menu | `rust/core/input-policy/src/couch_menu/mod.rs` (opening it, its input, layout), `rust/core/session/src/couch_menu_model.rs` (pages, drawing), `rust/host/stream/src/couch_menu.rs` | Each converter puts it into the picture itself: `rust/windows/graphics/src/compute_menu.rs` and `rust/windows/graphics/src/gpu_color/menu.rs`. [Menu strings](../rust/host/stream/src/couch_menu/i18n.rs) come from [the host build](../rust/host/stream/build.rs). Browser sessions have no couch menu. [Design](couch-menu-design.md). |
| Frame Warp and PyroWave | `rust/core/media-policy/src/frame_warp/compute.rs`, `rust/core/media-policy/src/pyrowave/repeat.rs` | Shared buffer layout and encoded repeat cache. Platform graphics crates submit GPU work. |
| Motion cover (0x5559) | `client/protocol/core/src/motion_cover.rs`, `rust/core/media-policy/src/frame_warp/cover.rs`, `rust/core/session/src/session/frame_warp/cover.rs` | On the host a part of Frame Warp, measured on the thumbnails that has anyway. |
| Audio, microphone | `rust/core/media-policy/src/audio.rs`, `rust/windows/io/src/audio.rs`, `rust/host/stream/src/stream/audio.rs` | Mixing a surround output for a client with fewer speakers, and its limiter: `rust/core/media-policy/src/audio/mix.rs`. Which device plays, and putting it back: `rust/windows/io/src/audio_route.rs`. The microphone is `mic.rs` in session, io and stream. Both hosts share the [Opus codec](../rust/core/src/opus.rs) (test `audio::opus::tests`) and [speaker buffer](../rust/core/media-policy/src/audio/couch_mirror.rs). Party audio is `party_audio` in stream and Nightjar, `rust/core/media-policy/src/audio_dsp/party.rs`, `rust/windows/io/src/audio_party_route.rs` and `rust/host/stream/src/mic/party_tap.rs`. |
| Sessions, pairing | `rust/core/session/src/session_state.rs`, `rust/core/crypto/src/pairing.rs`, `rust/host/stream/src/session_control.rs` | HTTP is `rust/host/stream/src/nvhttp.rs`. A second device in one game is `multiclient`, called guests in the console and the API. Who may come back after Windows moves to another session: `session_return.rs` in session and stream. |
| Settings | `rust/core/config/settings.toml`, `rust/host/stream/src/stream/config.rs` | [How to add one](#checklists). The backup is `settings_backup`, its console API `rust/host/web/src/web/backup.rs`. |
| Two games on one TV, one Windows PC | `rust/core/session/src/split_games.rs`, `rust/host/stream/src/process/split_games.rs`, `rust/windows/io/src/split_games.rs` | [Setup](play-together.md#two-games-on-one-tv), console `rust/web/src/components/library/AppEditor.svelte`. Tests `split_games`, interactive Windows `split_games::tests::two_game_windows` and `rust/host/tests/split_games.rs` (`launch_pair`), web `AppEditorSync.test.mjs`. |
| Library, launch | `rust/core/session/src/library.rs`, `rust/host/stream/src/process.rs` | [FolderScan](../rust/core/session/src/library/discovery.rs) finds local games and ROMs. Both hosts supply file filters and limits. `Discovery::scan` combines the launcher results. Launcher modules include `steam`, `playnite` and `steam_big_picture`. [Dismissals](../rust/host/stream/src/library/dismissals.rs) link removals between launchers and Playnite. The Steam account a device plays with: `steam_account.rs` in stream over `rust/core/session/src/steam/accounts.rs`. What a launcher shows instead of the game: `launcher_prompt` and `launcher_watch`. |
| Quit a Playnite game | `rust/host/stream/src/playnite/launch.rs`, `rust/host/stream/src/playnite/launch/fallback.rs`, `rust/host/stream/src/playnite/launch_state.rs` | Test `library_replay_tracks_only_the_selected_executable` and `playnite_quit_closes_only_the_selected_game`. The library connection can confirm a command-line launch from a game tile. |
| Co-op, background streaming | `rust/core/session/src/background.rs`, `rust/core/session/src/nucleus.rs`, `rust/host/stream/src/nucleus.rs` | An instance's own sound from its start: `rust/host/stream/src/stream/instance_audio.rs`. |
| Launch curtain | `rust/core/session/src/launch_curtain.rs`, `rust/host/stream/src/launch_curtain.rs` | Its native API is `rust/host/web/src/native_api/curtain.rs`. |
| Leave and restore PC, Quit game | `rust/host/stream/src/session_actions.rs`, `rust/host/stream/src/session_control.rs` | The paired requests in `rust/host/web/src/native_api/core_routes.rs` carry the confirmed launch. Test `native_tests::session_and_snapshots_tests::targeted_quit` and `quick_suspend::switch`. |
| Quick Suspend | `rust/core/session/src/quick_suspend.rs`, `rust/host/stream/src/quick_suspend.rs` | In Windows it is only `suspend`: `rust/windows/io/src/process/suspend.rs`, `suspend_watch.rs` beside it, and `rust/host/src/suspend_recovery.rs` after a crash. |
| Hub Sync | `rust/core/session/src/hub_sync.rs`, `rust/host/stream/src/hub_store.rs`, `rust/host/web/src/native_api/hub.rs` | Nightjar merges in `client/protocol/policy/src/hub_sync/merge.rs`. |
| Stream tips | `client/protocol/native-api/src/advice.rs` (the rules, shared with Nightjar), `rust/core/session/src/advice.rs`, `rust/host/stream/src/stream_tips.rs` | Named `advice` where it is decided and tips where it is shown. The PC only ever finds lost pictures; `session_control.rs` counts the seconds with one. |
| Client extensions, native API | `rust/core/media-policy/src/extensions.rs`, `rust/host/web/src/native_api.rs` | Error titles and next steps: `rust/core/session/src/error_catalog.rs`. USB repair is `usbip_doctor` in core and io, `usb_doctor` in stream. |
| Browser play | `rust/core/session/src/webrtc/`, `rust/host/webrtc/src/` | The three players share `rust/web/src/lib/webrtc/`. Sharper picture (WebGPU, FSR 1): `sharper.ts` and `sharper.wgsl.ts` there, `rust/web/Sharper.test.mjs`, on a real graphics card `Sharper.browser.cjs`. |
| Console, API | `rust/host/web/src/web.rs`, `rust/web/src/lib/navigation.ts` | Sign-in and API tokens: `rust/core/crypto/src/auth.rs`. |
| Console password recovery | `rust/windows/io/src/launcher/password.rs`, `rust/host/password-reset.rc`, `rust/web/src/pages/Login.svelte` | On Windows, `python3 tools/dev.py cargo -- test -p butterpollo-win-io -p butterpollo-setup password`. The browser guard is covered by `-p butterpollo-web local_password_help`. |
| Updates, service | `rust/host/stream/src/updater.rs`, `rust/service/src/` | The service changes as rarely as possible; duties that change with the host are `rust/host/src/service_tasks.rs`. |
| Setup, drivers | `rust/setup/src/`, `rust/drivers/` | Repair: `rust/setup/src/repair.rs`; a missing driver comes back through `rust/service/src/driver_watch.rs` and `rust/setup/src/install/driver_repair.rs`. Who may use a driver: `rust/setup/src/install/gamepad_access.rs` and `rust/windows/pnp/src/usb_driver.rs`, which the host has too. |
| Tray, warnings | `rust/core/src/tray/` (shared state and notifications), `rust/core/session/src/tray/status.rs`, `rust/windows/io/src/tray.rs`, `rust/linux/io/src/tray.rs`, `rust/host/stream/src/runtime.rs` (`user_action`), `rust/host/stream/src/host_warnings.rs` (`problem`) | Warnings for the player's own device: `rust/core/session/src/native/doctor.rs`, shown by `client/protocol/policy/src/stream_problems.rs`. |
| Probes | `rust/probes/src/` | Several change real settings and say so in their header. The six without tests need `--features dev-probes`: `python tools/dev.py cargo -- run -p butterpollo-probes --features dev-probes --bin <name>`. |

### Linux host

| Change | Start here |
| --- | --- |
| Source or window ownership | `rust/linux/graphics/src/capture/source.rs`, `rust/linux/desktop/src/windows.rs`, `rust/linux/graphics/src/capture/window.rs` and `rust/linux/graphics/src/capture/x11.rs`. |
| Before sign-in | `packaging/linux/rubylight-boot.target`, `rust/linux/io/src/process/boot.rs` and `wait_for_desktop` in `rust/host/src/server.rs`. A separate Steam home uses `rust/linux/io/src/process/spawn/steam_profile.rs`. |
| Private game session | `rust/host/stream/src/gamescope.rs` reserves the launch. `rust/linux/desktop/src/gamescope.rs` tracks its display. `rust/linux/screencast/src/lib.rs` opens the matching PipeWire node. |
| Private game timing and HDR | `rust/linux/io/src/process/spawn/headless/compositor.rs` chooses the command and Vulkan layer. `packaging/gamescope/build.sh` builds the optional compositor. |
| SteamOS' Game Mode | `rust/linux/desktop/src/game_mode.rs` finds its screen and input socket; `packaging/linux/rubylight-home.sh` keeps Rubylight in the home folder there. |
| Seat change, input and pacing | `rust/linux/io/src/process/seat.rs`, `rust/linux/io/src/input.rs`, `rust/linux/io/src/limiter.rs` and `rust/transport/src/linux.rs`. Text on the desktop's own keyboard layout: `rust/linux/io/src/input/typing.rs`. |
| Encoder selection and loss | `rust/core/media-policy/src/encoder_policy.rs`, `rust/core/media-policy/src/user_helper.rs`, `rust/linux/graphics/src/encoder.rs`, `rust/linux/graphics/src/device_loss.rs`, `rust/linux/encode/src/lib.rs`. |
| Private Work desktop | `rust/linux/io/src/workstation/supervisor/`: `card.rs` for the graphics card it may use, `display.rs` for its X server and `screen.rs` for what Xwayland draws on. `identity/modifiers.rs` holds Shift, Ctrl and Alt under Xwayland. `rust/linux/desktop/src/x11/private.rs`, `rust/linux/graphics/src/capture/x11/buffer.rs` and [Linux Work checks](linux.md#verification). |
| Packages, installer and updates | `packaging/linux/package.sh`, `packaging/linux/install.sh`, `rust/host/stream/src/updater/package.rs`, `rust/host/src/bin/rubylight-update.rs`; `packaging/linux/check-package.sh` tries a package in a container. |
| Build and console | `packaging/linux/build.sh`, `packaging/linux/stage.sh`, `rust/web/src/lib/schema/linux.ts` and [Linux installation](linux-install.md). |

### Workstation, Work and background games

The plan and what still needs a Windows check are in [Workstation mode](designs/32-workstation-mode.md). The decisions are in `rust/core/session/src/workstation/`, Windows in `rust/windows/io/src/workstation/`, Linux in `rust/linux/io/src/workstation/`, the wiring in `rust/host/stream/src/workstation/`: `python tools/code_map.py index <folder>` says what each file does. On the wire and in Nightjar the files are `work_*.rs` in `client/protocol/{wire,client}/src/` and `client/protocol/policy/src/workstation/`; [how to drive the channels](designs/00-protocol-reservations.md#private-work-controller-bindings).

*probe* stands for `python3 tools/dev.py cargo --incremental -- test --locked -p butterpollo-probes --bin workstation_probe -- <filter>`, *session* for `python3 tools/dev.py cargo --incremental -- test --locked -p butterpollo-session -- <filter>`.

| Change | Start | Narrowest test |
| --- | --- | --- |
| Worker RPC, media and approved images | `supervisor/rpc.rs`, `supervisor/approved.rs`, `services.rs` | session `workstation::supervisor`, probe without a filter |
| Setup, provider, isolation | `provider.rs`, `setup.rs`, `access.rs`, `supervisor.rs` | session `workstation::`, probe without a filter |
| Why Windows refused the child sign-in, Credential Guard | `rust/windows/io/src/workstation/credential_guard.rs`, `services/startup.rs` (`sign_in_reason`) | On Windows `python3 tools/dev.py cargo --incremental -- test -p butterpollo-win-io -p butterpollo-stream credential_guard` |
| How often the full check runs, beside pictures, sound and input | `provider/watch.rs`, `rust/core/media-policy/src/workstation/playback.rs` | session `workstation::provider::tests::watching`, probe `sound_goes_on` |
| Listing the PC's windows and opening one while the others go on | `provider/beside.rs`, `rust/host/stream/src/workstation/listener/layout.rs` | session `workstation::provider::tests::beside`, on Windows [interop](../tests/interop/tests/workstation_interop.rs) `while_another_opens a_window_that_opens_slowly` |
| Startup, services, child applications, displays | `services.rs`, `supervisor/service.rs`, `supervisor/approved.rs`, `rust/host/webrtc/src/workstation.rs` | On Windows `python3 tools/dev.py cargo --incremental -- test -p butterpollo-win-io -p butterpollo-stream -p butterpollo-webrtc workstation`; [live](../tests/host/tests/nvhttp_parity/native_tests/workstation_live.rs) and [interop](../tests/interop/tests/workstation_interop.rs) tests. Alone, in a console: `-p butterpollo-win-io --lib explicit_conhost_tracks_cmd_with_a_running_subprocess -- --ignored --test-threads=1` |
| Approval at the PC, emergency disconnect, activity | `provider/approval.rs`, `provider/emergency.rs`, `approval.rs` | session `workstation::provider session::registry::tests::idle_watch activity`, probe `emergency` |
| Controller handoff, viewers, invitations | `access.rs`, `provider/audience.rs` | session `workstation::provider::tests::handoff viewer`, probe `desktop::handoff racing_controllers audience` |
| Work's resolution, frame rate and bitrate, the bits of a late picture | `Picture`, `StreamMode` and `drawn.rs` in `rust/core/media-policy/src/workstation.rs`, `services/startup.rs` | `python3 tools/dev.py cargo --incremental -- test --locked -p butterpollo-media-policy workstation`, session `workstation::setup` |
| App windows: video, timing, subscriptions | `presentation/feed.rs`, `rust/core/media-policy/src/workstation.rs`, `rust/windows/graphics/src/capture/wgc/exact.rs` | probe `round_trip::desktop media_process::video media_process::pacing`; pixels with FFmpeg and libx264: `software_decoded_pixels --ignored` |
| How often Windows draws a hidden session | `session_rate.rs`, asked for with `drawn` in `supervisor/service.rs`; its registry `rust/windows/io/src/workstation/session_rate.rs`, put back by `rust/setup/src/uninstall.rs` | session `workstation::session_rate`, on Windows `-p butterpollo-win-io session_rate` and `-p butterpollo-setup a_drawing_rate` |
| App input, focus | `presentation/feed/input.rs`, `identity/window/focus.rs` | probe `media_process::input media_process::video::channels` |
| Playback, microphone, audio checks | `provider/audio.rs`, `supervisor/helper/playback.rs`, `rust/windows/io/src/audio_route/workstation.rs`; the ten seconds before the first sound: `audio_route/workstation/first_sound.rs` | probe `desktop::audio microphone_waiting`, on Windows `-p butterpollo-win-io first_sound`; the diagnostics in `rust/probes/src/workstation/assess.rs`: `action_watch:: assess:: compare:: console_audio:: peaks::`; [what counts as evidence](designs/32-workstation-mode.md#audio-and-input-checks) |
| Clipboard | `provider/clipboard.rs`, `clipboard.rs` | probe `clipboard`; opt-in on a Windows console: `workstation::clipboard::monitor::tests::settings_monitor` |
| File transfers | `transfer/service.rs`, `services/files.rs` | probe `files_transport` |
| Member connections, channels | `connection.rs`, `client/protocol/wire/src/work_bind.rs` | probe `round_trip`, narrower `binding::socket:: binding::duplex:: binding::tls:: video::channels::` |
| App restore, saved layouts | `catalog.rs`, `supervisor/launch.rs`, `client/protocol/native-api/src/workspace.rs` | session `workstation::supervisor`, probe `saved_application_tracks`, [HTTPS tests](../client/protocol/client/tests/http_api/native_api/workstation_workspaces.rs) |
| Security keys ([WebAuthn](designs/33-workstation-webauthn.md)) | `webauthn.rs`, `listener/webauthn.rs`, `rust/host/src/workstation_dvc.rs` | session `workstation::webauthn`, on Windows `-p butterpollo-win-io workstation::webauthn`, and `python3 tools/dev.py cargo --client --incremental -- test -p rubylight-wire -p nightjar-policy -p nightjar-core -p nightjar-desktop-ui webauthn` |
| Background game: choice, sound, controllers | `game.rs`, `rust/core/session/src/nucleus/mode.rs`, `rust/host/stream/src/nucleus/registry/admit.rs` | probe `background_game controller`, session `nucleus::mode workstation::game`, [host launch tests](../tests/host/tests/reconnect_tests/background_tests.rs) |
| Background game in its own Windows session | `game/play.rs` (its life, step by step), `game/desk.rs` (its session and proofs), `games/adapter.rs`; its worker's checks on a thread beside the pictures: `supervisor/beside.rs`, `supervisor/helper/beside.rs`; what its device may not reach at the PC: `rust/host/stream/src/pc_access.rs`, `stream/control/isolated.rs` | session `workstation::game workstation::supervisor::beside`, on Windows `-p butterpollo-stream workstation::games`. The provider starts only with `background_games` and isolated playback in the setup (`services/startup.rs`); without it the host refuses these games |
| Console page | `rust/host/web/src/web/workstations.rs`, `rust/web/src/pages/Workstations.svelte` | `cd rust/web && node --test Workstations.test.mjs` |

## The web console (`rust/web/`)

Built with Svelte 5 and Vite into three bundles: `dist/` is the console, `dist/guest/` the player for invited guests, `dist/play/` the player for TVs and consoles. `npm run check`, `npm test` and `npm run build` verify it without a browser. The [design guide](../rust/web/DESIGN.md) has the direction, tokens and components.

- Pages are in `rust/web/src/pages/`, routed by `rust/web/src/lib/navigation.ts`; what they show is in `rust/web/src/components/`, one folder per page.
- Never edited by hand: `rust/web/src/lib/schema/*.gen.ts` (from `rust/core/config/settings.toml`). The website uses `rust/web/src/styles/tokens.css` and the console's font too.
- Device and game editors share [virtual display options](../rust/web/src/lib/virtual-display.ts) and the [inherit, on or off selector](../rust/web/src/components/TristateField.svelte). `DeviceStreamPreset.test.mjs` checks which device overrides survive an edit.
- Settings open on `rust/web/src/components/settings/Essentials.svelte`. Search is in `search.ts` beside it. `rust/web/src/lib/settings-schema.ts` groups automatic controls. Test grouping and explicit overrides with `SettingsTiers.test.mjs` and `Settings.browser.cjs`.
- Texts are English in the code; [translations and their check](../rust/web/i18n/README.md).
- `rust/web/scripts/screenshots.cjs` draws every page and state against fixtures.

## Checklists

Each names every home of one kind of change. `python tools/code_map.py with <file>` shows what recent changes of that kind touched.

- **A setting**, of the host or of Nightjar: [add-setting](../.agents/skills/add-setting/SKILL.md)
- **A control message**: [add-control-message](../.agents/skills/add-control-message/SKILL.md)
- **A native API endpoint**: [add-native-endpoint](../.agents/skills/add-native-endpoint/SKILL.md)

### A capability a client can see

The host says what it offers in three places: serverinfo fields ([`serverinfo_fields`](../rust/core/media-policy/src/extensions.rs)), DESCRIBE lines and the native API's capabilities (`client/protocol/native-api/src/capabilities.rs`). Nightjar reads them into [`Feature`, `HostCapabilities`](../client/protocol/policy/src/http/capabilities.rs) and gates on that, never on a host's name. `client/protocol/client/tests/capabilities_contract.rs` checks the reading against recorded serverinfo replies.

### A console page or API route

1. The route and its methods in [`token_catalog`](../rust/host/web/src/web.rs) when an API token may call it, then the arm in [`api`](../rust/host/web/src/web.rs). [`guard`](../rust/host/web/src/web.rs) does sign-in, CSRF and token scope for every route.
2. The handler in `rust/host/web/src/web/`, with tests beside it. `docs/api.md` lists the route.
3. A typed call in `rust/web/src/lib/api.ts` (an area with several routes binds its own module, such as `rust/web/src/lib/api/dvr.ts` for Stream DVR's Clips page), a component under `rust/web/src/components/`, a page in `rust/web/src/pages/` routed from `rust/web/src/App.svelte`.
4. A `*.test.mjs` beside `rust/web/package.json`; a reply in `rust/web/scripts/screenshots.cjs` when a screenshot shows the page.

## The narrowest test

| Change | Test |
| --- | --- |
| Linux backend | `python3 tools/dev.py cargo -- test --locked -p rubylight-linux-io limiter::` for frame caps. Substitute the affected crate and module. Run `tests/linux/e2e.py` and `tests/linux/clients.py` only with private profiles and a separate display and audio session. |
| A decision in core | The module's own tests: `python tools/dev.py cargo -- test -p butterpollo-<crate> --locked <module>` (`crypto`, `config`, `media-policy`, `input-policy`, `session`). No GPU, any OS. |
| Launch, resume, reconnect, control messages, roaming, session end | `tests/host/tests/reconnect_tests.rs` and the files under `tests/host/tests/reconnect_tests/`: the real HTTP, RTSP, ENet and session workers on loopback with a fake capture, encoder and input. Start here for a session bug: it needs no GPU, driver or service. |
| Anything Nightjar and the host must agree on | `tests/interop/` (`python tools/dev.py cargo -- test -p rubylight-interop --locked`) runs Nightjar's engine against this host in one process. |
| Moonlight HTTP replies | `tests/host/tests/nvhttp_parity/parity_tests.rs`, `tests/host/tests/nvhttp_parity/native_tests/` |
| Bytes from the network | The property tests in `rust/core/session/src/fuzz.rs` and `client/protocol/core/src/fuzz.rs`: no input panics, and what decodes encodes back. `PROPTEST_CASES` raises the count. |
| Capture, conversion, encoders, displays, input devices | Tests marked `#[ignore]` in `rust/windows/{abi,graphics,display,io}/src/`, each with the reason it needs hardware; the [developer guide](../rust/README.md#running-the-native-checks) has the command. They read `BUTTERPOLLO_TEST_*` variables for decoders and report files. |
| Console | `node --test "*.test.mjs"` in `rust/web/` renders components on the server through `rust/web/test-server.mjs`, without a browser. The `*.browser.cjs` files need Playwright. |
| A packaged host | `rust/tests/interop.py`, `rust/tests/web_api.py` and their neighbours start an isolated host. `rust/release/e2e.py` streams one end to end. `rust/tests/crash_restore_soak.py` connects and disconnects a virtual display (or kills the host mid-stream) and checks every monitor's Windows scale comes back. Exit code 3 is an AMD encoder hang. Stop immediately and do not retry. |
| Reconnect and recovery | [Isolated case runner](../rust/release/soak.py), [receiver and resource checks](../rust/release/soak_result.py), [Windows counters](../rust/release/soak_sample.ps1), [motion and stereo measurements](../rust/tests/moonlight_client.c). In `rust/release` run `python -m unittest discover -p 'test_soak*.py'` before the [hardware run](../rust/release/README.md#reconnect-and-recovery). |
| Child playback timing and disconnect | [Diagnostic interval](../rust/probes/src/workstation/endpoints/interval.rs), [original output watch](../rust/windows/io/src/audio_route/workstation/properties.rs), [console mute and volume](../rust/probes/src/workstation/endpoints/volume.rs), [child playback pin](../rust/windows/io/src/audio_route/workstation/child.rs) and [assessment cases](../rust/probes/src/workstation/assess/interval_tests.rs). Run the `workstation_probe` tests matching `assess::interval_tests` before using the [Windows diagnostics](designs/32-workstation-mode.md#audio-and-input-checks). |
| A real device or a second machine | A case in `tools/hw/catalog.yaml`, run by `tools/hw/run.py` (`tools\hw\run.ps1 -Batch <device>`). `tools/hw/laptop-host.ps1` makes the laptop the host and Nightjar on this PC the client; its laptop side is `tools/hw/laptop-host/start.ps1` (over ssh: locks, refusals, the Interactive task) and `tools/hw/laptop-host/host.ps1` (the test host and `motion_probe` in the console session). |

`python3 tools/dev.py check --local` picks the checks for the changed paths (`plan()` in `tools/dev.py`; `--dry-run` prints them), `tools\dev.ps1 check` runs the full set on Windows. A Markdown change alone selects the website's check: the site shows the guides and links to the rest. Locks, target slots, GitHub CI and the laptop: [build guide](building.md#tiered-workflow).

## Evidence

| Evidence | Where |
| --- | --- |
| Host log | `logs\butterpollo.log` in the profile, 32 MiB a file with four older ones kept (`rust/core/session/src/logfile.rs`). `RUST_LOG` overrides the saved level (`rust/host/stream/src/logging.rs`). |
| Known failures in words | [`RULES`](../rust/core/session/src/log_analysis.rs) maps warnings and errors to the explanations the console shows. Read it to learn what a log line means; add a rule when a new failure has a known cause. A native API error's `title` and `next_step` come from the same rules or from the codes' words in [`for_code`](../rust/core/session/src/error_catalog.rs). |
| NVIDIA 3D load on an idle desktop | `rust/core/media-policy/src/after_picture.rs`, `rust/host/stream/src/stall_watch/gpu/pictures.rs`. Test with `after_picture` and `stall_watch::gpu`. |
| A stalled stream thread | `rust/host/stream/src/stall_watch.rs` logs where it is. |
| A graphics card that answers nothing | `rust/host/stream/src/stall_watch/gpu.rs` asks it, says since when it is silent and asks once more on a new device before a start is refused (`Cards::answers_nothing`), `rust/core/media-policy/src/stall_watch.rs` has the limits. The stream waits with its encoder in `rust/host/stream/src/stream/video.rs` (`EncoderRecovery::waits_for_card`), a new start is refused in `rust/host/stream/src/nvhttp/launch_steps.rs` (`card_answers`). Tests: `rust/host/stream/src/stream/encoder_tests/hung_card.rs`, `tests/host/tests/reconnect_tests/hung_card_tests.rs`. |
| Console warnings | `rust/host/stream/src/host_warnings.rs`, kept in `host-warnings.json` until dismissed |
| Gamepad driver that is gone or broken | Home, tray and log: `rust/host/stream/src/gamepad_driver.rs`, from what `rust/windows/io/src/input/gamepad_backend.rs` (`gamepad_driver`) asks Windows. The button: `rust/web/src/lib/host-fixes.svelte.ts`, `rust/host/web/src/web/gamepad_driver.rs`, then `--repair-drivers --driver gamepad --now --quiet` in `rust/setup/src/main.rs`. Tests: `cargo nextest run -p butterpollo-stream -E 'test(gamepad_driver)'`. |
| AI troubleshooting ([guide](ai-troubleshooting.md)) | Named `assist` in the code. Consent and proposals, shared with Nightjar: `client/protocol/native-api/src/mcp_ipc/assist.rs`; the host's answers: `rust/core/session/src/assist.rs`, where `assist/privacy.rs` keeps out every person, device, game and address and `assist/keys.rs` lists the settings it may suggest and `rust/core/session/build.rs` reads their details from the catalogue; the tools: `rust/mcp/src/troubleshoot.rs`. Tests: `cargo nextest run -p rubylight-native-api -p butterpollo-session -p rubylight-mcp -E 'test(assist) + binary(troubleshoot)'`. |
| Graphics card check (**Help**) | `graphics_check` in every layer, starting with `rust/core/media-policy/src/graphics_check.rs`. Each try runs in a child process (`codec_probe.rs`), never in the host. Tests: `cargo nextest run -p butterpollo-media-policy -p butterpollo-win-graphics -p butterpollo-stream -p butterpollo-web -E 'test(graphics_check)'`. |
| A driver crash while an encoder starts | `rust/core/media-policy/src/encoder_start.rs` decides, `rust/host/stream/src/state/encoder_starts.rs` keeps the note and warns, `rust/windows/io/src/crash/fault.rs` names the module at fault and its callers from the dump. Tests: `cargo nextest run -p butterpollo-media-policy -p butterpollo-win-io -p butterpollo-stream -E 'test(encoder_start) + test(fault) + test(stream_focus)'`. |
| Where an earlier run crashed | One line in the host log at the next start, once for each dump: `rust/windows/io/src/crash/earlier.rs`, from what `rust/windows/io/src/crash/fault.rs` reads out of the dump. Home's line: `crashed` in `rust/host/stream/src/host_warnings.rs`. Tests: `cargo nextest run -p butterpollo-win-io -p butterpollo-stream -E 'test(crash)'`. |
| Support bundle | `rust/host/stream/src/maintenance/support_bundle.rs` writes it with the logs redacted by `rust/core/session/src/log_redact.rs`; the crash memory dump only on request (`include_dump`). |
| Per-frame timings | `BUTTERPOLLO_TIMING_RECORD` writes the [timing record](timing-record.md). `rust/release/timing_report.py` reports stages and [traces individual hitches](timing-record.md#trace-an-individual-hitch) with `--gaps-ms`. Tests in `rust/release/test_timing_report.py`. |
| Which stage lost the stream's time | The console's **Stream details & performance**, the end-of-stream `stream stutter report` line, and `rust/core/media-policy/src/stutter_report.rs` over the stage samples `rust/core/media-policy/src/performance.rs` keeps. Its last 30 seconds (`Stats::stutter_recent` in `rust/core/session/src/session/stats.rs`) feed the console's live stage and Nightjar's Stream Doctor: `GET /stream/doctor` and its bitrate step-down in `rust/host/web/src/native_api/doctor.rs` over `rust/core/session/src/native/doctor.rs`. A full graphics card, told apart from a slow encoder: `rust/core/media-policy/src/drawing_wait.rs`, timed by `rust/windows/graphics/src/capture/idd_push/copy_times.rs`. |
| A stream run | `rust/release/e2e.py` leaves `result.json`, `frames.csv` and the host's record in the run's folder. |
| Faults on purpose | `rust/host/stream/src/soak_fault.rs` (debug hosts only) and the send switches `BUTTERPOLLO_TEST_SEND_LOSS`, `BUTTERPOLLO_TEST_SEND_JITTER` and `BUTTERPOLLO_TEST_SEND_OUTAGE` |

## What has gone wrong before

The fix history repeats a few shapes. Check a change against them before calling it done.

- **State across a reconnect.** A resume, a second device, a roam or a host restart meets state the first launch set: HDR mode, display layout, overrides, audio route. Add the case to the reconnect matrix.
- **Which setting wins.** A value can come from the host, a preset, the device, the app, or the app for one device. Read it through `rust/host/stream/src/stream/config.rs`, never from the raw configuration.
- **Restore.** Whatever a stream changes on the PC (displays, Radeon settings, the frame limiter, audio routes, game files) is journaled before the change and restored on every end, a crash included. The driver's frame limit in RTSS's place is decided in `framegen/driver_cap.rs`, wanted by `limiter/driver.rs` and held by `radeon_session/frame_limit.rs`. A new change needs both halves and a session-end test.
- **Work on the wrong thread.** A blocking call on the control loop, the packet sender or the audio thread shows as stutter far from its cause. Slow work gets its own worker, as `rust/host/stream/src/stream/qos.rs` and `rust/host/stream/src/stream/game_audio.rs` have.
- **One of two homes.** A setting missing from the console schema, a message the host offers and Nightjar never asks for, a text in one language. `with` shows the homes; the checklists above name them.
- **Offered by what one PC can do.** What the host offers follows the encoder's probe and the codec level, not the machine a change was written on.
