//! Regression tests for multi-client audio route ownership (`STR-08`).

use super::{Route, retain_app_audio, retains_app_audio};
use crate::state::test_support::Fixture;
use butterpollo_session::session::Role;

#[test]
fn guest_streams_never_retain_or_overwrite_host_app_audio_route() {
    let f = Fixture::new();
    let owner = f.launch(f.client(u32::MAX), Role::Stream);
    assert!(retains_app_audio(&owner));

    let mut guest = f.launch(f.client(u32::MAX), Role::Stream);
    guest.options.guest = Some(1);
    assert!(!retains_app_audio(&guest));

    let remote_monitor = f.launch(f.client(u32::MAX), Role::RemoteMonitor);
    assert!(!retains_app_audio(&remote_monitor));

    let input_only = f.launch(f.client(u32::MAX), Role::InputOnly);
    assert!(!retains_app_audio(&input_only));
}

#[test]
fn a_stream_that_ends_does_not_bring_back_the_route_end_session_gave_up() {
    let f = Fixture::new();
    let app = f.host.apps.read().unwrap()[0].clone();
    *f.host.current_app.lock().unwrap() =
        Some(crate::process::RunningApp::with_environment(&app, Default::default()).unwrap());
    let session = f.session(f.client(u32::MAX), Role::Stream);
    let route = std::sync::Arc::new(Route::detached(&f.host.directory));
    retain_app_audio(&f.host, &session, &route);
    assert!(f.host.app_audio.lock().unwrap().take().is_some());
    session.stop();
    retain_app_audio(&f.host, &session, &route);
    assert!(f.host.app_audio.lock().unwrap().is_none());
}
