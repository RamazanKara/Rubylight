//! Per-seat network namespace connected via unprivileged `pasta` (package `passt`) and one
//! dedicated `table inet rubylight_seats` `output` hook matching `pasta`'s UID (`rl-pasta`).
//!
//! - Zero veth, zero NAT, zero `ip_forward`, zero IPv6 forwarding, zero `FORWARD` chain rules.
//! - Coexists cleanly with `ufw`, `firewalld`, and `Docker` because `pasta` uses normal host sockets.
//! - `--no-map-gw`, `--map-host-loopback none`, `-T none`, `-U none` seal host loopback & gateway.
//! - Only the seat's own stream port block `[base-5..=base+30]` is forwarded inbound (`-t`/`-u`).
//! - `table inet rubylight_seats` `output` hook (matching ONLY `meta skuid <rl-pasta>`) allows
//!   `ct state established,related` and host DNS (port 53), drops `fib daddr type local` and all
//!   private/link-local/multicast ranges (a `drop` is final regardless of other firewall tables),
//!   and leaves the public internet open while never touching any other user's traffic.

use crate::model::{PolicyError, SeatSlot};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::net::{IpAddr, Ipv4Addr};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Dedicated nftables table owned exclusively by `rubylight-seats`.
pub const NFT_TABLE: &str = "rubylight_seats";
/// Unprivileged system account that runs `pasta` (matched by `meta skuid` in `output` hook).
pub const PASTA_ACCOUNT: &str = "rl-pasta";
pub const PASTA_GECOS: &str = "rubylight-seats=pasta";
/// Minimum `pasta` calendar version (`YYYY_MM_DD`) supporting `--no-map-gw`, `--map-host-loopback`,
/// `--dns-forward`, `--userns`, `--netns`, and `-T/-U none`.
pub const MIN_PASTA_VERSION: (u32, u32, u32) = (2024, 2, 20);

const NS_DIR: &str = "/run/rubylight-seats/ns";
const PASTA_RUN_DIR: &str = "/run/rubylight-seats/pasta";
const LOCK_PATH: &str = "/run/rubylight-seats/prepare.lock";

/// Deterministic per-seat `pasta` network parameters for slot `1..=8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatNet {
    pub slot: SeatSlot,
    pub seat_ip4: Ipv4Addr,
    pub gw_ip4: Ipv4Addr,
    pub port_min: u16,
    pub port_max: u16,
}

impl SeatNet {
    pub fn for_slot(slot: SeatSlot) -> Self {
        let n = slot.number();
        let (port_min, port_max) = slot.port_range();
        Self {
            slot,
            seat_ip4: Ipv4Addr::new(10, 203, n, 2),
            gw_ip4: Ipv4Addr::new(10, 203, n, 1),
            port_min,
            port_max,
        }
    }

    pub fn netns_name(self) -> String {
        self.slot.account_name()
    }

    pub fn netns_path(self) -> PathBuf {
        PathBuf::from("/run/netns").join(self.netns_name())
    }

    pub fn userns_path(self) -> PathBuf {
        PathBuf::from(NS_DIR).join(format!("{}.user", self.netns_name()))
    }

    pub fn resolv_conf_path(self) -> PathBuf {
        PathBuf::from(NS_DIR).join(format!("{}.resolv.conf", self.netns_name()))
    }

    pub fn pid_file_path(self) -> PathBuf {
        PathBuf::from(PASTA_RUN_DIR).join(format!("{}.pid", self.netns_name()))
    }

    pub fn port_range_arg(self) -> String {
        format!("{}-{}", self.port_min, self.port_max)
    }

