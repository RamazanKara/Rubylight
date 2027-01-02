//! Generates `catalog_gen.rs` and `retired_gen.rs` into `$OUT_DIR` from `settings.toml`
//! (plus `settings.d/*.toml`) using the `toml` crate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::{env, fs};
use toml::{Table, Value};

static SOURCES: OnceLock<Vec<(PathBuf, String)>> = OnceLock::new();

fn key_loc(t: &Table, key: &str) -> String {
    let ctx = t.get("key").and_then(Value::as_str);
    find_key_loc(SOURCES.get().map(Vec::as_slice).unwrap_or(&[]), key, ctx)
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read(path).is_ok_and(|existing| existing == content.as_bytes()) {
        return;
    }
    fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn rs_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parse_toml_file(path: &Path) -> (Table, String) {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let tbl = toml::from_str::<Table>(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (tbl, raw)
}

fn merge_table(dst: &mut Table, src: Table, file: &Path) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(Value::Array(arr)), Value::Array(more)) => arr.extend(more),
            (Some(Value::Table(sub)), Value::Table(more)) => merge_table(sub, more, file),
            (Some(_), _) => panic!("{}: duplicate key {k:?}", file.display()),
            (None, val) => {
                dst.insert(k, val);
            }
        }
    }
}

fn find_key_loc(files: &[(PathBuf, String)], key: &str, context_key: Option<&str>) -> String {
    for (path, raw) in files {
        let mut in_context = context_key.is_none();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim_start();
            if let Some(ctx) = context_key
                && trimmed.starts_with("key =")
            {
                in_context = trimmed.contains(&format!("\"{ctx}\""));
            }
            if in_context
                && trimmed.starts_with(key)
                && trimmed[key.len()..].trim_start().starts_with('=')
            {
                return format!("{}:{}", path.display(), idx + 1);
            }
        }
    }
    files
        .first()
        .map(|(p, _)| format!("{}:1", p.display()))
        .unwrap_or_else(|| "settings.toml:1".to_owned())
}

fn load_split(base: &Path, dir: &Path) -> (Table, Vec<(PathBuf, String)>) {
    println!("cargo:rerun-if-changed={}", base.display());
    let (mut cat, base_raw) = parse_toml_file(base);
    let mut files = vec![(base.to_path_buf(), base_raw)];
    if dir.is_dir() {
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut parts: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
            .map(|e| e.expect("read dir entry").path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "toml"))
            .collect();
        parts.sort();
        for part in parts {
            println!("cargo:rerun-if-changed={}", part.display());
            let (sub, raw) = parse_toml_file(&part);
            merge_table(&mut cat, sub, &part);
            files.push((part, raw));
        }
    }
    (cat, files)
}

fn req_table<'a>(t: &'a Table, key: &str) -> &'a Table {
    t.get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("{}: expected table for key {key:?}", key_loc(t, key)))
}

fn req_array<'a>(t: &'a Table, key: &str) -> &'a [Value] {
    t.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("{}: expected array for key {key:?}", key_loc(t, key)))
}

fn req_tables<'a>(t: &'a Table, key: &str) -> Vec<&'a Table> {
    req_array(t, key)
        .iter()
        .map(|v| {
            v.as_table().unwrap_or_else(|| {
                panic!(
                    "{}: expected table in array {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            })
        })
        .collect()
}

fn req_str<'a>(t: &'a Table, key: &str) -> &'a str {
    t.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{}: expected string for key {key:?}", key_loc(t, key)))
}

fn opt_str<'a>(t: &'a Table, key: &str) -> Option<&'a str> {
    match t.get(key) {
        None => None,
        Some(v) => Some(v.as_str().unwrap_or_else(|| {
            panic!(
                "{}: expected string for optional key {key:?}, got {v:?}",
                key_loc(t, key)
            )
        })),
    }
}

fn req_int(t: &Table, key: &str) -> i64 {
    t.get(key)
        .and_then(Value::as_integer)
        .unwrap_or_else(|| panic!("{}: expected integer for key {key:?}", key_loc(t, key)))
}

fn bool_or(t: &Table, key: &str, default: bool) -> bool {
    match t.get(key) {
        None => default,
        Some(v) => v.as_bool().unwrap_or_else(|| {
            panic!(
                "{}: expected bool for key {key:?}, got {v:?}",
                key_loc(t, key)
            )
        }),
    }
}

