//! Property tests over the real routes: what no request, PIN or certificate may achieve, and
//! that Nightjar's own parsers accept every reply.

use crate::{
    Host, Shared, admin, audio,
    config::{self, Command, DataFolder},
    control, cover,
    frames::{self, Frames, News, Recovery, SURFACES, VIEWERS},
    launch, library, lock,
    media::{self, Media},
    nvenc::{Cuda, Scaler, Surface},
    pace::Pace,
    pairing::{self, Pin, PinDesk},
    router,
    scale::Fit,
    stream::{Ports, rtsp_port},
    tls::{self, Admission, Connection},
    xml::{self, Status},
};
use anyhow::{Context, Result, ensure};
use axum::{Extension, body::Body, http::Request};
use butterpollo_crypto::{
    crypto::{self, Identity},
    pairing::Pairings,
};
use butterpollo_session::state::PairedState;
use nightjar_core::http::{ServerInfo, parse_app_list, xml as client_xml};
use proptest::{
    prelude::*,
    test_runner::{Config, TestCaseError},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tower::ServiceExt;

/// Making an RSA key is slow, so every case shares one per device.
static DEVICE: LazyLock<Identity> = LazyLock::new(|| Identity::generate().unwrap());
static STRANGER: LazyLock<Identity> = LazyLock::new(|| Identity::generate().unwrap());
static SERVER: LazyLock<Identity> = LazyLock::new(|| Identity::generate().unwrap());

struct Server {
    host: Shared,
    folder: TempDir,
}

/// One request to the admin page.
#[derive(Clone, Debug)]
struct Visit {
    method: String,
    path: String,
    cookie: Option<String>,
    from_page: bool,
    body: Vec<u8>,
}

impl Server {
    /// Sends a request to the admin page; returns the status, the cookie it sets, and its body.
    async fn visit(&self, peer: Ipv4Addr, visit: Visit) -> Result<(u16, Option<String>, String)> {
        let connection = Connection {
            peer: SocketAddr::from((peer, 40000)),
            local: SocketAddr::from((Ipv4Addr::LOCALHOST, 48990)),
            certificate: None,
        };
        let mut request = Request::builder()
            .method(visit.method.as_str())
            .uri(visit.path);
        if let Some(token) = visit.cookie {
            request = request.header("cookie", format!("a=b; {}={token}", admin::COOKIE));
        }
        if visit.from_page {
            request = request.header(admin::FROM_PAGE, "1");
        }
        let reply = admin::router(self.host.clone())
            .layer(Extension(connection))
            .oneshot(request.body(Body::from(visit.body))?)
            .await?;
        let status = reply.status().as_u16();
        let cookie = reply
            .headers()
            .get("set-cookie")
            .map(|cookie| cookie.to_str())
            .transpose()?
            .and_then(|cookie| cookie.split(['=', ';']).nth(1))
            .map(str::to_owned);
        let body = axum::body::to_bytes(reply.into_body(), 1 << 20).await?;
        Ok((status, cookie, String::from_utf8(body.to_vec())?))
    }

    /// Approves a browser and returns its cookie.
    fn approve_browser(&self) -> Result<String> {
        let mut desk = lock(&self.host.admin);
        let (token, code) = desk.ask(Ipv4Addr::LOCALHOST.into(), "Browser")?;
        desk.approve(code)?.context("not approved")?;
        Ok(token)
    }

    fn new(name: &str) -> Result<Self> {
        let folder = tempfile::tempdir()?;
        std::fs::set_permissions(folder.path(), PermissionsExt::from_mode(0o700))?;
        std::fs::write(folder.path().join("cert.pem"), &SERVER.certificate)?;
        std::fs::write(folder.path().join("key.pem"), &SERVER.private_pem)?;
        let host = Host::open(
            &DataFolder::open(folder.path())?,
            name.to_owned(),
            48989,
            48984,
        )?;
        Ok(Self {
            host: Arc::new(host),
            folder,
        })
    }

    /// Asks as `device` proved by TLS, or over plain HTTP with `None`.
    async fn ask(&self, device: Option<&Identity>, target: &str) -> Result<String> {
        self.ask_from(Ipv4Addr::LOCALHOST, device, target).await
    }

    async fn ask_from(
        &self,
        peer: Ipv4Addr,
        device: Option<&Identity>,
        target: &str,
    ) -> Result<String> {
        let connection = Connection {
            peer: SocketAddr::from((peer, 40000)),
            local: SocketAddr::from((Ipv4Addr::LOCALHOST, 48989)),
            certificate: device.map(|device| device.der.clone()),
        };
        let reply = router(self.host.clone(), device.is_some())
            .layer(Extension(connection))
            .oneshot(Request::get(target).body(Body::empty())?)
            .await?;
        ensure!(reply.status().is_success(), "HTTP {}", reply.status());
        let body = axum::body::to_bytes(reply.into_body(), 1 << 20).await?;
        Ok(String::from_utf8(body.to_vec())?)
    }

    /// Sends one handshake step: first from `other`, which must be refused without disturbing
    /// the pairing, then from the address that started it.
    async fn step(&self, other: Ipv4Addr, name: &str, value: &[u8]) -> Result<String> {
        let target = format!(
            "/pair?uniqueid=0123456789ABCDEF&{name}={}",
            hex::encode(value)
        );
        let reply = self.ask_from(other, None, &target).await?;
        ensure!(!says_paired(&reply)?, "{name} worked from another address");
        ensure!(self.saved()?.clients.is_empty(), "{name} saved a device");
        self.ask(None, &target).await
    }

    async fn type_pin(&self, pin: &str) -> Result<()> {
        loop {
            let waiting = lock(&self.host.pins).numbers();
            if let Some(number) = waiting.first() {
                let pin = Pin::parse(pin).context("not a PIN")?;
                ensure!(lock(&self.host.pins).answer(*number, pin));
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Pairs as a client showing `shown`, with `typed` typed at the server, while `other`
    /// tries every step too. Returns whether the server says the device is paired.
    async fn pair(&self, shown: &str, typed: &str, other: Ipv4Addr) -> Result<bool> {
        let field = |reply: &str, name: &str| -> Result<Vec<u8>> {
            Ok(hex::decode(
                client_xml::parse_reply(reply)?.required_text(name)?,
            )?)
        };
        let salt = crypto::random::<16>();
        let start = start(&salt);
        let (reply, pin) = tokio::join!(self.ask(None, &start), self.type_pin(typed));
        pin?;
        field(&reply?, "plaincert")?;

        let key = crypto::pin_key(&salt, shown);
        let challenge = crypto::ecb(&key, &crypto::random::<16>(), true)?;
        let reply = self.step(other, "clientchallenge", &challenge).await?;
        let answer = crypto::ecb(&key, &field(&reply, "challengeresponse")?, false)?;
        let server_challenge = answer.get(32..48).context("short challenge response")?;

        let secret = crypto::random::<16>();
        let proof = [server_challenge, &DEVICE.signature, &secret].concat();
        let proof = crypto::ecb(&key, &crypto::hash(&proof), true)?;
        let reply = self.step(other, "serverchallengeresp", &proof).await?;
        field(&reply, "pairingsecret")?;

        // A careful client stops here after a wrong PIN; this one goes on regardless.
        let last = [secret.to_vec(), DEVICE.sign(&secret)].concat();
        let reply = self.step(other, "clientpairingsecret", &last).await?;
        says_paired(&reply)
    }

    fn saved(&self) -> Result<PairedState> {
        PairedState::load_strict(&self.folder.path().join("paired.json"))
    }

    async fn listed_for(&self, device: &Identity) -> Result<bool> {
        let reply = self.ask(Some(device), "/applist").await?;
        let info = self.ask(Some(device), "/serverinfo").await?;
        let info = ServerInfo::parse(&info, 48989)?;
        let apps = parse_app_list(&reply, &info.capabilities);
        ensure!(
            info.paired == apps.is_ok(),
            "the list and PairStatus disagree"
        );
        Ok(apps.is_ok_and(|apps| !apps.is_empty()))
    }
}

fn says_paired(reply: &str) -> Result<bool> {
    Ok(client_xml::parse(reply)?.find_text("paired").as_deref() == Some("1"))
}

/// A complete first request, which waits for a PIN.
fn start(salt: &[u8; 16]) -> String {
    format!(
        "/pair?uniqueid=0123456789ABCDEF&phrase=getservercert&salt={}&clientcert={}",
        hex::encode(salt),
        hex::encode(&DEVICE.certificate)
    )
}

/// Runs one case's requests, as a test failure when something goes wrong.
fn run<T>(case: impl Future<Output = Result<T>>) -> Result<T, TestCaseError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|runtime| runtime.block_on(case))
        .map_err(|error| TestCaseError::fail(format!("{error:#}")))
}

fn pin() -> impl Strategy<Value = String> {
    "[0-9]{4}"
}

/// A value for a pairing field: any text, or hexadecimal of about the right length.
fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[0-9a-fA-F]{0,80}",
        prop::collection::vec(any::<u8>(), 272..=300).prop_map(hex::encode),
        Just(hex::encode(&DEVICE.certificate)),
        Just("getservercert".to_owned()),
        Just("pairchallenge".to_owned()),
    ]
}

