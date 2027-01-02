//! Internet play on the host (`docs/internet-play.md`): what the port mapping did, the public
//! address STUN finds, the DHT rendezvous and hole-punched tunnels for paired devices, the
//! per-device secret that keys them, and `/internet-play/v1`, which hands a paired device on the
//! LAN what it needs to come back from outside.
//!
//! "Play over the internet" (`internet_play`) turns on STUN, the rendezvous and the tunnels.
//! Port mapping keeps following the `upnp` setting, and also asks PCP and NAT-PMP routers.

use crate::state::Shared;
use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use rubylight_traverse::{
    self as traverse,
    host::{Device, HostConfig, HostService},
    record::{Nat, Ports},
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::Digest;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        LazyLock, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod reach;
#[cfg(test)]
use reach::{GuestHost, guest_reach_of};
pub use reach::{GuestReach, guest_reach};
use reach::{notes, public_ipv4};
pub use rubylight_traverse::overlay::check_libraries;

/// The paired-device record field holding the device's rendezvous secret (64 hex digits).
pub const SECRET_FIELD: &str = "internet_play_secret";
/// `RustHostInternetPlayVersion` in serverinfo, and the version of `/internet-play/v1`.
pub const VERSION: u32 = 1;
pub const SERVERINFO_FIELD: &str = "RustHostInternetPlayVersion";
pub const ROUTE: &str = "/internet-play/v1";

pub fn enabled(config: &Config) -> bool {
    config.boolean("internet_play", false)
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PortState {
    pub protocol: String,
    pub port: u16,
    pub external: Option<u16>,
    pub reason: Option<String>,
}

/// What the port mapping task last did, for the console.
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MappingStatus {
    pub enabled: bool,
    /// UPnP, PCP or NAT-PMP: whichever the router answered.
    pub method: Option<String>,
    pub external_ipv4: Option<IpAddr>,
    pub mapped: Vec<PortState>,
    pub failed: Vec<PortState>,
    /// Why nothing could be mapped.
    pub error: Option<String>,
    pub ipv6_method: Option<String>,
    pub ipv6_pinholes: usize,
    pub ipv6_error: Option<String>,
    /// Whether the port mapping task runs: `upnp` is on, or the WebRTC server is, for browser
    /// guests' links made for the internet. Not on a host that listens on this PC only.
    pub runs: bool,
    /// The browser guests' ports (docs/browser-guests.md), mapped only while a link needs them.
    pub guest_mapped: Vec<PortState>,
    pub guest_failed: Vec<PortState>,
    /// This PC's IPv6 address whose firewall pinholes let every guest port in.
    pub guest_ipv6: Option<std::net::Ipv6Addr>,
    /// The last request for the guest ports the task has asked the router about
    /// (`Guests::internet_round`).
    pub guest_round: u64,
}

static MAPPING: LazyLock<Mutex<MappingStatus>> =
    LazyLock::new(|| Mutex::new(MappingStatus::default()));
static SERVICE: RwLock<Option<HostService>> = RwLock::new(None);
/// The address the host listens on, kept from [`start`] so invites can start the rendezvous later.
static BIND: Mutex<Option<IpAddr>> = Mutex::new(None);
/// The task that keeps the rendezvous's devices current while it runs.
static REFRESH: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);
/// Whether the active rendezvous socket is IPv6/dual-stack and can carry IPv6 outer tunnels.
static HAS_IPV6_SOCKET: AtomicBool = AtomicBool::new(false);

/// The outer route state a stream reads from a running rendezvous: the read-mostly tunnel
/// snapshot. It answers per inner address, never `HostService::status()`, and never locks a
/// tunnel. Tests stand in for the rendezvous with their own connected/roamed/ended answers.
trait OuterRoutes {
    fn outer_peer(&self, inner: IpAddr) -> Option<SocketAddr>;
    fn outer_family(&self, inner: IpAddr) -> Option<bool>;
    fn revision(&self) -> u64;
}

impl OuterRoutes for HostService {
    fn outer_peer(&self, inner: IpAddr) -> Option<SocketAddr> {
        self.outer_peer_for_inner_ip(inner)
    }

    fn outer_family(&self, inner: IpAddr) -> Option<bool> {
        self.outer_is_ipv6_for_inner_ip(inner)
    }

    fn revision(&self) -> u64 {
        self.outer_route_revision()
    }
}

/// No rendezvous runs, so no tunnel has an outer path to answer for.
struct NoRoutes;

impl OuterRoutes for NoRoutes {
    fn outer_peer(&self, _inner: IpAddr) -> Option<SocketAddr> {
        None
    }

    fn outer_family(&self, _inner: IpAddr) -> Option<bool> {
        None
    }

    fn revision(&self) -> u64 {
        0
    }
}

/// The tunnel's outer address for `peer`, from `routes`: only a tunnelled peer rides one.
fn outer_endpoint_of(routes: &impl OuterRoutes, peer: IpAddr) -> Option<SocketAddr> {
    let inner = peer.to_canonical();
    crate::network::tunnelled_ip(inner)
        .then(|| routes.outer_peer(inner))
        .flatten()
}

/// Whether `peer`'s outer path uses IPv6 headers, from the family `routes` reports for its
/// tunnel. A tunnelled IPv4 loopback whose tunnel has no connected outer path yet reserves
/// IPv6's outer headers whenever this PC's rendezvous socket can carry them: the MTU budget
/// and wire pacing must never assume a narrower outer path than the punched one may be.
fn outer_ipv6_of(routes: &impl OuterRoutes, peer: IpAddr, has_ipv6_socket: bool) -> bool {
    let outer = peer.to_canonical();
    if outer.is_ipv6() {
        return true;
    }
    if !crate::network::tunnelled_ip(outer) {
        return false;
    }
    routes
        .outer_family(outer)
        .unwrap_or_else(|| traverse::peers::tunnel_range(outer) && has_ipv6_socket)
}

/// Whether the active rendezvous socket is IPv6/dual-stack and can carry IPv6 outer
/// tunnels. Lock-free: safe to read on the video send path while `SERVICE` is held.
pub(crate) fn has_ipv6_socket() -> bool {
    HAS_IPV6_SOCKET.load(Ordering::Acquire)
}

/// The connected outer endpoint of the internet play tunnel `peer` rides behind, or None
/// when the peer is not tunnelled or its tunnel is not connected.
pub(crate) fn peer_outer_endpoint(peer: IpAddr) -> Option<SocketAddr> {
    // Ordinary LAN/direct peers never touch the rendezvous service lock.
    let inner = peer.to_canonical();
    if !crate::network::tunnelled_ip(inner) {
        return None;
    }
    let routes = service();
    match routes.as_ref() {
        Some(routes) => outer_endpoint_of(routes, peer),
        None => outer_endpoint_of(&NoRoutes, peer),
    }
}

/// Whether `peer` (when tunnelled over loopback or shared-address mode) rides
/// an outer Internet Play path whose punched peer uses IPv6.
pub(crate) fn peer_outer_is_ipv6(peer: IpAddr) -> bool {
    // IPv6 outer headers and direct non-tunnelled peers need no rendezvous state:
    // answer on the video send path without acquiring the global `SERVICE` lock.
    let outer = peer.to_canonical();
    if outer.is_ipv6() {
        return true;
    }
    if !crate::network::tunnelled_ip(outer) {
        return false;
    }
    let has_ipv6_socket = has_ipv6_socket();
    let routes = service();
    match routes.as_ref() {
        Some(routes) => outer_ipv6_of(routes, peer, has_ipv6_socket),
        None => outer_ipv6_of(&NoRoutes, peer, has_ipv6_socket),
    }
}

/// Revision of the rendezvous's outer routes: connect, roam, disconnect and tunnel
/// replacement all advance it. 0 while no rendezvous runs.
pub(crate) fn outer_route_revision() -> u64 {
    let routes = service();
    routes.as_ref().map_or(0, |routes| routes.revision())
}

pub fn update_mapping(change: impl FnOnce(&mut MappingStatus)) {
    change(&mut MAPPING.lock().unwrap());
}

fn mapping() -> MappingStatus {
    MAPPING.lock().unwrap().clone()
}

fn service() -> Option<HostService> {
    SERVICE.read().unwrap().clone()
}

pub(super) fn bound_address() -> Option<IpAddr> {
    *BIND.lock().unwrap()
}

/// The public IPv4 address Moonlight stores as the PC's remote address (`ExternalIP`): the
/// router's own address when it is public, else the address STUN servers see.
pub fn external_ipv4() -> Option<IpAddr> {
    let mapped = mapping()
        .external_ipv4
        .filter(|address| public_ipv4(*address));
    mapped.or_else(|| {
        service()?
            .status()
            .public
            .iter()
            .map(SocketAddr::ip)
            .find(|address| public_ipv4(*address))
    })
}

fn nat_name(nat: Nat) -> &'static str {
    match nat {
        Nat::Unknown => "unknown",
        Nat::None => "none",
        Nat::Cone => "cone",
        Nat::Symmetric => "symmetric",
    }
}

