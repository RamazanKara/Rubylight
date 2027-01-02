//! Per-seat network namespace via unprivileged `pasta` (systemd transient unit — zero pidfile
//! `SIGKILL`, F4), seat-inaccessible `0750 root:rl-pasta` netns holders (F4), stream-port-only
//! forwarding (F1), and dedicated `table inet rubylight_seats` `output` hook.

use crate::model::{MAX_SLOT, MIN_SLOT, PolicyError, SeatSlot};
use crate::systemd::{chmod, chown_path, lookup_passwd_entry, run_checked, systemctl};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const NFT_TABLE: &str = "rubylight_seats";
pub const PASTA_ACCOUNT: &str = "rl-pasta";
pub const PASTA_GECOS: &str = "rubylight-seats=pasta";
pub const NS_DIR: &str = "/run/rubylight-seats/ns";
const RESOLV_DIR: &str = "/run/rubylight-seats/resolv";
const LOCK_PATH: &str = "/run/rubylight-seats/prepare.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatNet {
    pub slot: SeatSlot,
    pub seat_ip4: Ipv4Addr,
    pub gw_ip4: Ipv4Addr,
}

impl SeatNet {
    pub fn for_slot(slot: SeatSlot) -> Self {
        let n = slot.number();
        Self {
            slot,
            seat_ip4: Ipv4Addr::new(10, 203, n, 2),
            gw_ip4: Ipv4Addr::new(10, 203, n, 1),
        }
    }
    pub fn netns_name(self) -> String {
        self.slot.account_name()
    }
    pub fn netns_path(self) -> PathBuf {
        PathBuf::from(NS_DIR).join(format!("{}.net", self.netns_name()))
    }
    pub fn userns_path(self) -> PathBuf {
        PathBuf::from(NS_DIR).join(format!("{}.user", self.netns_name()))
    }
    pub fn resolv_conf_path(self) -> PathBuf {
        PathBuf::from(RESOLV_DIR).join(format!("{}.conf", self.netns_name()))
    }
    pub fn pasta_unit_name(self) -> String {
        format!("rubylight-seat-pasta-{}.service", self.netns_name())
    }