fn query() -> impl Strategy<Value = String> {
    let name = prop_oneof![
        Just("uniqueid".to_owned()),
        Just("phrase".to_owned()),
        Just("salt".to_owned()),
        Just("clientcert".to_owned()),
        Just("devicename".to_owned()),
        Just("clientchallenge".to_owned()),
        Just("serverchallengeresp".to_owned()),
        Just("clientpairingsecret".to_owned()),
        "[a-z]{1,8}",
    ];
    prop::collection::vec((name, value()), 0..8).prop_map(|fields| {
        fields
            .into_iter()
            .map(|(name, value)| {
                let value: String = value.bytes().map(|b| format!("%{b:02x}")).collect();
                format!("{name}={value}")
            })
            .collect::<Vec<_>>()
            .join("&")
    })
}

/// Plays frames that come at `times` to a client with `pace`, and says when it got which. Like
/// the encoder, it looks again whenever a frame comes.
fn play(pace: &mut Pace, times: &[Instant]) -> Vec<(Instant, usize)> {
    let mut shown = Vec::new();
    let mut next = 0;
    let Some(mut now) = times.first().copied() else {
        return shown;
    };
    // How long the app took for a frame lately, as of each frame.
    let mut drawn = vec![Duration::ZERO];
    for pair in times.windows(2) {
        drawn.push(frames::drawn(*drawn.last().unwrap(), pair[1] - pair[0]));
    }
    while next < times.len() {
        let newest = times.partition_point(|time| *time <= now).max(1) - 1;
        let later = times.get(newest + 1).copied();
        let ready = if newest < next {
            later
        } else {
            let ready = pace.when(times[newest], drawn[newest]);
            if ready <= now {
                pace.shown(times[newest]);
                shown.push((now, newest));
                next = newest + 1;
                continue;
            }
            Some(later.map_or(ready, |later| later.min(ready)))
        };
        now = ready.unwrap();
    }
    shown
}

