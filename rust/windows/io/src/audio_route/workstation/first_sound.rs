//! Opens a session's speakers once before any program does, so that its first sound does not
//! wait ten seconds.
//!
//! Windows' audio service opens one sound device at a time for the whole PC. For a session's
//! speakers it asks the RDP client which formats it takes and waits up to ten seconds
//! ([MS-RDPEA] 2.2.2). Before its first answer the client opens its own playback device, with
//! the same service on the same PC. Each waits for the other until the time is up. By Windows'
//! code no program on the PC can open its sound until then.
//!
//! So the client is asked while nothing plays. It opens its device then, and later answers at
//! once. It has two sound channels, and all its answers go over the first, to whoever opened
//! that one last. A question over the first would cut the service off from every later answer,
//! so this one goes over the second. The service takes the answer for one to its own next
//! question, although it names only the format asked for here. Opening the speakers once
//! without a sound uses it up before a program plays.
//!
//! If Windows refuses the question, the speakers stay closed: opening them would wait the ten
//! seconds here, even in a session that never plays anything.
//!
//! Microsoft documents the messages. The rest was read in Windows' own files (client and
//! service in 10.0.19041, 10.0.22621 and 10.0.26100) and measured on one PC with build 26300:
//! 27 to 44 ms for the first opening instead of 10,058.
//!
//! [MS-RDPEA]: https://learn.microsoft.com/openspecs/windows_protocols/ms-rdpea/

use super::policy;
use crate::{audio::MixFormat, os_helpers::ComGuard, workstation::refusal::status};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CStr,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, S_OK},
        Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_NOPERSIST, AudioSessionStateActive,
            IAudioClient, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, eConsole,
            eRender,
        },
        System::{
            Com::CLSCTX_ALL,
            RemoteDesktop::{
                WTS_CHANNEL_OPTION_DYNAMIC, WTS_CURRENT_SESSION, WTSVirtualChannelClose,
                WTSVirtualChannelOpenEx, WTSVirtualChannelWrite,
            },
        },
    },
    core::{Interface, PCSTR},
};

/// The client's second sound channel. Its first is `AUDIO_PLAYBACK_DVC`.
const CHANNEL: &CStr = c"AUDIO_PLAYBACK_LOSSY_DVC";

/// For the client to open its playback device, which takes some 50 ms. Nobody waits for it.
const PAUSE: Duration = Duration::from_secs(1);

/// How a session's speakers opened for the first time, for the host's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstSound {
    /// What became of the question to the client.
    pub client: Step,
    /// What became of the opening after it.
    pub speakers: Step,
    /// How long the opening took: ten seconds if it had to wait for the client.
    pub ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Done,
    /// A program had its sound open before.
    TooLate,
    /// Left out, because the step before it failed.
    NotTried,
    /// With Windows' error number, if there is one.
    Refused(Option<i32>),
}

impl From<Result<()>> for Step {
    fn from(result: Result<()>) -> Self {
        result.map_or_else(|error| Self::Refused(status(&error)), |()| Self::Done)
    }
}

/// The opening on its way, beside everything else the worker does.
pub(crate) struct Opening(mpsc::Receiver<FirstSound>);

impl Opening {
    /// Call it in the session before anything can play there.
    pub(crate) fn begin() -> Self {
        let (tell, told) = mpsc::channel();
        // Without a thread the first sound waits as it used to.
        let _ = std::thread::Builder::new()
            .name("first-sound".into())
            .spawn(move || {
                let first = Windows::here().and_then(|session| prepare(&session));
                let _ = tell.send(first.unwrap_or_else(|error| neither(Err(error).into())));
            });
        Self(told)
    }

    /// Once, as soon as it is over.
    pub(crate) fn result(&self) -> Option<FirstSound> {
        self.0.try_recv().ok()
    }
}

/// What this module needs of a session, so that the tests can stand in for Windows.
trait Session {
    /// Whether a program has its sound open.
    fn has_sound(&self) -> Result<bool>;
    /// Sends the RDP client a message and gives it the time to act on it.
    fn tell_client(&self, channel: &CStr, message: &[u8]) -> Result<()>;
    /// Opens the speakers for a moment, without a sound.
    fn open_speakers(&self) -> Result<()>;
}

fn prepare(session: &impl Session) -> Result<FirstSound> {
    if session.has_sound()? {
        return Ok(neither(Step::TooLate));
    }
    let client = session.tell_client(CHANNEL, &question()).into();
    let begun = Instant::now();
    let speakers = match client {
        // Nobody here can see whether the client has answered: that goes to the audio service.
        // A late answer has to be used up as well, or the first program gets it.
        Step::Done => session.open_speakers().into(),
        _ => Step::NotTried,
    };
    Ok(FirstSound {
        client,
        speakers,
        ms: begun.elapsed().as_millis() as u32,
    })
}