fn console_path(path: &traverse::host::PathStatus) -> Value {
    use traverse::overlay;
    // Hide the internal slot even if the profile disappeared after the snapshot.
    let peer = path.peer.filter(|addr| !overlay::is_virtual(*addr));
    let provider = path.peer.and_then(overlay::provider);
    json!({
        "device": path.device,
        "peer": peer,
        "provider": provider.map(traverse::path::Path::label),
        "connected": path.connected,
    })
}

/// `GET /api/internet-play`, the console's status card.
pub fn console_status(h: &Shared) -> Result<Value> {
    let config = h.config_snapshot();
    let mapping = mapping();
    let rendezvous = service().map(|service| service.status());
    let (public, nat) = rendezvous
        .as_ref()
        .map_or((Vec::new(), Nat::Unknown), |status| {
            (status.public.clone(), status.nat)
        });
    let notes = notes(&mapping, &public, nat);
    Ok(json!({
        "enabled": enabled(&config),
        "portMapping": config.boolean("upnp", false),
        "mapping": mapping,
        "externalIp": external_ipv4(),
        "rendezvous": rendezvous.map(|status| json!({
            "public": status.public,
            "nat": nat_name(status.nat),
            "stunError": status.stun_error,
            "devices": status.devices,
            "published": status.published,
            "dhtError": status.dht_error,
            "paths": status.paths.iter().map(console_path).collect::<Vec<_>>(),
            "pathErrors": status.path_errors.iter().map(|(device, error)| json!({
                "device": device,
                "error": error,
            })).collect::<Vec<_>>(),
        })),
        "notes": notes,
    }))
}

