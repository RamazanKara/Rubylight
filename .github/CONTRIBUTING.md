# Contributing to Rubylight

Rubylight is a Windows Moonlight host for AMD Radeon and NVIDIA GPUs. Changes that make streaming faster, smoother or more reliable on them are the priority; for other GPUs, [Vibepollo](https://github.com/Nonary/Vibepollo) is the better home.

## Your first change

Fork [Rubylight](https://github.com/RamazanKara/Rubylight) for either project. Clone your fork and create a branch from `main`. Nightjar's source is in [client/](../client/). The [Nightjar repository](https://github.com/RamazanKara/nightjar) mirrors that folder.

Try either example from the root of your clone with Git, Python 3.11+, rustup and a C toolchain. Use `python` if that's your Python 3 command. These tests run without a controller, paired PC or signing key.

**Rubylight** — Check how the host handles a [short button press](../rust/core/input-policy/src/pad_taps.rs) when the release arrives at the same time. On Windows, follow the [Windows setup](../docs/building.md#windows-prerequisites) and [fetch the host SDKs](#building-and-checking) first.

```sh
python3 tools/dev.py plan short controller press
python3 tools/dev.py cargo -- test --locked -p butterpollo-input-policy --lib pad_taps::tests
```

**Nightjar** — Check how the client handles [stick and trigger deadzones](../client/protocol/policy/src/controller/deadzone.rs).

```sh
python3 tools/dev.py plan controller deadzone
python3 tools/dev.py cargo --client -- test --locked -p nightjar-policy --lib controller::deadzone::tests
```

Add a test for the behavior you want, then rerun the focused command before and after the fix. Run `python3 tools/dev.py plan` to see which checks your diff needs (`--json` for agents). Run `python3 tools/dev.py check --local` and report any skipped checks in your pull request.

## Reporting problems

Search the existing issues first, then use the bug or crash form. Attach the support bundle from the console (**Logs → Download support bundle**); it holds the logs and diagnostics needed to reproduce most problems. [Troubleshooting](../docs/troubleshooting.md) covers the common cases.

Issues are for faults only. Wishes for Rubylight and Nightjar go to [Ideas](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas), where players vote on them. New features and options are decided before each release, and an idea with votes comes first. So post yours there and wait for a yes before you build it, or your work may be for nothing. Fixing a fault never needs that.

## Layout

| Path | What it is |
| --- | --- |
| `rust/core` | Portable protocol, state and policy. No vendor SDKs; builds and tests on any OS. |
| `rust/windows` | Windows platform layer: capture, GPU compute, the AMF, NVENC and PyroWave encoders, displays, input, audio. |
| `rust/host` | The `butterpollo` executables: HTTP, RTSP and stream servers, sessions and the console API. |
| `rust/setup` | The installer. |
| `rust/service` | The Windows service, a Cargo workspace of its own with its own version. |
| `rust/drivers` | Rubylight's virtual display driver and its protocol crate, outside the workspace. |
| `rust/vulkan-layer` | The Vulkan layer that offers HDR formats on virtual displays. |
| `rust/web` | The Svelte web console. |
| `rust/tests`, `rust/release` | Hand-run harnesses (independent Moonlight client, soak, release checks). |

[Architecture](../docs/architecture.md) follows a frame through these pieces. `cargo doc --workspace --no-deps --open` builds the API reference.

## Building and checking

[Build Rubylight](../docs/building.md) lists the prerequisites and the SDK environment. The first build fetches and verifies the pinned SDKs:

```powershell
.\rust\build.ps1 -FetchDependencies
```

Before sending a change, run the checks CI runs, in the same shell. Both stages check formatting; Test runs the tests and Lint runs Clippy with warnings denied, for the workspace and the service:

```powershell
.\rust\build.ps1 -FetchDependencies -Stage Test
.\rust\build.ps1 -FetchDependencies -Stage Lint
```

For console changes, also run `npm ci`, `npm run check` and `node --test "*.test.mjs"` in `rust/web`. Changes confined to `rust/core` can be checked anywhere with the subcrate that owns them, for example `cargo test -p butterpollo-media-policy` (the others are `butterpollo-config`, `butterpollo-session`, `butterpollo-input-policy` and `butterpollo-crypto`).

## Expectations for a change

- **Measure latency changes.** Anything on the frame path (capture, colour conversion, encoding, packetization, send) needs before and after numbers from real hardware, recorded in [PERFORMANCE.md](../rust/PERFORMANCE.md). A change does not ship on reasoning alone.
- **Hardware tests are opt-in.** Tests that need a GPU, a display or a controller are `#[ignore]` with a reason; run them with `--ignored` on a suitable machine. Passing ordinary tests is not a hardware result.
- **Never test against the installed service.** Run a development host with `--config-dir` on its own profile and port, as the [Rust guide](../rust/README.md) shows.
- **Keep the crates layered.** Decisions that do not need Windows go in `core`, where they can be tested on any OS; Windows calls go in `windows`; `host` wires them together and has no `unsafe`.
- **Document unsafe code.** Each `unsafe` block says which invariant it relies on in a `// SAFETY:` comment.
- **Update the docs with the behaviour.** User-visible changes update `docs/` and the current section of [RELEASE_NOTES.md](../rust/RELEASE_NOTES.md); new features also go in [docs/features.md](../docs/features.md). Versions change only through `rust/release/bump.py`.

AI-assisted changes are welcome on the same terms: you understand every line, and the tests and measurements above back the claims.

## Pull requests

Keep each pull request to one change with a clear description of what a user would notice, link the issue it fixes, and include screenshots for console changes. Contributions are GPL-3.0-only, like the rest of the project. For your own code in `client/`, the pull request form also asks for the [App Store Distribution Exception](../client/APP-STORE-EXCEPTION.md). It lets Nightjar be offered in app stores while its source stays available under the GPL. It is up to you: without it the change can still be merged, but its code stays out of Nightjar in Apple's App Store. Name any code you took from another project, because only its own authors can give this permission for it.

Each push runs the checks that Linux can do. The maintainer starts the ones that need Windows or a Mac, and the build of the Android app, with the label `full checks`, usually once the change is ready to merge, so a pull request without them is not stuck.