fn neither(step: Step) -> FirstSound {
    FirstSound {
        client: step,
        speakers: step,
        ms: 0,
    }
}

/// Server Audio Formats and Version PDU in version 8 with one format: PCM, 44.1 kHz, stereo.
fn question() -> Vec<u8> {
    // Flags, volume, pitch and datagram port, all unused here.
    let mut body = vec![0; 14];
    // One format, no block confirmed yet, version 8, padding.
    body.extend([1, 0, 0, 8, 0, 0]);
    let (channels, rate, bits) = (2u16, 44_100u32, 16u16);
    let frame = channels * bits / 8;
    body.extend([1u16, channels].iter().flat_map(|word| word.to_le_bytes()));
    body.extend(rate.to_le_bytes());
    body.extend((rate * u32::from(frame)).to_le_bytes());
    body.extend([frame, bits, 0].iter().flat_map(|word| word.to_le_bytes()));
    // SNDC_FORMATS, padding, and how long the rest is.
    let mut message = vec![7, 0];
    message.extend((body.len() as u16).to_le_bytes());
    message.extend(body);
    message
}

/// The session this process runs in.
struct Windows {
    speakers: IMMDevice,
    /// Released after the speakers.
    _com: ComGuard,
}

impl Windows {
    fn here() -> Result<Self> {
        let com = ComGuard::new()?;
        // SAFETY: COM is initialized for as long as the speakers live.
        let speakers = unsafe { policy::enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole)? };
        Ok(Self {
            speakers,
            _com: com,
        })
    }
}

impl Session for Windows {
    fn has_sound(&self) -> Result<bool> {
        // SAFETY: `_com` keeps COM initialized, and every interface is live and owned here.
        unsafe {
            let manager: IAudioSessionManager2 = self.speakers.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for at in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(at)?.cast()?;
                // Windows lists its own notification sounds even if there were none.
                if session.IsSystemSoundsSession() != S_OK
                    || session.GetState()? == AudioSessionStateActive
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn tell_client(&self, channel: &CStr, message: &[u8]) -> Result<()> {
        let channel = Channel::open(channel)?;
        channel.send(message)?;
        std::thread::sleep(PAUSE);
        Ok(())
    }

    fn open_speakers(&self) -> Result<()> {
        // SAFETY: `_com` keeps COM initialized, and the format outlives the call that reads it.
        unsafe {
            let stream: IAudioClient = self.speakers.Activate(CLSCTX_ALL, None)?;
            let format = MixFormat(stream.GetMixFormat()?);
            stream.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_NOPERSIST,
                0,
                0,
                format.0,
                None,
            )?;
        }
        Ok(())
    }
}

/// A dynamic channel to this session's RDP client.
struct Channel(HANDLE);

impl Channel {
    fn open(name: &CStr) -> Result<Self> {
        // SAFETY: the name is terminated and outlives the call, and `Drop` closes the channel.
        let channel = unsafe {
            WTSVirtualChannelOpenEx(
                WTS_CURRENT_SESSION,
                PCSTR(name.as_ptr().cast()),
                WTS_CHANNEL_OPTION_DYNAMIC,
            )?
        };
        Ok(Self(channel))
    }

