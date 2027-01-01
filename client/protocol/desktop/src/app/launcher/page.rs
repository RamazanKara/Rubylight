//! Only a change of PC, address, pairing or offer needs another pooled client.
use super::{App, Screen};
use nightjar_core::host_page;
use nightjar_policy::connection::Mode;

pub(crate) struct PageBinding {
    id: u64,
    address: String,
    ports: (u16, u16),
    pin: Option<String>,
    device: Vec<u8>,
    mode: Mode,
    offered: bool,
}

impl PageBinding {
    fn matches(
        &self,
        id: u64,
        address: &str,
        record: &crate::config::HostRecord,
        device: &[u8],
        mode: Mode,
        offered: bool,
    ) -> bool {
        self.id == id
            && self.address == address
            && self.ports == (record.http_port, record.https_port)
            && self.pin == record.server_certificate
            && self.device == device
            && self.mode == mode
            && self.offered == offered
    }
}

fn host_page_target(screen: &Screen, has_clips: impl FnOnce(u64) -> bool) -> Option<u64> {
    // Shared folders and the clips browser live inside PC details.
    // A game page can also have its own clips browser.
    match *screen {
        Screen::Apps(id) | Screen::HostDetails(id) | Screen::Files(id) => Some(id),
        Screen::Game { host, .. } if has_clips(host) => Some(host),
        _ => None,
    }
}

impl App {
    pub(super) fn sync_host_page(&mut self, shown: bool) {
        let page = host_page_target(&self.launcher.screen, |host| {
            self.launcher.dvr_clips.state_for(host).is_some()
        });
        if shown
            && !self.attempts.is_connecting()
            && let Some(id) = page
            && let Some(host) = self.hosts.get(id)
            && host.reach == crate::hosts::Reach::Online
            && let Some(info) = &host.info
            && let Some(identity) = self.hosts.identity()
        {
            let mode = self.launcher.settings.connection_mode;
            let listing = host.native.capabilities.as_ref();
            let offered = mode.use_native(&info.capabilities, listing);
            let record = &host.record;
            let address = host.connect_address();
            let device = identity.certificate_der();
            let same = self
                .host_page
                .as_ref()
                .is_some_and(|p| p.matches(id, address, record, device, mode, offered));
            if !same || !host_page::is_visible() {
                host_page::hide();
                let Ok(pc) = crate::hosts::client_for(identity, record, address) else {
                    self.launcher.connection = None;
                    self.host_page = None;
                    return;
                };
                host_page::visible_for(&record.unique_id, &pc, &info.capabilities, listing, mode);
                self.host_page = Some(PageBinding {
                    id,
                    address: address.to_owned(),
                    ports: (record.http_port, record.https_port),
                    pin: record.server_certificate.clone(),
                    device: device.to_vec(),
                    mode,
                    offered,
                });
            }
            self.launcher.connection =
                host_page::road_for(Some(&record.unique_id)).map(|road| (id, road));
        } else if self.host_page.take().is_some() {
            self.launcher.connection = None;
            host_page::hide();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_frames_reuse_the_page_but_a_new_offer_pin_or_route_does_not() {
        let mut pc = crate::config::HostRecord::default();
        let mode = Mode::Automatic;
        let binding = PageBinding {
            id: 1,
            address: "pc".into(),
            ports: (pc.http_port, pc.https_port),
            pin: None,
            device: vec![1],
            mode,
            offered: false,
        };
        assert!(binding.matches(1, "pc", &pc, &[1], mode, false));
        assert!(!binding.matches(1, "pc", &pc, &[1], mode, true));
        assert!(!binding.matches(1, "new", &pc, &[1], mode, false));
        assert!(!binding.matches(1, "pc", &pc, &[2], mode, false));
        assert!(!binding.matches(1, "pc", &pc, &[1], Mode::Native, false));
        pc.server_certificate = Some("new".into());
        assert!(!binding.matches(1, "pc", &pc, &[1], mode, false));
    }

    #[test]
    fn sync_host_page_keeps_connection_on_files_details_and_game_clips() {
        assert_eq!(host_page_target(&Screen::Apps(7), |_| false), Some(7));
        assert_eq!(host_page_target(&Screen::HostDetails(7), |_| false), Some(7));
        assert_eq!(host_page_target(&Screen::Files(7), |_| false), Some(7));
        let game = Screen::Game { host: 7, app: 42 };
        assert_eq!(host_page_target(&game, |_| false), None);
        assert_eq!(host_page_target(&game, |h| h == 7), Some(7));
        assert_eq!(host_page_target(&Screen::Home, |_| true), None);
    }
}
