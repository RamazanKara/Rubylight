//! Invites to play over the internet (`butterpollo_stream::invites`): a link pairs one device as an invited
//! guest, which only ever joins the game being played when the player lets it in, and goes when
//! the invite's time ends.
use super::super::parity_tests::{device_request, finish_pairing};
use super::*;
use super::{guests::until, pairing::saved};
use butterpollo_crypto::crypto;
use butterpollo_gamestream::nvhttp::pairing::do_pair;
use butterpollo_session::{
    invites::{MARKER, invited_guest},
    multiclient::{Permission, Refusal},
    state::{ALL_INPUT, LAUNCH_APPS, LIST_APPS, PAIRING_APPROVE_KEY, VIEW_STREAMS},
};
use butterpollo_stream::multiclient::{Gate, Join};
use rubylight_native_api::guests::{GuestInvites, InviteCreated};
use rubylight_protocol::invite_uri::InviteUri;

/// The link's PIN and secret, as Nightjar derives them.
fn pin_of(link: &str) -> (String, InviteUri) {
    let parsed = InviteUri::parse(link).expect("the host's link parses");
    (
        rubylight_traverse::invite::pairing_pin(&parsed.secret),
        parsed,
    )
}

/// Pairs a new device from `link` as Nightjar would; the device and its pairing's result.
async fn redeem(f: &Fixture, link: &str, name: &str) -> (crypto::Identity, Result<()>) {
    let (pin, _) = pin_of(link);
    let identity = match name {
        "Friend" | "Late" => test_client_identity(),
        "Stranger" | "Forger" => test_other_identity(),
        _ => unused_test_identity(&f.host),
    };
    let peer = "127.0.0.1".parse().unwrap();
    let request = device_request(&identity, name, Some((&pin, "invite")));
    if let Err(error) = do_pair(f.gamestream.clone(), &request, peer).await {
        return (identity, Err(error));
    }
    let result = finish_pairing(f, &identity, name, &pin).await;
    (identity, result)
}

fn console_invite(
    f: &Fixture,
    permission: Option<Permission>,
) -> butterpollo_stream::invites::Created {
    butterpollo_stream::invites::create(&f.host, permission, None, None).unwrap()
}

fn join(
    h: &Shared,
    client: &Client,
    joins_game: bool,
    plain: bool,
) -> tokio::task::JoinHandle<Result<Gate, Refusal>> {
    let host = h.clone();
    let client = client.clone();
    tokio::task::spawn_blocking(move || {
        host.device_guests.gate(
            &host,
            &Join {
                client: &client,
                joins_game,
                plain,
            },
        )
    })
}

#[tokio::test]
async fn a_link_pairs_one_device_as_a_guest_never_with_a_first_devices_rights() {
    // No device paired yet: an ordinary pairing would get everything and Approve new devices.
    let f = Fixture::new();
    let created = console_invite(&f, Some(Permission::Controller));
    let (_, link) = pin_of(&created.link);
    assert_eq!(link.permission, "controller");
    assert_eq!(link.unique_id, f.host.paired.read().unwrap().unique_id);
    assert_eq!(
        link.cert_sha256,
        <[u8; 32]>::from(<sha2::Sha256 as sha2::Digest>::digest(&f.host.identity.der))
    );
    assert_eq!(link.expires, created.expires);

    let (_, result) = redeem(&f, &created.link, "Friend").await;
    result.unwrap();
    let friend = saved(&f, "Friend").unwrap();
    assert_eq!(
        friend.perm,
        LIST_APPS | VIEW_STREAMS | Permission::Controller.input_mask()
    );
    assert_eq!(friend.perm & LAUNCH_APPS, 0);
    assert!(!friend.extra.contains_key(PAIRING_APPROVE_KEY));
    let guest = invited_guest(&friend).unwrap();
    assert_eq!(guest.permission, Permission::Controller);
    assert_eq!(guest.until, created.expires);
    assert!(butterpollo_stream::invites::invited_live(&friend));

    // The link is spent: a second device pairs nothing.
    let (_, again) = redeem(&f, &created.link, "Stranger").await;
    assert!(again.is_err());
    assert!(saved(&f, "Stranger").is_none());
    let view: GuestInvites =
        serde_json::from_value(butterpollo_stream::invites::view(&f.host)).unwrap();
    assert!(view.links.is_empty());
    assert_eq!(view.friends.len(), 1);
    assert_eq!(view.friends[0].name, "Friend");
}

