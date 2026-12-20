//! Entry point of the Linux streaming test server for Moonlight clients.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    rubylight_linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("rubylight-linux runs on Linux only");
    std::process::ExitCode::FAILURE
}
