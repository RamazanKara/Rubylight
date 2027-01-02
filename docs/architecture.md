# How Rubylight works

[Rubylight docs](README.md) › [For developers](README.md#for-developers) · [Configuration](configuration.md) · [Performance](performance.md) · [Developer guide](../rust/README.md)

Rubylight streams a display or game window from Windows or [Linux](linux.md) to Moonlight, Nightjar and browsers. On Windows with Radeon and NVIDIA, captured pixels stay on the GPU, are prepared on D3D12 compute queues and go straight to the card's own encoder, AMF or NVENC. The host bounds outstanding work, so a busy encoder or network cannot turn into a growing queue of old pictures.

Rubylight uses AMD AMF, [NVIDIA NVENC](nvenc.md), Intel Quick Sync or PyroWave. Hardware codec availability depends on the selected adapter and driver. Physical displays, WGC, Desktop Duplication and the D3D11 fallback remain supported.

This document follows a frame from capture to delivery, then covers the process boundaries, colour paths and recovery that keep a stream running. [Performance](performance.md) separates measured host processing from the complete render-to-client path.

## Components

Both hosts, the Moonlight protocol implementation, native helpers, the Windows service and installer are written in Rust. The released executables do not link the earlier C++ host. The browser console is a Svelte application. Codec libraries, GPU SDKs and third-party Windows drivers are external components.

| Component | Responsibility |
| --- | --- |
| [Core](../rust/core) | Pairing, encryption, RTSP/SDP, error correction, input parsing, permissions, configuration and durable state, and the encoder, pacing and display policies the host applies. Builds and is tested on any OS. |
| [Windows integration](../rust/windows) | Capture, colour conversion, native encoders, audio, input, displays, frame limiting and Windows service integration. |
| [Linux integration](../rust/linux) | Display and window selection, Wayland and X11 capture, PipeWire, Vulkan, VA-API and NVENC, input, launch and per-user desktop services. |
| [Host](../rust/host) | HTTP/TLS, Moonlight endpoints, the console API, control and media transport, scheduling and session lifecycle. |
| [Service](../rust/service) | The Windows service: starts and supervises the host in the console session. A workspace of its own with its own version, so its executable stays the same file across releases while that version is unchanged. |
| [Setup](../rust/setup) | Installation, upgrades and package recovery. |
| [Display driver](../rust/drivers/rubylight-vdisplay) | Rubylight's IddCx virtual-display driver. A workspace of its own, built with the MSVC toolchain and the Windows Driver Kit; [its ring protocol](../rust/drivers/rubylight-vdisplay-proto) is shared with the host. |
| [Virtual gamepad driver](../rust/drivers/rubylight-vgamepad) | Rubylight's UMDF2 VHF virtual gamepad driver. A workspace of its own, built with the MSVC toolchain and the Windows Driver Kit; [its protocol and profiles](../rust/drivers/rubylight-vgamepad-proto) are shared with the host. The same package holds the XInput pad that works without focus: one software device per pad, which the host creates. |
| [NGX adapter](../rust/truehdr-runtime) | Part of the NVIDIA component, an unsigned archive the console downloads at the user's request: an MSVC DLL that calls NVIDIA's NGX for RTX HDR and RTX Video enhancement, which the host loads at run time from the component's folder after checking every file there. A workspace of its own ([NVENC](nvenc.md#rtx-hdr-and-rtx-video-enhancement)). |
| [Wire codecs](../client/protocol/wire) | Pure-Rust wire codecs and control crypto (`crypto`, `packet`, `haptics`, `controller_audio`, `fec_status`, `mic`, `input`, `rtsp`) shared between host and Nightjar. |
| [Native API types](../client/protocol/native-api) | The wire types of the [native API](native-api.md), versioned on their own and shared with Nightjar. |
| [Web console](../rust/web) | Devices, games, settings, stream statistics, logs and maintenance. |
| [Vulkan layer](../rust/vulkan-layer) | Native HDR integration for Vulkan games. |
| [Probes](../rust/probes) | The diagnostic probes the package ships: encoder throughput, error correction and video packetization. |

The earlier C++ host was removed after 2.0.0-rc.23; [that tag](https://github.com/RamazanKara/Rubylight/tree/2.0.0-rc.23) keeps its sources. The [Rust build](building.md) uses the workspace at the repository root; the service and the display and virtual gamepad drivers build as workspaces of their own, and Nightjar's protocol crate comes from `client/protocol` by path.

## macOS host

`rust/mac/` is the third platform implementation behind the same interfaces: ScreenCaptureKit
captures, VideoToolbox encodes and CoreGraphics events carry the input. What [a Mac can't do
yet](macos.md) reports that it isn't available.

Browser sessions use the shared WebRTC server with the Mac's probed video modes and stereo Opus.
Instant replay uses frames from the running encoder. A reconnect without a mode reuses the device's
retained virtual display geometry. The crash handler reads bounded image metadata collected when
libraries load, so it needs no live loader queries during a fault.

The host runs as the signed-in user. The menu app owns AppKit, the per-user lock, and an optional
per-user LaunchAgent. It supervises the Rust host over a private socket and reloads itself on
restart. Only a local setup button requests capture or control. A stream wakes the screen and
requires capture access. Keyboard and mouse access are optional. A command-line build can ask for
capture when a stream starts.

The shared updater checks GitHub origin, size and digest. The installed Mac app checks the staged
bundle signature and exact certificate, then swaps directories on one volume with RENAME_SWAP.
[Signing and handoff](../packaging/macos/README.md) explains the separate test identity and the
old key's authorization of a later Developer ID team.

Virtual displays use CoreGraphics' private `CGVirtualDisplay`, resolved when needed, so a macOS
without it streams the Mac's own screen. One thread owns them all. macOS removes one only while the
screen output is awake. The owner holds a sleep assertion for at most ten seconds while
waiting to start removal and reacquires it on wake. It waits up to 1.5 seconds after release
for the display to disappear. From 3840 pixels in
width a virtual display is at double density, because macOS halves it otherwise. It has HDR when its
own stream asks for it: a transfer function of 1 (PQ) in its mode, checked with the window server
afterwards. macOS can bring a
display it remembers back at an earlier size. A helper process (`--pick-display-mode`) then picks
the wanted one, for the reason below.

After an unshared stream ends, the owner can keep its virtual display connected for 250 ms
without a sleep assertion or a lease that other streams can join. An immediate relaunch by the
same device can reuse it after checking the display identity and mode. A different device, a
lock, a user switch, sleep or host shutdown ends the wait. The main-display helper still exits
as soon as the stream ends.

The stream's display is the main one, where macOS shows the lock screen and new windows. A process
that changes the arrangement never again sees displays come and go, so a helper process
(`--hold-main-display`) does it, and macOS undoes it when the helper ends with the stream or the
host. When it can't, the stream goes on without.

With the exclusive layout the helper also makes the other displays mirror the stream's, with a black
gamma table. One desktop is left, and nobody in the room sees it. Switching a display off takes a
private call that macOS does not undo when the process dies. macOS drops the mirroring and the gamma
table together when a display leaves or the screens sleep, and a display that arrives starts as its
own screen, or mirrors already. The host looks four times a second. A new mirror gets a helper
that only keeps it black, leaving the layout alone. A monitor that returns with its own desktop
stays on if it undoes three successful repairs in ten minutes. The stream card warns the player.
The count follows the monitor’s device identity across CoreGraphics ID changes. Startup, refusals
and changes during wake or host mode settling do not count. Login does not reset the count. The helper
checks for a lost black gamma table 50 times a second and restores it after colour profile changes.

After capture opens, a single outstanding background read checks the mode every half second.
Capture polls for the result, even on a still desktop. Control also polls for new input bounds,
keeping desktop events in order for up to 100 ms after the first absolute move needs new bounds. The sound
reader takes samples from its own ScreenCaptureKit queue.

Only a stream that somebody watches may keep the others black. A paused one gives them back after the
restore delay (`display_session/pause.rs`), however long it keeps its own display, unless the user
chose to keep monitors off while paused. Only a stream's start or return takes them, and only when no
other stream's display is the main one.

macOS also remembers the mirroring for a set of displays when one arrives meanwhile, and would bring
it back with that set. So at the stream's end, and before a virtual display is used in another layout,
a short helper (`--part-from-display`) ends what is left of it for good. It first looks again which
displays still mirror the stream's. The main display from before the stream is the main one again, and
mirroring the user set up between real displays stays. Streams that share a display share its layout:
an exclusive one that joins, or returns to, one with the other displays on leaves them on.

ScreenCaptureKit uses a serial output and keeps the newest complete IOSurface. On Apple
silicon from macOS 15, HDR sessions on physical displays request canonical HDR with
10-bit 4:4:4 samples, BT.2020 and PQ. The capture session owns this setting. Virtual
displays stay SDR. For matching 8-bit BT.709 video-range 4:2:0 streams, the capture key
includes native picture size. ScreenCaptureKit can supply 420v directly. All viewers
of one capture may borrow up to three surfaces in total. Further submissions and
menus use private copies. If native capture fails, the worker stays on BGRA across
reopens. It checks the current viewer sizes when the display mode is checked.
Other SDR formats and scaling use BGRA capture and VideoToolbox conversion.
At native size, HDR 4:2:0 uses Metal to average six samples in linear light around the left
column. VideoToolbox supplies the luma range conversion and handles the whole picture while
the shader compiles or if Metal is unavailable.
HEVC keyframes carry static mastering data. An encoder must return a picture before the
host publishes its profile. AV1 needs a complete sequence header in the bitstream.

The bounded rate controller processes one picture at a time. High pixel rates, low bitrates above
60 Hz and advanced HEVC profiles use two pictures in flight. HEVC at 4K and up to 60 fps uses the
bounded one in the media engine's faster mode, if macOS has it. The host asks VideoToolbox for a
one-second HEVC rate limit after a pause. A driver may still overshoot when motion resumes. Above
60 fps the two-picture controller therefore gets no time for a rest (`session.rs`, `Rhythm`), so
it saves up no bits for the first pictures that move. Up to 60 fps it gets a keyframe's bitrate
while pictures stay small, and until the pace has caught up (`worker.rs`, `Hold`). It is told to
expect far more pictures than the stream has, because macOS slows the media engine down after
three seconds' worth of them (`plan.rs`, `KEEPS_FAST`).

The Mac advertises repair when the probe and launch mode allow bounded 8-bit HEVC. The client
picks its codec later, so the encoder checks the actual session too. Only a confirmed picture
before the gap can anchor a repair. The host checks the HEVC slice references against the
client's history before marking a repair. A first loss, a single reference, an old confirmation
or an unsupported session still calls for a keyframe. High-rate
H.264 can omit the decoder buffer limits even with reordering disabled. For its single-reference
SPS the host signals zero reorder delay and one buffered picture.

The browser throughput estimate uses short 1440p encodes while idle and caches the result by
chip and macOS build.

One host uses a profile at a time (`host.lock`). Switching to another user of the Mac ends the
streams, removes their controllers and stops their input; a locked screen does not.

A virtual stream can cover the other screens with black AppKit panels. The helper owns every
window. A click dismisses them and EOF on the parent pipe exits even if AppKit stops responding.
The host counts all physical displays, including captured and mirrored screens, but covers only
active, independent screens outside the stream. A screen the exclusive layout turned black counts
as covered. A click dismisses the curtain. A monitor change
or helper exit resets coverage and triggers a retry. The curtain leaves display preferences alone.

The shared clipboard protocol enforces the paired device permissions and transfer limits.
Before reading a pasteboard payload the Mac checks every item for private markers and checks
the change count again before returning. Local file URLs go through the shared transfer path.
Power uses IOKit for sleep and loginwindow Apple events for restart and shutdown, with permission
checked without prompting. Network wake status is read only.

ScreenCaptureKit takes stereo sound from the system or one verified running application before
the output's volume and mute, under the permission the picture has already, and delivers 20 ms at a
time. The host therefore keeps the Mac quiet by muting its default output. A screen or TV has no
mute, so the Mac's own speakers, muted, become the default for the stream. `audio-recovery.json`
records both before they happen. A login-wide lease excludes other profiles during mute and
recovery. A second host process watches the control socket and restores sound on unexpected EOF.
An unreadable journal blocks new changes. The next start retries a failed restore. A paused game
gets its sound back too. Game capture selects exactly one process from the launch tree and
rechecks its identity before delivering audio. A missing process gives silence.

[ScreenCaptureKit accepts one or two channels](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/channelcount).
A 5.1 or 7.1 client therefore cannot receive discrete surround from this source. Core Audio
[process taps](https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps)
can select a device stream through a private aggregate device. Before offering surround, check
the actual tap format and channel layout on a multichannel output. A stereo mixdown loses those
channels. A tap also needs `NSAudioCaptureUsageDescription` and separate system audio consent.
Measure callback spacing and client decode delay with the same source before changing capture.
A shorter device buffer alone cannot establish that the client hears sound sooner.

A client microphone would need a virtual input visible to other applications. An
[AudioServerPlugIn](https://developer.apple.com/documentation/coreaudio/creating-an-audio-server-driver-plug-in)
is a system-wide HAL driver in `/Library/Audio/Plug-Ins/HAL`. Installing and removing it requires
an administrator. The audio service must release the driver, potentially interrupting other
sessions or requiring a reboot. A distributable driver needs a trusted signing and
[notarization path](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution).
An ad hoc development build does not establish that it loads and uninstalls cleanly on a stock
Mac. The host ships no driver. A future alternative is to route decoded audio to the output of an
existing user-installed loopback device, with explicit selection and silence on disconnect.
A process tap records playback and an aggregate device groups existing streams. Neither alone
publishes remote microphone samples as an input to arbitrary apps.

Every controller of a client is a USB DualSense: the shared USB/IP DualSense without its audio
interfaces, asking for 100 mA, because macOS never configures a virtual port's 500 mA device and
makes a controller's microphone the default input. Buttons, sticks, triggers, gyro, touchpad,
rumble, light and trigger effects pass; sound through the controller does not. macOS has no USB/IP
client, so the separately installed app MacUSBIP attaches each export. Rubylight never ships or
installs it: it looks beside the host, in `~/Applications` and in `/Applications`, checks the
bundle identifier and the Developer ID team of the signature, and runs one helper process per
controller. Without it a stream has keyboard and mouse and says what to install. The device exists
exactly as long as its helper. A supervisor terminates and reaps each helper when the host pipe closes, so
a crashed host takes its controllers with it, and a record per helper lets the next start end one
that outlived both, never another host's. The export accepts only the connection the kernel says
that helper's process holds. Attaching and removing run off the controllers' thread, and a pad
macOS dropped (a killed helper, a sleep) is attached again. A controller's input counts as the
person's activity, so attaching one wakes the screen, as the stream does.

## Linux frame and session ownership

The host, stream loop and console API are shared. Cargo selects the platform implementation of
the graphics, display and I/O interfaces. A single user service normally starts in the graphical session.
An optional systemd user target starts that service before login, restricted to private
Gamescope streams and compositor input. Once the user's local desktop is ready and the
host is idle, systemd restarts it with the desktop's environment.
Losing the active login session ends its streams and revokes kernel input devices.

Both platforms use [media policy](../rust/core/media-policy/src) for negotiation, pacing,
loss recovery, FEC, overlay geometry and the lifetime of devices prepared before capture.
Each encoder returns an [encoded frame or slice](../rust/core/media-policy/src/encoded.rs).
Its packetizer view includes any PyroWave framing. Dropping the last owner returns large
buffers to the same pool on both platforms. The last stream drains the pool after teardown.
[Capture types](../rust/core/media-policy/src/capture_policy/picture.rs),
[Frame Warp layout](../rust/core/media-policy/src/frame_warp/compute.rs) and
[PyroWave repeats](../rust/core/media-policy/src/pyrowave/repeat.rs) are shared.
The [helper interface](../rust/core/media-policy/src/user_helper.rs) separates
codec and driver checks from native process launches and IPC.
The [HDR reference](../rust/core/media-policy/src/hdr/color.rs) defines the display peak,
HLG and SDR tone mapping used to check the platform shaders.

The [controller worker](../rust/core/session/src/gamepad_thread.rs) owns queuing, attachment
and recovery. Each platform supplies the driver and wake signal. The [USB/IP attachment](../rust/core/input-policy/src/usbip/attached.rs)
holds a numbered slot until the driver releases the device.

The Linux desktop backend resolves an output or a particular application window. Direct Wayland
capture uses image copy or screencopy. PipeWire carries frames from Mutter, KWin, a portal or
the host's Gamescope process. X11 capture uses local shared memory and damage events. A window
stream checks ownership and uses a compositor token or redirected pixmap. Waiting for the window
produces a blank picture. Only an explicit desktop action changes the source to a monitor.

Gamescope holds the selected game, display, input channel and audio routes for the launch.
Reconnects, moves and approved guests reuse the same reservation held by the running process.
Guests can capture its audio without changing the owner’s speaker route. Losing that reservation
ends capture. The private compositor runs as the same user and supplies no account boundary.

When capture and encoder agree on the device, format, modifier and synchronization, DMA-BUF
keeps the image on the GPU. Otherwise the capture backend can supply a memory buffer.
The first reader of a PipeWire buffer waits on its drawing fence. The encoder includes
that wait in submission latency. Cursor updates share the acquire result even when
the original frame was replaced in the queue. An unread buffer returns without signalling
a release. The selected encoder still applies. A hardware failure never selects software
automatically. Work sessions, described below, open with software and say so.

On AMD, the host checks DMA-BUF import through conversion and the VA surface wait.
It asks VA-API for the requested encode profile, entry point and size limits without
opening a codec. Packed ANNOUNCE checks the full coded size on the selected
card before PLAY. AMD queries run outside the shared probe lock. Each card
opens its own Vulkan device independently. A busy encoder gets four checks
with increasing delays while idle, then waits for a new launch or retry.
A crashed or hung child pauses that card once it has received its task.
Cancellation allows two seconds for cleanup. The parent keeps its lease
until the child exits. A stream waits up to two seconds for a check or closing
worker on its render node. Active streams can still share it.
A clean first-picture failure can move that capture to shared memory on the
same encoder. Only a confirmed buffer incompatibility affects later captures.
Each affected stream shows a notice.

The Linux host maps one small file per AMD render node and profile in the login’s
runtime directory, with the profile as a fallback. The encoder records an outstanding
picture after its drawing fence. The waiting thread updates a heartbeat. Within the
same boot a lost context or a picture pending for at least one second at the last
heartbeat pauses checks on that card. Another host holding the file also blocks it.
Missing storage disables the note. A live AMD stall requires two seconds of polling
without a gap over half a second. **Try again** releases the pause once the workers
have closed. A native driver I/O failure blocks the affected render node until
Rubylight restarts. On Linux, logind sleep notifications retire the old device
handles and interrupt running codec checks. An AMD helper that crashes or an
old encoder still open two seconds after wake pauses its card. A lost wake
notice expires after 60 seconds of awake time. A video session retains the
shared Vulkan device through encoder rebuilds. Intel and NVIDIA release it
about 30 seconds after the last stream or check. AMD keeps the device open
between streams to preserve its driver startup and shutdown order.
Home and the launch check use the selected card. If the
pause stopped startup checks, a card change resumes them when the host is idle.

[The shared UDP transport](../rust/transport/src) owns batching, per-frame retry limits and
reply address selection. Only socket operations, control messages and timers are platform
specific. Linux uses native UDP segmentation for regular batches and `sendmmsg` for uneven
packets, advancing only by the number accepted before the next pacing deadline.

### Linux Work sessions

[Session policy](../rust/core/session/src/workstation) owns grants, attachments, application
pinning, transfer limits, presentation pacing and the private supervisor RPC. The
[host](../rust/host/stream/src/workstation) runs one coordinator for either platform.
Only the local launcher, handles and worker routes depend on the operating system.

The [Linux launcher](../rust/linux/io/src/workstation/supervisor) starts Bubblewrap under
the active account. The owner and worker prove their identity with kernel credentials,
process handles and the private namespaces. The owner holds the X server and Openbox. A profile
lock lasts until the sandbox exits. The host passes a verified directory descriptor for
Work Documents and a separate descriptor for each approved executable. The worker never
asks the host to open an executable by name.

A grant change interrupts the worker over a separate socket. Each service request also
carries the grant generation that sent it. Old video, input, microphone and clipboard
work stops at this boundary. XDamage wakes a quiet feed and the private PipeWire graph
runs only when requested. A resize checks the live windows, retires the old input route
and changes the single output of the private X server. Recovery checks the sandbox lock before forgetting
the private panel. It cannot change a monitor on the local desktop.

The sandbox holds [one graphics card](../rust/linux/io/src/workstation/supervisor/card.rs): its
render node, read-only facts from `/sys` without its monitors and, with NVIDIA's driver, that
card's own nodes but not `nvidia-modeset`. A
rehearsal in a sandbox without any of Work's files decides before each start whether the card
draws and encodes, only encodes, or stays out. The X server is Xwayland in a window of
[a compositor of our own](../rust/linux/io/src/workstation/supervisor/screen.rs) that shows nothing
and only names the card, paces the pictures and gives buffers back. The worker has the X server
copy its screen or a window into memory the encoder reads on the same card. Without the card the
X server is Xvfb, and pictures go through XShm. A driver that fails in the rehearsal can't keep Work
from opening. At the real start Xwayland has five seconds before Xvfb takes its place, and a window
whose encoder or pictures the card gives up on goes on with the processor. The worker reports that
on a channel of its own. An X server that dies ends the desktop, and one that gives no answer for
eight seconds is ended. The owner tells the host at the end, and the processor draws the next ones
until the host restarts. Retry cleanup in the console ends what is left of a lost desktop. Each
reason is a warning in the console for as long as Work is open.

## The Radeon frame path

For standard H.264, HEVC and AV1 streams on supported AMD GPUs:

| Stage | What happens | Source |
| --- | --- | --- |
| **Capture** | On a virtual display Rubylight created, its display driver pushes each composed frame into textures shared with the host. Elsewhere Windows Graphics Capture (WGC) supplies a display texture; Desktop Duplication (DDX) is an explicit choice and fallback. | [Capture backends](../rust/windows/graphics/src/capture.rs), [frame push](../rust/windows/graphics/src/capture/idd_push.rs) |
| **Take ownership** | A GPU copy moves the captured image into a texture the host owns. The capture frame stays alive until the copy finishes. Consumers share the latest published frame. | [Frame publication](../rust/host/stream/src/stream/capture.rs), [compute handoff](../rust/windows/graphics/src/compute/handoff.rs) |
| **Prepare** | D3D12 compute converts RGB into the encoder's YUV format, including resizing and HDR conversion where required. | [Colour conversion](../rust/windows/graphics/src/compute.rs) |
| **Encode** | Native AMD AMF consumes the D3D12 surface and produces an H.264, HEVC or AV1 bitstream. | [AMF GPU integration](../rust/windows/graphics/src/amf/gpu.rs) |
| **Deliver** | The host packetizes encoded bytes, adds forward error correction and applies negotiated encryption, then sends them to Moonlight. | [Video sender](../rust/host/stream/src/video_send.rs), [packet formats](../rust/core/media-policy/src/packet.rs) |

The raw picture stays in GPU textures through preparation and encoding; compressed output returns to the CPU for transport. Moonlight receives, decodes and presents it on the client. Those client stages and network transit are separate from [host-processing time](performance.md#what-the-numbers-mean).

On NVIDIA the same path ends in NVENC: its session opens on the compute conversion's D3D12 device and waits for the conversion's fence on the GPU (NVIDIA driver 522.25 or newer); without that it converts on the D3D11 graphics queue. [NVENC](nvenc.md) lists how each AMF behaviour carries over.

Threaded delivery has separate packetizer and paced sender workers. The packetizer measures Moonlight’s host latency from the picture’s capture timestamp to packetization, before constructing FEC and encrypted packets. It hands prepared frames to the sender. Conventional codecs keep frame order and use the combined encoder/sender admission limit; a keyframe can discard queued older frames while preserving frame numbers and encryption counters. PyroWave keeps the newest waiting intra frame at each handoff. Prepared-packet queue time has its own conventional timing stage and remains part of present-to-sent latency.

A large frame starts leaving before all of it is ready. For 4K-size H.264 and HEVC pictures the encoder hands over each slice as it finishes (`video_slice_delivery`), and an idle sender takes each FEC block of an H.264, HEVC, AV1 or PyroWave frame as soon as it is built (`video_send_early_blocks`, [early blocks](../rust/host/stream/src/video_send/early.rs)).

PyroWave's optional extra detail protection observes the packetizer's arrival cadence, so a slow sender does not make a full-rate source look like a static source producing frames slowly.

Before claiming another picture, the [stream loop](../rust/host/stream/src/stream.rs) checks both the encoder and the conventional video sender. Native AMF learns its application backlog from completed pictures: a driver that drains each input can settle at one outstanding encode, while pre-analysis and drivers that retain inputs keep the depth they need. Startup permits four inputs without pre-analysis, or six with the configured one-frame lookahead; the eight-surface ownership cap and driver queue settings are separate. If the driver's pre-analysis requirements cannot be read, the host keeps a limit of two.

After AMF demonstrates depth one, timed admission permits conversion of a second input near predicted output. A bounded startup drain probe lets a busy source demonstrate that depth without starving a driver that needs two inputs. The combined encoder/sender allowance stays at least two, so sending a packet can overlap the next encode. Larger AMF startup or lookahead requirements expand that combined allowance. PyroWave keeps a two-picture budget; keyframes reserve additional sending capacity. Once work drains, the host takes the newest available picture. The [Radeon measurements and unresolved limits](../rust/PERFORMANCE_WORK.md#october-13-adaptive-amf-backlog-candidate) distinguish the saturated picture-age improvement from inconclusive normal-load tails.

Recovery frames have a separate admission rule on proven depth-one AMF pipelines with a dedicated sender. While an IDR is encoding, a bounded drain probe prevents an early following input from ageing behind it. During transmission, actual batch progress can admit one fresh input near the remaining paced-wire deadline, using the fastest observed preparation-plus-encode duration minus one query allowance. Unknown or deeper pipelines keep their required priming depth. Packet order, the combined queue bound, FEC, pacing and the host-processing metric boundary stay the same; socket stalls or drops restore the strict sender barrier.

The GPU fence ring is the only transport the host opens for direct driver push. It keeps the D3D11 display driver and all existing capture methods. The host creates D3D12-owned shared textures; per-slot atomic ownership and shared written/released fences protect them until every GPU reader completes. A driver without `CAP_FENCE_RING`, a graphics card without D3D12 compute or a failed setup makes the stream capture with WGC, with a console warning. The driver still takes a keyed-mutex ring from an older host; the `idd_push_fence_ring` setting that chose between the two is retired. A synchronization failure retires an unsafe compute queue and reopens capture on a fresh device. After two failures before the first frame, the display's captures use WGC. That survives capture reopen for the same display registration, driver process and render adapter; a real display recreation allows another attempt. CPU readback bounds producer-fence completion before submitting its staging copy, while GPU readers retain asynchronous ordering. This is separate from native D3D12 swap-chain support in IddCx 1.11. See the [driver transport contract](../rust/drivers/rubylight-vdisplay/README.md).

![Scheduling schematic comparing the reviewed Sunshine-derived D3D11 path with Rubylight's D3D12 compute path](media/compute-comparison.svg)

Both paths use GPU textures and native AMF; they differ in where frame preparation runs. On D3D12 compute, preparation can overlap the game's graphics work instead of joining the same graphics queue. The diagram illustrates scheduling only; [measured timings](performance.md) come from separate fixtures. The D3D11 baseline reviewed for it is Vibepollo 2.0's.

Compute and graphics still share GPU resources. Copy/conversion efficiency helps the host's part of the frame journey; game rendering and desktop composition also determine when a fresh picture exists. [The saturation investigation](../rust/performance/2026-10.md#saturation-diagnosis-and-queue-drain-rejection) records that distinction.

## Synchronization and ownership

A captured texture can arrive before its producer has finished writing it. Rubylight waits for producer readiness on the GPU, copies it into an owned texture and holds the captured frame until that copy is safe. Owning the copy lets capture move on while the encoder still uses the previous picture. Each converted output texture has its own fence, so AMF's completion signal cannot release a different frame early.

Texture pools and native encoder queues are bounded. Texture ownership and per-frame HDR metadata survive until native codec references release them. Capture textures that cannot be shared use the D3D11 fallback. The [compute implementation](../rust/windows/graphics/src/compute.rs) and [synchronization measurements](../rust/performance/2026-10.md#october-4-capture-copies-and-conversion-beside-a-game) contain the details.

The capture snapshot pool holds at most eight textures. If consumers own them all, capture preserves a pending native update until space returns instead of consuming and losing it. WGC retains the newest pending frame, and Desktop Duplication waits before acquiring another frame. A blocked WGC publication uses normal polling rather than repeatedly waking on an expired deadline. This preserves the final update of a desktop that becomes static without growing a queue.

## Frames from Rubylight's display driver

Rubylight's virtual displays come from its own IddCx driver ([`rubylight-vdisplay`](../rust/drivers/rubylight-vdisplay)). For each monitor the driver drains the swap chain Windows composes into, which keeps the monitor live. When a stream captures that monitor, the host creates four shared textures and a one-page header and hands them to the driver ([the ring protocol](../rust/drivers/rubylight-vdisplay-proto/src/ring.rs)). Shared fences guard the textures (the fence ring described above). Per frame the driver copies the surface into a texture the host is not reading, records its present time and publishes it; with every texture held it drops the frame rather than wait, because Windows waits on the driver for the next frame. The host takes only the newest publish, so neither side builds a queue. The compute conversion reads the texture in place and hands it back when it is done.

The ring belongs to the monitor, not to the swap chain: when Windows replaces the swap chain (a GPU or colour-mode change), the new one continues the ring's frame sequence. The driver keeps the newest picture no ring holds and starts a new ring with it, so a reconnect to a still desktop, which Windows stops presenting, has a picture at once. A process registers one ring per monitor and clears only its own. A ring that fails before its first picture is retried once, then that display's captures use WGC.

## WGC through the Windows service

The service starts a hidden capture worker as the signed-in user, giving WGC access to the user's Windows capture broker. Four shared GPU textures transfer frames to the host; a local pipe carries bounded metadata and checks the participating process identities. The worker belongs to the capture session and closes with it.

WGC startup failures select Desktop Duplication. The implementation also falls back for lock/UAC desktops and retries WGC on return to the normal desktop. While Windows is locked, the stream's display is set up, kept and restored from the lock screen's desktop, so you can stream the sign-in screen and unlock the PC remotely.

WGC requests an explicit zero minimum update interval where Windows supports it. A game at or below the stream's rate is encoded as its pictures arrive. A faster one is taken at even slots, placed where its pictures are freshest. [Capture settings](configuration.md) expose the diagnostic overrides.

## Native HDR and full-resolution colour

The native HDR path captures FP16 scRGB, resizes in linear light and converts to ten-bit BT.2020/PQ, or BT.2020/HLG graded for 1000 nits for a device that asks for HLG. Shader math preserves absolute ST.2084 luminance. Windows HDR detection distinguishes an active HDR output from wide-gamut SDR colour management. [Independent decoding and reference-pixel checks](performance.md#hdr-and-pyrowave-validation) verify the tested pixel path.

Capture and HDR metadata share a cached description of the selected display. The cache checks the DXGI factory at most once per second and resolves the same output from a fresh factory when Windows invalidates it. Matching uses the display's owning adapter and monitor identity, independently of the encoder's GPU. An SDR/HDR colour-space change uses capture recovery to reopen the frame pool; a luminance-only change updates metadata without a capture restart. A missing output is never replaced by another monitor's description.

HDR mastering and content-light metadata use each codec's bitstream units. Encoded metadata changes request a keyframe, retained until the encoder accepts input. AMF tracks accepted properties and retries transient metadata failures with bounded backoff. After initialization, an observed AMF output-range mismatch fails encoder creation; drivers with unavailable range properties retain the documented limited-range default.

**PyroWave provides full 10-bit HDR 4:4:4** through a separate encoder and shared D3D11/Vulkan path. D3D12 compute prepares its three planar textures; a shared fence orders conversion and Vulkan access, and the encoded bitstream returns to the CPU. If compute conversion is unavailable, PyroWave uses graphics-queue conversion. The [PyroWave integration](../rust/windows/graphics/src/pyrowave.rs) owns this handoff independently of AMF.

Full-resolution chroma gives each pixel its own colour samples. Use [Nightjar](https://github.com/RamazanKara/nightjar), the Android and desktop client with PyroWave support, or on a PC [Nonary's compatible Moonlight client](https://github.com/Nonary/moonlight-qt), over a fast local network; [client selection](getting-started.md#choose-your-stream-format) explains the options.

## Session, audio and input

Pairing, app discovery and launch requests enter through the [Moonlight HTTP endpoints](../rust/host/gamestream/src/nvhttp.rs), a frozen crate nothing shared may depend on (`tools/arch_check.py`), which only translate: [one launch](../rust/host/stream/src/launch.rs) serves every kind of device. After an authorized launch the [RTSP server](../rust/host/gamestream/src/rtsp_server.rs) passes the device's stream settings to [the negotiation](../rust/host/stream/src/launch/negotiate.rs); the [stream host](../rust/host/stream/src/stream.rs) then manages display preparation, capture, encoding and media workers. The browser console has a separate [administration API](api.md). Paired clients that want more than Moonlight offers use the [native API](native-api.md) on the same HTTPS port: library, session state, and, with the device's host control permission, session actions and the graphics driver's settings (Radeon or NVIDIA).

The host retries failed standard profiles after 5, 10 and 20 seconds while idle. If no standard codec works, retries continue at up to one minute apart. When only HEVC Main10 works, DESCRIBE carries `a=x-rl-hevc-main10:1` instead of the legacy HEVC offer. Nightjar also requires Main10 in ServerCodecModeSupport and in its decoder offer.

The host keeps an explicit session state (idle, preparing, launching, streaming, suspended, stopping) that records what the stock Moonlight flows already do. Disconnect, End session and Close game are transitions between those states. Radeon or NVIDIA driver settings a client writes are journaled on disk and restored when the session ends, so a crash cannot leave them changed. [Session actions](configuration.md#session-actions) and [Radeon settings](configuration.md#radeon-settings-with-restore) describe the behaviour.

Audio uses [WASAPI loopback capture and Opus encoding](../rust/windows/io/src/audio.rs) on its own worker. Client input follows the control path back to Windows. [Virtual controllers have a separate worker](../rust/core/session/src/gamepad_thread.rs), so a blocking controller-driver call does not hold up keyboard, mouse or touch input. [Control messages](control-messages.md) and [microphone transport](microphone.md) describe Rubylight's client extensions.

On Windows, each ENet peer has one [desktop input worker](../rust/windows/io/src/input/worker.rs).
Key, mouse, touch and pen events share its queue so a click stays between the same
modifier press and release. A controller update goes straight to the controller worker.
The desktop worker opens the virtual devices before processing the first queued input.
It owns the state used to route a release back to the device that
accepted its press. Disconnect, suspension and loss of permission cancel pending
input and release held controls on that worker. A second without packets and the opening
Couch Menu release held controls after the pending input.
[Pending input](../rust/windows/io/src/input/worker/queue.rs) combines neighbouring
moves and wheel deltas without crossing a click, key or state change. Moves from
different fingers can interleave. There is one pending refresh. The worker drains
long pastes in groups of up to 16 characters. Completing device discovery starts
the clock. After 250 ms without progress, the worker skips stale presses but keeps
movement and releases in order so a drag ends where the button went up. Keys and
touchpad clicks still held by the player stay down. On overflow the worker clears
pending input, releases held controls and accepts new input on the same connection.
The control loop reports an input warning on dropped input or a desktop call
taking a second. Logs include counts without key or text contents. A synchronous driver call can
delay other peers' desktop input until Windows returns. The stream timing field
`input_receive_to_injected_ms` includes the queue and driver. Pointer arrival
logs report `queue_max_ms` and `inject_max_ms` separately.
A [pointer handoff](../rust/windows/io/src/input/worker/handoff.rs) cancels
the previous holder’s queued pointer events and releases buttons ahead of any
remaining keyboard input. The next worker waits for the
release, up to 100 ms from the handoff. The control loop keeps serving peers.

### Native Play input

Nightjar's [input driver](../client/protocol/native-client/src/play/input.rs) wakes on a queue change,
a confirmation or a due retry. It parks without a timer when the queue and log are clear.
The application queue holds 150 entries and reserves another eight for releases.
It batches motion for 0.5 to 1 ms and lets earlier key events settle for 10 ms before text.
The driver drops the queue mutex before sending. The numbered log holds up to 64 transitions
within 512 bytes. After a second without progress it restarts the round and restores held state.
A second stall ends the connection. The socket mutex covers sealing and a single
nonblocking send. The picture decoder and request handlers run independently.

The [endpoint](../rust/host/native/src/media.rs) looks up a shared route, opens the packet
in place and releases the opener lock. Input and microphone data go directly to their
respective inboxes. Clock, path and feedback processing stay on the packet worker because
they can send packets or request a resend.

Each [host inbox](../rust/host/native/src/media/session/input.rs) holds up to 32 datagrams of
1,200 bytes each. A full inbox refuses new packets and the control worker skips packets
older than 32 ms. Reliable text and device state each have a separate stream writer with
eight queued batches, one in flight and a one-second deadline. Text batches hold up to
10 KiB. The host retains one record per stream until its turn in the input order.
The control worker copies the attachment binding under a short lock, drains the inbox
and checks live rights again before [injection](../rust/host/stream/src/stream/control/devices.rs).
Each attachment has one 32-slot packet ring. The control worker puts confirmations and
haptics there without taking a picture send turn. The packet worker sends them in budget
order. A full ring replaces its oldest entry. Only level updates and urgent motor stops
share a counter. Samples and controller reports each have their own.

A lock, takeover, revocation, disconnect or a second of silence releases held input.
A fresh press can take focus at sign-in under the usual input permissions. An automatic
resume inherits the previous lease's focus loss. After lock or revocation a controller
remains neutral until a button, trigger or stick changes on that controller.

One lock watcher serves the host. Windows desktop switches update a cached privacy flag
on the WTS thread. If startup fails, the host keeps data private and retries registration
every 100 ms. Systems without notifications poll the login state at the same interval.
An unknown lock state or secure Windows desktop suspends clipboard, cursor and microphone
access. Cursor preferences and clipboard setup survive startup. Each side can fetch cursor
and clipboard bodies while continuing to read STATE. Clipboard formats are delivered in
offer order. A started record has ten seconds to finish. Each microphone source has its own sample clock and eight queued
packets. Playout rejects packets older than 60 ms and rechecks the owner and live rights.

## Stream extensions

Each of these sits beside the paths above; none replaces one.

- **Guest changes.** An opted-in Nightjar stream gets a [one-byte notice](control-messages.md#0x555f-guests-changed-1-byte) over its encrypted control connection. The join gate signals a waiting request immediately, even if the guest sweep stalls. The sweep publishes the list version. Each peer also observes changes to invitations, device rights and configuration without locking the list. Clients combine notices for two seconds after each read. Desktop, Apple and webOS share a reader and Android uses its stream worker. All read the authenticated list at startup and after changes, with a 30-second check while someone can join. A quiet list can sleep. Older peers keep polling.
- **Dolby Vision, HDR10+ and HLG.** While the compute conversion writes a frame, a GPU pass measures its brightness ([`compute_hdr_stats.rs`](../rust/windows/graphics/src/compute_hdr_stats.rs)), and the host turns the previous frame's statistics into HDR10+ and HDR Vivid metadata ([`hdr_dynamic`](../rust/core/media-policy/src/hdr_dynamic.rs)) or a Dolby Vision RPU ([`dovi`](../rust/core/media-policy/src/dovi.rs)), placed in the encoded frame: a NAL unit for HEVC, a metadata OBU for AV1. The host ignores the outer 0.01% of grid samples at each end for Dolby Vision and Vivid extrema. Both means and HDR10+ percentiles still use all samples. Within a scene every level moves with a limited speed, quickly up and slowly down, and a peak stays for 2 s before it falls, so a small pulsing light doesn’t change the brightness of the whole picture; a cut is followed at once. HLG changes only the transfer curve of the same conversion. A device that did not ask for a format gets the plain HDR10 or HLG stream.
- **Scene cuts and recovery inside error correction.** The automatic frame cap keeps every frame within what Moonlight's four FEC blocks can fully protect ([`network_pacing.rs`](../rust/core/media-policy/src/network_pacing.rs)). Neither AMF nor NVENC encodes a frame twice on its own, so an inter frame that still comes out past that bound, a scene cut, goes back to the encoder once as a keyframe from the same converted input, and only the keyframe is sent. A device that chooses its own error correction ([`statistical_fec.rs`](../rust/core/media-policy/src/statistical_fec.rs)) moves the bound with its share.
- **Frame Warp.** For a Nightjar client that asks (control messages `0x5543` to `0x5546` and `0x5549`), the host keeps the client's recent input, measures how far each picture moved with small GPU thumbnail and HUD passes ([`compute_frame_warp.rs`](../rust/windows/graphics/src/compute_frame_warp.rs)), learns each game's gain, lag and HUD ([`frame_warp`](../rust/core/media-policy/src/frame_warp), [host side](../rust/host/stream/src/stream/frame_warp.rs)) and tags every frame with the input it shows. The client shifts each picture by the turn the game has not drawn yet; the encoded frames are unchanged. See [Frame Warp](frame-warp.md).
- **Long-term reference recovery.** On H.264 and HEVC the host rewrites AMF's slice headers for a device that skipped lost frames, so a repair frame built on an older reference decodes on stock decoders ([`ltr.rs`](../rust/core/media-policy/src/ltr.rs), [`bitstream`](../rust/core/media-policy/src/bitstream.rs)); it sends a keyframe instead when that would be smaller.
- **Roaming.** A device whose address changes proves the new one with the stream key before the host moves control, video and audio there ([`roaming`](../rust/core/session/src/roaming.rs), [host side](../rust/host/stream/src/stream/roaming.rs)); the new path's pacing and bitrate are learned from scratch.
- **Background games.** The [host selector](../rust/core/session/src/nucleus/mode.rs) defaults to Workstation. The [game adapter](../rust/host/stream/src/workstation/games/adapter.rs) opens a Windows session for that one game, apart from any Work session, and starts the game only after its picture, sound and controller are proven private to that session. Its stream uses neither the display preparation, console capture, PC audio nor desktop input of other streams. It is installed only if the saved setup turns it on and the host can make a controller that one Windows session alone can read. That takes [Rubylight's gamepad driver](../rust/windows/io/src/input/private_pad.rs). Without it the default refuses the launch. The PC owner can [select the helper](configuration.md#background-streaming) for supported games.
- **Nucleus Co-op.** Co-op and background streams using the helper run each player's copy of the game as a Nucleus Co-op instance ([`nucleus`](../rust/core/session/src/nucleus.rs), [host](../rust/host/stream/src/nucleus.rs)). The host captures that instance's window alone with WGC, plays only that instance's sound, and routes each device's controllers to its own instance; keyboard, mouse and clipboard stay with the PC user.
- **Clipboard, files and folders.** Clipboard sync ([`clipboard_sync.rs`](../rust/host/stream/src/stream/clipboard_sync.rs)), file transfer and shared folders ([`files.rs`](../rust/windows/io/src/files.rs), [`shared_folder.rs`](../rust/windows/io/src/shared_folder.rs)) run on the streaming HTTPS port and the control channel, each behind its own per-device permission. The [clipboard HTTP bodies](../rust/host/stream/src/paired_https/clipboard/transfer.rs) share the upload and download speed limit with file transfers and shared folders. File ranges stream in slices of up to 64 KiB. Slow copies use the stream overlay below privacy warnings and menus. Files are read and written as the signed-in Windows user.
- **Play in a browser.** A TV or PC browser can play over WebRTC on its own ports, and a stream from the console's **Stream** page can invite up to four browser guests ([`webrtc`](../rust/host/webrtc/src), [policy](../rust/core/session/src/webrtc)); see [Play in a TV browser](webrtc.md) and [Browser guests](browser-guests.md).
- **USB forwarding.** The device serves a USB device over USB/IP inside a TLS tunnel on the stream's HTTPS port; the host relays the tunnel to usbip-win2 on 127.0.0.1 ([`usb_forward`](../rust/host/stream/src/usb_forward.rs)), so no USB/IP port is open to the network. The relay reads each device's own descriptors and ends the attachment of a network adapter the owner did not allow; a locked PC holds new requests. A client that launches with devices attaches them before `/launch` ([`ahead`](../rust/host/stream/src/usb_forward/ahead.rs)); its stream takes them over, and without one they go back after 30 seconds. [`usb_setup`](../rust/host/stream/src/usb_setup.rs) is the one press that installs the driver and turns USB devices on, from the console or a paired device, and [`state/usb.rs`](../rust/core/session/src/state/usb.rs) decides which device may use them.

## Recovery and updates

An encoder that returns no frame is recreated with the same encoder settings after 250 ms, then 500 ms, 1 s and 2 s; the session ends after 20 s without output. AMF and NVENC share this policy; on NVENC a frame still unfinished 3 s after submission counts as a hung driver. After two encoder failures within 60 s while the compute queue converted, colour conversion moves to the graphics queue; it returns to compute after 5 minutes without an encoder failure. A session that hears nothing from its client for the ping timeout (10 s by default) ends as a disconnect does.

A GPU device loss triggers a broader rebuild: capture consumers first release their encoders, images and filters, then capture and encoding restart together. This has a separate [30-second recovery deadline](../rust/host/stream/src/stream/device_recovery.rs); repeated failures do not extend it. If the GPU stays unavailable, the stream ends while the host console remains available.

Display recovery journals host-owned changes. Disconnecting restores displays after three seconds by default, a lost connection after up to a minute (`state/lost_connection.rs`), and exclusive layouts always release after the configured restore delay. An arrangement that disabled an original display restores the original layout even after a competing Win+P change; other arrangements preserve later user changes. A layout Windows refused, and a monitor's own mode, HDR or scale that a stream's end could not restore, stay journaled: a new stream adopts that original baseline, and while no stream runs the host tries again ([`recover_pending`](../rust/windows/display/src/display_recovery.rs)). A monitor that was only switched off beside the stream and is away when it ends gets its place, mode and rotation back from Windows' own display database when it returns. A mode or scale Windows refuses six times, or a scale somebody chose since, is given up. After a crash the layout goes back once the dead host's virtual displays have left, however Windows moved the others meanwhile. Virtual-display startup uses a short guard for unexpectedly reactivated displays, ending after startup or an observed competing layout change.

Updates are offered before they install. The installed service verifies the official installer, waits for an idle host (or, on **Install now**, ends the stream) and upgrades with package recovery for copying or startup failures. See [configuration](configuration.md) for the update controls and [getting started](getting-started.md) for installation and migration.

## Standing decisions

These hold until the maintainer changes them. They come from the 3.0 plan and the October 2026 audits.

- **New paths are added beside the old ones.** Windows 10, physical displays, WGC, Desktop Duplication, the D3D11 frame path and older GPU generations stay. A replacement was tried and taken back on October 22, 2026: a D3D12-only host with virtual displays only and a Windows 26200 floor dropped PCs people use, and its colour conversion measured 3 to 7 % slower. A newer path is chosen per GPU and Windows build, and only where it measures no worse.
- **Stock Moonlight keeps working.** `PROTOCOL_VERSION` does not change and Moonlight gets no new features. Rubylight's own features use versioned additions to what exists: 0x55xx control messages, launch parameters and paired HTTPS endpoints.
- **One client engine.** A client feature is written once in Rust and used by every Nightjar app. The apps share names, order and actions, not UI code.
- **Disconnect, End session and Close game are different actions.** A disconnect never closes the game.
- **Driver controls show real state:** changeable, read-only, needs setup elsewhere, unsupported or unavailable right now.
- **A feature counts as tested only when it ran on hardware we have.** Until then the [status table](status.md) says so.

## Accepted limits

Each is a trade-off that a review found and we kept.

- **Connections:** each web listener serves 512 connections, 64 per address, and the RTSP listener 64, 16 per address. A peer with many addresses on the local network can fill them, which costs sockets and no data.
- **One-time pairing PIN:** five wrong answers refuse one address, and 32 wrong answers from all addresses together spend the PIN. That is 0.32 % of the four-digit PINs.
- **Clipboard image uploads:** a body that stalls for 60 s fails, one that keeps sending has no time limit, because a deadline would fail large images on slow links. `clipboard_image_max_mb` limits the size.
- **Removing a PC in Nightjar:** a status check that is already running can show it again for a moment.
- **Sharing files from Android:** if Android ends the whole app during a transfer, the share is sent again.
- **Audio driver installation:** it holds the audio route while it waits for the device, so that no stream saves or restores the wrong output. That happens at most once in two minutes.
- **Blocked driver calls:** a call into the display driver or AMF can block longer than the host's recovery deadline. A new launch then waits, because freeing GPU memory the driver still uses would be unsafe.
