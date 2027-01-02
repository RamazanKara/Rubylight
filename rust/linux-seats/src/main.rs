//! CLI entrypoint for `rubylight-seats`.

#![deny(unsafe_code)]

use rubylight_seats::cleanup::SeatPaths;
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
        "serve" => systemd::run_serve(&paths).map_err(|e| e.0)?,
        "enable" => {
            let ledger =
                systemd::enable_owner(&paths, &flag_val(&args, "--owner")?).map_err(|e| e.0)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&ledger).map_err(|e| e.to_string())?
            );
        }
        "create" => {
            let rec = systemd::create_seat(&paths, args.get(1).ok_or("create requires <name>")?)
                .map_err(|e| e.0)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?
            );
        }
        "list" => {
            let ledger = systemd::load_ledger(&paths).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&ledger).map_err(|e| e.to_string())?
            );
        }
        "start" => systemd::start_seat(&paths, args.get(1).ok_or("start requires <seat-id>")?)
            .map_err(|e| e.0)?,
        "stop" => systemd::stop_seat(&paths, args.get(1).ok_or("stop requires <seat-id>")?)
            .map_err(|e| e.0)?,
        "delete" => systemd::delete_seat(&paths, args.get(1).ok_or("delete requires <seat-id>")?)
            .map_err(|e| e.0)?,
        "prepare" => systemd::run_prepare(&paths, &flag_val(&args, "--user")?).map_err(|e| e.0)?,
        "teardown" => {
            systemd::run_teardown(&paths, &flag_val(&args, "--user")?).map_err(|e| e.0)?
        }
        "seat-reap" => systemd::run_seat_reap(&flag_val(&args, "--user")?).map_err(|e| e.0)?,
        "vouch-pad" => {
            let p = systemd::vouch_pad(
                &paths,
                &flag_val(&args, "--seat")?,
                &flag_val(&args, "--phys")?,
            )
            .map_err(|e| e.0)?;
            println!("{}", p.display());
        }
        "copy-trust" => {
            let src = PathBuf::from(flag_val(&args, "--src")?);
            let dst = PathBuf::from(flag_val(&args, "--dst")?);
            let file = flag_val(&args, "--file")?;
            let owner_uid: u32 = flag_val(&args, "--owner-uid")?
                .parse()
                .map_err(|_| "bad --owner-uid")?;
            let seat_gid: u32 = flag_val(&args, "--seat-gid")?
                .parse()
                .map_err(|_| "bad --seat-gid")?;
            systemd::copy_trust_file(&src, &dst, &file, owner_uid, seat_gid).map_err(|e| e.0)?;
        }
        "node-owner" => {
            let devpath = env::var("DEVPATH").unwrap_or_default();
            let is_kbd = env::var("ID_INPUT_KEYBOARD").as_deref() == Ok("1")
                || env::var("ID_INPUT_MOUSE").as_deref() == Ok("1");
            print!(
                "{}",
                systemd::run_node_owner(&paths, Path::new("/sys"), &devpath, is_kbd)
            );
        }
        "cleanup" => systemd::run_cleanup(&paths, false).map_err(|e| e.0)?,
        "uninstall" => systemd::run_cleanup(&paths, true).map_err(|e| e.0)?,
        "doctor" => {
            let checks = systemd::run_doctor(&paths);
            println!(
                "{}",
                serde_json::to_string_pretty(&checks).map_err(|e| e.to_string())?
            );
        }
        other => return Err(format!("unknown subcommand: {other}")),
    }
    Ok(())
}

fn flag_val(args: &[String], flag: &str) -> Result<String, String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
        .ok_or_else(|| format!("missing required flag {flag}"))
}