    /// Builds the exact `pasta` argv for this seat (never touches host loopback, gateway, or
    /// other ports; forwards DNS sent to `gw_ip4` to host's resolver).
    pub fn pasta_args(self) -> Vec<String> {
        let ports = self.port_range_arg();
        let gw = self.gw_ip4.to_string();
        vec![
            "--config-net".into(),
            "-4".into(),
            "-a".into(),
            self.seat_ip4.to_string(),
            "-n".into(),
            "24".into(),
            "-g".into(),
            gw.clone(),
            "--no-map-gw".into(),
            "--map-host-loopback".into(),
            "none".into(),
            "-T".into(),
            "none".into(),
            "-U".into(),
            "none".into(),
            "-t".into(),
            ports.clone(),
            "-u".into(),
            ports,
            "--dns-forward".into(),
            gw,
            "--pid".into(),
            self.pid_file_path().to_string_lossy().into_owned(),
            "--userns".into(),
            self.userns_path().to_string_lossy().into_owned(),
            "--netns".into(),
            self.netns_path().to_string_lossy().into_owned(),
        ]
    }
}

/// Exclusive advisory `flock` guard serializing `prepare` and `teardown` one at a time.
pub struct PrepareLock(File);

impl PrepareLock {
    #[allow(unsafe_code)]
    pub fn acquire() -> Result<Self, PolicyError> {
        let path = Path::new(LOCK_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| PolicyError(format!("mkdir lock dir: {e}")))?;
            // 0711 traverse-only so `rl-pasta` can reach `/run/rubylight-seats/{ns,pasta}`;
            // `/run/rubylight-seats/stage` stays strictly 0700 root:root (S4).
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o711));
        }
        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|e| PolicyError(format!("open {}: {e}", path.display())))?;
        // SAFETY: `f` holds a valid open file descriptor; LOCK_EX blocks until acquired.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(PolicyError(format!(
                "flock {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self(f))
    }
}

impl Drop for PrepareLock {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: valid fd held by `self.0`.
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// Extracts host nameserver IPs from `/etc/resolv.conf` text (plus always allowing `127.0.0.53`
/// for `systemd-resolved`). Used solely to permit `pasta`'s DNS forwarder UDP/TCP port 53.
pub fn parse_resolv_nameservers(content: &str) -> (Vec<Ipv4Addr>, Vec<std::net::Ipv6Addr>) {
    let mut v4 = BTreeSet::new();
    let mut v6 = BTreeSet::new();
    v4.insert(Ipv4Addr::new(127, 0, 0, 53));
    for line in content.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = trimmed.strip_prefix("nameserver") else {
            continue;
        };
        let Some(tok) = rest.split_whitespace().next() else {
            continue;
        };
        if let Ok(ip) = tok.parse::<IpAddr>() {
            match ip {
                IpAddr::V4(a) => {
                    v4.insert(a);
                }
                IpAddr::V6(a) => {
                    v6.insert(a);
                }
            }
        }
    }
    (v4.into_iter().collect(), v6.into_iter().collect())
}

/// Renders the complete, self-contained `table inet rubylight_seats` ruleset.
/// - Touches ONLY `chain output`, immediately `return`ing for any UID != `pasta_uid`.
/// - Permits `ct state established,related` (answers to inbound LAN streams) and port 53 DNS
///   to `dns_v4` / `dns_v6`.
/// - Drops `fib daddr type local` and ALL private, link-local, CGNAT, loopback, and multicast
///   addresses (final drop regardless of other tables), leaving public internet egress open.
pub fn render_nft_table(
    pasta_uid: u32,
    dns_v4: &[Ipv4Addr],
    dns_v6: &[std::net::Ipv6Addr],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "table inet {NFT_TABLE}\nflush table inet {NFT_TABLE}\n"
    ));
    out.push_str(&format!("table inet {NFT_TABLE} {{\n"));
    out.push_str("    chain output {\n");
    out.push_str("        type filter hook output priority 0; policy accept;\n");
    out.push_str(&format!("        meta skuid != {pasta_uid} return\n"));
    out.push_str("        ct state established,related accept\n");
    if !dns_v4.is_empty() {
        let list = dns_v4
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "        ip daddr {{ {list} }} udp dport 53 accept\n"
        ));
        out.push_str(&format!(
            "        ip daddr {{ {list} }} tcp dport 53 accept\n"
        ));
    }
    if !dns_v6.is_empty() {
        let list = dns_v6
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "        ip6 daddr {{ {list} }} udp dport 53 accept\n"
        ));
        out.push_str(&format!(
            "        ip6 daddr {{ {list} }} tcp dport 53 accept\n"
        ));
    }
    out.push_str(
        "        fib daddr type local drop\n\
         \x20       ip daddr { 127.0.0.0/8, 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, 169.254.0.0/16, 224.0.0.0/4, 255.255.255.255 } drop\n\
         \x20       ip6 daddr { ::1, fc00::/7, fe80::/10, ff00::/8 } drop\n\
         \x20   }\n}\n",
    );
    out
}

