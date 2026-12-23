//! How a game's Windows session ends when its worker does not answer.
use super::*;
use crate::workstation::test_provider::{FakeProvider, SharedProvider};

type Fake = Arc<Mutex<FakeProvider>>;

fn open() -> (Coordinator<SharedProvider>, Fake) {
    let provider = Arc::new(Mutex::new(FakeProvider::new()));
    let mut host = Coordinator::new(SharedProvider(provider.clone()));
    let presentation = PresentationId::new();
    let attempt = host
        .begin_start(StartRequest {
            device: DeviceSession::new("tablet", true, true),
            role: Role::Control,
            path: AccessPath::Lan,
            presentation,
            grant: Permissions {
                viewer: Some(presentation),
                control: true,
                ..Default::default()
            },
            lock_policy: LockPolicy::Continue,
        })
        .unwrap();
    host.complete_start(attempt).unwrap();
    (host, provider)
}

#[test]
fn a_session_whose_stream_was_cleaned_up_late_is_still_signed_out() {
    let (mut host, provider) = open();
    locked(&provider).fail_effects = 1;
    assert!(host.detach().is_err());
    assert!(host.has_pending_cleanup());
    assert_eq!(locked(&provider).shutdown_successes, [] as [u64; 0]);
    // The late clean-up works now, and says nothing about the session.
    assert!(signed_out(&mut host));
    assert_eq!(locked(&provider).shutdown_successes.len(), 1);
    assert_eq!(host.phase(), CoordinatorPhase::Ended);
    // Asked again, there is nothing left to end.
    assert!(signed_out(&mut host));
    assert_eq!(locked(&provider).shutdown_attempts.len(), 1);
}

#[test]
fn a_session_counts_as_open_until_its_sign_out_is_confirmed() {
    let (mut host, provider) = open();
    locked(&provider).fail_effects = 2;
    assert!(host.detach().is_err());
    assert!(!signed_out(&mut host), "the worker still hangs");
    assert!(locked(&provider).shutdown_attempts.is_empty());
    locked(&provider).fail_shutdown = 2;
    assert!(!signed_out(&mut host));
    assert!(!signed_out(&mut host));
    assert!(signed_out(&mut host));
    assert_eq!(locked(&provider).shutdown_successes.len(), 1);
}
