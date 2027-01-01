//! What a device that did not start the running game reads of it: its stream is there to come back
//! to, or nothing.

use super::tests::serverinfo_xml;
use super::*;
use butterpollo_session::multiclient as policy;
use butterpollo_stream::multiclient::{Gate, Join};
use butterpollo_stream::process::RunningApp;
use butterpollo_stream::state::{Session, test_support::Fixture};

/// A PC whose game `owner` started.
fn game_of(owner: &str) -> Fixture {
    let f = Fixture::new();
    start_game(&f, owner);
    f
}

/// Starts the PC's first app, in place of the one that runs.
fn start_game(f: &Fixture, owner: &str) {
    let app = f.host.apps.read().unwrap()[0].clone();
    let mut running = RunningApp::with_environment(&app, Default::default()).unwrap();
    running.owner = owner.into();
    *f.host.current_app.lock().unwrap() = Some(running);
}

fn device(f: &Fixture, uuid: &str) -> Client {
    let mut client = f.client(u32::MAX);
    client.uuid = uuid.into();
    client.name = uuid.into();
    client
}

/// `client` streams the running game: accepted as a launch is, then connected.
fn streams(f: &Fixture, client: &Client) -> std::sync::Arc<Session> {
    let launch = f.launch(client.clone(), Role::Stream);
    crate::nvhttp::launch_steps::retain_launch_app(&f.host, &launch, None);
    f.session(client.clone(), Role::Stream)
}

/// The stream is over, and nothing but what the host remembers of it is left.
fn leaves(f: &Fixture, session: &Session) {
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .remove(&session.launch.id);
}

/// Whether `client` reads that the game runs. The three fields a client looks at say the same.
async fn reads_the_game(f: &Fixture, client: &Client) -> bool {
    let xml = serverinfo_xml(&f.host, Some(client)).await;
    let named = !xml.contains("<currentgame>0</currentgame>");
    let busy = xml.contains("<state>SUNSHINE_SERVER_BUSY</state>");
    assert_eq!(named, busy, "{xml}");
    let id = f.host.apps.read().unwrap()[0].id();
    let ours = xml.contains(&format!("<currentgame>{id}</currentgame>"));
    assert_eq!(named, ours, "{xml}");
    named
}

#[tokio::test]
async fn a_second_device_reads_its_own_stream_until_the_game_ends() {
    let f = game_of("tv");
    let [tv, phone, tablet] = ["tv", "phone", "tablet"].map(|uuid| device(&f, uuid));
    let on_the_tv = streams(&f, &tv);
    assert!(!reads_the_game(&f, &phone).await, "it never streamed");

    let on_the_phone = streams(&f, &phone);
    assert!(reads_the_game(&f, &phone).await, "beside the TV");
    leaves(&f, &on_the_phone);
    assert!(reads_the_game(&f, &phone).await, "it left");
    leaves(&f, &on_the_tv);
    assert!(reads_the_game(&f, &phone).await, "both left");
    assert!(
        reads_the_game(&f, &phone.clone().second_screen()).await,
        "one device, two screens"
    );
    assert!(reads_the_game(&f, &tv).await);
    assert!(!reads_the_game(&f, &tablet).await, "it never streamed");

    // The same app again is another game.
    start_game(&f, "tv");
    assert!(!reads_the_game(&f, &phone).await, "another game");
    streams(&f, &phone);
    assert!(reads_the_game(&f, &phone).await);
    *f.host.current_app.lock().unwrap() = None;
    assert!(!reads_the_game(&f, &phone).await, "the game ended");
}

#[tokio::test]
async fn a_game_the_pc_started_is_there_for_the_device_that_streamed_it() {
    let f = game_of("");
    let [phone, tablet] = ["phone", "tablet"].map(|uuid| device(&f, uuid));
    let session = streams(&f, &phone);
    leaves(&f, &session);
    assert!(reads_the_game(&f, &phone).await);
    assert!(!reads_the_game(&f, &tablet).await);
}

#[tokio::test]
async fn only_a_stream_of_the_game_is_something_to_come_back_to() {
    let f = game_of("tv");
    let phone = device(&f, "phone");
    for change in [
        (|launch| launch.role = Role::InputOnly) as fn(&mut Launch),
        |launch| launch.role = Role::RemoteMonitor,
        |launch| launch.isolated = true,
        |launch| launch.app_id += 1,
        // Its place says it ([`butterpollo_stream::multiclient`]).
        |launch| {
            launch.options.guest = Some(1);
        },
    ] {
        let mut launch = f.launch(phone.clone(), Role::Stream);
        change(&mut launch);
        crate::nvhttp::launch_steps::retain_launch_app(&f.host, &launch, None);
        assert!(!reads_the_game(&f, &phone).await);
    }
}

#[tokio::test]
async fn a_device_without_view_streams_reads_nothing() {
    let f = game_of("tv");
    let mut phone = device(&f, "phone");
    streams(&f, &phone);
    assert!(reads_the_game(&f, &phone).await);
    phone.perm &= !VIEW;
    assert!(!reads_the_game(&f, &phone).await);
}