/// Parses `pasta --version` calendar date `(YYYY, MM, DD)` from strings like
/// `pasta 2026_12_23.4f22a85` or `pasta 0.0~git20240220.1e6f92b`.
pub fn parse_pasta_version_date(version_out: &str) -> Option<(u32, u32, u32)> {
    let first = version_out.lines().next()?;
    for tok in first.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
        // Format YYYY_MM_DD or YYYY-MM-DD
        let parts: Vec<&str> = tok.split(['_', '-']).collect();
        if parts.len() >= 3
            && parts[0].len() == 4
            && parts[1].len() == 2
            && parts[2].len() == 2
            && let (Ok(y), Ok(m), Ok(d)) = (parts[0].parse(), parts[1].parse(), parts[2].parse())
            && (2020..=2100).contains(&y)
        {
            return Some((y, m, d));
        }
        // Format gitYYYYMMDD
        if let Some(idx) = tok.find("20")
            && tok.len() >= idx + 8
        {
            let s = &tok[idx..idx + 8];
            if s.bytes().all(|b| b.is_ascii_digit()) {
                let y = s[0..4].parse().ok()?;
                let m = s[4..6].parse().ok()?;
                let d = s[6..8].parse().ok()?;
                if (2020..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
                    return Some((y, m, d));
                }
            }
        }
    }
    None
}

/// Verifies `pasta --version` and `pasta --help` support all required isolation flags.
pub fn validate_pasta_capabilities(version_out: &str, help_out: &str) -> Result<String, String> {
    let required = [
        "--no-map-gw",
        "--map-host-loopback",
        "--dns-forward",
        "--userns",
        "--netns",
        "--tcp-ns",
        "--udp-ns",
    ];
    let missing: Vec<&str> = required
        .into_iter()
        .filter(|f| !help_out.contains(f))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "installed pasta (package `passt`) is too old (missing {}); install passt >= 2024_02_20",
            missing.join(", ")
        ));
    }
    if let Some(date) = parse_pasta_version_date(version_out)
        && date < MIN_PASTA_VERSION
    {
        return Err(format!(
            "installed pasta ({:04}_{:02}_{:02}) is too old; upgrade package `passt` to >= 2024_02_20",
            date.0, date.1, date.2
        ));
    }
    Ok(version_out
        .lines()
        .next()
        .unwrap_or("pasta")
        .trim()
        .to_owned())
}

/// Finds an absolute tool path across Arch/Debian/Fedora (`/usr/bin` and `/usr/sbin`).
pub fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/usr/sbin"]
        .into_iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