#[tokio::test]
async fn a_wrong_or_taken_back_link_pairs_nothing() {
    let f = Fixture::new();
    f.client(ALL);
    let created = console_invite(&f, None);
    assert!(butterpollo_stream::invites::revoke(&f.host, created.id));
    assert!(!butterpollo_stream::invites::revoke(&f.host, created.id));
    let (_, result) = redeem(&f, &created.link, "Late").await;
    assert!(result.is_err());
    assert!(saved(&f, "Late").is_none());

    // Another secret: the PIN answers no invite.
    let live = console_invite(&f, None);
    let (_, mut parsed) = pin_of(&live.link);
    parsed.secret[0] ^= 1;
    let (_, result) = redeem(&f, &parsed.to_uri(), "Forger").await;
    assert!(result.is_err());
    assert!(saved(&f, "Forger").is_none());
}

#[tokio::test]
async fn only_a_device_that_may_approve_new_devices_invites_and_never_beyond_its_own_input() {
    let s = Setup::new();
    let reply = send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}/session/guests/invites"),
        Some("application/json"),
        "{}",
    )
    .await;
    reply.assert_error(403, "permission_required");

    // Approve new devices, with controllers but no keyboard or mouse of its own.
    {
        let mut paired = s.host().paired.write().unwrap();
        let me = &mut paired.clients[0];
        me.extra.insert(PAIRING_APPROVE_KEY.into(), true.into());
        me.perm = LIST_APPS | VIEW_STREAMS | LAUNCH_APPS | Permission::Controller.input_mask();
    }
    let reply = send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}/session/guests/invites"),
        Some("application/json"),
        serde_json::json!({"permission": "controller-keyboard-mouse", "seconds": 3600}).to_string(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let created: InviteCreated = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(created.permission, "controller");
    assert!(created.link.starts_with("rubylight://invite#"));

    let caps: Capabilities = serde_json::from_slice(&s.get("/capabilities").await.body).unwrap();
    assert!(caps.features.iter().any(|f| f == "session.guest-invites"));
    let reply = s.get("/session/guests/invites").await;
    let view: GuestInvites = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(view.links.len(), 1);
    assert_eq!(view.links[0].id, created.id);

    let reply = send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}/session/guests/invites/revoke"),
        Some("application/json"),
        serde_json::json!({"id": created.id}).to_string(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let view: GuestInvites = serde_json::from_slice(&reply.body).unwrap();
    assert!(view.links.is_empty());
    let reply = send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}/session/guests/invites"),
        Some("application/json"),
        serde_json::json!({"seconds": 10}).to_string(),
    )
    .await;
    reply.assert_error(422, "invalid_value");
}

