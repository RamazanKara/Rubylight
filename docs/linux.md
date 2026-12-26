# Stream from a Linux PC

[Install Rubylight](linux-install.md) in the graphical session you want to stream. A desktop
stream uses the monitors and sound of that login. For a game that should have its own screen,
sound and controls, see [Gamescope](#gamescope). Both work with Moonlight and Nightjar.

## First start

Open **Rubylight** in the applications menu or run `rubylight-start` as the signed-in user.
Set a password in the console, normally at <https://localhost:47990>, then open **Devices**
and pair the client with its four-digit PIN. Keep the administration console on the host.

On a standalone compositor, run these commands from its startup hook after the display is ready.
Import only the variables the session sets. The service needs the compositor's socket to find
screens and windows.

```sh
systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
systemctl --user restart rubylight.service
```

Open **Desktop** first. Confirm the right screen, sound and pointer, then disconnect and
reconnect. For discovery and connection problems, see [Troubleshooting](troubleshooting.md#moonlight-cannot-find-or-pair-with-the-pc).

## Choose what the client sees

| Source | How it works |
| --- | --- |
| Wayland desktop | Rubylight uses image copy or screencopy where available, Mutter on GNOME and KWin on Plasma. Plasma 6.6.3 or newer gives the smoothest picture; before, KWin paces pictures by a clock of its own, so a display above 60 Hz may be less even. The screen-sharing portal may ask you to select a screen locally. |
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

## Gamescope

Install Gamescope, libei and XWayland. In the console, enable Gamescope on an app with
a command that stays alive until the game exits. Close any copy of its launcher already
running on the desktop. Launch it from the client. Rubylight gives the game a headless
display at the requested size and rate, and routes its sound and input to that session.
If the game is silent, desktop audio should stay out of the stream.

A Steam game from the library starts there with Steam's desktop client, whose own questions
show in the stream too. For Steam's controller interface add an app with `steam -gamepadui`.
The picture is black until the first window opens. Without the controller interface, a window
that opens later comes to the front, so close a chat or news window of Steam to get back to the
game.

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

Switching between Game Mode and Desktop Mode ends the login, and the stream with it. Connect again when
the other mode is up.

## Work

Open **Workstations** in the console to give a paired Nightjar device its own offline
desktop. The person at the PC can keep using the normal desktop. Pairing for games
gives the device no access to Work.

1. [Install the Work packages](linux-install.md#optional-features). Sign in at
   the PC. Work checks that it can start a private X server and close it cleanly
   before accepting connections.
2. Select **Desktop** for keyboard and mouse control. Approve native executables
   using absolute paths, for example `/usr/bin/xterm`, without arguments.
   Individual application windows can be viewed separately. Linux input goes
   only to the whole private desktop.
3. Grant access per device. Enable sound, microphone, terminal, clipboard and file
   access only as needed. In Nightjar choose **Work**, connect and open an app.
   Work uses a separate TCP port, normally `55421`. A browser guest needs an
   invitation. To allow control, approve the visit on the PC with **F8** on a
   physical keyboard. This requires SDL 3 and access to that keyboard.
4. Save files in `~/Documents` inside Work. Disconnect to leave apps running.
   **End** closes them. Only Documents survives the desktop closing or Rubylight
   stopping. It lives in `Work Documents` in the host's settings directory.

Locking the PC disconnects devices from Work, and the apps keep running. A
permitted device can open Work again at once, also while the PC is still locked.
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

Work starts at 1920 × 1080 and 60 fps, with a single SDR screen at 100% scale. Choose
up to 3840 × 2160 and 120 fps under **Resolution** and **Frame rate** in the Work setup, or **Match device** for the size
of the screen you connect from.
The desktop opens at that size. While connected, each dimension can be an even number
from 240 to 3840 pixels, and Work fits the screen into the chosen resolution. Reduce a
large window before shrinking the desktop. Pen and security key forwarding are
unavailable in Linux Work.

The graphics card draws the desktop and encodes its stream as H.264, the card and the
**Encoder** being those in **Settings**. Work's programs reach that card's render node and,
with NVIDIA's driver, `nvidia-uvm`, `nvidiactl` and the card's own node: they can draw and compute
with it, but have no node that shows or changes a screen. They share the card with your desktop
and games, so a program that overloads or hangs it can disturb those too.
Before each start a sandbox of its own tries the card. What doesn't work there, the processor does.
Work opens all the same, and Rubylight's start page says why:

- Without Xwayland 23.1 or later, or with a driver it can't draw with, the processor draws the
  desktop and the card encodes. On NVIDIA this needs the driver's `nvidia-drm.modeset=1`.
- Without a card that encodes H.264, the processor does everything. 4K at 120 fps then needs a
  fast one with at least eight cores; Work sends fewer pictures where it can't keep up.
- With **Software** chosen as the encoder, Work leaves the card alone.
- When the encoder fails or gives no answer for five seconds while Work is open, that window goes on
  with the processor. When the X server crashes or gives no answer for eight seconds, for example after
  the card was reset, Work ends with its programs. Until Rubylight restarts, the processor then draws.

## Picture and latency

- Choose a GPU with VA-API on AMD or Intel, or NVENC on NVIDIA. For CPU encoding,
  choose **Software** explicitly. Automatic reports an unavailable hardware encoder.
  **Static area sharpening** works with 8-bit H.264 in software. It checks the encoder's
  treatment of static and moving regions before applying the setting.
- The capture log names the protocol and whether pictures pass directly to the GPU or
  through shared memory. For high refresh rates leave some GPU time for capture and encoding.
  On Sway and other wlroots desktops, a turned or mirrored monitor goes through shared memory.
- AV1 is unavailable on **AMD Radeon 8050S/8060S (PCI 1002:1586)**. The current Mesa driver can
  reset the GPU there. Use HEVC or H.264.
- For a 64-bit Vulkan game, including compatible Proton and Wine games, the host can
  pass a frame cap to its Vulkan layer. When Steam is already open, use
  `RUBYLIGHT_LIMITER=1 %command%` in the game's launch options. Set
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
`/dev/uinput` and `/dev/uhid`. The package provides udev rules. Sign in again after
installing them. Switching users revokes virtual input and ends the session. A compositor
can also handle input scoped to its own display.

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

To check Linux Work, build the [Linux console and host](linux-install.md) and run
the following from the checkout. The first command prints the path to the test
executable. The smoke check uses Bubblewrap, a private desktop and a test login
service. Install the Work dependencies including xterm, plus Sway, pactl, dbus-run-session,
and the system Python packages requests, dbus-python and PyGObject.

```sh
python3 tools/dev.py cargo -- test --locked -p rubylight-interop --test workstation_interop --no-run
tests/linux/work.sh /path/to/host /path/to/workstation_interop-HASH
```

See the [release-build measurements](../rust/PERFORMANCE.md#december-24-linux-host-integration)
for latency, pacing and CPU use, including the limits of the hardware results.
