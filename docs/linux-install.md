# Install Rubylight on Linux

Run this in a terminal, as the user whose desktop you want to stream:

```sh
curl -fsSL https://rubylight.de/install.sh | sh
```

It downloads the package for your distribution from the
[newest release](https://github.com/RamazanKara/Rubylight/releases/latest), checks it, installs it with
your package manager and opens the console in your browser. Set a password there and pair your
device. From then on Rubylight starts with your desktop.

The same command updates an installed copy. [Read the script](../packaging/linux/install.sh) first if you
like: it is short.

| Distribution | Package |
| --- | --- |
| Debian 13, Ubuntu 24.04 or newer, and what builds on them (Linux Mint 22, Pop!_OS 24.04) | `rubylight-<version>-linux-x86_64.deb` |
| Fedora 40 or newer, Nobara, Bazzite, openSUSE Tumbleweed | `rubylight-<version>-linux-x86_64.rpm` |
| Arch Linux, CachyOS, EndeavourOS, Manjaro | `rubylight-<version>-linux-x86_64.pkg.tar.zst` |
| SteamOS 3.8 or newer | The same file, [in your home folder](#steamos) |

You need a 64-bit Intel or AMD processor and a desktop with PipeWire, which these distributions
have. On Bazzite, Silverblue and other image-based systems the installation takes a restart.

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

A private Work desktop needs `openbox` and `Xvfb`, which SteamOS doesn't have.

## First launch

Choose **Rubylight** in the applications menu or run `rubylight-start`. It
starts the user service and opens the configured console, normally
<https://localhost:47990>. Set a password and pair the client. The first launch
also makes Rubylight start with your desktop. To stop that, run
`systemctl --user disable rubylight.service`; it stays off until you run the same with `enable`.

For standalone compositors, see [session startup](linux.md#first-start).
Run `rubylight` in a terminal for foreground operation after stopping the unit.
The host runs as the signed-in user. Settings and pairings live under
`$XDG_CONFIG_HOME/rubylight` (normally `~/.config/rubylight`), data under
`$XDG_DATA_HOME/rubylight` (normally `~/.local/share/rubylight`).

The package loads `uinput` and `uhid`, at boot too. Its udev rules
grant device access to the active local seat. If input is unavailable after
installation, reboot and check `/dev/uinput` and `/dev/uhid`. Inspect startup errors with
`journalctl --user -u rubylight.service -b`.

## Optional features

- For the optional pairing PIN prompt, install SDL 3.2 or newer
  (`libSDL3.so.0`, package `libsdl3-0` on Debian 13 or `sdl3` on Arch).
  The web console also handles pairing without SDL.
- Use `rubylight-mcp --version` to check the packaged command. Configure a
  local assistant to run `rubylight-mcp --troubleshoot --target host` for
  troubleshooting, or see [computer use](linux-mcp.md) for desktop access.
  The package does not start an MCP server automatically.
- Native X11 capture requires a local TrueColor desktop with RandR, Damage
  and MIT-SHM 1.2. Cursor capture uses XFixes and XInput 2. Window capture
  also requires Composite 0.2 and X-Resource 1.2 for process verification.
  Xwayland windows on a Wayland desktop use the Wayland capture path.
- For single-window capture on GNOME Wayland, see
  `/usr/share/rubylight/gnome/README.md`. The package leaves the optional
  extension outside GNOME Shell's search path until you install it yourself.
- Install `rtkit` to let media threads request real-time scheduling.
- For a private Work desktop, install `bubblewrap` and `openbox`, plus
  `xvfb` and `dbus-daemon` on Debian or Ubuntu, or `xorg-server-xvfb` and
  `dbus` on Arch. With Xwayland 23.1 or later (`xwayland`, or `xorg-xwayland` on Arch)
  the graphics card draws the desktop. Work needs unprivileged user namespaces and a current
  distro package of Bubblewrap with `--bind-fd` and `--ro-bind-fd`.
  Install `xterm` for the terminal. Work audio needs PipeWire,
  `pipewire-pulse` and WirePlumber.
- For private game sessions install Gamescope, libei and Xwayland where
  available (`gamescope`, `libei` and `xorg-xwayland` on Arch).
  Enable Gamescope for the game in the console. Close any already-running
  desktop copy of its launcher first.
- The Vulkan limiter loads only for opted-in games. Set
  `DISABLE_RUBYLIGHT_LIMITER=1` for a game with its own limiter.
- [Virtual displays via DKMS](linux-vdisplay-install.md) are optional and
  require headers matching each target kernel.

## Update

Open **Settings → This PC → Updates** in the console, or press **Update** on the PC in Nightjar.
**Install when idle** waits until nothing streams, **Install now** doesn't. **Automatic updates** does it
by itself. Rubylight checks the download against GitHub's checksum, your package manager installs it, and the
host starts again. The user signed in at the PC needs no password for this: the part that runs as
root asks GitHub itself which package belongs to a release, and installs nothing else. On SteamOS
nothing runs as root.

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

On Debian and Ubuntu, this builds the three release packages. Install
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
