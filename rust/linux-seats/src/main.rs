//! CLI entrypoint for `rubylight-seats`.

#![deny(unsafe_code)]

use rubylight_seats::model::SeatPaths;
use rubylight_seats::systemd;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("rubylight-seats: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mut paths = SeatPaths::default();
    if args.len() >= 2 && args[0] == "--root" {
        let base = PathBuf::from(&args[1]);
        paths = SeatPaths {
            state_dir: base.join("var/lib/rubylight-seats"),
            run_dir: base.join("run/rubylight"),
            stage_dir: base.join("run/rubylight-seats/stage"),
            systemd_run_dir: base.join("run/systemd/system"),
        };
        args.drain(0..2);
    }
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err("usage: rubylight-seats <serve|enable|create|start|stop|delete|list|doctor|prepare|teardown|seat-reap|vouch-pad|node-owner|copy-trust|cleanup|uninstall>".into());
    };
    match cmd {
        "serve" => systemd::run_serve(&paths).map_err(|e| e.0),
        "enable" => {
            print_json(&systemd::enable_owner(&paths, &flag(&args, "--owner")?).map_err(|e| e.0)?)
        }
        "create" => print_json(
            &systemd::create_seat(&paths, args.get(1).ok_or("create requires <name>")?)
                .map_err(|e| e.0)?,
        ),
        "list" => print_json(&systemd::load_ledger(&paths).map_err(|e| e.to_string())?),
        "start" => systemd::start_seat(&paths, args.get(1).ok_or("start requires <seat-id>")?)
            .map_err(|e| e.0),
        "stop" => systemd::stop_seat(&paths, args.get(1).ok_or("stop requires <seat-id>")?)
            .map_err(|e| e.0),
        "delete" => systemd::delete_seat(&paths, args.get(1).ok_or("delete requires <seat-id>")?)
            .map_err(|e| e.0),
        "prepare" => systemd::run_prepare(&paths, &flag(&args, "--user")?).map_err(|e| e.0),
        "teardown" => systemd::run_teardown(&paths, &flag(&args, "--user")?).map_err(|e| e.0),
        "seat-reap" => systemd::run_seat_reap(&flag(&args, "--user")?).map_err(|e| e.0),
        "vouch-pad" => {
            let p = systemd::vouch_pad(&paths, &flag(&args, "--seat")?, &flag(&args, "--phys")?)
                .map_err(|e| e.0)?;
            println!("{}", p.display());
            Ok(())
        }
        "copy-trust" => systemd::copy_trust_file(
            Path::new(&flag(&args, "--src")?),
            Path::new(&flag(&args, "--dst")?),
            &flag(&args, "--file")?,
            flag(&args, "--owner-uid")?
                .parse()
                .map_err(|_| "bad --owner-uid")?,
            flag(&args, "--seat-gid")?
                .parse()
                .map_err(|_| "bad --seat-gid")?,
        )
        .map_err(|e| e.0),
        "node-owner" => {
            let devpath = env::var("DEVPATH").unwrap_or_default();
            let is_kbd = env::var("ID_INPUT_KEYBOARD").as_deref() == Ok("1")
                || env::var("ID_INPUT_MOUSE").as_deref() == Ok("1");
            print!(
                "{}",
                systemd::run_node_owner(&paths, Path::new("/sys"), &devpath, is_kbd)
            );
            Ok(())
        }
        "cleanup" => systemd::run_cleanup(&paths, false).map_err(|e| e.0),
        "uninstall" => systemd::run_cleanup(&paths, true).map_err(|e| e.0),
        "doctor" => print_json(&systemd::run_doctor(&paths)),
        other => Err(format!("unknown subcommand: {other}")),
    }
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn flag(args: &[String], name: &str) -> Result<String, String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .ok_or_else(|| format!("missing required flag {name}"))
}
