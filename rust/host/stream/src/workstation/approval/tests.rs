//! A local answer applies only to the same question and the same uninterrupted console turn.

use super::*;
use butterpollo_session::workstation::access::Device;
use std::sync::Mutex;

#[test]
fn desktop_permission_rechecks_revision_before_asking_and_before_accepting() {
    let device = Device {
        id: "0123456789abcdef".repeat(4),
        name: "Tablet".into(),
        enabled: true,
        grant: Default::default(),
    };
    let snapshot = Snapshot {
        revision: 5,
        profile: Default::default(),
        devices: vec![
            device.clone(),
            Device {
                id: "a".repeat(64),
                ..device.clone()
            },
        ],
        activity: vec![],
        emergency: None,
    };
    let requested = Grant {
        view: true,
        control: true,
        whole_desktop: true,
        ..Default::default()
    };
    let original = snapshot.clone();
    assert_eq!(
        ask_desktop(
            4,
            &device.id,
            requested,
            move || Ok(original.clone()),
            || true,
            |_| panic!("stale revision reached the user")
        ),
        Err(AccessError::Conflict)
    );
    for change in ["rename", "disable", "unpair", "revision", "unchanged"] {
        let current = Arc::new(Mutex::new(snapshot.clone()));
        let read = current.clone();
        let reads = std::cell::Cell::new(0);
        let decision = ask_desktop(
            5,
            &device.id,
            requested,
            || {
                reads.set(reads.get() + 1);
                Ok(read.lock().unwrap().clone())
            },
            || true,
            |prompt| {
                assert!(prompt.body().contains("01234567"));
                assert!(prompt.body().contains("same name"));
                {
                    let mut live = current.lock().unwrap();
                    match change {
                        "rename" => live.devices[0].name = "New name".into(),
                        "disable" => live.devices[0].enabled = false,
                        "unpair" => live.devices.clear(),
                        "revision" => live.revision += 1,
                        _ => {}
                    }
                }
                for _ in 0..50 {
                    assert!(prompt.current());
                }
                assert_eq!(reads.get(), 1);
                prompt.allow_once();
                true
            },
        );
        assert_eq!(reads.get(), 2);
        assert_eq!(
            decision == Ok(DesktopConsent::Allowed),
            change == "unchanged"
        );
    }
}
