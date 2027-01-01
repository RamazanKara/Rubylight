//! From the console's switch to the start of a game: the answer a switch opens or locks by, the switch
//! as it is saved, and the launch that goes by the same rule. The console's own tests read the same
//! `offers.json`, so the way has no gap between them.
use crate::test_support::{request, value};
use axum::http::StatusCode;
use butterpollo_session::{
    nucleus::mode::{Closed, Facts},
    session::Role,
    state::Client,
    workstation::game::Game as Isolated,
};
use butterpollo_stream::{
    launch::check_background_mode,
    nucleus::{Admission, Game, fake},
    state::{Launch, Shared, test_support::Fixture},
    workstation::games::{BackgroundGames, pretend},
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const OFFERS: &str = include_str!("../../../../../core/session/src/nucleus/offers.json");

/// Runs any game, as a host does once Workstation's checks have passed.
#[derive(Default)]
struct Runs(AtomicUsize);
impl BackgroundGames for Runs {
    fn check(&self, _: &Client, _: &Isolated) -> Result<(), &'static str> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn start(
        &self,
        _: &Shared,
        _: Launch,
        _: Isolated,
        _: (u32, u32),
        _: &mut dyn FnMut(),
    ) -> anyhow::Result<Launch> {
        anyhow::bail!("not in this test")
    }
}

/// A PC as one case of `offers.json` describes it, and what runs Workstation's games on it.
fn pc(case: &Value) -> (Fixture, Arc<Runs>) {
    let f = Fixture::new();
    f.host.apps.write().unwrap()[0].cmd = format!("\"{}\"", fake::EXE);
    let runs = Arc::new(Runs::default());
    if case["runs"] == true {
        let games: Arc<dyn BackgroundGames> = runs.clone();
        assert!(f.host.background_games.set(games).is_ok());
    } else {
        let facts: Facts = serde_json::from_value(case["facts"].clone()).unwrap();
        pretend(&f.host, facts);
        let helper = if facts.helper_runs {
            fake::Pc::installed()
        } else {
            fake::Pc::unavailable()
        };
        if !facts.helper {
            *helper.installed.lock().unwrap() = None;
        }
        f.host.nucleus.use_pc(Arc::new(helper));
    }
    (f, runs)
}

/// What a launch of the first game says to `client`, which has the switch on.
fn launch(f: &Fixture, client: &Client, mode: &str) -> Result<(), String> {
    let app = f.host.apps.read().unwrap()[0].clone();
    check_background_mode(&f.host, client, app.id()).map_err(|error| error.to_string())?;
    if mode != "coop_helper" {
        return Ok(());
    }
    // The helper has no check ahead of its own admission.
    let launch = f.launch(client.clone(), Role::Stream);
    let config = f.host.config.read().unwrap().clone();
    f.host
        .nucleus
        .admit(Admission {
            launch: &launch.id,
            client,
            game: Game::Background(&app),
            size: (1920, 1080),
            config: &config,
            warnings: Default::default(),
            release_parked: &|| Ok(()),
            instances: None,
        })
        .map(drop)
        .map_err(|refusal| refusal.message.to_string())
}

#[tokio::test]
async fn the_switch_opens_for_exactly_the_games_that_start() {
    let cases: Vec<Value> = serde_json::from_str(OFFERS).unwrap();
    let mut closed = std::collections::BTreeSet::new();
    for case in &cases {
        let (f, runs) = pc(case);
        let (name, mode, offer) = (&case["pc"], case["mode"].as_str().unwrap(), &case["offer"]);
        if case["runs"] == true {
            // Before anyone saves a mode, the editors get the same open Workstation
            // offer without a background_mode setting in the serialized configuration.
            let shown = request(&f, "GET", "/api/config", Value::Null).await;
            let config = value(shown, StatusCode::OK).await;
            assert!(config.get("background_mode").is_none());
            assert_eq!(config["background_start"], *offer, "{name}");
        }
        if mode == "rdp" {
            // Written into the file by hand: the console offers no such mode.
            let mut config = f.host.config.write().unwrap();
            config.values.insert("background_mode".into(), mode.into());
        } else {
            let choice = json!({ "background_mode": mode, "background_start": { "open": true } });
            let saved = request(&f, "PATCH", "/api/config", choice).await;
            value(saved, StatusCode::OK).await;
        }
        // The console shows this and opens or locks the switch by it.
        let shown = request(&f, "GET", "/api/config", Value::Null).await;
        assert_eq!(
            value(shown, StatusCode::OK).await["background_start"],
            *offer,
            "{name}"
        );
        let shown = request(&f, "GET", "/api/workstations", Value::Null).await;
        assert_eq!(
            value(shown, StatusCode::OK).await["background_start"],
            *offer,
            "{name}"
        );
        // It is an answer, not a setting.
        assert_eq!(
            f.host.config.read().unwrap().get("background_start", ""),
            "",
            "{name}"
        );

        let device = f.client(u32::MAX);
        assert_eq!(launch_as_usual(&f, &device), Ok(()), "{name}");
        let on = json!({ "uuid": device.uuid, "background_stream": true });
        value(
            request(&f, "POST", "/api/clients/update", on).await,
            StatusCode::OK,
        )
        .await;
        let device = f.host.paired.read().unwrap().clients[0].clone();
        assert_eq!(
            device.extra.get("background_stream"),
            Some(&json!(true)),
            "{name}"
        );

        let started = launch(&f, &device, mode);
        if offer["open"] == true {
            assert_eq!(started, Ok(()), "{name}");
            assert_eq!(
                runs.0.load(Ordering::Relaxed),
                usize::from(case["runs"] == true)
            );
            continue;
        }
        let refused = started.expect_err(&name.to_string());
        let why: Closed = serde_json::from_value(offer["closed"].clone()).unwrap();
        closed.insert(why);
        match why {
            // Refused by the helper itself, which knows more about it.
            Closed::HelperCantRun | Closed::NoHelper => assert!(!refused.is_empty()),
            Closed::InvalidMode => assert_eq!(refused, why.reason()),
            _ => assert_eq!(refused, why.refusal(), "{name}"),
        }
    }
    assert!(
        closed.into_iter().eq(Closed::ALL),
        "a reason was not walked"
    );
}

/// The same with the switch off, which no state of the PC may refuse.
fn launch_as_usual(f: &Fixture, client: &Client) -> Result<(), String> {
    let app = f.host.apps.read().unwrap()[0].id();
    check_background_mode(&f.host, client, app).map_err(|error| error.to_string())
}

/// No pretence here: whatever PC the tests run on, both sides give one answer.
#[tokio::test]
async fn a_new_host_says_the_same_to_the_console_and_to_a_device() {
    // Work's setup is read only from a folder without short names such as RUNNER~1 in its path.
    let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
    let shown = request(&f, "GET", "/api/config", Value::Null).await;
    let offer = value(shown, StatusCode::OK).await["background_start"].take();
    assert_eq!(offer["open"], false);
    let why: Closed = serde_json::from_value(offer["closed"].clone()).unwrap();
    assert!(
        matches!(why, Closed::NoWorkstation | Closed::WindowsHome),
        "{why:?}"
    );
    let mut device = f.client(u32::MAX);
    device.extra.insert("background_stream".into(), json!(true));
    assert_eq!(launch(&f, &device, ""), Err(why.refusal().to_owned()));
}