    /// Exact `pasta --foreground` argv supervised by systemd (no pidfile, F4), forwarding ONLY
    /// Moonlight stream ports (never web `n+1` or guest `n+2`, F1).
    pub fn pasta_args(self) -> Vec<String> {
        let [https, http, rtsp] = self.slot.stream_tcp_ports();
        let [video, _, audio, mic] = self.slot.stream_udp_ports();
        let (gw, tcp, udp) = (
            self.gw_ip4.to_string(),
            format!("{https},{http},{rtsp}"),
            format!("{video}-{audio},{mic}"),
        );
        let (u_ns, n_ns) = (
            self.userns_path().to_string_lossy().into_owned(),
            self.netns_path().to_string_lossy().into_owned(),
        );
        [
            "--foreground",
            "--config-net",
            "-4",
            "-a",
            &self.seat_ip4.to_string(),
            "-n",
            "24",
            "-g",
            &gw,
            "--no-map-gw",
            "--map-host-loopback",
            "none",
            "-T",
            "none",
            "-U",
            "none",
            "-t",
            &tcp,
            "-u",
            &udp,
            "--dns-forward",
            &gw,
            "--userns",
            &u_ns,
            "--netns",
            &n_ns,
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }
}

pub struct PrepareLock(File);

impl PrepareLock {
    #[allow(unsafe_code)]
    pub fn acquire() -> Result<Self, PolicyError> {
        let path = Path::new(LOCK_PATH);
        if let Some(p) = path.parent() {
            fs::create_dir_all(p)?;
            let _ = chmod(p, 0o711);
        }
        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        // SAFETY: `f` holds a valid fd; `LOCK_EX` blocks until acquired.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(f))
    }
}

impl Drop for PrepareLock {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub fn parse_resolv_nameservers(content: &str) -> (Vec<Ipv4Addr>, Vec<std::net::Ipv6Addr>) {
    let (mut v4, mut v6) = (
        BTreeSet::from([Ipv4Addr::new(127, 0, 0, 53)]),
        BTreeSet::new(),
    );
    for tok in content.lines().filter_map(|l| {
        l.split('#')
            .next()?
            .trim()
            .strip_prefix("nameserver")?
            .split_whitespace()
            .next()
    }) {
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

pub fn render_nft_table(
    pasta_uid: u32,
    dns_v4: &[Ipv4Addr],
    dns_v6: &[std::net::Ipv6Addr],
) -> String {
    let mut out = format!(
        "table inet {NFT_TABLE}\nflush table inet {NFT_TABLE}\n\
         table inet {NFT_TABLE} {{\n    chain output {{\n\
         \x20       type filter hook output priority 0; policy accept;\n\
         \x20       meta skuid != {pasta_uid} return\n\
         \x20       ct state established,related accept\n"
    );
    for (fam, list) in [
        (
            "ip",
            dns_v4
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (
            "ip6",
            dns_v6
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        ),
    ] {
        if !list.is_empty() {
            out.push_str(&format!("        {fam} daddr {{ {list} }} udp dport 53 accept\n        {fam} daddr {{ {list} }} tcp dport 53 accept\n"));
        }
    }
    out.push_str(
        "        fib daddr type local drop\n\
         \x20       ip daddr { 127.0.0.0/8, 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, 169.254.0.0/16, 224.0.0.0/4, 255.255.255.255 } drop\n\
         \x20       ip6 daddr { ::1, fc00::/7, fe80::/10, ff00::/8 } drop\n\
         \x20   }\n}\n",
    );
    out
}

pub fn validate_pasta_help(version_out: &str, help_out: &str) -> Result<String, String> {
    let req = [
        "--foreground",
        "--no-map-gw",
        "--map-host-loopback",
        "--dns-forward",
        "--userns",
        "--netns",
        "--tcp-ns",
        "--udp-ns",
    ];
    let missing: Vec<&str> = req.into_iter().filter(|f| !help_out.contains(f)).collect();
    if !missing.is_empty() {
        return Err(format!(
            "installed pasta (`passt`) too old (missing {}); upgrade passt",
            missing.join(", ")
        ));
    }
    Ok(version_out
        .lines()
        .next()
        .unwrap_or("pasta")
        .trim()
        .to_owned())
}

pub fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/usr/sbin"]
        .into_iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

pub fn check_net_prereqs() -> Result<String, String> {
    let pasta = find_tool("pasta").ok_or("pasta not installed: install package `passt`")?;
    if !Path::new("/dev/net/tun").exists() {
        return Err("/dev/net/tun missing".into());
    }
    if !Path::new("/proc/self/ns/net").exists() {
        return Err("network namespaces unavailable".into());
    }
    for t in ["unshare", "systemd-run", "nft"] {
        find_tool(t).ok_or_else(|| format!("`{t}` not installed"))?;
    }
    let ver = Command::new(&pasta)
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())?;
    let help = Command::new(&pasta)
        .arg("--help")
        .output()
        .map_err(|e| e.to_string())?;
    let label = validate_pasta_help(
        &String::from_utf8_lossy(&ver.stdout),
        &format!(
            "{}\n{}",
            String::from_utf8_lossy(&help.stdout),
            String::from_utf8_lossy(&help.stderr)
        ),
    )?;
    let out = Command::new(find_tool("nft").unwrap())
        .args(["list", "tables"])
        .output()
        .map_err(|e| e.to_string())?;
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

pub fn firewall_port_advice(slots: &[SeatSlot]) -> String {
    let active = if slots.is_empty() {
        vec![SeatSlot::new(1).unwrap(), SeatSlot::new(2).unwrap()]
    } else {
        slots.to_vec()
    };
    let tcp: Vec<_> = active
        .iter()
        .flat_map(|s| s.stream_tcp_ports())
        .map(|p| p.to_string())
        .collect();
    let udp: Vec<_> = active
        .iter()
        .map(|s| {
            let [v, _, a, m] = s.stream_udp_ports();
            format!("{v}:{a},{m}")
        })
        .collect();
    let ufw = systemctl(&["is-active", "--quiet", "ufw.service"])
        || find_tool("ufw").is_some_and(|u| {
            Command::new(u)
                .arg("status")
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Status: active"))
        });
    let fw = systemctl(&["is-active", "--quiet", "firewalld.service"]);
    let kind = if ufw {
        "ufw active: allow"
    } else if fw {
        "firewalld active: allow"
    } else {
        "no firewall active; stream ports:"
    };
    format!(
        "{kind} TCP {} and UDP {} (rubylight-seats never alters your firewall)",
        tcp.join(","),
        udp.join(",")
    )
}

pub fn ensure_pasta_account() -> Result<(u32, u32), PolicyError> {
    if let Some(row) = lookup_passwd_entry(Path::new("/etc/passwd"), PASTA_ACCOUNT)? {
        if row.gecos != PASTA_GECOS {
            return Err(PolicyError(format!(
                "refusing to reuse {PASTA_ACCOUNT}: GECOS mismatch"
            )));
        }
        return Ok((row.uid, row.gid));
    }
    let useradd = find_tool("useradd").ok_or_else(|| PolicyError("useradd missing".into()))?;
    run_checked(
        Command::new(useradd).args([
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
    lookup_passwd_entry(Path::new("/etc/passwd"), PASTA_ACCOUNT)?
        .map(|r| (r.uid, r.gid))
        .ok_or_else(|| PolicyError("created rl-pasta missing".into()))
}

pub fn setup_seat_netns(seat: SeatNet) -> Result<(), PolicyError> {
    check_net_prereqs().map_err(PolicyError)?;
    let (pasta_uid, pasta_gid) = ensure_pasta_account()?;
    let (pasta, unshare, setpriv, mount, sd_run) = (
        find_tool("pasta").ok_or_else(|| PolicyError("pasta missing".into()))?,
        find_tool("unshare").ok_or_else(|| PolicyError("unshare missing".into()))?,
        find_tool("setpriv").ok_or_else(|| PolicyError("setpriv missing".into()))?,
        find_tool("mount").ok_or_else(|| PolicyError("mount missing".into()))?,
        find_tool("systemd-run").ok_or_else(|| PolicyError("systemd-run missing".into()))?,
    );
    cleanup_single_seat_pasta(seat);

    let (dns_v4, dns_v6) =
        parse_resolv_nameservers(&fs::read_to_string("/etc/resolv.conf").unwrap_or_default());
    apply_nft_table(pasta_uid, &dns_v4, &dns_v6)?;

    // F4: NS_DIR is 0750 root:rl-pasta so seats get EACCES and cannot pin another seat's netns.
    fs::create_dir_all(NS_DIR)?;
    chown_path(Path::new(NS_DIR), 0, pasta_gid, 0o750)?;
    fs::create_dir_all(RESOLV_DIR)?;
    let _ = chmod(Path::new(RESOLV_DIR), 0o755);

    let (userns, netns) = (seat.userns_path(), seat.netns_path());
    File::create(&userns)?;
    File::create(&netns)?;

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
            .spawn()?;
        let self_net = fs::read_link("/proc/self/ns/net")?;
        let pid = holder.id();
        let (h_net, h_user) = (
            PathBuf::from(format!("/proc/{pid}/ns/net")),
            PathBuf::from(format!("/proc/{pid}/ns/user")),
        );
        let mut ready = false;
        for _ in 0..100 {
            if fs::read_link(&h_net).is_ok_and(|l| l != self_net) {
                ready = true;
                break;
            }
            if let Ok(Some(st)) = holder.try_wait() {
                return Err(PolicyError(format!("unshare holder exited ({st})")));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !ready {
            let _ = holder.kill();
            let _ = holder.wait();
            return Err(PolicyError("timed out waiting for netns".into()));
        }
        let m = run_checked(
            Command::new(&mount)
                .args(["--bind"])
                .arg(&h_user)
                .arg(&userns),
            "bind userns",
        )
        .and_then(|()| {
            run_checked(
                Command::new(&mount)
                    .args(["--bind"])
                    .arg(&h_net)
                    .arg(&netns),
                "bind netns",
            )
        });
        let _ = holder.kill();
        let _ = holder.wait();
        m?;

        let rconf = seat.resolv_conf_path();
        fs::write(
            &rconf,
            format!("# Managed by rubylight-seats\nnameserver {}\n", seat.gw_ip4),
        )?;
        chmod(&rconf, 0o644)?;

        // F4: Supervise pasta as a dedicated unprivileged systemd unit (zero pidfiles, zero libc::kill).
        let unit = seat.pasta_unit_name();
        let mut cmd = Command::new(&sd_run);
        cmd.args([
            &format!("--unit={unit}"),
            "--collect",
            "--property=Type=simple",
            &format!("--property=User={PASTA_ACCOUNT}"),
            &format!("--property=Group={PASTA_ACCOUNT}"),
            "--property=KillMode=control-group",
            "--property=NoNewPrivileges=yes",
            "--",
            pasta.to_str().unwrap_or("/usr/bin/pasta"),
        ])
        .args(seat.pasta_args());
        run_checked(&mut cmd, "systemd-run pasta")?;

        for _ in 0..40 {
            if systemctl(&["is-active", "--quiet", &unit]) {
                std::thread::sleep(std::time::Duration::from_millis(120));
                if systemctl(&["is-active", "--quiet", &unit]) {
                    return Ok(());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        Err(PolicyError(format!("{unit} failed to stay active")))
    })();
    if res.is_err() {
        cleanup_single_seat_pasta(seat);
        if !any_pasta_unit_active() {
            delete_nft_table();
        }
    }
    res
}

pub fn teardown_seat_netns(slot: SeatSlot) -> Result<(), PolicyError> {
    cleanup_single_seat_pasta(SeatNet::for_slot(slot));
    if !any_pasta_unit_active() {
        delete_nft_table();
    }
    Ok(())
}

pub fn cleanup_single_seat_pasta(seat: SeatNet) {
    let unit = seat.pasta_unit_name();
    systemctl(&["stop", &unit]);
    systemctl(&["reset-failed", &unit]);
    if let Some(umount) = find_tool("umount") {
        for p in [seat.netns_path(), seat.userns_path()] {
            if p.exists()
                && !Command::new(&umount)
                    .arg(&p)
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            {
                let _ = Command::new(&umount)
                    .args(["-l"])
                    .arg(&p)
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = fs::remove_file(&p);
        }
    }
    let _ = fs::remove_file(seat.resolv_conf_path());
}

fn any_pasta_unit_active() -> bool {
    (MIN_SLOT..=MAX_SLOT).any(|n| {
        systemctl(&[
            "is-active",
            "--quiet",
            &SeatNet::for_slot(SeatSlot::new(n).expect("valid")).pasta_unit_name(),
        ])
    })
}

pub fn apply_nft_table(
    pasta_uid: u32,
    dns_v4: &[Ipv4Addr],
    dns_v6: &[std::net::Ipv6Addr],
) -> Result<(), PolicyError> {
    let nft = find_tool("nft").ok_or_else(|| PolicyError("nftables (`nft`) missing".into()))?;
    let mut child = Command::new(nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(render_nft_table(pasta_uid, dns_v4, dns_v6).as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(PolicyError(format!(
            "nft apply failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

pub fn delete_nft_table() {
    if let Some(nft) = find_tool("nft") {
        let _ = Command::new(nft)
            .args(["delete", "table", "inet", NFT_TABLE])
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_forwards_only_stream_ports_uses_private_ns_dir_and_no_pidfile_f1_f4() {
        let s1 = SeatNet::for_slot(SeatSlot::new(1).unwrap());
        let args = s1.pasta_args();
        assert!(args.contains(&"--foreground".to_owned()) && !args.contains(&"--pid".to_owned()));
        assert!(args.windows(2).any(|w| w == ["-t", "48095,48100,48121"]));
        assert!(args.windows(2).any(|w| w == ["-u", "48109-48111,48113"]));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("48101") || a.contains("48102"))
        );
        assert!(s1.netns_path().starts_with(NS_DIR) && s1.userns_path().starts_with(NS_DIR));

        let (v4, v6) = parse_resolv_nameservers("nameserver 192.168.1.1\nnameserver 127.0.0.53\n");
        let nft = render_nft_table(975, &v4, &v6);
        assert!(
            nft.contains("meta skuid != 975 return") && nft.contains("fib daddr type local drop")
        );
        assert!(!nft.contains("flush ruleset") && !nft.contains("hook forward"));
        let good = "--foreground --no-map-gw --map-host-loopback --dns-forward --userns --netns --tcp-ns --udp-ns";
        assert!(validate_pasta_help("pasta 2026_12_23\n", good).is_ok());
        assert!(validate_pasta_help("pasta 2023_03_09\n", "--no-map-gw").is_err());
    }
}
