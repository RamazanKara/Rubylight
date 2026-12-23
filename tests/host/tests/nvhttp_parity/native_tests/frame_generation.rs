//! `GET` and `POST /api/native/v1/session/frame-generation`: who sees it, who may change it, and
//! what a request can say.
use super::*;
use rubylight_native_api::frame_generation::{FrameGenerationState, FrameGenerationStatus};

const PATH: &str = "/session/frame-generation";
const FEATURE: &str = "session.frame_generation";

const GAME: &str = "Elden Ring";

/// A host with one game, and a file where Lossless Scaling would be.
fn installed(perm: u32) -> Setup {
    let directory = Fixture::profile();
    let library = json!({"env": {}, "apps": [{"name": GAME, "uuid": "game"}]});
    std::fs::write(directory.join("apps.json"), library.to_string()).unwrap();
    let program = directory.join("LosslessScaling.exe");
    std::fs::write(&program, "no program").unwrap();
    let s = Setup::on(Fixture::load(directory), perm);
    s.host().config.write().unwrap().values.insert(
        "lossless_scaling_path".into(),
        program.to_string_lossy().into_owned(),
    );
    s
}
fn game(s: &Setup) -> App {
    let apps = s.host().apps.read().unwrap();
    apps.iter().find(|app| app.name == GAME).unwrap().clone()
}
/// The device streams the game; the host knows no process of it.
fn play(s: &Setup) {
    let app = game(s);
    let mut running =
        butterpollo_stream::process::RunningApp::with_environment(&app, Default::default())
            .unwrap();
    running.mark_launching();
    *s.host().current_app.lock().unwrap() = Some(running);
    let mut launch = s.f.launch(s.client.clone(), Role::Stream);
    launch.app_id = app.id();
    let session = Session::new(launch, Default::default());
    let mut sessions = s.host().sessions.lock().unwrap();
    sessions.active.insert(session.launch.id.clone(), session);
}
async fn change(s: &Setup, body: &str) -> Reply {
    send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}{PATH}"),
        Some("application/json"),
        body.as_bytes().to_vec(),
    )
    .await
}
fn status(reply: &Reply) -> FrameGenerationStatus {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
    serde_json::from_slice(&reply.body).unwrap()
}
async fn listed(s: &Setup) -> bool {
    let capabilities: Capabilities =
        serde_json::from_slice(&s.get("/capabilities").await.body).unwrap();
    capabilities.features.iter().any(|f| f == FEATURE)
}

#[tokio::test]
async fn it_is_offered_only_where_lossless_scaling_is_and_to_who_may_look() {
    assert!(!listed(&Setup::new()).await);
    let list_only = installed(LIST);
    assert!(!listed(&list_only).await);
    list_only
        .get(PATH)
        .await
        .assert_error(403, "permission_required");

    let viewer = installed(LIST | VIEW_BIT);
    assert!(listed(&viewer).await);
    assert_eq!(
        status(&viewer.get(PATH).await).state,
        FrameGenerationState::Unavailable
    );
    play(&viewer);
    let seen = status(&viewer.get(PATH).await);
    assert_eq!(seen.state, FrameGenerationState::Off);
    assert!(!seen.can_change && !seen.app.is_empty() && seen.target_fps > 0);
}

#[tokio::test]
async fn switching_takes_launch_and_host_control_and_is_kept_for_the_game() {
    const ON: &str = r#"{"enabled":true,"base_fps":60}"#;
    let viewer = installed(LIST | VIEW_BIT);
    viewer.host_control(true);
    play(&viewer);
    change(&viewer, ON)
        .await
        .assert_error(403, "permission_required");

    let s = installed(ALL);
    play(&s);
    change(&s, ON)
        .await
        .assert_error(403, "host_control_required");
    let saved = || game(&s).extra.get("frame-generation-mode").cloned();
    assert_eq!(saved(), None);

    s.host_control(true);
    let on = status(&change(&s, ON).await);
    assert_eq!(on.state, FrameGenerationState::NextStart);
    assert_eq!((on.enabled, on.base_fps), (true, Some(60)));
    assert!(on.can_change);
    assert_eq!(status(&s.get(PATH).await), on);
    assert_eq!(saved(), Some("lossless-scaling".into()));

    let off = status(&change(&s, r#"{"enabled":false,"base_fps":60}"#).await);
    assert_eq!(off.state, FrameGenerationState::Off);
    assert_eq!((off.enabled, off.base_fps), (false, Some(60)));
}

#[tokio::test]
async fn a_request_names_no_program_and_no_rate_out_of_bounds() {
    let s = installed(ALL);
    s.host_control(true);
    change(&s, r#"{"enabled":true}"#)
        .await
        .assert_error(409, "no_session");
    play(&s);
    for body in [
        "",
        r#"{"base_fps":60}"#,
        r#"{"enabled":true,"path":"C:\\x.exe"}"#,
        r#"{"enabled":true,"profile":"mine"}"#,
        r#"{"enabled":true,"target_fps":500}"#,
        r#"{"enabled":true,"base_fps":"60"}"#,
    ] {
        change(&s, body).await.assert_error(400, "invalid_request");
    }
    for base in [0, 9, 481, 100_000] {
        change(&s, &format!(r#"{{"enabled":true,"base_fps":{base}}}"#))
            .await
            .assert_error(422, "invalid_value");
    }
    assert!(!status(&s.get(PATH).await).enabled);
}
