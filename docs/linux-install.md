# Install Rubylight on Linux

Run this in a terminal, as the user whose desktop you want to stream:

```sh
curl -fsSL https://rubylight.de/install.sh | sh
```

It downloads the package for your distribution from the
[newest release](https://github.com/RamazanKara/Rubylight/releases/latest), checks it, installs it with
your package manager and opens the console in your browser. The browser warns once, because the page
comes from your own PC: choose **Advanced**, then continue to localhost. Set a password there and pair
your device. From then on Rubylight starts with your desktop.

The same command updates an installed copy. [Read the script](../packaging/linux/install.sh) first if you
like: it is short.

| Distribution | Package |
| --- | --- |
| Debian 13, Ubuntu 24.04 or newer, and what builds on them (Linux Mint 22, Pop!_OS 24.04) | `rubylight-<version>-linux-x86_64.deb` |
| Fedora 40 or newer, Nobara, Bazzite, openSUSE Tumbleweed | `rubylight-<version>-linux-x86_64.rpm` |
| Arch Linux, CachyOS, EndeavourOS, Manjaro | `rubylight-<version>-linux-x86_64.pkg.tar.zst` |
| SteamOS 3.8 or newer | The same file, [in your home folder](#steamos) |
| NixOS | [The flake](linux-nixos.md) |

You need a 64-bit Intel or AMD processor and a desktop with PipeWire, which these distributions
have. On Bazzite, Silverblue and other image-based systems, restart the PC after installation.
If Steam starts in Game Mode, switch to Desktop Mode and open **Rubylight** there once.

To install by hand, download the package from the release page and run one of these:

```sh
sudo apt install ./rubylight-*-linux-x86_64.deb
sudo dnf install ./rubylight-*-linux-x86_64.rpm
sudo zypper install --allow-unsigned-rpm ./rubylight-*-linux-x86_64.rpm
sudo pacman -U rubylight-*-linux-x86_64.pkg.tar.zst
```

The package brings its own FFmpeg and x264. Hardware encoding uses your graphics driver: Mesa for AMD,
`intel-media-driver` for Intel, NVIDIA's own driver for NVIDIA. Fedora and openSUSE leave H.264 and
HEVC out of their Mesa. On Fedora, get it from [RPM Fusion](https://rpmfusion.org/Howto/Multimedia)
(`mesa-va-drivers-freeworld`).

## SteamOS

Switch to Desktop Mode, open Konsole and run the command from the top of this page. SteamOS keeps its
system read-only, so Rubylight goes to `~/.local/lib/rubylight`: without a password, and a SteamOS
update leaves it alone. Set the console's password there. From then on Rubylight also starts with
Game Mode. [What a Game Mode stream shows](linux.md#game-mode) is in the guide.

To manage the host without leaving Game Mode, add the optional [Decky Loader plugin](#decky-loader-plugin).

Your devices' controllers arrive as Xbox controllers. To let PlayStation and Nintendo controllers keep
their motion sensors, touchpads and own buttons, run this once:

```sh
~/.local/bin/rubylight-home controllers
```

It lists the three files it adds to `/etc` before it asks for your password. SteamOS sets none: choose one
with `passwd` first.

[Update](#update) from the console as on any other PC. The version before stays on the disk:

```sh
~/.local/bin/rubylight-home back    # return to it
~/.local/bin/rubylight-home remove  # remove Rubylight; settings and pairings stay
```

A private second desktop needs `openbox` and `Xvfb`, which SteamOS doesn't have.

## Decky Loader plugin

This optional plugin manages the Rubylight host on this PC from Quick Access
([what it does](linux.md#manage-the-host-from-quick-access)). It doesn't start streams. Releases from 8.2.0
carry it beside the Linux packages as `rubylight-decky.zip`, with its checksum in `SHA256SUMS-linux`.

1. Install Rubylight and set the console's password first, in Desktop Mode.
2. Install [Decky Loader](https://decky.xyz/) and turn on **Developer mode** in its settings.
3. Under **Developer → Install Plugin from URL**, enter this address:

   ```
   https://github.com/RamazanKara/Rubylight/releases/latest/download/rubylight-decky.zip
   ```

4. In Game Mode, open **Quick Access → Decky → Rubylight** and sign in with the console's username and password.

The [plugin's guide](../rust/decky/README.md) covers pairing, its permissions and what to check when the panel
can't connect.

## First launch

Choose **Rubylight** in the applications menu or run `rubylight-start`. It
starts the user service and opens the configured console, normally
<https://localhost:47990>. Create your account on the PC. With both devices on the
same network, choose **Devices → Pair a device**. Scan the code in Nightjar, or select
the PC in Moonlight and enter its four-digit PIN in the console. Open **Desktop** on
the client and accept any screen-sharing prompt on the PC.

The first launch also makes Rubylight start with your desktop. To stop that, run
`systemctl --user disable rubylight.service`; it stays off until you run the same with `enable`.

For standalone compositors, see [session startup](linux.md#first-start).
Run `rubylight` in a terminal for foreground operation after stopping the unit.
The host runs as the signed-in user. Settings and pairings live under
`$XDG_CONFIG_HOME/rubylight` (normally `~/.config/rubylight`), data under
`$XDG_DATA_HOME/rubylight` (normally `~/.local/share/rubylight`).

The package loads `uinput` and `uhid`, at boot too. Its udev rules
grant device access to the active local seat. If input is unavailable after
installation, check `loginctl session-status` from the local desktop. With an active seat
and the system package installed, reload just these devices without signing out:

```sh
sudo modprobe -a uinput uhid && sudo udevadm control --reload && sudo udevadm trigger --action=add --name-match=uinput --name-match=uhid && sudo udevadm settle --timeout=10
```

### If the first connection fails

- **No console** — run `journalctl --user -u rubylight.service -b -n 30`. If the user service manager
  is unavailable, run `rubylight` in a terminal in your desktop session to see startup errors.
- **The browser asks for a username and password in a window of its own** — that is another host on this
  PC, such as Sunshine, which uses the same address. Open **Rubylight** from the applications menu
  instead: beside another host, its first start takes ports of its own (from 48584) and opens the
  right page. `ss -ltnp 'sport = :47990'` shows who has the usual port.
- **The device cannot find the PC** — try its local address and check the console’s
  firewall warning. On a trusted network with the default ports, the streaming ports
  are TCP 47984, 47989 and 48010 and UDP 47998–48000. The admin console can stay local.
  For ufw use `sudo ufw allow 47984,47989,48010/tcp && sudo ufw allow 47998:48000/udp`.
  Check `sudo ufw status` first. Rubylight skips warnings for rules it cannot read
  or that apply only to certain networks.
  For firewalld, match the zone in the console to the interface on your home network
  with `firewall-cmd --get-active-zones`. Leave unrelated networks closed.
- **No screen** — accept the local screen-sharing question if one appears. On a standalone
  compositor [import the session variables](linux.md#first-start). Without a monitor,
  use a private Gamescope game or a supported [virtual display](linux-vdisplay.md).
- **No hardware encoder** — check the driver packages above. On Fedora with RPM Fusion
  enabled, `sudo dnf swap mesa-va-drivers mesa-va-drivers-freeworld` switches AMD video
  support. On Tumbleweed check that Mesa’s VA-API package has codec support. To try the
  connection without hardware encoding, select **Software** in **Settings → Picture**
  and start with H.264. The host never silently switches to the CPU.

## Private games before sign-in

With systemd 249 or newer, first sign in normally, set a console password, pair the
device and try a [private Gamescope game](linux.md#gamescope). Then turn on
**Settings → This PC → Sleep and wake → Stream private games before anyone signs in** in the console.
It enables `rubylight-boot.target` for your user and lingering, which starts all enabled services of
your user with the PC and keeps them after logout. In a terminal that is:

```sh
systemctl --user enable rubylight-boot.target
loginctl enable-linger
```

Your home, graphics render node and PipeWire must already be accessible without unlocking a
desktop. Check `ls -l /dev/dri/renderD*` and `id -nG` for that user. If the device requires the
`render` group, ask the PC administrator for access first.

On the next boot the same host and pairings are available. Desktop and other ordinary
launches ask you to sign in. Signing in leaves the game running. When the game and its streams
end, the host restarts to pick up that user's desktop. A standalone compositor needs to
[import its display environment](linux.md#first-start) first.

Keyboard and mouse go through Gamescope and need nothing else. **Controllers** need one step from
an administrator, because the system otherwise gives them only to whoever sits at the PC. The
console shows it below the switch until it is done:

```sh
sudo usermod -aG rubylight-input "$USER"
```

Then restart the PC. **Do this only on a PC of your own, for a user you trust.** What this group gives:

- The package creates `rubylight-input` empty, and Rubylight adds nobody. Until you do, nobody has any
  access they didn't have before, and your system's own input devices and rules stay as they are.
- A member may create virtual keyboards, mice and controllers through `/dev/uinput` and `/dev/uhid` at any
  time. That counts for every program of that user, also over SSH.
- Such a keyboard or mouse reaches **whoever sits at the PC**. A member's programs can type and click in
  the session of somebody else who is signed in there, an administrator too, and on the sign-in screen.
  On a PC that several people use, don't add anyone.
- A member can use the controllers of streams before sign-in. Whoever signs in at the PC during such a game
  doesn't get these.
- The virtual controller that **Steam Input** makes for a game doesn't say whose game it is for. Once the group has
  a member, its members and whoever is signed in at the PC can both use every one of them.
- A member can't read the PC's real keyboards, mice and controllers. Don't add the user to the
  `input` group, which can.

A udev rule of your own or of another program that gives `/dev/uinput` or `/dev/uhid` to another group
wins over this one. The console then says that Rubylight cannot open them.

`sudo gpasswd -d "$USER" rubylight-input` and a restart take it back. Removing the package
takes it back at once. The step needs the .deb, .rpm or Arch package.

Turning the switch off, or `systemctl --user disable --now rubylight-boot.target`, leaves the current
host running until you stop the service or log out. If no other service of yours needs lingering,
also run `loginctl disable-linger`.

## Optional features

- For the optional pairing PIN prompt, install SDL 3.2 or newer
  (`libSDL3.so.0`, package `libsdl3-0` on Debian 13 or `sdl3` on Arch).
  The web console also handles pairing without SDL.
- Use `rubylight-mcp --version` to check the packaged command. See [AI assistant](ai-troubleshooting.md) for setup and [Linux desktop requirements](linux-mcp.md) for screen control.
  The package does not start an MCP server automatically.
- Native X11 capture requires a local TrueColor desktop with RandR, Damage
  and MIT-SHM 1.2. Cursor capture uses XFixes and XInput 2. Window capture
  also requires Composite 0.2 and X-Resource 1.2 for process verification.
  Xwayland windows on a Wayland desktop use the Wayland capture path.
- For single-window capture on GNOME Wayland, see
  `/usr/share/rubylight/gnome/README.md`. The package leaves the optional
  extension outside GNOME Shell's search path until you install it yourself.
- Install `rtkit` to let media threads request real-time scheduling.
- For a private second desktop, install `bubblewrap` and `openbox`, plus
  `xvfb` and `dbus-daemon` on Debian or Ubuntu, or `xorg-server-xvfb` and
  `dbus` on Arch. With Xwayland 23.1 or later (`xwayland`, or `xorg-xwayland` on Arch)
  the graphics card draws the desktop. The second desktop needs unprivileged user namespaces and a current
  distro package of Bubblewrap with `--bind-fd` and `--ro-bind-fd`.
  Install `xterm` for the terminal. Second desktop audio needs PipeWire,
  `pipewire-pulse` and WirePlumber.
- For private game sessions install Gamescope, libei and Xwayland where
  available (`gamescope`, `libei` and `xorg-xwayland` on Arch).
  Enable Gamescope for the game in the console. Close any already-running
  desktop copy of its launcher first. With the Rubylight Gamescope package installed too,
  **Settings → Games → App behavior → Gamescope to use** chooses between the two.
- The Vulkan limiter loads only for opted-in games. Set
  `DISABLE_RUBYLIGHT_LIMITER=1` for a game with its own limiter.
- [Virtual displays via DKMS](linux-vdisplay-install.md) are optional and
  require headers matching each target kernel. Debian and Ubuntu have a package for them on the release page.

## Update

Open **Settings → This PC → Updates** in the console, or press **Update** on the PC in Nightjar.
**Install when idle** waits until nothing streams, **Install now** doesn't. **Automatic updates** does it
by itself. Rubylight checks the download against GitHub's checksum, your package manager installs it, and the
host starts again. The user signed in at the PC needs no password for this: the part that runs as
root asks GitHub itself which package belongs to a release, and installs nothing else. On SteamOS
nothing runs as root.

If the optional [Rubylight Gamescope package](linux.md#gamescope) is installed, both ways of updating
bring along its package of the same release. If it isn't there yet, Rubylight is updated alone and
Home says that Gamescope stayed behind: run the command from the top of this page again later. The
command also says when a release has no package for your distribution. Beta releases have none at all:
the one you have stays until the next full release, also when you go back from a beta.

Updates in the console need a release package and the user service. Otherwise, use the
command from the top of this page. Image-based systems always do.

## Go back to an older version

Set **Automatic updates** to **Notify only** first, or the next check installs the new version again.
On SteamOS, run `~/.local/bin/rubylight-home back`. Elsewhere, download the older package from [its release](https://github.com/RamazanKara/Rubylight/releases), run one
of these and restart the host with `systemctl --user restart rubylight.service`:

```sh
sudo apt install --allow-downgrades ./rubylight-<version>-linux-x86_64.deb
sudo dnf downgrade ./rubylight-<version>-linux-x86_64.rpm
sudo zypper install --oldpackage --allow-unsigned-rpm ./rubylight-<version>-linux-x86_64.rpm
sudo pacman -U rubylight-<version>-linux-x86_64.pkg.tar.zst
```

## Remove

```sh
systemctl --user disable --now rubylight.service
sudo apt remove rubylight  # or: sudo dnf remove rubylight, sudo pacman -R rubylight
```

On SteamOS, `~/.local/bin/rubylight-home remove` does both.

Your settings and pairings stay in your profile. Remove the optional virtual display package
separately if it is installed.

## Build it yourself

On Arch Linux and CachyOS, this builds a package from a checkout of the
[Rubylight source tree](https://github.com/RamazanKara/Rubylight), against the distribution's own FFmpeg and x264:

```sh
sudo pacman -S --needed base-devel git rustup
rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" --profile minimal
packaging/arch/build.sh --syncdeps --install
```

On Debian and Ubuntu, this builds the three release packages and the virtual display driver's. Install
[rustup](https://rustup.rs/) and [Node.js](https://nodejs.org/en/download) 22.12 or newer first.
The packages run on your release and newer ones.

```sh
sudo apt-get --no-install-recommends build-dep ./packaging
rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" --profile minimal
packaging/linux/package.sh "$HOME/rubylight-packages"
```

Elsewhere, `packaging/linux/build.sh <build folder>` compiles everything and `packaging/linux/stage.sh <build
folder> <empty folder>` lays out the files for your package manager. `packaging/debian/control`
lists what the build needs. A copy you built yourself tells you about new versions, but doesn't
install them.
