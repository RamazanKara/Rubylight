//! Night mode and headphone surround on the audio thread (`docs/wake-and-audio-design.md` B.2):
//! the channels a stream captures, and the processing of each packet between `collect` and Opus.

use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_media_policy::audio_dsp::{
    self, Chain, Conditions, Controls, Live, Memory, Report, Settings,
};
use butterpollo_session::session::Warnings;

use crate::state::{Launch, Session};

pub(super) struct CouchAudio<'a> {
    /// The choice the stream started with; the session's live changes go on top.
    start: Settings,
    /// Where the session's live changes are kept for the client's next session of the app.
    memory: Option<(&'a Memory, String, u32)>,
    /// The launch's parameters: a setting chosen there isn't remembered.
    options: std::collections::BTreeMap<String, String>,
    /// The live changes last kept there.
    remembered: Live,
    conditions: Conditions,
    chain: Chain,
    report: Report,
    /// The endpoint is a game's own in Gamescope and keeps its layout while the game runs.
    private_game: bool,
    /// The endpoint layout the chain was last given.
    source: Option<(usize, u32)>,
}

/// What a stream of `launch` starts with: the launch's own choice, the client's remembered live
/// one for the app, then the effective `config`.
fn starting_choice(launch: &Launch, config: &Config, memory: &Memory) -> Settings {
    let remembered = memory.recall(&launch.client.uuid, launch.app_id);
    audio_dsp::resolve(config, &launch.options, remembered)
}

/// The channels a stream of `launch` will capture for a client of `client_channels`. A game in
/// Gamescope starts before its stream does and keeps the sound output it starts with.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn launch_capture_channels(
    launch: &Launch,
    config: &Config,
    memory: &Memory,
    client_channels: usize,
) -> usize {
    Conditions::capture_channels(
        starting_choice(launch, config, memory),
        client_channels,
        false,
        !super::config::audio_stream_enabled(config),
    )
}

impl<'a> CouchAudio<'a> {
    /// Resolves the stream's choice from its launch, the client's remembered live choice for
    /// the app and the effective `config`, and picks the capture channels from it.
    pub(super) fn start(
        s: &Session,
        config: &Config,
        memory: &'a Memory,
        game_audio: bool,
        muted: bool,
    ) -> Result<Self> {
        let (client, app) = (s.launch.client.uuid.clone(), s.launch.app_id);
        let mut audio = Self::new(
            &s.audio,
            starting_choice(&s.launch, config, memory),
            usize::from(s.config.audio_channels),
            game_audio,
            muted,
        )?;
        audio.memory = Some((memory, client, app));
        audio.options = s.launch.options.remaining.clone();
        audio.private_game = crate::gamescope::held(&s.launch);
        Ok(audio)
    }

    fn new(
        controls: &Controls,
        start: Settings,
        client_channels: usize,
        game_audio: bool,
        muted: bool,
    ) -> Result<Self> {
        controls.start(start);
        // A live change made before the audio thread started counts.
        let capture_channels = Conditions::capture_channels(
            controls.settings(start),
            client_channels,
            game_audio,
            muted,
        );
        if capture_channels != client_channels {
            tracing::info!(
                capture_channels,
                client_channels,
                "headphone surround captures 8 channels for a stereo client"
            );
        }
        Ok(Self {
            start,
            memory: None,
            options: Default::default(),
            remembered: Live::default(),
            conditions: Conditions {
                client_channels,
                game_audio,
                muted,
                capture_channels,
                source_surround: None,
                stereo_game: false,
            },
            chain: Chain::new(capture_channels, client_channels)?,
            report: Report::default(),
            private_game: false,
            source: None,
        })
    }

    /// The channels the sink, the route and the capture are opened with.
    pub(super) fn capture_channels(&self) -> usize {
        self.chain.capture_channels()
    }

    /// A silent packet of `frames`, in capture channels like the packets `collect` returns:
    /// Opus refuses a packet of the wrong size and the audio thread ends.
    pub(super) fn silence(&self, frames: usize) -> Vec<f32> {
        vec![0.; frames * self.capture_channels()]
    }

    /// The open capture's endpoint channels and speaker mask (`Loopback::source`).
    pub(super) fn set_source(&mut self, source: (usize, u32)) -> Result<()> {
        if self.source != Some(source) {
            self.chain.set_source(source.0, source.1)?;
            self.source = Some(source);
            self.conditions.source_surround = self.chain.source_surround();
            self.conditions.stereo_game = self.private_game && source.0 == 2;
        }
        Ok(())
    }

    /// Turns one packet of capture channels into the client's, with the settings as they are
    /// now; inactive reasons become session warnings.
    #[cfg(test)]
    pub(super) fn process(
        &mut self,
        controls: &Controls,
        warnings: &Warnings,
        packet: &mut Vec<f32>,
    ) {
        self.process_with_party(controls, warnings, packet, None);
    }

    /// Turns one packet of capture channels into the client's, with the settings as they are
    /// now, additionally applying lock-free Couch Party Audio mixing and voice ducking when
    /// `party` is active (0.00 ms bypass when inactive); inactive reasons become session warnings.
    pub(super) fn process_with_party(
        &mut self,
        controls: &Controls,
        warnings: &Warnings,
        packet: &mut Vec<f32>,
        party: Option<(
            &audio_dsp::party::PartyControls,
            &audio_dsp::party::PartyVoiceBus,
        )>,
    ) {
        let settings = controls.settings(self.start);
        self.report.update(
            controls,
            warnings,
            &self.conditions,
            settings,
            &mut self.chain,
        );
        self.chain.process_with_party(packet, settings, party);
        let live = controls.live();
        if live != self.remembered {
            if let Some((memory, client, app)) = &self.memory {
                memory.remember(client, *app, live.worth_remembering(&self.options));
            }
            self.remembered = live;
        }
    }
}

#[cfg(test)]
mod tests;
