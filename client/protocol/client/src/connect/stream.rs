//! Pick the transport once, before dispatch. Android and desktop both pass
//! their real launch closures so the classic path keeps its existing behavior.
use crate::http::{
    Error, HostCapabilities, HostClient, LaunchRequest, Launched, NativeCapabilities,
};
use nightjar_policy::connection::Mode;

#[cfg(feature = "native-connection")]
mod native;
#[cfg(feature = "native-connection")]
pub(crate) use native::{classic_road, take, unavailable};

const TIMEOUT: &str = "Moonlight (no answer on the native connection)";

/// Explain a fallback once on the stream that actually started. Keep the PC's
/// own launch warning independent of this local choice of transport.
pub fn fallback_notice(road: Option<&str>) -> Option<&str> {
    if !crate::host_page::ENABLED {
        return None;
    }
    match road? {
        TIMEOUT => {
            Some("The PC did not answer on the native connection. This stream uses Moonlight.")
        }
        reason if reason.starts_with("Moonlight (") => Some(reason),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Offer {
    pub mode: Mode,
    pub resume: bool,
    pub guest: bool,
    pub usb: bool,
    pub wireless: bool,
    pub microphone: bool,
    pub formats: u32,
    pub server_formats: u32,
    pub bitrate_kbps: u32,
    pub packed: bool,
    pub full_range: bool,
    pub hdr_format: u8,
    pub audio_passthrough: u8,
}

pub fn launch(
    pc: &HostClient,
    request: &LaunchRequest,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    offer: Offer,
    classic: impl FnOnce() -> Result<Option<Launched>, Error>,
) -> Result<Option<Launched>, Error> {
    #[cfg(feature = "native-connection")]
    {
        native::launch(pc, request, caps, listing, offer, classic)
    }
    #[cfg(not(feature = "native-connection"))]
    {
        let _ = (pc, request, caps, listing, offer);
        classic()
    }
}