fn ports(started: &Config, config: &Config, native_play: Option<u16>) -> Result<Ports> {
    let ports = started.ports()?;
    Ok(Ports {
        http: ports.http,
        https: ports.https,
        rtsp: ports.rtsp,
        video: ports.video,
        audio: ports.audio,
        control: ports.control,
        mic: if config.boolean("stream_mic", true) {
            ports.mic
        } else {
            0
        },
        native: native_play.is_some_and(|port| port == ports.https),
    })
}

fn ports_json(ports: Ports) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("http".into(), json!(ports.http));
    map.insert("https".into(), json!(ports.https));
    map.insert("rtsp".into(), json!(ports.rtsp));
    map.insert("video".into(), json!(ports.video));
    map.insert("audio".into(), json!(ports.audio));
    map.insert("control".into(), json!(ports.control));
    map.insert("mic".into(), json!(ports.mic));
    if ports.native
        && let Some(port) = rubylight_protocol::native_ports::play_port(ports.http)
    {
        map.insert("native".into(), json!(port));
    }
    Value::Object(map)
}

/// A stable id for a paired device: the SHA-256 of its certificate.
fn device_id(certificate: &str) -> String {
    hex::encode(sha2::Sha256::digest(certificate.trim().as_bytes()))
}

fn parse_secret(value: &Value) -> Option<[u8; 32]> {
    let bytes = hex::decode(value.as_str()?).ok()?;
    bytes.try_into().ok()
}

/// The devices that have a secret, for the rendezvous: every paired device's while Play over the
/// internet is on, else only those of devices paired from an invite; and the invites' own.
fn install_devices(h: &Shared, service: &HostService) {
    let mut members = Vec::new();
    let all = enabled(&h.config_snapshot());
    let paired = h.paired.read().unwrap();
    let mut devices: Vec<Device> = Vec::new();
    for client in paired
        .clients
        .iter()
        .filter(|client| client.active() && (all || crate::invites::invited_live(client)))
    {
        let Some(secret) = client.extra.get(SECRET_FIELD).and_then(parse_secret) else {
            continue;
        };
        let id = device_id(&client.cert);
        if all && crate::invites::invited(client).is_none() {
            members.push(id.clone());
        }
        if !devices.iter().any(|device| device.id == id) {
            devices.push(Device {
                id,
                name: client.name.clone(),
                secret,
            });
        }
    }
    drop(paired);
    devices.extend(
        crate::invites::rendezvous(h)
            .into_iter()
            .map(|(id, name, secret)| Device { id, name, secret }),
    );
    service.set_devices_with_networks(devices, &members);
}

/// Whether the rendezvous should run: Play over the internet is on, or an invite or a device
/// paired from one needs it.
fn needed(h: &Shared) -> bool {
    enabled(&h.config_snapshot()) || crate::invites::need_rendezvous(h)
}

/// Gives the running rendezvous the devices and invites of now, and stops it once nothing needs
/// it.
pub fn refresh(h: &Shared) {
    refresh_networks(h);
    let Some(service) = service() else { return };
    if needed(h) {
        install_devices(h, &service);
    } else if stop_unless_needed(h, false) {
        tracing::info!("Play over the internet stopped: no invite or invited device needs it");
    }
}

