# Installing the Linux virtual display driver

For Debian 13, Ubuntu 24.04 and newer, CachyOS and Arch. The driver is a kernel module that DKMS
builds for each installed kernel, from Linux 6.8 on.

## Install

### Debian and Ubuntu

Download `rubylight-vdisplay-dkms_<version>_all.deb` from the
[newest release](https://github.com/RamazanKara/Rubylight/releases/latest). It has a version of its
own, which changes only when the driver does. Then, in the download folder:

```sh
sudo apt install ./rubylight-vdisplay-dkms_*_all.deb
sudo modprobe rubylight_vdisplay
```

You need the headers of every kernel you boot. `apt` installs those of the distribution's usual
kernel if you have none. For another kernel, install the matching package, and the driver is built
at once:

```sh
sudo apt install linux-headers-$(uname -r)
```

Debian's cloud kernel (`uname -r` ends in `cloud-amd64`) comes without graphics, so it can't have
virtual displays. In a virtual machine that runs it, install `linux-image-amd64` and
`linux-headers-amd64`, restart, and pick the kernel without `cloud` in its name.

### CachyOS and Arch

You need the headers of every kernel you boot, for example:

```sh
sudo pacman -S --needed dkms linux-cachyos-headers linux-cachyos-lts-headers
cd packaging/dkms && makepkg -si
sudo modprobe rubylight_vdisplay
```

`makepkg` runs as an ordinary user, in a checkout of this repository.

### After the installation

The module loads by itself at the next start. Check it:

```sh
sudo dkms status rubylight-vdisplay   # "installed" for each kernel
ls -l /dev/rubylight-vdisplay
```

Whoever sits at the machine may use it. A host that runs without a local session needs the
group:

```sh
sudo usermod -aG rubylight USER     # then log in again
```

Start the desktop after the module, or restart once. Some compositors add a graphics card that
appears while they run and others do not.

Options are explained in `/etc/modprobe.d/rubylight-vdisplay.conf`. The one that matters if the
compositor and the encoder use different GPUs is `linear_only=1`.

## Secure Boot

The kernels of Debian and Ubuntu load only signed modules while Secure Boot is on
(`mokutil --sb-state` tells). `modprobe` otherwise says "Key was rejected by service". DKMS signs
the driver with a key of this PC, which must be enrolled once. If another DKMS driver, such as
NVIDIA's, already works with Secure Boot, that is done.

**Ubuntu** asks for a password while it installs the driver. If it didn't, run
`sudo update-secureboot-policy --enroll-key`.

**Debian** leaves it to you:

```sh
sudo apt install mokutil openssl
sudo mokutil --import /var/lib/dkms/mok.pub   # choose a password
```

If `/var/lib/dkms/mok.pub` is missing, the driver was built without a key. With `openssl` installed,
`sudo apt install --reinstall ./rubylight-vdisplay-dkms_*_all.deb` makes one and signs the driver.

On both, restart, choose "Enroll MOK" in the blue screen and enter the password. The screen shows
only on a monitor, or in the console of a virtual machine, and only at this one start.

The kernels of **Arch and CachyOS** load a module that is not signed by a key they know, and mark
themselves tainted. Nothing to do. One that enforces signatures (`CONFIG_MODULE_SIG_FORCE`,
`module.sig_enforce=1` or lockdown) refuses it. The key must then be enrolled, which needs a boot
chain with shim:

```sh
sudo mokutil --import /var/lib/dkms/mok.pub   # choose a password
sudo mokutil --trust-mok                      # let the kernel trust such keys for modules
```

Restart, choose "Enroll MOK" in the blue screen and enter the password. A key made with
`sbctl` lets the firmware start a kernel; it does not make the kernel accept a module.

## Update

For a blank virtual display on GNOME Wayland, install driver 1.0.1 or later and restart.
If you set `MUTTER_DEBUG_DISABLE_HW_CURSORS` and `MUTTER_DEBUG_FORCE_KMS_MODE` to work
around this problem, remove those settings before restarting.

Installing the new version, with `apt install`, `pacman -U` or `makepkg -si`, builds it for all
kernels. The running module stays until a restart, or until `modprobe -r rubylight_vdisplay && modprobe
rubylight_vdisplay` when no compositor has the device open.

The module is built again when a kernel is updated. If a build fails, the update goes on, and that
kernel starts without virtual displays and with everything else. The log is
`/var/lib/dkms/rubylight-vdisplay/1.0.1/build/make.log` for driver 1.0.1.

If the build log names the running kernel and reports a compiler error, opening
the console also shows the kernel and log path. Check `uname -r` and install the
matching headers first. Linux 7.4 needs package 1.0.0-2 or newer. Install the package
again, then check
`sudo dkms status rubylight-vdisplay -k "$(uname -r)"` before loading the module.
If the kernel was upgraded while the PC was running, boot that kernel first.

## Remove

```sh
sudo apt purge rubylight-vdisplay-dkms   # or: sudo pacman -R rubylight-vdisplay-dkms
```

Removal leaves a running module in place so the compositor can keep using its displays.
Reboot to unload it. `apt purge` also removes the options and the `rubylight` group. With `pacman`,
the group stays.

## If something goes wrong

**The desktop does not start, or shows on a monitor that is not there.** Start without the
module: in the boot menu press `e` and add to the kernel's command line

```
module_blacklist=rubylight_vdisplay
```

This works for one start. To keep it away, remove the package, or put `blacklist
rubylight_vdisplay` in a file in `/etc/modprobe.d`.

**A virtual monitor stays after a stream.** It goes when the host's process ends, or up to ten
minutes later if the host asked for a grace period. This lists them:

```sh
grep -l '^connected' /sys/class/drm/card*-Virtual-*/status
```

Stopping the host removes them. To remove all of them at once, without the module's help
(compositors lose the whole device):

```sh
echo rubylight-vdisplay | sudo tee /sys/bus/platform/drivers/rubylight-vdisplay/unbind
```

`bind` in the same place, or loading the module again, brings the device back.

**`modprobe -r` says the module is in use.** A compositor has the device open. The `unbind`
above works all the same; then log out.

**Reporting a problem.** Send `sudo dkms status`, `uname -r`, and
`journalctl -k -b | grep -i -e rubylight -e drm`.
