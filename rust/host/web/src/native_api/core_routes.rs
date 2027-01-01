//! Native API core routes: library listing, live session state/actions, couch menu, and USB/IP tunnel upgrade.
use super::{
    Action, Failure, Reply, caller, expect_empty_body, json, json_unless_known, read_body, require,
    require_view_or_launch,
};
use axum::{
    Extension,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use butterpollo_session::{
    invites::invited_guest,
    native::{self, LAUNCH, LIST, VIEW},
    remote,
    state::{App, Client},
};
use butterpollo_stream::{
    couch_menu as stream_couch_menu, game_updates, invites, library, mic, nucleus, state::Shared,
    tls::Connection, usb_forward,
};
use rubylight_native_api as native_api;
use rubylight_native_api::error::ErrorCode;
use std::{path::Path, sync::PoisonError, time::UNIX_EPOCH};

/// Clients read the library every half minute, and it seldom changed: see [`json_unless_known`].
pub(super) async fn library(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    headers: HeaderMap,
) -> Reply {
    let client = caller(&h, &c)?;
    require(&client, LIST, "List apps")?;
    tokio::task::spawn_blocking(move || json_unless_known(&headers, &library_of(&h, &client)))
        .await
        .map_err(|error| Failure::internal("read the library", error).into())
}

fn library_of(h: &Shared, client: &Client) -> native_api::library::Library {
    h.reload_apps();
    let mut apps = h
        .apps
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    // The co-op entries follow the user's apps, as in `/applist`.
    let config = h.config_snapshot();
    let configured = nucleus::configured(&config);
    let coop = h.nucleus.entries(&apps, &configured);
    apps.extend(coop.into_iter().map(|coop| coop.entry));
    let current = h
        .current_app
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|app| app.id);
    // As this list has it: a new name or cover gives an app another id while its game runs.
    let current = current.map(|id| h.app_id_now(id));
    let scan = library::installed(h);
    if let Some(scan) = &scan {
        library::tell_collections_cut(&apps, scan);
    }
    let visible = invites::visible_apps(h, client);
    let join_only = invited_guest(client).is_some();
    // As in the Moonlight list, a title of a session control is no game.
    apps.retain(|app| visible(app.id()) && (join_only || !remote::reserved_title(&app.name)));
    // The same directory `/appasset` serves covers and hero art from.
    let assets = h.assets.parent().unwrap_or(&h.assets);
    let mut library = native::library_with_artwork(
        &apps,
        scan.as_ref(),
        current,
        |app| cover_fingerprint(app, assets),
        |app| hero_fingerprint(app, assets),
    );
    game_updates::add(h, &mut library);
    library
}

fn file_fingerprint(path: &Path) -> String {
    let (size, modified) = std::fs::metadata(path).map_or((0, 0), |meta| {
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |elapsed| elapsed.as_nanos());
        (meta.len(), modified)
    });
    format!("{}|{size}|{modified}", path.display())
}

/// What identifies a cover image file: its path, size and modification time.
/// `None` when the app has none of its own and `/appasset` would send a picture
/// Rubylight brings.
fn cover_fingerprint(app: &App, assets: &Path) -> Option<String> {
    let path = butterpollo_session::catalog::own_artwork(app, assets)?;
    Some(file_fingerprint(&path))
}

/// What identifies a wide hero image file, or `None` when the app has none.
fn hero_fingerprint(app: &App, assets: &Path) -> Option<String> {
    let path = butterpollo_session::catalog::hero_artwork(app, assets)?;
    Some(file_fingerprint(&path))
}

pub(super) async fn session(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    let snapshot = h.session_snapshot();
    let mut view = native::session_view(&snapshot, &client);
    view.microphone_busy = mic::busy_for(&h, &client.uuid);
    view.moved_to = native::moved_view(h.moved_note(&client.uuid), &client);
    view.owns_game = h.owns_game(&client.uuid);
    view.press_failed = h.press_failed(&client.uuid);
    Ok(json(StatusCode::OK, &view))
}

/// Continue here: the other devices' plain streams of the running game end, the game stays and
/// the caller starts its own stream of it with the normal resume.
pub(super) async fn continue_here(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    caller(&h, &c)?;
    expect_empty_body(request).await?;
    tokio::task::spawn_blocking(move || {
        // Continue here explicitly changes roles, subject to the pairing's
        // permissions and the game's own handover checks.
        let client = super::paired_caller(&h, &c)?;
        require(&client, VIEW, "View streams")?;
        require(&client, LAUNCH, "Launch apps")?;
        h.continue_here(&client)?;
        Ok(json(
            StatusCode::OK,
            &native::session_view(&h.session_snapshot(), &client),
        ))
    })
    .await
    .map_err(|error| Failure::internal("continue the game here", error))?
}

pub(super) async fn disconnect(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    act(h, c, request, Action::Disconnect).await
}

pub(super) async fn end(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    act(h, c, request, Action::End).await
}

pub(super) async fn close_game(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    act(h, c, request, Action::CloseGame).await
}

