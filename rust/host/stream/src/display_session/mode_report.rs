//! Session display mode reporting and user-facing display warnings.
use super::{AppliedMode, RequestedMode};
use anyhow::Result;
use butterpollo_media_policy::display_swap_chain::Decision;
use butterpollo_session::session::Warnings;
use std::sync::{Arc, Mutex};

/// The system the warnings name.
pub(super) const SYSTEM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "Windows"
};

/// What the display shows compared with the stream's request, on the card of
/// the launch that uses the display now. A retained game display moves to
/// the next launch, which sees the last finding at once.
#[derive(Clone)]
pub(super) struct ModeReport(Arc<Mutex<ModeReportState>>);

struct ModeReportState {
    warnings: Arc<Warnings>,
    requested: RequestedMode,
    stream_rate: u32,
    last: Option<std::result::Result<AppliedMode, String>>,
    /// Why the display could not follow the stream's last turn, until a turn follows.
    unfollowed: Option<String>,
    /// A shared virtual display: another stream on it may have raised its
    /// refresh above the requested one, which serves this stream too.
    shared: bool,
    /// The stream has no HDR and takes the picture of a display with HDR as it is.
    takes_hdr: bool,
    /// The only refresh the stream's virtual display can have here.
    one_rate: Option<u32>,
    /// The exclusive layout stopped switching a display off because it kept coming back.
    kept_on: bool,
    /// Something keeps switching the stream's display off: whether its layout is the one that
    /// turned the monitors off.
    switched_off: Option<bool>,
    /// Why what Windows recalled when this stream's display arrived could not be put back.
    /// Nothing repairs it later: a repair after a departure only compares with what is on.
    unrepaired_at_start: Option<String>,
    /// Why what Windows recalled when a display left could not be put back, until a repair
    /// after a later departure goes through.
    unrepaired: Option<String>,
    /// Why the stream's display could not be made the primary one again, until it is.
    primary_refused: Option<String>,
    /// Why this stream leaves the primary where Windows puts it: Windows refused the layout,
    /// or kept taking the primary back.
    primary_stopped: Option<PrimaryStop>,
    /// The stream already fell back from HDR to SDR and replaced `"display_hdr"` with its own
    /// fallback explanation, so later mode reports must not overwrite or clear it.
    hdr_fell_back: bool,
    /// The virtual display's swap chain; None on a physical display.
    swap_chain: Option<Decision>,
}

/// Why the primary watch stopped for the stream, for the card that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrimaryStop {
    /// Windows refused the layout, or accepted it without moving the primary.
    Refused,
    /// Windows kept taking the primary back after restores.
    KeptTaking,
}

