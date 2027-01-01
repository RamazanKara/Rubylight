//! Each state subscription replaces one GET, starting at its first Changed record.
//! FETCH means refresh with that GET. HOST always uses it because its reply is XML.
use crate::wire::record::resource;
use serde::{Deserialize, Serialize};

pub const RESOURCES: &[(u16, &str)] = &[
    (resource::SESSION, "/api/native/v1/session"),
    (resource::GUESTS, "/api/native/v1/session/guests"),
    (resource::ACCESS, "/api/native/v1/capabilities"),
    (resource::DISPLAYS, "/api/native/v1/session/displays"),
    (resource::AUDIO, "/api/native/v1/audio"),
    (resource::HOST, "/serverinfo"),
];

pub fn path(resource: u16) -> Option<&'static str> {
    RESOURCES
        .iter()
        .find(|(id, _)| *id == resource)
        .map(|(_, path)| *path)
}

/// JSON request for SUBSCRIBE or UNSUBSCRIBE.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub resources: Vec<u16>,
    #[serde(default)]
    pub second_screen: bool,
}

/// Primary screen form for older clients.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Subscribe {
    pub resources: Vec<u16>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Subscribed {
    pub accepted: Vec<u16>,
    pub refused: Vec<Refused>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub resource: u16,
    /// One of the wire record's reason codes.
    pub reason: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_subscribed_get_has_one_resource() {
        for &(id, target) in RESOURCES {
            assert_eq!(path(id), Some(target));
            assert_eq!(RESOURCES.iter().filter(|(_, p)| *p == target).count(), 1);
        }
        assert_eq!(path(resource::CLIPBOARD), None);
        assert_eq!(path(u16::MAX), None);
    }
}