proptest! {
    #![proptest_config(Config { cases: 96, failure_persistence: None, ..Config::default() })]

    #[test]
    fn no_malformed_request_saves_a_device(
        query in query(),
        // Every character a URI may hold; hyper refuses the others itself.
        raw in "[!$-;=?-Z_a-z~]{0,60}",
        https in any::<bool>(),
        path in prop::sample::select(vec!["/pair", "/unpair", "/serverinfo"]),
    ) {
        run(async {
            let server = Server::new("test")?;
            let device = https.then(|| &*DEVICE);
            for query in [query.as_str(), raw.as_str()] {
                // A complete first request rightly waits for a PIN that nobody types.
                let target = format!("{path}?{query}");
                let asked = server.ask(device, &target);
                if let Ok(reply) = tokio::time::timeout(Duration::from_millis(200), asked).await {
                    client_xml::parse(&reply?)?;
                }
                ensure!(lock(&server.host.pins).numbers().is_empty(), "a request was left over");
            }
            ensure!(server.saved()?.clients.is_empty(), "a device was saved");
            Ok(())
        })?;
    }

    #[test]
    fn replies_are_xml_the_client_reads(name in any::<String>(), message in any::<String>()) {
        // What XML can't carry is dropped, and the client trims or folds white space.
        let plain = |text: &str| -> String {
            text.chars().filter(|c| !c.is_whitespace() && !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}')).collect()
        };
        let document = xml::document(Status::Ok, &message, &xml::element("hostname", &name));
        let read = client_xml::parse_reply(&document)
            .map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(plain(&read.find_text("hostname").unwrap_or_default()), plain(&name));
        prop_assert_eq!(plain(read.attribute("status_message").unwrap_or_default()), plain(&message));
    }

    #[test]
    fn only_addresses_near_this_pc_may_pair(peer in any::<u32>(), local in any::<u32>()) {
        let (peer, local) = (Ipv4Addr::from(peer), Ipv4Addr::from(local));
        let tailscale = |a: Ipv4Addr| u32::from(a) >> 22 == u32::from(Ipv4Addr::new(100, 64, 0, 0)) >> 22;
        let expected = peer.is_private() || peer.is_loopback() || peer.is_link_local()
            || tailscale(peer) && tailscale(local);
        prop_assert_eq!(pairing::may_start_pairing(peer.into(), local.into()), expected);
        prop_assert_eq!(
            pairing::may_start_pairing(peer.to_ipv6_mapped().into(), local.to_ipv6_mapped().into()),
            expected
        );
    }

    #[test]
    fn a_far_address_cannot_start_pairing(peer in any::<u32>()) {
        let peer = Ipv4Addr::from(peer);
        prop_assume!(!pairing::may_start_pairing(peer.into(), Ipv4Addr::LOCALHOST.into()));
        run(async {
            let server = Server::new("test")?;
            let target = start(&crypto::random::<16>());
            let asked = server.ask_from(peer, None, &target);
            let reply = tokio::time::timeout(Duration::from_secs(5), asked)
                .await
                .context("the request waits for a PIN")??;
            ensure!(!says_paired(&reply)?);
            Ok(())
        })?;
    }

    #[test]
    fn waiting_requests_stay_within_their_limits(
        asks in prop::collection::vec((0..24_u8, 0..4_u8), 0..120),
    ) {
        let (mut desk, mut pairings) = (PinDesk::default(), Pairings::default());
        let mut expected = HashSet::new();
        for (peer, id) in asks {
            // A device's new request takes the place of its own older one.
            expected.remove(&(peer, id));
            let from_peer = expected.iter().filter(|(other, _)| *other == peer).count();
            let allowed = from_peer < pairing::PER_PEER && expected.len() < pairing::WAITING;
            let address = IpAddr::from([10, 0, 0, peer]);
            let added = desk.add(&mut pairings, &format!("{peer} {id}"), "name", "certificate", address);
            prop_assert_eq!(added.is_ok(), allowed);
            if allowed {
                expected.insert((peer, id));
            }
            // The numbers count answerable requests, so none was lost or left behind.
            prop_assert_eq!(desk.numbers().len(), expected.len());
        }
    }

    #[test]
    fn connections_stay_within_their_limits(
        events in prop::collection::vec((0..12_u8, prop::bool::weighted(0.1)), 0..1400),
    ) {
        let admission = Admission::default();
        let mut held: HashMap<u8, Vec<_>> = HashMap::new();
        for (peer, closes) in events {
            let total: usize = held.values().map(Vec::len).sum();
            let mine = held.entry(peer).or_default();
            if closes {
                mine.pop();
                continue;
            }
            let allowed = mine.len() < tls::PER_PEER && total < tls::CONNECTIONS;
            let admitted = admission.admit(IpAddr::from([10, 0, 0, peer]));
            prop_assert_eq!(admitted.is_some(), allowed);
            mine.extend(admitted);
        }
    }

    #[test]
    fn the_server_never_listens_on_every_address(first in any::<IpAddr>(), bind in any::<IpAddr>(), args in prop::collection::vec("(--[a-z-]{0,12}|[0-9]{0,6})", 0..4)) {
        let every = [IpAddr::from([0_u8; 4]), IpAddr::from([0_u16; 8]), Ipv4Addr::UNSPECIFIED.to_ipv6_mapped().into()];
        for bind in every.into_iter().chain([bind]) {
            let binds = [first, bind].into_iter().flat_map(|bind| ["--bind".to_owned(), bind.to_string()]);
            let line = args.iter().cloned().chain(binds).map(OsString::from);
            if let Ok(Command::Run(options)) = config::parse(line) {
                // The admin page stays on the first one.
                prop_assert_eq!(options.bind, first.to_canonical());
                prop_assert_eq!(&options.also, &[bind.to_canonical()]);
                prop_assert!(!options.bind.is_unspecified() && !bind.to_canonical().is_unspecified());
            }
        }
    }

    #[test]
    fn a_typed_line_needs_a_waiting_request(line in any::<String>()) {
        prop_assert!(config::answer(&mut PinDesk::default(), &line) != "PIN sent.");
    }
}