impl ModeReportState {
    fn report(&self) {
        match &self.last {
            Some(Ok(actual)) => {
                self.warnings.clear("display_verify");
                let mut requested = self.requested;
                // macOS shows only whole rates, while a device also asks for the one it measured.
                let whole_rates = cfg!(target_os = "macos");
                if requested.1.is_some_and(|rate| {
                    self.shared && actual.2.saturating_add(500) >= rate
                        || whole_rates && actual.2.abs_diff(rate) <= 500
                }) {
                    requested.1 = None;
                }
                if self.hdr_fell_back {
                    butterpollo_media_policy::display_policy::report_mode_keeping_hdr(
                        &self.warnings,
                        requested,
                        *actual,
                        self.stream_rate,
                        self.one_rate,
                    );
                } else {
                    butterpollo_media_policy::display_policy::report_mode(
                        &self.warnings,
                        requested,
                        *actual,
                        self.stream_rate,
                        self.one_rate,
                    );
                }
            }
            Some(Err(error)) => self.warnings.set("display_verify", format!("Could not verify the applied display mode ({error}); refresh and HDR may differ from the request. Check Windows display settings and reconnect.")),
            None => {}
        }
        match &self.unfollowed {
            Some(error) => self.warnings.set("display_follow", format!("The display could not turn with the stream ({error}); the picture is scaled to fit instead. Check Windows display settings or turn the device back.")),
            None => self.warnings.clear("display_follow"),
        }
        match self.switched_off {
            Some(true) => self.warnings.set("display_switched_off", "Something on the PC keeps switching the streamed display off, so Rubylight left your monitors on until the stream ends. Try the monitor layout “Extend (make stream primary)”, and close other programs that change the displays."),
            Some(false) => self.warnings.set("display_switched_off", "Something on the PC keeps switching the streamed display off. Rubylight switches it on again after a short wait. Close other programs that change the displays."),
            None => self.warnings.clear("display_switched_off"),
        }
        // The advice for a single monitor would lead away from the cause.
        if self.kept_on && self.switched_off.is_none() {
            #[cfg(target_os = "macos")]
            self.warnings.set("display_kept_on", "A monitor kept coming back on. To avoid interrupting the stream, Rubylight has stopped trying to turn it off. Local screens may be visible. Check the monitor’s standby and input settings or choose Extend.");
            #[cfg(not(target_os = "macos"))]
            self.warnings.set("display_kept_on", "Windows kept switching a monitor back on during the stream, so it stays on until the stream ends. A monitor that loses its signal in standby or scans its inputs (Auto Scan) reconnects like this; turn that off on the monitor, or use the Extended layout.");
        } else {
            self.warnings.clear("display_kept_on");
        }
        match self.unrepaired.as_ref().or(self.unrepaired_at_start.as_ref()) {
            Some(error) => self.warnings.set("display_repair", format!("Windows recalled a saved display layout over your displays and it could not be put back ({error}), so a monitor can stay off or at another refresh rate. Check Windows display settings and reconnect.")),
            None => self.warnings.clear("display_repair"),
        }
        match &self.primary_refused {
            Some(error) => self.warnings.set("display_primary", format!("{SYSTEM} kept another display as the main screen and the virtual display could not be made the main one again ({error}), so games open on your monitor instead of the stream. Set the virtual display layout to Exclusive for this device, or make the virtual display the main screen in {SYSTEM} display settings and reconnect.")),
            None => self.warnings.clear("display_primary"),
        }
        if let Some(stop) = self.primary_stopped {
            let what = match stop {
                PrimaryStop::Refused => {
                    format!("{SYSTEM} refused to make the virtual display the main screen again")
                }
                PrimaryStop::KeptTaking => format!("{SYSTEM} kept taking the main screen back"),
            };
            self.warnings.set("display_primary_kept", format!("{what}, so Rubylight leaves it where {SYSTEM} puts it for the rest of the stream. Games open on your monitor instead of the stream; choose Exclusive for this device, or keep the virtual display as the main screen in {SYSTEM} display settings."));
        } else {
            self.warnings.clear("display_primary_kept");
        }
        let trouble = self.swap_chain.as_ref().and_then(Decision::trouble);
        match trouble {
            Some(trouble) => self.warnings.set("display_swap_chain", trouble.warning()),
            None => self.warnings.clear("display_swap_chain"),
        }
        let priority = self.swap_chain.as_ref();
        match priority.and_then(|decision| decision.priority.warning()) {
            Some(warning) => self.warnings.set("display_copy_priority", warning),
            None => self.warnings.clear("display_copy_priority"),
        }
        let quiet = self.swap_chain.as_ref().filter(|_| trouble.is_none());
        let note = quiet.map(Decision::sentence);
        self.warnings.note("display_swap_chain", note);
    }
}

