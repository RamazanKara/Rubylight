//! Compile the settings catalogue once. Keep the console-only help and examples out of the host.
#[path = "src/assist/keys.rs"]
mod keys;

use std::{
    env,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};
use toml::{Table, Value};

fn parse_toml_file(path: &Path) -> Table {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    toml::from_str::<Table>(&raw).unwrap_or_else(|e| {
        if let Some(span) = e.span() {
            let line = raw[..span.start.min(raw.len())]
                .bytes()
                .filter(|&b| b == b'\n')
                .count()
                + 1;
            panic!("{}:{line}: {e}", path.display());
        }
        panic!("{}: {e}", path.display());
    })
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

fn load_host_settings() -> Vec<Value> {
    let base = Path::new("../config/settings.toml");
    println!("cargo:rerun-if-changed={}", base.display());
    let mut catalog = parse_toml_file(base);
    let split_dir = Path::new("../config/settings.d");
    if split_dir.is_dir() {
        println!("cargo:rerun-if-changed={}", split_dir.display());
        let mut parts: Vec<PathBuf> = fs::read_dir(split_dir)
            .expect("read ../config/settings.d")
            .map(|e| e.expect("read settings.d entry").path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "toml"))
            .collect();
        parts.sort();
        for part in parts {
            println!("cargo:rerun-if-changed={}", part.display());
            let sub = parse_toml_file(&part);
            merge_table(&mut catalog, sub, &part);
        }
    }
    catalog
        .get("setting")
        .and_then(Value::as_array)
        .expect("missing `setting` array in host settings catalog")
        .clone()
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read(path).is_ok_and(|existing| existing == content.as_bytes()) {
        return;
    }
    fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/assist/keys.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let settings = load_host_settings();
    let fields: Vec<_> = settings
        .iter()
        .map(|s| {
            let category = s
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (
                s["key"].as_str().unwrap(),
                category,
                s["type"].as_str().unwrap(),
            )
        })
        .collect();
    write_if_changed(&out.join("settings.rs"), &format!("&{fields:?}"));

    let mut defs = String::from("&[\n");
    for key in keys::KEYS {
        let s = settings
            .iter()
            .find(|s| s["key"].as_str() == Some(key))
            .unwrap_or_else(|| panic!("missing assistant setting {key}"));
        let text = |name: &str| s[name].as_str().unwrap();
        let kind = text("type");
        let label = text("label");
        let about = text("description");
        let default = &s["default"];
        let default = default
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| default.to_string());
        let options: Vec<_> = s
            .get("control")
            .and_then(|c| c.get("options"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|o| (o["value"].as_str().unwrap(), o["label"].as_str().unwrap()))
            .collect();
        writeln!(defs, "Definition {{ setting: {key:?}, kind: {kind:?}, label: {label:?}, about: {about:?}, default: {default:?}, options: &{options:?} }},").unwrap();
    }
    defs.push(']');
    write_if_changed(&out.join("tunables.rs"), &defs);
}
