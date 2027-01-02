//! `/serverinfo`: what the host says of itself to a paired and to an unpaired device, and the facts it caches for that.

use super::*;

pub(super) type ServerInfoRoute = Option<(std::net::IpAddr, std::net::SocketAddr)>;
pub(super) type ServerInfoFacts = (String, u64, bool);

#[derive(Default)]
pub struct ServerInfoCache {
    pub entries: HashMap<ServerInfoRoute, (Instant, ServerInfoFacts)>,
}
impl ServerInfoCache {
    pub fn get(&mut self, route: ServerInfoRoute, now: Instant) -> Option<ServerInfoFacts> {
        self.entries
            .retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(10));
        self.entries.get(&route).map(|(_, facts)| facts.clone())
    }
}

pub(super) async fn serverinfo(
    State(state): State<GamestreamState>,
    Extension(connection): Extension<Connection>,
    headers: axum::http::HeaderMap,
) -> Response {
    status(state, connection, headers, true).await
}

/// A subscription or a refresh of it carries no user agent and must not extend
/// wake grace. Everything that decides the answer is shared with the HTTPS page.
pub(super) async fn passive_serverinfo(
    State(state): State<GamestreamState>,
    Extension(connection): Extension<Connection>,
) -> Response {
    status(state, connection, Default::default(), false).await
}