proptest! {
    // Every case is a whole handshake.
    #![proptest_config(Config { cases: 24, failure_persistence: None, ..Config::default() })]

    #[test]
    fn only_the_right_pin_pairs_and_only_that_device_lists(shown in pin(), wrong in pin(), other in any::<u32>(), name in "[a-zA-Z0-9 <&>\"']{1,40}") {
        run(async {
            let server = Server::new(&name)?;
            let other = Ipv4Addr::from(other);
            let other = if other.is_loopback() { Ipv4Addr::new(192, 168, 1, 2) } else { other };
            if wrong != shown {
                ensure!(!server.pair(&shown, &wrong, other).await?, "a wrong PIN paired");
                ensure!(server.saved()?.clients.is_empty(), "a wrong PIN saved a device");
                ensure!(!server.listed_for(&DEVICE).await?, "an unpaired device got the list");
            }
            ensure!(server.pair(&shown, &shown, other).await?, "the right PIN did not pair");
            ensure!(server.listed_for(&DEVICE).await?, "the paired device got no list");
            ensure!(!server.listed_for(&STRANGER).await?, "a stranger got the list");

            let id = server.host.paired.read().ok().context("poisoned")?.unique_id.clone();
            let folder = DataFolder::open(server.folder.path())?;
            let restarted = Server {
                host: Arc::new(Host::open(&folder, name.clone(), 48989, 48984)?),
                folder: server.folder,
            };
            let info = restarted.ask(None, "/serverinfo").await?;
            ensure!(ServerInfo::parse(&info, 48989)?.unique_id == id, "a restart changed the ID");
            ensure!(restarted.listed_for(&DEVICE).await?, "a restart lost the device");

            restarted.ask(Some(&STRANGER), "/unpair").await?;
            ensure!(restarted.listed_for(&DEVICE).await?, "a stranger unpaired the device");
            restarted.ask(Some(&DEVICE), "/unpair").await?;
            ensure!(!restarted.listed_for(&DEVICE).await?, "an unpaired device got the list");
            ensure!(restarted.saved()?.clients.is_empty(), "unpairing was not saved");
            Ok(())
        })?;
    }
}

thread_local! {
    static GPU: Rc<(Arc<Cuda>, Scaler)> = {
        let cuda = Cuda::open().unwrap();
        let scaler = Scaler::new(&cuda).unwrap();
        Rc::new((cuda, scaler))
    };
}

/// A side of a picture small enough to draw many times.
fn side() -> impl Strategy<Value = u32> {
    1..80_u32
}