/// Whether a paired device's internet play is on: everyone's while the setting is on, else that
/// of a device paired from an invite until its time ends.
pub fn enabled_for(config: &Config, client: &butterpollo_session::state::Client) -> bool {
    enabled(config) || crate::invites::invited_live(client)
}

/// What a friend's first path can start from, for an invite's link: the ports, this PC's
/// addresses and the rendezvous's session and public endpoints when it runs.
pub(crate) struct Hints {
    pub ports: Ports,
    pub session: Option<[u8; 16]>,
    pub endpoints: Vec<SocketAddr>,
    pub nat: &'static str,
    pub ipv6: Vec<std::net::Ipv6Addr>,
    pub lan_ipv4: Vec<Ipv4Addr>,
    pub external_ipv4: Option<Ipv4Addr>,
    pub mapped_ports: bool,
}

// The previous round can still contain Play after a listener exits. Use the
// layout for classification and the live port only for native availability.
fn is_native_play(entry: &PortState, https: u16) -> bool {
    entry.protocol == "UDP" && entry.port == https
}

/// Every legacy Moonlight streaming port forwarded under its own number.
///
/// The native protocol v1 Play UDP lease is judged separately ([`native_mapped_port`]) so a
/// router refusing or renumbering Play UDP never hides a working Moonlight IPv4 route.
fn mapped_ports(mapping: &MappingStatus, https: u16) -> bool {
    let mut legacy_mapped = mapping
        .mapped
        .iter()
        .filter(|entry| !is_native_play(entry, https))
        .peekable();
    let legacy_failed = mapping
        .failed
        .iter()
        .any(|entry| !is_native_play(entry, https));
    !legacy_failed
        && legacy_mapped.peek().is_some()
        && legacy_mapped.all(|port| port.external == Some(port.port))
}

/// Whether the bound native protocol v1 Play UDP port (`base - 5`) is forwarded under its own
/// number.
fn native_mapped_port(mapping: &MappingStatus, native_play: Option<u16>) -> bool {
    let Some(play_port) = native_play else {
        return false;
    };
    !mapping
        .failed
        .iter()
        .any(|entry| entry.protocol == "UDP" && entry.port == play_port)
        && mapping.mapped.iter().any(|entry| {
            entry.protocol == "UDP" && entry.port == play_port && entry.external == Some(play_port)
        })
}

/// Whether an IPv4 address lies in the CGNAT / Shared Address Space range (`100.64.0.0/10`,
/// commonly used by Tailscale and carrier NATs).
fn is_cgnat(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (b & 0xc0) == 64
}

/// Whether an interface name looks like a virtual bridge, container, or VPN tunnel rather than a
/// physical LAN adapter.
fn is_virtual_or_vpn_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "vethernet",
        "hyper-v",
        "wsl",
        "docker",
        "tailscale",
        "wireguard",
        "zerotier",
        "vpn",
        "vmware",
        "virtualbox",
        "vboxnet",
        "hamachi",
        "radmin",
        "loopback",
        "tap",
        "tun",
        "wintun",
        "warp",
        "teredo",
        "isatap",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn lan_ipv4_priority(name: &str, ip: Ipv4Addr) -> u8 {
    if ip.is_private() {
        if is_virtual_or_vpn_interface(name) {
            1
        } else {
            0
        }
    } else if is_cgnat(ip) {
        2
    } else {
        3
    }
}

fn prioritize_lan_ipv4(candidates: impl IntoIterator<Item = (String, Ipv4Addr)>) -> Vec<Ipv4Addr> {
    let mut ranked: Vec<(u8, Ipv4Addr)> = Vec::new();
    for (name, ip) in candidates {
        if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
            continue;
        }
        let prio = lan_ipv4_priority(&name, ip);
        if let Some(existing) = ranked.iter_mut().find(|(_, seen)| *seen == ip) {
            existing.0 = existing.0.min(prio);
        } else {
            ranked.push((prio, ip));
        }
    }
    ranked.sort_by_key(|(prio, _)| *prio);
    ranked.truncate(4);
    ranked.into_iter().map(|(_, ip)| ip).collect()
}

/// This PC's private/local IPv4 addresses on up interfaces, for a friend on the same network.
/// Prioritizes RFC1918 LAN addresses ahead of virtual/VPN, CGNAT, and public addresses before
/// keeping up to 4.
fn lan_ipv4_addresses() -> Vec<Ipv4Addr> {
    prioritize_lan_ipv4(
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|interface| interface.oper_status == if_addrs::IfOperStatus::Up)
            .filter_map(|interface| match interface.ip() {
                IpAddr::V4(ip) => Some((interface.name, ip)),
                IpAddr::V6(_) => None,
            }),
    )
}

