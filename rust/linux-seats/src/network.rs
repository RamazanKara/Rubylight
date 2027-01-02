//! Per-seat network namespace, veth pair, and dedicated `inet rubylight_seats` nftables table (S1).
//!
//! Replaces all cgroup eBPF programs with a real network namespace per seat (`NetworkNamespacePath=`):
//! - Isolates loopback (`127.0.0.1:57343`), `0.0.0.0` binds, and ALL abstract Unix sockets automatically.
//! - Blocks seat -> PC (every local IPv4 & IPv6 address, including LAN/ULA/link-local) and seat -> seat.
//! - NATs outbound seat -> LAN/internet and forwards ONLY the seat's own stream port block inbound.
//! - Owns ONLY `table inet rubylight_seats`; never touches other nftables tables or host firewall config.

use crate::model::{PolicyError, SeatSlot};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Dedicated nftables table owned exclusively by `rubylight-seats`.
pub const NFT_TABLE: &str = "rubylight_seats";
/// Host-side veth prefix (`rlsh1`..`rlsh8`), matched via `iifname "rlsh*"` / `oifname "rlsh*"`.
pub const HOST_VETH_PREFIX: &str = "rlsh";

/// Deterministic network parameters for one seat slot (`1..=8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatNet {
    pub slot: SeatSlot,
    pub host_ip4: Ipv4Addr,
    pub seat_ip4: Ipv4Addr,
    pub host_ip6: Ipv6Addr,
    pub seat_ip6: Ipv6Addr,
    pub port_min: u16,
    pub port_max: u16,
}

