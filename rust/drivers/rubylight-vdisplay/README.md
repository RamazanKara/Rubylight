# Rubylight virtual display driver

`rubylight-vdisplay` is a UMDF IddCx virtual display driver for Rubylight, based on
[punktfunk](https://github.com/unom/punktfunk)'s `pf-vdisplay` by Enrico Bühler (unom),
MIT OR Apache-2.0 (see `LICENSE-MIT`, `LICENSE-APACHE`). It creates virtual monitors on the
Rubylight host's request and pushes every frame Windows composes for them to the host
through shared GPU textures, so the host converts and encodes them without WGC or Desktop
Duplication.

It is the host's only virtual display driver: every display the host creates for a stream
comes from it, and the host reads those displays through its frame push. Setup installs it
with `install-local.ps1` (see [In the Rubylight package](#in-the-rubylight-package)) and
removes the libvirtualdisplay driver earlier versions used.

| | |
|---|---|
| Hardware ID | `Root\RubylightVDisplay` |
| UMDF service | `RubylightVDisplay` |
| Files | `rubylight_vdisplay.inf`, `rubylight_vdisplay.dll`, `rubylight_vdisplay.cat` |
| Control interface | `{5e240e6b-b196-4295-81c3-533c10000c59}`, IOCTL functions `0xB00`-`0xB0F` |

None of these collide with libvirtualdisplay (Vibepollo) or punktfunk, so an old
installation of either does not stand in its way.

## Layout

- `driver/`: the driver crate (cdylib).
- `wdk-iddcx/`: typed IddCx DDI wrappers (from punktfunk).
- `vendor/`: windows-drivers-rs 0.5.1 with punktfunk's IddCx bindings (see `vendor/README.md`).
- `../rubylight-vdisplay-proto/`: the host-driver contract, a member of the main workspace
  so CI tests it: IOCTLs and wire structs, the frame ring, mode lists and the EDID.
- `rubylight_vdisplay.inx`: the INF template.

This directory is its own cargo workspace (excluded from the main one): the driver builds
for `x86_64-pc-windows-msvc` with the static CRT and the Windows Driver Kit.

## How frames reach the host

Two transports carry the frames. The [GPU fence transport](#gpu-fence-transport) is the
default where the driver, GPU and capture support it; otherwise the host uses the keyed-mutex
ring, which works like this:

1. The host creates the display with `IOCTL_ADD` and
   keeps it alive with `IOCTL_HEARTBEAT` every second. A monitor belongs to the process that
   created it and departs when that process closes its handles or goes silent for 10 s.
   A driver with `CAP_ADD_PAIR` also takes `IOCTL_ADD_PAIR` (`0xB0F`): the same request with a
   second size, so the monitor lists both screens of a foldable and Windows can change between
   them without a new monitor.
2. The capture backend `idd-push` creates four `SHARED_NTHANDLE | SHARED_KEYEDMUTEX` textures
   on the GPU that renders the monitor, a one-page header section and an event, duplicates
   them into the driver's WUDFHost (its pid comes with the ADD reply) and hands them over
   with `IOCTL_SET_FRAME_RING`. The driver owns the handles if, and only if, that succeeds.
3. For every frame from `IddCxSwapChainReleaseAndAcquireBuffer2` the driver takes a texture
   whose keyed mutex it can get with key 0 (or reclaims the oldest unconsumed one with key 1),
   copies the surface into it, writes the sequence and `PresentDisplayQPCTime` into the header,
   releases with key 1, publishes the slot and sets the event. It never waits on the host.
4. The host takes the newest published slot with key 1. On AMD its compute conversion reads
   the texture in place: the host keeps the mutex until the conversion that read it is done,
   then releases with key 0 (`idd_push_zero_copy = false` copies instead). Elsewhere it
   copies the texture into its own pool and releases at once. The image's present stamp is
   the driver's acquire: IddCx's `PresentDisplayQPCTime` is the scan-out, about 6.8 ms later
   on a 120 Hz display.

Four textures let capture overlap the host's GPU reads. If every slot is busy, the driver
keeps the newest image in its own texture, copying it before reporting the IddCx frame
finished. When IddCx has no newer frame (`E_PENDING`), the driver retries that owned copy
without waiting for a slot. Failed retries wait 2, 4, 8, then at most 16 ms, interruptible
by a new frame, ring replacement or stop. A final desktop update can therefore reach the
host after a slot becomes free even if Windows stops presenting the static desktop.
Retries keep the original present/acquire timestamps and do not add acquisitions or
dropped frames to the counters. Success stops retries; a newer acquisition supersedes
the saved image. This applies to both transports. With no pending image that fits the
ring, the normal idle heartbeat wait remains 125 ms.

`idd_push=debug` logs the counters every 5 s (acquired, pushed, dropped, overwritten), and
`idd_push=trace` each frame's driver time (acquire to publish) and handoff (publish to the
host taking it).

The header also carries the driver's status (size or format mismatch, open failure, wrong
GPU, device lost), the surface it saw and a heartbeat of its swap-chain loop.

### Sleep and device recovery

The IddCx adapter and monitor identities survive a D0-to-Dx sleep transition. D0 exit
pauses the owner watchdog, drains control requests, and retires swap-chain workers, shared
frame rings and pooled rendering devices. Resume reuses the existing adapter and monitors,
rebases the watchdog grace period and lets fresh swap-chain assignments and capture rings
restore rendering. Only a real PnP stop (`EvtDeviceReleaseHardware`) discards the adapter
and framework-owned monitor records. Late initialization callbacks are matched against the
object returned by their initialization call, so an old callback cannot replace a new
adapter. This follows the [IddCx object lifetime](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/iddcx-objects).
Initial adapter-creation errors still propagate to PnP, and failed asynchronous
initializations never expose an adapter as ready; only a healthy resume skips creation.

If a launch or retained lease cannot open the control interface, the host can request a
restart of the single installed `Root\RubylightVDisplay` devnode using the `WUDFRd`
reflector. It requires a stopped device with PnP failure code 10, 31 or 43. Healthy devices,
manually disabled devices, other display drivers, ambiguous duplicate installations and
devices requiring setup or reboot are left alone. Recovery uses one background worker,
at most three restart attempts with a 60-second cooldown, and a three-second caller wait.
Console/status checks do not trigger recovery. The host never installs a driver or requests
a Windows reboot through this path; an unelevated process may be unable to restart it.

The lifecycle and restart-selection policies have ordinary tests. Real sleep, hibernation,
PnP restart and multi-session capture still require separate hardware validation of the
installed driver; compiling the DLL does not perform those transitions.

### GPU fence transport & dual-mode IddCx 1.11 D3D12

**GPU fence transport** (`idd_push_fence_ring`, on by default, an advanced setting in the
**Capture troubleshooting** group) is the default transport for this driver's displays with
`capture = auto` or `idd-push`. Set it to `false` to use the keyed-mutex ring instead. End
every stream before changing it, then start a new stream. The fence transport requires the driver capability `CAP_FENCE_RING`,
compatible AMD compute capture (`gpu_compute_conversion = true`) and in-place reads
(`idd_push_zero_copy = true`). An older display driver or an incompatible capture device
uses the keyed-mutex ring and produces a console warning.

The driver ships as a single dual-mode binary (`IddMinimumVersionRequired = 10`) that links the
IddCx 1.11 stub (`fetch-iddcx.ps1`, pinned WDK `10.0.28000.2526`) and probes
`IddCxCheckOsFeatureSupport` at runtime:

- **Default (D3D11, IddCx 1.10):** binds `IDXGIDevice` with `IddCxSwapChainSetDevice` and
  `IddCxSetRealtimeGPUPriority`, passing the exact IddCx 1.10 struct prefix sizes whenever the
  framework version is older than 1.11. This is what the driver does on all Windows versions unless
  the host asks for D3D12.
- **GPU priority of the copies:** the highest on AMD, and on NVIDIA when the host passes
  `ADD_FLAG_COPY_PRIORITY` (`capture_gpu_priority`), which it sends only to a driver that reports
  `CAP_COPY_PRIORITY`. An NVIDIA card that is lost with it gets normal priority until this driver
  process ends (`raises` in `driver/src/direct_3d_device.rs`). `RLVD_NO_RT_GPU` turns all of it off,
  on AMD too. In both cases the driver no longer reports `CAP_COPY_PRIORITY`, so the host knows. Other makes always copy at normal priority.
- **Opt-in D3D12 (Windows 11 24H2+, IddCx 1.11):** enabled per monitor when the host passes
  `ADD_FLAG_D3D12` (`virtual_display_d3d12`, which on Automatic turns it on for NVIDIA and AMD cards,
  not for AMD graphics built into the processor: `rust/core/media-policy/src/display_swap_chain.rs`),
  or globally via `RLVD_FORCE_D3D12=1`, unless `RLVD_FORCE_D3D11=1` is set. A monitor keeps its path
  for as long as it exists: to change it, the host removes the monitor and adds it again. The driver
  acquires D3D12 swap-chain buffers via `IddCxSwapChainReleaseAndAcquireBuffer2` and copies them into
  the shared frame ring on a **compute queue** of its own (`driver/src/copier.rs`,
  `D3D12_COMMAND_LIST_TYPE_COMPUTE`, 8 pooled command lists), which does not wait behind a game's
  drawing. `CAP_COMPUTE_COPY` tells the host. Drivers before 8.1.4 used a copy queue instead, the
  card's copy engine. Two owners of an RX 9070 XT measured 4K HDR with it: 18 ms for a picture
  instead of 5 with D3D11 (#256), and copies of 28 to 59 ms (#370);
  `RLVD_COPY_QUEUE=copy` (machine environment variable, then restarting `Root\RubylightVDisplay`)
  brings it back for a comparison.
- **How long the card works on a copy:** timestamps at both ends of every D3D12 copy, in the ring's
  `W_COPY_RUN`. The host logs them with its copy times and sends a display whose card copies far too
  slowly back to D3D11 (`rust/core/media-policy/src/display_copy_times.rs`).

In both modes, the host creates D3D12-owned shared textures (default 8 slots) and two shared
fences, then submits them with `IOCTL_SET_FENCE_RING` (`0xB0C`). Atomic slot ownership prevents
a producer overwrite while any host reader holds the image. A written fence orders conversion
after the driver's copy; a release fence covers the last compute and graphics readers before the
driver can reuse a returned slot. The driver picks another free slot or drops a frame instead of
waiting for the host, opts `WUDFHost` out of EcoQoS and timer coalescing (`entry.rs`), omits
redundant 500 ms periodic retained-frame copies (`frame_retry.rs`), and runs `rlvd-cursor` at
elevated priority while suppressing hidden-to-hidden wake spam (`hardware_cursor.rs`). The ring
is replaced before its frame sequence could wrap.

WGC, Desktop Duplication, every encoder choice and the existing keyed IOCTL remain available.
Driver and host capability negotiation allow an old host to use the new driver's keyed path, and
a new host to use an old driver's keyed path. Generation-scoped ring cleanup uses
`IOCTL_CLEAR_FRAME_RING_GENERATION` (`0xB0B`) when supported.

If fence setup, shared-resource opening or the first frame fails, the host retries the
standard keyed ring. A failed GPU ordering operation also retires the fence ring without
releasing a potentially busy texture. Device loss follows the normal capture recovery
path, and the existing WGC fallback still applies if driver capture cannot recover. A
console warning identifies fallback; enabling the setting alone does not prove the
fence path is active.

The two-device native tests in `rust/windows/graphics/src/capture/idd_push/fence_tests.rs` cover
SDR/HDR pixels, multiple readers, ring replacement and delayed GPU completion without
installing a driver. Its ignored ABBA transport probe measures producer copy through
completed conversion. These component checks do not establish latency or picture quality
for a live IddCx stream, encoder, network or receiver.

## Build

Prerequisites (all installed on the development PC on 2026-10-15):

- Visual Studio 2022 Build Tools with `Microsoft.VisualStudio.Component.VC.Tools.x86.x64`
- Windows Driver Kit 10.0.26100 matching the installed SDK
  (`winget install Microsoft.WindowsWDK.10.0.26100`)
- LLVM for bindgen (`winget install LLVM.LLVM`)
- `rustup toolchain install 1.98.1-x86_64-pc-windows-msvc` (pinned by `rust-toolchain.toml`)

```powershell
cd rust\drivers\rubylight-vdisplay
.\build-package.ps1 -TestSign
```

The package lands in `target\package\`. `-TestSign` signs the DLL and the catalog with a
throwaway self-signed certificate it creates in memory and stores only as files in
`target\signing\` (`rubylight-vdisplay-test.pfx`, `.cer`, `.password`). It is never imported
into a certificate store. `cargo clippy` and `cargo fmt` work in this directory after
`. .\driver-env.ps1`.

The driver's GPU-independent retained-frame policy tests also run in the main workspace's
ordinary test suite. To run just these regressions from the repository root (no WDK or GPU):

```powershell
cargo test -p rubylight-vdisplay-proto frame_retry --locked
```

### IddCx 1.11 headers and stub (`fetch-iddcx.ps1`, `RLVD_IDDCX_LIB`)

`build-package.ps1` and `driver-env.ps1` automatically fetch the pinned WDK `10.0.28000.2526`
IddCx 1.11 headers and `IddCxStub.lib` into `target\iddcx-1.11\` via `fetch-iddcx.ps1` when not
already present, so the driver builds dual-mode out of the box (D3D11 by default, with opt-in
IddCx 1.11 D3D12 on Windows 11 24H2+ via the host's `virtual_display_d3d12` setting
or `RLVD_FORCE_D3D12=1`). Setting `RLVD_FORCE_D3D11=1` (machine environment variable, then
restarting `Root\RubylightVDisplay`) unconditionally forces D3D11 even when `virtual_display_d3d12`
or `RLVD_FORCE_D3D12=1` is set. `RLVD_IDDCX_LIB` can still override the stub directory manually
when testing a different WDK build.

## Installing for a local test (needs the machine owner's consent)

UMDF drivers need no kernel-mode driver signing, so **test-signing mode and Secure Boot stay
untouched**. Two checks still apply:

- Plug and Play verifies the package's catalog and installs it silently only when the signing
  certificate is in the local machine's Trusted Publishers store and chains to a trusted root.
  A self-signed certificate is its own root, so it goes into both `Root` and `TrustedPublisher`.
- The DLL must not be linked with `/INTEGRITYCHECK` (`IMAGE_DLLCHARACTERISTICS_FORCE_INTEGRITY`).
  windows-drivers-rs sets it for every driver; with it, WUDFHost has the kernel check the
  DLL's own signature, and the kernel trusts only Microsoft's roots. The device then fails
  with code 31: UMDF log event 2007 reports `0x80070241` (ERROR_INVALID_IMAGE_HASH) and
  CodeIntegrity/Operational logs 3004 plus 3089 with `VerificationError 7` (invalid root),
  even after a reboot with the certificate in `Root`. SudoVDA and the Sunshine driver are
  linked without it and load. The vendored `wdk-build` keeps the flag for kernel drivers
  only, and `build-package.ps1` refuses a DLL that has it.

References: [Trusted Publishers certificate store](https://learn.microsoft.com/windows-hardware/drivers/install/trusted-publishers-certificate-store),
[Loading test-signed code](https://learn.microsoft.com/windows-hardware/drivers/install/the-testsigning-boot-configuration-option)
(TESTSIGNING concerns kernel-mode drivers),
[Do UMDF drivers require signing?](https://learn.microsoft.com/archive/blogs/peterwie/do-umdf-drivers-require-signing),
[PnPUtil](https://learn.microsoft.com/windows-hardware/drivers/devtest/pnputil-command-syntax).

From an elevated PowerShell in this directory:

```powershell
$cer = "target\signing\rubylight-vdisplay-test.cer"
$thumb = (Get-PfxCertificate $cer).Thumbprint
certutil -addstore Root $cer
certutil -addstore TrustedPublisher $cer
pnputil /add-driver target\package\rubylight_vdisplay.inf
& "${env:ProgramFiles(x86)}\Windows Kits\10\Tools\10.0.26100.0\x64\devcon.exe" install target\package\rubylight_vdisplay.inf Root\RubylightVDisplay
pnputil /enum-devices /deviceid "Root\RubylightVDisplay" /drivers
```

`pnputil` has no command that creates a root-enumerated device, so `devcon install` creates
the `Root\RubylightVDisplay` devnode and binds the driver. The host needs no setting:
`capture = auto` (the default) uses the frame push for the displays it creates, and an
explicit `capture = wgc` or `ddx` keeps those. A failed frame push falls back to WGC with a
console warning.

If the device shows code 31, enable the UMDF log
(`wevtutil sl Microsoft-Windows-DriverFrameworks-UserMode/Operational /e:true`), restart the
device (`pnputil /restart-device <instance id>`) and read that log and
`Microsoft-Windows-CodeIntegrity/Operational`. `setx /M RLVD_DEBUG_LOG 1` makes the driver
itself log to `rlvd-driver.log` in LocalService's temp folder once it loads.

The trusted test certificate lets anyone holding `rubylight-vdisplay-test.pfx` sign code
this machine trusts, so remove it when the test is over.

## Uninstalling

```powershell
& "${env:ProgramFiles(x86)}\Windows Kits\10\Tools\10.0.26100.0\x64\devcon.exe" remove Root\RubylightVDisplay
# or: pnputil /remove-device /deviceid "Root\RubylightVDisplay"
pnputil /enum-drivers   # find the oemNN.inf whose original name is rubylight_vdisplay.inf
pnputil /delete-driver oemNN.inf /uninstall /force
certutil -delstore TrustedPublisher $thumb
certutil -delstore Root $thumb
```

The host then has no virtual displays. The driver keeps
no state of its own beyond what its INF installs, which `pnputil /delete-driver /uninstall`
removes; its optional debug log (`RLVD_DEBUG_LOG`) is
`C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\rlvd-driver.log`.

## Unsigned packages: signed on the user's PC

`install-local.ps1` installs an **unsigned** package (`build-package.ps1` without
`-TestSign`) on the PC it runs on, elevated:

1. It creates a self-signed code-signing certificate with a non-exportable key in
   `LocalMachine\My`, signs the package's catalog with it, adds the certificate to `Root` and
   `TrustedPublisher`, and deletes the key, whatever happens.
2. It installs the package (`pnputil /add-driver /install`), creating the
   `Root\RubylightVDisplay` device with the bundled `nefconc.exe` when there is none.
3. It records the certificate's thumbprint in `HKLM\SOFTWARE\Rubylight\VirtualDisplay`
   (`LocalSigner`), deletes older packages and removes the previous install's certificate.
   `-Uninstall` removes the device, every package and the certificate.

No test-signing mode, no Secure Boot change, no reboot, no prompt. It works because a UMDF
driver needs no Microsoft signature: Plug and Play accepts a catalog that chains to a root in
`Root` with its signer in `TrustedPublisher`, and WUDFHost loads a DLL without an embedded
signature once it is linked without `/INTEGRITYCHECK` (see above). Vibepollo's installer did
the same for its libvirtualdisplay driver with that project's certificate, whose key its
maintainers hold. Here no key outlives the install, so the trusted certificate can sign
nothing else, for Rubylight or anyone who compromises it; every PC trusts only its own.

Verified on October 15 on the development PC (Windows 26200, Memory Integrity on): the
unsigned 0.1.0.6913 package installed silently, the earlier test certificate was removed,
the device restarted with status OK and no CodeIntegrity events, and an idd-push stream ran
at 2560x1440 and 240 Hz. Not covered: Windows in S mode or with Smart App Control on (both
refuse unknown signers, as they refuse the Sunshine driver), and WDAC-managed PCs.

### In the Rubylight package

Rubylight's only virtual display driver. `rust/build.ps1 -Package` builds the package with
`build-package.ps1` (unsigned), stamped with the release version and the build hour (2.3.1.7020,
say) so it outranks the 0.1.0.x development builds, and puts it under
`drivers\rubylight-display` with `install-local.ps1` and the bundled `nefconc.exe`:

- Setup and an in-app update run `install-local.ps1 -InstallerBestEffort` as SYSTEM unless
  setup ran with `--no-display-driver`. A failure becomes a setup note, like the gamepad
  driver's.
- Once Rubylight's device runs (no note, no restart pending), setup also removes the
  libvirtualdisplay device, driver packages and HDR layer earlier versions installed, itself
  (`rust/setup/src/libvirtualdisplay.rs`, with pnputil; a note when it cannot; the
  SignPath certificate stays, the gamepad driver needs it). Where the new driver was refused or
  failed, the old one stays; nothing uses it.
- The service checks for the driver every minute, and every 5 seconds once it is missing.
  When the driver has been missing for a minute, whether since the service started or after
  the device was removed while it runs, the service runs `uninstall.exe --repair-drivers --driver display`
  (the same program as `butterpollo-setup.exe`), which installs it again: at most once a day
  per version, never after `--no-display-driver`, and only when the host reports no stream,
  pending launch or app (a host that does not answer while it runs counts as busy). A device
  that is only switched off in Device Manager counts as there and is left alone. A host bound
  to a LAN `bind_address` hides its stream counts from every caller, so the service cannot tell
  it is idle and never repairs it by itself: run `--now` there. After an
  attempt the service waits an hour. To repair it at once, run
  `butterpollo-setup.exe --repair-drivers --now` from an administrator shell: it shows
  progress and the result, and ignores the daily limit and `--no-display-driver`, though it
  still refuses during a stream. Nothing installs or removes the driver after a settings
  change.
- The uninstaller always runs `-Uninstall`, also when the other drivers stay.

`install-local.ps1` makes the device take the package it installs, even when a newer one is
in the driver store, and deletes the others before it removes their signer's trust. A
`pnputil` exit code of 3010 is a restart, not a failure.

Smart App Control, S mode and App Control (WDAC) policies refuse a driver signed on the PC.
`install-local.ps1` checks for them before it makes a certificate: it installs nothing,
removes an earlier install so no device that cannot start stays, and records why in
`HKLM\SOFTWARE\Rubylight\VirtualDisplay` (`Problem`), with what the user can do. Setup shows
that as its note and the console as the reason there is no virtual display; streams use a
physical display. A fresh install that fails, or whose device does not start, is rolled back
and recorded the same way. A release whose catalog is signed (after 4.7.1) is meant to install on Smart App Control PCs; that has not yet run on one.

A signed release replaces the catalog with the signed one
(`rust/release/sign-local.ps1` through `sign-artifacts.ps1`). `install-local.ps1` then installs it as it is and adds
only that signer to `TrustedPublisher` (removed again by `-Uninstall` if it added it), and
deletes a locally signed install's packages and certificate.

## Release signing

A release package must be signed in this order, because the catalog hashes the signed DLL:
sign `rubylight_vdisplay.dll`, run Inf2Cat, sign `rubylight_vdisplay.cat`. `rust/release/sign-local.ps1`
does this on the maintainer's PC (the SignPath path, when on, with two requests); see
[Rubylight's display driver](../../../docs/code-signing.md#rubylights-display-driver) in the
signing guide. A catalog signed with a publicly trusted certificate other than Microsoft's
still prompts unless its signer is in Trusted Publishers, which is why `install-local.ps1`
adds the release's signer there.