#[tokio::test]
async fn an_invited_device_only_joins_the_game_being_played_and_the_player_lets_it_in() {
    let s = Setup::new();
    // Without Host control, the quiet flag must reveal nothing about open invitations.
    let other = s.get("/session/guests").await.json();
    assert_eq!(other["manage"], false);
    assert_eq!(other["quiet"], false);
    s.host_control(true);
    let manager = s.get("/session/guests").await.json();
    assert_eq!(manager["manage"], true);
    assert_eq!(manager["quiet"], true);
    // `guest_join` stays off: an invited device asks anyway.
    let created = console_invite(&s.f, Some(Permission::ControllerKeyboardMouse));
    assert_eq!(s.get("/session/guests").await.json()["quiet"], false);
    s.host_control(false);
    assert_eq!(s.get("/session/guests").await.json()["quiet"], false);
    let (_, result) = redeem(&s.f, &created.link, "Friend").await;
    result.unwrap();
    let friend = saved(&s.f, "Friend").unwrap();

    // Nothing is played yet.
    assert_eq!(
        join(s.host(), &friend, true, true).await.unwrap(),
        Err(Refusal::InvitedJoinsOnly)
    );
    let _owner = s.streaming();
    // A paired invited device can still ask after spending the link.
    assert_eq!(s.get("/session/guests").await.json()["quiet"], false);
    // Another app, or a stream of another kind.
    assert_eq!(
        join(s.host(), &friend, false, true).await.unwrap(),
        Err(Refusal::InvitedJoinsOnly)
    );
    assert_eq!(
        join(s.host(), &friend, true, false).await.unwrap(),
        Err(Refusal::InvitedJoinsOnly)
    );
    let waiting = join(s.host(), &friend, true, true);
    until("the request", || {
        !s.host().device_guests.view(s.host()).waiting.is_empty()
    })
    .await;
    // The console offers what the invite promises, and Nightjar's Let in, which names no
    // permission, gives it: not the default for guests, a controller.
    let view = s.host().device_guests.view(s.host());
    assert_eq!(
        view.waiting[0].permission,
        Permission::ControllerKeyboardMouse
    );
    let request = view.waiting[0].id;
    let reply = send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}/session/guests/approve"),
        Some("application/json"),
        format!(r#"{{"id":{request}}}"#),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(
        waiting.await.unwrap().unwrap(),
        Gate::Guest {
            id: request,
            permission: Permission::ControllerKeyboardMouse
        }
    );

    // Its time ended and the sweep has not run yet: it joins nothing.
    let mut ended = friend.clone();
    ended.extra.insert(
        MARKER.into(),
        serde_json::json!({"until": 1, "permission": "controller"}),
    );
    assert_eq!(
        join(s.host(), &ended, true, true).await.unwrap(),
        Err(Refusal::Revoked)
    );
    assert!(!butterpollo_stream::invites::invited_live(&ended));
}

#[tokio::test]
async fn an_older_nightjar_opens_an_invite_from_outside_and_no_other_pin_does() {
    let f = Fixture::new();
    f.client(ALL);
    let created = console_invite(&f, None);
    let (pin, _) = pin_of(&created.link);
    let outside = "203.0.113.7".parse().unwrap();
    let ask = |pin: &str| {
        let request = device_request(&test_client_identity(), "Friend", Some((pin, "invite")));
        let host = f.gamestream.clone();
        async move { do_pair(host, &request, outside).await }
    };
    let refused = ask("1234").await.unwrap_err().to_string();
    assert!(refused.contains("only on its own network"), "{refused}");
    let answer = ask(&pin).await.unwrap();
    assert!(answer.iter().any(|(k, _)| k == "plaincert"), "{answer:?}");
    // Without an invite the PC still pairs new devices on its own network only.
    let plain = device_request(&test_other_identity(), "Stranger", None);
    let refused = do_pair(f.gamestream.clone(), &plain, outside)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("only on its own network"));
    assert!(butterpollo_stream::invites::revoke(&f.host, created.id));
    assert!(ask(&pin).await.is_err(), "a link that was taken back");
}