impl ModeReport {
    pub(super) fn new(warnings: Arc<Warnings>, requested: RequestedMode, stream_rate: u32) -> Self {
        Self(Arc::new(Mutex::new(ModeReportState {
            warnings,
            requested,
            stream_rate,
            last: None,
            unfollowed: None,
            shared: false,
            takes_hdr: false,
            one_rate: None,
            kept_on: false,
            switched_off: None,
            unrepaired_at_start: None,
            unrepaired: None,
            primary_refused: None,
            primary_stopped: None,
            hdr_fell_back: false,
            swap_chain: None,
        })))
    }
    /// Record that the stream fell back from HDR to SDR so later mode reports do
    /// not overwrite or clear the fallback explanation on `"display_hdr"`.
    pub(super) fn hdr_fell_back(&self) {
        self.0.lock().unwrap().hdr_fell_back = true;
    }
    /// Record that display HDR became active again and the stream returned to
    /// HDR: clears the fallback latch and `"display_hdr"` warning and updates
    /// any stale cached SDR reading so unrelated mode reports do not re-warn.
    pub(super) fn hdr_restored(&self) {
        let mut state = self.0.lock().unwrap();
        state.hdr_fell_back = false;
        if let Some(Ok(actual)) = &mut state.last {
            actual.3 = true;
        }
        state.warnings.clear("display_hdr");
    }
    /// The swap chain the virtual display was created with, now or again after trouble.
    #[cfg(any(windows, test))]
    pub(super) fn swap_chain(&self, decision: Option<Decision>) {
        let mut state = self.0.lock().unwrap();
        state.swap_chain = decision;
        state.report();
    }
    /// What Windows recalled when this stream's display arrived could not be put back.
    pub(super) fn unrepaired_at_start(&self, failure: Option<&str>) {
        let mut state = self.0.lock().unwrap();
        state.unrepaired_at_start = failure.map(str::to_owned);
        state.report();
    }
    /// How making the stream's display the primary one again went.
    pub(super) fn primary_refused(&self, error: &str) {
        let mut state = self.0.lock().unwrap();
        state.primary_refused = Some(error.to_owned());
        state.report();
    }
    /// The stream's display is the primary one.
    pub(super) fn primary_restored(&self) {
        let mut state = self.0.lock().unwrap();
        if state.primary_refused.take().is_some() {
            state.report();
        }
    }
    /// The start's display_layout warning was about the primary only, which the stream has
    /// back: nothing there needs a reconnect.
    pub(super) fn start_layout_restored(&self) {
        self.0.lock().unwrap().warnings.clear("display_layout");
    }
    /// The primary watch stopped: this stream leaves the primary where Windows puts it, and
    /// the card says whether Windows refused the layout or kept taking the primary back.
    pub(super) fn primary_gave_up(&self, why: PrimaryStop) {
        let mut state = self.0.lock().unwrap();
        state.primary_stopped = Some(why);
        state.report();
    }
    /// The stream's display is on but not the primary one. While the watch still takes it back
    /// that says nothing; once it stopped, the card says where games open until the display is
    /// the primary one again.
    pub(super) fn primary_elsewhere(&self) {
        let mut state = self.0.lock().unwrap();
        let why = match state.primary_stopped {
            Some(PrimaryStop::Refused) => "Windows refused it before",
            Some(PrimaryStop::KeptTaking) => "Windows kept taking it back",
            None => return,
        };
        if state.primary_refused.is_none() {
            state.primary_refused = Some(why.to_owned());
            state.report();
        }
    }
    /// How putting back what Windows recalled when a display left went.
    pub(super) fn repaired(&self, failure: Option<String>) {
        let mut state = self.0.lock().unwrap();
        state.unrepaired = failure;
        state.report();
    }
    /// The layout leaves a display that keeps coming back on for the rest of the stream.
    pub(super) fn keep_on(&self) {
        self.set_kept_on(true);
    }