    fn send(&self, message: &[u8]) -> Result<()> {
        let mut written = 0;
        // SAFETY: the channel is open, and both the message and the count outlive the call.
        unsafe { WTSVirtualChannelWrite(self.0, message, &mut written)? };
        ensure!(written as usize == message.len(), "question cut short");
        Ok(())
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        // SAFETY: the channel is open, and nobody uses it after this.
        let _ = unsafe { WTSVirtualChannelClose(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
    };

    /// How many formats the audio service names when it asks. Our question names one.
    const SERVICE: u8 = 30;

    /// The audio service and the RDP client of one PC, as they were read in Windows.
    #[derive(Default)]
    struct Pc {
        /// The client opened its playback device, which it does before its first answer.
        client_ready: Cell<bool>,
        /// The client's answers as the service finds them: how many formats each names.
        answers: RefCell<VecDeque<u8>>,
        /// Somebody else opened the client's first channel and gets the answers now.
        cut_off: Cell<bool>,
        /// How many sounds had to wait ten seconds.
        waits: Cell<u32>,
        plays: bool,
        refuses: Option<i32>,
    }

    impl Pc {
        fn client_answers(&self, formats: u8) {
            self.client_ready.set(true);
            if !self.cut_off.get() {
                self.answers.borrow_mut().push_back(formats);
            }
        }

        /// A program opens its sound: how many formats the service takes the client to know,
        /// or `None` after it waited in vain.
        fn sound(&self) -> Option<u8> {
            // The service is busy from here on, so the client can't open its own device now.
            if self.client_ready.get() {
                self.client_answers(SERVICE);
            }
            let formats = self.answers.borrow_mut().pop_front();
            if formats.is_some() {
                // On to the next step, where it passes over all other answers.
                self.answers.borrow_mut().clear();
            } else {
                self.waits.set(self.waits.get() + 1);
                // The time is up and the service free again: now the client can.
                self.client_answers(SERVICE);
            }
            formats
        }
    }

    impl Session for Pc {
        fn has_sound(&self) -> Result<bool> {
            Ok(self.plays)
        }

        fn tell_client(&self, channel: &CStr, message: &[u8]) -> Result<()> {
            if let Some(number) = self.refuses {
                return Err(std::io::Error::from_raw_os_error(number).into());
            }
            if channel == c"AUDIO_PLAYBACK_DVC" {
                self.cut_off.set(true);
            }
            self.client_answers(message[18]);
            Ok(())
        }

        fn open_speakers(&self) -> Result<()> {
            // A sound opens in the end, also after waiting in vain.
            self.sound();
            Ok(())
        }
    }

    #[test]
    fn no_sound_waits_once_the_client_was_asked_in_time() {
        let pc = Pc::default();
        assert_eq!(pc.sound(), None, "each waits for the other");

        let pc = Pc::default();
        let first = prepare(&pc).unwrap();
        assert_eq!((first.client, first.speakers), (Step::Done, Step::Done));
        // The answer to its own question, not the one to ours.
        assert_eq!([pc.sound(), pc.sound()], [Some(SERVICE); 2]);
        assert_eq!(pc.waits.get(), 0);
    }

    #[test]
    fn if_the_client_cannot_be_asked_only_the_first_program_with_sound_waits() {
        let pc = Pc {
            refuses: Some(5),
            ..Pc::default()
        };
        let first = prepare(&pc).unwrap();
        assert_eq!(first.client, Step::Refused(Some(5)));
        assert_eq!(first.speakers, Step::NotTried);
        assert_eq!(pc.waits.get(), 0, "a session without a sound never waits");
        // As if nobody had tried.
        assert_eq!([pc.sound(), pc.sound()], [None, Some(SERVICE)]);
        assert_eq!(pc.waits.get(), 1);
    }

    #[test]
    fn a_session_that_already_has_sound_is_left_alone() {
        let pc = Pc {
            plays: true,
            ..Pc::default()
        };
        assert_eq!(prepare(&pc).unwrap(), neither(Step::TooLate));
        assert!(!pc.client_ready.get(), "nobody asked it");
        assert_eq!(pc.waits.get(), 0, "and nobody opened the speakers");
    }

    /// [MS-RDPEA] 2.2.1, 2.2.2.1 and 2.2.2.1.1, read field by field.
    #[test]
    fn the_question_is_laid_out_as_documented() {
        let message = question();
        let word = |at: usize| u16::from_le_bytes([message[at], message[at + 1]]);
        let long = |at: usize| u32::from(word(at)) | u32::from(word(at + 2)) << 16;
        assert_eq!((message[0], message[1]), (7, 0));
        assert_eq!(usize::from(word(2)), message.len() - 4);
        assert_eq!(word(18), 1, "one format");
        assert_eq!(word(21), 8, "the version Windows itself speaks");
        let format = 24;
        assert_eq!((word(format), word(format + 2)), (1, 2), "PCM, stereo");
        assert_eq!((long(format + 4), long(format + 8)), (44_100, 176_400));
        assert_eq!((word(format + 12), word(format + 14)), (4, 16));
        assert_eq!((word(format + 16), message.len()), (0, format + 18));
    }

    /// The real calls, at the PC itself, where no RDP client answers.
    #[test]
    #[ignore = "opens this PC's default speakers for a moment, without a sound"]
    fn at_the_pc_only_the_speakers_open() {
        let here = Windows::here().unwrap();
        here.has_sound().unwrap();
        let refused = here.tell_client(CHANNEL, &question()).unwrap_err();
        assert!(status(&refused).is_some(), "{refused:#}");
        here.open_speakers().unwrap();
    }
}