#[tokio::test]
async fn an_invited_device_that_pairs_with_a_pin_later_stays() {
    let f = Fixture::new();
    f.client(ALL);
    let created = console_invite(&f, None);
    let (identity, result) = redeem(&f, &created.link, "Friend").await;
    result.unwrap();
    let invited = saved(&f, "Friend").unwrap();
    // Another invite is no pairing the owner approved: the device stays a guest.
    let again = console_invite(&f, Some(Permission::ControllerKeyboardMouse));
    redeem(&f, &again.link, "Friend").await.1.unwrap();
    assert!(invited_guest(&saved(&f, "Friend").unwrap()).is_some());

    let paired = Client {
        name: "Friend".into(),
        cert: identity.certificate.clone(),
        uuid: "another".into(),
        perm: LIST_APPS | VIEW_STREAMS | LAUNCH_APPS,
        enabled: true,
        extra: Default::default(),
    };
    f.host
        .paired
        .write()
        .unwrap()
        .add(&f.host.paired_path, paired.clone())
        .unwrap();
    let now = saved(&f, "Friend").unwrap();
    assert!(invited_guest(&now).is_none());
    assert_eq!((now.uuid, now.perm), (invited.uuid, paired.perm));
    butterpollo_stream::invites::sweep(&f.host);
    assert!(saved(&f, "Friend").is_some());
}

#[tokio::test]
async fn an_invited_device_joins_immediately_when_guest_join_is_allow() {
    let s = Setup::new();
    s.host()
        .config
        .write()
        .unwrap()
        .values
        .insert("guest_join".into(), "allow".into());
    let created = console_invite(&s.f, Some(Permission::Controller));
    let (_, result) = redeem(&s.f, &created.link, "Friend").await;
    result.unwrap();
    let friend = saved(&s.f, "Friend").unwrap();

    // Still refuses when no game runs.
    assert_eq!(
        join(s.host(), &friend, true, true).await.unwrap(),
        Err(Refusal::InvitedJoinsOnly)
    );
    let _owner = s.streaming();
    // With `guest_join = allow`, the invited device joins at once with its invite's permission.
    assert_eq!(
        join(s.host(), &friend, true, true).await.unwrap().unwrap(),
        Gate::Guest {
            id: 1,
            permission: Permission::Controller,
        }
    );
}

#[tokio::test]
async fn an_invited_device_gets_its_internet_details_until_its_time_ends_and_then_goes() {
    let f = Fixture::new();
    f.client(ALL);
    let created = console_invite(&f, None);
    let (identity, result) = redeem(&f, &created.link, "Friend").await;
    result.unwrap();
    // Play over the internet is off, yet the invited device gets its secret.
    let described =
        butterpollo_stream::internet_play::describe(&f.host, &identity.certificate).unwrap();
    assert_eq!(described["enabled"], true);
    assert_eq!(described["secret"].as_str().map(str::len), Some(64));
    let owner_cert = f.host.identity.certificate.clone();
    let owners = butterpollo_stream::internet_play::describe(&f.host, &owner_cert).unwrap();
    assert_eq!(owners["enabled"], false);
    assert!(owners.get("secret").is_none());
    assert!(butterpollo_stream::invites::need_rendezvous(&f.host));
    let friends = Connection {
        certificate: Some(identity.der.clone()),
        ..f.connection(true)
    };
    let moonlight = |path: &'static str| send(&f, true, &friends, "GET", path, None, vec![]);
    let pair_status = async || {
        let info = moonlight("/serverinfo").await.text();
        assert!(info.contains("<PairStatus>"), "{info}");
        info.contains("<PairStatus>1</PairStatus>")
    };
    assert_eq!(
        api(&f, &friends, "GET", "/session").await.status,
        StatusCode::OK
    );
    let listed = moonlight("/applist").await.text();
    assert!(listed.contains("status_code=\"200\""), "{listed}");
    assert!(pair_status().await);

    // Its time ends: nothing answers it any more, and the sweep removes it.
    {
        let mut paired = f.host.paired.write().unwrap();
        let friend = paired
            .clients
            .iter_mut()
            .find(|c| c.name == "Friend")
            .unwrap();
        friend.extra.insert(
            MARKER.into(),
            serde_json::json!({"until": 1, "permission": "view"}),
        );
    }
    for path in ["/session", "/library", "/capabilities"] {
        let refused = api(&f, &friends, "GET", path).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(refused.json()["error"]["code"], "not_paired", "{path}");
    }
    for path in ["/applist", "/appasset?appid=1"] {
        let refused = moonlight(path).await.text();
        assert!(refused.contains("status_code=\"401\""), "{path}: {refused}");
    }
    assert!(!pair_status().await);
    butterpollo_stream::invites::sweep(&f.host);
    assert!(saved(&f, "Friend").is_none());
    let saved = butterpollo_session::state::PairedState::load(&f.host.paired_path).unwrap();
    assert!(saved.clients.iter().all(|c| c.name != "Friend"));
}

