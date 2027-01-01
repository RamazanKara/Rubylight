//! The only PC page in front. Apps pass their existing pinned client and the latest listing.
//! A build without the private feature does not link the native connection or start a worker.
use crate::http::{HostCapabilities, HostClient, NativeCapabilities};
use nightjar_policy::connection::Mode;

pub const ENABLED: bool = cfg!(feature = "native-connection");

#[cfg(feature = "native-connection")]
static PAGES: nightjar_native::Pages = nightjar_native::Pages::new();
#[cfg(feature = "native-connection")]
static LAST: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

pub fn visible(
    pc: &HostClient,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    mode: Mode,
) {
    #[cfg(feature = "native-connection")]
    if mode.use_native(caps, listing) {
        let _ = crate::http::page::TRANSPORT.set(&PAGES);
        PAGES.show(pc);
    } else {
        PAGES.hide();
        *LAST.lock().unwrap() = Some(false);
    }
    #[cfg(not(feature = "native-connection"))]
    let _ = (pc, caps, listing, mode);
}

pub(crate) fn reset_network() {
    #[cfg(feature = "native-connection")]
    PAGES.reset_network();
}

pub fn hide() {
    #[cfg(feature = "native-connection")]
    if let Some(native) = PAGES.connected() {
        *LAST.lock().unwrap() = Some(native);
        PAGES.hide();
    }
}

/// The current PC page, or the last one for a report written after leaving it.
/// Keep neither an address nor an identifier. No line before the first page.
pub fn road() -> Option<&'static str> {
    #[cfg(feature = "native-connection")]
    {
        let native = PAGES.connected().or_else(|| *LAST.lock().unwrap())?;
        Some(if native { "Native" } else { "Moonlight" })
    }
    #[cfg(not(feature = "native-connection"))]
    None
}

#[cfg(all(test, not(feature = "native-connection")))]
#[test]
fn native_connection_has_no_diagnostic_in_player_builds() {
    assert_eq!(road(), None);
    assert!(crate::http::page::TRANSPORT.get().is_none());
}