// The original routes ignore extra fields. Dedicated paths prevent an
// older host from acting without checking the game the player confirmed.
enum GameAction {
    Restore,
    Quit,
}

pub(super) async fn restore_pc(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    act_on_game(h, c, request, GameAction::Restore).await
}

pub(super) async fn quit_game(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    act_on_game(h, c, request, GameAction::Quit).await
}

async fn act_on_game(h: Shared, c: Connection, request: Request, action: GameAction) -> Reply {
    use butterpollo_stream::session_actions::{close_named_game, restore_pc_for};

    caller(&h, &c)?;
    let body = read_body(request).await?;
    let target: native_api::session::GameTarget = serde_json::from_slice(&body)
        .map_err(|_| Failure::new(ErrorCode::InvalidRequest, "A game target is required."))?;
    if !target.is_valid() || target.separate && matches!(action, GameAction::Restore) {
        return Err(Failure::new(ErrorCode::InvalidRequest, "Invalid game target.").into());
    }
    tokio::task::spawn_blocking(move || {
        let client = caller(&h, &c)?;
        match action {
            GameAction::Restore => restore_pc_for(&h, &client, &target)?,
            GameAction::Quit => close_named_game(&h, &client, &target)?,
        }
        Ok(after_action(&h, &c, client))
    })
    .await
    .map_err(|error| Failure::internal("run the game action", error))?
}

async fn act(h: Shared, c: Connection, request: Request, action: Action) -> Reply {
    let target = butterpollo_stream::quit::QuitTarget::capture(&h);
    caller(&h, &c)?;
    expect_empty_body(request).await?;
    // End session and Close game wait up to five seconds for the streams.
    tokio::task::spawn_blocking(move || run(&h, &c, action, target))
        .await
        .map_err(|error| Failure::internal("run the action", error))?
}

/// Check the device, then run the action and answer with the new session.
/// The permission checks use the device as the console has it now, right
/// before the action runs.
fn run(
    h: &Shared,
    connection: &Connection,
    action: Action,
    target: Option<butterpollo_stream::quit::QuitTarget>,
) -> Reply {
    let client = caller(h, connection)?;
    butterpollo_stream::session_actions::session_action_at(h, &client, action, target)?;
    Ok(after_action(h, connection, client))
}

fn after_action(h: &Shared, connection: &Connection, client: Client) -> axum::response::Response {
    let client = caller(h, connection).unwrap_or(client);
    json(
        StatusCode::OK,
        &native::session_view(&h.session_snapshot(), &client),
    )
}

/// Opens or closes the couch menu in the caller's stream
/// (`docs/couch-menu-design.md` section 7.1). Idempotent.
pub(super) async fn couch_menu(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    require_view_or_launch(&caller(&h, &c)?)?;
    let body = read_body(request).await?;
    let request: native_api::session::CouchMenuRequest =
        serde_json::from_slice(&body).map_err(|error| {
            Failure::new(
                ErrorCode::InvalidRequest,
                format!("The body is not a valid couch menu request: {error}."),
            )
        })?;
    let open = tokio::task::spawn_blocking(move || {
        // Recheck live pairing and permissions right before acting.
        let client = caller(&h, &c)?;
        require_view_or_launch(&client)?;
        stream_couch_menu::request(&h, &client, request.open)
    })
    .await
    .map_err(|error| Failure::internal("open the couch menu", error))??;
    Ok(json(
        StatusCode::OK,
        &native_api::session::CouchMenu { open },
    ))
}

/// Upgrades to the USB/IP pipe of the device a `TunnelReady` token names, and relays it to the
/// driver until it detaches.
pub(super) async fn usb_tunnel(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    mut request: Request,
) -> Reply {
    use native_api::usb::{TOKEN_HEADER, UPGRADE};
    let client = caller(&h, &c)?;
    let enabled = h
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .usb_forwarding();
    if !enabled {
        return Err(Failure::new(
            ErrorCode::UsbDisabled,
            "USB forwarding is off on this host.",
        )
        .for_setting("usb_forwarding")
        .into());
    }
    if !client.allows_usb() {
        return Err(Failure::new(
            ErrorCode::UsbDisabled,
            "Turn on USB devices for this device in the Rubylight console.",
        )
        .into());
    }
    let headers = request.headers();
    let upgrades = headers
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(UPGRADE.as_bytes()));
    let token = headers
        .get(TOKEN_HEADER)
        .and_then(|value| usb_token(value.to_str().ok()?));
    let (true, Some(token)) = (upgrades, token) else {
        return Err(Failure::new(
            ErrorCode::InvalidRequest,
            format!("Open the tunnel with Upgrade: {UPGRADE} and the token in {TOKEN_HEADER}."),
        )
        .into());
    };
    let opened = h
        .usb
        .claim(&token, &client.cert, std::time::Instant::now())
        .map_err(|refused| match refused {
            usb_forward::Refused::Unknown => Failure::new(
                ErrorCode::NotFound,
                "This USB tunnel token is unknown or expired. Ask for the device again.",
            ),
            // Not usb_limit: the limit was checked when the device asked.
            usb_forward::Refused::Used => Failure::new(
                ErrorCode::NotFound,
                "This USB tunnel token was already used.",
            ),
        })?;
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        match upgrade.await {
            Ok(tunnel) => {
                h.usb
                    .serve(opened, hyper_util::rt::TokioIo::new(tunnel), |device| {
                        butterpollo_stream::usb_notice::attached(&h, &client, device);
                    })
                    .await
            }
            Err(error) => h.usb.abandon(opened, error),
        }
    });
    Ok((
        StatusCode::SWITCHING_PROTOCOLS,
        [(header::CONNECTION, "upgrade"), (header::UPGRADE, UPGRADE)],
    )
        .into_response())
}