/// What Nightjar 8.0.1 reads of a PC: the game in `/serverinfo`, the ids in `/applist`, and the
/// ids in `/library` with what runs. Its Home reads the library again only when the first changes.
async fn read_as_8_0_1(f: &Fixture, device: &Connection) -> (u32, Vec<u32>, Vec<(u32, bool)>) {
    let ask = |path: &'static str| send(f, true, device, "GET", path, None, vec![]);
    let ids = |text: &str, tag: &str| -> Vec<u32> {
        text.split(&format!("<{tag}>"))
            .skip(1)
            .map(|rest| rest.split('<').next().unwrap().parse().unwrap())
            .collect()
    };
    let info = ask("/serverinfo?uniqueid=0123456789ABCDEF").await.text();
    let list = ask("/applist?uniqueid=0123456789ABCDEF").await.text();
    assert!(list.contains("status_code=\"200\""), "{list}");
    let library: Library =
        serde_json::from_slice(&api(f, device, "GET", "/library").await.body).unwrap();
    let games = library.games.iter().map(|game| (game.app_id, game.running));
    (
        ids(&info, "currentgame")[0],
        ids(&list, "ID"),
        games.collect(),
    )
}

/// Whether the PC sends `device` a cover for app `id`, by either of its ways.
async fn covers(f: &Fixture, device: &Connection, id: u32) -> (bool, bool) {
    let path = format!("/appasset?appid={id}&AssetType=2&AssetIdx=0");
    let classic = send(f, true, device, "GET", &path, None, vec![]).await;
    let hub = api(f, device, "GET", &format!("/hub/covers/{id}")).await;
    (
        classic.status == StatusCode::OK,
        hub.status == StatusCode::OK,
    )
}