/// Waits briefly for a freshly started rendezvous to complete its initial STUN discovery so an
/// invite link created right away already carries the PC's public endpoints and NAT type.
pub(crate) fn wait_for_stun(max_wait: Duration) {
    let Some(service) = service() else { return };
    let deadline = std::time::Instant::now() + max_wait;
    loop {
        let status = service.status();
        if !status.public.is_empty() || status.stun_error.is_some() {
            return;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(50).min(deadline - now));
    }
}

// Port edits take effect on restart. A failed Play lease belongs to the socket
// that actually bound, even after the console has saved another base port.
fn running_ports(h: &Shared, config: &Config) -> Result<Ports> {
    ports(&h.started_config, config, h.native_play_port())
}

pub(crate) fn hints(h: &Shared, config: &Config) -> Result<Hints> {
    let status = service().map(|service| (service.session(), service.status()));
    let ports = running_ports(h, config)?;
    Ok(Hints {
        ports,
        session: status.as_ref().map(|(session, _)| *session),
        endpoints: status
            .as_ref()
            .map(|(_, status)| status.public.clone())
            .unwrap_or_default(),
        nat: status
            .as_ref()
            .map_or("unknown", |(_, status)| nat_name(status.nat)),
        ipv6: ipv6_addresses(config)
            .iter()
            .filter_map(|ip| ip.parse().ok())
            .collect(),
        lan_ipv4: lan_ipv4_addresses(),
        external_ipv4: match external_ipv4() {
            Some(IpAddr::V4(ip)) => Some(ip),
            _ => None,
        },
        mapped_ports: mapped_ports(&mapping(), ports.https),
    })
}

/// The device's secret, made and stored with its pairing the first time it asks.
fn secret(h: &Shared, certificate: &str) -> Result<[u8; 32]> {
    let mut paired = h.paired.write().unwrap();
    let matching =
        |client: &&mut butterpollo_session::state::Client| client.cert.trim() == certificate.trim();
    if let Some(secret) = paired
        .clients
        .iter_mut()
        .filter(matching)
        .find_map(|client| client.extra.get(SECRET_FIELD).and_then(parse_secret))
    {
        return Ok(secret);
    }
    let secret: [u8; 32] = traverse::crypto::random();
    let encoded = Value::String(hex::encode(secret));
    let mut previous = Vec::new();
    for (idx, client) in paired.clients.iter_mut().enumerate() {
        if client.cert.trim() == certificate.trim() {
            previous.push((
                idx,
                client
                    .extra
                    .insert(SECRET_FIELD.to_owned(), encoded.clone()),
            ));
        }
    }
    anyhow::ensure!(!previous.is_empty(), "the device is not paired");
    if let Err(error) = paired
        .save(&h.paired_path)
        .context("the internet play secret could not be saved")
    {
        for (idx, prior) in previous {
            let extra = &mut paired.clients[idx].extra;
            match prior {
                Some(value) => {
                    extra.insert(SECRET_FIELD.to_owned(), value);
                }
                None => {
                    extra.remove(SECRET_FIELD);
                }
            }
        }
        return Err(error);
    }
    drop(paired);
    if let Some(service) = service() {
        install_devices(h, &service);
    }
    Ok(secret)
}

/// Whether an IPv6 address on an interface named `name` is worth publishing in an invite:
/// a global address (`2000::/3`) that is not a Teredo (`2001:0000::/32`), 6to4
/// (`2002::/16`) or documentation (`2001:db8::/32`) one, and not carried by a
/// tunnel/virtual interface. Rotating privacy addresses pass this just as stable ones do:
/// `if_addrs` exposes no preferred/temporary lifetime flag to prefer stable addresses by,
/// so enumeration order is kept (see [`ipv6_addresses`]).
fn publishable_ipv6(name: &str, ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    if segments[0] & 0xe000 != 0x2000 {
        return false;
    }
    if segments[0] == 0x2002
        || (segments[0] == 0x2001 && (segments[1] == 0 || segments[1] == 0xdb8))
    {
        return false;
    }
    !is_virtual_or_vpn_interface(name)
}

/// The publishable IPv6 addresses of `candidates`, each once, at most four, in order.
fn prioritize_ipv6(candidates: impl IntoIterator<Item = (String, Ipv6Addr)>) -> Vec<String> {
    let mut out: Vec<Ipv6Addr> = Vec::new();
    for (name, ip) in candidates {
        if publishable_ipv6(&name, ip) && !out.contains(&ip) {
            out.push(ip);
        }
    }
    out.truncate(4);
    out.into_iter().map(|ip| ip.to_string()).collect()
}

