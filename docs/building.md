# Build Rubylight

[Rubylight docs](README.md) › [For developers](README.md#for-developers) · [Getting started](getting-started.md) · [Configuration](configuration.md)

The Windows host, service, launcher and installer are written in Rust. [rust/build.ps1](../rust/build.ps1) performs the complete build and packaging; [.github/workflows/rust-windows.yml](../.github/workflows/rust-windows.yml) defines the CI environment. The [Rust developer guide](../rust/README.md) describes the workspace and its crates. Nightjar is developed in this repository under `client/` and released from [RamazanKara/nightjar](https://github.com/RamazanKara/nightjar) with its own version numbers; [Building Nightjar](../client/docs/building.md) covers its toolchains.

To install a release instead, see [Getting started](getting-started.md). The [archived C++ build guide](https://github.com/RamazanKara/Rubylight/blob/2.0.0-rc.23/docs/legacy/building-cpp.md) covers the earlier CMake host, whose sources live at the 2.0.0-rc.23 tag.

## Windows prerequisites

Windows x64 with PowerShell, Git, Python 3, Rustup, Node.js 22, MSYS2, and Visual Studio with the C++ workload. The display and virtual gamepad drivers also need the Windows Driver Kit (CI installs `Microsoft.WindowsWDK.10.0.26100`) and LLVM for their bindings (`winget install LLVM.LLVM`). In an MSYS2 UCRT64 shell, install these packages, matching CI:

```sh
pacman -S --needed git mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-clang mingw-w64-ucrt-x86_64-cmake mingw-w64-ucrt-x86_64-ninja mingw-w64-ucrt-x86_64-vulkan-headers mingw-w64-ucrt-x86_64-opus mingw-w64-ucrt-x86_64-nasm make
```

The default MSYS2 path is `C:\msys64`; pass `-MsysRoot` if yours differs. The host uses the GNU Rust target; the display and virtual gamepad drivers use the MSVC toolchain pinned by each workspace's `rust-toolchain.toml`.

Clone the repository with its submodules and install the pinned toolchains in PowerShell:

```powershell
git clone https://github.com/RamazanKara/Rubylight.git
cd Rubylight
git submodule update --init --recursive

rustup toolchain install 1.98.1-x86_64-pc-windows-gnu --profile minimal --component rustfmt --component clippy
rustup target add x86_64-pc-windows-msvc --toolchain 1.98.1-x86_64-pc-windows-gnu
rustup toolchain install 1.98.1-x86_64-pc-windows-msvc --profile minimal
```

The pinned version is defined by [rust-toolchain.toml](../rust-toolchain.toml) and the build script; `Cargo.lock` pins Rust dependencies.

## Build and package

Run the full build from the repository root in a **Visual Studio x64 developer PowerShell** so the driver builds find the Microsoft C++ toolchain and the Windows Driver Kit:

```powershell
.\rust\build.ps1 -FetchDependencies -Package
```

The script builds the pinned PyroWave SDK and FFmpeg 8.1.3's AC3 and E-AC3 codecs (LGPL, `rust/tools/build_ffmpeg.sh`, kept when the dependency folder already holds the same build), and extracts `nefconc.exe` and the Playnite plugin from the pinned Vibepollo 2.0.0 release. Rubylight's own display and virtual gamepad drivers are built from source in this repository. Archive hashes and the PyroWave and FFmpeg build identities are checked. CMake builds the external PyroWave SDK; Cargo builds the host and drivers.

The build checks Rust formatting, runs ordinary workspace tests and Clippy with warnings denied, then builds the release executables, performance probes and the display driver. Packaging also builds the Svelte console and includes runtime libraries, drivers, the Playnite plugin, artwork, licenses, the optional Moonlight source patch and a SHA-256 file manifest. Building a package does not install it. While the service's version is unchanged, the package carries the previous release's `butterpollo-service.exe`, checked against that release's `SHA256SUMS`, so the file stays the same across releases ([the rule](../rust/release/README.md#the-service-executable)); a local build without network keeps the fresh one. Packaging also downloads and verifies the pinned, signed usbip-win2 0.9.8.1 installer (about 26 MB), cached in the dependencies folder, and includes it with its BSD license. It never executes that installer. `rust/drivers/usbip/bundle.ps1` can check this small packaging step independently of a host build.

Default outputs are under `%LOCALAPPDATA%\ButterpolloRust\target`:

| Output | Contents |
| --- | --- |
| `release\` | Compiled executables, runtime DLLs and examples. |
| `butterpollo-rust-release\` | Portable package with console assets and dependencies. |
| `butterpollo-rust-release.zip` | ZIP of the portable package. |
| `butterpollo-setup-<version>.exe` | Installer carrying that package; version comes from the workspace manifest. |

CI publishes the installer and the archive as `rubylight-setup-<version>.exe` and `rubylight-<version>-windows-x64.zip`. SDK downloads use `%LOCALAPPDATA%\ButterpolloRust\sdk`. Choose a separate build location with `-TargetDirectory` and a dependency cache with `-Dependencies`.

Useful options:

| Option | Purpose |
| --- | --- |
| `-FetchDependencies` | Download, verify and build the pinned SDKs and driver packages missing from the dependency folder. |
| `-Package` | Build the portable package and installer (needs the `Build` stage). |
| `-DebugBuild` | Build debug executables for development. Use release builds for streaming measurements. |
| `-ValidationBuild` | Use 16 codegen units for the host workspace in disposable CI builds. Dependencies, drivers and the service keep their normal settings. Every build of `main`, by a push or by hand, uses the shipping profile because a tag can promote its artifacts. |
| `-PyrowaveRoot` | Reuse an existing PyroWave SDK. Its identity must match the pinned revision and patches. |
| `-FfmpegRoot` | Reuse an existing `rust/tools/build_ffmpeg.sh` build. Its `build-info.txt` must name the pinned source and the LGPL. |
| `-DriverRoot <path>` | Take `nefconc.exe` and the Playnite plugin from a Vibepollo 2.0.0 tools folder instead of fetching the pinned release. |
| `-SkipTests` | Skip workspace tests and Clippy for a local iteration. Formatting still runs; this is not the release validation path. |
| `-Stage Test\|Lint\|Build` | Run one stage: tests, Clippy, or the release build (with `-Package`). CI runs the three as parallel jobs; the default `All` runs them in order. |
| `-Jobs <n>` | Parallel jobs for Cargo, CMake, PyroWave and FFmpeg (default: `ProcessorCount` clamped to `4..12`). |
| `-Nvidia` | Build the NVIDIA component's archive (the NGX adapter with NVIDIA's runtime DLLs) instead of the host; see below. |
| `-NvidiaRoot <path>` | Reuse an extracted NVIDIA RTX Video SDK 1.1.0 instead of fetching it (only with `-Nvidia`). |
| `-MsvcSdk <path>` | Use an xwin SDK layout containing `crt/lib/x86_64`, `sdk/lib/um/x86_64` and `sdk/lib/ucrt/x86_64` for the NVIDIA adapter instead of the developer shell's libraries. |

### The NVIDIA component

RTX HDR and RTX Video enhancement call NVIDIA's proprietary NGX library, so no signed file contains them ([code signing policy](code-signing-policy.md#the-nvidia-component)). Their code in the host is always built; what they need comes in the NVIDIA component, which the console downloads from the host's own release at the user's request:

```powershell
.\rust\build.ps1 -FetchDependencies -Nvidia
```

With `-Nvidia` the script builds the component and no host: it fetches the pinned NVIDIA RTX Video SDK 1.1.0 (SHA-256 `abf4f34e2b5a618e355b0d5a0365d8ecc3db4396e756e4c850a867e1ae2ed69e`) from NVIDIA's NGC, checks formatting, lints, tests and builds the adapter `rust/truehdr-runtime` (`butterpollo_truehdr.dll`, MSVC target, outside the workspace), checks that NVIDIA's `nvngx_truehdr.dll`, `nvngx_vsr.dll` and the SDK licence are exactly the files `rust/core/media-policy/src/nvidia_component.rs` pins, and writes `rubylight-nvidia-component-<version>.zip` with the four files at its top level, then reads every file back from it. NVIDIA's files go out only beside the adapter, never on their own. CI's `nvidia` job builds it in a developer shell and `nvidia-assets` attaches it to the already published release with its own `SHA256SUMS-nvidia`. The release never waits on it: if it fails, or NVIDIA's download is down, only the component comes later, by running that job again. It is attached only while the repository variable `PUBLISH_NVIDIA_BUILD` is `true` (Settings, Secrets and variables, Actions, Variables); otherwise the `nvidia` job's archive stays a workflow artifact (`butterpollo-rust-windows-x64-nvidia`, kept 30 days).

To try an archive before a release, `BUTTERPOLLO_TEST_NVIDIA_COMPONENT=<zip> cargo test -p butterpollo -- --ignored the_built_archive` installs it through the host's own download code with the real pins.

## SDK environment

Cargo alone cannot build the Windows crates: `butterpollo-win-abi`'s build script generates bindings from the pinned PyroWave and Vulkan headers. The AMF headers are vendored in `rust/windows/abi/include/AMF`. The build script sets these variables for the session it runs in; set them yourself to run `cargo` in another shell.

| Variable | Read by | Points at |
| --- | --- | --- |
| `BUTTERPOLLO_PYROWAVE_ROOT` | `rust/windows/abi/build.rs` | The pinned PyroWave SDK built by `rust/tools/build_pyrowave.sh`. |
| `BUTTERPOLLO_VULKAN_INCLUDE` | `rust/windows/abi/build.rs` | Vulkan 1.4 headers, `C:\msys64\ucrt64\include` in MSYS2. |
| `LIBCLANG_PATH` | bindgen | MSYS2's `ucrt64\bin`, which holds `libclang.dll`. |
| `BUTTERPOLLO_DRIVER_ROOT` | `rust/build.ps1` | Default for `-DriverRoot`. |
| `BUTTERPOLLO_FFMPEG_ROOT` | `rust/build.ps1` | Default for `-FfmpegRoot`. |
| `NV_RTX_VIDEO_SDK` | `rust/build.ps1`, `rust/truehdr-runtime/build.rs` | NVIDIA's RTX Video SDK, only for the NVIDIA component; default for `-NvidiaRoot`. |
| `RUBYLIGHT_NGX_APPLICATION_ID` | `rust/truehdr-runtime/build.rs` | The NGX application ID the adapter gives NVIDIA's NGX; 0, the SDK's generic ID, when unset. |
| `BUTTERPOLLO_MSVC_ROOT` | `rust/build.ps1` | Default for `-MsvcSdk`. |
| `BUTTERPOLLO_TEST_FFMPEG_ROOT` | the ignored FFmpeg tests | The FFmpeg build's `bin` folder; `rust/build.ps1` sets it and runs them. |

The crates under `rust/core` build and test on any OS without the Windows SDKs. To run just the host library tests from the checkout root, use `python3 tools/dev.py cargo -- test -p butterpollo-session --locked --lib library::` (add `--incremental` when iterating tightly on a single crate).

## Development checks

### Tiered workflow

Development and release verification follow four tiers so fast cross-platform work stays local while Windows-only, GPU, and signing checks run on the appropriate machines:

| Tier | Environment | What runs |
| --- | --- | --- |
| **Tier 0** | Linux / local dev host | `python3 tools/dev.py check --local` — `rust/core/*` crates, Nightjar `client/protocol/*`, single-ABI Android `android-dev` / JVM tests (when Android SDK is installed), web console (`rust/web`), and Python/doc/architecture gates (`i18n.py`, `arch_check.py`, `code_map.py`, `generated_docs.py`, `generate-settings.py`, `gen_design_tokens.py`). Uses the pinned `rust-toolchain.toml` (`1.98.1`, native host triple, no `cargo +stable` overrides) and an NVMe-backed user cache directory (`~/.cache/rubylight-build` and `~/.cache/rubylight-target-pool`, respecting `XDG_CACHE_HOME`, `RUBYLIGHT_LOCK_DIRECTORY`, and `RUBYLIGHT_TARGET_POOL` — never `/tmp` tmpfs). Windows-only host/driver/service crates are explicitly reported as `windows-only` on Linux. |
| **Tier 1** | Remote Windows build worker | Incremental/dirty remote checks for Windows host, driver, and service crates (`rust/windows/*`, `rust/host/*`, `rust/service`, `rust/setup`, Windows-only `rust/release` tests), full pre-push `tools\dev.ps1 check`, and `rust\build.ps1`. Keep short `TEMP`/`TMP` (e.g. `D:\t`), run process-launching/GUI checks in an interactive desktop session (not SSH session 0), and prefer loopback (`127.0.0.1`/`[::1]`) listens to avoid Windows Defender Firewall prompts. |
| **Tier 2** | Radeon / hardware workstation | Isolated end-to-end streaming (`rust/release/e2e.py`, `protocol.py`), `rust/release/check.ps1`, `tools/hw/laptop-host.ps1`, and attached device checks. Exit code 3 is an AMD encoder hang: stop immediately and investigate, never retry. |
| **Tier 3** | CI & release | `python3 tools/release_prep.py <version>` (idempotent manifest-backed prep, `service_inputs.py`, `bump.py`, `client/app/build.gradle` bump, 3-tier changelog drafts + 500-char Play changelog, contributor/port-credit audits, `prev-tag..HEAD` review packet, static gates), `python3 tools/ci.py --json`, Nightjar `release.yml` stable tag build (with optional verified exact-SHA `dry_run=true` promotion), SignPath/Certum signing, `previous_service.py` reuse, and post-publish `check.ps1` + `smoke.ps1` remote asset verification (`VALIDATION.json` + `REAL-CLIENT.json`). |

After the build script has configured the SDK paths in the same PowerShell session, the ordinary Rust checks are:

```powershell
cargo +1.98.1-x86_64-pc-windows-gnu fmt -- --check
cargo +1.98.1-x86_64-pc-windows-gnu test --workspace --locked
cargo +1.98.1-x86_64-pc-windows-gnu clippy --workspace --all-targets --locked -- -D warnings
```

The service is a separate workspace: `rust/build.ps1` runs the same three commands for it with `--manifest-path rust/service/Cargo.toml`.

### Check the Windows code on Linux or a Mac

```sh
python3 tools/dev.py wincheck                       # what CI's Windows Clippy checks
python3 tools/dev.py wincheck -p butterpollo-host   # one package; other Clippy arguments work too
```

[wincheck.py](../tools/wincheck.py) type-checks the host workspace and the service for `x86_64-pc-windows-gnu`, tests included, and runs Clippy with warnings denied. It needs no Windows SDK, only libclang (Linux: `libclang-dev`, Mac: Xcode's tools). The first run adds the Rust target and downloads the pinned Vulkan headers. On an eight-thread build that takes 2.5 minutes cold, 40 to 60 seconds after a change to a core crate and 2 seconds when nothing changed.

It checks and builds nothing. Clippy never links, so empty stand-ins replace the C compiler, windres, the linker and the shaders, and bindgen reads the vendored encoder headers with `rust/windows/abi/include/check` in place of the Windows SDK. The build script accepts them only with `BUTTERPOLLO_SHADER_PLACEHOLDERS=1` in the debug profile, `rust/build.ps1 -Package` refuses that variable, and the results stay in a target folder of their own. Tests, linking, C code, resources and the drivers still need a Windows PC, and so does Nightjar's desktop: its FFmpeg bindings need the real Direct3D headers and Windows packages.

On GitHub the `wincheck` job in `rust-windows.yml` runs beside the Windows jobs and is only an early warning: it reports code that doesn't compile sooner than they do. Nothing waits for it. The `checks` job doesn't ask for it, because `lint` covers the same on Windows, with the real bindings and the build scripts' Windows parts. A red `wincheck` still turns the run red.

The same for Nightjar on Macs, on Linux only: `python3 tools/dev.py maccheck` ([maccheck.py](../tools/maccheck.py)) runs the Clippy commands of `nightjar-macos.yml` for `aarch64-apple-darwin` on the whole client workspace. It needs the packages of Nightjar's Linux desktop build and takes 1.5 minutes cold with four jobs, 20 seconds after a change to a core crate. `--ios` compiles the app for iPhones instead. It reads this system's FFmpeg headers, which can be older than the ones the Macs build with, so a red check over an FFmpeg name can be the check's fault. Objective-C, Metal (PyroWave's Rust code for it included), Intel Macs, linking, running tests and tvOS still need a Mac. The `desktop-lint` job on GitHub runs the macOS check, and `tools/ci.py` starts no Mac for a branch before that job is green.

### Faster local builds

Run `python3 tools/dev.py plan controller deadzone` to find files and a first test, or omit the topic to see checks for your diff. Both work offline and accept `--json`. The [contributor walkthrough](../.github/CONTRIBUTING.md#your-first-change) covers both projects.

From the repository root, preview the checks for your changes, run them, or focus on a few files and directories.

```sh
python3 tools/dev.py check --local --dry-run
python3 tools/dev.py check --local
python3 tools/dev.py check --local --paths rust/core/session/src/library client/protocol/policy/src/console
```

`--paths` replaces change detection. A directory includes tracked files and new files that Git does not ignore. You can also name a deleted file. Add `--dry-run` to see which crates get tests and which dependants get a compile check. Local host formatting covers the crates selected for testing. The full pre-push check still checks workspace formatting.

On Linux, edits to Workstation policy, workspace contracts or the probe select a separate `workstation` check. Run it directly with `python3 tools/dev.py check --local --paths rust/probes/src/workstation.rs`. It runs the portable report and loopback tests in `workstation_probe` with simulated Windows sessions. The full `butterpollo-probes` package still appears under `host-windows` because other binaries require Windows.

For Android, name a production class to select its tests or name a test file to run that class directly. For example, `python3 tools/dev.py check --local --paths client/app/src/main/java/com/limelight/AppView.java` selects AppView tests. Planning a folder reads each candidate test source at most once.

Local Android checks keep generated classes, test results and lint reports in a separate directory for each checkout under the locked Gradle target. This keeps tests from another worktree out of the run. Look for `-PrubylightAppBuildDir` in the app log to find the directory (normally `gradle-rust/app-<checkout hash>` in the target pool). Android Studio, CI and standalone Gradle builds still use `client/app/build`.

To measure library changes, run the two release benchmarks separately on an idle machine. Each reports the median of 11 runs and checks the result. The host imports 1,500 ROMs using one emulator. Nightjar merges 5,000 games and hides 500 of them. Both use synthetic, in-memory libraries, so the timings exclude disk scans, network requests and rendering.

```sh
python3 tools/dev.py cargo -- test --locked --release -p butterpollo-session --lib library_import_benchmark -- --ignored --nocapture
python3 tools/dev.py cargo --client -- test --locked --release -p nightjar-policy --lib library_merge_benchmark -- --ignored --nocapture
```

Use `tools\dev.ps1 check -DryRun` to preview the checks selected for this
worktree's changes, `tools\dev.ps1 check -Local` for fast inner-loop checks
(shared warm target-pool slots with `sccache` and `CARGO_INCREMENTAL=0`,
`nextest --profile local`, tests on directly edited crates, `cargo check --tests`
on transitive dependants, and narrowed Python test suites for non-plumbing edits),
and `tools\dev.ps1 check` for the full pre-push check. Hand-run Cargo commands
and `check` both accept `--incremental` (or `RUBYLIGHT_INCREMENTAL=1`) as an
explicit opt-in for a checkout-pinned `CARGO_INCREMENTAL=1` target slot instead
of shared `sccache` slots. Changes are
compared against the merge base with `-Base` (default `origin/main`), plus
uncommitted files; `-Base HEAD` checks only uncommitted changes. Each build
stage takes its own lane (below), so stages of different worktrees run side by
side. Pure Python suites take none. A failure stops later checks by default;
`-KeepGoing` runs the remaining independent checks.
Every invocation writes a separate run folder, by default under
`C:\src\butterpollo-release\unified\dev-check\<worktree>` (`-LogDir` chooses
another), with one log per check and `summary.json` with the commit, worktree,
selected paths, results and each stage's lock wait (`wait`). Below each check
the table names its steps of 10 seconds and more. The Cargo stages build in a warm slot of the
target pool `C:\src\rl-target-pool` (`-Pool` chooses another; `-TargetDir` one folder instead). These are
development results and may include uncommitted changes.

#### Coordinate a batch

Each builder claims literal files or directories and names a focused test. Claims in the same batch share one local file across worktrees and reject overlap while active or blocked. Use one batch name per integration. For example, from a builder's worktree run

```sh
python3 tools/dev.py team claim fixes input --owner alex --paths tools/ci.py tools/test_ci_json.py --tests test_ci_json
python3 -m unittest discover -s tools -p test_ci_json.py
```

After committing the work, record the actual result. A blocker uses `--status blocked --risks "reason"`. For a successful handoff the commands are

```sh
python3 tools/dev.py team update fixes input --owner alex --status done --changes "CI resumption and tests" --checks "test_ci_json passed" --risks "Live dispatch untested"
python3 tools/dev.py team show fixes --json
```

`show` rechecks completed worktrees. A changed checkout goes stale, including unrelated changes in a shared tree. The page lives under `unified/dev-team` in the local build cache. Owner labels coordinate work and do not authenticate users. Keep secrets out of notes and use `--log` for a path. Ownership ends on completion. To reopen use `--status active`.

Report cumulative task totals with `team update` and any of `--input-tokens`, `--cached-tokens`, `--output-tokens`, `--compactions` and `--messages`. Include cached input in input tokens. Use actual counts from the provider. An update replaces that task's last total for each supplied field. `usage` shows totals and how many tasks reported each metric. Leave unknown counts out. No transcripts are collected.

After integration, freeze the full commit ID once. The integrator runs

```sh
sha=$(git rev-parse HEAD)
python3 tools/dev.py batch fixes --expect-head "$sha"
```

This checks that each builder's clean handoff commit is included and runs the combined local check with reuse. A squash or rebase needs fresh handoffs on the integrated commits. On Linux, resume with `--windows ../windows-summary.json` after the [matching Windows check](#pick-up-a-check-run), and add `--macos ../macos-summary.json` when Apple paths changed and a local Mac ran the macOS/iOS/tvOS checks. The latest local check must still cover this candidate and base. When no local Mac is available (or when you want GitHub-hosted Apple validation on a pushed `wip/fixes` branch), pass `--dispatch-macs` to that resume command instead of `--macos` to start missing Apple checks and watch the whole batch. No command here pushes, merges or publishes.

#### Validate a fixed commit

For a combined build, keep the candidate checkout clean and continue edits in a separate worktree. Pass the full commit ID selected for the batch to `python3 tools/dev.py check --local --expect-head <sha>` or `tools\dev.ps1 check -Local -ExpectHead <sha>`. A different commit or uncommitted changes stop the run. Keep logs outside the source tree. Normal development checks still accept local edits. When the checkout or comparison base changes during a run, queued builds can stop before compilation and the result goes stale.

For identical requests in the same worktree add `--reuse` (`-Reuse` in PowerShell) to the pinned local check. Only detected full diffs with the normal log, lock and build directories qualify. One owner runs the checks while followers wait outside the build lanes. The last run must have opted in, finished successfully and still match the worktree, resolved base, platform, environment, tool signatures and check plan. Queue timeout or a failed owner requires investigation. Partial coverage is still visible and returns nonzero. Use the normal check without reuse to investigate external changes such as refreshed dependencies.

#### Pick up a check run

Run `python3 tools/dev.py handoff` for the latest run or pass the folder printed beside `Logs`. Each check saves its result, even if a later check stops. Add `--json` to inspect `scope`, `checks` and `remaining`. Exit 0 covers only the selected scope, including any focus or compile-only limits.

Skips and work assigned with `--elsewhere` give `status: partial` even if `passed` is true. Interrupted runs are `incomplete`. Changes to HEAD, the merge base or dirty files make results `stale`. Dirty submodules can make them `unverified`.

Use `python3 tools/dev.py handoff --compact` for the commit, coverage limits, remaining checks, next step and logs. A lead can read all builders on this machine in one call, with the same shared log directory. For example, from the integration checkout run

```sh
python3 tools/dev.py handoff --worktrees . ../controller-fix ../android-fix --json
```

This reads the latest summary per worktree, including failed or interrupted runs. Exit 2 means at least one summary is unavailable. Exit 1 means checks remain or a result is stale or failed. Exit 0 applies to each selected scope only. A focused pass still needs the combined check. Builders sharing a checkout can pass individual run directories to `handoff` instead.

`python3 tools/dev.py stats --since YYYY-MM-DD [--until YYYY-MM-DD] [--json]` reads the default local check summaries for all worktrees by UTC start day, up to but excluding the end date. Status counts include unfinished runs. Durations and wait counts cover finished runs only. Older or unreadable records are counted separately. Parallel stages and runs overlap, so summed waits and stale durations can exceed wall time. Compare similar batches using [release timings](../rust/release/README.md#measure-the-wait) for elapsed time.

The JSON field `build_health` groups measurements from successful stages in finished, passing or partial runs. It reports Cargo build time and repeated crate versions, Gradle tasks restored from cache or already up to date, and how often the slot was last used by the same checkout. A crate can legitimately compile twice with different features or profiles. Rust cache counters cover the whole machine during each stage. Those intervals can overlap, so the report gives a median hit rate across active intervals. Cargo can skip compilation entirely for fresh targets. Missing measurements stay absent and never decide a check result.

For the same platform, check selection and build mode (including incremental or shared targets), the last three runs are compared with five to ten earlier runs. A warning needs a median increase of at least 50% and either 15 seconds or five repeated compilations, or a fall of 20 percentage points in Gradle task reuse with at least ten tasks per sample. Count these as leads for investigation. Use `--json` for the underlying totals and sample counts.

To combine platforms, run `python3 tools/dev.py check --local` on clean Linux and Windows checkouts with the same commit and base. Copy the Windows `summary.json` outside the Linux checkout, then run on Linux

```sh
python3 tools/dev.py handoff --windows ../windows-summary.json --json
```

For two Windows workers, give both the same clean commit, base and options.
Run `python tools/dev.py check --local --half rust` on one for host, client,
service and interop Cargo checks. Use `--half rest` on the other for everything
else, including Android. Each summary stays partial even if one worker has
nothing to run. Pass both files to `handoff --windows rust.json rest.json`
or `batch BATCH --expect-head SHA --windows rust.json rest.json`. Both commands
verify that every planned check passed on its assigned worker.

Use a trusted worker. The command reconstructs both check lists and rejects mismatched, focused or incomplete runs. It cannot authenticate the file. The report keeps the original Linux results and lists the skips covered by Windows under `windows.covered`. Both files stay unchanged.

When a local Mac checks the same clean commit and base for Apple-relevant paths (matching `nightjar-macos.yml` and `nightjar-ios.yml`), pass one or more trusted macOS summaries with `--macos ../macos-summary.json` to `handoff` or `batch` (alone when Linux has no Windows-only skips, or alongside `--windows`). Each summary must have `platform: "darwin"`, match the clean commit, merge base and changed paths, and cover every required Apple check (`macos-desktop`, `macos-universal`, and `ios-device`, `ios-simulator`, `tvos` when iOS/tvOS inputs changed). The report records verified Apple coverage under `macos.covered`.

For the workflow's own Python tests, install the test dependencies
once with `python -m pip install -r tools/requirements-test.txt`. The
`Developer workflow checks` CI and the `lint` job in `rust-windows.yml` run
these suites on Windows without an SDK, host installation or GPU work.

Local web checks reuse an npm install only after a successful `npm ci` with
matching manifests, Node/npm versions, npm configuration and installed lock
file. `-FreshDependencies` forces a clean install when investigating dependency
problems. CI and release packaging still install dependencies afresh.

#### Build locks and lanes

A lock for the whole check made a client-only branch wait behind a host build.
So each stage takes its own lane (`tools/build_lock.py`) in the lock directory:

| Stage | Lane |
| --- | --- |
| host, service, client-protocol, interop (Cargo) | one of the Cargo slots, and a warm target slot |
| app (Gradle) | the Gradle lane (`gradle-lane` in the lock directory, shared with manual Gradle runs using `--lock-directory`) |
| web | the web lane |

The Cargo slot count caps the Cargo stages at once: CPU threads per `-j 4`
stage and memory above a 16 GB reserve per stage peak (7 GB of commit charge
measured for a host stage on 2026-11-18), whichever is fewer (for example, 4 on
a 16-thread / 64 GB desktop and 2 on a 16-thread / 32 GB laptop);
`RUBYLIGHT_CARGO_SLOTS` overrides it. Cargo scales `-j` up to 16 as stages finish.
Set `RUBYLIGHT_CARGO_JOBS` to override it. Rust tests share the available CPU
threads across active Cargo stages. Explicit `NEXTEST_TEST_THREADS` and
`RUST_TEST_THREADS` settings take precedence.
`dev.py` also auto-enables `sccache` when found on `PATH` (starting its server
detached with `SCCACHE_IDLE_TIMEOUT=3600`, plus `SCCACHE_CACHE_SIZE=40G` by
default on Linux; `RUBYLIGHT_NO_SCCACHE=1` disables it), defaults
`CARGO_PROFILE_DEV_DEBUG=0` (matching CI), and reuses the
local Gradle daemon with scaled test forks (`RUBYLIGHT_GRADLE_NO_DAEMON=1` /
`RUBYLIGHT_GRADLE_TEST_FORKS` override). A Cargo, target or web lane is a file
held open without sharing: Windows closes it when its owner exits, so a crashed
stage never leaves one taken. The dev check also ends its builds when it is
killed, so none keeps building in a slot it no longer holds. The Gradle lane is
a `BUILD-LOCK`-style file, shared with manual Gradle runs: a crashed owner
leaves it behind, the next app stage names it, and exclusive owners stop
waiting for it once its owner is gone (its `pid=` has exited, its `start=`
differs, or, in a lock without `start=`, its pid's process started after the
file was written); remove it after checking for surviving Gradle processes.
`rust\build.ps1` and the release checks wait for a live stage as long as it
runs, naming it every 10 minutes, rather than failing the gate.

`BUILD-LOCK` stays exclusive. `rust\build.ps1`, the release checks and
`tools/build_lock.py` without `--lane` take it before SDK setup, tests or
packaging and then wait until every lane is given back; a stage that sees it,
or a live release `PRIORITY` ticket, gives its lanes back and waits. `-Jobs`
defaults to `ProcessorCount` clamped to `4..12` and sets the Cargo, CMake, PyroWave and FFmpeg build limits.
Wrap other heavy commands with `tools/build_lock.py`, with a lane when the
work is one stage's. Run a Cargo command by hand through `dev.py cargo`, which
takes the Cargo lane and a warm target slot as the check does (`--client` for
Nightjar's workspace; a `--manifest-path` below `client/` implies it):

```powershell
python tools/dev.py cargo -- test -p butterpollo-config --locked
python tools/build_lock.py --lane gradle --label nightjar-apk -- cmd /c client\gradlew.bat -p client --no-daemon --max-workers=2 :app:assembleDebug
python tools/build_lock.py --status
```

A warm target slot remembers the checkout that last built in it
(`.rubylight-checkout`, plus legacy `<n>.owner` markers). A stage prefers its own checkout's slot, then another checkout's
least recently used one. When another checkout built there last, the
fingerprints of this repository's own packages are removed first: Cargo judges
a path package fresh when none of its files is newer than its last build and
names its artifacts the same in every checkout of a version, so a checkout
whose files are older would get the other checkout's build (the
`MAX_BITRATE_KBPS` failures of 2026-11-18 in the shared `C:\src\rl-target`).
Registry and git dependencies stay built.

When disk space falls below the configured reserve, pruning tries spare idle slots first. It keeps the most recently used host, client and Gradle slots until other idle slots are exhausted. The space reserve still takes precedence. Pruning never takes a leased target.

The shared directory defaults to `C:\src\butterpollo-release` on Windows (and `$XDG_CACHE_HOME/rubylight-build` or `~/.cache/rubylight-build` on Linux/macOS, with target pool `~/.cache/rubylight-target-pool` so builds use NVMe storage rather than `/tmp` tmpfs).
On Linux, `tools/dev.py` and `tools/build_lock.py` give build and test processes a private temporary directory under `$XDG_CACHE_HOME/rubylight-build/tmp` (normally `~/.cache/rubylight-build/tmp`). This keeps recording tests clear of the 1 GiB free-space limit on small RAM disks. Set `TMPDIR` to choose another location for a run.
Set `RUBYLIGHT_LOCK_DIRECTORY` (and `RUBYLIGHT_TARGET_POOL` if needed) consistently for all build callers when using
another machine directory; pass the same `-LockDirectory` to release checks.
With a private lock directory (tests), the target pool and the Gradle lane
move beside it too, so a test never touches the machine's slots.
The developer checker also accepts `-LockDirectory` and `-LockTimeout` (seconds,
default 1800). The wrapper accepts `--lock-directory`, `--timeout` (seconds,
default 1800) and `--label`, the owner name waiting builds see.
A nested command inherits the lease rather than waiting for itself. Do not
start independent parallel builds inside a single lease.

`BUILD-LOCK` never expires by age. Windows keeps a handle that prevents a live lease
being deleted by an older waiter. If a runner is forcibly terminated, its file
remains: check the named owner **and surviving child processes** before removing
it manually. A timeout reports the holder and leaves it untouched. Use separate
Git worktrees for overlapping edits; one coordinator should integrate their
changes and verify the combined commit before pushing main.

#### Other lanes: GitHub CI and the laptop

Pushes to `wip/**` branches run the host, Nightjar, tools and website checks
selected by the changed paths. Markdown goes through the website checks.
Only main mirrors `client/` and saves the compiled-dependency caches.
When validating locally with a Mac (`--macos`), batches do not need to wait on
GitHub's scarce Apple runners; use `-Dispatch macos,ios` (or `--dispatch-macs`)
when no local Mac is available or when you need GitHub's native Intel Mac check
(`macos-15-intel`). Signed Windows releases always build on GitHub-hosted runners.
Main reuses Nightjar workflows that passed on the same commit. For the host, tests, Clippy, console and Linux checks must all pass in one run. Releases require the `checks` job. It links the evidence and rejects skipped, partial or mismatched results. Main always builds its own host package and reruns the tests on Mondays.

`tools\dev.ps1 ci wip/<topic>` watches the remote branch until the first failure. Use `python3 tools/ci.py --keep-going` to wait for all jobs. If the last push skipped a workflow you need, use `-Dispatch` with names from `host,android,macos,ios,webos,windows,windows-arm64,tools,www`. A dispatch watches only those workflows. Check the branch separately.

For a finished batch, one integrator can watch the required jobs and both Macs together. Use the commit already checked on the laptop.

```sh
python3 tools/ci.py wip/my-topic --resume --dispatch macos,ios --expect-head <sha> --json
```

The PowerShell equivalent is `tools\dev.ps1 ci wip/my-topic -Resume -Dispatch 'macos,ios' -ExpectHead <sha>`. This attaches to existing Mac dispatches on that branch and commit, requires the Intel test, starts missing workflows and leaves failed attempts for investigation. For other workflows, a matching push also counts. Use the same command after interruption. Without `--dispatch`, `--resume` only observes the regular batch and starts no jobs. Keep one owner across machines. Wait for the final verdict and verify the SHA, exit code and `ready` before proceeding.

For a snapshot run `python3 tools/ci.py wip/my-topic --json --no-wait`. Check `sha` and `ready` before advancing. Polling can exit zero while jobs run. Inspect `readiness`, `missing_jobs` and `reused_from` for the reason. Allow log reads to verify reuse. Resolve failures under `optional` too, as they affect `status`. Device checks and release approval remain separate.

#### What a pull request runs

GitHub gives the whole account a fixed number of runners, few of them Macs, and serves whoever asks first. So a push to a pull request starts only Linux jobs, picked by the changed paths: the host's Linux build and tests, the check of its Windows code, the console, Nightjar's tests for Android and of all its Rust crates, its Linux and webOS builds, the tools and the website. A new push stops the run before it. The long jobs of all pull requests take turns on a few runners (`concurrency` groups named `pull-request-…`), which a release or a beta never shares.

The Windows and Mac jobs and Nightjar's Android build start with the label `full checks`, which only people with triage rights can set:

```sh
gh pr edit <number> --add-label "full checks"
```

The label counts once, for the commit the pull request has then. A later push stops those jobs and starts only the Linux ones. To check the new commit, remove the label and add it again. Read the diff first. Such a run has a read-only token and no secrets, like every run of a pull request.

Local checks before a merge stay as they are ([validate a fixed commit](#validate-a-fixed-commit)), and `main` still runs everything.

#### Wait for changes

Run a single observer as a background command in the agent host. Its output is flushed on changes and the exit wakes the caller. The local lock prevents duplicate observers for the same source. Resume with the same arguments after interruption. Observers read current state and never replay old notifications.

```sh
python3 tools/dev.py watch team fixes --json
python3 tools/dev.py watch check --json
python3 tools/ci.py wip/fixes --expect-head "$sha" --resume --dispatch macos,ios --events
python3 tools/dev.py watch release --expect-head "$sha" --stage main_ci --evidence ../evidence.json --json
python3 tools/dev.py watch play 8.1.3 461 --track beta --timeout 86400 --json
```

`watch check` follows a run directory supplied as an argument or pins the latest here. `watch release` follows the [release flow](../rust/release/README.md#resume-a-release) to the next human action. Select an individual stage to wait for a pending job while other work continues. Play uses the same service account environment and client libraries as the Nightjar Play workflow. It lists releases only, checks both name and bundle code, and never opens an edit. Beta and production are separate tracks. Publication still needs explicit approval.

`watch` exits 0 for an observed completion, 1 for a failure, 2 for a blocker or unavailable evidence, and 3 on timeout. A completed team report or single stage grants no release permission. Defaults are 5 seconds between local checks, 90 for releases and 600 for Play. Set `--interval` and `--timeout` in seconds. Timeout 0 reads once. JSON mode emits one line per change and a final outcome. CI uses its own exit codes and `--events` emits the final `ready` verdict.

#### Review a repository move

Run `python3 tools/repo_references.py` to inventory tracked references in both projects without editing files. Use `--group workflows` for mirror and dispatch targets, `--group delivery` for packages and updates or `--json` for locations. Preserve credits, published notes and application IDs. Check live permissions, GitHub App settings, Pages and Homebrew separately.

Run `python3 tools/test_repo_references.py` for the inventory and `python3 tools/test_ci.py ForkWorkflows` for offline fork, mirror, signing and publication triggers.

#### The triage bot

[triage.yml](../.github/workflows/triage.yml) takes a first look at every new Rubylight and Nightjar issue. It replies when that saves the author a wait: a newer version has the fix, an earlier issue has the answer, the apps already do it, the log shows a cause on their side, or one file is missing. Otherwise it stays silent and leaves what it found, without quotes from logs, in the run's summary. A wish only gets the label `wish`. It never looks at pull requests and stays out once a maintainer has answered.

[wishes.yml](../.github/workflows/wishes.yml) closes a wish filed as an issue, in both repositories: one titled `[Feature request]` when it is opened, and any other once it has the label `wish`. Its one comment links to a new post in [Ideas](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas), already filled in. It leaves maintainers' issues and those labelled `bug` alone, and an issue reopened after its comment stays open. Test with `python3 tools/test_wishes.py`.

[wish-list.yml](../.github/workflows/wish-list.yml) writes all open ideas with their votes into the pinned issues [#555](https://github.com/RamazanKara/Rubylight/issues/555) and [nightjar#547](https://github.com/RamazanKara/nightjar/issues/547), every hour and when an idea changes. An idea appears there once it has the label of its group, such as `While you play`, and leaves when it is closed.

[tools/triage.py](../tools/triage.py) prepares a folder with the report, the whole logs, both apps' source, every earlier issue and the release notes. A model searches it with the read-only tools in [tools/triage_tools.py](../tools/triage_tools.py). Each claim needs a line quoted word for word from that folder, and a second run tries to refute the draft before it may be posted. The model never holds the right to write, and the job that posts runs no model.

The instructions are in [.github/triage/](../.github/triage/). Try a change on past issues first. `--at-opening` takes the report as it was first written, the code of that day, and nothing posted later, so you can compare the result with how the issue really ended. Edits made later to other issues and to release notes stay visible:

```sh
python3 tools/triage.py gather /path/to/new-folder 'nightjar#465' --at-opening --cache /path/to/cache
python3 tools/triage.py look /path/to/new-folder
```

This needs `gh` and [opencode](https://opencode.ai) signed in to OpenCode Go. `gather` empties a folder it made before and refuses any other. Test with `python3 tools/test_triage.py`.

In each repository the bot needs the secrets `OPENCODE_API_KEY` and `PRETRIAGE_APP_KEY` and the variable `PRETRIAGE_CLIENT_ID`. It posts only while the variable `TRIAGE_POST` is `true`; without it, runs only write their summary. Its picture is [logo.svg](../.github/triage/logo.svg), uploaded as a PNG in the GitHub App's settings.

#### Build caches

GitHub keeps 10 GB of caches and drops the ones unused the longest first. After
main's runs, [trim-caches.yml](../.github/workflows/trim-caches.yml) deletes
large caches that a newer one of main has replaced and those of deleted
branches, and warns when the rest is close to the limit. Before adding a cache,
compare what it saves with its size: `python .github/scripts/trim_caches.py
--dry-run` lists the total.

`tools\remote-check.ps1 -Host laptop -Branch wip/<topic>` runs `tools\dev.ps1
check -KeepGoing` for a pushed branch on the laptop and copies the run folder
back. Over ssh the laptop's shell is session 0 and elevated, where host tests
that start programs fail, so the check runs through an Interactive scheduled
task in the console user's session. It refuses while the laptop's
`BUILD-LOCK`, `LAPTOP-LOCK`, a release ticket, a lane or another remote check
is busy (`-Wait` waits).

#### Merges

Nightjar's desktop string tables merge with git's union driver, so two
branches that append entries keep both; an entry both change comes out twice,
which the table test rejects. Generated docs (`client/docs/settings.md`,
`client/docs/devices.md`) use the driver of `tools/generated_docs.py`: register
it once per clone with `python tools/generated_docs.py install`; after a merge
that touched their sources, run `python tools/generated_docs.py`. The dev check
fails while one is stale.

The dev and test profiles keep only line tables for the workspace crates (panics and backtraces still show file and line) and no debug info for dependencies, which keeps test target folders small (a cold test build of the core, Windows and host crates: 10 GB instead of 25). Set `CARGO_PROFILE_DEV_DEBUG=full` for a debugger session. Release builds keep their own profile. Nightjar's dev profile aborts on a panic like its release, while tests unwind; `dev.py` and CI set `CARGO_PROFILE_DEV_PANIC=unwind` for its tests and Clippy, or Cargo would compile every dependency twice. Two optional tools cut local build time further:

- **sccache** caches compiled crates across target folders and checkouts: `cargo install sccache --locked --no-default-features`, then set `RUSTC_WRAPPER=sccache`, `SCCACHE_DIR` (not under `%LOCALAPPDATA%` if it is virtualized) and `CARGO_INCREMENTAL=0`.
- **lld** links the test binaries faster than GNU ld: install `mingw-w64-ucrt-x86_64-lld` in MSYS2 and set `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS=-Clink-arg=-fuse-ld=lld`. Not `RUSTFLAGS`: it would replace the display driver's `+crt-static`. Rust flags are part of every artifact's fingerprint and cache key, so set them the same way for every build or each change rebuilds everything.

Keep target folders between runs instead of deleting them, and don't share one between checkouts by hand: the [warm target slots](#build-locks-and-lanes) do it safely (`claim_target` in `tools/dev.py`), for a single Cargo command too with `python tools/dev.py cargo -- <args>`.

The display driver (`rust/drivers/rubylight-vdisplay`) is outside the main workspace; the build script builds it separately with the Windows Driver Kit. The NVIDIA adapter (`rust/truehdr-runtime`) is outside it too; only `-Nvidia` checks and builds it, for `x86_64-pc-windows-msvc`. Nightjar (`client/`) keeps its own workspace in `client/protocol`; the host takes the four crates it shares with it by path: `rubylight-protocol`, `rubylight-wire`, `rubylight-native-api` and `rubylight-traverse`.

Hardware and environment-dependent tests are selected separately. Their fixtures can exercise capture, controllers or displays; choose a fixture for the intended machine and preserve its restoration checks. [PERFORMANCE.md](../rust/PERFORMANCE.md) records measured workloads.

## Web console

The current interface is the Svelte app in [rust/web](../rust/web). Its commands, starting from the repository root, are:

```powershell
cd rust/web
npm ci --no-audit --no-fund
npm run check
npm run build
npm run dev
```

CI runs `npm run check`; packaging runs the production build and copies `dist` into `assets/web`. The package script uses a separate web build folder so a WSL checkout's Linux `node_modules` cannot be reused as Windows dependencies.

The development server proxies `/api` to `https://localhost:47990` by default. Set `BUTTERPOLLO_HOST` before starting it to point at an isolated development profile. Requests go to that real host, including actions taken in the console. See [vite.config.ts](../rust/web/vite.config.ts) for the proxy configuration.

## Website

[www/](../www/README.md) builds [rubylight.de](https://rubylight.de): the pages about Rubylight and Nightjar, and all these guides from the repository's Markdown. It needs Node; from `www/`, `npm ci` once, then `npm run dev` shows it and follows your changes. A dead link between two guides stops the build, which `python3 tools/dev.py check --local` runs when the website or a Markdown document has changed, and [www.yml](../.github/workflows/www.yml) after every push that touches one. Its [README](../www/README.md) also says how the site goes online, and what happens at its old addresses on GitHub Pages.
