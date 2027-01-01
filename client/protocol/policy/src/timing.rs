//! Timing report controls shared by the device menus. No pairing or stream identifiers.
use rubylight_native_api::timing_report::Action;
pub use rubylight_native_api::timing_report::Phase;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct View {
    pub phase: Option<Phase>,
    pub consent: Option<bool>,
    pub elapsed: u32,
    pub remaining: u32,
    pub bytes: u32,
    pub partial: u8,
    pub host_only: bool,
    pub local: bool,
    pub failed: bool,
    pub saving: bool,
}
impl View {
    pub fn clock(&self) -> String {
        let n = self.elapsed / 1000;
        format!("{:02}:{:02}", n / 60, n % 60)
    }
    pub fn left(&self) -> String {
        let n = self.remaining / 1000;
        format!("{:02}:{:02}", n / 60, n % 60)
    }
    pub fn paired(&self) -> bool {
        self.consent == Some(true) && self.partial != 3
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    Start,
    Stop,
    Include,
    Decline,
    HostOnly,
    Retry,
    Download,
    Discard,
}
impl Press {
    pub fn action(self) -> Action {
        match self {
            Self::Start => Action::Start,
            Self::Stop => Action::Stop,
            Self::Include | Self::Decline => Action::Consent {
                include: self == Self::Include,
            },
            Self::HostOnly => Action::HostOnly,
            Self::Retry => Action::Retry,
            Self::Download => Action::Fetch { offset: 0 },
            Self::Discard => Action::Discard,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_report_view_never_rounds_a_partial_capture_up() {
        let v = View {
            elapsed: 42_999,
            remaining: 100_000,
            consent: Some(true),
            partial: 3,
            ..Default::default()
        };
        assert_eq!(v.clock(), "00:42");
        assert_eq!(v.left(), "01:40");
        assert!(!v.paired());
    }
}