#[tokio::test]
async fn a_remote_monitor_hides_the_game_as_it_does_for_its_owner() {
    let f = game_of("tv");
    let phone = device(&f, "phone");
    streams(&f, &phone);
    let _monitor = f.session(phone.clone(), Role::RemoteMonitor);
    assert!(!reads_the_game(&f, &phone).await);
}

#[tokio::test]
async fn continue_here_leaves_the_other_devices_nothing_to_come_back_to() {
    let f = game_of("tv");
    let [tv, phone, tablet] = ["tv", "phone", "tablet"].map(|uuid| device(&f, uuid));
    let _on_the_tv = streams(&f, &tv);
    let on_the_phone = streams(&f, &phone);
    f.host.continue_here(&tablet).unwrap();
    assert!(on_the_phone.stopping());
    assert!(!reads_the_game(&f, &tv).await);
    assert!(!reads_the_game(&f, &phone).await);
    assert!(reads_the_game(&f, &tablet).await);

    // It joins the game again where it is now.
    streams(&f, &phone);
    assert!(reads_the_game(&f, &phone).await);
}

#[tokio::test]
async fn a_press_without_a_stream_gives_every_device_its_way_back() {
    let f = game_of("tv");
    let [tv, phone, tablet] = ["tv", "phone", "tablet"].map(|uuid| device(&f, uuid));
    let on_the_tv = streams(&f, &tv);
    let on_the_phone = streams(&f, &phone);
    f.host.continue_here(&tablet).unwrap();
    leaves(&f, &on_the_tv);
    leaves(&f, &on_the_phone);
    f.host.launch_failed(&tablet.uuid);
    assert!(reads_the_game(&f, &tv).await);
    assert!(reads_the_game(&f, &phone).await);
    assert!(!reads_the_game(&f, &tablet).await);

    // The stream comes after all, while only the phone is back.
    let _on_the_phone = streams(&f, &phone);
    let _on_the_tablet = streams(&f, &tablet);
    f.host.settle_move();
    assert!(reads_the_game(&f, &tablet).await);
    assert!(reads_the_game(&f, &phone).await);
    assert!(!reads_the_game(&f, &tv).await, "the game moved on");
}

/// The phone plays again after a failed press and its connection drops just as the late stream
/// comes: it still finds its way back, like a previous owner in the same place.
#[tokio::test]
async fn a_late_stream_leaves_a_device_that_played_again_its_way_back() {
    let f = game_of("tv");
    let [tv, phone, tablet] = ["tv", "phone", "tablet"].map(|uuid| device(&f, uuid));
    let on_the_tv = streams(&f, &tv);
    let on_the_phone = streams(&f, &phone);
    f.host.continue_here(&tablet).unwrap();
    leaves(&f, &on_the_tv);
    leaves(&f, &on_the_phone);
    f.host.launch_failed(&tablet.uuid);

    f.host.moves.forget(&phone.uuid);
    let on_the_phone = streams(&f, &phone);
    leaves(&f, &on_the_phone);
    let _on_the_tablet = streams(&f, &tablet);
    f.host.settle_move();
    assert!(reads_the_game(&f, &tablet).await);
    assert!(reads_the_game(&f, &phone).await, "it played since");
    assert!(!reads_the_game(&f, &tv).await, "the game moved on");
}

#[tokio::test]
async fn a_press_by_the_device_that_plays_alone_ends_the_others_way_back() {
    let f = game_of("tv");
    let [tv, phone] = ["tv", "phone"].map(|uuid| device(&f, uuid));
    let _on_the_tv = streams(&f, &tv);
    let on_the_phone = streams(&f, &phone);
    leaves(&f, &on_the_phone);
    f.host.continue_here(&tv).unwrap();
    assert!(!reads_the_game(&f, &phone).await);
    assert!(reads_the_game(&f, &tv).await);
}

#[tokio::test]
async fn a_guest_reads_the_game_for_as_long_as_its_place_lasts() {
    let f = game_of("tv");
    let set = |policy: &str| {
        let mut config = f.host.config.write().unwrap();
        let key = policy::JOIN_SETTING.into();
        config.values.insert(key, policy.into());
    };
    set("allow");
    let phone = device(&f, "phone");
    let guests = &f.host.device_guests;
    let joins = || {
        let join = Join {
            client: &phone,
            joins_game: true,
            plain: true,
        };
        match guests.gate(&f.host, &join) {
            Ok(Gate::Guest { id, .. }) => id,
            other => panic!("not let in as a guest: {other:?}"),
        }
    };
    let guest = joins();
    let session = f.guest_stream(phone.clone());
    assert!(reads_the_game(&f, &phone).await);
    leaves(&f, &session);
    assert!(reads_the_game(&f, &phone).await, "its place is kept");
    set("off");
    assert!(reads_the_game(&f, &phone).await, "also then");

    // Its streams from before the player turned guests on don't outlast its place.
    if let Some(game) = &mut *f.host.current_app.lock().unwrap() {
        game.streamed_by.insert("phone".into());
    }
    guests.kick(&f.host, guest).unwrap();
    assert!(!reads_the_game(&f, &phone).await, "sent away");
    set("allow");
    let guest = joins();
    assert!(reads_the_game(&f, &phone).await, "let in again");
    guests.revoke(&f.host, guest).unwrap();
    assert!(!reads_the_game(&f, &phone).await, "blocked");
}