proptest! {
    #![proptest_config(Config { cases: 512, failure_persistence: None, ..Config::default() })]

    /// The picture keeps its colours, fills one direction, and has only black around it.
    #[test]
    fn a_scaled_picture_is_centred_on_black(
        from in (side(), side()),
        to in (side(), side()),
        colour in any::<[u8; 4]>(),
    ) {
        let colour = colour.map(|channel| channel | 1);
        let fit = Fit::new(from, to).unwrap();
        let mut drawn = vec![0; 7];
        fit.draw(&colour.repeat((from.0 * from.1) as usize), &mut drawn).unwrap();
        prop_assert_eq!(drawn.len(), (to.0 * to.1 * 4) as usize);
        let inside = |at: usize| drawn.get(at * 4..at * 4 + 4).unwrap() == colour;
        let (width, height) = (to.0 as usize, to.1 as usize);
        let row = (0..height).map(|y| (0..width).filter(|x| inside(y * width + x)).count()).max().unwrap();
        let column = (0..width).map(|x| (0..height).filter(|y| inside(y * width + x)).count()).max().unwrap();
        let painted = (0..width * height).filter(|at| inside(*at)).count();
        prop_assert!(row == width || column == height);
        prop_assert_eq!(painted, row * column);
        let black = drawn.as_chunks::<4>().0.iter().filter(|pixel| **pixel == [0; 4]).count();
        prop_assert_eq!(painted + black, width * height);
    }

    /// In the same size nothing changes.
    #[test]
    fn a_picture_that_fits_is_left_alone(
        (size, picture) in (side(), side()).prop_flat_map(|size| {
            let bytes = (size.0 * size.1 * 4) as usize;
            (Just(size), prop::collection::vec(any::<u8>(), bytes))
        }),
    ) {
        let mut drawn = Vec::new();
        Fit::new(size, size).unwrap().draw(&picture, &mut drawn).unwrap();
        prop_assert_eq!(drawn, picture);
    }

    /// The GPU draws exactly what the CPU does.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn the_gpu_scales_like_the_cpu(
        (from, picture) in (side(), side()).prop_flat_map(|size| {
            let bytes = (size.0 * size.1 * 4) as usize;
            (Just(size), prop::collection::vec(any::<u8>(), bytes))
        }),
        to in (side(), side()),
    ) {
        let (cuda, scaler) = &*GPU.with(Rc::clone);
        let fit = Fit::new(from, to).unwrap();
        let app = Surface::new(cuda, from.0, from.1).unwrap();
        let client = Surface::new(cuda, to.0, to.1).unwrap();
        app.upload(&picture, from.0 as usize * 4).unwrap();
        scaler.draw(&fit, &app, &client).unwrap();
        let (mut by_gpu, mut by_cpu) = (Vec::new(), Vec::new());
        client.download(&mut by_gpu).unwrap();
        fit.draw(&picture, &mut by_cpu).unwrap();
        prop_assert_eq!(by_gpu, by_cpu);
    }

    /// Packets sent together arrive as if each had been sent alone: whole, in order, none twice.
    #[test]
    fn packets_sent_together_arrive_one_by_one(
        packets in prop::collection::vec(
            (prop::sample::select(vec![1_usize, 64, 1040, 1392]), any::<u8>())
                .prop_map(|(size, byte)| vec![byte; size]),
            1..48,
        ),
        limit in 0..80_000_usize,
    ) {
        let ping = [7; 16];
        let server = media::bind(Ipv4Addr::LOCALHOST.into(), 0).unwrap();
        let client = media::bind(Ipv4Addr::LOCALHOST.into(), 0).unwrap();
        client.send_to(&ping, server.local_addr().unwrap()).unwrap();
        let mut media = Media::new(server, ping);
        prop_assert!(media.learn());
        let mut rest = &packets[..];
        while !rest.is_empty() {
            let (batch, later) = media::batch(rest, limit);
            prop_assert!(!batch.is_empty());
            let bytes = batch.iter().map(Vec::len).sum::<usize>();
            prop_assert!(batch.len() == 1 || bytes <= limit);
            media.send_all(batch, &mut media::Budget::within(Duration::from_millis(8)));
            rest = later;
        }
        prop_assert!(media.batches(), "the system took no batch");
        let mut buffer = [0; 2048];
        for packet in &packets {
            let length = client.recv(&mut buffer).unwrap();
            prop_assert_eq!(&buffer[..length], &packet[..]);
        }
        prop_assert!(client.recv(&mut buffer).is_err());
    }

    /// No pointer position leaves the app's picture.
    #[test]
    fn the_pointer_stays_in_the_picture(
        from in (1..=16384_u32, 1..=16384_u32),
        to in (1..=16384_u32, 1..=16384_u32),
        at in any::<(i16, i16)>(),
        of in any::<(i16, i16)>(),
    ) {
        let (x, y) = Fit::new(from, to).unwrap().point(at, of);
        prop_assert!((0.0..f64::from(from.0)).contains(&x));
        prop_assert!((0.0..f64::from(from.1)).contains(&y));
    }

    /// Mixing to other speakers keeps the time and never gets louder than full volume.
    #[test]
    fn mixed_sound_never_clips(
        samples in prop::collection::vec(-1.0..=1.0_f32, 0..960),
        from in prop::sample::select(vec![2_usize, 6, 8]),
        to in prop::sample::select(vec![2_usize, 6, 8]),
    ) {
        let mut mixed = Vec::new();
        audio::remix(&samples, from, to, &mut mixed);
        prop_assert_eq!(mixed.len(), samples.len() / from * to);
        prop_assert!(mixed.iter().all(|level| level.abs() <= 1.0001));
        if from == to {
            prop_assert_eq!(&mixed[..], &samples[..mixed.len()]);
        }
    }

    /// Whatever a client says it lost, the answer covers every request put together.
    #[test]
    fn recovery_covers_every_request(
        payloads in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..20), 1..5),
    ) {
        let requests = payloads.iter().map(|payload| control::lost(payload));
        let all = requests.clone().reduce(Recovery::and).unwrap();
        for request in requests {
            if let Recovery::Without { first, last } = all {
                let Recovery::Without { first: from, last: to } = request else {
                    return Err(TestCaseError::fail("a whole picture was asked for"));
                };
                prop_assert!(first <= from && from <= to && to <= last);
            }
        }
    }

    /// A start request is refused or asks for something this server can do.
    #[test]
    fn a_start_request_is_within_bounds(
        mode in prop_oneof![value(), "[0-9]{1,5}x[0-9]{1,5}x[0-9]{1,6}"],
        app in prop_oneof![value(), "[0-9]{1,11}"],
        surround in prop::option::of(prop_oneof![value(), "[0-9]{1,11}"]),
    ) {
        let mut fields = HashMap::from([("mode".to_owned(), mode), ("appid".to_owned(), app)]);
        fields.extend(surround.map(|info| ("surroundAudioInfo".to_owned(), info)));
        if let Ok(launch) = launch::Launch::parse(&fields) {
            let mode = launch.mode;
            prop_assert!(mode.width % 2 == 0 && mode.height % 2 == 0 && mode.fps > 0);
            prop_assert!(Fit::new((mode.width, mode.height), (1920, 1080)).is_ok());
        }
    }
}