/// This PC's global IPv6 addresses, when the host listens on IPv6. Stable-over-temporary
/// ordering is not possible here: the address listing used exposes no lifetime or
/// temporary flag, so published candidates keep enumeration order, capped at four, with
/// tunnel, Teredo and 6to4 addresses excluded by [`publishable_ipv6`].
fn ipv6_addresses(config: &Config) -> Vec<String> {
    if !matches!(config.get("address_family", "ipv4"), "both" | "ipv6") {
        return Vec::new();
    }
    prioritize_ipv6(
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|interface| interface.oper_status == if_addrs::IfOperStatus::Up)
            .filter_map(|interface| match interface.ip() {
                IpAddr::V6(ip) => Some((interface.name, ip)),
                IpAddr::V4(_) => None,
            }),
    )
}

/// `GET /internet-play/v1` for a paired device (`certificate`, over HTTPS): the secret, the
/// host session, the public endpoints and ports. The device keeps it per host. A device paired
/// from an invite gets them while its time lasts, with the setting off too.
pub fn describe(h: &Shared, certificate: &str) -> Result<Value> {
    let config = h.config_snapshot();
    let invited = h
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .any(|c| c.cert.trim() == certificate.trim() && crate::invites::invited_live(c));
    if invited {
        ensure(h);
    }
    let on = enabled(&config) || invited;
    let ports = running_ports(h, &config)?;
    let mapping = mapping();
    let mut answer = json!({
        "version": VERSION,
        "enabled": on,
        "portMapping": config.boolean("upnp", false),
        "externalIpv4": external_ipv4(),
        // A client derives every port from the base port: a mapping is usable only when the
        // router kept the port numbers.
        "mappedPorts": mapped_ports(&mapping, ports.https),
        "ipv6": ipv6_addresses(&config),
        "ports": ports_json(ports),
    });
    if ports.native {
        answer["nativeMappedPort"] = json!(native_mapped_port(&mapping, Some(ports.https)));
    }
    if on {
        answer["secret"] = Value::String(hex::encode(secret(h, certificate)?));
        if let Some(service) = service() {
            let status = service.status();
            if !invited && enabled(&config) {
                add_network_status(
                    &mut answer,
                    traverse::overlay::destinations(),
                    traverse::overlay::joined_network_ids(),
                    traverse::overlay::destinations_pending(),
                );
            }
            answer["session"] = Value::String(hex::encode(service.session()));
            answer["endpoints"] = json!(status.public);
            answer["nat"] = Value::String(nat_name(status.nat).to_owned());
        }
    }
    Ok(answer)
}

/// Adds the paired device's private network addresses and whether joined ones are still coming
/// online. An older client ignores `networksPending` and `networksJoined`; a newer one keeps its
/// saved addresses only for still joined networks until the host reports them ready.
fn add_network_status(answer: &mut Value, networks: Value, joined: Value, pending: bool) {
    if networks.as_array().is_some_and(|list| !list.is_empty()) {
        answer["networks"] = networks;
    }
    if pending {
        answer["networksPending"] = Value::Bool(true);
        answer["networksJoined"] = joined;
    }
}

/// Called only from the signed-in, local console. Login URLs never enter device status.
pub fn networks(h: &Shared, change: Option<&Value>) -> Result<Value> {
    use traverse::overlay;
    let unavailable = h.private_networks_error.lock().unwrap().clone();
    if let Some(reason) = &unavailable {
        anyhow::ensure!(change.is_none(), "Private networks are closed: {reason}");
    }
    if let Some(data) = change {
        if let Some(id) = data["login"].as_str() {
            overlay::login_again(id).map_err(anyhow::Error::msg)?;
        } else if let Some(id) = data["routes"].as_str() {
            overlay::set_routes(
                id,
                data["acceptRoutes"]
                    .as_bool()
                    .context("Cannot save network")?,
            )
            .map_err(anyhow::Error::msg)?;
        } else if let Some(id) = data["remove"].as_str() {
            overlay::remove(id).map_err(anyhow::Error::msg)?;
        } else {
            anyhow::ensure!(
                enabled(&h.config_snapshot()),
                "Turn on Play over the internet first"
            );
            overlay::configure(
                data["provider"].as_str().context("Missing provider")?,
                data["network"].as_str().unwrap_or_default(),
                data["acceptRoutes"] == true,
            )
            .map_err(anyhow::Error::msg)?;
        }
    }
    let profiles: Value = serde_json::from_str(&overlay::status())?;
    let bind = *BIND.lock().unwrap();
    let mut answer = json!({
        "profiles": profiles,
        // start() runs before the console listens. It leaves BIND empty
        // for loopback, including a command-line listen address.
        "loopbackOnly": bind.is_none(),
        // The built-in Tailscale hands devices on over IPv4 only (tsnet/pairing.go).
        "ipv6Only": bind.is_some_and(|bind| !crate::network::listens_ipv4(bind)),
        "enabled": enabled(&h.config_snapshot()),
        "tailscale": overlay::available("tailscale"),
        "zerotier": overlay::available("zerotier"),
    });
    if let Some(reason) = unavailable {
        answer["error"] = Value::String(reason);
    }
    Ok(answer)
}