/// A tunnel token: 32 hex digits.
fn usb_token(hex: &str) -> Option<[u8; native_api::usb::TOKEN_BYTES]> {
    let mut token = [0; native_api::usb::TOKEN_BYTES];
    if hex.len() != token.len() * 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (byte, pair) in token.iter_mut().zip(hex.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(token)
}

#[cfg(test)]
mod library_tests {
    use super::*;
    use butterpollo_stream::{process::RunningApp, state::test_support::Fixture};

    #[test]
    fn reserved_titles_and_control_ids_are_no_games() {
        use butterpollo_session::invites::{InvitedGuest, MARKER, Permission};
        let f = Fixture::new();
        library::seed(&f.host, native::Scan::default());
        let mut client = f.client(u32::MAX);
        let apps: Vec<App> = serde_json::from_value(serde_json::json!([
            {"name":" TeRMiNaTE ","synced-by":"steam"},
            {"name":"Old control","uuid":"9a1c5a25-58fe-40e0-b9aa-7d3f00000005","synced-by":"steam"},
            {"name":"Old resume","id":remote::tiles()[0].0,"synced-by":"steam"},
            {"name":"Second","synced-by":"steam"},
            {"name":"Third","synced-by":"steam"}
        ]))
        .unwrap();
        let running = RunningApp::with_environment(&apps[0], Default::default()).unwrap();
        let reserved = apps[0].name.clone();
        *f.host.apps.write().unwrap() = apps;
        // A limit an earlier version saved for the device hides nothing.
        client.extra.insert(
            "config_overrides".into(),
            serde_json::json!({"library_limit_total": 1}),
        );
        let list = library_of(&f.host, &client);
        let titles: Vec<_> = list.games.iter().map(|game| game.title.as_str()).collect();
        assert_eq!(titles, ["Second", "Third"]);

        // An invited device only gets the actual running game, under its usual name.
        client.extra.insert(
            MARKER.into(),
            InvitedGuest {
                until: u64::MAX,
                permission: Permission::View,
            }
            .marker(),
        );
        assert!(library_of(&f.host, &client).games.is_empty());
        *f.host.current_app.lock().unwrap() = Some(running);
        let list = library_of(&f.host, &client);
        assert_eq!(list.games.len(), 1);
        assert_eq!(list.games[0].title, reserved);
        assert!(list.games[0].running);
    }

    #[test]
    fn a_running_game_is_marked_after_its_app_got_a_new_id() {
        let f = Fixture::new();
        library::seed(&f.host, native::Scan::default());
        let mut app = App::desktop();
        app.name = "Game".into();
        let running = RunningApp::with_environment(&app, Default::default()).unwrap();
        let old = running.id;
        *f.host.current_app.lock().unwrap() = Some(running);
        app.computed_id = Some(old + 1);
        app.aliases = vec![old];
        let mut other = App::desktop();
        other.name = "Another game".into();
        *f.host.apps.write().unwrap() = vec![other, app];
        let marked: Vec<u32> = library_of(&f.host, &f.client(u32::MAX))
            .games
            .iter()
            .filter(|game| game.running)
            .map(|game| game.app_id)
            .collect();
        assert_eq!(marked, [old + 1]);
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn an_app_without_a_cover_of_its_own_has_no_fingerprint() {
        let assets = std::env::temp_dir().join(format!("rubylight-cover-{}", std::process::id()));
        std::fs::create_dir_all(&assets).unwrap();
        let png = b"\x89PNG\r\n\x1a\n0000";
        std::fs::write(assets.join("box.png"), png).unwrap();
        std::fs::write(assets.join("desktop.png"), png).unwrap();
        std::fs::write(assets.join("dota.png"), b"\x89PNG\r\n\x1a\n1111").unwrap();
        let app = |image: &str| -> App {
            serde_json::from_value(serde_json::json!({"name": "Dota 2", "image-path": image}))
                .unwrap()
        };
        let own = cover_fingerprint(&app("dota.png"), &assets);
        // None, a missing file and a file that isn't an image all end at the placeholder. The
        // picture Desktop starts with is Rubylight's own.
        let none = ["", "gone.png", "notes.txt", "desktop.png"]
            .map(|image| cover_fingerprint(&app(image), &assets));
        let _ = std::fs::remove_dir_all(&assets);
        assert!(own.unwrap().contains("dota.png"));
        assert_eq!(none, [None, None, None, None]);
    }
}
