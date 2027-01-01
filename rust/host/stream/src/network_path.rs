//! On-demand route diagnosis for an embedded transport or the installed Tailscale service.
use butterpollo_media_policy::network_path::{
    MAX_STATUS_BYTES, NetworkPath, from_tailscale_status,
};
use std::{
    net::IpAddr,
    process::Stdio,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, process::Command, sync::Mutex};

type CachedPath = Option<(Instant, IpAddr, NetworkPath)>;
static CACHE: OnceLock<Mutex<CachedPath>> = OnceLock::new();

pub async fn inspect(remote: IpAddr) -> NetworkPath {
    let Ok(mut cache) = CACHE.get_or_init(|| Mutex::new(None)).try_lock() else {
        return NetworkPath::unknown();
    };
    if let Some((at, peer, report)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(5)
    {
        return if *peer == remote {
            report.clone()
        } else {
            NetworkPath::unknown()
        };
    }
    let report = query(remote).await.unwrap_or_else(NetworkPath::unknown);
    *cache = Some((Instant::now(), remote, report.clone()));
    report
}

fn embedded_path(kind: &str) -> NetworkPath {
    let kind = match kind {
        "derp" => "relay",
        "peer-relay" => "peer_relay",
        "direct" => "direct",
        _ => return NetworkPath::unknown(),
    };
    NetworkPath { version: 1, kind }
}

async fn query(remote: IpAddr) -> Option<NetworkPath> {
    if let Some(endpoint) = crate::internet_play::peer_outer_endpoint(remote)
        && rubylight_traverse::overlay::is_virtual(endpoint)
    {
        let (_, kind) =
            tokio::task::spawn_blocking(move || rubylight_traverse::overlay::route(endpoint))
                .await
                .ok()??;
        return Some(embedded_path(kind));
    }
    // Tests exercise routing/authentication without talking to a local VPN.
    // The status parser is separately covered with captured-shape JSON fixtures.
    if cfg!(any(test, feature = "test-support")) {
        return None;
    }
    // Use the standard protected installation path rather than the service's
    // current directory/PATH. No command-line arguments originate from clients.
    let executable = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?)
        .join("Tailscale")
        .join("tailscale.exe");
    if !executable.is_file() {
        return None;
    }
    let mut command = Command::new(executable);
    command
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        let mut bytes = Vec::new();
        stdout
            .take((MAX_STATUS_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if bytes.len() > MAX_STATUS_BYTES {
            return None;
        }
        if !child.wait().await.ok()?.success() {
            return None;
        }
        Some(from_tailscale_status(&bytes, remote))
    })
    .await
    .ok()
    .flatten();
    // kill_on_drop handles timeout, oversized output and early read errors.
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_routes_use_the_existing_path_names() {
        for (input, expected) in [
            ("derp", "relay"),
            ("peer-relay", "peer_relay"),
            ("direct", "direct"),
            ("unknown", "unknown"),
        ] {
            assert_eq!(embedded_path(input).kind, expected);
        }
    }

    #[tokio::test]
    async fn ordinary_addresses_keep_the_native_lookup() {
        let peer = "192.0.2.12".parse().unwrap();
        assert!(query(peer).await.is_none());
    }
}
