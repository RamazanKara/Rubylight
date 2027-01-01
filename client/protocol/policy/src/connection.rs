//! Saved preference for the PC page. Neither preference can supply a missing host offer.
use crate::http::{HostCapabilities, NativeCapabilities};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Native,
    Moonlight,
    #[default]
    #[serde(other)]
    Automatic,
}

impl Mode {
    pub fn is_automatic(&self) -> bool {
        *self == Self::Automatic
    }

    pub fn use_native(self, caps: &HostCapabilities, listing: Option<&NativeCapabilities>) -> bool {
        self != Self::Moonlight && listing.is_some_and(|l| caps.offers_native_connection(l))
    }
}
