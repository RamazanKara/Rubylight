# `rubylight-seats` (Standalone Linux Multi-Seat Workspace)

Opt-in Linux multi-seat supervisor rules, security policy, and thin systemd adapter for Rubylight.
This workspace is intentionally separate from Rubylight's main workspace so an ordinary single-player Linux host does not change at all.

## Running checks
- Pure rules, eBPF simulator, and policy unit tests (no root, no container):
  `cargo test --manifest-path rust/linux-seats/Cargo.toml --offline -j 4`
- Lint:
  `cargo clippy --manifest-path rust/linux-seats/Cargo.toml --offline -j 4 --all-targets -- -D warnings`
- Throw-away systemd container security test (`archlinux:latest`, `--cgroupns=private`, no GPU, no host modifications):
  `bash rust/linux-seats/tests/container_smoke.sh`

## What requires a real Linux PC outside a container
- Real `/dev/cuse` + `/dev/uinput` + `/dev/uhid` kernel device creation and live `udev` hotplug ordering (`65-rubylight-seats.rules`).
- Real `polkitd` evaluation of `50-rubylight-seats.rules` against `login1`, `NetworkManager`, `UDisks2`, `UPower`, and `bluez`.
- Dual concurrent GPU encoding (VA-API/NVENC), KWin `--virtual` + Gamescope DMA-BUF pacing, two live Steam accounts + Proton, and desk-user coexistence.
