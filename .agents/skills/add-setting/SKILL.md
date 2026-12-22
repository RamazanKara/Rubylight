---
name: add-setting
description: Add, change, migrate or retire host or Nightjar settings.
---

# Settings

Prefer measured defaults, merge related switches and hide irrelevant ones. In two short sentences say what the user gets, what it costs (delay, picture quality, network, load or what stops working) and when to change it ("Leave it on unless ..."), a value that can break streaming first. Facts from code, docs or our measurements only. Keep well-known terms (VRR, HDR, bitrate, HEVC), explain lesser-known ones in a few words and leave source-level internals to the console's details. Edit catalogs and regenerate outputs. Migrate or clear stored values and never reuse retired keys.

Give a setting people know by another name `search = ["…"]`: at most six plain lower-case words, none on more than four settings. The questions every app answers are in `client/protocol/policy/search-questions.json`.

## Host

1. `python3 tools/scaffold.py setting <key> --type bool --default true --group "…" --label "…" --description "…" --dry-run` prints a template. Set `--extension`, `--settings-30`, `--override-allowed` or `--restart` as applicable.
2. In `rust/core/config/settings.toml` add `[[setting]]`, relevant `[[docs.sections]]` keys, web tiers/groups and Rust order lists (`settings_30_order`, `override_order`, `restart_order`). Use `[retired]` for removals/renames, never drop a key silently; several keys fold into one in `rust/core/config/src/config/retired/fold.rs`. Keep restart keys aligned with `rust/host/web/src/web/config.rs`. Prefer `rust_accessor` and `validate` to custom parsers; those live on `Config` (`rust/core/config/src/config.rs`) with `parse_boolean` and `parse_integer`, which report bad values. Every select and every number with limits needs `validate`; `tools/test_generated_docs.py` checks that and that the host reads the key.
3. Read effective settings via `rust/host/stream/src/stream/config.rs` only. Precedence is app+device, app, device, host, preset (`for_device` in `rust/core/session/src/device_overrides.rs`). Saving goes through `save_setting` in `rust/host/web/src/web/config.rs`, which validates before the atomic write. Update tests in `catalog_parity.rs`, `settings30.rs` and `SettingsSchema.test.mjs`, including counts and extension/override lists.
4. Run `python3 tools/generated_docs.py`: it writes `{catalog_gen,retired_gen}.rs`, `rust/web/src/lib/schema/*.gen.ts` and the `## All settings` tables. A setting a game or device may override also shows on their pages (`rust/web/src/components/library/override-cascade.ts`, `OverrideCascade.test.mjs`). Update topic prose in `docs/configuration.md` and add a fragment under `rust/release/notes.d/`. Test `butterpollo-config` and run `node --test SettingsSchema.test.mjs SettingsHome.test.mjs SettingsTiers.test.mjs` in `rust/web/`.

## Nightjar

1. Link `[[desktop_setting]]` and `[[android_setting]]` in `client/protocol/policy/settings.toml`. Keep shared logic in policy. Run `python3 client/scripts/generate-settings.py`.
2. Desktop needs a `Settings` field with a doc comment, an entry in `SECTION_KEYS` and a UI row (`settings_rows`). Per-PC and per-game values are `Overrides` in `client/protocol/desktop-config/src/config/profiles.rs`. Android needs `preferences.xml`, tiers, `PreferenceReader` and updated `ROWS_AT_DEFAULTS` if visible counts change.
3. For `[[retired]]` or `[[renamed]]` update `PreferenceMigrations` and desktop serde aliases or `config/migrate.rs`. Run policy `settings_catalog`, desktop `settings_catalog_parity` and UI tests, Android `SettingsKeysTest` and `SettingsRowCountTest`, and `python3 client/scripts/test_generate_settings.py`.

## Both

A desktop text is its own key: the English literal inside `tr`, `trf` or `en`. Android's texts are in the matching `strings_*.xml`. Preview `python3 tools/i18n.py apply <spec.json> --dry-run`, then apply across all affected locales including TV overrides and desktop JSONL. Run `python3 tools/i18n.py check`, verify generators with `--check` and run the applicable build tiers. The web console finds its English texts by itself; its translations are in [rust/web/i18n/](../../../rust/web/i18n/README.md).
