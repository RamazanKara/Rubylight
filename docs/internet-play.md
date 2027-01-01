# Play over the internet

[Rubylight docs](README.md) › [Play anywhere](README.md#play-anywhere) · [Configuration](configuration.md#play-over-the-internet) · [Privacy](privacy.md#third-party-services)

Devices can reach your PC from outside your network without forwarding ports by hand. No Rubylight project server carries the stream. When the devices punch a path through their routers, they stream directly. If you also join a [private network](#private-networks) in both apps, its provider may relay the encrypted stream.

- **Automatic port forwarding** (`upnp`, off by default) asks your router to forward the streaming ports: through UPnP IGD, else PCP, else NAT-PMP, for IPv4, and opens IPv6 firewall pinholes through UPnP IGDv2 or PCP. Stock Moonlight benefits as well: it reaches a forwarded port at the PC's `ExternalIP`.
- **Play over the internet** (`internet_play`, off by default) adds a direct path for when no port can be forwarded, such as behind carrier-grade NAT: Nightjar and the host find each other through OpenDHT, a public peer-to-peer directory also used by Jami and other OpenDHT apps, where each leaves an encrypted note only the other can read, and punch a UDP path through both routers.

## The order a device tries

1. **The local network.** While the PC answers there nothing else is tried, and nothing is added to the stream.
2. **The PC's IPv6 address.** No router mapping is needed where the router lets it in (or the host opened a pinhole).
3. **A forwarded IPv4 port**, at the PC's public address, when every streaming port is forwarded under its own number.
4. **Play over the internet.** Nightjar tries a direct punch and any shared [private networks](#private-networks) in parallel. The host must offer `RustHostInternetPlayVersion` 1 in paired serverinfo. Nightjar gets the details over pinned HTTPS after pairing on the LAN, through a VPN or directly by Tailscale name or IP. Devices paired by [invite](multiclient.md#invite-a-friend-over-the-internet) can try the direct punch but get no private network addresses.

From another network than the PC's, the punched path starts one second after the first round of polls began, beside the PC's own addresses, and where the device may be at home one second into the second round (desktop: once the second poll has failed too). No round waits for it until the PC reads as offline, so a PC that is off reads as offline as soon as without it; the line then says that Nightjar is still looking over the internet. The first address that answers ends it, whatever the others still do, so for a PC that answers directly within that second the path asks neither the STUN servers nor the directory. When it fails, the next try is at least a minute away. With a VPN on, a PC with an address at home or in the VPN is looked for there first, and over the internet once three rounds have failed (Android and TVs).

The PC's line in Nightjar names the path in use. When none works, it lists the paths tried and why they failed.

## What the host does

- **Port mapping.** With `upnp` on, every streaming port (HTTP, HTTPS, RTSP, video, audio, control, microphone) is asked for. Leases are renewed every minute and removed when the host stops. A UPnP router that misses one renewal keeps its mappings; after two missed in a row (the lease's two minutes), or when this PC no longer has the address they were made for, the host looks for the router again and maps the ports for the address it has now. A host listening on every address looks from its Ethernet and Wi-Fi connections in the order Windows prefers them (the lowest interface metric first; of two on the same router with equal metrics, the one Windows routes to that router through, and otherwise the lower address; Ethernet on a Hyper-V external switch counts as Ethernet), leaving out Hyper-V's Default Switch, WSL's adapter and VPN adapters that call themselves Ethernet while such a connection has an address; without one it looks from every Ethernet and Wi-Fi address, those included. These searches run at once, and when none of them finds a router, the search earlier versions made counts too, unless it would leave from an address already searched from: it goes wherever Windows sends it and with a VPN up may leave through the VPN. A router found that way, as in earlier versions, gets the ports mapped, the console shows its address as the public IPv4 address, and PCP and NAT-PMP are not asked on the home router while it answers. A host bound to one address looks from that address. PCP and NAT-PMP ask the default gateway of the first connection in that order, or of the address the host is bound to. The console's **Settings → Network → Internet status** shows the method that worked, each port mapped or refused and why, the public address, the IPv6 pinholes, and notes for a router whose own address is not public: carrier-grade NAT, or another router or modem in front of it.
- **Public address.** With `internet_play` on, the host asks public STUN servers for its public address every five minutes (`internet_play_stun_servers`, default `stun.moonlight-stream.org:3478` and `stun.cloudflare.com:3478`) and classifies the router: cone (one mapping for every destination) or symmetric. Paired serverinfo reports `ExternalIP` when either setting is on and the address is known.
- **Keys for each device.** Each paired device gets a random 32-byte secret, stored with the device on the host and fetched by that device over the paired HTTPS connection (`GET /internet-play/v1`). Unpairing removes it.
- **Invites.** An [invite to a friend](multiclient.md#invite-a-friend-over-the-internet) carries a secret of its own, from which both sides derive the rendezvous keys, so a device that never was on the PC's network finds it as above. Once paired, the device fetches its own secret and changes to it; the invite's record stays published for ten minutes after it is used. With `internet_play` off, the host starts the rendezvous (STUN and the DHT) only while an unused invite or a device paired from one needs it, publishes only those, and stops it after.
- **Finding each other.** For each device, the host publishes an encrypted record in the directory every five minutes and on change, and looks for the device's record every ten seconds while the device is punching or was heard from in the last ten minutes, else every 15 seconds, and not while its path is connected and heard from (a device that starts again punches through that path itself) (the previous hour's record only in the first two minutes of an hour, when it can still be fresh).
- **Tunnels.** A punch authenticated with a device's keys opens a path. The host connects tunnelled HTTP, HTTPS and RTSP to its own ports on loopback from a source address of the device's own (127.77.x.y), so sessions of two devices stay apart, and forwards media datagrams to its media ports.

## Finding each other on OpenDHT

OpenDHT is a public peer-to-peer directory, also used by Jami and other OpenDHT apps. Rubylight and Nightjar use it only as a directory for their encrypted rendezvous records. The records are opaque `USER_DATA` values stored by public OpenDHT nodes for about ten minutes and refreshed while online (so they expire shortly after going offline). The host and the device each publish one and read the other's:

- **Keys.** HKDF-SHA256 over the device secret (salt `rubylight internet play v1`) derives a record key and an hourly target hash per side, so the target changes every hour and nobody without the secret can link two hours, a device and its PC, or find either.
- **Contents.** Sealed with ChaCha20-Poly1305 under the record key: the side's role, time, session ID (random per run), the peer session it answers, its NAT type, up to eight public endpoints and, from the host, its port numbers. A node storing it sees only the opaque encrypted blob's size and value ID.
- **Lookups.** Iterative OpenDHT MessagePack KRPC lookups (`find`, `get`, `put` with a write token) in client/read-only mode (`s: true`): neither side answers DHT queries, routes queries or stores anyone else's values. The bootstrap node is `bootstrap.jami.net:4222`.

## Punching and the tunnel

Both sides send authenticated punches to every endpoint the other published, every 100 ms for 3 s and then every 500 ms, for up to 30 s. The device starts with the endpoints the PC gave it on its network while it looks up the PC's record, and punches on until 51 s after its own record is stored, the time the host needs to find it. A side behind a symmetric NAT is also tried at the next eight ports. The first authenticated answer fixes the path, including a peer address neither side published (peer-reflexive).

- **Wire format.** Each datagram: magic `A7 52 4C`, version 1, kind (punch, punch ack, stream, media, close, keepalive), channel, an 8-byte path tag, an 8-byte sequence number, and a ChaCha20-Poly1305 payload whose nonce is the sequence number. Keys are per direction and per pair of sessions. A 512-packet window refuses replays and still takes a packet up to 512 behind the newest one seen, as the packets of a large frame can be when audio or control packets overtake them. Keepalives every 10 s; a path silent for 45 s is closed. A device's punch carries its clock (unix seconds) as its payload: a device that started again punches through a path of the PC that still looks connected, at once, when its stamp is within two minutes and later than the old session's; an unstamped, stale or older punch (a replay on the way, or an older device) replaces nothing, and the PC then finds the new session through the device's record, once the old path has been silent for 15 s. With no path open, a request more than two minutes off is refused too, and the console and the log say that the clocks differ and by how much. When the difference is so large that the two never find each other's record, the PC hears nothing and can't say so.
- **TCP channels.** HTTP, HTTPS and RTSP run over a small reliable stream layer (selective acknowledgements, RFC 6298 retransmission timer, fast retransmit, up to 256 segments of 1100 bytes in flight, 512 KiB send buffer per stream). HTTPS stays end-to-end TLS with the certificate pinned at pairing.
- **Media.** Video, audio, control and microphone datagrams go straight over the punched path, one sealed datagram each, without the stream layer. Streams over it use Moonlight's remote packet size (1024 bytes) so the sealed datagrams fit.
- **The device's side.** The tunnel binds the PC's port numbers on a loopback address of the device (127.78.x.y from the PC's ID; 127.0.0.1 on macOS, which binds only that). Nightjar then talks to that address as to the PC, so pairing, the library and both streaming engines are unchanged. Where another program on the device holds one of the numbers on every address, as Rubylight itself does on a Windows PC, the tunnel binds all of them 1024 lower, or lower still, and Nightjar's sockets go there (`local_end` in `rubylight-traverse`). What it saves, sends and shows keeps the PC's numbers. The device closes the path once it has carried no connection and no media for two minutes (the host list's polls and streams keep it up); the next connection punches again.

Punching works for IPv4 when at least one side has a cone NAT, or both are port-restricted cones. Two symmetric NATs, or a symmetric NAT opposite a port-restricted one, prevent the direct punch. Try IPv6, a forwarded port, a VPN or a [private network](#private-networks).

<a id="away-wake-relay"></a>

## Remote wake relay

A sleeping PC publishes nothing and answers no punch. With **Remote wake relay** on (`away_wake_relay`, besides `internet_play`), an always-on paired device on the PC's network, a relay, wakes it for a paired device that is away. The same records, punches and sealed datagrams carry it, and the relay only ever sends Wake-on-LAN on its own network.

- **Enrolling.** A device with Host control on one of the PC's own private subnets, never through a tunnel, enrolls over its paired HTTPS connection (`POST /api/native/v1/wake/relay/enroll`, [Native API](native-api.md#away-wake-relay-wakerelay)) and gets a 32-byte secret, the PC's physical MACs and its subnets' broadcast addresses, and the devices that may wake it: those paired, turned on and allowed to launch apps. It fetches them again every five minutes while the PC is awake, so an unpaired device, a revoked relay or new keys reach it then. A revoked relay is not enrolled again by its refresh.
- **Keys.** A device's key for a relay is HKDF-SHA256 over the relay's secret, the PC's ID, the device's ID (the SHA-256 of its certificate) and the key epoch. The PC hands each device that may launch apps its keys (`GET /wake/relay`); the relay derives the same ones and never learns more. **Rotate keys** in the console raises the epoch: each relay drops the old keys at its next refresh (within five minutes while the PC is awake), and each device gets new ones the next time it reads them.
- **Meeting.** For every device it may wake for, the relay publishes a record under that device's key (role *wake relay*) every five minutes and polls the device's record (role *wake requester*) every 15 seconds, as the PC does for internet play. The device looks the relay's record up, publishes its own and punches; only a punch stamped within two minutes opens a path.
- **The request.** One sealed datagram of 148 bytes: version, epoch, the device's clock, a random 16-byte nonce, the device's ID and a hash of the PC's ID, signed with an Ed25519 key derived from the device's key. The relay checks, in this order: a device it may wake for, the signature, the PC, the epoch, a clock within two minutes, a nonce it has not seen (512 kept; when full it refuses rather than forgets), and its limits: one burst every ten seconds per PC and per device, at most ten per device and twenty per PC in ten minutes. Anything that fails before the signature gets no answer at all.
- **The burst.** At most three magic packets (102 bytes, UDP port 9) per MAC and broadcast, only to the PC's registered MACs and to the broadcast addresses of the relay's own private subnets that the PC registered: at most 60 small packets on the local network for one request, none anywhere else. A repeated request gets its answer again, never a second burst.
- **The answer.** A sealed status: sent, rate limited (with seconds to wait), refused, then *awake* when the PC answers on its HTTP port within 45 seconds, or *timed out*. The device then connects as usual.

The relay forwards no port: like the PC for internet play it uses one UDP socket for the DHT, STUN and punches, and sends the magic packets from its own interface addresses. So behind a router with a symmetric NAT, only devices whose own network has a cone NAT that is not port-restricted reach it over IPv4, which mobile networks seldom have, even when `upnp` forwards the PC's own ports. IPv6 at both ends leads around this. Nightjar's settings, `nightjar wake-relay` and the Android notification on the relay then say that devices on mobile data may not reach it, and a device whose punches all failed names IPv6 or another network as the way out.

**Running a relay.** Any always-on box on the PC's network with Nightjar's desktop client can be the relay, such as a Linux mini PC or server. Pair it with the PC once in Nightjar's window (add the PC and type the PIN, or open the console's pairing link with `nightjar 'rubylight://pair?…'`, which asks in the window before it pairs; a box without a screen needs a desktop session for that once). In the Rubylight console turn on **Host control** for it, and **Remote wake relay** with Play over the internet. Then keep `nightjar wake-relay` running (`--name "Living room NUC"` is how the PC lists it when it enrolls). It enrolls with every paired PC that offers a relay, prints a line for each change (the PCs it serves and their devices, its public address and NAT, STUN or DHT trouble, each wake), and stops on Ctrl-C or SIGTERM with its enrollments kept. It saves the assignments, which hold its secrets, in `wake-relay.json` in Nightjar's config directory (`~/.config/nightjar` on Linux, readable by its owner only), so a relay started again while the PC sleeps still wakes it. A PC that cannot be reached keeps its enrollment. A PC with the setting off, or that sees the relay off its network, is not served until a refresh succeeds again; a PC that removed the relay, took Host control away or unpaired it is dropped at once and not enrolled again until `nightjar wake-relay --enroll`. `nightjar wake-relay --leave` leaves every PC and deletes the file. As a systemd user service, with `loginctl enable-linger` so it runs without a login:

```ini
# ~/.config/systemd/user/nightjar-wake-relay.service, then: systemctl --user enable --now nightjar-wake-relay
[Unit]
Description=Nightjar wake relay

[Service]
ExecStart=/usr/bin/nightjar wake-relay
Restart=on-failure
RestartSec=30

[Install]
WantedBy=default.target
```

## Limits

- A tunnelled device reaches the host's ports from this PC, yet the host treats it as a device on the internet: every connection and media socket the tunnel opens is marked as tunnelled before it sends, and 127.77.0.0/16 and 127.78.0.0/16 always count as the internet. It gets `wan_encryption_mode`, never `lan_encryption_mode`, none of what serverinfo shows only programs on this PC (session counts, the host's profile), no browser-on-this-PC trust and no LAN-only guest play. The path is sealed with the device's keys.
- The host keys sessions by the device's source address (127.77.x.y). A host that listens on one address (`bind_address`), not every address, connects every tunnel from that address, so it serves one device over the internet at a time: an invited friend and you both away from home need the default, every address.
- The host polls each device's record every 15 seconds while the option is on (every ten seconds for a device it heard from lately, and for all of them in the first two minutes after the host starts), and not at all for a device whose path is connected and heard from within 15 s: eight small DHT packets per device, to the same eight nodes each time. The DHT bootstrap node's name is resolved once and kept for 30 minutes (again after a lookup that reached no node).
- Every address asked takes an entry in your router for minutes and, behind providers that share one IPv4 address among homes, one of your home's few hundred or thousand ports. So the host and a wake relay remember which nodes answered and start lookups of new keys a few at a time: 30 to 45 different addresses a minute with four devices, fewer than 200 in the first minute after a start. When nobody answers, they ask a handful of nodes every 20 seconds, and for their public address every 30, until somebody does. A node that answered before is left alone only after it failed twice, so a connection that drops out for a moment hides no record.
- Away from home, a PC that is off is tried over the DHT at most once a minute.

## Private networks

Rubylight on Windows x64 and Linux x64 includes Tailscale and ZeroTier.
Nightjar includes both providers on Windows, Linux and macOS (x64 and ARM64),
Android, iPhone, iPad, Apple TV and LG webOS. Memberships belong to the app. A paired stream can use either
provider without a system VPN.
The provider can relay the encrypted stream, increasing delay and data usage. Existing
LAN, IPv6 and forwarded connections retain their head start.

1. Enable **Play over the internet** in both apps, then restart Rubylight when it asks. On the gaming PC open
   **Settings → Network → Private networks** in the console opened on the PC itself.
2. Add Tailscale and follow its sign-in link, or enter a managed ZeroTier
   network ID and approve the displayed node in your controller. The device
   needs an assigned IPv4 address. Leave subnet routes off unless needed.
3. In Nightjar open **Streaming → Private networks**. Join the same network
   and complete authorization for this second device. On Android TV, Fire TV,
   Apple TV and LG webOS, select **Sign in** and scan the Tailscale code
   privately with a phone. Tailscale node keys expire after 180 days by
   default. Use **Sign in again** to renew an expired key.
4. For Tailscale, choose **Add PC** in Nightjar and enter the PC’s MagicDNS
   name (for example `my-pc.tail1234.ts.net` or `my-pc`), its Tailscale IPv4
   address in `100.64.0.0/10` or its Tailscale IPv6 address in
   `fd7a:115c:a1e0::/48`. Use the name of the node running Rubylight.
   Pair with the usual PIN. No earlier LAN connection is needed. Nightjar
   keeps the address you entered and learns the private paths over paired
   HTTPS. A device with the ordinary Tailscale app needs no second membership:
   it streams to the same address through that app.
   For ZeroTier alone, first reach the paired PC over the LAN or a VPN to
   learn its private addresses.

You can save up to eight networks in total. Each managed ZeroTier network
ID can be added once. The networks share one node ID, which needs separate
approval on each network. Give the node a distinct managed IPv4 address
on each. The app always uses the assigned subnet. To reach another advertised
subnet, enable subnet routes on that network’s row. Assigned subnets take
precedence. The provider ignores default routes (`0.0.0.0/0` and `::/0`),
uses only IPv4 for its tunnel and never changes the system routing table.

Turning off Internet Play suspends memberships and keeps their identities.
Removing a profile disconnects it and deletes its local state after shutdown.
The shared ZeroTier identity remains until the last ZeroTier profile is removed. Pending removals resume at the next start.
A build without the provider keeps saved profiles available for removal.
Revoke the old device in the provider's administration console as well.
Removing a network retires only the tunnels using it. Nightjar can reconnect
over ordinary Internet Play. If a provider goes away without delivering the
disconnect message, the existing tunnel timeout applies before retrying.
Reauthorization or a new address may be needed after a provider change.

Tailscale uses one identity per coordination server. A private server needs
the same HTTPS URL on both devices. A missing SDK, approval, or usable route
leaves ordinary Internet Play available. A sleeping PC still needs a wake relay.

### For maintainers

The local console's session-only `/api/private-networks` endpoint starts enrollment
and reports its progress. Never share sign-in URLs, provider identity directories
or private state in diagnostics. Internet Play v1 carries only the host's available
network selectors and addresses over paired HTTPS. Invited devices cannot use
these listeners. The provider UDP port is 47998 inside the membership only.
The in-app Tailscale node also listens on the host’s configured GameStream
ports, on its IPv4 and IPv6 addresses: TCP for HTTP, HTTPS (also for initial
pairing) and RTSP, UDP for video, control, audio and the microphone. A device
with the ordinary Tailscale app, or any Moonlight client on it, streams to the
PC’s tailnet address this way, without the tunnel. Allow these ports and UDP
47998 in the tailnet policy. The host sees each such device at a 127.78.x.y
address of its own, lets it start pairing as at home (the tailnet has named the
device, and wrong PINs count against that address) and classifies its
connections as internet traffic otherwise. A host with a `bind_address` gets them from
that address, and looks up which device each stands for before it compares it
with a launch. Media ports take a device’s packets while it has a launch or a
stream, which needs pairing. Each device has its own share of the flows and
connections. With the default ports, video shares UDP
47998 with the tunnel, whose datagrams are told apart by their first four
bytes. Video packets are capped to fit Tailscale’s 1280-byte MTU: it drops
fragments over IPv6. The node forwards no web console port. Peer-map lookup
matches an IPv6 address or MagicDNS name to the same peer’s assigned IPv4
address. Between two in-app nodes the stream uses the authenticated Internet Play tunnel for launch,
RTSP and media.
A live authenticated reply refreshes the PC's session after a restart. Native
Internet Play and the private networks try to connect in parallel. A ready
direct connection wins. Nightjar allows a pending direct attempt up to 200 ms
when a provider answers first. The public directory has no
provider addresses. [Route reports](network-path.md) use the embedded provider.
ZeroTier cannot reliably identify a peer from its assigned IP, so its route
remains unknown.

Build instructions and dependency records are in [libzt](../client/protocol/traverse/libzt/README.md)
and [tsnet](../client/protocol/traverse/tsnet/README.md). Desktop, Apple mobile and webOS packaging
requires `RUBYLIGHT_NETWORK_SDKS=1`. Android takes the explicit `overlaySdk`
staging directory. Other targets require separate validation builds.
