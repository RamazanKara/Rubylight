# Troubleshooting

[Rubylight docs](README.md) › [Troubleshooting](README.md#troubleshooting) · [Getting started](getting-started.md) · [Configuration](configuration.md)

Start with the stream card on **Home**, **Help → Log analysis** and the host log. Note the time of the failure before changing anything, then change one setting at a time. Capture and performance probes add GPU work, so compare them in an otherwise idle session.

| Area | Symptoms |
| --- | --- |
| Install and start | [Windows or antivirus warning](#windows-or-an-antivirus-warns-about-the-setup-file) · [This PC cannot run Rubylight](#setup-or-the-host-says-this-pc-cannot-run-rubylight) · [Console or port](#the-console-will-not-open-or-a-port-is-occupied) · [Setup stops because of a folder](#setup-stops-because-of-a-folder) · [Queued update](#an-update-stays-queued) · [Drivers](#a-driver-is-missing-or-out-of-date) |
| Connecting | [Pairing](#moonlight-cannot-find-or-pair-with-the-pc) · [Outside your network](#clients-outside-your-network-cannot-connect) · [Browser stream or guest link](#the-browser-stream-or-a-guest-link-fails-to-connect) · [os error 10035](#the-stream-disconnects-after-a-second-with-os-error-10035) · [Drops and timeouts](#the-stream-breaks-up-drops-or-times-out-on-the-network) |
| Picture | [Stream card warnings](#what-the-stream-card-warnings-mean) · [Codec not available](#the-client-asks-for-a-codec-this-gpu-cannot-encode) · [Black screen](#black-picture-no-display-or-wgc-fails) · [HDR colour](#hdr-looks-washed-out-too-bright-or-different-between-clients) · [Rainbow bands](#rainbow-bands-or-wrong-colours-on-the-virtual-display-with-a-radeon-gpu) · [Blurred PyroWave](#pyrowave-shows-blurred-grey-blocks) · [Stutter](#low-latency-is-reported-but-motion-still-stutters) · [Frozen picture](#the-picture-freezes-while-audio-and-input-continue) · [GPU reset](#the-picture-freezes-and-the-gpu-resets-during-a-stream) |
| Displays | [Layout not restored](#monitors-stay-on-or-the-display-layout-does-not-return) · [Mode refused](#windows-refuses-the-virtual-displays-requested-mode) · [Display not active](#virtual-display-did-not-become-active-before-the-deadline) |
| Sound and input | [Audio](#audio-cuts-out-or-lags) · [Controllers](#a-controller-or-other-input-does-nothing) · [Numeric keypad](#the-numeric-keypad-moves-the-pointer) · [reWASD](#rewasd-or-another-tool-doesnt-see-the-virtual-controller) · [RPCS3](#rpcs3-says-a-dualsense-report-has-the-wrong-size) · [Two controllers in Steam](#steam-shows-two-controllers) · [DualSense keeps vibrating](#a-dualsense-keeps-vibrating-after-steam-stops-it) · [Xbox button prompts](#games-show-xbox-button-prompts-with-a-dualsense) · [Steam Deck](#a-steam-deck-has-no-gyro-trackpads-or-back-grips) |
| Games | [Playnite](#playnite-does-not-launch) · [RTSS](#rtss-does-not-start-or-the-game-ignores-the-cap) · [Nightjar host control](#nightjar-cannot-close-a-game-or-change-radeon-settings) |
| Reporting | [Logs and a useful report](#logs-and-a-useful-report) |

## Windows or an antivirus warns about the setup file

**"Windows protected your PC"** comes from Microsoft Defender SmartScreen. It appears when Windows has not seen a file often enough to know it. New versions get it until enough people have installed them; it does not say that something bad was found in the file. For the same reason an antivirus can mistake a new version for a virus or a trojan.

Leave the protection on and check whether the file is ours:

1. **Its source.** Get the file from the [latest release](https://github.com/RamazanKara/Rubylight/releases/latest), not a copy from somewhere else.
2. **Its signature.** Right-click the setup file and choose **Properties → Digital Signatures**. The name there has to be **Open Source Developer Ramazan Kara**. SmartScreen shows the same name as the publisher under **More info**. Only versions up to 4.7.1 have no signature.
3. **Its checksum.** Open PowerShell in the folder with the file and run `Get-FileHash .\rubylight-setup-<version>.exe`. The result has to match the one beside the file's name in [`SHA256SUMS`](https://github.com/RamazanKara/Rubylight/releases/latest/download/SHA256SUMS), a list that every release carries.

If the name or the checksum is a different one, don't run the file. Delete it and download it again.

If both are right, it is the file we published. In SmartScreen's window, choose **More info**, then **Run anyway**. If your antivirus holds the file back, report it to the maker of the antivirus as a false alarm, and tell us in an [issue](https://github.com/RamazanKara/Rubylight/issues) which program it was and what it called the file.

Nightjar's setup for Windows is signed with the same name. Its checksums are beside the files of [its latest release](https://github.com/RamazanKara/nightjar/releases/latest), in `SHA256SUMS-<version>.txt`. The [code signing policy](code-signing-policy.md) says what is signed and how.

## Setup or the host says this PC cannot run Rubylight

Rubylight uses AMD AMF, NVIDIA NVENC or Intel Quick Sync on Windows 10 and 11. Setup checks before it installs or updates anything, and the host checks at startup and for every stream.

| Message | What it means and what to do |
| --- | --- |
| Quick Sync cannot start or a codec is unavailable | Check that the selected adapter is the Intel GPU, install the current Intel graphics driver, then try H.264 in SDR. Look in the host log for the result of the codec probe. A GPU can decode a format without supporting hardware encoding for it. |
| "...Windows lists no graphics card with a working driver..." | Windows shows no graphics driver, only the basic display adapter. Install the graphics driver from AMD, NVIDIA or Intel, then run setup again. |
| "...its driver has no AMF video encoder (amfrt64.dll is missing...)" | The AMD GPU is there, but its driver lacks the encoder. Install the latest AMD Radeon graphics driver (the full Adrenalin package, not only Windows Update's basic driver), restart Windows if it asks, then run setup again. |
| "...its driver has no NVENC video encoder (nvEncodeAPI64.dll is missing...)" | The NVIDIA GPU is there, but its driver lacks the encoder. Install the latest NVIDIA graphics driver from nvidia.com/drivers, restart Windows if it asks, then run setup again. |
| "AMF could not start on ..." in the console | The AMD driver is present but AMF did not start. Update the Radeon driver. At the sign-in screen, or after a disconnected Remote Desktop session, sign in at the PC first. |
| "NVENC could not start on ..." in the console | The NVIDIA driver is present but NVENC did not start. Update the NVIDIA driver. At the sign-in screen, or after a disconnected Remote Desktop session, sign in at the PC first. |
| "... is not an AMD, NVIDIA or Intel graphics card ..." | Choose a supported GPU under **Settings → Expert → Encoder → Graphics card**. Desktop Duplication captures on the GPU driving the monitor. Try Windows Graphics Capture if the monitor is on another GPU. |

A Moonlight client that cannot start a stream on such a PC shows "No video encoder is ready" with the same advice. The console's warnings and `butterpollo.log` hold the specific reason.

## The console will not open, or a port is occupied

The default base port is `47989`; the console uses `47990`. A changed **Base port** moves the console to the next port up. Check the active profile's `sunshine.conf` if the launcher reports another address; an installed Rubylight's opens only as administrator.

**Start Rubylight.exe** reopens the correct console when that profile is already running. If it reports another streaming host on the port, close that host or the second Rubylight instance, or give each instance [its own profile and ports](configuration.md#multiple-instances). Restarting another copy on the same port does not solve the conflict.

For an installed host, check **Rubylight** in Windows Services. Its internal service name is `ApolloService`, or `RubylightService` when it is [installed alongside another host](getting-started.md#keep-another-host-and-install-alongside); that installation's console is at the port setup reported, by default `48590`. If it is stopped, read `service.log` before starting it again. An update keeps the startup type you set for the service (Manual or Disabled stay as they are; setup does not start a disabled service), and **Start Rubylight.exe** offers to start a stopped service after a Windows permission prompt. `rubylight-setup-<version>.exe --repair` starts a stopped or silent service again and puts back the firewall rule and the drivers ([A driver is missing or out of date](#a-driver-is-missing-or-out-of-date)). The [log locations below](#logs-and-a-useful-report) distinguish service and portable profiles.

<a id="setup-rejects-the-profile-folders-owner"></a><a id="an-update-says-rubylight-cannot-be-updated-in-its-folder"></a>

## Setup stops because of a folder

Since 8.1, the owner and the permissions of a folder don't stop setup. It installs, updates, repairs and removes Rubylight whoever may change `C:\`, a folder above Rubylight or Rubylight's own folder, also when that account no longer exists. Setup up to 8.0.2 refused with "... must be owned by Administrators, SYSTEM or TrustedInstaller" or "Rubylight cannot be updated in ...". If you see that, run the current installer from the release page.

The Rubylight service runs as SYSTEM, so setup protects Rubylight's own folders itself: only administrators can change the program folder, and only SYSTEM and administrators can open the saved credentials. A program file that administrators may not open, such as one only SYSTEM may read, gets its permissions back too. If Windows doesn't allow a change, setup goes on and notes it in [its log](#logs-and-a-useful-report). It never changes the folders above. In a program folder that also holds other files, it protects only Rubylight's own, and others can still put files beside them. A folder just for Rubylight is better.

Setup still stops in these cases, because it would otherwise change files somewhere else or can't change them at all. It names the link or file, and an installed Rubylight keeps running:

- **A link on the way to Rubylight's folders that an ordinary account made** (a junction or a symbolic link): setup follows only links and mounted drives of an administrator. Make the link again from a command prompt run as administrator, then try again.
- **A link inside the program folder,** whoever made it: put a normal folder in its place, then try again.
- **A program file that stays closed even so:** let the installer move Rubylight. If Rubylight is in `C:\Program Files\Rubylight` already, restart the PC and try again. If that doesn't help, uninstall Rubylight without **Factory reset**, which keeps your settings and paired devices, and install it again.

If a Rubylight installed in another folder than `C:\Program Files\Rubylight` can't be updated there for one of these reasons, the installer from the release page moves it to that one, also with `--quiet`, and keeps the service, settings, paired devices and drivers. When a link is the reason, you can pick another folder with **Change folder…** or `--install-dir`. If Rubylight does not start from the new folder, setup returns the service to the old one. Afterwards nothing uses the old folder; delete it yourself.

A first installation can find an earlier Rubylight settings folder that other accounts may change. Setup then moves that folder aside, says where it is, and starts with new settings.

If there is a link on the way to the settings folder (`%PROGRAMDATA%\Butterpollo`), even an administrator's, Rubylight runs, but the second desktop and the [NVIDIA components](configuration.md#rtx-hdr-and-rtx-video-enhancement) stay off.

## An update stays queued

Under **Settings → This PC → Updates**, read the current phase and any error; the panel names the stream an update waits for, and **Install now** installs without waiting. Installation needs the installed Windows service and one minute without streams, pending connections, remote monitors or host apps. Quit a retained desktop or game session as well as disconnecting its video. A new connection defers the update.

**Automatic updates** there is on **Notify only** by default; **Install automatically** is opt-in, and **Off** stops the automatic checks. **Beta releases** controls whether beta releases are offered. Manual checks remain available. Portable builds update through the release page.

On Linux, updates in the console need a release package and the user service. Run the [installation command](linux-install.md) again to update without them.

## A driver is missing or out of date

- **Rubylight's display or gamepad driver:** "Rubylight's display driver is not installed", "the virtual display driver is missing" or "the Rubylight display driver speaks protocol ..." means virtual displays are unavailable until the driver is installed and current; a missing gamepad driver leaves controllers without a virtual pad. Restart Windows if setup asked for it. The service sets a driver that has been missing for a minute up again by itself, at most once a day per driver and never during a stream. When the gamepad driver stays away or Windows can't start it, **Home** says "Controllers don't work in games" with the reason: select **Set up again** there while nothing streams. If the driver is only switched off or Windows has to restart first, Home says that instead. To repair without the console, run the installer you downloaded with `--repair` (`rubylight-setup-<version>.exe --repair`), or `butterpollo-setup.exe --repair` in the Rubylight folder, from an administrator PowerShell: it starts the service again if it is stopped or not answering, sets both drivers up again from the installation (never one you left out at install), puts back the firewall rule and the Start menu shortcut, and lists what it did ([setup options](getting-started.md#install-or-run-portable)). `--repair-drivers --now` repairs only the drivers.
- **After an update:** "The virtual display driver could not be updated for Rubylight ..." or "... could not be set up for Rubylight ..." on Home, and the same for the virtual gamepad driver, means Rubylight itself is updated, but Windows did not take that driver. If the older one still works, streams go on with it; without a virtual display driver streams show a physical monitor, and without a gamepad driver controllers may not work in games. Download the installer of the version the message names from the [release page](https://github.com/RamazanKara/Rubylight/releases) and run it on the PC: it sets the driver up again or says what stops it. An older installer refuses. The message goes once the driver is set up; an update that fails in between does not remove it.
- **AMD's graphics driver:** "AMFInit refused this host's AMF version", "AMF setting unavailable", "AMF LTR unavailable" or "DuplicateOutput1 unavailable" means the driver lacks a feature the host asks for. The stream runs with the driver's defaults. Install the current AMD Radeon driver (the full Adrenalin package, not only Windows Update's driver) and restart Windows if it asks.

## Moonlight cannot find or pair with the PC

If Moonlight cannot find a Linux PC, open the console in the signed-in desktop and
check `systemctl --user status rubylight.service`. A standalone compositor may need to
[pass its display to the user service](linux.md#first-start). Then try adding the PC by
its local IP address to tell a discovery problem from a connection problem.

- Open **https://localhost:47990** on the host. If it does not open, check the host or service first.
- Confirm both devices are on the same local network, then try adding the host's local IP address in Moonlight. Guest networks and access-point isolation can keep devices from reaching each other.
- Check **Settings → Network → Pairing → Allow pairing**. Open **Devices**, select **Pair a device** and enter the four-digit PIN **shown by Moonlight** for the device under **Use PIN**.
- If discovery alone fails, check the discovery and listen-address settings in **Settings → Network** (**Discovery and internet**, and the collapsed **Ports and addresses**). An address restricted to `127.0.0.1` is reachable only from the host itself.
- If Home in the console says that Windows Firewall blocks Rubylight, choose **Allow Rubylight** there. A block rule for `butterpollo.exe` (left when Windows asked whether to allow it and the prompt was closed) overrides setup's allow rule: the button turns that rule off, adds setup's where it is missing and says which rules it turned off. To undo it, turn the rule on again under **Inbound Rules**. Rules you made for single ports, devices or networks stay as they are; if one closes a port every stream needs, Home names it under **Good to know**. Where the button can't help, such as on a portable host without administrator rights, open Windows Defender Firewall, **Advanced settings**, **Inbound Rules**, and allow `butterpollo.exe` or delete the rule that blocks it. On a PC your organization manages, only its administrator can allow Rubylight.
- If setup reported a firewall-rule failure, read the setup log for the exact error and check that Windows Firewall allows the installed `butterpollo.exe` on your local network. Do not disable the whole firewall to diagnose one application.

If the device pairs but cannot launch Desktop, select **Settings** beside it on **Devices** and check that **Allow this device to connect** is on and that **This device can** is set to **Play games** or **Everything** (or, under **Custom permissions**, that **List apps**, **View streams** and **Launch apps** are ticked). A device without mouse or keyboard permission can receive video without that input working.

## Clients outside your network cannot connect

With `upnp` on, the host asks the router to forward its streaming ports, through UPnP, else PCP, else NAT-PMP. **Settings → Network → Internet status** shows which worked, each port the router refused and why, and notes for carrier-grade NAT, where forwarded ports cannot be reached from outside ([Play over the internet](internet-play.md) then gives Nightjar a direct path). "UPnP mapping failed" or "UPnP mapping timed out" means the router refused or did not answer: turn UPnP on in the router, or forward the ports by hand. "UPnP port is already owned by another mapping" means an older mapping, often from another streaming host, holds the port: remove it in the router's port forwarding list. Devices on the same network do not need UPnP.

## The browser stream or a guest link fails to connect

The picture and sound reach a browser over UDP, on a port of their own (`webrtc_media_port`, 8001 by default; guests use the next four). The page says what it saw:

| The page says | What it means and what to do |
| --- | --- |
| "This browser does not stream from this PC's loopback address" | Firefox on the PC itself, with a host that only listens on `127.0.0.1`. Firefox makes no attempt to reach a loopback address. Remove `--bind 127.0.0.1`, or use Chrome or Edge. |
| "This browser did not try to reach the PC" (or "Your browser did not try") | The browser sent nothing. A setting or extension that limits WebRTC (an ad blocker's WebRTC protection, `media.peerconnection.ice.proxy_only` in Firefox), or a VPN, usually causes it: turn it off for this page. |
| "The PC did not answer at *address*, UDP port *port*" | The browser sent to that address and nothing came back within 8 seconds. Allow `butterpollo.exe` or that UDP port through the firewall on the PC, including other security software. Setup adds a Windows Firewall rule for the program, so a block usually comes from something else. Check that no VPN on the device takes the traffic away from the PC. |
| "Your browser could not reach the PC on UDP port *port*" | The same, for a guest. Forward that UDP port to the PC ([ports](browser-guests.md)), or connect over Tailscale. |
| "...reached the PC, but the encrypted connection to it failed" | The PC answered and the DTLS handshake failed, or hadn't finished 30 seconds later. Try again. If it keeps failing, antivirus or a firewall that inspects traffic may be in the way. |
| "The connection to the PC was lost" | The stream had connected and then stopped getting through. Check the network between the device and the PC. |

In the host log, `WebRTC offer's host candidate` and `guest offer's host candidate` give the address that was offered, `connection failed:` gives what the Stream page saw and the browser (one line per attempt, at most one in 10 seconds across the host), and `the stream ended before its media connected` gives how many datagrams reached the media port. Zero datagrams means they never reached the host.

## The stream disconnects after a second with "os error 10035"

`video sender stopped: A non-blocking socket operation could not be completed immediately. (os error 10035)` comes from an early 3.0 pre-release, which ended the stream when the Windows send buffer was momentarily full. The current host waits briefly, drops only those packets and keeps streaming; the log then shows `UDP send failed; packets dropped` at most every five seconds. Install the current release. Frequent drop warnings mean the network cannot carry the bitrate: lower it, or use a standard codec rather than PyroWave over Wi-Fi.

## The stream breaks up, drops or times out on the network

- **"client control stream timed out" or "client audio ping timed out":** the device stopped sending on the stream's UDP ports. It lost Wi-Fi, went to sleep, closed the app, or a firewall dropped the traffic. Keep the device awake on the same network, and check that Windows Firewall allows `butterpollo.exe` on private networks; setup adds that rule, but other security software can block it.
- **"Video frames were lost on the way to this device", "could not carry" or "video frames are not arriving":** packets did not reach the device, usually on Wi-Fi or a busy link. The host paces the video or lowers the bitrate to get it through. Lower the bitrate in the client, use 5 GHz Wi-Fi closer to the access point, or connect the device by cable.
- **"roaming reply not sent":** the device moved to another address during the stream, and the host could not answer it there. Reconnect once the device has settled on its new network.

## What the stream card warnings mean

The stream card shows the active encoder and warnings for the current session. Each warning also writes a `WARN` log line with its cause and a next step. Capture recovery and audio capture warnings clear when those paths recover. Dropped packets, frames and input, and audio device changes, stay on the card for 30 seconds after they last happened. A warning describes a fallback or limitation, not a measured latency penalty.

![The stream card of a phone, with the warning that the game renders about 48 fps, below the 120 fps the stream can show.](media/showcase/console-source-rate.webp)

- **Encoder failure:** AMF on Radeon and NVENC on NVIDIA are the only encoders for H.264, HEVC and AV1. If the GPU's encoder cannot start, the stream fails with its error in the log; there is no software encoder to fall back to. Check that error and the graphics driver.
- **Graphics queue conversion or copies:** compute setup failed. A busy game can delay capture or conversion. Lower the game's GPU load or check the graphics driver.
- **Desktop Duplication or capture interrupted:** WGC or its helper could not capture. UAC and lock screens can cause a temporary change. Unlock the desktop; if the warning persists, check the helper error. A display size change reopens capture.
- **10-bit colours in an 8-bit picture (Radeon):** a Radeon driver option spoils the colours of the virtual display. See [Rainbow bands](#rainbow-bands-or-wrong-colours-on-the-virtual-display-with-a-radeon-gpu). Rubylight finds this in the captured pixels, so a very plain picture can delay the warning.
- **Physical display, refresh, HDR or limiter:** the requested setup is unavailable, unsupported or owned by another stream. Check the actual display mode and RTSS. A 60 Hz source cannot supply 116 fresh pictures per second.
- **Audio:** a missing virtual sink can send sound to the host's speakers. Device changes and capture failures can pause sound. The host-loss warning names what was lost: sound Windows dropped because the host's audio sender read too late (a busy CPU or a host problem, not bitrate), or audio packets the network adapter refused (lower the video bitrate or check the adapter).
- **Bitrate, pacing or FEC:** the encoder or wire budget was limited, packets were dropped, or large frames lost FEC protection. Check **Maximum bitrate** and the client bitrate. Runtime bitrate updates are capped at 2 Gbps, or 8 Gbps with PyroWave. Leave headroom for audio, packet headers and FEC.
- **AMF rate-control limit rejected:** the driver accepted the target bitrate but refused a peak-rate, buffer or frame-size limit. Later bitrate changes retry using that limit's last accepted scaling basis; an unreadable property does not clear its warning. If it persists, reconnect at the desired bitrate or update the AMD driver.
- **Input:** the selected driver or Windows input API is unavailable. Video continues; repair the named driver or choose a supported profile.
- **PyroWave:** the client negotiated another codec, or bitrate or recovery protection is insufficient. Use a PyroWave-capable client and a fast wired network, or choose HEVC or AV1.

## The client asks for a codec this GPU cannot encode

`AMF_CODEC_NOT_SUPPORTED`, `AMF_ENCODER_NOT_PRESENT` or "this GPU or driver has no encoder for the request" in the log means the device asked for something this GPU's video encoder does not have: a codec (AV1 on a Radeon without an AV1 encoder, for example), HDR with H.264, a YUV 4:4:4 mode the host did not offer, or a size or frame rate beyond the encoder's limit. The checks under **PC details** on **Home** list the codecs, and on NVIDIA the 4:4:4 modes, this GPU encodes. Choose one of those in the client's video settings, or a lower resolution or frame rate, and reconnect. If a codec the GPU should have is missing, update the graphics driver.

## Black picture, no display, or WGC fails

1. In the checks under **PC details** on **Home**, inspect **Screen capture**, **Video encoder** and **Virtual display**. A physical monitor must be active, or the configured virtual display must be available.
2. Check **Settings → Picture → Streamed display → Physical display** and any app or device override. Confirm that the selected display is the one showing the desktop or game.
3. For WGC under the installed service, keep a Windows user signed in. Rubylight starts its WGC capture worker in that user's session. A locked or UAC desktop uses the Desktop Duplication recovery path; WGC is retried when the normal desktop returns. If Windows refuses WGC because a display change took too long, the stream opens on Desktop Duplication and asks for WGC once more after three seconds, or later if an exclusive-fullscreen game covers the display. A stream started while Windows is locked sets up its display on the lock screen; if the virtual display cannot be set up there, the stream shows the physical display and the stream card says so. Start the stream again after signing in.
4. Read the `capture backend opened` log entry for the backend that actually opened. `requested_capture=wgc` describes the request and can appear even when capture falls back.
5. If the virtual-display status reports access denied, use the installed Windows service and check that the bundled driver is ready. A portable host with administrator rights does not have the service's access to the driver.

For a controlled comparison, disconnect first, set **Settings → Expert → Capture → Capture method** to **Desktop Duplication**, reconnect at the same resolution and rate, and record whether the symptom changes. Return to **Automatic** afterwards unless you need the explicit choice. Keep the original failure log so a successful fallback does not hide the WGC error.

The installed service always runs the host in the session attached to the physical console. When Remote Desktop takes over a signed-in desktop, Windows gives the console a new session at the sign-in screen, and the host moves there. Closing the Remote Desktop window leaves that desktop disconnected, and a Moonlight stream then shows the console's sign-in screen. Signing in there as the same user makes Windows reconnect the disconnected desktop to the console and end the sign-in session, which also ends that stream. Reconnect Moonlight once the desktop is back; the host restarts in that session within a few seconds. The host logs a warning naming the disconnected session when a stream starts in this state.

For a host started inside the Remote Desktop session (not the installed service), open **Advanced → Troubleshoot → Windows and drivers** and select **Return to console** beside **Windows session**. With the installed service the host already runs on the console, so this action is unavailable and its status explains why. The action returns only the Windows session running this host to the physical console: its desktop becomes visible at the PC and an active RDP connection disconnects. Disconnect Moonlight streams first. The console must have no signed-in user, or hold a disconnected session whose Windows user SID matches the host session's user. Active sessions, different users and unverified identities stay protected. The host may restart while Windows switches sessions; refresh the status once it returns, then reconnect Moonlight. If Windows cannot verify both users or refuses the operation, use the installed service or sign in at the PC. The action never asks for a Windows password.

Launch requests check the host's own Windows session before and after preparation, and again before RTSP playback, so a disconnect during display or app preparation returns a retry error instead of accepting the pending stream. The log records the session ID, console ID, connection state, protocol and acceptance reason, so a Windows classification problem can be told apart from a transition during preparation; a refused check is logged as a warning. These checks cannot prevent Windows from switching sessions after playback has started.

## HDR looks washed out, too bright, or different between clients

Separate the host's HDR source, the negotiated stream and the client's display output:

- Check **Windows Settings → System → Display** for the **streamed display**. HDR on another monitor does not mean HDR on this one, and wide-gamut SDR is not HDR.
- Check the client's HDR option and the Home stream card's **HDR** badge. In the host log, `hdr=true`, the codec and `source_pixel=RgbaF16` identify a negotiated HDR stream with floating-point capture. FP16 capture alone does not prove that the game produces HDR highlights.
- If an HDR stream comes in SDR, Windows refused HDR for the streamed display; the stream card warns about it, and the host log says `could not change HDR for the stream` with the reason. Reconnect once. On laptops, hosts up to 8.1.0 could refuse the first HDR stream instead: update the host.
- Start with **Settings → Picture → HDR → Windows HDR mode** on **Match stream**. A display-only override does not change what the client negotiated. Check app and device overrides too.
- Some HDR TVs wash the picture out when the stream's HDR metadata carries no light levels (`MaxCLL` and `MaxFALL`). Windows reports only the display's levels, so since 4.3.3 Rubylight sends the display's peak and full-frame brightness when the content reports none; update an older host first.
- Confirm the game's HDR setting and the receiving display's HDR mode. To compare two clients, keep the codec, scene and host display the same; AV1 HDR on one device against HEVC SDR on another is not an equivalent check.
- Report whether black levels, mid-grey menus, bright highlights or colour saturation are wrong. Include the client app and version, device and display model, codec, stream resolution and rate, and the host log time.

Every client receives the HDR state once per stream ([#11](https://github.com/RamazanKara/Rubylight/issues/11)), so a TV without an HDR badge has not negotiated HDR. When the display's colour space changes during a stream, the host updates its colour information and reopens capture; changed HDR metadata is sent with a keyframe, and transient AMD metadata failures are retried. If HDR was turned on after the stream started and the picture still looks wrong, reconnect once with HDR already on for the streamed display and compare the same scene.

`AMF output range mismatch` or `AMF full-range output cannot be established` stops the encoder instead of letting it produce the wrong range. Reconnect with limited range or update the AMD driver. Optional input-range properties that older drivers reject are not fatal.

For a report, include the log from stream startup, especially `stream configured`, `source_pixel`, `hdr`, `full_range` and any AMF range or HDR-metadata warnings; a timing-only excerpt cannot establish the negotiated colour path. Rubylight's HEVC and AV1 HDR path is checked down to reference pixels; see the [native HDR record](../rust/performance/2026-10.md#final-native-virtual-hdr-pixels-excluding-physical-panel-calibration).

## Rainbow bands or wrong colours on the virtual display with a Radeon GPU

If text and layout are readable but smooth areas break into rainbow bands, and **Capture method → Desktop Duplication** looks right, check **AMD Software → Gaming → Graphics → Advanced → 10-Bit Pixel Format**. With it on, the virtual display's 8-bit picture can arrive with 10-bit colours in it. Turn it off, restart Windows and set **Capture method** back to **Automatic**. This fixed the picture for the player who reported it ([#196](https://github.com/RamazanKara/Rubylight/issues/196)).

## PyroWave shows blurred grey blocks

A very low bitrate can leave PyroWave with only coarse brightness and little colour or fine detail. A stream below the level where the project's test scenes kept detail still starts, at the rate the client asked for; the console card, the log and Nightjar's stream notice say that text and textures may lose detail. Raise the bitrate with network headroom, lower the resolution or frame rate, or use HEVC or AV1. The stream card is red below the floor with `PyroWave is below the level where the project's test scenes kept detail: below <N> Mbps, text and textures may lose detail.` and amber below the recommendation with `PyroWave bitrate is below recommended: text and textures may lose detail.` The log distinguishes both.

At 60 fps the floor and recommendation are **139/277 Mbps for 720p**, **187/399 Mbps for 1080p** and **747/1593 Mbps for 4K**, rounded up. They come from desktop and game test scenes on AMD, including SDR and HDR, 4:2:0 and 4:4:4; picture content still decides how clean any one stream looks. One-pixel text at 720p needs more bits per pixel than the larger text at higher resolutions. [Capture and video](configuration.md#capture-and-video) explains the two levels.

Raise the bitrate in Moonlight on a fast wired network with headroom for packet overhead and recovery data. 4K60 at the recommended rate needs more than gigabit Ethernet. If the client or network cannot carry it, use HEVC or AV1. Compare the same scene after changing the rate; the warning does not diagnose packet loss or HDR rendering.

## Send a timing report for a stutter

1. While playing, open Nightjar’s **Diagnostics** or **Overlay & diagnostics** and choose **Start timing report**. On LG TVs open stream health. You can also start in Rubylight’s **Help** on the PC. If Nightjar asks, choose **Include** to record both ends.
2. Keep playing until the stream stutters. Choose **Stop timing report** on either end. The stream keeps running. The report keeps the last two minutes and stops automatically after 30 minutes or when the stream ends.
3. In **Help**, choose **Download report** within 30 minutes. If Nightjar cannot deliver its part, you can choose **Save PC only** after 15 seconds. A PC-only report can still show capture, encoding and sending delays.
4. [Review what the report contains](privacy.md#stream-timing-reports). **Open a report** opens a blank public issue. Attach `stream-timing.zip` yourself and describe what you saw. For crashes, use the separate support bundle.

## Low latency is reported, but motion still stutters

Compare the same moving scene at the same resolution, frame rate, codec and bitrate. A static desktop may legitimately send repeated or fewer frames. Begin with 1080p60 SDR, then change one variable.

| Statistic | What it helps distinguish |
| --- | --- |
| **Home → Frame rate** | Frames sent by the host. Repeated pictures can count toward this rate. |
| **Encode** (p95) | Slower conversion and encoding completions, including asynchronous encoder work. |
| **Host waits for drawing** (Nightjar's Debug overlay; `drawing_wait_*` in `stream timings`) | The part of the encoding time in which the encoder waited for the graphics card to draw the picture. Long, and named in the log, when the card is full. Usually a game does that: limit its frame rate or lower its graphics settings. A lower resolution helps too, also without a game. The encoder isn't slow then. |
| **RTX Video enhancement takes much of the time each picture has** (a warning on the stream; `enhancement_*` in `stream timings`) | RTX Video took more than half of the time each picture has for about 10 seconds. It is counted in the encoding time, but the encoder isn't slow. Lower its **Processing scale**, or turn it off for the app or device. **Stream details** show how much it takes now. The warning goes once that is less than 40%, or after a change of the frame rate no more than half. Rubylight never changes the setting itself. |
| **Host processing** | Moonlight's reported interval: from the capture and encode output tick to entry into packetization. Prepared-packet queueing and pacing are separate; asynchronous encode time is shown as **Encoder time**. |
| **Frame age** | Waiting from the capture or presentation timestamp until the host claims the frame. |
| **Present to sent** | New pictures, from Windows' present to the last packet sent: capture, the wait for the claim, encoding and sending. Compare this, not Moonlight's host latency, with another host's present-to-sent figure. |
| Moonlight's network and decoder statistics | Loss, jitter or client decoding delays after host processing. |

**A game below the stream's frame rate.** It can look uneven on a screen with a fixed refresh rate. Nightjar 8.1 on Android evens it out on a screen of up to about 60 Hz, with every **Frame pacing** except **Low latency** and **Ultra low latency**, while the game runs steadily at a half, a third or a quarter of the screen's rate, such as 30 fps on 60 Hz ([how it works](https://github.com/RamazanKara/nightjar/blob/main/docs/video-and-latency.md#games-at-30-fps-in-a-60-fps-stream)). On other devices it is shown as it comes, and so is one that swings around such a rate, as an emulator short of power does, or runs at another one, such as 40 fps in 60. A screen with a variable refresh rate helps in all these cases. Where Nightjar on Android evens games out, so does limiting the game to a rate that divides the screen's.

None of the host timings measures the complete input-to-screen delay. Smoothness also depends on distinct pictures arriving regularly. The [performance guide](performance.md) separates host timings, measured picture age, fresh-picture rate and arrival gaps.

If the problem starts when the GPU is fully occupied, compare with a lower game frame cap or lighter graphics settings. If client network loss rises, reduce the bitrate or compare a wired connection. If decoder time rises, reduce resolution or rate, or select another hardware-decoded codec. Keep the default capture and compute settings for the baseline; use capture and compute overrides only for a recorded comparison. The published measurements do not cover every GPU model or Wi-Fi connection.

**Only in a Windows 11 virtual machine, not on a normal PC**, a game can run far slower than the graphics card allows because of **Memory integrity**, which runs a second hypervisor inside the machine ([#249](https://github.com/RamazanKara/Rubylight/issues/249)).

1. In the virtual machine, open **System Information** and find **Virtualization-based security**. If it does not say **Running**, stop here: this is not the cause.
2. Know what you give up. Memory integrity keeps malicious or faulty drivers out of the Windows kernel. The machine is less protected for as long as it is off, and some games' anti-cheat asks for it.
3. Open **Windows Security → Device security → Core isolation details**, turn **Memory integrity** off and restart Windows.
4. Compare the same scene. If nothing changes, turn **Memory integrity** back on.

## The picture freezes while audio and input continue

**Try AV1 first** when the client decodes it in hardware, then HEVC.

On a Radeon, start from the default encoder settings: `amd_usage=ultralowlatency`, `amd_preanalysis=false` and `amd_split_frame=auto`. Use `amd_smart_access_video=disabled` while diagnosing a freeze. Install AMD's current Recommended driver for your card from [AMD's driver page](https://www.amd.com/en/support/download/drivers.html).

If the freeze returns, change one setting per reconnect (WGC against Desktop Duplication, then `gpu_compute_conversion` on against off) and note which one changes the result.

An exclusive-fullscreen game or emulator can stop Windows Graphics Capture's picture without an error, because WGC reads what Windows composes rather than what the display shows. On **Automatic**, when a streamed display has sent no picture for 2 seconds while such an app covers it, the host captures that display with Desktop Duplication and logs `an exclusive-fullscreen app is in front and no picture came; capturing the display with Desktop Duplication`. The switch also appears in `capture reopened after resource release` (`backend="ddx"`) and on the stream card, while `capture backend opened` still names the backend the stream started with. Desktop Duplication's timing and HDR can differ from WGC's. A named **Capture method** is never changed automatically, so **Windows Graphics Capture** is how you compare the two across reconnects; if the picture still stops on Automatic, set **Settings → Expert → Capture → Capture method** to **Desktop Duplication** before connecting and keep the log.

Send the host log **from `CLIENT CONNECTED` through `CLIENT DISCONNECTED`**, plus startup and probe failures and the client log around the failure time. The default **Information** log level already writes encoder settings, display setup and the 5-second `stream timings` lines. **Debug** (`min_log_level=debug`) adds GPU scheduling and probe details and applies right away. Keep whole lines, including their fields. In particular include:

- `stream configured`, `capture backend opened`, `compute queue ready for colour conversion` and, at debug level, `GPU process scheduling configured`.
- `AMF encoder settings`, `AMF split-frame encoding left to the driver` or `AMF split-frame encoding requested`, and every `AMF setting unavailable` or `AMF split-frame request not accepted` warning. The HEVC engine field should report `HevcNumOfHwInstances=1` on the reported hardware; send the actual value. Include `LowLatencyInternal`, `HevcInputQueueSize`, `HevcEnableEncoderSmartAccessVideo`, `HevcEnablePreAnalysis`, and, for AV1, `Av1InputQueueSize`, `Av1EnableEncoderSmartAccessVideo`, `Av1EnablePreAnalysis` and `Av1BPicturesPattern`. `?` means a property could not be read, not that it is disabled.
- `AMF SmartAccess Video disabled because forced low latency can reset the GPU` if an imported configuration triggered the guard.
- All `stream timings` lines, especially `fps`, `encode_p95_ms`, `encode_p99_ms`, `frame_age_p95_ms`, `present_to_sent_ms` and the `stage_*_ms` fields (mean, p95 and p99 of each stage), `drawing_wait_p95_ms`, `enhancement_p50_ms`, `send_interval_p99_ms`, `idr_requests`, `reference_invalidations` and `bitrate_kbps`, alongside Moonlight's network loss and decoder statistics.
- The `stream stutter report` line at the end of the stream: its `dominant`, `lost_ms`, per-stage `*_ms`, `late_pictures` and the `source_frames` against `repeated_frames` counts say which host stage took the time pictures lost, and whether the game itself presented fewer pictures than the stream. The network, the decoder and the display come after the last packet; for those, include the client's own stream-health report and overlay.
- Any `GPU device lost: DXGI_ERROR_DEVICE_REMOVED`, `GPU work did not finish within two seconds`, `capture copies stopped completing`, `Encoding failed (…); recreating the same encoder`, `Encoder output failed (…); recreating the same encoder`, `The encoder returned no frame for … ms; recreating the same encoder` or `Encoder recreation failed` lines. Include `AMF compute conversion unavailable (…); converting on the graphics queue` and `PyroWave compute conversion unavailable (…); converting on the graphics queue` if present.
- For PyroWave, include `optional codec probe` errors; for an OS or driver reset, include the matching Reliability Monitor or Windows event time and LiveKernelEvent code. A frozen picture with continuing `stream timings` and no recovery warning is useful evidence too.

## The picture freezes and the GPU resets during a stream

Windows logs a `LiveKernelEvent` 141 (VIDEO_ENGINE_TIMEOUT_DETECTED), and the Radeon may stay in Device Manager error Code 31 until a reboot. This is the AMD driver's video encoder hanging inside an encode call. Rubylight's stall watch then logs `stream thread stopped making progress` with `phase=encoding`; its GPU query probe may answer, or wait about 3 s while Windows resets the engine. About 34 s later the encode call returns `DXGI_ERROR_DEVICE_RESET`. No host process can end a call blocked in the kernel driver, and ending the stream does not stop the reset.

It can happen with H.264, HEVC and AV1, in SDR and HDR, with and without long-term references. The driver can then fail to bring the adapter back (live kernel events 193 and 1B0, Code 31).

If it happens on your PC:

- Reboot if the Radeon shows Code 31.
- Send the report the AMD Bug Report Tool offers after the reset; it carries the driver's own hang record, which only AMD can read.
- Keep the bitrate at what the link can carry, so the client needs fewer recovery keyframes. On Wi-Fi, use AV1 when the client decodes it: it recovers from loss with a small frame instead of a keyframe.
- Try AMD's current Recommended driver and report the driver version, the time of the `LiveKernelEvent` and the host log around it.

## The PC's graphics driver stopped responding

A game can hang the graphics card for the whole PC. The stream then shows its last picture, and so does the PC's own screen.

- **For up to 15 seconds Rubylight waits.** Windows often gets the card going again after about 10 seconds. The stream then usually continues by itself.
- **After 15 seconds the stream ends** and Nightjar shows "The PC's graphics driver stopped responding, so Rubylight ended the stream." Moonlight shows its general error for a problem on the PC.
- **A new stream starts once the card answers again.** Until then Nightjar and Moonlight show "The PC's graphics driver isn't responding." You don't have to restart Rubylight.

What to do:

1. Restart the game. If the PC's own screen stays frozen, restart the PC.
2. If it keeps happening in one game, look for a game update, take back any overclocking or undervolting of the graphics card, and install the card maker's current recommended driver.
3. For a report, send the host log from that stream. It has the lines `the GPU has not finished a trivial query`, `the graphics card answers nothing; the stream's encoder is left alone until it does` and, if the stream ended, `the graphics card has answered nothing for too long; ending the stream`. `stream teardown step timing` says which part of the stream's end had to wait for the driver.

## Monitors stay on, or the display layout does not return

Check **Settings → Picture → Streamed display → Monitor layout while streaming** and any app or device overrides. The **Extend** layouts keep physical displays on. A client can also request its own layout.

If the picture keeps going black for a few seconds with **Exclusive (monitors off)**, try **Extend (make stream primary)** for one stream. If that stops the blackouts, note the time of the affected stream and include the host log with your report. A monitor can return from standby or Windows can deactivate the virtual display, forcing another layout change.

In Exclusive, a monitor that comes on during a stream goes off again after about a second, also one you plug in or switch on yourself. A display that was connected but off when the stream started is left to you. Rubylight leaves a monitor on for the rest of the stream after its third qualifying return within five minutes. This limit applies during virtual display recovery too. Each monitor has its own count. Returns around the lock screen, a UAC prompt or a session switch have a grace period.

Check **On device disconnect**, **Display restore delay** and **Paused display timeout** (**Settings → Picture → After a stream**) against how long you want displays kept. An app or a retained remote-monitor session may still own a display after video disconnects.

**On device disconnect** is on **Restore after delay** by default, with a delay of three seconds. After a lost connection the displays wait up to a minute for the device to return, so monitors that were off can stay dark that long; they come back at once when you use the PC's keyboard or mouse. A **Display restore delay** you set yourself applies instead. With **Keep while paused**, **Paused display timeout** decides how long the display stays kept, or until the app closes. Exclusive layouts still restore after the delay, unless **Keep monitors off while paused** is on: then their monitors stay off for that time too. An **Emergency restore hotkey**, once you set one, brings them back at any time. The final stream restores the original displays even if you used Win+P to regain local access. With Keep while paused, non-exclusive layouts can be retained for reconnection and keep local layout changes while paused. Resuming a retained display reactivates it and reapplies the stream layout. A separate remote-monitor session keeps its monitor until it disconnects.

After sleep, the virtual-display driver keeps its adapter and monitor identities and recreates capture resources. If Windows marks the Rubylight driver as failed, a new stream or an active display's recovery can request a device restart. Recovery is limited to this driver, uses bounded connection retries, and allows three restarts with a one-minute cooldown. It does not enable a manually disabled device or restart Windows.

When all streams have ended, open **Advanced → Troubleshoot → Displays**. **Saved layout** says whether the current layout differs from the saved one. **Restore** applies the saved layout; **Save current layout** replaces it with the arrangement you have now. Saving, restoring and resetting are unavailable during a stream.

**Disconnect** beside **Virtual displays** stops every stream and removes the virtual displays Rubylight created. **Reset** beside **Display memory** forgets pending display changes that Rubylight would otherwise undo; it is not the same as restoring a layout. Record the problem before using either.

After an interrupted stream, Rubylight puts the old layout back on its own. It stops once you turn a monitor, move it or give it another resolution in Windows, and after a few tries when a monitor keeps refusing its old resolution. A change in the first seconds after the start can still be undone: make it again then.

The host guards against creating a virtual display waking a dormant monitor. If a monitor still turns on, report the client, chosen layout, active monitors and log time.

## A game hitches only in exclusive fullscreen

Update the virtual display driver first. Older ones listed 60 Hz beside the fast refresh, and an exclusive game could switch the virtual display to it: in a 60 fps stream pictures then get lost every few seconds. The current driver lists only the fast refresh. If it still happens, choose borderless in the game.

If a game insists on 60 Hz and doesn't start, or stays black, in fullscreen, use a 60 fps stream and choose **Virtual display refresh rate → Off (match stream rate)** on the tile you actually start. If you start Playnite and pick a game inside it, change Playnite's settings or launch the game's own tile directly. The game's settings apply when you start its tile. In the host log, check the first `virtual display mode applied` line for the session. With Off, a 60 fps stream should start near 60 Hz. If the hitch remains, send a support bundle with the time of a hitch and the game's resolution and fullscreen setting.

## Windows refuses the virtual display's requested mode

`virtual display mode not applied` reports the requested and actual resolution and refresh, the rates enumerated at that resolution, and the Windows error. `Windows refused the requested display mode (-2)` means `DISP_CHANGE_BADMODE`; it does not say why Windows excluded the mode. An empty `offered_hz` list means the host enumerated no modes at that resolution; the support log alone cannot tell filtering from an enumeration failure.

For VRR the host requests a 1000 Hz virtual display. The driver's EDID declares no separate vertical, horizontal or pixel-clock maximum that would rule out a mode such as 4K at 1000 Hz, and leaves mode support to IddCx ([#40](https://github.com/RamazanKara/Rubylight/issues/40)).

To capture Windows' reason, run [trace_display_modes.ps1](../rust/tests/trace_display_modes.ps1) in an administrator PowerShell, then start the failing stream during its 45-second capture. It uses a private, size-limited IddCx trace and does not change driver, display or service settings. Keep the resulting `IddCx.etl`, `environment.json` and a support bundle from the same reproduction. The WPP messages need matching Microsoft public symbols to decode; see [Microsoft's IddCx debugging guide](https://learn.microsoft.com/windows-hardware/drivers/display/indirect-display-debugging). Capture the failure before changing settings so the evidence describes the original problem.

## "Virtual display did not become active before the deadline"

Windows can leave a new virtual display switched off, typically because it recalls a layout saved for the other connected displays (two TVs in duplicate mode, for example). The host then switches it on after a second without changing the other displays, and logs `switched the new virtual display on beside the current displays`. If a launch still fails with this error, the error says whether Windows reported the display as connected; include that line and the log around it in the report.

## The PC crashes or restarts when a stream ends

If the whole PC shows a blue screen, freezes or restarts each time a stream ends, a driver of another program may not cope with the virtual keyboard and mouse being removed.

One known cause is **VirtualBox Guest Additions** on a real PC: their mouse driver, `VBoxMouse.sys`, crashes Windows when a mouse is removed. They are only meant for the inside of a virtual machine, where nothing changes. On a real PC, uninstall **Oracle VirtualBox Guest Additions** under Windows' installed apps and restart it. VirtualBox itself can stay. Until then, **Mouse driver mode** on **Automatic** uses Windows injection on such a PC, native touchpad gestures are off, and the stream card says so. Controllers on Automatic do not become a Steam Deck or a Steam Controller there, because both have a mouse in them. Don't delete `VBoxMouse.sys` by hand, or your real mouse may stop working.

If Guest Additions are not installed, open **Settings → Sound & controls** and change three settings:

1. **Keyboard → Keyboard driver mode**: **Windows injection**
2. **Mouse, pen and touch → Mouse driver mode**: **Windows injection**
3. **Mouse, pen and touch → Native touchpad gestures**: off

From the next stream on, Rubylight no longer connects a virtual keyboard, mouse or touchpad. A few games and anti-cheat programs ignore this kind of input; set those games back to the virtual devices on their own page. Controllers are not affected.

If it still crashes, please [report it](https://github.com/RamazanKara/Rubylight/issues) with the stop code from the blue screen and the support bundle.

## Audio cuts out or lags

Audio and video share the network path. On Wi-Fi, a video burst can fill the adapter's or access point's queue even when the average bitrate looks reasonable, and lost HEVC or AV1 frames can then require a larger recovery frame.

1. Lower the client's bitrate and compare the same scene. HEVC or AV1 is a better starting point for Wi-Fi than PyroWave. Compare a wired connection when possible.
2. A fast host Ethernet connection does not mean the client or the rest of the path can carry equally fast bursts. For a known constrained path, compare a fixed **Packet pacing** rate (`packet_pacing`, in kbps) below its capacity but above the stream's wire demand, including FEC. For example, `80000` is a reasonable comparison for a 40 Mbps stream with 20% FEC on a 100 Mbps path. This adds send time without lowering the picture bitrate. Save and reconnect, then compare the same scene and loss statistics. Explicit limits keep a 110% encoder-bitrate floor; they are not raised automatically for FEC.
   When keyframes themselves are lost on such a path, the picture freezes on every recovery. The host then paces the rest of the stream at twice the encoder bitrate and the stream card says so. A fixed limit avoids the first frozen moments too. Clients that report a Wi-Fi or cellular route, such as Nightjar, are paced adaptively from the first frame (**Packet pacing** on Automatic).
3. **Packet pacing** set to `always` is an alternative when the suitable rate is unknown. Choose Always instead of a fixed rate. It starts conservatively, then probes faster rates while video is active and control feedback is healthy; a confirmed loss during a probe restores the previous rate. Startup is slower, and probing can still lose packets. Automatic does not use it on a wired route, and a fixed rate replaces it. If loss continues, lower the client's bitrate too; pacing cannot create network capacity.

Compare Moonlight's loss statistics and the host log before and after. `reference_invalidations` counts reference-loss feedback separately from `idr_requests`; neither counts lost packets. PyroWave has no inter-frame references, so its recovery feedback does not force another encode or increase FEC. A steadily rising request counter alone does not establish Wi-Fi loss. [Capture and video](configuration.md#capture-and-video) has the pacing details, and the [transport record](../rust/performance/2026-10.md#october-7-pyrowave-recovery-feedback) the limits of the local tests.

## A controller or other input does nothing

Check the stream card in the console first.

- **"…its device permissions do not allow it"**: the device lacks that input permission. Devices paired after the first get the permissions chosen at pairing (**Watch only** has no input), or view-only permissions when no choice was made. On **Devices**, select **Settings** beside the device, tick **Controllers** (or Touch, Pen, Mouse, Keyboard) under **Custom permissions**, select **Save** and reconnect.
- **The stream card says nothing**: check that **Controller input** is on under **Settings → Sound & controls**, and in the settings of the device and of the game.
- **"Virtual gamepad driver unavailable"**: the virtual gamepad driver could not be opened. If **Home** shows "Controllers don't work in games", select **Set up again** there; otherwise run the installer again: it sets the driver up, unless its box behind **Options…** is clear.
- **"Virtual controllers need administrator rights…"**: a portable host was started without them. Close it and start it with **Run as administrator**. An installed Rubylight needs nothing.
- **"This Rubylight was started without administrator rights, so a stream with a controller can't start…"**: the same cause, on a device that has a controller and waits for it before the game starts. Start the host with **Run as administrator**, or install Rubylight.
- **"Xbox 360 (ViGEmBus) controller unavailable"** or **"DualShock 4 (ViGEmBus) controller unavailable"**: that controller type is chosen and ViGEmBus could not be opened. The installer doesn't bring it: install [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases), or choose another controller type.
- **"Xbox 360 (works without focus) controller unavailable"**: that controller type is chosen, but the installed gamepad driver is older and doesn't have it. Run the installer again with the gamepad driver selected, or choose another controller type.
- **"Games can't see controller 1: this Windows has no driver for Xbox One and Xbox Series controllers"**: usually Windows Server, which comes without that driver. Set **Virtual controller type** to **Xbox 360 (works without focus)** or **Automatic**, then reconnect. In Nightjar, the Control Center has a button for it during the stream. If the message says that the installed gamepad driver is too old, run the installer again with the gamepad driver selected first.
- **"Games can't see controller 1: Windows couldn't start its device"** or **"…didn't list its device"**: Rubylight made the controller, but Windows didn't bring it up within ten seconds. Reconnect, then restart the PC if that doesn't help. The number is the one Device Manager shows for the device.
- **An Xbox controller does nothing at the lock screen and in Windows' menus, but works in most games**: after a second Windows session has closed, for example the one behind "I forgot my PIN" or another person's, Windows can go on handing part of the controller's input to it. A Bluetooth controller, or one that Rubylight creates, is then silent in programs that use Raw Input too. Start a stream with a controller, or restart Rubylight: an installed Rubylight repairs this when it starts and before it creates a controller, and a controller that is already connected then works again at once. A portable host can't: restart the PC.
- **The controller works only while the game is the window in front**: Windows' Xbox drivers can limit controllers to that window. Choose **Xbox 360 (works without focus)** for that game or device ([Controllers](configuration.md#controllers)). If it still stops, the game itself pauses or ignores input in the background.

## The numeric keypad moves the pointer

Windows' **Mouse Keys** turn the numeric keypad into pointer controls. On a PC without a mouse, hosts up to 8.1.7 turned them on during a stream to keep the pointer visible, which also caught the keypad of the virtual keyboard. From 8.2.0, Rubylight does not turn Mouse Keys on while a stream uses the virtual keyboard. If you turned them on yourself, they stay on.

1. Update Rubylight and reconnect.
2. In Windows, open **Settings → Accessibility → Mouse** (Windows 10: **Ease of Access → Mouse**) and turn off **Mouse Keys** if you don't use them.
3. Check that **Keyboard driver mode** under **Settings → Sound & controls** is on **Automatic**, for the device and the game too. Without the virtual keyboard, for example with **Windows injection**, Rubylight can still use Mouse Keys to show the pointer on a PC without a mouse. It puts your own setting back after the stream.

If the keypad sends arrows and **Home** or **End** instead of digits, turn on Num Lock.

## Only LT and RT work in a game or menu

If the virtual Xbox controller works elsewhere but only its triggers work in a menu such as RetroBat, fully quit the menu and start it from Rubylight with the controller connected. [Xbox compatibility in SDL games](configuration.md#controllers) applies automatically for one to four virtual Xbox One or Xbox Series pads. If you connect after launch, choose **On** for that game and relaunch it. The game may recognize the pad as a new controller and ask you to map it again.

## reWASD or another tool doesn't see the virtual controller

Windows lists the standard pads as HID devices of a virtual driver, not as USB devices, and some tools only look for USB controllers. Choose **Xbox 360 (ViGEmBus)** or **DualShock 4 (ViGEmBus)** as the [controller type](configuration.md#controllers), with ViGEmBus installed: those pads are emulated USB devices. The DualShock 4 keeps the touchpad, motion and lightbar, so a tool's lightbar colour reaches the controller in your hand. If the tool still doesn't list it, open an issue naming the tool and its version.

## Steam shows two controllers

Some Steam builds list one virtual Xbox controller twice: Steam's SDL controller discovery races its XInput and GameInput backends for the same device. Start+Select may then open both Xbox Game Bar and Steam's keyboard. SDL has an [upstream fix](https://github.com/libsdl-org/SDL/commit/c4cfb739), and users report that the Steam beta, which includes it, lists the pad once; switch to it under Steam → Settings → Interface → Client Beta Participation until the stable client carries the fix.

Steam's `logs/controller.txt` shows each arrival. Rubylight uses ViGEmBus only when you choose Xbox 360 (ViGEmBus) or DualShock 4 (ViGEmBus) as the [controller type](configuration.md#controllers); otherwise an installed copy can be uninstalled.

## A DualSense keeps vibrating after Steam stops it

With the virtual DualSense from the virtual gamepad driver, Steam's rumble stop (after **Identify Controller**, for example) can be lost, because the driver reports it as the previous rumble. Until the driver is fixed, use one of these:

- Run the installer again, select **Install USB audio and haptics support** behind **Options…**, and choose **DualSense (USB/IP, waveform haptics)** as the [controller type](configuration.md#controllers). That DualSense stops when Steam stops it.
- Choose **DualShock 4** as the controller type.

## RPCS3 says a DualSense report has the wrong size

With its **DualSense** handler, RPCS3's log can say `hid_get_feature_report returned wrong size! Falling back to simple mode`. Windows tells it that the virtual DualSense filled the whole buffer, where a cabled one gives the length of its report. The driver can't change that number, and the report itself is complete. RPCS3 leaves simple mode again with the first input the controller sends and then reads its buttons, triggers and motion in full. If another program turns the controller away over this, choose **DualSense (USB/IP, waveform haptics)** as the [controller type](configuration.md#controllers): Windows sees that one as a USB controller and gives its own lengths. It needs the installer's **USB audio and haptics support**.

## Games show Xbox button prompts with a DualSense

With the DualSense [controller type](configuration.md#controllers), Windows sees a HID device with Sony's ID 054c:0ce6, and the host log says `virtual controller connected … profile="vhf_ds5"`. Games that read it directly can show PlayStation prompts; a game that understands only Xbox controllers can't see it at all. So a game that responds but shows Xbox prompts either reads the pad generically and defaults to Xbox icons, or something on the host has wrapped it as an Xbox controller. Check in this order:

- **Steam Input:** for a game started through Steam, Playnite launches of Steam games included, Steam Input hands a PlayStation pad to the game as a virtual Xbox 360 controller. Big Picture doesn't change that. Choose **Disable Steam Input** under the game's **Properties → Controller** in Steam: a game with its own DualSense support then sees the pad and switches prompts. A game without it stops seeing the controller; turn Steam Input back on for that one and pick the icon style in the game.
- **Other remappers:** DS4Windows, DSX or a similar tool on the host can add its own Xbox pad. During a stream, Windows' Game Controllers panel (`joy.cpl`) should list only **Wireless Controller**.
- **USB DualSense:** some games only treat a controller as a DualSense when it is a USB device, as a cabled one is. Run the installer again, select **Install USB audio and haptics support** behind **Options…**, then choose **DualSense (USB/IP, waveform haptics)** as the controller type. Windows then sees a USB DualSense with its audio interface. It works with any Moonlight client; waveform haptics need a client that sends them ([DualSense waveform haptics](dualsense-haptics.md)). Connect to Desktop first, wait for the controller, then start the game, and switch Windows' sound output back if it moves to the controller.
- **Order:** some games choose their prompts once, at launch. Connect the controller before starting the game.

If none of these help, the game shows PlayStation prompts only through its own Sony-specific path; its icon setting is then the way to change them.

## A Steam Deck has no gyro, trackpads or back grips

The host only follows what Moonlight announces when a controller connects. With Steam Input on for Moonlight, Steam on the Deck gives Moonlight a virtual pad, which has no gyro, trackpads or back grips. On the Deck, disable Steam Input in Moonlight's controller settings in Steam, then reconnect. The stream card says this when the paired device is named Steam Deck and its controller has no gyro. In Rubylight's logs, a Deck that Moonlight sees directly connects with `client_type=4`.

- **Steam on the host doesn't show a Steam Deck:** the host attaches one only with usbip-win2 installed and, with **Automatic**, only while Steam is running on the host when the controller connects; otherwise the log says `Steam is not running` and the Deck gets a virtual DualSense. The log line `Steam Deck controller attached through usbip-win2` names the usbip-win2 port, and `usbip.exe port` lists it. If the stream card says the attach failed, its message is usbip.exe's own.
- **No trackpads with Steam Input off:** Moonlight builds whose SDL predates SDL 3 do not read the Deck's trackpads, so they send none.
- **Back grips do nothing on the virtual pad:** choose what each grip presses under **Settings → Sound & controls → Steam Deck and back grips**; the virtual pads have no back buttons of their own. A Deck attached as a Steam Deck keeps its own grips, and Steam Input on the host decides what they do.
- **A Steam Deck controller left behind after a crash:** usbip-win2 detaches it when Rubylight's connection closes, then keeps trying to attach it again. `usbip.exe attach --stop-all` stops that. Attaching the controller needs a working loopback connection on the host.

See [Steam Deck](configuration.md#steam-deck).

## Playnite does not launch

Keep a Windows user signed in, turn on **Settings → Games → Playnite**, and check that the game starts in Playnite locally. If Rubylight cannot find a portable copy, leave Playnite open in that user's session when starting the stream.

On **Games**, check Playnite's plugin status. Use **Install plugin** or **Update plugin** if offered, fully exit and reopen Playnite, then try **Sync now**. Use the plugin bundled with Rubylight; a plugin taken from another streaming host may expect different host support. After a `Playnite CLI fallback requested` warning, check for a later `Playnite started the game` line. Without confirmation, end the stream manually.

Set **Log level** to **Debug** before reproducing so the log includes `Playnite plugin check` and the launch-pipe details. Send the failure time, installed or portable location, Desktop or Fullscreen mode, and the host log from `Playnite launch prepared` and `Playnite plugin check` through the pipe, startup, fallback or exit messages. Include any `Moonlight session launch failed`, `Playnite library sync failed`, `Playnite startup failed`, `Playnite did not confirm startup` or `Playnite game exit confirmed` lines. If available, include Playnite's `playnite.log` and the matching `%APPDATA%\Sunshine\logs\sunshine_playnite-*.log`.

## Quit game in Nightjar leaves a Playnite game running

Start with the [Playnite plugin checks](#playnite-does-not-launch) above, especially after switching hosts. Fully close Playnite, including its tray icon, and reopen it after updating the plugin. Start a game from its own synced tile or from **Playnite Fullscreen**. Starting it manually inside **Desktop** leaves it under your control.

In Playnite, check the selected **Play** action for a local game. A **File** action should point to the game executable. If the file path is relative, check its working directory. If a launcher starts the game, set the install directory to that game’s own folder. Avoid a shared folder containing other games.

Use **Quit game** on a fresh stream. The host log should show `Playnite started the game` with the expected executable or folder, then `stopping the application` with the game’s name. A successful library sync alone does not confirm a launch. If Rubylight kept a newer plugin and used the command line, it can still track a game started from its own tile when the plugin reports the matching game ID and full executable path. For **Playnite Fullscreen** or if the game stays open, fully exit Playnite, choose **Games → Install plugin** to replace the connector with Rubylight’s bundled version, reopen Playnite and choose **Sync now**. The [shutdown timeout](configuration.md#when-a-playnite-game-closes) only controls how long an identified game gets to close.

## RTSS does not start, or the game ignores the cap

Open **Settings → Picture → Integrations → Frame limiter** during the affected stream. Record **Configured**, **Active now**, the RTSS detection and running state, and **RTSS folder**. A missing tray icon alone does not show whether the limiter is active. **Active now** says **NVIDIA driver** where RTSS is missing and Rubylight has set the driver's frame limit instead ([its limits](configuration.md#the-nvidia-drivers-limit)). Restart a game that was already open when the stream began. If the game still ignores the limit, install RTSS or set one in the game.

In **Settings → Picture → Frame limiter**, check **Frame limiter**, **Custom frame rate limit** and **Virtual display refresh rate**. Choose **Always (physical and virtual)** for a cap on every stream, or **Off (never limit games)** to disable it. A custom cap of `0` follows the stream rate, including fractional values such as 59.94.

If RTSS shows the requested limit but the game still runs faster, compare the game’s frame rate with the cap. A verified profile write tells you which settings RTSS accepted. Only the game’s frame rate shows whether the cap took effect. If Automatic selected NVIDIA Reflex, try **Settings → Picture → RTSS → RTSS sync mode → Asynchronous**, save and reconnect to the same game. Setting it in Rubylight keeps your choice across streams. Check for game and device overrides if the mode changes again. Select **Automatic** to undo the test.

If detection fails, check **Settings → Picture → RTSS → RTSS install folder**. The folder must contain the RTSS executable and its hook library. If the log says RTSS requires administrator privileges, start RTSS as administrator before streaming or use Rubylight's installed service. If only one game ignores the limit, check that game's RTSS profile and include the game, graphics API, driver and sync mode in the report. The log line `RTSS frame limit applied and verified` names the RTSS version.

If RTSS keeps showing your previous limit during a stream, check whether Rubylight can reach an elevated RTSS instance. Use the installed service or run the portable host as administrator. RTSS 7.3.7 ignores edits to its settings file while running. Rubylight uses the RTSS interface to change the limit.

Rubylight restores limiter values after the last stream owning the limit disconnects, and a game keeping its display does not keep the cap active. If a cap remains, check for another pending or connected stream and keep the before, during and after values with the log.

## Nightjar cannot close a game or change Radeon settings

These need the **Host control** permission for that device, which is off until you turn it on. On **Devices**, select **Settings** beside the device, open **Custom permissions**, tick **Host control** under **Other**, and select **Save**. The same applies to NVIDIA driver settings on a host that streams with an NVIDIA graphics card. **Quit game** also needs the **Launch apps** permission ([host control](configuration.md#host-control-for-a-device)). Radeon changes also need the device to own a running or suspended session; a second device sees the session but cannot act on it.

If a Radeon setting is greyed out, its state says why: some need a one-time setup in AMD Software, and some the GPU or driver does not offer. If it says the driver is busy or ADLX did not load, try again later or update the Radeon driver. On NVIDIA the panel-wide reason is that NVAPI did not load; update the NVIDIA driver. An NVIDIA value set with a profile editor that the panel cannot put back shows as read only. A change from the client that was not put back after the session ended is logged in `butterpollo.log` with the setting's id and retried at the next host start. A setting you changed on the PC in the meantime is left as you set it ([how restore works](configuration.md#radeon-settings-with-restore)).

## Logs and a useful report

**Help → Log analysis** reads the newest part of the host log on the host itself and explains the encoder, capture, network and driver failures it recognises, each with how often and when it last happened and a link to its section here. It sends nothing anywhere.

**Help → Graphics card check** tries a few made-up streams on this PC's graphics card, for example when somebody asks how streaming runs on a card or driver. Close games, choose **Start the check** and wait about a minute; a stream that starts meanwhile ends it. The report names the graphics card, its driver, Windows, the encoder settings and, for each codec, whether every picture came back, how long one took, and whether keyframes, a lower bitrate and a repair after a loss worked. It stays on this PC until you copy or save it, and Rubylight forgets it when it ends. Names, addresses, folders and serial numbers it recognizes are left out; read it before you share it. The check measures the graphics card alone, without a game, the network or your device.

Use **Advanced → Logs → Download log** for the host log, or **Download support bundle** (on **Help** and **Logs**) for a ZIP with the host, service and setup logs and configuration diagnostics. The bundle replaces IP and MAC addresses, user names and folders, the PC's, devices' and games' names and secrets with marks such as `[lan-ip]`, `[user]` and `[device-1]`, and keeps error codes, GPU, driver, codec and timings. The newest crash memory dump comes only when you turn on **Include the crash memory dump**: a memory dump holds whatever Rubylight had in memory, which can't be redacted, so share it only with someone you trust. Review the contents before posting them publicly.

If Rubylight could still write a crash report, the next start writes one line into the host log: `an earlier Rubylight process crashed`, with the time, the error code, the module it happened in with its version, the place there, and the modules that had called it. The bundle therefore says where Rubylight crashed without the memory dump, and `diagnostics.json` in it repeats the newest crash of the last seven days. Home names the module too, until you dismiss it, and **Advanced → Troubleshoot → Crash reports** shows the details. `helper=true` marks a process Rubylight had started for one task, such as the check for NVIDIA's enhancements: Rubylight itself went on.

| File | Default location |
| --- | --- |
| Installed host log | `%PROGRAMDATA%\Butterpollo\config\logs\butterpollo.log` |
| Installed service log | `%PROGRAMDATA%\Butterpollo\config\logs\service.log` |
| Portable host log | `config\logs\butterpollo.log` beside `butterpollo.exe` when that `config` folder exists; otherwise `%LOCALAPPDATA%\ButterpolloRust\config\logs\butterpollo.log` |
| Setup log | `%TEMP%\butterpollo-setup-<timestamp>.log`; the last two runs are also in `%PROGRAMDATA%\Butterpollo\config\logs` as `setup.log` and `setup.log.1`. When a first installation fails under another administrator's account, setup leaves a copy every user can read at `%PROGRAMDATA%\Butterpollo\setup.log` |
| Driver repair log | `%PROGRAMDATA%\Butterpollo\config\logs\driver-repair.log` |

A custom `--config-dir` changes the profile location; `log_path` can override the host log path. The support-bundle download is named `butterpollo-support.zip`.

The release includes `tools\collect_environment.ps1`. From PowerShell in the installed or extracted package folder, collect read-only environment evidence with:

```powershell
.\tools\collect_environment.ps1 -InstallDirectory . -OutputFile "$env:TEMP\butterpollo-environment.json"
```

Choose a new output filename if that file already exists. The collector records Windows, GPU and driver, physical network-adapter counters, host version and hash, and service state. It does not start capture, change settings or upload anything. A source checkout has the same script at [`rust/tests/collect_environment.ps1`](../rust/tests/collect_environment.ps1).

For a display-specific report, `butterpollo.exe --diagnostics` prints the detected displays and virtual-driver status without starting a stream. In a portable or user context its driver-access result can differ from the installed service's.

**Help → Open a report** opens the form for a new [issue](https://github.com/RamazanKara/Rubylight/issues), with your version, system and graphics card filled in; everyone can read it once you submit it. Say what happened and when, name the device and its app, and drop the support bundle in: it holds the rest, such as the driver, the codec, the resolution and the settings. Include the environment report when the result seems hardware-specific. Never run a script or a file that somebody posts as a fix in a comment: some of those are malware, and our fixes always come as a new release.
