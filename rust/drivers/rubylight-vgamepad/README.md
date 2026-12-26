# rubylight-vgamepad

Rubylight's first-party UMDF 2 user-mode HID (VHF) virtual gamepad driver, written in Rust against `windows-drivers-rs` (`wdk-sys` / `wdk-build`) and `rubylight-vgamepad-proto`.

Derived from [`Nonary/libvirtualgamepad`](https://github.com/Nonary/libvirtualgamepad) by Chase Payne (MIT license), including `jlobue10`'s Steam Controller (2026) profile (PR #6).

## Scope and parity

`rubylight-vgamepad` provides full gamepad parity with upstream `Nonary/libvirtualgamepad`:

- **Controller profiles**: Xbox One, Xbox Series X|S (including Guide + Share), DualShock 4 (v1/v2 touch + gyro/accel + lightbar + rumble + calibration), DualSense (touch + gyro/accel + LED/player lights + trigger effects + firmware info + calibration + BT output bridge), Switch Pro (USB + HID handshake, SPI flash calibration, IMU, HD rumble), and Steam Controller 2026 (handshake replay, explicit latches, settings & haptic queues, state reports only on the tick of the 4 ms high-res keepalive timer and stamped as they leave, battery period); `rubylight-vgamepad-proto` also retains the Generic HID and Generic PID force-feedback engine definitions from upstream.
- **Virtual keyboard, mouse & Precision Touchpad (`0x820..=0x829`)**: First-party UMDF2 VHF HID child devices for an NKRO 232-bit keyboard + Consumer Control (`1209:52B3`), relative/absolute mouse with 8x high-resolution wheel & horizontal pan multipliers (`1209:52B1`), and Windows Precision Touchpad (`1209:52B2`) with 5-finger contacts and PTP certification feature reports. All three bind directly to Windows inbox HID class drivers (`kbdhid.sys`, `mouhid.sys`, and the Windows Precision Touchpad HID stack) with **zero unsigned KMDF drivers**.
- **Lifecycle & transport**: 16 concurrent gamepad slots plus dedicated keyboard, mouse, and touchpad VHF children, Configuration Manager child instance collision detection (`CM_Get_Device_ID_ListW`), owner cleanup on handle close (preventing stuck keys, buttons, or touches on disconnect or crash), D0 exit loss marking (`STATUS_DEVICE_REMOVED`) so hosts cleanly recreate devices after power transitions, and three-tier input report pacing (`ReportPump`).
- **Side-by-side safe identity**: Uses Rubylight's own device interface GUID, hardware ID (`Root\RubylightVirtualGamepad`), INF (`rubylight_vgamepad.inf`), and DLL (`rubylight_vgamepad.dll`), so it never collides with Vibepollo or Sunshine installations.

### Deliberate exclusions

- **Unsigned KMDF `mouse_mapper`**: Intentionally excluded. Rubylight's UMDF2 VHF keyboard, mouse, and Precision Touchpad use standard Windows inbox HID class drivers directly and never load an unsigned kernel-mode driver.

## XInput pad that works without focus

The package has a second device, `Rubylight\XInputPad` (`driver/src/xinput.rs`, rules in `rubylight-vgamepad-proto/src/xinput/`). It answers XInput's own requests, so neither `xinputhid.sys` nor `xusb22.sys` stands between the pad and a game, and their focus rule doesn't apply. It is not a HID device: only programs that use XInput see it.

- The host creates one software device per pad with `SwDeviceCreate`, up to XInput's four, each with its own container ID and its own WUDFHost. Nothing exists while no such pad is plugged in.
- The host opens a private interface (reference string `host`), which only SYSTEM and elevated administrators get, and plugs the pad in. Only then does the XInput interface appear. When the host's handle closes, the pad is gone.
- A pad can belong to one Windows session. The driver then reads the session from each program's token when it opens the pad, and refuses a handle that was passed to another process. Rubylight doesn't use this yet.
- 128 programs' handles fit on a pad, 16 of one process. Eight processes of the signed-in user can take them all, and games then don't get the pad until one closes. They gain nothing by it, and that user could stop the game as well, so there is no limit per user.
- `xinputhid` must never stand in this device's `UpperFilters`: it would bring the focus rule back.

## Building and packaging

Requires the MSVC Rust toolchain (`rust-toolchain.toml`), Visual Studio C++ x64 build tools, LLVM (`libclang.dll`), and Windows Driver Kit (`10.0.26100.0` or newer, providing `VhfUm.lib`, `cfgmgr32.lib`, `stampinf.exe`, `Inf2Cat.exe`, `signtool.exe`):

```powershell
.\rust\drivers\rubylight-vgamepad\build-package.ps1 -TestSign
```

`-TestSign` signs the package with a throwaway test certificate under `target\signing` without adding anything to Windows certificate stores.

### Testing the XInput pad with the driver

Two ignored tests in `rust/windows/io/src/input/xinput_pad_driver_tests.rs` read real pads through every XInput library. They need the driver and administrator rights, and they plug controllers in, so run them on a PC that is thrown away afterwards, never on one with an installed Rubylight. With the package that `rust/build.ps1 -Package` lays out (its `drivers\rubylight-gamepad` holds `install-local.ps1` and `nefconc.exe`):

```powershell
& "$package\drivers\rubylight-gamepad\install-local.ps1"
python tools\dev.py cargo -- test --locked -p butterpollo-win-io --lib four_pads_reach_games -- --ignored --nocapture
```

`a_held_pad_comes_back_after_its_driver_was_replaced` holds a pad for `RUBYLIGHT_HOLD_PAD_SECONDS` while you do something to its driver. Run it twice. End the pad's driver process in the first run: it says how long the pad was away, and fails if it was never gone. Install a package with another version (`build-package.ps1 -Version`) in the second, with `RUBYLIGHT_HOLD_PAD_STAYS=1`: Windows leaves a held pad on its old driver, so it fails if the pad was gone. [The release steps](../../../.agents/skills/release-prep/SKILL.md#xinput-on-a-real-pc) have the commands. No automatic check runs these two tests, so run both by hand before a release that changes the driver or its host side. They don't show that a pad works without focus; that takes a game with another window in front.

## Local installation

Elevated `install-local.ps1` (run automatically by `butterpollo-setup.exe`) installs the driver package onto `Root\RubylightVirtualGamepad`. XInput pads take the driver from the driver store when the host creates them. See `rust/drivers/rubylight-vdisplay/README.md` for details on self-signed local catalog trust vs release Authenticode catalogs.
