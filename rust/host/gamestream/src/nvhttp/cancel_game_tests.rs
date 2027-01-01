//! `/cancel-game` through the router.
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use butterpollo_stream::state::test_support::Fixture;
use tower::ServiceExt;

#[tokio::test]
async fn cancel_game_ends_only_the_game_it_names() {
    use butterpollo_stream::workstation::games::{BackgroundGames, fake::Pad};
    use rubylight_native_api::session::GameTarget;
    let f = Fixture::new();
    let pad = Pad::plugged();
    let games: std::sync::Arc<dyn BackgroundGames> = std::sync::Arc::new(pad.clone());
    assert!(f.host.background_games.set(games).is_ok());
    let quit = |target: Option<String>, tls| {
        let query = target.map_or_else(String::new, |target| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("target", &target);
            format!("?{}", query.finish())
        });
        let request = Request::get(format!("/cancel-game{query}"))
            .body(Body::empty())
            .unwrap();
        let router = router(f.host.clone(), true).layer(Extension(f.connection(tls)));
        async move {
            let answer = router.oneshot(request).await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK, "the code is in the XML");
            let body = to_bytes(answer.into_body(), 1 << 20).await.unwrap();
            String::from_utf8(body.to_vec()).unwrap()
        }
    };
    let answer = |code: u16, error: Option<&str>, fields: &str| {
        let error = error.map_or_else(String::new, |e| format!(" status_message=\"{e}\""));
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"{code}\"{error}>{fields}</root>"
        )
    };
    let mut client = f.client(u32::MAX);
    client.uuid = "device".into(); // Whose game the stand-in runs.
    f.host.paired.write().unwrap().clients[0].uuid = client.uuid.clone();
    let mut launch = f.launch(client, Role::Stream);
    launch.isolated = true;
    pad.bind_app(&launch.id, launch.app_id);
    let stream = f.stream(launch);
    let target = GameTarget::for_stream(stream.launch.app_id, &stream.launch.id);

    for malformed in [None, Some("nonsense".to_owned())] {
        let missing = answer(400, Some("A game to quit is required."), "");
        assert_eq!(quit(malformed, true).await, missing);
    }
    assert_eq!(
        quit(Some(target.to_string()), false).await,
        answer(401, Some("TLS client authentication required"), "")
    );
    let other = GameTarget::for_stream(target.app_id, &uuid::Uuid::new_v4().to_string());
    assert_eq!(
        quit(Some(other.to_string()), true).await,
        answer(409, Some("The running game changed."), "<cancel>0</cancel>")
    );
    assert!(!stream.stopping() && pad.status().is_some());
    let named = target.to_string();
    assert_eq!(
        quit(Some(named.clone()), true).await,
        answer(
            200,
            None,
            &format!(
                "<cancel>1</cancel><GameQuitTarget>{}</GameQuitTarget>",
                escape(&named)
            )
        )
    );
    assert!(stream.stopping() && pad.status().is_none());
}