/// Checks `pasta` (package `passt`), `/dev/net/tun`, `unshare`, and `nft` availability (`doctor`).
pub fn check_net_prereqs() -> Result<String, String> {
    let pasta = find_tool("pasta").ok_or(
        "pasta not installed: install package `passt` (e.g. `apt install passt`, `dnf install passt`, `pacman -S passt`)",
    )?;
    if !Path::new("/dev/net/tun").exists() {
        return Err("/dev/net/tun missing (load kernel `tun` module)".into());
    }
    if !Path::new("/proc/self/ns/net").exists() {
        return Err("kernel network namespaces unavailable".into());
    }
    let _ = find_tool("unshare").ok_or("util-linux (`unshare`) not installed")?;
    let ver = Command::new(&pasta)
        .arg("--version")
        .output()
        .map_err(|e| format!("running pasta --version: {e}"))?;
    let help = Command::new(&pasta)
        .arg("--help")
        .output()
        .map_err(|e| format!("running pasta --help: {e}"))?;
    let ver_str = String::from_utf8_lossy(&ver.stdout);
    let help_str = format!(
        "{}\n{}",
        String::from_utf8_lossy(&help.stdout),
        String::from_utf8_lossy(&help.stderr)
    );
    let label = validate_pasta_capabilities(&ver_str, &help_str)?;

    let nft =
        find_tool("nft").ok_or("nftables (`nft`) not installed: install package `nftables`")?;
    let out = Command::new(&nft)
        .args(["list", "tables"])
        .output()
        .map_err(|e| format!("running {}: {e}", nft.display()))?;
    if !out.status.success() {
        return Err(format!(
            "nftables unavailable: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!(
        "{label}, /dev/net/tun, and nftables ready (no ip_forward needed)"
    ))
}

/// Checks if a host inbound firewall (`ufw` or `firewalld`) appears active and returns plain
/// instructions naming the seat port blocks to allow — NEVER modifies the owner's firewall.
pub fn firewall_port_advice(slots: &[SeatSlot]) -> String {
    let ranges: Vec<String> = if slots.is_empty() {
        vec!["48095-48130 (seat 1)".into(), "48195-48230 (seat 2)".into()]
    } else {
        slots
            .iter()
            .map(|s| {
                let (lo, hi) = s.port_range();
                format!("{lo}-{hi} ({})", s.account_name())
            })
            .collect()
    };
    let ports = ranges.join(", ");
    let ufw_on = Command::new("/usr/bin/systemctl")
        .args(["is-active", "--quiet", "ufw.service"])
        .status()
        .is_ok_and(|s| s.success())
        || find_tool("ufw").is_some_and(|u| {
            Command::new(u)
                .arg("status")
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Status: active"))
        });
    let fw_on = Command::new("/usr/bin/systemctl")
        .args(["is-active", "--quiet", "firewalld.service"])
        .status()
        .is_ok_and(|s| s.success());
    if ufw_on {
        format!(
            "ufw active: allow inbound TCP+UDP {ports} yourself (rubylight-seats never alters ufw)"
        )
    } else if fw_on {
        format!(
            "firewalld active: allow inbound TCP+UDP {ports} yourself (rubylight-seats never alters firewalld)"
        )
    } else {
        format!("no ufw/firewalld active; inbound seat ports: TCP+UDP {ports}")
    }
}

/// Ensures the dedicated unprivileged `rl-pasta` system account exists and returns `(uid, gid)`.
pub fn ensure_pasta_account() -> Result<(u32, u32), PolicyError> {
    if let Some((uid, gid, gecos)) = lookup_pasta_passwd()? {
        if gecos != PASTA_GECOS {
            return Err(PolicyError(format!(
                "refusing to reuse {PASTA_ACCOUNT}: GECOS mismatch"
            )));
        }
        return Ok((uid, gid));
    }
    let useradd = find_tool("useradd").ok_or_else(|| PolicyError("useradd missing".into()))?;
    run_ok(
        Command::new(&useradd).args([
            "--system",
            "--no-create-home",
            "--home-dir",
            "/nonexistent",
            "--shell",
            "/usr/sbin/nologin",
            "--comment",
            PASTA_GECOS,
            PASTA_ACCOUNT,
        ]),
        "useradd rl-pasta",
    )?;
    lookup_pasta_passwd()?
        .map(|(u, g, _)| (u, g))
        .ok_or_else(|| PolicyError("created rl-pasta missing from /etc/passwd".into()))
}

pub fn lookup_pasta_passwd() -> Result<Option<(u32, u32, String)>, PolicyError> {
    let text = fs::read_to_string("/etc/passwd").map_err(|e| PolicyError(e.to_string()))?;
    for line in text.lines() {
        let mut f = line.split(':');
        if f.next() != Some(PASTA_ACCOUNT) {
            continue;
        }
        let _pw = f.next();
        let uid = f
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| PolicyError("bad pasta uid".into()))?;
        let gid = f
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| PolicyError("bad pasta gid".into()))?;
        let gecos = f.next().unwrap_or("").to_owned();
        return Ok(Some((uid, gid, gecos)));
    }
    Ok(None)
}

