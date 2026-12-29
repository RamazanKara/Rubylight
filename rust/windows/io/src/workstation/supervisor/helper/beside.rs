//! The second thread of a background game's worker, see [`Beside`]. It has pins of its own of what
//! the first one watches as well: each belongs to the thread that made it.

use super::*;
use crate::workstation::identity::ChildDisplayPin;

/// What a request of the host means for the second thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Turn {
    /// The thread starts once the request is done.
    Starts,
    /// The thread would take what is asked for as a loss.
    Refused,
    Nothing,
}

/// The thread compares the display with the one it finds at its start. The host gives a new
/// session's display the size of the device after the worker's first look at it. So the thread
/// starts with the format of the first stream, which comes later, and once it runs the display
/// keeps its size. A returning device sends its format too and finds the thread there.
pub(super) fn turn(request: &Operation, game: bool, runs: bool) -> Turn {
    match request {
        Operation::GameVideo { .. } if game && !runs => Turn::Starts,
        Operation::Resize { .. } if game && runs => Turn::Refused,
        _ => Turn::Nothing,
    }
}

struct Pins {
    identity: WorkerIdentity,
    speakers: ChildPlaybackPin,
    controllers: WorkerDevices,
    displays: ChildDisplayPin,
}

impl Pins {
    fn new(identity: WorkerIdentity, sound: &Sound, reader: PadReader) -> Result<Self> {
        Ok(Self {
            speakers: sound.pin(&identity)?,
            controllers: WorkerDevices::acquire(Some(reader))
                .map_err(|_| anyhow::anyhow!("controller routes uncertain"))?,
            displays: ChildDisplayPin::desktop(&identity)?,
            identity,
        })
    }

    fn recheck(&self) -> Result<()> {
        self.speakers.recheck()?;
        self.controllers
            .recheck()
            .map_err(|_| anyhow::anyhow!("device boundary lost"))?;
        self.displays.check_desktop(&self.identity)
    }
}

/// Until it has its pins, and also if it never gets them, the worker's first thread asks all of
/// this itself.
pub(super) fn start(worker: &PrivateWorker, reader: PadReader) -> Result<()> {
    let beside = worker.beside.get_or_init(Arc::default);
    let beside = Arc::downgrade(beside);
    let (identity, sound) = (worker.identity.clone(), worker.sound.clone());
    std::thread::Builder::new()
        .name("game-checks".into())
        .spawn(move || {
            let pins = match Pins::new(identity, &sound, reader) {
                Ok(pins) => pins,
                Err(error) => {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "a background game's checks stay on the thread of its pictures"
                    );
                    return;
                }
            };
            let _ = Beside::keep(&beside, || {
                let asked = pins.recheck();
                if let Err(error) = &asked {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "a check beside a background game's pictures failed, so the game ends"
                    );
                }
                asked.is_ok()
            });
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_config::config::Config;
    use butterpollo_media_policy::{
        rtsp::{Negotiated, WebRtcCodec},
        workstation::app_video::AppVideo,
    };

    #[test]
    fn a_games_display_has_its_size_before_the_second_thread_notes_it() {
        let format = || {
            let stream = Negotiated::webrtc(2560, 1440, 60, WebRtcCodec::H264, false, 8000, 2);
            let video = AppVideo::project(&stream, &Config::default()).unwrap();
            let video = Box::new(video);
            Operation::GameVideo { app: 1, video }
        };
        let resize = || Operation::Resize {
            previous: Vec::new(),
            desired: Vec::new(),
        };
        // As the host asks: a start, its stream, the return of the device and its stream.
        let start = [
            Operation::Observe,
            resize(),
            Operation::Observe,
            Operation::GameProbe { generation: 1 },
            Operation::GamePad,
            Operation::Inventory,
            format(),
            Operation::Observe,
            Operation::Inventory,
        ];
        let back = [Operation::Observe, format(), Operation::Observe];
        let (mut display, mut noted, mut starts) = (0, None, 0);
        for request in start.iter().chain(&back).chain(&[resize()]) {
            let turn = turn(request, true, noted.is_some());
            if turn != Turn::Refused && matches!(request, Operation::Resize { .. }) {
                display += 1;
            }
            if turn == Turn::Starts {
                noted = Some(display);
                starts += 1;
            }
            assert!(noted.is_none_or(|noted| noted == display), "the game ends");
        }
        assert_eq!((display, starts), (1, 1));

        // Work has no such thread.
        for request in start.iter().chain(&back) {
            for runs in [false, true] {
                assert_eq!(turn(request, false, runs), Turn::Nothing);
            }
        }
    }
}
