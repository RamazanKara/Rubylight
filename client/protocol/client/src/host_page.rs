//! The only PC page in front. Apps pass their existing pinned client and the latest listing.
//! A build without the private feature does not link the native connection or start a worker.
use crate::http::{HostCapabilities, HostClient, NativeCapabilities};
use nightjar_policy::connection::Mode;

pub const ENABLED: bool = cfg!(feature = "native-connection");

#[cfg(feature = "native-connection")]
static PAGES: nightjar_native::Pages = nightjar_native::Pages::new();
#[cfg(feature = "native-connection")]
static LAST: std::sync::Mutex<Option<Shown>> = std::sync::Mutex::new(None);

#[cfg(feature = "native-connection")]
struct Shown {
    uuid: String,
    road: &'static str,
    active: bool,
}

pub fn visible(
    pc: &HostClient,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    mode: Mode,
) {
    visible_for("", pc, caps, listing, mode)
}

pub fn visible_for(
    uuid: &str,
    pc: &HostClient,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    mode: Mode,
) {
    #[cfg(feature = "native-connection")]
    {
        use nightjar_native::Policy;
        let mut last = LAST.lock().unwrap();
        let offered = mode.use_native(caps, listing);
        if mode == Mode::Native || offered {
            let _ = crate::http::page::TRANSPORT.set(&PAGES);
            let policy = match (mode, offered) {
                (Mode::Native, true) => Policy::Required,
                (Mode::Native, false) => Policy::Unavailable,
                _ => Policy::Automatic,
            };
            PAGES.open(pc, policy);
        } else {
            PAGES.hide();
        }
        *last = Some(Shown {
            uuid: uuid.to_owned(),
            road: PAGES.road().unwrap_or("Moonlight"),
            active: true,
        });
    }
    #[cfg(not(feature = "native-connection"))]
    let _ = (uuid, pc, caps, listing, mode);
}

pub(crate) fn reset_network() {
    #[cfg(feature = "native-connection")]
    {
        let mut last = LAST.lock().unwrap();
        PAGES.reset_network();
        *last = None;
    }
}

pub fn is_visible() -> bool {
    #[cfg(feature = "native-connection")]
    {
        LAST.lock().unwrap().as_ref().is_some_and(|s| s.active)
    }
    #[cfg(not(feature = "native-connection"))]
    {
        false
    }
}

pub fn hide() {
    #[cfg(feature = "native-connection")]
    if let Some(shown) = LAST.lock().unwrap().as_mut()
        && shown.active
    {
        shown.road = PAGES.road().unwrap_or(shown.road);
        shown.active = false;
        PAGES.hide();
    }
}

/// Support reports get the last road alone. A details page must name its PC.
pub fn road() -> Option<&'static str> {
    road_for(None)
}

#[cfg(all(feature = "native-connection", feature = "test-support"))]
pub fn wait_ready(budget: std::time::Duration) -> bool {
    PAGES.wait_ready(budget)
}

pub fn road_for(uuid: Option<&str>) -> Option<&'static str> {
    #[cfg(feature = "native-connection")]
    {
        let last = LAST.lock().unwrap();
        let shown = last
            .as_ref()
            .filter(|s| uuid.is_none_or(|id| id.eq_ignore_ascii_case(&s.uuid)))?;
        PAGES.road().or(Some(shown.road))
    }
    #[cfg(not(feature = "native-connection"))]
    {
        let _ = uuid;
        None
    }
}

#[cfg(all(test, feature = "native-connection"))]
#[test]
fn the_report_can_use_the_last_road_but_another_pc_cannot() {
    *LAST.lock().unwrap() = Some(Shown {
        uuid: "pc-a".into(),
        road: "Native",
        active: false,
    });
    assert_eq!(road(), Some("Native"));
    assert_eq!(road_for(Some("PC-A")), Some("Native"));
    assert_eq!(road_for(Some("pc-b")), None);
    reset_network();
    assert_eq!(road(), None);
}

#[cfg(all(test, not(feature = "native-connection")))]
#[test]
fn native_connection_has_no_diagnostic_in_player_builds() {
    assert_eq!(road(), None);
    assert!(crate::http::page::TRANSPORT.get().is_none());
}