    pub(super) fn set_kept_on(&self, kept: bool) {
        let mut state = self.0.lock().unwrap();
        if state.kept_on != kept {
            state.kept_on = kept;
            state.report();
        }
    }
    /// Something keeps switching the stream's display off. `exclusive`: the layout had turned the
    /// monitors off, which stay on now.
    pub(super) fn switched_off(&self, exclusive: bool) {
        let mut state = self.0.lock().unwrap();
        state.switched_off = Some(exclusive);
        state.report();
    }
    /// The stream's display stays on again. Monitors that were left on stay on until the stream
    /// ends, and so does the notice that says it.
    pub(super) fn stays_on(&self) {
        let mut state = self.0.lock().unwrap();
        if state.switched_off == Some(false) {
            state.switched_off = None;
            state.report();
        }
    }
    /// The stream's virtual display takes no other refresh than this one here.
    #[cfg(target_os = "linux")]
    pub(super) fn one_rate(self, rate: Option<u32>) -> Self {
        self.0.lock().unwrap().one_rate = rate;
        self
    }
    /// The display is a shared virtual display: only a refresh below the
    /// requested one is reported.
    pub(super) fn shared(self) -> Self {
        self.0.lock().unwrap().shared = true;
        self
    }
    /// `asked` is the HDR state the stream's settings ask for, where the report may leave it out
    /// for a display that was there before. It stays out when the stream's rate changes.
    pub(super) fn asked_hdr(self, asked: Option<bool>) -> Self {
        {
            let mut state = self.0.lock().unwrap();
            state.takes_hdr = asked == Some(false) && state.requested.2.is_none();
        }
        self
    }
    pub(super) fn publish(&self, actual: Result<AppliedMode>) {
        let mut state = self.0.lock().unwrap();
        state.last = Some(actual.map_err(|error| format!("{error:#}")));
        state.report();
    }
    pub(super) fn attach(&self, warnings: Arc<Warnings>) {
        let mut state = self.0.lock().unwrap();
        state.warnings = warnings;
        state.hdr_fell_back = false;
        state.report();
    }
    /// The stream asks for another rate than the launch the display was
    /// prepared for.
    pub(super) fn retime(&self, requested: RequestedMode, stream_rate: u32) {
        let mut state = self.0.lock().unwrap();
        state.requested = requested;
        if state.takes_hdr {
            state.requested.2 = requested.2.filter(|&hdr| hdr);
        }
        state.stream_rate = stream_rate;
    }
    /// The running stream asks for another HDR state than it was prepared with.
    pub(super) fn request_hdr(&self, requested: Option<bool>) {
        self.0.lock().unwrap().requested.2 = requested;
    }
    /// Whether the display followed the stream's last turn.
    pub(super) fn followed<T>(&self, result: &Result<T>) {
        let mut state = self.0.lock().unwrap();
        state.unfollowed = result.as_ref().err().map(|error| format!("{error:#}"));
        state.report();
    }
    /// Whether the last published display mode missed the requested resolution,
    /// returning the requested `(width, height)` so a post-prep recheck can
    /// clear the mismatch if a preparation command resized the display (#229).
    pub(super) fn needs_resolution_recheck(&self) -> Option<(u32, u32)> {
        let state = self.0.lock().unwrap();
        let requested = state.requested.0?;
        match state.last {
            Some(Ok((w, h, _, _))) if (w, h) != requested => Some(requested),
            _ => None,
        }
    }
    /// The display now runs at a resolution the user chose, which the stream keeps.
    pub(super) fn adopt(&self, resolution: (u32, u32)) {
        self.0.lock().unwrap().requested.0 = Some(resolution);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_media_policy::framegen::Rate;

    #[test]
    fn hdr_recovery_clears_fallback_latch_and_warning_without_restamping_stale_sdr() {
        let warnings = Arc::new(Warnings::default());
        let report = ModeReport::new(
            warnings.clone(),
            super::super::joined_report(Rate(144_000), Some(true)),
            144_000,
        );
        report.publish(Ok((2560, 1440, 144_000, false)));
        warnings.set("display_hdr", "fallback");
        report.hdr_fell_back();

        // Capture reports display HDR active again: clears warning and latch.
        report.hdr_restored();
        assert!(warnings.snapshot().is_empty());

        // An unrelated report refresh (e.g. primary restored) must not re-warn from stale SDR.
        report.primary_refused("denied");
        report.primary_restored();
        assert!(warnings.snapshot().is_empty());

        // A genuinely new SDR mode report warns again normally.
        report.publish(Ok((2560, 1440, 144_000, false)));
        let snap = warnings.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].code, "display_hdr");
    }

    #[test]
    fn resolution_recheck_clears_warning_when_prep_command_resizes_display() {
        let warnings = Arc::new(Warnings::default());
        let report = ModeReport::new(warnings.clone(), (Some((1920, 1080)), None, None), 60_000);
        // Before prep commands, RDP display only exposed its old size.
        report.publish(Ok((2262, 1600, 60_000, false)));
        assert_eq!(report.needs_resolution_recheck(), Some((1920, 1080)));
        assert!(
            warnings
                .snapshot()
                .iter()
                .any(|w| w.code == "display_resolution")
        );

        // After prep command resizes the display to match the request, re-publishing clears it.
        report.publish(Ok((1920, 1080, 60_000, false)));
        assert_eq!(report.needs_resolution_recheck(), None);
        assert!(warnings.snapshot().is_empty());
    }
}