async fn status(
    state: GamestreamState,
    connection: Connection,
    headers: axum::http::HeaderMap,
    activity: bool,
) -> Response {
    let h = state.host.clone();
    h.request_codec_probe();
    let deadline = Instant::now() + STARTUP_CODEC_WAIT;
    h.wait_for_startup_codecs(STARTUP_CODEC_WAIT).await;
    // The `Packed444Modes` below is what the startup probe found: a client that connects at
    // once would otherwise cache none. A launch does not wait for it.
    h.wait_for_startup_packed(deadline).await;
    let config = h.config_snapshot();
    let client = if activity {
        authenticated(&h, &connection, 0)
    } else {
        butterpollo_stream::device_access::status_client(&h, &connection)
    }
    .ok();
    if client.is_some() {
        h.ask_pyrowave();
    }
    let device_config = client
        .as_ref()
        .and_then(|client| butterpollo_stream::stream::device_config(&h, client).ok());
    if activity && let Some(client) = &client {
        note_client_agent(
            &h,
            butterpollo_session::state::device_uuid(&client.uuid),
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok()),
        );
    }
    let paired = client.is_some();
    // The peer port does not affect the routed interface. Keep its IPv6 scope.
    let mut peer = connection.peer;
    peer.set_port(0);
    let route = paired.then_some((connection.local.ip(), peer));
    let cached = state
        .serverinfo_cache
        .lock()
        .unwrap()
        .get(route, Instant::now());
    let (mac, pyrowave_link, driver_ready) = match cached {
        Some(facts) => facts,
        None => {
            tokio::task::spawn_blocking(move || {
                if let Some(facts) = state
                    .serverinfo_cache
                    .lock()
                    .unwrap()
                    .get(route, Instant::now())
                {
                    return facts;
                }
                // Unpaired requests never query or cache a private MAC or route.
                let (mac, link) = route.map_or_else(
                    || ("00:00:00:00:00:00".into(), 0),
                    |(local, peer)| {
                        (
                            butterpollo_win_io::net::local_mac(local)
                                .unwrap_or_else(|_| "00:00:00:00:00:00".into()),
                            butterpollo_win_io::net::routed_link_bps(peer) / 1_000_000,
                        )
                    },
                );
                let facts = (mac, link, virtual_display_available());
                state
                    .serverinfo_cache
                    .lock()
                    .unwrap()
                    .entries
                    .insert(route, (Instant::now(), facts.clone()));
                facts
            })
            .await
            .unwrap_or_else(|_| ("00:00:00:00:00:00".into(), 0, false))
        }
    };
    let windows_11 = butterpollo_win_display::display::virtual_display_os();
    let offered_config = device_config.as_ref().unwrap_or(&config);
    if let Err(error) = butterpollo_stream::extensions::probe_serverinfo_audio(offered_config).await
    {
        tracing::warn!(error = %format!("{error:#}"), "Dolby Digital audio is not offered: FFmpeg was not probed");
    }
    serverinfo_response(
        &h,
        &connection,
        &headers,
        &config,
        Some(offered_config),
        client.as_ref(),
        windows_11,
        mac,
        pyrowave_link,
        driver_ready,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn serverinfo_response(
    h: &Shared,
    connection: &Connection,
    headers: &axum::http::HeaderMap,
    config: &butterpollo_config::config::Config,
    offered_config: Option<&butterpollo_config::config::Config>,
    client: Option<&Client>,
    windows_11: bool,
    mac: String,
    pyrowave_link: u64,
    driver_ready: bool,
) -> Response {
    let ports = config.ports().unwrap();
    // The device may have expired while we probed the route and audio.
    let expired = client.is_some_and(Client::access_ended);
    let (client, offered_config, mac, pyrowave_link) = if expired {
        (None, Some(config), "00:00:00:00:00:00".to_owned(), 0)
    } else {
        (client, offered_config, mac, pyrowave_link)
    };
    let paired = client.is_some();
    let (limiter, virtual_limiter, limit) = butterpollo_media_policy::framegen::advertised(
        config,
        config.virtual_display_mode(windows_11) != "disabled",
    );
    let guest = client.and_then(|client| {
        let id = h.device_guests.guest_id(h, &client.uuid)?;
        let mut guest = client.clone();
        h.device_guests.restrict_guest(&mut guest, id);
        Some(guest)
    });
    let client = guest.as_ref().or(client);
    let permission = client.as_ref().map_or(0, |client| client.perm);
    // Artemis lists these commands; a client runs one by its index: the
    // host-wide ones, then the running app's own (`menu_commands`).
    let commands: Vec<String> = if permission & 0x0010_0000 != 0 {
        butterpollo_stream::process::pc_command_names(h, config)
    } else {
        Vec::new()
    };
    // Moonlight stores LocalIP as the IPv4 LAN address; over IPv6 it expects
    // GFE's placeholder, as Vibepollo sends.
    let local_ip = match connection.local.ip().to_canonical() {
        std::net::IpAddr::V6(_) => "127.0.0.1".to_owned(),
        v4 => v4.to_string(),
    };
    let game = remote_game(h);
    // GameStream's public state is scoped to the requesting client. Local
    // maintenance needs the actual session counts, including queued launches.
    // Only the same TLS certificate gets the renewal reason. Never give it
    // maintenance details, even when the caller reaches us over loopback.
    let access_ended = !paired
        && connection.tls
        && connection.certificate.as_deref().is_some_and(|der| {
            h.paired
                .read()
                .unwrap()
                .refused_by_certificate(der)
                .is_some_and(Client::access_ended)
        });
    let local = !access_ended
        && butterpollo_stream::network::browser_on_this_pc(
            connection.peer,
            connection.local,
            headers,
        );
    let (session_count, pending_count) = if local {
        let mut sessions = h.sessions.lock().unwrap();
        let expired = sessions.expire();
        let counts = (
            sessions.active.len().to_string(),
            sessions.pending.len().to_string(),
        );
        drop(sessions);
        if !expired.is_empty() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || drop(expired));
            } else {
                drop(expired);
            }
        }
        counts
    } else {
        (String::new(), String::new())
    };
    // Runtime changes affect every stream of this client; the minima keep a
    // controller's initialization from raising one stream to another's rate.
    let (encoder_bitrate, initial_encoder_bitrate) = client
        .filter(|client| client.perm & VIEW != 0)
        .and_then(|client| {
            h.sessions
                .lock()
                .unwrap()
                .active
                .values()
                .filter(|session| {
                    session.launch.client.uuid == client.uuid
                        && session.launch.role != Role::InputOnly
                        && !session.stopping()
                })
                .map(|session| {
                    (
                        session.bitrate.load(std::sync::atomic::Ordering::Acquire),
                        session.config.bitrate_kbps,
                    )
                })
                .reduce(|(current, initial), (next_current, next_initial)| {
                    (current.min(next_current), initial.min(next_initial))
                })
        })
        .unwrap_or((0, 0));
    let current = game
        .as_ref()
        .filter(|game| {
            client.as_ref().is_some_and(|client| {
                ((device_uuid(&game.owner) == device_uuid(&client.uuid)
                    || comes_back(h, client, &game.generation))
                    && remote_owner(h, &client.uuid) == butterpollo_session::remote::Owner::None)
                    || h.confirmations.lock().unwrap().active(
                        &client.uuid,
                        butterpollo_session::remote::Confirmation::Replace,
                        &game.generation,
                    )
                    // An invited device's app list is the game it can join. Nightjar reads the
                    // list again when this changes.
                    || (client.perm & VIEW != 0
                        && butterpollo_stream::invites::invited_live(client)
                        && butterpollo_stream::invites::visible_apps(h, client)(game.app.id))
            })
        })
        .map_or(0, |game| game.app.id);
    let current_uuid = game
        .as_ref()
        .filter(|game| game.app.id == current && current != 0)
        .map(|game| game.app.uuid.clone())
        .unwrap_or_default();
    let owned_device_config;
    let offered_config = match offered_config {
        Some(offered) => offered,
        None => {
            owned_device_config =
                client.and_then(|client| butterpollo_stream::stream::device_config(h, client).ok());
            owned_device_config.as_ref().unwrap_or(config)
        }
    };
    // HEVC or AV1 turned off for this device is not in its offer.
    let codecs = butterpollo_stream::extensions::offered_codecs(h, offered_config);
    let mut fields = vec![
        (
            "NetworkPathVersion",
            u8::from(permission & VIEW != 0).to_string(),
        ),
        (
            "HardwareMetricsVersion",
            u8::from(permission & VIEW != 0 && config.hardware_metrics()).to_string(),
        ),
        // 0 for plain HTTP and unpaired requests; the native API
        // (`docs/native-api.md`) answers paired HTTPS only.
        (
            rubylight_native_api::SERVERINFO_FIELD,
            if paired {
                rubylight_native_api::API_VERSION
            } else {
                0
            }
            .to_string(),
        ),
        ("hostname", butterpollo_stream::network::host_name(config)),
        // Matches Vibepollo 2.23.1 / Vibeshine 2.25.1 so clients can tailor OS-specific shortcut hints.
        ("HostPlatform", std::env::consts::OS.into()),
        ("appversion", "7.1.431.-1".into()),
        ("GfeVersion", "3.23.0.74".into()),
        ("uniqueid", h.paired.read().unwrap().unique_id.clone()),
        ("HttpsPort", ports.https.to_string()),
        ("ExternalPort", ports.http.to_string()),
        ("PairStatus", u8::from(paired).to_string()),
        ("currentgame", current.to_string()),
        ("currentgameuuid", current_uuid),
        ("GuestLaunchVersion", "1".into()),
        (
            "state",
            if current == 0 {
                "SUNSHINE_SERVER_FREE"
            } else {
                "SUNSHINE_SERVER_BUSY"
            }
            .into(),
        ),
        ("LocalIP", local_ip),
        ("mac", mac),
        (
            "MaxLumaPixelsHEVC",
            if codecs & 0x100 != 0 {
                "1869449984"
            } else {
                "0"
            }
            .into(),
        ),
        ("ServerCodecModeSupport", (codecs & !0x40000000).to_string()),
        ("RustHostVersion", env!("CARGO_PKG_VERSION").into()),
        ("RustHostEncoderBitrateKbps", encoder_bitrate.to_string()),
        (
            "RustHostInitialEncoderBitrateKbps",
            initial_encoder_bitrate.to_string(),
        ),
        // Why this device's latest stream failed, in the host's words: Moonlight
        // shows only the termination code, Nightjar asks for this after it.
        (
            "RustHostLastFailure",
            client
                .and_then(|client| h.last_failure(&client.uuid))
                .or_else(|| access_ended.then(|| CLIENT_ACCESS_ENDED.to_owned()))
                .unwrap_or_default(),
        ),
        ("RustHostSessionCount", session_count),
        ("RustHostPendingSessionCount", pending_count),
        (
            "RustHostApplicationActive",
            if local {
                u8::from(
                    game.is_some()
                        || butterpollo_stream::power_action::open_coop(h).is_some()
                        || h.workstation_busy(),
                )
                .to_string()
            } else {
                String::new()
            },
        ),
        (
            "RustHostProfile",
            if local {
                butterpollo_session::migration::profile_id(&h.directory)
            } else {
                String::new()
            },
        ),
        ("PyroWaveHostLinkMbps", pyrowave_link.to_string()),
        (
            "PyroWaveBandwidthProbeBytes",
            if paired { "33554432" } else { "0" }.into(),
        ),
        // `/pyrowave-udp-probe`, as Vibeshine serves it, and its wire budget:
        // a PyroWave bitrate is the stream's total on the wire, and each
        // record-framed picture gets what remains after packet overhead and
        // one critical block's parity (`pyrowave::budget`). Nonary's
        // calibration converts its measured total with the same two values.
        ("PyroWaveUdpProbeVersion", u8::from(paired).to_string()),
        ("PyroWaveUdpHandshakeVersion", u8::from(paired).to_string()),
        ("PyroWaveUdpProbeBurstVersion", u8::from(paired).to_string()),
        ("PyroWaveWireBudgetVersion", u8::from(paired).to_string()),
        (
            "PyroWaveCriticalFecPercentage",
            if paired {
                config.pyrowave_fec_percentage().clamp(0, 100).to_string()
            } else {
                String::new()
            },
        ),
        (
            "PyroWaveMinParityShards",
            if paired {
                butterpollo_media_policy::pyrowave::MIN_PARITY_SHARDS.to_string()
            } else {
                String::new()
            },
        ),
        ("Permission", permission.to_string()),
        ("FrameLimiterSupported", "1".into()),
        ("FrameLimiterEnabled", u8::from(limiter).to_string()),
        (
            "VirtualDisplayFrameLimiterEnabled",
            u8::from(virtual_limiter).to_string(),
        ),
        ("FrameLimiterFpsLimitMilliHz", limit.to_string()),
        // Artemis offers virtual-display launches only when capable.
        (
            "VirtualDisplayCapable",
            (config.virtual_display_mode(windows_11) != "disabled").to_string(),
        ),
        ("VirtualDisplayDriverReady", driver_ready.to_string()),
        (
            "VirtualDisplayDefault",
            (driver_ready
                && butterpollo_stream::extensions::default_virtual_display(
                    offered_config,
                    windows_11,
                    client,
                ))
            .to_string(),
        ),
        ("ControllerPreparation", "1".into()),
        (
            "VirtualDisplayHDRCapable",
            (config.virtual_display_mode(windows_11) != "disabled"
                && butterpollo_stream::extensions::supports_hdr(codecs)
                && virtual_display_has_hdr())
            .to_string(),
        ),
        // The web console ships the Devices page and global pending banner, so Nightjar may use
        // this host's pre-pairing guidance copy. Informational only, and sent unpaired too.
        ("PairingGuide", "1".into()),
    ];
    // Sleep PC (`/power-actions/v1`), for paired HTTPS clients only, as in
    // Vibepollo. Stock Moonlight ignores these.
    if let Some(client) = client {
        // Only a paired device that sees its own foreground game can
        // take a Quit confirmation with it. An idle reply advertises the
        // ability without identifying a game another device is playing.
        if client.allows(butterpollo_session::state::LAUNCH_APPS) {
            let target = game
                .as_ref()
                .filter(|game| {
                    current != 0 && current == game.app.id && same_device(&game.owner, &client.uuid)
                })
                .map(|game| game_target(h, game).to_string())
                .unwrap_or_else(|| "none".into());
            fields.push(("GameQuitTarget", target));
        }
        // What `currentgame` names is the desktop: there is no game to quit or lose.
        if current != 0
            && game
                .as_ref()
                .is_some_and(|game| current == game.app.id && game.app.desktop)
        {
            fields.push((super::GAME_IS_DESKTOP, "1".into()));
        }
        fields.extend([
            (
                "PowerActionVersion",
                butterpollo_session::power_action::VERSION.to_string(),
            ),
            ("SleepSupported", u8::from(h.power.supported()).to_string()),
            ("SleepAllowed", u8::from(client.allows_sleep()).to_string()),
        ]);
        // Play over the internet: Moonlight keeps ExternalIP as the PC's remote address, and
        // Nightjar fetches `/internet-play/v1` when the version is set. Paired only: the
        // public address is the owner's.
        // A device paired from an invite has it while its time lasts, with the setting off too.
        let internet_play = butterpollo_stream::internet_play::enabled_for(config, client);
        if (internet_play || config.boolean("upnp", false))
            && let Some(external) = butterpollo_stream::internet_play::external_ipv4()
        {
            fields.push(("ExternalIP", external.to_string()));
        }
        fields.push((
            butterpollo_stream::internet_play::SERVERINFO_FIELD,
            if internet_play {
                butterpollo_stream::internet_play::VERSION
            } else {
                0
            }
            .to_string(),
        ));
        fields.push((
            "PrivateNetworksEpoch",
            rubylight_traverse::overlay::online_epoch().to_string(),
        ));
    }
    // DESCRIBE's `packed444Modes` mask, from the startup probe and the probe
    // after a save of codec settings, so a client
    // can leave out a packed mode before /launch instead of after it.
    fields.push((
        "Packed444Modes",
        (h.packed_modes.load(std::sync::atomic::Ordering::Acquire)
            & butterpollo_stream::state::packed_modes_allowed(offered_config))
        .to_string(),
    ));
    if paired && offered_config.link_rate_adaptation() {
        fields.push(("AutoRateCheckVersion", "1".into()));
    }
    fields.extend(butterpollo_stream::extensions::offered(h, offered_config).serverinfo_fields());
    fields.extend(commands.into_iter().map(|name| ("ServerCommand", name)));
    let mut response = xml(200, &fields, None);
    // Nightjar then sends a launch's requests over one connection. Moonlight asks for a close
    // after each answer and gets it.
    if connection.tls
        && let Ok(keep) = butterpollo_stream::tls::keep_alive().parse()
    {
        response.headers_mut().insert("keep-alive", keep);
    }
    response
}

