//! What brings a stream's first picture out sooner once its display stands, and the log line that
//! says how long each step of the launch took.

use crate::state::{Launch, Session, Shared};
use butterpollo_win_graphics::capture::{ahead, prepared};
use std::time::Duration;

/// How long a launch waits for GPU devices older than the display it is about to make. They go as
/// soon as the driver comes back: at once in a normal start, after 16 s at the most in what users
/// recorded. With [`CONVERSION`] this stays below the minute the least patient client, Moonlight
/// on iPhone and iPad, gives a launch.
pub(super) const OLDER_DEVICES: Duration = Duration::from_secs(20);

/// Waits until no GPU device made ahead of an earlier launch or by the encoder's rehearsal exists
/// ([`ahead`] says why). Call it before a display can arrive, after telling those devices to go.
/// Without any it costs nothing, and `arrives`, whether one really will, is not even asked. An
/// error means that `stop` ended the wait: nobody needs the display any more.
pub(crate) fn wait_for_older_devices(
    launch: &Launch,
    arrives: impl FnOnce() -> bool,
    stop: &dyn Fn() -> bool,
) -> anyhow::Result<()> {
    older_devices(launch, OLDER_DEVICES, arrives, stop)
}

fn older_devices(
    launch: &Launch,
    limit: Duration,
    arrives: impl FnOnce() -> bool,
    stop: &dyn Fn() -> bool,
) -> anyhow::Result<()> {
    if !ahead::any() || !arrives() {
        return Ok(());
    }
    let began = std::time::Instant::now();
    let waited = ahead::wait_gone(limit, stop);
    launch
        .timeline
        .took("older gpu devices", began, waited.took);
    let waited_ms = waited.took.as_millis() as u64;
    if waited.gave_up {
        tracing::warn!(
            waited_ms,
            "the graphics driver still holds a device older than this stream's display; the launch goes on, and Desktop Duplication may lose its first picture"
        );
    } else {
        tracing::info!(
            waited_ms,
            "waited for GPU devices older than this stream's display"
        );
        if stop() {
            anyhow::bail!(crate::process::LAUNCH_STOPPED);
        }
    }
    Ok(())
}

/// Makes the GPU devices the stream will capture and encode with, while the launch goes on to the
/// controllers and the game and the client negotiates. Call it once the display is in place
/// ([`prepared`] says why not before).
pub(crate) fn prepare_gpu(h: &Shared, launch: &Launch, hdr: bool) -> Option<prepared::Preparing> {
    #[cfg(any(test, feature = "test-support"))]
    if h.reconnect_fixture().is_some() {
        return None;
    }
    let output = launch
        .preparation
        .lock()
        .unwrap()
        .as_ref()
        .map(|ready| ready.prepared().display.output())?;
    let config = super::effective_config(h, launch).ok()?;
    let timeline = launch.timeline.clone();
    Some(prepared::prepare(
        &output,
        &config,
        hdr,
        move |began, took| {
            timeline.took("gpu devices", began, took);
        },
    ))
}

/// How long a launch is held for a slow colour conversion. The slowest one recorded took 16 s.
/// Clients wait a minute or longer for the answer to a launch, but only ten seconds for a picture.
const CONVERSION: Duration = Duration::from_secs(25);

/// Holds the answer to a launch until the GPU can convert its first picture, where that can take
/// longer than the client waits for one: with Quick Sync, whose conversion runs on D3D11 (#257).
pub(crate) fn wait_for_conversion(
    h: &Shared,
    launch: &Launch,
    preparing: Option<&prepared::Preparing>,
) {
    if let Some(preparing) = preparing.filter(|_| holds_launch(*h.probed_encoder.lock().unwrap())) {
        let ready = launch.timeline.step("conversion", || {
            preparing.wait(CONVERSION, &|| h.launch_stopped())
        });
        if !ready {
            tracing::warn!(
                limit_s = CONVERSION.as_secs(),
                "the graphics driver still prepares the colour conversion; the stream starts without waiting longer, and the device may give up before its first picture"
            );
        }
    }
}

/// Whether the encoder the startup check found converts on the device made during the launch.
fn holds_launch(encoder: &str) -> bool {
    encoder == "qsv"
}

/// Lets go of prepared devices when dropped: the stream has its own by then, or ended.
pub(crate) struct ReleaseGpu;
impl Drop for ReleaseGpu {
    fn drop(&mut self) {
        prepared::release();
    }
}

/// Call it when a stream's first picture has left the host: logs the launch's one timing line.
pub fn sent(session: &Session) {
    if let Some((total_ms, steps)) = session.launch.timeline.finish() {
        tracing::info!(
            client = %session.launch.client.name,
            total_ms,
            %steps,
            "first picture timing (ms from the launch request: step=start+duration)"
        );
    }
}

/// For the tests that make older devices or count on there being none: [`ahead`] keeps one list for
/// the whole process, so only one of them runs at a time.
#[cfg(test)]
pub(super) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    /// Whether the wait let the launch go on, and the steps its timing line has afterwards.
    fn waited(arrives: bool, stop: bool) -> (bool, String) {
        let fixture = Fixture::new();
        let launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        let limit = Duration::from_millis(60);
        let went_on = older_devices(&launch, limit, || arrives, &|| stop).is_ok();
        (went_on, launch.timeline.finish().unwrap().1)
    }

    #[test]
    fn a_launch_waits_for_older_devices_only_while_there_are_any() {
        let _alone = alone();
        // A normal start neither waits nor mentions it, nor looks at the displays.
        assert_eq!(waited(true, false), (true, String::new()));
        let fixture = Fixture::new();
        let launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        wait_for_older_devices(&launch, || unreachable!(), &|| false).unwrap();

        let _hangs = ahead::early();
        // A display that is on already does not arrive.
        assert_eq!(waited(false, false), (true, String::new()));
        let (went_on, steps) = waited(true, false);
        assert!(went_on && steps.contains("older_gpu_devices="), "{steps}");
        // The same driver call holds up no second launch.
        assert_eq!(waited(true, false), (true, String::new()));
    }

    #[test]
    fn a_launch_stopped_while_it_waits_makes_no_display() {
        let _alone = alone();
        let _older = ahead::early();
        assert!(!waited(true, true).0);
    }

    #[test]
    fn both_waits_together_stay_within_the_least_patient_clients_minute() {
        assert!(OLDER_DEVICES + CONVERSION <= Duration::from_secs(50));
    }

    #[test]
    fn only_quick_sync_holds_a_launch_for_its_conversion() {
        assert!(super::holds_launch("qsv"));
        for encoder in ["amf", "nvenc", ""] {
            assert!(!super::holds_launch(encoder), "{encoder}");
        }
    }
}