proptest! {
    #![proptest_config(Config { cases: 24, failure_persistence: None, ..Config::default() })]

    /// Only a paired device may start, resume or end a game.
    #[test]
    fn a_stranger_cannot_play(
        route in prop::sample::select(vec!["launch", "resume", "cancel"]),
        query in query(),
    ) {
        run(async {
            let server = Server::new("PC")?;
            let reply = server.ask(Some(&STRANGER), &format!("/{route}?{query}")).await?;
            ensure!(
                client_xml::parse_reply(&reply).is_err() || !reply.contains("status_code=\"200\""),
                "a stranger was let in: {reply}"
            );
            Ok(())
        })?;
    }
}

proptest! {
    /// Any text is read without failing, and what Steam writes comes back as it was.
    #[test]
    fn steam_files_are_read(text in any::<String>(), words in prop::collection::vec(("[^\\x00]{0,12}", "[^\\x00]{0,12}"), 0..8)) {
        library::pairs(&text);
        let escape = |text: &str| text.replace('\\', r"\\").replace('"', "\\\"");
        let file: String = words
            .iter()
            .map(|(name, value)| format!("\t\"{}\"\t\t\"{}\"\n", escape(name), escape(value)))
            .collect();
        prop_assert_eq!(library::pairs(&format!("\"AppState\"\n{{\n{file}}}\n")), words);
    }

    /// Every complete game is listed once, with a number clients accept; tools are not.
    #[test]
    fn installed_steam_games_are_listed(
        games in prop::collection::btree_map(229_000..i32::MAX.cast_unsigned(), (0u32..8, any::<bool>()), 0..6),
    ) {
        let home = tempfile::tempdir()?;
        let root = home.path().join(".local/share/Steam");
        let apps = root.join("steamapps");
        std::fs::create_dir_all(apps.join("common"))?;
        std::fs::write(
            apps.join("libraryfolders.vdf"),
            format!("\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} }}", root.display()),
        )?;
        for (id, (state, tool)) in &games {
            let folder = apps.join("common").join(id.to_string());
            std::fs::create_dir(&folder)?;
            if *tool {
                std::fs::write(folder.join("toolmanifest.vdf"), "")?;
            }
            std::fs::write(
                apps.join(format!("appmanifest_{id}.acf")),
                format!("\"AppState\" {{ \"appid\" \"{id}\" \"name\" \"Game {id}\" \"StateFlags\" \"{state}\" \"installdir\" \"{id}\" }}"),
            )?;
        }
        let listed = library::games(home.path());
        let mut titles: Vec<_> = listed.iter().map(|game| game.title.clone()).collect();
        let mut expected: Vec<_> = games
            .iter()
            .filter(|(_, (state, tool))| state & 4 != 0 && !tool)
            .map(|(id, _)| format!("Game {id}"))
            .collect();
        titles.sort();
        expected.sort();
        prop_assert_eq!(titles, expected);
        prop_assert!(listed.iter().all(|game| (2000..=i32::MAX.cast_unsigned()).contains(&game.id)));
    }

    /// A cover made of an icon is 3:4 and shows all of the icon; a file that is not one is refused.
    #[test]
    fn covers_show_the_whole_icon(
        (side, pixels) in (2..40_u32).prop_flat_map(|side| {
            (Just(side), prop::collection::vec(any::<[u8; 3]>(), (side * side) as usize))
        }),
        junk in prop::collection::vec(any::<u8>(), 0..200),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut icon = Vec::new();
        let mut encoder = png::Encoder::new(&mut icon, side, side);
        encoder.set_color(png::ColorType::Rgb);
        encoder.write_header().unwrap().write_image_data(&pixels.concat()).unwrap();
        prop_assert!(cover::poster(&junk).is_err());
        prop_assert!(cover::poster(&icon[..cut.index(icon.len() / 2)]).is_err());

        let cover = cover::poster(&icon).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(&cover)).read_info().unwrap();
        let (width, height) = (reader.info().width, reader.info().height);
        prop_assert_eq!(width * 4, height * 3);
        let mut shown = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut shown).unwrap();
        let (left, top) = ((width - side) / 2, (height - side) / 2);
        for (at, pixel) in (0..).zip(&pixels) {
            let at = ((top + at / side) * width + left + at % side) as usize * 3;
            prop_assert_eq!(&shown[at..at + 3], pixel);
        }
    }

    /// Whatever order the capture and the viewers act in, a frame somebody reads is never
    /// written over, the capture always finds room, and every viewer gets the newest frame.
    #[test]
    fn viewers_never_share_a_frame_with_the_capture(
        steps in prop::collection::vec((0..6_u8, 0..VIEWERS, any::<bool>()), 1..200),
    ) {
        let now = std::time::Instant::now();
        let mut frames = Frames::default();
        let mut filling = None;
        let mut content = [0_u32; SURFACES];
        let mut newest = 0;
        // For each viewer, the surface it reads and what was in it.
        let mut viewers: [Option<Option<(usize, u32)>>; VIEWERS] = [None; VIEWERS];
        for (step, place, good) in steps {
            match step {
                0 | 1 if filling.is_none() => {
                    let slot = frames.fill();
                    prop_assert!(slot.is_some());
                    filling = slot;
                    content[slot.unwrap()] = u32::MAX;
                }
                0 | 1 => {
                    prop_assert_eq!(frames.fill(), None);
                    frames.filled(good.then_some(now));
                    if let (Some(slot), true) = (filling.take(), good) {
                        newest += 1;
                        content[slot] = newest;
                    }
                }
                2 => {
                    let free = viewers.iter().position(Option::is_none);
                    prop_assert_eq!(frames.join(), free);
                    if let Some(place) = free {
                        viewers[place] = Some(None);
                    }
                }
                3 => {
                    frames.leave(place);
                    viewers[place] = None;
                }
                4 => {
                    frames.recover(place, Recovery::Whole);
                    prop_assert_eq!(
                        frames.news(place),
                        viewers[place].map(|_| News::Recovery)
                    );
                    let expected = viewers[place].map(|_| Recovery::Whole);
                    prop_assert_eq!(frames.recovery(place), expected);
                    prop_assert_eq!(frames.recovery(place), None);
                }
                _ => {
                    let due = viewers[place]
                        .is_some_and(|had| newest > had.map_or(0, |(_, number)| number));
                    prop_assert_eq!(frames.news(place).is_some(), due);
                    let shown = frames.show(place);
                    prop_assert_eq!(shown.is_some(), due);
                    if let Some((slot, _)) = shown {
                        prop_assert_eq!(content[slot], newest);
                        viewers[place] = Some(Some((slot, newest)));
                    }
                }
            }
            for (slot, number) in viewers.iter().flatten().flatten() {
                prop_assert_eq!(content[*slot], *number);
            }
        }
    }

    /// No two sessions share a port, and none takes one of the server's own.
    #[test]
    fn every_port_is_used_once(http in 1..=u16::MAX) {
        let Some(places) = Ports::after(http) else {
            prop_assert!(rtsp_port(http).is_none());
            return Ok(());
        };
        let mut used = HashSet::from([http]);
        prop_assert!(used.insert(rtsp_port(http).unwrap()));
        for ports in places {
            for port in [ports.video, ports.control, ports.audio] {
                prop_assert!(used.insert(port));
            }
        }
    }

    /// Whatever the app's rhythm, a client gets no more than it can show, the last frame always
    /// comes, and none waits longer than until the client can take one, and a little.
    #[test]
    fn pacing_holds_frames_only_as_long_as_it_must(
        client in 24_000..=144_000_u32,
        faster in 1.06..6_f64,
        gaps in prop::collection::vec(0..60_000_u64, 1..200),
    ) {
        let app = (f64::from(client) * faster / 1000.).ceil() as u32;
        let start = Instant::now();
        let mut times = vec![start];
        for gap in gaps {
            times.push(*times.last().unwrap() + Duration::from_micros(gap));
        }
        let shown = play(&mut Pace::new(app, client, start).unwrap(), &times);
        prop_assert_eq!(shown.last().unwrap().1, times.len() - 1);
        let interval = Duration::from_secs_f64(1000. / f64::from(client));
        for (index, (at, frame)) in shown.iter().enumerate() {
            let waited = *at - times[*frame];
            prop_assert!(waited <= interval * 3 / 2, "waited {waited:?}");
            // The first may be late by an interval and the last early by a quarter of one. In
            // between, the beat moves by a 64th at most.
            let count = (shown.len() - 1 - index) as f64;
            let least = interval.mul_f64((count * 63. / 64. - 1.25).max(0.));
            let time = shown.last().unwrap().0 - *at;
            prop_assert!(time + Duration::from_micros(1) >= least, "{time:?} < {least:?}");
        }
    }

    /// Once it follows an app that draws evenly, or nearly, no frame waits at all and the client
    /// gets every second one, or third, and so on.
    #[test]
    fn an_even_app_is_shown_without_waiting(
        client in 24_000..=144_000_u32,
        times_faster in 2..=4_u32,
        phase in 0..20_000_u64,
        uneven in prop::collection::vec(0..1000_u32, 1200),
    ) {
        let app = f64::from(client * times_faster) / 1000.;
        let drawn = Duration::from_secs_f64(1. / app);
        let start = Instant::now();
        let first = start + Duration::from_micros(phase);
        let times = (0..).zip(&uneven).map(|(index, uneven)| {
            first + drawn * index + drawn * *uneven / 5000
        }).collect::<Vec<_>>();
        let mut pace = Pace::new(app.round() as u32, client, start).unwrap();
        let mut shown = play(&mut pace, &times);
        // The very last frame may wait, as no better one follows.
        shown.pop();
        for pair in shown.windows(2).skip(150) {
            prop_assert_eq!(pair[1].0, times[pair[1].1]);
            prop_assert_eq!(pair[1].1 - pair[0].1, times_faster as usize);
        }
    }

}