/// Whether virtual displays here have HDR. On a Mac that depends on the chip and on macOS.
fn virtual_display_has_hdr() -> bool {
    #[cfg(target_os = "macos")]
    return butterpollo_win_display::display::virtual_display_hdr();
    #[cfg(not(target_os = "macos"))]
    true
}

#[cfg(test)]
mod return_tests;
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn serverinfo_xml_with_headers(
        h: &Shared,
        headers: &axum::http::HeaderMap,
        client: Option<&Client>,
    ) -> String {
        let connection = Connection {
            local: "127.0.0.1:47984".parse().unwrap(),
            peer: "127.0.0.1:50000".parse().unwrap(),
            certificate: None,
            tls: true,
            second_screen: false,
        };
        let config = h.config_snapshot();
        let response = serverinfo_response(
            h,
            &connection,
            headers,
            &config,
            None,
            client,
            true,
            "00:00:00:00:00:00".into(),
            1000,
            true,
        );
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    pub(crate) async fn serverinfo_xml(h: &Shared, client: Option<&Client>) -> String {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(axum::http::header::HOST, "127.0.0.1:47984".parse().unwrap());
        serverinfo_xml_with_headers(h, &headers, client).await
    }

    #[tokio::test]
    async fn guest_rights_hide_the_stream_menu_commands_on_both_screens() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        f.host.config.write().unwrap().values.insert(
            "server_cmd".into(),
            r#"[{"name":"PC","cmd":"echo test"}]"#.into(),
        );
        assert!(
            serverinfo_xml(&f.host, Some(&client))
                .await
                .contains("<ServerCommand>PC")
        );
        let _guest = f.guest_stream(client.clone().second_screen());
        assert!(
            !serverinfo_xml(&f.host, Some(&client))
                .await
                .contains("<ServerCommand>")
        );
    }

    #[tokio::test]
    async fn virtual_display_default_follows_this_device_without_changing_capability() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let mut client = f.client(u32::MAX);
        let default = serverinfo_xml(&f.host, Some(&client)).await;
        assert!(default.contains("<VirtualDisplayDefault>true</VirtualDisplayDefault>"));
        for (key, value) in [
            ("virtual_display_mode", "disabled"),
            ("output_name_override", "monitor"),
        ] {
            client.extra.insert(key.into(), serde_json::json!(value));
            let physical = serverinfo_xml(&f.host, Some(&client)).await;
            assert!(physical.contains("<VirtualDisplayCapable>true</VirtualDisplayCapable>"));
            assert!(physical.contains("<VirtualDisplayDefault>false</VirtualDisplayDefault>"));
            client.extra.remove(key);
        }
    }

    #[test]
    fn only_https_says_how_long_an_idle_connection_stays_open() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        for (tls, expected) in [(true, Some("timeout=10")), (false, None)] {
            let connection = Connection {
                local: "127.0.0.1:47984".parse().unwrap(),
                peer: "127.0.0.1:50000".parse().unwrap(),
                certificate: None,
                tls,
                second_screen: false,
            };
            let response = serverinfo_response(
                &f.host,
                &connection,
                &axum::http::HeaderMap::new(),
                &f.host.config_snapshot(),
                None,
                None,
                true,
                "00:00:00:00:00:00".into(),
                1000,
                true,
            );
            let header = response.headers().get("keep-alive");
            assert_eq!(header.map(|value| value.to_str().unwrap()), expected);
        }
    }

    #[tokio::test]
    async fn a_passive_status_read_preserves_the_agent_and_returns_the_paired_page() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        let state = GamestreamState::new(f.host.clone());
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(header::USER_AGENT, "device".parse().unwrap());
        let answered =
            super::serverinfo(State(state.clone()), Extension(f.connection(true)), headers).await;
        let passive = super::passive_serverinfo(State(state), Extension(f.connection(true))).await;
        assert_eq!(answered.status(), passive.status());
        assert_eq!(
            axum::body::to_bytes(answered.into_body(), 1 << 20)
                .await
                .unwrap(),
            axum::body::to_bytes(passive.into_body(), 1 << 20)
                .await
                .unwrap()
        );
        assert_eq!(f.host.client_agents.lock().unwrap()[&client.uuid], "device");
    }

    /// Anybody on the network can ask; only a paired device may start a PyroWave check.
    #[tokio::test]
    async fn only_a_paired_device_asks_for_a_pyrowave_check() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        f.client(u32::MAX);
        for (tls, asked) in [(false, false), (true, true)] {
            super::serverinfo(
                State(f.host.clone().into()),
                Extension(f.connection(tls)),
                axum::http::HeaderMap::new(),
            )
            .await;
            assert_eq!(f.host.pyrowave_asked(), asked, "tls={tls}");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn serverinfo_names_the_mac_without_offering_uncapturable_audio_or_input() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        for client in [None, Some(&plain)] {
            let body = serverinfo_xml(&f.host, client).await;
            assert!(
                body.contains("<HostPlatform>macos</HostPlatform>"),
                "{body}"
            );
            // Depends on the chip and on macOS.
            let hdr = butterpollo_win_display::display::virtual_display_hdr();
            let hdr = format!("<VirtualDisplayHDRCapable>{hdr}</VirtualDisplayHDRCapable>");
            assert!(body.contains(&hdr), "{body}");
            for field in [
                rubylight_protocol::audio_ext::CODECS_SERVERINFO_FIELD,
                rubylight_protocol::gamepad_override::GAMEPAD_OVERRIDE_SERVERINFO_FIELD,
                rubylight_protocol::keyboard_layout::SERVERINFO_FIELD,
            ] {
                assert!(!body.contains(&format!("<{field}>")), "{body}");
            }
        }
    }

    /// Without it Nightjar leaves "PC display scaling" out of this Mac's settings and sends no
    /// `rlDisplayScale`, which the Mac's virtual display reads.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_mac_says_that_it_reads_a_devices_display_scale() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        let field = butterpollo_media_policy::display_policy::DISPLAY_SCALE_SERVERINFO_FIELD;
        for client in [None, Some(&plain)] {
            let body = serverinfo_xml(&f.host, client).await;
            assert!(body.contains(&format!("<{field}>1</{field}>")), "{body}");
        }
    }

    /// Issue #614 points 1 to 4 through the real serverinfo and launch parsers on macOS.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_mac_serverinfo_and_launch_handle_scroll_fec_input_repeat_and_ltr_ack() {
        use butterpollo_media_policy::extensions::{
            FecChoice, LaunchFec, SCROLL_POINTS_SERVERINFO_FIELD,
        };
        use rubylight_protocol::{fec_report, input_repeat, session_cipher};

        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        let scroll_tag = format!(
            "<{SCROLL_POINTS_SERVERINFO_FIELD}>{}</{SCROLL_POINTS_SERVERINFO_FIELD}>",
            butterpollo_win_io::input::PIXELS_PER_NOTCH
        );
        for client in [None, Some(&plain)] {
            let body = serverinfo_xml(&f.host, client).await;
            assert!(body.contains(&scroll_tag), "{body}");
            assert!(
                body.contains(&format!(
                    "<{}>1</{}>",
                    fec_report::SERVERINFO_FIELD,
                    fec_report::SERVERINFO_FIELD
                )),
                "{body}"
            );
            assert!(
                body.contains(&format!(
                    "<{}>1</{}>",
                    input_repeat::SERVERINFO_FIELD,
                    input_repeat::SERVERINFO_FIELD
                )),
                "{body}"
            );
            assert!(
                body.contains(&format!(
                    "<{}>1</{}>",
                    session_cipher::LTR_ACK_SERVERINFO_FIELD,
                    session_cipher::LTR_ACK_SERVERINFO_FIELD
                )),
                "{body}"
            );
            for absent in [
                rubylight_protocol::hdr::DYNAMIC_SERVERINFO_FIELD,
                butterpollo_media_policy::display_policy::SECOND_SCREEN_SERVERINFO_FIELD,
                rubylight_protocol::controller_identity::SERVERINFO_FIELD,
                butterpollo_media_policy::extensions::AWAY_WAKE_RELAY_SERVERINFO_FIELD,
                rubylight_protocol::launch_curtain::SERVERINFO_FIELD,
            ] {
                assert!(!body.contains(&format!("<{absent}>")), "{absent}: {body}");
            }
        }

        // Turning off high-resolution scrolling withdraws ScrollPointsPerNotch.
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("high_resolution_scrolling".into(), "false".into());
        let without_scroll = serverinfo_xml(&f.host, Some(&plain)).await;
        assert!(
            !without_scroll.contains(&format!("<{SCROLL_POINTS_SERVERINFO_FIELD}>")),
            "{without_scroll}"
        );

        // Real `/launch` query parsing forwards FEC choice, repeated input, and LTR ACKs.
        let args = Args::from([
            ("rlFecPercentage".into(), "auto".into()),
            ("rlInputRepeat".into(), "1".into()),
            ("rlLtrAck".into(), "1".into()),
        ]);
        let parsed = super::launch::request(&args);
        assert_eq!(parsed.extensions.fec, LaunchFec::Chosen(FecChoice::Auto));
        assert!(parsed.extensions.input_repeat);
        assert!(parsed.extensions.ltr_ack);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test]
    async fn windows_and_linux_serverinfo_extension_xml_is_unchanged_byte_for_byte() {
        use rubylight_protocol::audio_ext;
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        let body = serverinfo_xml(&f.host, Some(&plain)).await;
        let offered = butterpollo_stream::extensions::offered(&f.host, &f.host.config_snapshot());
        // Opus and PCM always; AC3 and E-AC3 where this computer's FFmpeg opens them.
        let codecs = audio_ext::CODEC_OPUS | offered.audio_codecs;
        let dolby = audio_ext::CODEC_AC3 | audio_ext::CODEC_EAC3;
        assert_eq!(codecs & !dolby, 3);
        let expected_extensions: String = offered
            .serverinfo_fields()
            .into_iter()
            .map(|(k, v)| format!("<{k}>{v}</{k}>"))
            .collect();
        // Exact pre-change extension tail in serverinfo_xml for default Windows/Linux fixture.
        let baseline = concat!(
            "<HdrFormats>79</HdrFormats>",
            "<MaxVideoPacket>8192</MaxVideoPacket>",
            "<FecControlVersion>1</FecControlVersion>",
            "<BandwidthProbeVersion>1</BandwidthProbeVersion>",
            "<AudioCodecs>{codecs}</AudioCodecs>",
            "<AudioLayouts>15</AudioLayouts>",
            "<TextInputVersion>3</TextInputVersion>",
            "<KeyboardLayoutVersion>1</KeyboardLayoutVersion>",
            "<PenBarrelRollVersion>1</PenBarrelRollVersion>",
            "<PipelineRatesVersion>1</PipelineRatesVersion>",
            "<DisplayScaleVersion>1</DisplayScaleVersion>",
            "<SecondScreenVersion>1</SecondScreenVersion>",
            "<FrameWarpProtocol>2</FrameWarpProtocol>",
            "<MotionCoverVersion>1</MotionCoverVersion>",
            "<ControllerIdentityVersion>1</ControllerIdentityVersion>",
            "<StreamDvrVersion>1</StreamDvrVersion>",
            "<HdrDynamicControl>1</HdrDynamicControl>",
            "<PartyAudioVersion>1</PartyAudioVersion>",
            "<AudioHiResPcmVersion>1</AudioHiResPcmVersion>",
            "<PairingPakeVersion>1</PairingPakeVersion>",
            "<SessionCiphers>7</SessionCiphers>",
            "<LtrAckVersion>1</LtrAckVersion>",
            "<InputRepeatVersion>1</InputRepeatVersion>",
            "<HdrCalibrationVersion>1</HdrCalibrationVersion>",
            "<GamepadOverrideVersion>1</GamepadOverrideVersion>",
            "<WifiKeepAwakeVersion>1</WifiKeepAwakeVersion>",
            "<AccessNoticeVersion>1</AccessNoticeVersion>",
            "<GuestsChangedVersion>1</GuestsChangedVersion>",
        )
        .replace("{codecs}", &codecs.to_string());
        assert_eq!(expected_extensions.as_bytes(), baseline.as_bytes());
        assert!(
            body.contains(&baseline),
            "serverinfo extension XML drifted:\nexpected: {baseline}\nbody: {body}"
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test]
    async fn serverinfo_always_advertises_audio_passthrough_codecs() {
        let tag = format!(
            "<{}>",
            rubylight_protocol::audio_ext::CODECS_SERVERINFO_FIELD
        );
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        let unpaired_body = serverinfo_xml(&f.host, None).await;
        assert!(
            unpaired_body.contains(&tag),
            "serverinfo must advertise {tag}: {unpaired_body}"
        );
        let plain_body = serverinfo_xml(&f.host, Some(&plain)).await;
        assert!(
            plain_body.contains(&tag),
            "paired serverinfo must advertise {tag}: {plain_body}"
        );
        let platform = format!("<HostPlatform>{}</HostPlatform>", std::env::consts::OS);
        assert!(
            unpaired_body.contains(&platform),
            "unpaired serverinfo must advertise HostPlatform: {unpaired_body}"
        );
        assert!(
            plain_body.contains(&platform),
            "paired serverinfo must advertise HostPlatform: {plain_body}"
        );
        let gamepad_override_tag = format!(
            "<{}>{}</{}>",
            rubylight_protocol::gamepad_override::GAMEPAD_OVERRIDE_SERVERINFO_FIELD,
            rubylight_protocol::gamepad_override::GAMEPAD_OVERRIDE_VERSION,
            rubylight_protocol::gamepad_override::GAMEPAD_OVERRIDE_SERVERINFO_FIELD,
        );
        assert!(
            unpaired_body.contains(&gamepad_override_tag),
            "unpaired serverinfo must advertise {gamepad_override_tag}: {unpaired_body}"
        );
        assert!(
            plain_body.contains(&gamepad_override_tag),
            "paired serverinfo must advertise {gamepad_override_tag}: {plain_body}"
        );
    }

    #[tokio::test]
    async fn only_paired_serverinfo_advertises_the_private_networks_epoch() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        let unpaired = serverinfo_xml(&f.host, None).await;
        assert!(!unpaired.contains("<PrivateNetworksEpoch>"));
        let paired = serverinfo_xml(&f.host, Some(&client)).await;
        assert!(paired.contains("<PrivateNetworksEpoch>"), "{paired}");
    }

    #[tokio::test]
    async fn serverinfo_advertises_exact_pairing_guide_for_unpaired_and_paired_devices() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let plain = f.client(u32::MAX);
        for (label, client) in [("unpaired", None), ("paired", Some(&plain))] {
            let body = serverinfo_xml(&f.host, client).await;
            assert_eq!(
                body.matches("<PairingGuide>1</PairingGuide>").count(),
                1,
                "{label} serverinfo must advertise the exact PairingGuide 1: {body}"
            );
            assert_eq!(
                body.matches("<PairingGuide").count(),
                1,
                "{label} serverinfo must advertise PairingGuide once: {body}"
            );
        }
    }

    #[tokio::test]
    async fn serverinfo_denies_local_trust_when_forwarded_or_foreign_origin_present() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let mut clean = axum::http::HeaderMap::new();
        clean.insert(axum::http::header::HOST, "127.0.0.1:47984".parse().unwrap());
        let direct_body = serverinfo_xml_with_headers(&f.host, &clean, None).await;
        assert!(
            direct_body.contains("<RustHostApplicationActive>0</RustHostApplicationActive>"),
            "direct loopback must show local fields: {direct_body}"
        );

        let mut proxied = clean;
        proxied.insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
        let proxied_body = serverinfo_xml_with_headers(&f.host, &proxied, None).await;
        assert!(
            !proxied_body.contains("<RustHostApplicationActive>0</RustHostApplicationActive>"),
            "forwarded request on loopback must not count as local: {proxied_body}"
        );
    }

    #[tokio::test]
    async fn a_device_with_hevc_turned_off_is_not_offered_it() {
        use std::sync::atomic::Ordering;
        let f = butterpollo_stream::state::test_support::Fixture::new();
        f.host.codecs.store(0x1 | 0x100 | 0x200, Ordering::Release);
        f.host.packed_modes.store(3, Ordering::Release);
        let mut client = f.client(u32::MAX);
        let offered = serverinfo_xml(&f.host, Some(&client)).await;
        assert!(offered.contains("<ServerCodecModeSupport>769</ServerCodecModeSupport>"));
        client.extra.insert(
            "config_overrides".into(),
            serde_json::json!({"hevc_mode": 1}),
        );
        let without = serverinfo_xml(&f.host, Some(&client)).await;
        for field in [
            "<ServerCodecModeSupport>1</ServerCodecModeSupport>",
            "<MaxLumaPixelsHEVC>0</MaxLumaPixelsHEVC>",
            "<Packed444Modes>0</Packed444Modes>",
        ] {
            assert!(without.contains(field), "{field} missing: {without}");
        }
        // Another device keeps the PC's offer.
        let other = serverinfo_xml(&f.host, None).await;
        assert!(other.contains("<ServerCodecModeSupport>769</ServerCodecModeSupport>"));
    }

    #[tokio::test]
    async fn hdr_offers_follow_the_devices_main10_codecs() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let mut client = f.client(u32::MAX);
        // The fixture only has HEVC Main10 for HDR.
        for enabled in [true, false] {
            if !enabled {
                client.extra.insert(
                    "config_overrides".into(),
                    serde_json::json!({"hevc_mode": 1}),
                );
                f.host.paired.write().unwrap().clients[0] = client.clone();
            }
            let info = serverinfo_xml(&f.host, Some(&client)).await;
            // A Mac streams no HDR yet.
            let formats = enabled && !cfg!(target_os = "macos");
            assert_eq!(info.contains("<HdrFormats>"), formats, "{info}");
            let response = applist(State(f.host.clone()), Extension(f.connection(true))).await;
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let list = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(
                list.contains(&format!(
                    "<IsHdrSupported>{}</IsHdrSupported>",
                    u8::from(enabled)
                )),
                "{list}"
            );
        }
        assert_eq!(
            serverinfo_xml(&f.host, None).await.contains("<HdrFormats>"),
            !cfg!(target_os = "macos")
        );
    }

    #[tokio::test]
    async fn serverinfo_fills_host_profile_for_matching_port_and_blanks_portless_host() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let expected = butterpollo_session::migration::profile_id(&f.host.directory);
        assert!(!expected.is_empty());
        let expected_tag = format!("<RustHostProfile>{expected}</RustHostProfile>");

        let mut with_port = axum::http::HeaderMap::new();
        with_port.insert(axum::http::header::HOST, "127.0.0.1:47984".parse().unwrap());
        let with_port_body = serverinfo_xml_with_headers(&f.host, &with_port, None).await;
        assert!(
            with_port_body.contains(&expected_tag),
            "Host with matching port must fill RustHostProfile: {with_port_body}"
        );

        let mut portless = axum::http::HeaderMap::new();
        portless.insert(axum::http::header::HOST, "127.0.0.1".parse().unwrap());
        let portless_body = serverinfo_xml_with_headers(&f.host, &portless, None).await;
        assert!(
            portless_body.contains("<RustHostProfile></RustHostProfile>"),
            "portless Host on non-default port must blank RustHostProfile: {portless_body}"
        );
        assert!(
            !portless_body.contains(&expected_tag),
            "portless Host must not leak profile id: {portless_body}"
        );
    }

    /// Setup asks this before it stops the service.
    #[tokio::test]
    async fn setup_sees_the_game_that_waits_for_its_player_to_return() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        f.host.nucleus.use_pc(std::sync::Arc::new(
            butterpollo_stream::nucleus::fake::Pc::installed(),
        ));
        let apps = vec![butterpollo_session::state::App {
            name: "Portal 2".into(),
            cmd: format!("\"{}\" -novid", butterpollo_stream::nucleus::fake::EXE),
            working_dir: String::new(),
            prep: Vec::new(),
            computed_id: None,
            aliases: Vec::new(),
            extra: Default::default(),
        }];
        *f.host.apps.write().unwrap() = apps.clone();
        let coop = f.host.nucleus.entries(&apps, "").remove(0);
        let seat = f
            .host
            .nucleus
            .admit(butterpollo_stream::nucleus::Admission {
                launch: "grace-launch",
                client: &client,
                game: butterpollo_stream::nucleus::Game::Coop(&coop),
                size: (1920, 1080),
                config: &f.host.config_snapshot(),
                warnings: Default::default(),
                release_parked: &|| Ok(()),
                instances: None,
            })
            .unwrap();
        f.host.nucleus.leave(seat, "grace-launch");
        let open = async || {
            let info = serverinfo_xml(&f.host, None).await;
            assert!(info.contains("<RustHostSessionCount>0</RustHostSessionCount>"));
            info.contains("<RustHostApplicationActive>1</RustHostApplicationActive>")
        };
        assert!(open().await, "a quiet update would close the game");
        f.host.nucleus.end(seat.session);
        assert!(!open().await);
    }

    #[tokio::test]
    async fn serverinfo_reports_workstation_busy_to_local_setup_without_breaking_moonlight() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let idle_local = serverinfo_xml(&f.host, None).await;
        assert!(idle_local.contains("<RustHostApplicationActive>0</RustHostApplicationActive>"));
        assert!(idle_local.contains("<state>SUNSHINE_SERVER_FREE</state>"));

        // While Work setup/session is busy, local setup receives RustHostApplicationActive=1
        // while Moonlight's public state/currentgame stays unaffected.
        f.host.set_work_busy_for_test(true);
        let busy_local = serverinfo_xml(&f.host, None).await;
        assert!(
            busy_local.contains("<RustHostApplicationActive>1</RustHostApplicationActive>"),
            "local serverinfo must report active Work so setup does not stop the service: {busy_local}"
        );
        assert!(busy_local.contains("<state>SUNSHINE_SERVER_FREE</state>"));
        assert!(busy_local.contains("<currentgame>0</currentgame>"));

        // Non-local callers still get blank local maintenance fields.
        let mut forwarded = axum::http::HeaderMap::new();
        forwarded.insert(axum::http::header::HOST, "127.0.0.1:47984".parse().unwrap());
        forwarded.insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
        let remote_body = serverinfo_xml_with_headers(&f.host, &forwarded, None).await;
        assert!(remote_body.contains("<RustHostApplicationActive></RustHostApplicationActive>"));

        f.host.set_work_busy_for_test(false);
        let cleared = serverinfo_xml(&f.host, None).await;
        assert!(cleared.contains("<RustHostApplicationActive>0</RustHostApplicationActive>"));
    }
}
