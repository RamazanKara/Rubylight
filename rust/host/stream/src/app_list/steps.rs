//! One log line for an app list that came late, or that its device stopped waiting for: when each
//! step of it began, so that the last one names what it waited for.

use butterpollo_media_policy::launch_timeline::Timeline;
use std::{sync::Arc, time::Duration};

/// A list usually takes a few milliseconds, and about half a second when the co-op helper's games
/// are read again.
pub const SLOW: Duration = Duration::from_secs(1);

/// Hold it for the whole request: a device that gives up ends the request where it stands.
#[derive(Default)]
pub struct ListSteps {
    steps: Arc<Timeline>,
    answered: bool,
}
impl ListSteps {
    /// For the threads that work on the list.
    pub fn steps(&self) -> Arc<Timeline> {
        self.steps.clone()
    }
    pub fn answered(mut self) {
        self.answered = true;
    }
    fn slow(&self) -> Option<(u64, String)> {
        self.steps
            .finish()
            .filter(|(total_ms, _)| u128::from(*total_ms) >= SLOW.as_millis())
    }
}
impl Drop for ListSteps {
    fn drop(&mut self) {
        if let Some((total_ms, steps)) = self.slow() {
            tracing::info!(
                answered = self.answered,
                total_ms,
                %steps,
                "slow app list (ms from the request: step=start)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn asked(ago: Duration) -> ListSteps {
        ListSteps {
            steps: Arc::new(Timeline::since(Instant::now() - ago)),
            answered: false,
        }
    }

    #[test]
    fn only_a_late_list_says_where_it_waited() {
        assert_eq!(asked(Duration::ZERO).slow(), None);
        let late = asked(SLOW);
        late.steps().mark("app thread");
        let (total_ms, steps) = late.slow().unwrap();
        assert!(total_ms >= 1000);
        assert!(steps.starts_with("app_thread=1"), "{steps}");
        // Dropping it after that says nothing twice.
        assert_eq!(late.slow(), None);
    }
}
