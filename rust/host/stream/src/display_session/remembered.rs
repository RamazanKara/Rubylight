//! What a device keeps from a stream: its chosen layout, resolution and scale. A device's second
//! screen keeps its own resolution and scale and learns no layout: the layout is the device's.
use super::apply::applied_mode;
use super::policy::has_user_layout;
#[cfg(not(test))]
use super::scale::scale_display;
use super::*;
use anyhow::Result;
use butterpollo_session::state::{device_uuid, screen_setting};

impl Prepared {
    pub(super) fn active_layout(&self) -> Result<Vec<(String, bool)>> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(snapshot) = &self.layout_snapshot {
            return Ok(snapshot.clone());
        }
        Ok(butterpollo_win_display::display::monitors()?
            .into_iter()
            .map(|m| (m.display_name, m.primary))
            .collect())
    }
    /// Keep the layout the user chose for the stream's display (Windows' "Show
    /// only on 2", say) as the device's own, when its last stream disconnects.
    /// A paused lease's eventual destruction must never learn a local layout.
    pub(super) fn keep_chosen_layout(&self) {
        let (Some(uuid), Some(planned)) = (&self.layout_owner, &self.virtual_layout) else {
            return;
        };
        let Some(h) = self.host.upgrade() else {
            return;
        };
        // Another stream's display has just left and Windows' recall is not put back
        // yet: what is on now is an entry from the database, nobody's choice.
        if self
            .machine
            .departure_unsettled(display_arrangement::departures())
        {
            tracing::debug!(output = %self.output, "a display has just left; not learning the layout the stream ended with");
            return;
        }
        // The stream's display alone with the monitor still away is no one's choice either.
        if self.began_as_a_monitor_woke() {
            tracing::debug!(output = %self.output, "this stream began as a monitor woke; not learning the layout it ended with");
            return;
        }
        // A transient display recovery, lock/UAC screen, or exclusive layout must
        // never pollute `paired.json` with an unintended "extended" override (#216).
        if self.machine.recovery.pending
            || matches!(
                self.machine.phase,
                butterpollo_media_policy::display_session_machine::SessionPhase::Recovering { .. }
            )
            || self.machine.secure_desktop
        {
            tracing::debug!(output = %self.output, "display recovery or secure desktop was active; not learning the layout the stream ended with");
            return;
        }
        let active = match self.active_layout() {
            Ok(monitors) => monitors,
            Err(error) => {
                tracing::debug!(%error, "the layout at the end of the stream could not be read");
                return;
            }
        };
        let Some(chosen) =
            butterpollo_media_policy::display_policy::chosen_layout(planned, &self.output, &active)
        else {
            return;
        };
        if chosen == "extended" {
            tracing::debug!(output = %self.output, planned = %planned, "refusing to learn transient extended layout over configured policy");
            return;
        }
        let mut paired = h.paired.write().unwrap();
        let Some(client) = paired.clients.iter_mut().find(|c| c.uuid == *uuid) else {
            return;
        };
        // The layout the user set for the device, before or during the stream, is
        // theirs to change in the console; what the stream ended with (a game's
        // mode switch, Windows moving the primary) never replaces it (issue #40).
        if has_user_layout(client) {
            tracing::debug!(client = %client.name, planned = %planned, chosen, "the device has a display layout of its own; not learning the one the stream ended with");
            return;
        }
        tracing::info!(client = %client.name, planned = %planned, chosen, "keeping the display layout chosen during the stream for this device");
        client
            .extra
            .insert("virtual_display_layout".into(), serde_json::json!(chosen));
        client.extra.remove(SET_BY_USER);
        if let Some(inherited) = &self.inherited_layout {
            client
                .extra
                .insert(LEARNED_OVER.into(), serde_json::json!(inherited));
        }
        // Written after the lock: every authenticated request reads the paired state.
        let snapshot = paired.snapshot();
        drop(paired);
        if let Err(error) = snapshot.save(&h.paired_path) {
            tracing::warn!(%error, "the device's display layout could not be saved");
        }
    }
    fn began_as_a_monitor_woke(&self) -> bool {
        #[cfg(test)]
        if super::tests::BEGAN_AS_A_MONITOR_WOKE.with(std::cell::Cell::get) {
            return true;
        }
        self._arrangement
            .as_ref()
            .is_some_and(display_arrangement::Lease::after_cut_watch)
    }
    /// The resolution the stream sets on its own virtual display and the one
    /// Windows shows.
    pub(super) fn size_change(&self) -> Option<SizeChange> {
        #[cfg(test)]
        if let Some(snapshot) = self.size_snapshot {
            return Some(snapshot);
        }
        let set = self.display.as_ref()?.virtual_size()?;
        match applied_mode(&self.output) {
            Ok((width, height, _, _)) => Some((set, (width, height))),
            Err(error) => {
                tracing::debug!(%error, "the display resolution at the end of the stream could not be read");
                None
            }
        }
    }
    /// Keep the resolution the user chose for the stream's display in Windows
    /// (1440p under a 4K stream, say) for the device when its last stream
    /// disconnects, and put it back on resume and recovery from now on. The
    /// refresh is not kept: it stays the stream's, so VRR and the virtual
    /// refresh multipliers keep working.
    pub(super) fn keep_chosen_resolution(&mut self) {
        let Some(uuid) = self.resolution_owner.clone() else {
            return;
        };
        let Some(h) = self.host.upgrade() else {
            return;
        };
        let Some((set, (width, height))) = self.size_change() else {
            return;
        };
        if (width, height) == set || width == 0 || height == 0 {
            return;
        }
        if let Some(display) = &self.display {
            display.adopt_virtual_size(width, height);
        }
        self.recovery_dimensions = (width, height);
        self.mode_report.adopt((width, height));
        let mut paired = h.paired.write().unwrap();
        // Kept for the screen it was chosen on: a device's second screen keeps its own.
        let Some(client) = paired
            .clients
            .iter_mut()
            .find(|c| c.uuid == device_uuid(&uuid))
        else {
            return;
        };
        let chosen = format!("{width}x{height}");
        tracing::info!(client = %client.name, resolution = %chosen, "keeping the display resolution chosen during the stream for this device");
        client.extra.insert(
            screen_setting(&uuid, REMEMBERED_RESOLUTION),
            serde_json::json!(chosen),
        );
        // Written after the lock: every authenticated request reads the paired state.
        let snapshot = paired.snapshot();
        drop(paired);
        if let Err(error) = snapshot.save(&h.paired_path) {
            tracing::warn!(%error, "the device's display resolution could not be saved");
        }
    }
    /// Puts the display's scale back as the stream left it, as resume does for the layout and
    /// the mode: the baseline a scale picked during the stream is compared with, else the
    /// configured scale. A paused display's scale changed at the PC is not the device's choice.
    pub(super) fn put_scale_back(&self) -> Result<()> {
        let scale = self.scale_baseline.map_or(self.recovery_scale, i64::from);
        if scale == 0 {
            return Ok(());
        }
        #[cfg(test)]
        self.scales_set.lock().unwrap().push(scale);
        #[cfg(not(test))]
        let applied = scale_display(
            &self.output,
            scale,
            self.recovery_dimensions,
            butterpollo_win_display::display::virtual_scale,
        );
        #[cfg(test)]
        let applied: Result<()> = Ok(());
        match (applied, self.scale_baseline) {
            // The scale a device keeps is not worth failing the resume for.
            (Err(error), Some(_)) => {
                tracing::warn!(error = %format!("{error:#}"), scale, "Windows did not take the display scale back after the pause");
                Ok(())
            }
            (applied, _) => applied,
        }
    }
    /// The scale the stream's display shows.
    pub(super) fn scale_now(&self) -> Result<u32> {
        #[cfg(test)]
        if let Some(snapshot) = self.scale_snapshot {
            return Ok(snapshot);
        }
        butterpollo_win_display::display::output_scale(&self.output)
    }
    /// Keep the scale the user chose for the stream's display in Windows for the
    /// device when its last stream disconnects, and put it back on recovery from
    /// now on. Only a scale Windows shows is kept, so one it refused never is.
    /// The refresh is not kept: the stream's rate always wins over a kept one.
    pub(super) fn keep_chosen_scale(&mut self) {
        let (Some(uuid), Some(baseline)) = (self.resolution_owner.clone(), self.scale_baseline)
        else {
            return;
        };
        let Some(h) = self.host.upgrade() else {
            return;
        };
        let chosen = match self.scale_now() {
            Ok(chosen) => chosen,
            Err(error) => {
                tracing::debug!(%error, "the display scale at the end of the stream could not be read");
                return;
            }
        };
        if chosen == baseline || chosen == 0 {
            return;
        }
        self.scale_baseline = Some(chosen);
        self.recovery_scale = i64::from(chosen);
        let mut paired = h.paired.write().unwrap();
        let Some(client) = paired
            .clients
            .iter_mut()
            .find(|c| c.uuid == device_uuid(&uuid))
        else {
            return;
        };
        tracing::info!(client = %client.name, scale = chosen, "keeping the display scale chosen during the stream for this device");
        client.extra.insert(
            screen_setting(&uuid, REMEMBERED_SCALE),
            serde_json::json!(chosen),
        );
        // Written after the lock: every authenticated request reads the paired state.
        let snapshot = paired.snapshot();
        drop(paired);
        if let Err(error) = snapshot.save(&h.paired_path) {
            tracing::warn!(%error, "the device's display scale could not be saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_config::config::Config;
    use butterpollo_win_io::limiter;
    use std::time::Instant;

    #[test]
    fn keep_chosen_layout_skips_recovery_pending_recovering_and_secure_desktop() {
        let fixture = crate::state::test_support::Fixture::new();
        let client = fixture.client(u32::MAX);
        let config = Config::parse("dd_config_revert_delay=0").unwrap();
        *fixture.host.config.write().unwrap() = config.clone();

        for case in ["recovery_pending", "recovering_phase", "secure_desktop"] {
            let mut prepared = super::super::tests::test_prepared(&fixture.host);
            prepared.output = r"\\.\DISPLAY9".into();
            prepared.virtual_layout = Some("extended".into());
            prepared.inherited_layout = Some("exclusive".into());
            prepared.layout_owner = Some(client.uuid.clone());
            prepared.layout_snapshot = Some(vec![(prepared.output.clone(), true)]);
            match case {
                "recovery_pending" => prepared.machine.recovery.start(Instant::now()),
                "recovering_phase" => prepared.machine.begin_recovery(Instant::now()),
                "secure_desktop" => prepared.machine.secure_desktop = true,
                _ => unreachable!(),
            }
            let limiter =
                limiter::Lease::acquire(&fixture.host.directory, &config, &prepared.framegen)
                    .unwrap();
            drop(Ready::prepare((prepared, limiter)).unwrap());
            let paired = fixture.host.paired.read().unwrap();
            assert_eq!(
                paired.clients[0].extra.get("virtual_display_layout"),
                None,
                "must not learn layout during {case}"
            );
        }
    }
}