impl SeatNet {
    pub fn for_slot(slot: SeatSlot) -> Self {
        let n = slot.number();
        let (port_min, port_max) = slot.port_range();
        Self {
            slot,
            host_ip4: Ipv4Addr::new(10, 203, n, 1),
            seat_ip4: Ipv4Addr::new(10, 203, n, 2),
            host_ip6: Ipv6Addr::new(0xfd52, 0x5542, 0x594c, u16::from(n), 0, 0, 0, 1),
            seat_ip6: Ipv6Addr::new(0xfd52, 0x5542, 0x594c, u16::from(n), 0, 0, 0, 2),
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

    pub fn host_veth(self) -> String {
        format!("{HOST_VETH_PREFIX}{}", self.slot.number())
    }
}

/// Renders the complete, self-contained `table inet rubylight_seats` ruleset for `active_seats`.
/// Uses `add table` + `flush table` so reloading is atomic and never touches any other table.
pub fn render_nft_table(active_seats: &[SeatNet]) -> String {
    let mut out = String::new();
    out.push_str(&format!("table inet {NFT_TABLE}\nflush table inet {NFT_TABLE}\n"));
    out.push_str(&format!("table inet {NFT_TABLE} {{\n"));

    // INPUT: refuse seat -> ANY local address of this PC (IPv4 & IPv6), except answers & NDP.
    out.push_str(
        "    chain input {\n\
         \x20       type filter hook input priority -10; policy accept;\n\
         \x20       iifname \"rlsh*\" ct state established,related accept\n\
         \x20       iifname \"rlsh*\" icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit } accept\n\
         \x20       iifname \"rlsh*\" drop\n\
         \x20   }\n",
    );

    // FORWARD: block seat <-> seat and seat -> local; allow seat -> LAN/internet and DNATed inbound.
    out.push_str(
        "    chain forward {\n\
         \x20       type filter hook forward priority -10; policy accept;\n\
         \x20       iifname \"rlsh*\" oifname \"rlsh*\" drop\n\
         \x20       iifname \"rlsh*\" fib daddr type local drop\n\
         \x20       iifname \"rlsh*\" ct state established,related accept\n\
         \x20       iifname \"rlsh*\" accept\n\
         \x20       oifname \"rlsh*\" ct state established,related accept\n\
         \x20       oifname \"rlsh*\" ct status dnat accept\n\
         \x20       oifname \"rlsh*\" drop\n\
         \x20   }\n",
    );

    // PREROUTING: forward ONLY each active seat's own stream port block from non-seat interfaces.
    out.push_str(
        "    chain prerouting {\n\
         \x20       type nat hook prerouting priority dstnat; policy accept;\n",
    );
    for s in active_seats {
        out.push_str(&format!(
            "        iifname != \"rlsh*\" meta nfproto ipv4 tcp dport {lo}-{hi} dnat ip to {ip4}\n\
             \x20       iifname != \"rlsh*\" meta nfproto ipv4 udp dport {lo}-{hi} dnat ip to {ip4}\n\
             \x20       iifname != \"rlsh*\" meta nfproto ipv6 tcp dport {lo}-{hi} dnat ip6 to {ip6}\n\
             \x20       iifname != \"rlsh*\" meta nfproto ipv6 udp dport {lo}-{hi} dnat ip6 to {ip6}\n",
            lo = s.port_min,
            hi = s.port_max,
            ip4 = s.seat_ip4,
            ip6 = s.seat_ip6,
        ));
    }
    out.push_str("    }\n");

    // POSTROUTING: NAT seat outbound traffic to LAN/internet (never to another seat veth).
    out.push_str(
        "    chain postrouting {\n\
         \x20       type nat hook postrouting priority srcnat; policy accept;\n\
         \x20       ip saddr 10.203.0.0/16 oifname != \"rlsh*\" masquerade\n\
         \x20       ip6 saddr fd52:5542:594c::/48 oifname != \"rlsh*\" masquerade\n\
         \x20   }\n}\n",
    );
    out
}

/// Finds an absolute tool path across Arch/Debian/Fedora (`/usr/bin` and `/usr/sbin`).
pub fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/usr/sbin"]
        .into_iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

/// Checks whether both `ip` (netns) and `nft` (nftables) are installed and usable (`doctor`, S1).
pub fn check_net_prereqs() -> Result<(), String> {
    let ip = find_tool("ip").ok_or("iproute2 (`ip`) not installed")?;
    let nft = find_tool("nft").ok_or("nftables (`nft`) not installed")?;
    if !Path::new("/proc/self/ns/net").exists() {
        return Err("kernel network namespaces unavailable".into());
    }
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
    let _ = ip;
    Ok(())
}

/// Creates the seat's network namespace + veth pair + IPv4/IPv6 routes and applies `inet rubylight_seats`.
/// Fails closed if `ip` or `nft` is missing or fails (S1).
pub fn setup_seat_netns(seat: SeatNet, all_active: &[SeatNet]) -> Result<(), PolicyError> {
    let ip = find_tool("ip").ok_or_else(|| PolicyError("iproute2 (`ip`) missing".into()))?;
    let ns = seat.netns_name();
    let veth = seat.host_veth();

    // Clean any leftover namespace/veth for this slot first.
    let _ = Command::new(&ip).args(["netns", "del", &ns]).status();
    let _ = Command::new(&ip).args(["link", "del", &veth]).status();

    run_ok(Command::new(&ip).args(["netns", "add", &ns]), "ip netns add")?;
    let res = (|| -> Result<(), PolicyError> {
        run_ok(
            Command::new(&ip).args(["link", "add", &veth, "type", "veth", "peer", "name", "eth0", "netns", &ns]),
            "ip link add veth",
        )?;
        run_ok(
            Command::new(&ip).args(["addr", "add", &format!("{}/30", seat.host_ip4), "dev", &veth]),
            "ip addr add v4 host",
        )?;
        run_ok(
            Command::new(&ip).args(["-6", "addr", "add", &format!("{}/64", seat.host_ip6), "dev", &veth, "nodad"]),
            "ip addr add v6 host",
        )?;
        run_ok(Command::new(&ip).args(["link", "set", &veth, "up"]), "ip link up host")?;

        run_ok(Command::new(&ip).args(["-n", &ns, "link", "set", "lo", "up"]), "ns lo up")?;
        run_ok(
            Command::new(&ip).args(["-n", &ns, "addr", "add", &format!("{}/30", seat.seat_ip4), "dev", "eth0"]),
            "ns addr v4",
        )?;
        run_ok(
            Command::new(&ip).args(["-n", &ns, "-6", "addr", "add", &format!("{}/64", seat.seat_ip6), "dev", "eth0", "nodad"]),
            "ns addr v6",
        )?;
        run_ok(Command::new(&ip).args(["-n", &ns, "link", "set", "eth0", "up"]), "ns eth0 up")?;
        run_ok(
            Command::new(&ip).args(["-n", &ns, "route", "add", "default", "via", &seat.host_ip4.to_string()]),
            "ns route v4",
        )?;
        run_ok(
            Command::new(&ip).args(["-n", &ns, "-6", "route", "add", "default", "via", &seat.host_ip6.to_string()]),
            "ns route v6",
        )?;

        // Enable forwarding for veth NAT + DNAT.
        let _ = std::fs::write("/proc/sys/net/ipv4/ip_forward", b"1\n");
        let _ = std::fs::write("/proc/sys/net/ipv6/conf/all/forwarding", b"1\n");

        apply_nft_table(all_active)
    })();

    if res.is_err() {
        let _ = Command::new(&ip).args(["netns", "del", &ns]).status();
        let _ = Command::new(&ip).args(["link", "del", &veth]).status();
    }
    res
}

/// Tears down one seat's netns + host veth and refreshes or deletes `table inet rubylight_seats`.
pub fn teardown_seat_netns(slot: SeatSlot, remaining_active: &[SeatNet]) -> Result<(), PolicyError> {
    let seat = SeatNet::for_slot(slot);
    if let Some(ip) = find_tool("ip") {
        let _ = Command::new(&ip).args(["netns", "del", &seat.netns_name()]).status();
        let _ = Command::new(&ip).args(["link", "del", &seat.host_veth()]).status();
    }
    if remaining_active.is_empty() {
        delete_nft_table();
        Ok(())
    } else {
        apply_nft_table(remaining_active)
    }
}

/// Atomically loads `table inet rubylight_seats` via `nft -f -` without touching any other table.
pub fn apply_nft_table(active_seats: &[SeatNet]) -> Result<(), PolicyError> {
    let nft = find_tool("nft").ok_or_else(|| PolicyError("nftables (`nft`) missing".into()))?;
    let rules = render_nft_table(active_seats);
    let mut child = Command::new(&nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| PolicyError(format!("spawn nft: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin.write_all(rules.as_bytes()).map_err(|e| PolicyError(format!("write nft: {e}")))?;
    }
    let out = child.wait_with_output().map_err(|e| PolicyError(format!("wait nft: {e}")))?;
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
        let _ = Command::new(&nft).args(["delete", "table", "inet", NFT_TABLE]).status();
    }
}

fn run_ok(cmd: &mut Command, label: &str) -> Result<(), PolicyError> {
    let out = cmd.output().map_err(|e| PolicyError(format!("{label}: {e}")))?;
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
    fn seat_net_addresses_and_nft_table_isolate_pc_and_other_seats_s1() {
        let s1 = SeatNet::for_slot(SeatSlot::new(1).unwrap());
        let s2 = SeatNet::for_slot(SeatSlot::new(2).unwrap());
        assert_ne!(s1.seat_ip4, s2.seat_ip4);
        assert_ne!(s1.seat_ip6, s2.seat_ip6);
        assert_eq!(s1.host_veth(), "rlsh1");
        assert_eq!(s1.netns_path(), PathBuf::from("/run/netns/rl-seat-1"));

        let nft = render_nft_table(&[s1, s2]);
        // Owns only `inet rubylight_seats`, never flushes whole ruleset.
        assert!(nft.starts_with("table inet rubylight_seats\nflush table inet rubylight_seats\n"));
        assert!(!nft.contains("flush ruleset"));
        // Blocks seat -> host local (IPv4 & IPv6) and seat <-> seat.
        assert!(nft.contains("iifname \"rlsh*\" drop"));
        assert!(nft.contains("iifname \"rlsh*\" oifname \"rlsh*\" drop"));
        assert!(nft.contains("iifname \"rlsh*\" fib daddr type local drop"));
        // Forwards ONLY each seat's own stream port block (never from rlsh*).
        assert!(nft.contains("iifname != \"rlsh*\" meta nfproto ipv4 udp dport 48095-48130 dnat ip to 10.203.1.2"));
        assert!(nft.contains("iifname != \"rlsh*\" meta nfproto ipv6 tcp dport 48195-48230 dnat ip6 to fd52:5542:594c:2::2"));
        assert!(!nft.contains("47989"));
        // Masquerades outbound seat -> LAN/internet.
        assert!(nft.contains("ip saddr 10.203.0.0/16 oifname != \"rlsh*\" masquerade"));
        assert!(nft.contains("ip6 saddr fd52:5542:594c::/48 oifname != \"rlsh*\" masquerade"));
    }
}