/// Creates the seat's `(userns, netns)` owned by `rl-pasta`, starts `pasta` unprivileged as
/// `rl-pasta`, writes the seat's `resolv.conf`, and installs `table inet rubylight_seats`.
/// Caller MUST hold `PrepareLock`. Fails closed if `pasta`/`nft`/`/dev/net/tun` is missing.
pub fn setup_seat_netns(seat: SeatNet) -> Result<(), PolicyError> {
    check_net_prereqs().map_err(PolicyError)?;
    let (pasta_uid, pasta_gid) = ensure_pasta_account()?;
    let pasta = find_tool("pasta").ok_or_else(|| PolicyError("pasta missing".into()))?;
    let unshare = find_tool("unshare").ok_or_else(|| PolicyError("unshare missing".into()))?;
    let setpriv = find_tool("setpriv").ok_or_else(|| PolicyError("setpriv missing".into()))?;
    let mount = find_tool("mount").ok_or_else(|| PolicyError("mount missing".into()))?;

    // Clean any leftover pasta/ns state for this slot first.
    cleanup_single_seat_pasta(seat);

    // Install `table inet rubylight_seats` BEFORE launching pasta so pasta NEVER sends a packet unfiltered!
    let resolv = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let (dns_v4, dns_v6) = parse_resolv_nameservers(&resolv);
    apply_nft_table(pasta_uid, &dns_v4, &dns_v6)?;

    fs::create_dir_all("/run/netns").map_err(|e| PolicyError(e.to_string()))?;
    fs::create_dir_all(NS_DIR).map_err(|e| PolicyError(e.to_string()))?;
    let _ = fs::set_permissions(NS_DIR, fs::Permissions::from_mode(0o711));
    fs::create_dir_all(PASTA_RUN_DIR).map_err(|e| PolicyError(e.to_string()))?;
    chown_0700(Path::new(PASTA_RUN_DIR), pasta_uid, pasta_gid)?;

    let userns = seat.userns_path();
    let netns = seat.netns_path();
    File::create(&userns).map_err(|e| PolicyError(e.to_string()))?;
    File::create(&netns).map_err(|e| PolicyError(e.to_string()))?;

    let res = (|| -> Result<(), PolicyError> {
        let mut holder = Command::new(&setpriv)
            .args([
                &format!("--reuid={pasta_uid}"),
                &format!("--regid={pasta_gid}"),
                "--clear-groups",
                unshare.to_str().unwrap_or("/usr/bin/unshare"),
                "--user",
                "--map-root-user",
                "--net",
                "--",
                "/usr/bin/sleep",
                "60",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| PolicyError(format!("spawn unshare holder: {e}")))?;

        let self_net =
            fs::read_link("/proc/self/ns/net").map_err(|e| PolicyError(e.to_string()))?;
        let pid = holder.id();
        let holder_net_p = PathBuf::from(format!("/proc/{pid}/ns/net"));
        let holder_user_p = PathBuf::from(format!("/proc/{pid}/ns/user"));
        let mut ready = false;
        let mut last_err = String::new();
        for _ in 0..100 {
            match fs::read_link(&holder_net_p) {
                Ok(link) if link != self_net => {
                    ready = true;
                    break;
                }
                Ok(_) => {}
                Err(e) => last_err = e.to_string(),
            }
            if let Ok(Some(st)) = holder.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut se) = holder.stderr.take() {
                    use std::io::Read;
                    let _ = se.read_to_string(&mut err_buf);
                }
                return Err(PolicyError(format!(
                    "unshare holder exited ({st}): {}",
                    err_buf.trim()
                )));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !ready {
            let _ = holder.kill();
            let _ = holder.wait();
            return Err(PolicyError(format!(
                "timed out waiting for seat userns/netns (last_err={last_err})"
            )));
        }
        let m1 = run_ok(
            Command::new(&mount)
                .args(["--bind"])
                .arg(&holder_user_p)
                .arg(&userns),
            "bind userns",
        );
        let m2 = m1.and_then(|()| {
            run_ok(
                Command::new(&mount)
                    .args(["--bind"])
                    .arg(&holder_net_p)
                    .arg(&netns),
                "bind netns",
            )
        });
        let _ = holder.kill();
        let _ = holder.wait();
        m2?;

        // Write seat's resolv.conf pointing to pasta's `--dns-forward` address.
        let rconf = seat.resolv_conf_path();
        fs::write(
            &rconf,
            format!("# Managed by rubylight-seats\nnameserver {}\n", seat.gw_ip4),
        )
        .map_err(|e| PolicyError(e.to_string()))?;
        fs::set_permissions(&rconf, fs::Permissions::from_mode(0o644))
            .map_err(|e| PolicyError(e.to_string()))?;

        // Launch pasta completely unprivileged as `rl-pasta`.
        let mut cmd = Command::new(&setpriv);
        cmd.args([
            &format!("--reuid={pasta_uid}"),
            &format!("--regid={pasta_gid}"),
            "--clear-groups",
            pasta.to_str().unwrap_or("/usr/bin/pasta"),
        ]);
        cmd.args(seat.pasta_args());
        run_ok(&mut cmd, "pasta start")?;

        // Verify pasta wrote its PID file and is alive.
        let pid_file = seat.pid_file_path();
        for _ in 0..50 {
            if pid_file.is_file() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err(PolicyError("pasta exited without writing pid file".into()))
    })();

    if res.is_err() {
        cleanup_single_seat_pasta(seat);
        if !any_pasta_running() {
            delete_nft_table();
        }
    }
    res
}

/// Tears down one seat's `pasta` process, userns/netns bind mounts, and seat `resolv.conf`.
/// Deletes `table inet rubylight_seats` when no other seat's `pasta` remains active.
/// Caller MUST hold `PrepareLock`.
pub fn teardown_seat_netns(slot: SeatSlot) -> Result<(), PolicyError> {
    cleanup_single_seat_pasta(SeatNet::for_slot(slot));
    if !any_pasta_running() {
        delete_nft_table();
    }
    Ok(())
}

fn cleanup_single_seat_pasta(seat: SeatNet) {
    let pid_file = seat.pid_file_path();
    if let Ok(s) = fs::read_to_string(&pid_file)
        && let Ok(pid) = s.trim().parse::<i32>()
        && pid > 1
    {
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        for _ in 0..30 {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if Path::new(&format!("/proc/{pid}")).exists() {
            #[allow(unsafe_code)]
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
    let _ = fs::remove_file(&pid_file);
    let umount = find_tool("umount");
    for p in [seat.netns_path(), seat.userns_path()] {
        if p.exists()
            && let Some(ref u) = umount
        {
            let _ = Command::new(u).arg(&p).stderr(Stdio::null()).status();
        }
        let _ = fs::remove_file(&p);
    }
    let _ = fs::remove_file(seat.resolv_conf_path());
}

fn any_pasta_running() -> bool {
    let Ok(entries) = fs::read_dir(PASTA_RUN_DIR) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path().extension().and_then(|s| s.to_str()) == Some("pid")
            && fs::read_to_string(e.path())
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .is_some_and(|pid| pid > 1 && Path::new(&format!("/proc/{pid}")).exists())
    })
}

/// Atomically loads `table inet rubylight_seats` via `nft -f -` without touching any other table.
pub fn apply_nft_table(
    pasta_uid: u32,
    dns_v4: &[Ipv4Addr],
    dns_v6: &[std::net::Ipv6Addr],
) -> Result<(), PolicyError> {
    let nft = find_tool("nft").ok_or_else(|| PolicyError("nftables (`nft`) missing".into()))?;
    let rules = render_nft_table(pasta_uid, dns_v4, dns_v6);
    let mut child = Command::new(&nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| PolicyError(format!("spawn nft: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin
            .write_all(rules.as_bytes())
            .map_err(|e| PolicyError(format!("write nft: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| PolicyError(format!("wait nft: {e}")))?;
    if !out.status.success() {
        return Err(PolicyError(format!(
            "nft apply failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// Removes ONLY `table inet rubylight_seats` when no seats remain (never touches other tables).
pub fn delete_nft_table() {
    if let Some(nft) = find_tool("nft") {
        let _ = Command::new(&nft)
            .args(["delete", "table", "inet", NFT_TABLE])
            .status();
    }
}

#[allow(unsafe_code)]
fn chown_0700(path: &Path, uid: u32, gid: u32) -> Result<(), PolicyError> {
    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| PolicyError("nul in path".into()))?;
    // SAFETY: NUL-terminated path; `lchown` does not follow symlinks.
    if unsafe { libc::lchown(cpath.as_ptr(), uid, gid) } != 0 {
        return Err(PolicyError(format!(
            "lchown {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| PolicyError(e.to_string()))
}

fn run_ok(cmd: &mut Command, label: &str) -> Result<(), PolicyError> {
    let out = cmd
        .output()
        .map_err(|e| PolicyError(format!("{label}: {e}")))?;
    if !out.status.success() {
        return Err(PolicyError(format!(
            "{label} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_args_and_output_nft_table_isolate_pc_and_lan() {
        let s1 = SeatNet::for_slot(SeatSlot::new(1).unwrap());
        let args = s1.pasta_args();
        assert!(args.contains(&"--no-map-gw".to_owned()));
        assert!(
            args.windows(2)
                .any(|w| w == ["--map-host-loopback", "none"])
        );
        assert!(args.windows(2).any(|w| w == ["-T", "none"]));
        assert!(args.windows(2).any(|w| w == ["-U", "none"]));
        assert!(args.windows(2).any(|w| w == ["-t", "48095-48130"]));
        assert!(args.windows(2).any(|w| w == ["-u", "48095-48130"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--dns-forward", "10.203.1.1"])
        );

        let (v4, v6) =
            parse_resolv_nameservers("# comment\nnameserver 192.168.1.1\nnameserver 127.0.0.53\n");
        let nft = render_nft_table(975, &v4, &v6);
        assert!(nft.starts_with("table inet rubylight_seats\nflush table inet rubylight_seats\n"));
        assert!(
            !nft.contains("flush ruleset")
                && !nft.contains("hook forward")
                && !nft.contains("dnat")
        );
        assert!(nft.contains("meta skuid != 975 return"));
        assert!(nft.contains("ct state established,related accept"));
        assert!(nft.contains("ip daddr { 127.0.0.53, 192.168.1.1 } udp dport 53 accept"));
        assert!(nft.contains("fib daddr type local drop"));
        assert!(
            nft.contains("192.168.0.0/16")
                && nft.contains("224.0.0.0/4")
                && nft.contains("fc00::/7")
        );
    }

    #[test]
    fn pasta_version_and_flag_validation_rejects_old_passt() {
        let good_help =
            "--no-map-gw --map-host-loopback --dns-forward --userns --netns --tcp-ns --udp-ns";
        assert!(validate_pasta_capabilities("pasta 2026_12_23.4f22a85\n", good_help).is_ok());
        assert!(validate_pasta_capabilities("pasta 0.0~git20240220.1e6f92b\n", good_help).is_ok());
        assert!(validate_pasta_capabilities("pasta 0.0~git20230309.7c7625d\n", good_help).is_err());
        assert!(validate_pasta_capabilities("pasta 2026_12_23.4f22a85\n", "--no-map-gw").is_err());
    }
}
