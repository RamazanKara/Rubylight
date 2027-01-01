---
name: release-prep
description: Prepare or audit releases, notes, signing, hardware validation, tags and Play uploads.
---

# Release checklist

**Never tag or publish without explicit maintainer approval, green main CI on the exact SHA and passing hardware validation.** Confirm an unspecified target version before bumping. Never move a published tag.

## Prepare and audit

- Before planning a release give the maintainer the five [ideas](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas) with the most votes, each with what it does, its effort and your advice: `gh api graphql --paginate -f query='query($endCursor:String){repository(owner:"RamazanKara",name:"Rubylight"){discussions(first:100,after:$endCursor,categoryId:"DIC_kwDOUx4x0c4DNlci",states:OPEN){nodes{upvoteCount title url} pageInfo{hasNextPage endCursor}}}}' --jq '.data.repository.discussions.nodes[]|[.upvoteCount,.title,.url]|@tsv' | sort -rn | head -5`. Nothing is built before their word.
- Resume with `python3 tools/release_prep.py --status --flow` on the release commit. For a pending job use `python3 tools/dev.py watch release --expect-head <sha> --stage <id>`. Use the same `--manifest` if customized. Replace `--flow` with `--evidence-template` to start a new handoff with observed identifiers. [Evidence and timing](../../../rust/release/README.md#resume-a-release) covers offline use and recording manual results. Status cannot authorize a tag or upload.
- Check `rust/release/service_inputs.py` for current inputs. On change, bump `rust/service/Cargo.toml` and run `python3 rust/release/service_inputs.py --update`. Otherwise preserve verified binary reuse via `previous_service.py`.
- In `rust/web/` run `npm run texts prune` and `npm run texts check`, then `npm run texts missing` for what the console still shows in English.
- From root run `python3 tools/release_prep.py <version>` (preview with `--dry-run`, optional `--nightjar-code <int>`). Reuse the same `--manifest <path>` after interruption. Check host and Android bumps, notes, credits, review packet and static gates. Polish both drafts and rerun with `--audit-only`.
- Use `rust/release/notes.d/` and `client/notes.d/` fragments. In each `RELEASE_NOTES.md` start `## New in <version>` with 1–2 sentences, up to six highlights if applicable and symptom-first fixes (group if >4). Host subsections use `####`, Nightjar uses `##` or `###`. Collapse technical detail under `<details><summary>Under the hood</summary>`. Omit internal-only work, port credits, “Experimental” and unmeasured claims.
- Never say what we tested or measured with, no graphics card, device or driver, and not on the website either: people with other hardware feel left out. The figure alone is enough ("in our measurements"). What a feature needs or which device a fix is for stays.
- Always open both notes with a **Thank you!** section, right after the summary: each outside code contributor and what they made, a welcome for a first contribution, and the reporters and testers whose issue led to a change, with links. Check each claim against the issue and add missing names to both contributor lists. `section_problems` in `client/scripts/extract_release_notes.py` stops a stable release that misses either rule.
- Verify [Git authorship and above-fold thanks](../merge-pr/SKILL.md) for all outside contributions since the previous tag. Check Nightjar PRs separately. Use full cross-repo URLs. Get independent read-only review of `<prev-tag>..<sha>` via `review-packet.json`, attribution and both release notes. Resolve findings.
- End both notes, before the folded details, with one line: `What should come next? [Vote for it or add your idea](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas).`

## Gates

- Version and notes go in **before** the last build round, as the commit `release(<version>): …`. Main gets that same commit. The mirror then starts Nightjar's dry run by itself, and the tag publishes exactly those files. After a later fix, a new `release(<version>): …` commit goes on top for the new round: the tag always sits on one, because the dry run and the Mac tests' protection from being cancelled depend on that subject.
- Run `python3 tools/ci.py main --json --keep-going`. Match the candidate SHA and verify host Windows and Nightjar Android/Windows/webOS results. The Mac runs don't hold up a release, but a red one is fixed, never ignored. On interactive Windows with short TEMP/TMP run static gates (locales, architecture, maps, generated docs, settings, tokens, diff), `python tools/dev.py test-suite` for both `tools` and `rust/release`, `cargo fmt -- --check` and `pwsh rust/build.ps1`.
- `python rust/release/driver_update.py passed <candidate-sha>` must end with 0: updating from the published releases, an update cut off midway, going back and uninstalling were tested on GitHub's Windows for this setup, service and drivers. Otherwise start **Rubylight Windows** by hand on the `wip/` branch and wait. The signed files go through it once more, before the tag: [the order of a release](../../../rust/release/README.md#the-order-of-a-release). After publishing add the release to `OLD` and the matrix.
- **XInput and the gamepad driver on a real PC, for every release.** GitHub's Windows lacks XInput's files and lists that check as **NOT TESTED**. Follow [XInput on a real PC](#xinput-on-a-real-pc).
- SignPath requires a fresh uncached build. Signing waits for test and lint to pass. Never reuse unsigned main builds for SignPath. With Certum the tag publishes only what was signed and tested before it, in [this order](../../../rust/release/README.md#the-order-of-a-release). Its run never logs in, so its failed jobs may be re-run. Local signing leaves a draft for `sign-local.ps1`. The unsigned NVIDIA zip is nonblocking.
- Before tagging, start **Optional Linux Gamescope** by hand on the release commit and require all five builds to pass. It is a check, not a release gate.
- Follow [device checks](../device-checks/SKILL.md). After minimizing dark fullscreen windows, run `pwsh rust/release/check.ps1 <version> -Package <folder with the round's setup and zip> -NoInstall -VirtualHdr`, which never uploads, and the [short soak](../isolated-e2e/SKILL.md#pick-the-relevant-check) on that package. Fast runs never qualify. **AMD exit 3 means stop and investigate, never retry.**

## XInput on a real PC

Installing the candidate and replacing drivers on a PC needs the maintainer's word each time. Use Windows 11 with the candidate installed, nobody at it, no stream and no controller connected. Work in an elevated PowerShell of the signed-in console session (never SSH), in a checkout of the candidate's commit. `<run>` is the **Rubylight Windows** run that built it. For signed files put the release's setup and zip into `candidate` instead of the first download.

```powershell
gh run download <run> -n butterpollo-rust-windows-x64 -D candidate
gh run download <run> -n butterpollo-driver-probe -D candidate
python rust/release/driver_update.py input --candidate candidate
Stop-Service ApolloService
python tools/dev.py cargo -- test --locked -p butterpollo-win-io --lib four_pads_reach_games_through_every_xinput_library -- --ignored --nocapture
$env:RUBYLIGHT_HOLD_PAD_SECONDS = 120
$held = 'test', '--locked', '-p', 'butterpollo-win-io', '--lib', 'a_held_pad_comes_back_after_its_driver_was_replaced', '--', '--ignored', '--nocapture'
python tools/dev.py cargo -- @held
$env:RUBYLIGHT_HOLD_PAD_STAYS = 1
python tools/dev.py cargo -- @held
Remove-Item Env:RUBYLIGHT_HOLD_PAD_STAYS
```

The held pad runs twice, each with something to do in a second elevated window once it prints `holding a pad`:

1. **The pad is lost and comes back:** end the driver process that came with the pad, the newest one with our DLL: `[Diagnostics.Process]::EnterDebugMode(); (Get-Process WUDFHost | Where-Object { $_.Modules.ModuleName -contains 'rubylight_vgamepad.dll' } | Sort-Object StartTime)[-1].Kill()`. The pad may take 40 s to come back.
2. **The driver is replaced and the pad stays:** run `drivers\rubylight-gamepad\install-local.ps1` first from another build's unpacked package (its driver version must differ and it must have the XInput pad), then from the candidate's. Never `-Uninstall` there. Windows keeps a held pad on the old driver and may print `RESTART_REQUIRED`, which is right here only: setup stops the host first and must not need a restart.

Afterwards run `Start-Service ApolloService` and the `input` line once more, which also shows that the candidate's drivers are back.

- **A driver's version doesn't name its release.** Test builds carry the last release's number: 8.0.2.8545 was an 8.1 test build, 8.0.2's own driver is 8.0.2.8530. To compare with a release take the driver from its published zip.

Passed means all of this, for the candidate's own commit and drivers. A missing file, a skipped step or `0 passed` is not a pass:

- `input` ends with `PASSED` and exit code 0 both times. It fails by itself when XInput's files are missing or other drivers are installed.
- Each cargo line says `1 passed; 0 failed`. The first must not say `not on this Windows` for `xinput1_4.dll` or `xinput9_1_0.dll`. The held pad fails by itself if it was never gone in the first run, or gone in the second. It can't see whether you replaced the driver in the second: `(Get-PnpDevice | Where-Object HardwareID -contains 'Root\RubylightVirtualGamepad' | Get-PnpDeviceProperty DEVPKEY_Device_DriverVersion).Data` must have changed both times.
- By hand, when the XInput pad changed: with the controller type `xinput_x360` a game still gets input while another window is in front.
- If `input` says that nothing arrived from the controller, first look whom Windows' own drivers deliver to: run the ignored test `the_drivers_deliver_to_the_consoles_dwm` as SYSTEM, from a one-time scheduled task (`S-1-5-18`). Its `before` line must already name the console's dwm: the host repairs that at its start and after each child session. The test repairs it too, so run `input` again afterwards.

## Publish only after approval and gates

- Tag with `git push origin <green-main-sha>:refs/tags/v<version>`. The release publishes without waiting for the optional Gamescope packages; a separate `gamescope-assets` job attaches those that built and turns red if any is missing. Check all five packages and `SHA256SUMS-gamescope` are in the release's assets, and re-run failed jobs for a missing package. Explicitly approved host verification runs `pwsh rust/release/check.ps1 v<version> -VirtualHdr` **which installs and uploads**, then `pwsh rust/release/smoke.ps1 -Version v<version>`. Verify remote `VALIDATION.json`, `REAL-CLIENT.json`, published notes and links.
- `nightjar-mirror.yml` mirrors `client/` (fallback `tools/mirror-nightjar.ps1`). Keep app ID and key fixed. Copy external `keystore.properties` into `client/` only for local release builds. Never print or commit it. Remove immediately. Verify `apksigner verify --print-certs` SHA-256 `312ed322c7c29d1aec4fae4a3979ebcb557af44d821d7f4746c0968548eb630b`.
- Check Play copy ≤500 characters via `tools/nightjar_notes.py`. Only stable tags can promote exact-SHA `dry_run=true` builds. If `PLAY_AUTO_UPLOAD=false`, dispatch `play.yml` in Nightjar with `tag=v<version>` only after maintainer approval. Uploads go to beta. Production only takes `promote=true` with that tag, after Google approved the beta (`check_only=true` shows it) and the maintainer approved production. Set `cancel_in_review=true` only to supersede an in-review release: Google submits the cancelled changes again too. `withdraw_production=true` takes back a production release that is not public yet.
- Mac, iPhone and Apple TV packages follow through Nightjar's `release-apple.yml` once their tests passed. Verify the `.dmg`, both `.ipa` files, `SHA256SUMS-<version>-apple.txt`, `nightjar-source.json`, the release text and the Homebrew tap afterwards. Add missing ones with `gh workflow run release-apple.yml -R RamazanKara/nightjar -f tag=v<version>`.
- Update the website: `npm run releases` in `www/`, commit what it changed, then build the image and put it online as in [its README](../../../www/README.md#put-it-online).