/// The rendezvous's handle for the host's end; stops whatever runs through [`InternetPlay::stop`].
pub struct InternetPlay(());

impl InternetPlay {
    pub fn stop(self) {
        stop_service();
    }
}

/// Stops the rendezvous unless something needs it, deciding under the service's lock so that an
/// invite made meanwhile, which starts it through [`ensure`], is never left without one. A call
/// from the refresh task itself leaves its own handle to end with it (`from_refresh`).
fn stop_unless_needed(h: &Shared, from_refresh: bool) -> bool {
    let mut running = SERVICE.write().unwrap();
    if needed(h) {
        return false;
    }
    let refresh = REFRESH.lock().unwrap().take();
    if let Some(refresh) = refresh
        && !from_refresh
    {
        refresh.abort();
    }
    let stopped = running.take();
    if stopped.is_some() {
        HAS_IPV6_SOCKET.store(false, Ordering::Release);
    }
    drop(running);
    if let Some(service) = stopped {
        service.stop();
    }
    true
}

/// Whether the rendezvous runs now.
pub(crate) fn running() -> bool {
    service().is_some()
}

/// Whether the host listens beyond this PC, so that the rendezvous can start at all.
pub(crate) fn bound() -> bool {
    BIND.lock().unwrap().is_some()
}

fn stop_service() {
    *BIND.lock().unwrap() = None;
    traverse::overlay::set_enabled(false);
    if let Some(refresh) = REFRESH.lock().unwrap().take() {
        refresh.abort();
    }
    HAS_IPV6_SOCKET.store(false, Ordering::Release);
    let stopped = SERVICE.write().unwrap().take();
    if let Some(service) = stopped {
        service.stop();
    }
}

/// Invites can keep the rendezvous running but never enable memberships.
pub fn refresh_networks(h: &Shared) {
    // Serialize the read and transition with other refreshes and stop_service.
    // A delayed refresh must not re-enable a membership after shutdown.
    let bind = BIND.lock().unwrap();
    traverse::overlay::set_enabled(
        bind.is_some()
            && !h.stop.load(Ordering::Acquire)
            && h.private_networks_error.lock().unwrap().is_none()
            && enabled(&h.config_snapshot()),
    );
}

/// Remembers where the host listens and starts STUN, the rendezvous and the tunnels when Play
/// over the internet is on or an invite needs them. None on a host that listens on this PC only.
pub fn start(h: Shared, bind: IpAddr) -> Option<InternetPlay> {
    let host_name = crate::network::host_name(&h.config_snapshot());
    if let Some(root) = h.config_path.parent()
        && h.private_networks_error.lock().unwrap().is_none()
        && let Err(error) = traverse::overlay::init_host_with_name(root, Some(&host_name))
    {
        tracing::warn!(%error,"Could not restore private networks");
    }
    if bind.is_loopback() {
        traverse::overlay::set_enabled(false);
        return None;
    }
    if let Ok(ports) = ports(&h.started_config, &h.config_snapshot(), None) {
        let host = std::sync::Arc::downgrade(&h);
        let (address, _) = own_address(bind, crate::network::listens_ipv4(bind));
        if address.is_ipv6() {
            tracing::info!(
                "this PC listens on IPv6 only: devices can't reach it at the address of the built-in Tailscale"
            );
        }
        traverse::overlay::host_ports(address, ports, move |device| {
            host.upgrade()
                .is_some_and(|h| h.sessions.lock().unwrap().expects_media(device))
        });
    }
    *BIND.lock().unwrap() = Some(bind);
    refresh_networks(&h);
    ensure(&h);
    Some(InternetPlay(()))
}

/// Where tunnels reach the host's own ports, and whether each device gets a source address of its
/// own there: on loopback from 127.77.x.y. IPv6 has one loopback address, so a host that listens
/// on IPv6 only shares it, as one that is bound to a single address shares that.
fn own_address(bind: IpAddr, ipv4: bool) -> (IpAddr, bool) {
    match bind {
        _ if !bind.is_unspecified() => (bind, false),
        _ if ipv4 => (Ipv4Addr::LOCALHOST.into(), true),
        _ => (std::net::Ipv6Addr::LOCALHOST.into(), false),
    }
}

