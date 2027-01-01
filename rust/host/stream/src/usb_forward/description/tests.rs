//! Which answers of a device show a network adapter.
use super::*;

fn check(network_adapters: bool) -> Check {
    Check {
        vid: 0x046d,
        pid: 0xc24f,
        network_adapters,
    }
}
const GET_DEVICE: [u8; 8] = [0x80, 6, 0, DEVICE, 0, 0, 18, 0];
const GET_CONFIGURATION: [u8; 8] = [0x80, 6, 0, CONFIGURATION, 0, 0, 255, 0];

/// A configuration with one interface of this class, behind a class descriptor of its own.
fn interface(class: u8, subclass: u8, protocol: u8) -> Vec<u8> {
    let mut out = vec![9, 2, 23, 0, 1, 1, 0, 0x80, 50, 5, 0x24, 0, 0x10, 1];
    out.extend([9, INTERFACE, 0, 0, 0, class, subclass, protocol, 0]);
    out
}

#[test]
fn network_interfaces_are_found_and_other_ones_are_not() {
    for (what, class, subclass, protocol, network) in [
        ("Ethernet control model", 2, 6, 0, true),
        ("network control model", 2, 0x0d, 0, true),
        ("mobile broadband", 2, 0x0e, 0, true),
        ("Ethernet emulation", 2, 0x0c, 7, true),
        ("RNDIS as a modem", 2, 2, 0xff, true),
        ("RNDIS as wireless", 0xe0, 1, 3, true),
        ("RNDIS as miscellaneous", 0xef, 4, 1, true),
        ("ActiveSync", 0xef, 1, 1, true),
        ("a serial port, such as a button box", 2, 2, 1, false),
        ("Bluetooth", 0xe0, 1, 1, false),
        ("a composite device", 0xef, 2, 1, false),
        ("a wheel", 3, 0, 0, false),
        ("a drive", 8, 6, 0x50, false),
        ("a maker's own", 0xff, 0x5d, 1, false),
    ] {
        let answer = interface(class, subclass, protocol);
        for (kind, setup) in [
            ("configuration", GET_CONFIGURATION),
            ("other speed", [0x80, 6, 0, OTHER_SPEED, 0, 0, 255, 0]),
        ] {
            let found = check(false).answer(&setup, &answer);
            assert_eq!(found.is_err(), network, "{what}, {kind}");
            assert_eq!(
                check(true).answer(&setup, &answer).unwrap(),
                network,
                "{what}"
            );
        }
        let mut association = vec![8, ASSOCIATION, 0, 2, class, subclass, protocol, 0];
        assert_eq!(
            check(false)
                .answer(&GET_CONFIGURATION, &association)
                .is_err(),
            network,
            "{what}, association"
        );
        // Other answers that look alike say nothing about interfaces.
        association.extend(&answer);
        assert!(
            !check(false)
                .answer(&[0x81, 6, 0, 0x22, 0, 0, 255, 0], &association)
                .unwrap()
        );
    }
}

#[test]
fn known_adapters_are_found_by_their_numbers() {
    for (vid, pid, network) in [
        // Realtek RTL8153, ASIX AX88179, Aquantia AQC111, a Wi-Fi stick.
        (0x0bda, 0x8153, true),
        (0x0b95, 0x1790, true),
        (0x2eca, 0xc101, true),
        (0x0bda, 0x8812, true),
        // A wheel, a DualSense, the Xbox Wireless Adapter, a flash drive, an Arduino.
        (0x046d, 0xc24f, false),
        (0x054c, 0x0ce6, false),
        (0x045e, 0x02fe, false),
        (0x0781, 0x5581, false),
        (0x2341, 0x0043, false),
    ] {
        assert_eq!(is_network_model(vid, pid), network, "{vid:04x}:{pid:04x}");
    }
    let mut own = [
        18, 1, 0, 2, 0, 0, 0, 64, 0x6d, 0x04, 0x4f, 0xc2, 0, 1, 1, 2, 0, 1,
    ];
    assert!(!check(false).answer(&GET_DEVICE, &own).unwrap());
    // The first eight bytes are all the driver asks for at first.
    assert!(!check(false).answer(&GET_DEVICE, &own[..8]).unwrap());
    own[8..12].copy_from_slice(&[0xda, 0x0b, 0x53, 0x81]);
    assert!(
        check(true).answer(&GET_DEVICE, &own).is_err(),
        "not what was asked for"
    );
    let realtek = Check {
        vid: 0x0bda,
        pid: 0x8153,
        network_adapters: false,
    };
    assert!(
        realtek
            .answer(&GET_DEVICE, &own)
            .unwrap_err()
            .is::<NetworkAdapter>()
    );
}

#[test]
fn a_driver_named_in_microsofts_descriptors_is_found() {
    let vendor = [0xc0, 0x04, 0, 0, 4, 0, 40, 0];
    let object_store = [0x80, 6, 0, OBJECT_STORE, 0, 0, 255, 0];
    let with = |id: &[u8; 8]| [&[40, 0, 0, 0][..], id, &[0; 8]].concat();
    for setup in [vendor, object_store] {
        for id in NETWORK_IDS {
            assert!(check(false).answer(&setup, &with(id)).is_err());
            assert!(check(true).answer(&setup, &with(id)).unwrap());
        }
        assert!(!check(false).answer(&setup, &with(b"WINUSB\0\0")).unwrap());
    }
    // A product may be called that.
    let string = [0x80, 6, 2, 3, 9, 4, 255, 0];
    assert!(!check(false).answer(&string, &with(NETWORK_IDS[0])).unwrap());
}

#[test]
fn a_description_that_runs_past_its_end_is_read_to_there() {
    for cut in [&[0, 4][..], &[1], &[200, 4, 1, 2, 3], &[]] {
        assert_eq!(classes(cut).count(), 0, "{cut:?}");
    }
    assert_eq!(
        classes(&interface(3, 1, 2)).collect::<Vec<_>>(),
        [(INTERFACE, (3, 1, 2))]
    );
}