/// Requests to the page's private parts, near and far from what it expects.
fn visits() -> impl Strategy<Value = Visit> {
    let path = prop_oneof![
        Just("/api/state".to_owned()),
        Just("/api/games".to_owned()),
        Just("/api/cover?appid=1001".to_owned()),
        Just("/api/do".to_owned()),
        "/api/(state|games|cover|do)[/?a-z0-9=]{0,12}",
    ];
    let body = prop_oneof![
        Just(br#"{"do":"close"}"#.to_vec()),
        Just(br#"{"do":"unpair","device":"one"}"#.to_vec()),
        "[0-9]{6}".prop_map(|code| format!(r#"{{"do":"approve","code":"{code}"}}"#).into_bytes()),
        prop::collection::vec(any::<u8>(), 0..1500),
    ];
    let method = prop::sample::select(vec!["GET", "POST", "HEAD", "PUT", "DELETE", "OPTIONS"]);
    (method, path, any::<bool>(), body).prop_map(|(method, path, from_page, body)| Visit {
        method: method.to_owned(),
        path,
        cookie: None,
        from_page,
        body,
    })
}

proptest! {
    #![proptest_config(Config { cases: 128, failure_persistence: None, ..Config::default() })]

    /// Nothing private is answered or changed for a browser that was not approved: without a
    /// cookie, with a made-up one, while it still waits, and after it was removed.
    #[test]
    fn only_approved_browsers_get_in(
        visit in visits(),
        made_up in "[0-9a-f]{64}|[!-:<-~]{0,80}",
        state in 0..4_u8,
    ) {
        run(async {
            let server = Server::new("PC")?;
            let cookie = match state {
                0 => None,
                1 => Some(made_up),
                2 => Some(lock(&server.host.admin).ask(Ipv4Addr::LOCALHOST.into(), "Browser")?.0),
                _ => {
                    let token = server.approve_browser()?;
                    let admin::Who::Approved { id } = lock(&server.host.admin).who(&token) else {
                        anyhow::bail!("the approved browser is not known");
                    };
                    let forget = serde_json::json!({ "do": "forget", "browser": id });
                    let (status, _, _) = server.visit(Ipv4Addr::LOCALHOST, Visit {
                        method: "POST".to_owned(),
                        path: "/api/do".to_owned(),
                        cookie: Some(token.clone()),
                        from_page: true,
                        body: forget.to_string().into_bytes(),
                    }).await?;
                    ensure!(status == 200, "a browser could not be removed");
                    Some(token)
                }
            };
            let (status, _, body) = server
                .visit(Ipv4Addr::LOCALHOST, Visit { cookie, ..visit })
                .await?;
            ensure!([401, 403, 404, 405].contains(&status), "{status}: {body}");
            ensure!(!body.contains("devices") && !body.contains("title"));
            Ok(())
        })?;
    }

    /// Far addresses, and changes asked for by another site's page, are refused even with an
    /// approved browser's cookie. Nothing it sends breaks the server or is repeated.
    #[test]
    fn approval_does_not_open_the_page_to_others(
        visit in visits(),
        far in any::<u32>().prop_map(Ipv4Addr::from),
    ) {
        run(async {
            let server = Server::new("PC")?;
            let token = server.approve_browser()?;
            let visit = Visit { cookie: Some(token), ..visit };
            let near = pairing::may_start_pairing(far.into(), Ipv4Addr::LOCALHOST.into());
            if !near {
                let (status, _, body) = server.visit(far, visit.clone()).await?;
                // Says only why, never what was asked or is private. A HEAD reply may lose
                // its body on the way, depending on the route.
                let told = serde_json::json!({ "message": admin::REFUSED }).to_string();
                let headless = visit.method == "HEAD" && body.is_empty();
                ensure!(status == 403 && (body == told || headless), "{far} got {status}: {body}");
            }
            let changes = !["GET", "HEAD"].contains(&visit.method.as_str());
            let expected = changes && !visit.from_page;
            let (status, _, _) = server.visit(Ipv4Addr::LOCALHOST, visit).await?;
            ensure!((status == 403) == expected, "{status}");
            ensure!(status != 500, "the server failed");
            Ok(())
        })?;
    }

    /// A PIN typed on the page, right or malformed, appears in no reply.
    #[test]
    fn the_page_never_repeats_a_pin(pin in "[0-9]{4}|[0-9]{7,9}", number in any::<u64>()) {
        run(async {
            let server = Server::new("PC")?;
            let cookie = Some(server.approve_browser()?);
            let body = serde_json::json!({ "do": "pin", "number": number, "pin": pin });
            let (status, _, reply) = server.visit(Ipv4Addr::LOCALHOST, Visit {
                method: "POST".to_owned(),
                path: "/api/do".to_owned(),
                cookie,
                from_page: true,
                body: body.to_string().into_bytes(),
            }).await?;
            ensure!(status == if pin.len() == 4 { 409 } else { 400 }, "{status}");
            ensure!(!reply.contains(&pin), "{reply}");
            Ok(())
        })?;
    }

    /// Waiting codes stay few and different, each approves only the browser that shows it, and
    /// approved browsers survive a restart.
    #[test]
    fn a_code_approves_one_browser(
        peers in prop::collection::vec(any::<u8>(), 1..40),
        chosen in any::<prop::sample::Index>(),
    ) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("browsers.json");
        let mut desk = admin::Desk::open(path.clone()).unwrap();
        let mut given: Vec<(u8, String, admin::Code)> = Vec::new();
        for peer in peers {
            if let Ok((token, code)) = desk.ask(Ipv4Addr::new(10, 0, 0, peer).into(), "Browser") {
                prop_assert!(given.iter().all(|(_, _, other)| *other != code));
                given.push((peer, token, code));
            }
        }
        prop_assert!(given.len() <= admin::WAITING);
        for (peer, _, _) in &given {
            prop_assert!(given.iter().filter(|(p, _, _)| p == peer).count() <= admin::PER_PEER);
        }
        let (_, chosen, code) = chosen.get(&given);
        prop_assert!(desk.approve(*code).unwrap().is_some());
        prop_assert!(desk.approve(*code).unwrap().is_none(), "a code worked twice");
        let saved = std::fs::read_to_string(&path).unwrap();
        prop_assert!(!saved.contains(chosen.as_str()), "the token itself was saved");
        let restarted = admin::Desk::open(path).unwrap();
        for (_, token, _) in &given {
            for desk in [&desk, &restarted] {
                let approved = matches!(desk.who(token), admin::Who::Approved { .. });
                prop_assert_eq!(approved, token == chosen);
            }
        }
    }
}