/// Starts the rendezvous when it is needed and not running.
pub(crate) fn ensure(h: &Shared) {
    if h.stop.load(Ordering::Acquire) {
        return;
    }
    let Some(bind) = *BIND.lock().unwrap() else {
        return;
    };
    if service().is_some() || !needed(h) {
        return;
    }
    let config = h.config_snapshot();
    let ports = match ports(&h.started_config, &config, None) {
        Ok(ports) => ports,
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "Play over the internet could not read the ports");
            return;
        }
    };
    let (service_address, per_device_source) =
        own_address(bind, crate::network::listens_ipv4(bind));
    let node_bind = match bind {
        IpAddr::V4(ip) if !ip.is_unspecified() => SocketAddr::new(bind, 0),
        IpAddr::V6(ip) if !ip.is_unspecified() => SocketAddr::new(bind, 0),
        // Listening everywhere: one dual-stack socket when the host listens on IPv6 too
        // (`address_family = both` or `ipv6`), else the IPv4 socket it always had.
        _ if matches!(config.get("address_family", "ipv4"), "both" | "ipv6") => {
            traverse::node::any_dual_stack()
        }
        _ => traverse::node::any_ipv4(),
    };
    let has_ipv6_socket = node_bind.is_ipv6();
    let local_ipv6 = ipv6_addresses(&config)
        .iter()
        .filter_map(|address| address.parse().ok())
        .collect();
    let mut running = SERVICE.write().unwrap();
    if running.is_some() || h.stop.load(Ordering::Acquire) || BIND.lock().unwrap().is_none() {
        return;
    }
    let host = match HostService::start_with_play(
        HostConfig {
            ports,
            service: service_address,
            per_device_source,
            bind: node_bind,
            local_ipv6,
            stun_servers: traverse::server_list(
                config.get("internet_play_stun_servers", ""),
                traverse::STUN_SERVERS,
            ),
            bootstrap: traverse::DHT_BOOTSTRAP
                .iter()
                .map(|entry| (*entry).to_owned())
                .collect(),
        },
        h.native_play_port.clone(),
    ) {
        Ok(host) => host,
        Err(error) => {
            tracing::warn!(%error, "Play over the internet could not open its UDP socket");
            return;
        }
    };
    *running = Some(host.clone());
    HAS_IPV6_SOCKET.store(has_ipv6_socket, Ordering::Release);
    drop(running);
    install_devices(h, &host);
    host.listen_on_networks();
    tracing::info!(
        local = ?host.local_addr().ok(),
        invites_only = !enabled(&config),
        "Play over the internet started"
    );
    let h = h.clone();
    let refresh = tokio::spawn(async move {
        let mut reported: Option<String> = None;
        let mut reported_paths: Vec<(String, String)> = Vec::new();
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let Some(service) = service() else { return };
            refresh_networks(&h);
            if !needed(&h) && stop_unless_needed(&h, true) {
                tracing::info!(
                    "Play over the internet stopped: no invite or invited device needs it"
                );
                return;
            }
            install_devices(&h, &service);
            // Log a changed state once, not every 15 s.
            let status = service.status();
            let summary = format!(
                "{:?} {} {:?} {:?}",
                status.public,
                nat_name(status.nat),
                status.stun_error,
                status.dht_error
            );
            if reported.as_ref() != Some(&summary) {
                if let Some(error) = status.stun_error.as_ref().or(status.dht_error.as_ref()) {
                    tracing::warn!(%error, "Play over the internet: devices outside this network may not reach this PC");
                } else {
                    tracing::info!(public = ?status.public, nat = nat_name(status.nat), published = status.published, "Play over the internet is reachable");
                }
                reported = Some(summary);
            }
            // A device's own path problem is no sign that others cannot reach this PC.
            for (device, error) in &status.path_errors {
                if !reported_paths
                    .iter()
                    .any(|(d, e)| d == device && e == error)
                {
                    tracing::info!(%device, %error, "Play over the internet: a device's path did not start");
                }
            }
            reported_paths = status.path_errors;
        }
    });
    {
        let running = SERVICE.read().unwrap();
        let mut slot = REFRESH.lock().unwrap();
        if running.is_some() {
            if let Some(previous) = slot.replace(refresh) {
                previous.abort();
            }
        } else {
            refresh.abort();
        }
    }
}

#[cfg(test)]
mod tests;
