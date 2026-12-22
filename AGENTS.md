# Rubylight

Windows Moonlight host by [RamazanKara](https://github.com/RamazanKara/Rubylight), [GPL-3.0-only](LICENSE). Keep Butterpollo/ApolloService internal. Edit Nightjar only in [client/](client/AGENTS.md), never its mirror.

[NOTICE](NOTICE) credits each port file by file with its upstream project, authors, and license.

## Workflow

- For nontrivial work use the assigned worktree or create one from `origin/main`. Preserve unrelated edits. Fetch and fast-forward root main only when clean, before starting and after pushing. Remove finished worktrees and local branches right after merge.
- Start with `python3 tools/code_map.py find <what it does>`: it prints the files and the map rows that fit. Search `docs/code-map.md` for the narrowest test. Load only the matching `.agents/skills/<name>/SKILL.md`. Search long docs by topic, never read them in full. Keep verbose logs on disk.
- Check current code first, not notes. Settle crate, module and protocol boundaries against `docs/architecture.md` before substantial changes. Set provider, model or effort only when prompted, including for delegates.
- One lead, at most four builders, one independent reader. A builder owns a whole area from cause to device test and returns paths, results and risks. Do small things yourself. Authors never review their own change. Require independent read-only adversarial review before merge or release.
- Keep one page of current state and overwrite it. Rules live here and in skills, nowhere else.

## Batches

- Main stays releasable. Finished pieces merge in small batches with one build round each: the same checks pass on the laptop first, then push `wip/<batch>` once, start the Macs once with `python3 tools/ci.py <branch> --dispatch macos,ios`. That watches only the Macs: when `python3 tools/ci.py <branch>` exits 0 as well, give main that same commit. Nightjar's green results are taken over, not repeated.
- A change that touches streaming needs a device run. Nothing merges that makes time to first picture, uneven or lost pictures, input delay, reconnecting or stability worse without a stated reason.
- Never lower a check, a test or an architecture baseline to get something in.

## Checks

- The integrator runs `python3 tools/dev.py check --local` on the combined diff. Check skips. `--paths` replaces detection. Use `python3 tools/dev.py cargo -- <args>` with pinned Rust and shared caches. No global `RUSTFLAGS`, private caches or fmt `--all`.
- Windows checks required for `rust/windows`, `rust/host`, `rust/service`, `rust/setup` and Windows-only release tests. Use short TEMP/TMP and interactive session 1 for GUI/process tests. See [build tiers](docs/building.md#tiered-workflow). During waits name the step and elapsed or expected time.
- Isolate hardware tests from the installed host. **AMD exit 3 means stop, investigate, never retry.** Tags/publication require explicit approval, green main CI and hardware validation. Never move published tags.

## Invariants

- Start Rust modules with `//!`, Java/Kotlin with `/**`. Keep LF and cohesive modules. Update maps when moving code.
- Gate helpers and test imports strictly by OS. Prefer loopback/IP Helper. Canonicalize temp paths. Set `basicConstraints=CA:FALSE` on static TLS test certs.
- Preserve Moonlight, `PROTOCOL_VERSION`, AMF, NVENC, Windows 10, physical displays, WGC, Desktop Duplication and D3D11. Ship protocol changes with Nightjar, gated by `HostCapabilities`. Follow `check-nvenc` for vendor checks. Never claim NVIDIA hardware testing.
- No silent encoder fallback. Added default latency is allowed only for a clear, measured gain in smoothness, a few milliseconds at most, and is named in the release notes. Measure performance in release builds. Device-class switches and user overrides require multi-device evidence and visible notice. No text in the apps, the console or release notes says “Experimental”.
- Read [NOTICE](NOTICE) before copying or changing ports. Retain licenses and credits in code, NOTICE, `rust/THIRD_PARTY.md` and README, never UI or release notes. Refuse credit removal. Ship GPL-compatible source with dated changes, upstream credits and a link crediting RamazanKara (formerly Butterpollo). Inform the user. Never bundle mods. Keep mod names out of the console and Nightjar.
- Use `issue-triage` for issues, `merge-pr` for contributor authorship and thanks, `release-prep` for releases.