#[tokio::test]
async fn an_invited_device_sees_only_the_game_being_played_and_joins_it_as_8_0_1_asks() {
    let s = Setup::new();
    let cover = s.host().directory.join("cover.png");
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x03\x08\x06\0\0\0\0\0\0\0";
    std::fs::write(&cover, png).unwrap();
    let app = |name: &str| -> App {
        let image = cover.to_string_lossy();
        serde_json::from_value(json!({"name": name, "image-path": image})).unwrap()
    };
    *s.host().apps.write().unwrap() = vec![app("Desktop"), app("Dota 2"), app("Portal 2")];
    let ids: Vec<u32> = s.host().apps.read().unwrap().iter().map(App::id).collect();
    let (desktop, dota, portal) = (ids[0], ids[1], ids[2]);
    let created = console_invite(&s.f, None);
    let (identity, result) = redeem(&s.f, &created.link, "Friend").await;
    result.unwrap();
    let friend = Connection {
        certificate: Some(identity.der.clone()),
        ..s.f.connection(true)
    };
    let play = |index: usize| {
        let app = s.host().apps.read().unwrap()[index].clone();
        let mut running =
            butterpollo_stream::process::RunningApp::with_environment(&app, Default::default())
                .unwrap();
        running.owner = s.client.uuid.clone();
        *s.host().current_app.lock().unwrap() = Some(running);
    };

    // Nothing is played.
    assert_eq!(read_as_8_0_1(&s.f, &friend).await, (0, vec![], vec![]));
    assert_eq!(covers(&s.f, &friend, dota).await, (false, false));

    // The desktop only while that is what runs, then each game, always under its usual id.
    let _owner = s.streaming();
    for (index, id) in [(0, desktop), (1, dota), (2, portal)] {
        play(index);
        assert_eq!(
            read_as_8_0_1(&s.f, &friend).await,
            (id, vec![id], vec![(id, true)])
        );
    }
    assert_eq!(covers(&s.f, &friend, portal).await, (true, true));
    assert_eq!(covers(&s.f, &friend, dota).await, (false, false));
    let hub = api(&s.f, &friend, "GET", "/hub/snapshot").await;
    let hub: rubylight_native_api::hub::HubSnapshot = serde_json::from_slice(&hub.body).unwrap();
    let shown: Vec<u32> = hub.covers.iter().map(|cover| cover.app_id).collect();
    assert_eq!(shown, [portal]);

    // The player's own device goes on seeing everything.
    let (playing, _, library) = read_as_8_0_1(&s.f, &s.connection).await;
    assert_eq!(playing, portal);
    assert_eq!(library, [(desktop, false), (dota, false), (portal, true)]);
    assert_eq!(covers(&s.f, &s.connection, dota).await, (true, true));

    // 8.0.1 resumes the game `/serverinfo` names, and launches it when it read that before the
    // game started. Both get past the player's answer; these requests only lack the stream key.
    s.host()
        .config
        .write()
        .unwrap()
        .values
        .insert("guest_join".into(), "allow".into());
    for (verb, id, answer) in [
        ("resume", portal, "missing stream key"),
        ("launch", portal, "missing stream key"),
        (
            "launch",
            dota,
            butterpollo_session::multiclient::INVITED_JOINS_ONLY,
        ),
    ] {
        let path = format!("/{verb}?uniqueid=0123456789ABCDEF&appid={id}");
        let reply = send(&s.f, true, &friend, "GET", &path, None, vec![]).await;
        assert!(reply.text().contains(answer), "{path}: {}", reply.text());
    }

    // A new name gives the app another id while its game runs.
    let mut renamed = app("Portal 2 (co-op)");
    renamed.aliases = vec![portal];
    let id = renamed.id();
    assert_ne!(id, portal);
    s.host().apps.write().unwrap()[2] = renamed;
    assert_eq!(
        read_as_8_0_1(&s.f, &friend).await,
        (id, vec![id], vec![(id, true)])
    );

    // A game in the background is nobody's to join, and after the last one the list is empty.
    s.host()
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .background = true;
    assert_eq!(read_as_8_0_1(&s.f, &friend).await, (0, vec![], vec![]));
    *s.host().current_app.lock().unwrap() = None;
    assert_eq!(read_as_8_0_1(&s.f, &friend).await, (0, vec![], vec![]));
}

#[tokio::test]
async fn a_device_paired_on_its_own_keeps_its_rights_when_it_opens_an_invite() {
    let f = Fixture::new();
    let created = console_invite(&f, Some(Permission::View));
    let (pin, _) = pin_of(&created.link);
    // The device pairs from the link while it already is a device of this PC with everything.
    let identity = test_client_identity();
    f.host
        .paired
        .write()
        .unwrap()
        .add(
            &f.host.paired_path,
            Client {
                name: "Own".into(),
                cert: identity.certificate.clone(),
                uuid: "own".into(),
                perm: ALL | ALL_INPUT,
                enabled: true,
                extra: Default::default(),
            },
        )
        .unwrap();
    let peer = "127.0.0.1".parse().unwrap();
    do_pair(
        f.gamestream.clone(),
        &device_request(&identity, "Own", Some((&pin, "invite"))),
        peer,
    )
    .await
    .unwrap();
    let refused = finish_pairing(&f, &identity, "Own", &pin)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("already paired"), "{refused}");
    let own = saved(&f, "Own").unwrap();
    assert_eq!(own.perm, ALL | ALL_INPUT);
    assert!(invited_guest(&own).is_none());
}
