//! Generates `catalog_gen.rs` and `retired_gen.rs` into `$OUT_DIR` from `settings.toml`
//! (plus `settings.d/*.toml`) using `toml` and `serde`.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::{env, fs};
use toml::{Spanned, Value};

#[derive(Clone)]
struct Loc {
    file: PathBuf,
    line: usize,
}

impl fmt::Display for Loc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

fn line_of(raw: &str, offset: usize) -> usize {
    raw[..offset.min(raw.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

fn loc_of<T>(path: &Path, raw: &str, spanned: &Spanned<T>) -> Loc {
    Loc {
        file: path.to_path_buf(),
        line: line_of(raw, spanned.span().start),
    }
}

fn parse_toml<T: serde::de::DeserializeOwned>(path: &Path) -> (T, String) {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let parsed = toml::from_str::<T>(&raw).unwrap_or_else(|e| {
        if let Some(span) = e.span() {
            panic!("{}:{}: {e}", path.display(), line_of(&raw, span.start));
        }
        panic!("{}: {e}", path.display());
    });
    (parsed, raw)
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct BaseCatalog {
    docs: DocsSection,
    rust: RustSection,
    web: WebSection,
    retired: RetiredSection,
    #[serde(default)]
    setting: Vec<Setting>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TopicFile {
    #[serde(default)]
    setting: Vec<Setting>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct DocsSection {
    sections: Vec<DocSection>,
    outside_console: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct DocSection {
    heading: String,
    keys: Vec<String>,
    before_note: Option<String>,
    after_note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RustSection {
    hardware_metrics: Vec<String>,
    override_order: Vec<Spanned<String>>,
    restart_order: Vec<Spanned<String>>,
    settings_30_order: Vec<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct WebSection {
    shared_options: BTreeMap<String, Vec<ControlOption>>,
    shared_aliases: BTreeMap<String, Aliases>,
    always_on: Option<Value>,
    automatic_keys: Option<Value>,
    debug_group: Option<Value>,
    diagnostics: Option<Value>,
    folded_groups: Option<Value>,
    games_page_keys: Option<Value>,
    launcher_groups: Option<Value>,
    main_budget: Option<Value>,
    main_sections: Option<Value>,
    origin_category: Option<Value>,
    trailing_groups: Option<Value>,
    update_keys: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct ControlOption {
    value: String,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Aliases {
    #[serde(rename = "match")]
    match_mode: Option<String>,
    #[serde(default)]
    spellings: toml::Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetiredSection {
    values: Vec<RetiredValue>,
    renamed: Vec<RenamedKey>,
    library_prefixes: Vec<String>,
    library_history_prefixes: Vec<String>,
    library_sync_options: Vec<LibrarySyncOption>,
    removed: Vec<String>,
    removed_prefixes: Vec<String>,
    folded: Vec<String>,
    min_qp: Vec<MinQp>,
    removed_app_keys: Vec<String>,
    renamed_app_switches: Vec<RenamedKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetiredValue {
    key: String,
    old: String,
    current: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenamedKey {
    old: String,
    current: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LibrarySyncOption {
    option: String,
    default: String,
    scope: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MinQp {
    key: String,
    default: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Setting {
    key: Spanned<String>,
    #[serde(rename = "type")]
    kind: String,
    default: Option<Spanned<Value>>,
    #[serde(default)]
    override_allowed: bool,
    #[serde(default)]
    restart: bool,
    #[serde(default)]
    settings_30: bool,
    settings_30_default: Option<Spanned<String>>,
    validate: Option<Validate>,
    rust_accessor: Option<RustAccessor>,
    control: Option<Control>,
    aliases: Option<Aliases>,
    aliases_ref: Option<Spanned<String>>,
    advanced: Option<Value>,
    category: Option<Value>,
    caution_when: Option<Value>,
    default_text: Option<Value>,
    description: Option<Value>,
    details: Option<Value>,
    doc_default: Option<Value>,
    doc_hidden: Option<bool>,
    doc_section: Option<String>,
    doc_summary: Option<Value>,
    group: Option<Value>,
    host_gated: Option<Value>,
    host_reason: Option<Value>,
    inactive_hint: Option<Value>,
    label: Option<Value>,
    part: Option<Value>,
    part_of: Option<Value>,
    pending: Option<Value>,
    required_when: Option<Value>,
    search: Option<Value>,
    tier: Option<Value>,
    visible_when: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Validate {
    kind: Spanned<String>,
    min: Option<i64>,
    max: Option<i64>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct RustAccessor {
    kind: Spanned<String>,
    method: String,
    ret: Option<String>,
    min: Option<i64>,
    max: Option<i64>,
    max_expr: Option<String>,
    allowed: Option<Vec<i64>>,
    variants: Option<Vec<[String; 2]>>,
    doc: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Control {
    kind: Option<String>,
    options: Option<Vec<ControlOption>>,
    options_ref: Option<Spanned<String>>,
    browse: Option<Value>,
    daily: Option<Value>,
    fixed: Option<Value>,
    max: Option<Value>,
    min: Option<Value>,
    mono: Option<Value>,
    placeholder: Option<Value>,
    pnp: Option<Value>,
    presets: Option<Value>,
    step: Option<Value>,
    time: Option<Value>,
    unit: Option<Value>,
}

struct SettingEntry {
    setting: Setting,
    file: PathBuf,
    raw: String,
    loc: Loc,
}

impl SettingEntry {
    fn key(&self) -> &str {
        self.setting.key.get_ref()
    }

    fn span_loc<T>(&self, sp: &Spanned<T>) -> Loc {
        loc_of(&self.file, &self.raw, sp)
    }

    fn default_val(&self) -> (&Value, Loc) {
        let sp = self
            .setting
            .default
            .as_ref()
            .unwrap_or_else(|| panic!("{}: missing `default` for {:?}", self.loc, self.key()));
        (sp.get_ref(), self.span_loc(sp))
    }

    fn default_int(&self) -> i64 {
        let (val, loc) = self.default_val();
        val.as_integer().unwrap_or_else(|| {
            panic!(
                "{loc}: expected integer `default` for {:?}, got {val:?}",
                self.key()
            )
        })
    }

    fn default_bool(&self) -> bool {
        match &self.setting.default {
            None => false,
            Some(sp) => sp.get_ref().as_bool().unwrap_or_else(|| {
                panic!(
                    "{}: expected bool `default` for {:?}, got {:?}",
                    self.span_loc(sp),
                    self.key(),
                    sp.get_ref()
                )
            }),
        }
    }

    fn default_str(&self) -> &str {
        let (val, loc) = self.default_val();
        val.as_str().unwrap_or_else(|| {
            panic!(
                "{loc}: expected string `default` for {:?}, got {val:?}",
                self.key()
            )
        })
    }

    fn default_str_vec(&self) -> Vec<&str> {
        let (val, loc) = self.default_val();
        val.as_array()
            .unwrap_or_else(|| {
                panic!(
                    "{loc}: expected array `default` for {:?}, got {val:?}",
                    self.key()
                )
            })
            .iter()
            .map(|v| {
                v.as_str().unwrap_or_else(|| {
                    panic!(
                        "{loc}: expected string in `default` array for {:?}, got {v:?}",
                        self.key()
                    )
                })
            })
            .collect()
    }
}

fn val_to_default_string(v: &Value, loc: &Loc) -> String {
    match v {
        Value::Boolean(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Integer(n) => n.to_string(),
        Value::Float(f) => f.to_string(),
        Value::String(s) => s.clone(),
        other => panic!("{loc}: unexpected default value type: {other:?}"),
    }
}

fn select_choices<'a>(web: &'a WebSection, entry: &'a SettingEntry) -> (Vec<&'a str>, bool) {
    let control = entry.setting.control.as_ref().unwrap_or_else(|| {
        panic!(
            "{}: select setting {:?} is missing `control`",
            entry.loc,
            entry.key()
        )
    });
    let options: &[ControlOption] = if let Some(opts) = &control.options {
        opts
    } else if let Some(oref) = &control.options_ref {
        web.shared_options.get(oref.get_ref()).unwrap_or_else(|| {
            panic!(
                "{}: unknown `control.options_ref` {:?}",
                entry.span_loc(oref),
                oref.get_ref()
            )
        })
    } else {
        panic!(
            "{}: select setting {:?} requires `control.options` or `control.options_ref`",
            entry.loc,
            entry.key()
        )
    };
    let aliases: Option<&Aliases> = if let Some(aref) = &entry.setting.aliases_ref {
        Some(web.shared_aliases.get(aref.get_ref()).unwrap_or_else(|| {
            panic!(
                "{}: unknown `aliases_ref` {:?}",
                entry.span_loc(aref),
                aref.get_ref()
            )
        }))
    } else {
        entry.setting.aliases.as_ref()
    };
    let mut choices: Vec<&'a str> = Vec::new();
    for opt in options {
        if !opt.value.is_empty() {
            choices.push(opt.value.as_str());
        }
    }
    let mut letters = false;
    if let Some(al) = aliases {
        for (k, _) in &al.spellings {
            if !choices.contains(&k.as_str()) {
                choices.push(k.as_str());
            }
        }
        letters = al.match_mode.as_deref() == Some("letters");
    }
    (choices, letters)
}

fn ordered_flagged_keys<'a>(
    base: (&Path, &str),
    order: (&str, &'a [Spanned<String>]),
    settings: &'a [SettingEntry],
    by_key: &BTreeMap<&'a str, &'a SettingEntry>,
    flag_name: &str,
    flag: impl Fn(&Setting) -> bool,
) -> Vec<&'a str> {
    let (base_path, base_raw) = base;
    let (order_name, order_items) = order;
    let mut keys = Vec::new();
    for item in order_items {
        let key = item.get_ref().as_str();
        let loc = loc_of(base_path, base_raw, item);
        let entry = by_key.get(key).unwrap_or_else(|| {
            panic!("{loc}: unknown setting {key:?} in [rust].{order_name}");
        });
        assert!(
            flag(&entry.setting),
            "{loc}: {key:?} in [rust].{order_name} but {flag_name} is false (defined at {})",
            entry.loc
        );
        keys.push(key);
    }
    for entry in settings {
        let key = entry.key();
        if flag(&entry.setting) && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn load_catalog(base: &Path, dir: &Path) -> (BaseCatalog, String, Vec<SettingEntry>) {
    println!("cargo:rerun-if-changed={}", base.display());
    let (mut cat, base_raw) = parse_toml::<BaseCatalog>(base);
    let mut entries = Vec::new();
    for s in std::mem::take(&mut cat.setting) {
        let loc = loc_of(base, &base_raw, &s.key);
        entries.push(SettingEntry {
            setting: s,
            file: base.to_path_buf(),
            raw: base_raw.clone(),
            loc,
        });
    }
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
            let (topic, raw) = parse_toml::<TopicFile>(&part);
            for s in topic.setting {
                let loc = loc_of(&part, &raw, &s.key);
                entries.push(SettingEntry {
                    setting: s,
                    file: part.clone(),
                    raw: raw.clone(),
                    loc,
                });
            }
        }
    }
    (cat, base_raw, entries)
}

fn render_catalog(
    base_path: &Path,
    base_raw: &str,
    cat: &BaseCatalog,
    settings: &[SettingEntry],
) -> String {
    let mut by_key: BTreeMap<&str, &SettingEntry> = BTreeMap::new();
    for entry in settings {
        let k = entry.key();
        if let Some(prev) = by_key.insert(k, entry) {
            panic!(
                "{}: duplicate setting {k:?} (first defined at {})",
                entry.loc, prev.loc
            );
        }
    }
    let rust = &cat.rust;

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
    let voice_apps = by_key.get("voice_chat_apps").unwrap_or_else(|| {
        panic!(
            "{}: missing setting \"voice_chat_apps\"",
            base_path.display()
        )
    });
    for app in voice_apps.default_str_vec() {
        lines.push(format!("    {},", rs_str(app)));
    }
    lines.push("];".to_owned());

    lines.push("pub const HARDWARE_METRICS: &[&str] = &[".to_owned());
    for metric in &rust.hardware_metrics {
        lines.push(format!("    {},", rs_str(metric)));
    }
    lines.push("];".to_owned());

    lines.push("pub const OVERRIDE_ALLOWED: &[&str] = &[".to_owned());
    for key in ordered_flagged_keys(
        (base_path, base_raw),
        ("override_order", &rust.override_order),
        settings,
        &by_key,
        "override_allowed",
        |s| s.override_allowed,
    ) {
        lines.push(format!("    {},", rs_str(key)));
    }
    lines.push("];".to_owned());

    let restart_order = ordered_flagged_keys(
        (base_path, base_raw),
        ("restart_order", &rust.restart_order),
        settings,
        &by_key,
        "restart",
        |s| s.restart,
    );
    lines.push("pub const RESTART_KEYS: &[&str] = &[".to_owned());
    for key in &restart_order {
        lines.push(format!("    {},", rs_str(key)));
    }
    lines.push("];".to_owned());

    lines.push("pub(super) const RESTART_DEFAULTS: &[(&str, &str)] = &[".to_owned());
    for key in &restart_order {
        let (val, loc) = by_key[key].default_val();
        let def = val_to_default_string(val, &loc);
        lines.push(format!("    ({}, {}),", rs_str(key), rs_str(&def)));
    }
    lines.push("];".to_owned());

    lines.push("pub const SETTINGS_30: &[(&str, &str)] = &[".to_owned());
    for key in ordered_flagged_keys(
        (base_path, base_raw),
        ("settings_30_order", &rust.settings_30_order),
        settings,
        &by_key,
        "settings_30",
        |s| s.settings_30,
    ) {
        let entry = by_key[key];
        let s30_def = entry
            .setting
            .settings_30_default
            .as_ref()
            .unwrap_or_else(|| {
                panic!(
                    "{}: setting {key:?} has settings_30 = true without `settings_30_default`",
                    entry.loc
                )
            });
        lines.push(format!(
            "    ({}, {}),",
            rs_str(key),
            rs_str(s30_def.get_ref())
        ));
    }
    lines.push("];".to_owned());

    lines.push("pub(super) const CHOICES: &[(&str, bool, &[&str])] = &[".to_owned());
    for entry in settings {
        let Some(v) = &entry.setting.validate else {
            continue;
        };
        if v.kind.get_ref() != "select" {
            continue;
        }
        let (choices, letters) = select_choices(&cat.web, entry);
        let lits: Vec<String> = choices.iter().map(|s| rs_str(s)).collect();
        lines.push(format!(
            "    ({}, {}, &[{}]),",
            rs_str(entry.key()),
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

    for entry in settings {
        let Some(v) = &entry.setting.validate else {
            continue;
        };
        let key = entry.key();
        let vloc = entry.span_loc(&v.kind);
        match v.kind.get_ref().as_str() {
            "select" | "host" => {}
            "int_range" => {
                let lo = v
                    .min
                    .unwrap_or_else(|| panic!("{vloc}: int_range requires `min`"));
                let hi = v
                    .max
                    .unwrap_or_else(|| panic!("{vloc}: int_range requires `max`"));
                let err = v
                    .error
                    .as_deref()
                    .unwrap_or_else(|| panic!("{vloc}: int_range requires `error`"));
                lines.push(format!(
                    "    if changed({k}) && !parse_integer(&next.values[{k}]).is_some_and(|n| ({lo}..={hi}).contains(&n)) {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(err)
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
                let err = v
                    .error
                    .as_deref()
                    .unwrap_or_else(|| panic!("{vloc}: bool validation requires `error`"));
                lines.push(format!(
                    "    if changed({k}) && parse_boolean(&next.values[{k}]).is_none() {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(err)
                ));
            }
            "zero_or_range" => {
                let lo = v
                    .min
                    .unwrap_or_else(|| panic!("{vloc}: zero_or_range requires `min`"));
                let hi = v
                    .max
                    .unwrap_or_else(|| panic!("{vloc}: zero_or_range requires `max`"));
                let err = v
                    .error
                    .as_deref()
                    .unwrap_or_else(|| panic!("{vloc}: zero_or_range requires `error`"));
                lines.push(format!(
                    "    if changed({k}) && !parse_integer(&next.values[{k}]).is_some_and(|n| n == 0 || ({lo}..={hi}).contains(&n)) {{ bail!({err}); }}",
                    k = rs_str(key),
                    err = rs_str(err)
                ));
            }
            "hardware_metrics_list" => {
                lines.push(format!(
                    "    if changed({k}) {{ for metric in next.list({k}) {{ if !HARDWARE_METRICS.contains(&metric.as_str()) {{ bail!(\"unknown hardware metric: {{metric}}\"); }} }} }}",
                    k = rs_str(key)
                ));
            }
            other => panic!("{vloc}: unknown validation kind: {other:?}"),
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

    for entry in settings {
        let Some(acc) = &entry.setting.rust_accessor else {
            continue;
        };
        let key = entry.key();
        let method = &acc.method;
        let k = rs_str(key);
        let aloc = entry.span_loc(&acc.kind);
        match acc.kind.get_ref().as_str() {
            "bool" => {
                let df = entry.default_bool();
                lines.push(format!(
                    "    pub fn {method}(&self) -> bool {{ self.boolean({k}, {df}) }}"
                ));
            }
            "clamped_int" => {
                let df = entry.default_int();
                let lo = acc
                    .min
                    .unwrap_or_else(|| panic!("{aloc}: clamped_int requires `min`"));
                let hi = acc
                    .max
                    .unwrap_or_else(|| panic!("{aloc}: clamped_int requires `max`"));
                let ret = acc
                    .ret
                    .as_deref()
                    .unwrap_or_else(|| panic!("{aloc}: clamped_int requires `ret`"));
                lines.push(format!(
                    "    pub fn {method}(&self) -> {ret} {{ self.integer({k}, {df}).clamp({lo}, {hi}) as {ret} }}"
                ));
            }
            "ranged_int" => {
                let df = entry.default_int();
                let lo = acc
                    .min
                    .unwrap_or_else(|| panic!("{aloc}: ranged_int requires `min`"));
                let hi = acc
                    .max
                    .unwrap_or_else(|| panic!("{aloc}: ranged_int requires `max`"));
                let ret = acc
                    .ret
                    .as_deref()
                    .unwrap_or_else(|| panic!("{aloc}: ranged_int requires `ret`"));
                lines.push(format!(
                    "    pub fn {method}(&self) -> {ret} {{ self.check_range({k}, self.integer({k}, {df}), {df}, {lo}..={hi}) as {ret} }}"
                ));
            }
            "mib_bytes" => {
                let df = entry.default_int();
                let lo = acc
                    .min
                    .unwrap_or_else(|| panic!("{aloc}: mib_bytes requires `min`"));
                let hi_expr = acc
                    .max_expr
                    .as_deref()
                    .map(|s| s.replace("(1024 * 1024)", "MIB"))
                    .unwrap_or_else(|| {
                        acc.max
                            .unwrap_or_else(|| {
                                panic!("{aloc}: mib_bytes requires `max` or `max_expr`")
                            })
                            .to_string()
                    });
                lines.push(format!(
                    "    pub fn {method}(&self) -> u64 {{ const MIB: i64 = 1024 * 1024; let mib = self.check_range({k}, self.integer({k}, {df}), {df}, {lo}..={hi_expr}); (mib * MIB) as u64 }}"
                ));
            }
            "set_int" => {
                let df = entry.default_int();
                let ret = acc
                    .ret
                    .as_deref()
                    .unwrap_or_else(|| panic!("{aloc}: set_int requires `ret`"));
                let allowed = acc
                    .allowed
                    .as_ref()
                    .unwrap_or_else(|| panic!("{aloc}: set_int requires `allowed`"));
                let pat: Vec<String> = allowed.iter().map(i64::to_string).collect();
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
                let df = entry.default_str();
                let ret = acc
                    .ret
                    .as_deref()
                    .unwrap_or_else(|| panic!("{aloc}: {kind} requires `ret`"));
                let variants = acc
                    .variants
                    .as_ref()
                    .unwrap_or_else(|| panic!("{aloc}: {kind} requires `variants`"));
                let default_variant =
                    variants
                        .iter()
                        .find(|[name, _]| name == df)
                        .unwrap_or_else(|| {
                            panic!("{aloc}: default {df:?} not found in `variants` for {key:?}")
                        })[1]
                        .as_str();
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
                for [name, variant] in variants {
                    lines.push(format!("            {} => {variant},", rs_str(name)));
                }
                lines.push(format!(
                    "            _ => {{ invalid({k}, value); {default_variant} }}"
                ));
                lines.push("        }".to_owned());
                lines.push("    }".to_owned());
            }
            other => panic!("{aloc}: unknown rust_accessor kind: {other:?}"),
        }
    }
    lines.push("}".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn render_retired(ret: &RetiredSection) -> String {
    let mut lines = vec!["pub const RETIRED_VALUES: &[(&str, &str, &str)] = &[".to_owned()];
    for item in &ret.values {
        lines.push(format!(
            "    ({}, {}, {}),",
            rs_str(&item.key),
            rs_str(&item.old),
            rs_str(&item.current)
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const RENAMED_KEYS: &[(&str, &str)] = &[".to_owned());
    for item in &ret.renamed {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(&item.old),
            rs_str(&item.current)
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const LIBRARY_PREFIXES: &[&str] = &[".to_owned());
    for p in &ret.library_prefixes {
        lines.push(format!("    {},", rs_str(p)));
    }
    lines.push("];".to_owned());
    let hist: Vec<String> = ret
        .library_history_prefixes
        .iter()
        .map(|s| rs_str(s))
        .collect();
    lines.push(format!(
        "pub const LIBRARY_HISTORY_PREFIXES: &[&str] = &[{}];",
        hist.join(", ")
    ));
    lines.push("pub const LIBRARY_SYNC_OPTIONS: &[(&str, &str, &[&str])] = &[".to_owned());
    for item in &ret.library_sync_options {
        let scope = if item.scope == "all" {
            "LIBRARY_PREFIXES"
        } else {
            "LIBRARY_HISTORY_PREFIXES"
        };
        lines.push(format!(
            "    ({}, {}, {scope}),",
            rs_str(&item.option),
            rs_str(&item.default)
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const REMOVED_KEYS: &[&str] = &[".to_owned());
    for k in &ret.removed {
        lines.push(format!("    {},", rs_str(k)));
    }
    lines.push("];".to_owned());
    let rpref: Vec<String> = ret.removed_prefixes.iter().map(|s| rs_str(s)).collect();
    lines.push(format!(
        "pub const REMOVED_PREFIXES: &[&str] = &[{}];",
        rpref.join(", ")
    ));
    lines.push("pub const FOLDED_KEYS: &[&str] = &[".to_owned());
    for k in &ret.folded {
        lines.push(format!("    {},", rs_str(k)));
    }
    lines.push("];".to_owned());
    lines.push("pub const MIN_QP: &[(&str, i64)] = &[".to_owned());
    for item in &ret.min_qp {
        lines.push(format!("    ({}, {}),", rs_str(&item.key), item.default));
    }
    lines.push("];".to_owned());
    let rapp: Vec<String> = ret.removed_app_keys.iter().map(|s| rs_str(s)).collect();
    lines.push(format!(
        "pub const REMOVED_APP_KEYS: &[&str] = &[{}];",
        rapp.join(", ")
    ));
    lines.push("pub const RENAMED_APP_SWITCHES: &[(&str, &str)] = &[".to_owned());
    for item in &ret.renamed_app_switches {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(&item.old),
            rs_str(&item.current)
        ));
    }
    lines.push("];".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let base = Path::new("settings.toml");
    let (cat, base_raw, settings) = load_catalog(base, Path::new("settings.d"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    write_if_changed(
        &out_dir.join("catalog_gen.rs"),
        &render_catalog(base, &base_raw, &cat, &settings),
    );
    write_if_changed(
        &out_dir.join("retired_gen.rs"),
        &render_retired(&cat.retired),
    );
}
