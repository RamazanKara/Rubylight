# Stream from a Linux PC

[Install Rubylight](linux-install.md) in the graphical session you want to stream. A desktop
stream uses the monitors and sound of that login. For a game that should have its own screen,
sound and controls, see [Gamescope](#gamescope). Both work with Moonlight and Nightjar.

## First start

Open **Rubylight** in the applications menu or run `rubylight-start` as the signed-in user.
Set a password at <https://localhost:47990> on the PC and choose **Devices → Pair a device**.
Scan the code with Nightjar or enter the PIN shown in Moonlight.

On a standalone compositor, run these commands from its startup hook after the display is ready.
Import only the variables the session sets. The service needs the compositor's socket to find
screens and windows.

```sh
systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
systemctl --user restart rubylight.service
```

Open **Desktop** first. Confirm the right screen, sound and pointer, then disconnect and
reconnect. See [first connection help](linux-install.md#if-the-first-connection-fails) if that fails.

## Choose what the client sees

| Source | How it works |
| --- | --- |
| Wayland desktop | Rubylight uses image copy or screencopy where available, Mutter on GNOME and KWin on Plasma. Plasma 6.6.3 or newer gives the smoothest picture; before, KWin paces pictures by a clock of its own, so a display above 60 Hz may be less even. The screen-sharing portal may ask you to select a screen locally. If KWin supplies the pictures, Rubylight uses the same timing through the portal as on a direct connection. |
| X11 desktop | A local X server supplies changed pictures through shared memory. Select a RandR output to limit capture to one monitor. |
| App window | Select **App window** in the game's capture settings. Rubylight follows a window belonging to the game. A launcher that exits early may need the executable name of the actual game. |
| Virtual display | Use a compositor's supported virtual output or the [optional display driver](linux-vdisplay-install.md). The driver is unnecessary for ordinary desktop capture and Gamescope. KDE Plasma before 6.6 makes virtual displays at 60 Hz only; for more, install the driver or stream a monitor of the PC. |

A window stream uses a native surface on Sway with foreign-toplevel identifiers and image
copy, a KWin window ID on supported Plasma sessions, or an XComposite pixmap on local X11.
On GNOME Wayland, a system installation can use the [optional GNOME Shell extension](../packaging/linux/gnome/README.md)
to identify windows on the current workspace for Mutter. You enable the extension yourself.
The compositor must expose the identity of the window and its owner. On X11, the server must
support Composite and X-Resource. Other desktops can still stream a screen or a game in Gamescope.

While a window starts, is minimised or is being replaced, the picture stays black. By default
the stream ends if the window closes and stays closed for five seconds. Choose a focus or
close action that shows the desktop only if the client may also see other apps. Pointer
coordinates follow the captured window when it moves. **Privacy curtain** can cover the
other monitors during a stream on X11 and on compositors with layer shell.

### A moving pointer on KDE Plasma

Plasma has only a few buffers for the pictures it shares, and a pointer that moves takes one like
a picture does. A game's picture that finds none free is lost. While the pointer moves, Rubylight
therefore copies each picture on the graphics card and gives Plasma its buffer back at once. While
the pointer rests or is hidden, as in a game that takes the mouse, it makes no copies.

Rubylight keeps Plasma's own buffers, and a game can lose pictures while the pointer moves:

- with NVIDIA's driver,
- when the encoder uses another graphics card than the desktop,
- with software encoding,
- when the graphics driver does not allow such a copy.

The host's log says which way a stream takes, and why, when the first pictures arrive.

### Stream a monitor that starts off

In **Settings → Picture → Streamed display**, pick the connector under **Physical display**.
A connector forced on with an EDID counts as physical here. Plasma, GNOME and desktops with
wlroots output management can list connected monitors even when they are off. Under
**Physical monitor action**, choose **Turn monitor on** or **Turn on and disable others**.
The host puts the layout back when the stream ends. Choose a physical display on the device
too if it normally requests a virtual one.

For a custom Plasma layout, run `kscreen-doctor -o` in the same login to get the connector
names and supported modes. Here the PC normally uses only DP-1. HDMI-A-1 is connected but off
and lists 2560×1440 at 120 Hz. Pick **HDMI-A-1** as the physical display, set **Physical monitor
action** to **Do nothing**, and add this pair to the game's preparation commands or to
**Settings → Games → Global prep commands**.

**Do** — run this in the foreground. With the default settings, Rubylight waits for the
named connector and its mode before it covers the desktop or starts the game.

```sh
kscreen-doctor output.HDMI-A-1.enable output.HDMI-A-1.mode.2560x1440@120 output.HDMI-A-1.primary output.DP-1.disable
```

**Undo**

```sh
kscreen-doctor output.DP-1.enable output.DP-1.primary output.HDMI-A-1.disable
```

Adapt both commands to your normal layout before saving. Name the EDID connector explicitly.
Automatic waits briefly for the layout to stop changing and can still see the old primary if
a script returns too soon. Rubylight waits up to ten seconds for a named display and starts
as soon as it settles. If the desktop confirms it is missing, the error lists the displays
it found. If the layout cannot be verified, the device gets a warning and capture tries the
requested screen at stream start. Completed commands are undone in reverse order on failure or when the app
ends. Disconnecting while the game stays open leaves its layout in place for resume.

## Gamescope

Install Gamescope or the Rubylight Gamescope package below, libei and XWayland. In **Settings → Games**, choose **Run games in a private
Gamescope display** to include future imports, or set it for one device. Choose **Always** or
**Never** under a game's **Display** settings to override that default. Desktop still streams the
desktop. For a custom entry, use
a command that stays alive until the game exits. Close any copy of its launcher already
running on the desktop. Launch it from the client. Rubylight gives the game a headless
display at the requested size and rate, and routes its sound and input to that session.
If the game is silent, desktop audio should stay out of the stream.

The optional Rubylight Gamescope package is built for Ubuntu, Debian, Fedora,
openSUSE Tumbleweed and Arch. Its packages appear in the downloads of each
[release](https://github.com/RamazanKara/Rubylight/releases/latest) once the
separate Gamescope job attaches them; `SHA256SUMS-gamescope` lists them. If a
package is not there yet, the release is still valid and that job can be
re-run. Install it once by hand: from then on it is
[updated together with Rubylight](linux-install.md#update). HDR and frame pacing need Vulkan loader 1.3.296 or newer; Ubuntu
24.04's 1.3.275 loader is older, so Vulkan games that use the system's loader
get neither. Steam games in a current Steam Runtime Sniper container
(2026-08-11 / pressure-vessel 0.20260326.0 or newer) bring their own. It can
follow the game's frame timing and keep fractional rates such as 59.94 Hz.
It also puts the mouse pointer into the picture, which the system's Gamescope leaves out of a
stream, and opens Steam Big Picture in full size.
[Build and package details](../packaging/gamescope/README.md). Rubylight uses
it automatically when installed. Keep system Gamescope installed for fallback
where available.
If the package is incomplete or does not get as far as opening its display
within 6 seconds, Rubylight logs the reason and tries system Gamescope once if
installed. To use
system Gamescope directly, choose **Settings → Games → App behavior → Gamescope to use →
The system’s Gamescope**. It counts from the next game start. `RUBYLIGHT_GAMESCOPE=0` in the
host's environment still does the same and wins over the setting; any other value there means
Automatic.
For HDR, enable HDR on the client before starting
the game. The game needs a compatible Vulkan layer and the capture path must
negotiate 10-bit BT.2020 PQ buffers.

A Steam game from the library starts there with Steam's desktop client, whose own questions
show in the stream too. For Steam’s controller interface choose the built-in Steam Big Picture entry.
The picture is black until the first window opens. Without the controller interface, a window
that opens later comes to the front, so close a chat or news window of Steam to get back to the
game.

For two Steam accounts at once, install native Steam, Bubblewrap and `dbus-run-session`.
Set **Steam profile for Gamescope** on the device or game, then open Steam Big Picture with
that profile to sign in and install games. Only private Steam launches use the profile.
Each name gets its own home under `~/.rubylight-steam-profiles/`. Use different names to keep
logins and saves separate. Anyone allowed to start that profile can use its saved login.
The desktop's Steam stays open even if automatic closing is on. Flatpak Steam and sharing
the desktop library or its game file overrides are unsupported. Profiles separate data for
the same Linux user, who can still access every profile. Input devices accessible to that
user are shared. Controllers at the PC and in the stream may control either game.

The owner can invite a paired device to the running game, control its input permissions
and revoke access. **Continue Here** moves the game to another device. The guest uses
the existing screen and game audio. Changing the guest's speaker preference leaves
playback on the PC under the owner's control.

The game gets the sound layout of the device or browser that starts it: stereo, 5.1 or 7.1. It
keeps that layout until it ends, and a device with another one hears it mixed to its own. To change
the layout, or to turn on headphone surround for a game started without it, end the game and start
it from that device.

Gamescope runs as the signed-in user. It provides no separate account or filesystem
isolation. Controllers and the virtual microphone are visible to other apps in the
account. Windows background games and Nucleus Co-op require a Windows host.

## Game Mode

On SteamOS, **Desktop** streams Game Mode's screen: Steam's interface, the game and the quick access
menu, with sound, controllers, keyboard and mouse. The picture has the display's own resolution and
refresh rate, and Rubylight scales it for your device.

- It is the PC's own screen, which people at the PC see too. Virtual displays, scaling and rotation are
  for Desktop Mode.
- HDR games stream in SDR, and the stream has no mouse pointer.
- Game Mode only brings what Steam starts to the front. Add another program to Steam first, or
  stream it from Desktop Mode.
- Touch and a stylus act as a mouse. Desktop Mode takes them as they are.
- From 8.2.0, an optional Decky Loader plugin [manages the host from Quick Access](#manage-the-host-from-quick-access).

Switching between Game Mode and Desktop Mode ends the login, and the stream with it. Connect again when
the other mode is up.

### Manage the host from Quick Access

The optional Rubylight plugin for [Decky Loader](https://decky.xyz/) puts this PC's host into the Quick Access menu:

- See whether Rubylight runs, who is streaming and in which format. **Disconnect viewer** ends that device's
  streams. It stays paired, and the game keeps running.
- Pair a device by its PIN or with a QR code for Nightjar.
- Start, stop or restart the host's user service. Stopping or restarting ends every stream.

The plugin belongs on the PC that runs the games and starts no streams itself. To play from a Steam Deck,
use [Nightjar's own plugin](../client/docs/steam-deck.md#decky-loader-plugin) there.
[Install the plugin](linux-install.md#decky-loader-plugin) from the release's `rubylight-decky.zip`.

<a id="work"></a>

## Second desktop

Open **Second desktop** in the console to give a paired Nightjar device its own offline
desktop. The person at the PC can keep using the normal desktop. Pairing for games
gives the device no access to the second desktop.

1. [Install the second desktop packages](linux-install.md#optional-features). Sign in at
   the PC. second desktop checks that it can start a private X server and close it cleanly
   before accepting connections.
2. Select **Desktop** for keyboard and mouse control. Approve native executables
   using absolute paths, for example `/usr/bin/xterm`, without arguments.
   Individual application windows can be viewed separately. Linux input goes
   only to the whole private desktop.
3. In **Device access**, select **Edit access**. Choose **View**, **Control**,
   **Full access** or **Custom**, then **Save access**. In Nightjar choose **Second desktop**, connect and open an app.
   the second desktop uses a separate TCP port, normally `55421`. A browser guest needs an
   invitation. To allow control, approve the visit on the PC with **F8** on a
   physical keyboard. This requires SDL 3 and access to that keyboard.
4. Save files in `~/Documents` inside Second desktop. Choose **Leave** to keep apps running.
   **End second desktop** closes them. Only Documents survives the desktop closing or Rubylight
   stopping. It lives in `Work Documents` in the host's settings directory.

Locking the PC disconnects devices from the second desktop, and the apps keep running. A
permitted device can open Second desktop again at once, also while the PC is still locked.
Only a device that needs approval at the PC waits for the unlock. A lock that the
desktop starts by itself after a while without input disconnects nobody, and neither
does a lock from afar when the PC had no input in the 10 seconds before. To stay
connected in any case, turn off **Disconnect on PC lock** under **Idle policy**.

Rubylight learns of a lock from the desktop's screen saver service or the login's
`LockedHint`, which KDE Plasma and GNOME set. Lockers such as swaylock set neither.
With those, run this command from the script that locks the screen, and again with
`false` after unlocking.

```sh
busctl call org.freedesktop.login1 /org/freedesktop/login1/session/auto \
  org.freedesktop.login1.Session SetLockedHint b true
```

If a desktop doesn't report how long the PC was unused, every lock counts as yours.

A clipboard upload goes to Work Documents. Copying a file back requires permission
to read both files and the clipboard, and an approved shared folder covering the file.
To let a device browse a directory on the PC, add that directory as a shared folder.
Review write access separately. Shared folders remain outside the desktop unless
they are part of Work Documents.

The private desktop runs under your Linux account in separate namespaces with its
own display, clipboard and optional PipeWire graph. It has no network connection, no
access to the rest of your home directory and no physical device but the graphics card. Use
trusted apps.
An approved terminal can run other tools installed under `/usr`.

Second desktop starts at 1920 × 1080 and 60 fps, with a single SDR screen at 100% scale. Choose
up to 3840 × 2160 and 120 fps under **Resolution** and **Frame rate** in the Second desktop setup, or **Match device** for the size
of the screen you connect from.
The desktop opens at that size. While connected, each dimension can be an even number
from 240 to 3840 pixels, and the second desktop fits the screen into the chosen resolution. Reduce a
large window before shrinking the desktop. Pen and security key forwarding are
unavailable in Linux second desktop.

The graphics card draws the desktop and encodes its stream as H.264, the card and the
**Encoder** being those in **Settings**. the second desktop's programs reach that card's render node and,
with NVIDIA's driver, `nvidia-uvm`, `nvidiactl` and the card's own node: they can draw and compute
with it, but have no node that shows or changes a screen. They share the card with your desktop
and games, so a program that overloads or hangs it can disturb those too.
Before each start a sandbox of its own tries the card. What doesn't work there, the processor does.
Second desktop opens all the same, and Rubylight's start page says why:

- Without Xwayland 23.1 or later, or with a driver it can't draw with, the processor draws the
  desktop and the card encodes. On NVIDIA this needs the driver's `nvidia-drm.modeset=1`.
- Without a card that encodes H.264, the processor does everything. 4K at 120 fps then needs a
  fast one with at least eight cores; the second desktop sends fewer pictures where it can't keep up.
- With **Software** chosen as the encoder, the second desktop leaves the card alone.
- When the encoder fails or gives no answer for five seconds while the second desktop is open, that window goes on
  with the processor. When the X server crashes or gives no answer for eight seconds, for example after
  the card was reset, the second desktop ends with its programs. Until Rubylight restarts, the processor then draws.

## Picture and latency

- Wherever the desktop hands its pictures over on the graphics card (DMA-BUF), they stay there
  until they are encoded.

- To lock the stream to the device’s requested fps, choose **Settings → Picture → Frame pacing
  → Constant frame rate → Constant**. The host repeats pictures on a still desktop and in
  slower games, using more bandwidth and power. **Automatic** saves both when nothing moves.
  When the picture, pointer, menus and colours stay the same, the encoder can use the
  previous conversion again as soon as the codec releases it.

- PyroWave keeps up when a game fills the card: the system package encodes it in
  a small worker of its own, whose GPU work goes before the game's. The game then
  draws fewer frames, because the stream really gets its pictures. Only that worker
  gets `CAP_SYS_NICE`, and it drops the capability once the GPU is open. It takes
  the pictures the desktop hands over on the graphics card (DMA-BUF). Where it
  cannot start or the pictures come another way, the host encodes as before. To give the game
  those frames back, choose **Settings → Expert → Encoder → GPU priority of the stream → Normal**.
  **High** also asks for the higher priority inside the host itself, for drivers that give it to
  everybody. VA-API and NVENC keep their own priorities. A change counts from the next stream.
  `RUBYLIGHT_GPU_PRIORITY=normal` or `high` in the host's environment still works and wins over
  the setting.

- Choose a GPU with VA-API on AMD or Intel, or NVENC on NVIDIA. For CPU encoding,
  choose **Software** explicitly. Automatic reports an unavailable hardware encoder.
  **Static area sharpening** works with 8-bit H.264 in software. It checks the encoder's
  treatment of static and moving regions before applying the setting.
- When the bitrate changes during a VA-API stream, the packages' own FFmpeg gives the graphics card the new
  rate with the next ordinary picture, in H.264, HEVC and AV1. No keyframe is needed, so a slower link gets no
  extra burst of data and small changes apply too. With a distribution's FFmpeg, as in a package you
  [built on Arch](linux-install.md#build-it-yourself), and with NVENC, a new rate starts the encoder over with a
  keyframe. Changes of less than a tenth wait there for the next keyframe.
- To keep older decoders playing during long HEVC streams, the host sends a keyframe
  at least every 30,000 pictures. It prefers a repeated picture in the last 600.
- For software HEVC, Balanced gives rate control two frames’ worth of bits to
  keep motion closer to the target bitrate. This can make keyframes larger.
  The encoder still processes one frame at a time.
- For software AV1, Balanced uses speed 9. With eight encoder threads and at
  least 512 pixels in each dimension, it divides the picture into eight tiles.
  The first picture can take longer on sharp edges. Choose **Settings → Picture
  → Preset → Lowest latency** for AV1 speed 10 and a one-frame HEVC buffer.
- The capture log names the protocol and whether pictures pass directly to the GPU or
  through shared memory. For high refresh rates leave some GPU time for capture and encoding.
  On Sway and other wlroots desktops, a turned or mirrored monitor goes through shared memory.
- On AMD the host checks that the driver supports the requested codec and size.
  If the first direct encode fails cleanly, the host can try shared memory during the
  same launch. Each affected stream shows a notice and keeps using the selected
  GPU. If the driver was only busy, the next stream tries direct capture again.
- After two seconds of continuous polling without a picture, Rubylight stops streams
  on the affected AMD card. Check the system log for a graphics driver reset. On a
  Radeon 780M the kernel can report `vcn_unified_0 timeout`. A driver that crashed
  during a stream can leave the card paused on the next launch too. A codec
  check that crashes or hangs also pauses that card. You can still select
  another card or use software encoding. If the pause prevented the startup
  check, Rubylight checks your new choice once the host is idle.
- If Linux gives a replacement graphics card the same device number as a
  paused card, restart Rubylight and choose **Try again** if Home still shows
  the pause.
- Close any other copy of Rubylight using the same profile. When the driver responds
  again, choose **Try again** on Home. If the card stays paused, restart the PC.
  Without the console, the same retry is available through the
  [host API](api.md#authentication). Use your administrator name and a trusted
  host certificate. The command asks for your password.

  ```sh
  curl --fail-with-body --user YOUR_ADMIN_NAME --cacert /path/to/host-certificate.pem \
    --json '{"code":"encoder_crash_amd","retry":true}' https://localhost:47990/api/warnings/dismiss
  ```

- AV1 is unavailable on **AMD Radeon 8050S/8060S (PCI 1002:1586)**. The current Mesa driver can
  reset the GPU there. Use HEVC or H.264.
- For a 64-bit Vulkan game, including compatible Proton and Wine games, the host can
  pass a frame cap to its Vulkan layer. A Steam that is already open
  starts games without it, even when the client launches them. Use
  `RUBYLIGHT_LIMITER=1 %command%` in the game's launch options then; **Settings → Picture →
  Frame limiter** has it ready to copy. Set
  `DISABLE_RUBYLIGHT_LIMITER=1` for games with their own limiter. Use the game's controls
  with OpenGL, 32-bit games and containers that cannot see the layer.

## Input and audio

PipeWire, its PulseAudio compatibility service and a session manager provide sound.
Set **Audio source** to **Game only (stereo)** to follow the launched game and its child processes. Rubylight
mixes up to 32 simultaneous playback streams and sends silence while the game is quiet.
Check the selected output and the game's own audio destination if only one app is silent.

Enable **Full-screen pairing PIN prompt** to pair from the couch. It requires SDL 3,
an unlocked desktop and a local request while idle. The console works without SDL 3.
A desktop with a system tray can also open the console from the Rubylight icon.

For kernel input, the active local graphical session on the primary seat needs access to
`/dev/uinput` and `/dev/uhid`. The package installs and reapplies udev rules. See
[input access](linux-install.md#first-launch) if a controller is missing, and
[private games before sign-in](linux-install.md#private-games-before-sign-in) for controllers without a login. Switching users revokes virtual input and ends the session. A compositor
can also handle input scoped to its own display. While Plasma assigns a touch screen or
pen to the streamed display, Rubylight maps contacts across the desktop and keeps
processing other input.

Desktop automation has separate [computer-use permissions](linux-mcp.md).

## Recovery

- Read **Logs** in the console or run `journalctl --user -u rubylight.service -b`.
  Remove device names, network addresses and account information before sharing logs.
- If the monitor layout changed after a crash, restart the user service so it can restore
  the saved layout. You can also use your desktop's display settings.
- If a virtual display persists, close its owner and wait for the grace period. See
  [virtual display installation and removal](linux-vdisplay-install.md) before changing
  kernel modules. To recover a machine that boots without a picture after installing the
  driver, use `module_blacklist=rubylight_vdisplay` on the kernel command line.

## Verification

A source checkout uses the same Rust checks as the Linux CI job.

```sh
python3 tools/dev.py check --local --paths Cargo.toml
```

[Linux stream checks](../tests/linux/) use a separate profile and record the
test host, process and ports in a run manifest. Run them in a disposable session
with its own compositor, PipeWire server, input devices and network namespace.
The software path works without a render node. Keep the installed host idle.

To check Linux second desktop, build the [Linux console and host](linux-install.md) and run
the following from the checkout. The first command prints the path to the test
executable. The smoke check uses Bubblewrap, a private desktop and a test login
service. Install the second desktop dependencies including xterm, plus Sway, pactl, dbus-run-session,
and the system Python packages requests, dbus-python and PyGObject.

```sh
python3 tools/dev.py cargo -- test --locked -p rubylight-interop --test workstation_interop --no-run
tests/linux/work.sh /path/to/host /path/to/workstation_interop-HASH
```

See the [release-build measurements](../rust/PERFORMANCE.md#december-24-linux-host-integration)
for latency, pacing and CPU use, including the limits of the hardware results.
