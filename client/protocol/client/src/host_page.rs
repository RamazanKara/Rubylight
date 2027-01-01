//! The only PC page in front. Apps pass their existing pinned client and the latest listing.
//! A build without the private feature does not link the native connection or start a worker.
use crate::http::{HostCapabilities, HostClient, NativeCapabilities};

pub const ENABLED: bool = cfg!(feature = "native-connection");

#[cfg(feature = "native-connection")]
static PAGES: nightjar_native::Pages = nightjar_native::Pages::new();

pub fn visible(pc: &HostClient, caps: &HostCapabilities, listing: Option<&NativeCapabilities>) {
    #[cfg(feature = "native-connection")]
    if listing.is_some_and(|listing| caps.offers_native_connection(listing)) {
        let _ = crate::http::page::TRANSPORT.set(&PAGES);
        PAGES.show(pc);
        return;
    }
    #[cfg(not(feature = "native-connection"))]
    let _ = (pc, caps, listing);
    hide();
}

pub fn hide() {
    #[cfg(feature = "native-connection")]
    PAGES.hide();
}