fn req_str_vec<'a>(t: &'a Table, key: &str) -> Vec<&'a str> {
    req_array(t, key)
        .iter()
        .map(|v| {
            v.as_str().unwrap_or_else(|| {
                panic!(
                    "{}: expected string in array {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            })
        })
        .collect()
}

fn val_to_default_string(v: &Value) -> String {
    match v {
        Value::Boolean(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Integer(n) => n.to_string(),
        Value::Float(f) => f.to_string(),
        Value::String(s) => s.clone(),
        other => panic!("unexpected default value type: {other:?}"),
    }
}

fn select_choices<'a>(cat: &'a Table, entry: &'a Table) -> (Vec<&'a str>, bool) {
    let web = req_table(cat, "web");
    let control = req_table(entry, "control");
    let options = match control.get("options") {
        Some(Value::Array(a)) => a.as_slice(),
        None => req_array(req_table(web, "shared_options"), req_str(control, "options_ref")),
        other => panic!("unexpected control.options: {other:?}"),
    };
    let aliases = if let Some(aref) = opt_str(entry, "aliases_ref") {
        Some(req_table(req_table(web, "shared_aliases"), aref))
    } else {
        entry.get("aliases").map(|v| {
            v.as_table()
                .unwrap_or_else(|| panic!("expected table for aliases, got {v:?}"))
        })
    };
    let mut choices: Vec<&'a str> = Vec::new();
    for opt in options {
        let v = req_str(
            opt.as_table()
                .unwrap_or_else(|| panic!("expected option table, got {opt:?}")),
            "value",
        );
        if !v.is_empty() {
            choices.push(v);
        }
    }
    let mut letters = false;
    if let Some(al) = aliases {
        if let Some(Value::Table(spellings)) = al.get("spellings") {
            for (k, _) in spellings {
                if !choices.contains(&k.as_str()) {
                    choices.push(k.as_str());
                }
            }
        }
        letters = opt_str(al, "match") == Some("letters");
    }
    (choices, letters)
}

fn ordered_flagged_keys<'a>(
    rust: &'a Table,
    settings: &[&'a Table],
    by_key: &BTreeMap<&'a str, &'a Table>,
    order_key: &str,
    flag_key: &str,
) -> Vec<&'a str> {
    let mut keys = Vec::new();
    for key in req_str_vec(rust, order_key) {
        assert!(
            bool_or(by_key[key], flag_key, false),
            "{key} in {order_key} but {flag_key} is false"
        );
        keys.push(key);
    }
    for s in settings {
        let key = req_str(s, "key");
        if bool_or(s, flag_key, false) && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn render_catalog(cat: &Table) -> String {
    let settings = req_tables(cat, "setting");
    let mut by_key: BTreeMap<&str, &Table> = BTreeMap::new();
    for s in &settings {
        let k = req_str(s, "key");
        assert!(by_key.insert(k, *s).is_none(), "duplicate setting {k:?}");
    }
    let rust = req_table(cat, "rust");

    let mut lines = vec![
        "use super::{".to_owned(),
        "    BitrateAdaptation, Config, DisplayAdjust, MAX_STREAM_RESOLUTION, PrivacyCurtainMode,".to_owned(),
        "    QuickSuspendMode, RemoteTakeoverConfirm, RemoveRemoteMonitor, SwapChainChoice, TouchMode,".to_owned(),
        "    UpdatesMode, invalid, parse_boolean, parse_display_sizes, parse_integer,".to_owned(),
        "    parse_max_stream_resolution, unquote,".to_owned(),
        "};".to_owned(),
        "use anyhow::{Result, bail};".to_owned(),
        "use std::path::PathBuf;".to_owned(),
        String::new(),
        "#[cfg(test)]".to_owned(),
        format!("pub const SETTING_COUNT: usize = {};", settings.len()),
        String::new(),
        "pub const DEFAULT_VOICE_CHAT_APPS: &[&str] = &[".to_owned(),
    ];
    for app in req_str_vec(by_key["voice_chat_apps"], "default") {
        lines.push(format!("    {},", rs_str(app)));
    }
    lines.push("];".to_owned());

    lines.push("pub const HARDWARE_METRICS: &[&str] = &[".to_owned());
    for metric in req_str_vec(rust, "hardware_metrics") {
        lines.push(format!("    {},", rs_str(metric)));
    }
    lines.push("];".to_owned());

    lines.push("pub const OVERRIDE_ALLOWED: &[&str] = &[".to_owned());
    for key in ordered_flagged_keys(rust, &settings, &by_key, "override_order", "override_allowed")
    {
        lines.push(format!("    {},", rs_str(key)));
    }
    lines.push("];".to_owned());

    let restart_order = ordered_flagged_keys(rust, &settings, &by_key, "restart_order", "restart");
    lines.push("pub const RESTART_KEYS: &[&str] = &[".to_owned());
    for key in &restart_order {
        lines.push(format!("    {},", rs_str(key)));
    }
    lines.push("];".to_owned());

    lines.push("pub(super) const RESTART_DEFAULTS: &[(&str, &str)] = &[".to_owned());
    for key in &restart_order {
        let def = val_to_default_string(by_key[key].get("default").expect("default"));
        lines.push(format!("    ({}, {}),", rs_str(key), rs_str(&def)));
    }
    lines.push("];".to_owned());

    lines.push("pub const SETTINGS_30: &[(&str, &str)] = &[".to_owned());
    for key in ordered_flagged_keys(rust, &settings, &by_key, "settings_30_order", "settings_30") {
        let entry = by_key[key];
        lines.push(format!(
            "    ({}, {}),",
            rs_str(key),
            rs_str(req_str(entry, "settings_30_default"))
        ));
    }
    lines.push("];".to_owned());

    lines.push("pub(super) const CHOICES: &[(&str, bool, &[&str])] = &[".to_owned());
    for entry in &settings {
        let Some(Value::Table(v)) = entry.get("validate") else {
            continue;
        };
        if req_str(v, "kind") != "select" {
            continue;
        }
        let (choices, letters) = select_choices(cat, entry);
        let lits: Vec<String> = choices.iter().map(|s| rs_str(s)).collect();
        lines.push(format!(
            "    ({}, {}, &[{}]),",
            rs_str(req_str(entry, "key")),
            letters,
            lits.join(", ")
        ));
    }
    lines.push("];".to_owned());

    lines.extend([
        "pub(super) fn validate_changed(next: &Config, changed: &dyn Fn(&str) -> bool) -> Result<()> {".to_owned(),
        "    for (key, _, choices) in CHOICES {".to_owned(),
        "        if changed(key)".to_owned(),
        "            && !super::save::valid_choice(key, unquote(next.values[*key].trim()), choices)".to_owned(),
        "        {".to_owned(),
        "            let choices = choices.join(\", \");".to_owned(),
        "            bail!(\"{key} must be one of {choices}\");".to_owned(),
        "        }".to_owned(),
        "    }".to_owned(),
        "    let check_tristate = |key: &str| -> Result<()> {".to_owned(),
        "        if changed(key) {".to_owned(),
        "            let value = unquote(next.values[key].trim());".to_owned(),
        "            if value != \"auto\" && parse_boolean(value).is_none() {".to_owned(),
        "                bail!(\"{key} must be auto, enabled or disabled\");".to_owned(),
        "            }".to_owned(),
        "        }".to_owned(),
        "        Ok(())".to_owned(),
        "    };".to_owned(),
    ]);

    for entry in &settings {
        let Some(Value::Table(v)) = entry.get("validate") else {
            continue;
        };
        let key = req_str(entry, "key");
        match req_str(v, "kind") {
            "select" | "host" => {}
            "int_range" => {
                let (lo, hi) = (req_int(v, "min"), req_int(v, "max"));
                lines.push(format!(
                    "    if changed({k}) && !parse_integer(&next.values[{k}]).is_some_and(|n| ({lo}..={hi}).contains(&n)) {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(req_str(v, "error"))
                ));
            }
            "tristate" => {
                lines.push(format!("    check_tristate({})?;", rs_str(key)));
            }
            "swap_chain" => {
                lines.push(format!(
                    "    if changed({k}) && SwapChainChoice::parse(&next.values[{k}]).is_none() {{ bail!(\"{key} must be auto, enable, enabled or disabled\"); }}",
                    k = rs_str(key)
                ));
            }
            "display_sizes" => {
                lines.push(format!(
                    "    if changed({k}) {{ parse_display_sizes(&next.list({k}))?; }}",
                    k = rs_str(key)
                ));
            }
            "max_stream_resolution" => {
                lines.push(
                    "    if changed(MAX_STREAM_RESOLUTION) { parse_max_stream_resolution(&next.values[MAX_STREAM_RESOLUTION])?; }".to_owned(),
                );
            }
            "bool" => {
                lines.push(format!(
                    "    if changed({k}) && parse_boolean(&next.values[{k}]).is_none() {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(req_str(v, "error"))
                ));
            }
            "zero_or_range" => {
                let (lo, hi) = (req_int(v, "min"), req_int(v, "max"));
                lines.push(format!(
                    "    if changed({k}) && !parse_integer(&next.values[{k}]).is_some_and(|n| n == 0 || ({lo}..={hi}).contains(&n)) {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(req_str(v, "error"))
                ));
            }
            "hardware_metrics_list" => {
                lines.push(format!(
                    "    if changed({k}) {{ for metric in next.list({k}) {{ if !HARDWARE_METRICS.contains(&metric.as_str()) {{ bail!(\"unknown hardware metric: {{metric}}\"); }} }} }}",
                    k = rs_str(key)
                ));
            }
            other => panic!("unknown validation kind: {other:?}"),
        }
    }
    lines.extend([
        "    Ok(())".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl Config {".to_owned(),
        "    fn check_range(&self, key: &str, value: i64, default: i64, range: std::ops::RangeInclusive<i64>) -> i64 {".to_owned(),
        "        if range.contains(&value) { value } else { invalid(key, self.get(key, \"\")); default }".to_owned(),
        "    }".to_owned(),
    ]);

    for entry in &settings {
        let Some(Value::Table(acc)) = entry.get("rust_accessor") else {
            continue;
        };
        let key = req_str(entry, "key");
        let method = req_str(acc, "method");
        let k = rs_str(key);
        match req_str(acc, "kind") {
            "bool" => {
                let df = bool_or(entry, "default", false);
                lines.push(format!(
                    "    pub fn {method}(&self) -> bool {{ self.boolean({k}, {df}) }}"
                ));
            }
            "clamped_int" => {
                let df = req_int(entry, "default");
                let (lo, hi, ret) = (req_int(acc, "min"), req_int(acc, "max"), req_str(acc, "ret"));
                lines.push(format!(
                    "    pub fn {method}(&self) -> {ret} {{ self.integer({k}, {df}).clamp({lo}, {hi}) as {ret} }}"
                ));
            }
            "ranged_int" => {
                let df = req_int(entry, "default");
                let (lo, hi, ret) = (req_int(acc, "min"), req_int(acc, "max"), req_str(acc, "ret"));
                lines.push(format!(
                    "    pub fn {method}(&self) -> {ret} {{ self.check_range({k}, self.integer({k}, {df}), {df}, {lo}..={hi}) as {ret} }}"
                ));
            }
            "mib_bytes" => {
                let df = req_int(entry, "default");
                let lo = req_int(acc, "min");
                let hi_expr = opt_str(acc, "max_expr")
                    .map(|s| s.replace("(1024 * 1024)", "MIB"))
                    .unwrap_or_else(|| req_int(acc, "max").to_string());
                lines.push(format!(
                    "    pub fn {method}(&self) -> u64 {{ const MIB: i64 = 1024 * 1024; let mib = self.check_range({k}, self.integer({k}, {df}), {df}, {lo}..={hi_expr}); (mib * MIB) as u64 }}"
                ));
            }
            "set_int" => {
                let df = req_int(entry, "default");
                let ret = req_str(acc, "ret");
                let pat: Vec<String> = req_array(acc, "allowed")
                    .iter()
                    .map(|v| {
                        v.as_integer()
                            .unwrap_or_else(|| panic!("expected int in allowed, got {v:?}"))
                            .to_string()
                    })
                    .collect();
                lines.push(format!(
                    "    pub fn {method}(&self) -> {ret} {{ let value = self.integer({k}, {df}); if matches!(value, {pat}) {{ value as {ret} }} else {{ invalid({k}, self.get({k}, \"\")); {df} }} }}",
                    pat = pat.join(" | ")
                ));
            }
            "opt_path" => {
                lines.push(format!(
                    "    pub fn {method}(&self) -> Option<PathBuf> {{ let value = unquote(self.get({k}, \"\").trim()).trim(); (!value.is_empty()).then(|| PathBuf::from(value)) }}"
                ));
            }
            kind @ ("enum_ci" | "enum_exact") => {
                let df = req_str(entry, "default");
                let ret = req_str(acc, "ret");
                let variants: Vec<(&str, &str)> = req_array(acc, "variants")
                    .iter()
                    .map(|pair| {
                        let a = pair
                            .as_array()
                            .unwrap_or_else(|| panic!("expected variant pair array, got {pair:?}"));
                        (
                            a[0].as_str().expect("variant name str"),
                            a[1].as_str().expect("variant expr str"),
                        )
                    })
                    .collect();
                let default_variant = variants
                    .iter()
                    .find(|(name, _)| *name == df)
                    .expect("default variant")
                    .1;
                lines.push(format!("    pub fn {method}(&self) -> {ret} {{"));
                if kind == "enum_ci" {
                    lines.push(format!(
                        "        let value = self.get({k}, {});",
                        rs_str(df)
                    ));
                    lines.push(
                        "        match unquote(value.trim()).to_ascii_lowercase().as_str() {"
                            .to_owned(),
                    );
                } else {
                    lines.push(format!(
                        "        let value = unquote(self.get({k}, {}).trim()).trim();",
                        rs_str(df)
                    ));
                    lines.push("        match value {".to_owned());
                }
                for (name, variant) in &variants {
                    lines.push(format!("            {} => {variant},", rs_str(name)));
                }
                lines.push(format!(
                    "            _ => {{ invalid({k}, value); {default_variant} }}"
                ));
                lines.push("        }".to_owned());
                lines.push("    }".to_owned());
            }
            other => panic!("unknown rust_accessor kind: {other:?}"),
        }
    }
    lines.push("}".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn render_retired(cat: &Table) -> String {
    let ret = req_table(cat, "retired");
    let mut lines = vec!["pub const RETIRED_VALUES: &[(&str, &str, &str)] = &[".to_owned()];
    for item in req_tables(ret, "values") {
        lines.push(format!(
            "    ({}, {}, {}),",
            rs_str(req_str(item, "key")),
            rs_str(req_str(item, "old")),
            rs_str(req_str(item, "current"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const RENAMED_KEYS: &[(&str, &str)] = &[".to_owned());
    for item in req_tables(ret, "renamed") {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(req_str(item, "old")),
            rs_str(req_str(item, "current"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const LIBRARY_PREFIXES: &[&str] = &[".to_owned());
    for p in req_str_vec(ret, "library_prefixes") {
        lines.push(format!("    {},", rs_str(p)));
    }
    lines.push("];".to_owned());
    let hist: Vec<String> = req_str_vec(ret, "library_history_prefixes")
        .iter()
        .map(|s| rs_str(s))
        .collect();
    lines.push(format!(
        "pub const LIBRARY_HISTORY_PREFIXES: &[&str] = &[{}];",
        hist.join(", ")
    ));
    lines.push("pub const LIBRARY_SYNC_OPTIONS: &[(&str, &str, &[&str])] = &[".to_owned());
    for item in req_tables(ret, "library_sync_options") {
        let scope = if req_str(item, "scope") == "all" {
            "LIBRARY_PREFIXES"
        } else {
            "LIBRARY_HISTORY_PREFIXES"
        };
        lines.push(format!(
            "    ({}, {}, {scope}),",
            rs_str(req_str(item, "option")),
            rs_str(req_str(item, "default"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const REMOVED_KEYS: &[&str] = &[".to_owned());
    for k in req_str_vec(ret, "removed") {
        lines.push(format!("    {},", rs_str(k)));
    }
    lines.push("];".to_owned());
    let rpref: Vec<String> = req_str_vec(ret, "removed_prefixes")
        .iter()
        .map(|s| rs_str(s))
        .collect();
    lines.push(format!(
        "pub const REMOVED_PREFIXES: &[&str] = &[{}];",
        rpref.join(", ")
    ));
    lines.push("pub const FOLDED_KEYS: &[&str] = &[".to_owned());
    for k in req_str_vec(ret, "folded") {
        lines.push(format!("    {},", rs_str(k)));
    }
    lines.push("];".to_owned());
    lines.push("pub const MIN_QP: &[(&str, i64)] = &[".to_owned());
    for item in req_tables(ret, "min_qp") {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(req_str(item, "key")),
            req_int(item, "default")
        ));
    }
    lines.push("];".to_owned());
    let rapp: Vec<String> = req_str_vec(ret, "removed_app_keys")
        .iter()
        .map(|s| rs_str(s))
        .collect();
    lines.push(format!(
        "pub const REMOVED_APP_KEYS: &[&str] = &[{}];",
        rapp.join(", ")
    ));
    lines.push("pub const RENAMED_APP_SWITCHES: &[(&str, &str)] = &[".to_owned());
    for item in req_tables(ret, "renamed_app_switches") {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(req_str(item, "old")),
            rs_str(req_str(item, "current"))
        ));
    }
    lines.push("];".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let (cat, files) = load_split(Path::new("settings.toml"), Path::new("settings.d"));
    let _ = SOURCES.set(files);
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    write_if_changed(&out_dir.join("catalog_gen.rs"), &render_catalog(&cat));
    write_if_changed(&out_dir.join("retired_gen.rs"), &render_retired(&cat));
}
