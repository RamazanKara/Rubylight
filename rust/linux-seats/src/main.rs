//! CLI entrypoint for `rubylight-seats` (Slices 1–2).

#![deny(unsafe_code)]

use rubylight_seats::cleanup::SeatPaths;
use rubylight_seats::systemd;
use std::env;
use std::path::PathBuf;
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
        return Err("usage: rubylight-seats <enable|create|start|stop|list|doctor|slice-guard|mount-share|node-owner|cleanup|uninstall>".into());
    };
    match cmd {
        "enable" => {
            let owner = flag_val(&args, "--owner")?;
            let ledger = systemd::enable_owner(&paths, &owner).map_err(|e| e.0)?;
            println!("{}", serde_json::to_string_pretty(&ledger).map_err(|e| e.to_string())?);
        }
        "create" => {
            let name = args.get(1).ok_or("create requires <display-name>")?;
            let rec = systemd::create_seat(&paths, name).map_err(|e| e.0)?;
            println!("{}", serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?);
        }
        "list" => {
            let ledger = systemd::load_ledger(&paths).map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&ledger).map_err(|e| e.to_string())?);
        }
        "start" => {
            let id = args.get(1).ok_or("start requires <seat-id>")?;
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            systemd::start_seat(&paths, id, &exe).map_err(|e| e.0)?;
        }
        "stop" => {
            let id = args.get(1).ok_or("stop requires <seat-id>")?;
            systemd::stop_seat(&paths, id).map_err(|e| e.0)?;
        }
        "slice-guard" => {
            let uid: u32 = flag_val(&args, "--uid")?.parse().map_err(|_| "bad --uid")?;
            let slot: u8 = flag_val(&args, "--slot")?.parse().map_err(|_| "bad --slot")?;
            systemd::run_slice_guard(uid, slot).map_err(|e| e.0)?;
        }
        "mount-share" => {
            let seat = flag_val(&args, "--seat")?;
            let uid: u32 = flag_val(&args, "--uid")?.parse().map_err(|_| "bad --uid")?;
            systemd::run_mount_share(&paths, &seat, uid).map_err(|e| e.0)?;
        }
        "node-owner" => {
            let phys = env::var("PHYS").unwrap_or_default();
            let is_kbd = env::var("ID_INPUT_KEYBOARD").as_deref() == Ok("1")
                || env::var("ID_INPUT_MOUSE").as_deref() == Ok("1");
            print!("{}", systemd::run_node_owner(&paths, &phys, is_kbd));
        }
        "cleanup" => systemd::run_cleanup(&paths, false).map_err(|e| e.0)?,
        "uninstall" => systemd::run_cleanup(&paths, true).map_err(|e| e.0)?,
        "doctor" => {
            let checks = systemd::run_doctor(&paths);
            println!("{}", serde_json::to_string_pretty(&checks).map_err(|e| e.to_string())?);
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
