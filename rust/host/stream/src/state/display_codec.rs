//! A paired device or game can use a different display from the one
//! whose codecs the host advertised. Check the requested profile before PLAY.

use super::{Host, Launch};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    codec_support::Codec, display_policy::use_render_gpu, encoder_start::Gpu, rtsp::Negotiated,
};
use butterpollo_win_display::display;
use butterpollo_win_graphics::{
    capture,
    encoder::{Encoder, NotOnThisGpu, SharedDevice, SizeTooLarge},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(PartialEq, Eq)]
struct Profile {
    gpu: Gpu,
    codec: Codec,
    size: (u32, u32),
    rate: u32,
}

#[derive(Default)]
pub(super) struct DisplayCodecs {
    /// Follow the probe that published the offer, even after a save or a
    /// driver missed by the bounded startup check.
    render: AtomicBool,
    scheduled: AtomicBool,
    last: Mutex<Option<Profile>>,
}

impl DisplayCodecs {
    pub(super) fn publish(&self, render: bool) {
        self.render.store(render, Ordering::Release);
        self.scheduled.store(false, Ordering::Release);
        self.last.lock().unwrap().take();
    }

    pub(super) fn rendered(&self) -> bool {
        self.render.load(Ordering::Acquire)
    }

    fn changed(&self, config: &Config, virtual_mode: bool) -> bool {
        self.rendered() != use_render_gpu(config, true, Some(virtual_mode), || false)
    }
}

fn configured(config: &Config) -> bool {
    use_render_gpu(config, true, None, || true)
}

/// Whether the PC has different graphics cards. Windows lists a card a second time, with another
/// local ID, for the virtual display it draws. Two cards of one model offer the same codecs.
fn several_cards(gpus: &[capture::Gpu]) -> bool {
    let model = |gpu: &capture::Gpu| (gpu.vendor, gpu.device, gpu.name.clone());
    gpus.windows(2)
        .any(|pair| model(&pair[0]) != model(&pair[1]))
}

pub(crate) fn prepared_output(launch: &Launch) -> Option<(bool, String)> {
    let preparing = launch.preparation.lock().unwrap();
    let prepared = preparing.as_ref()?.prepared();
    Some((
        prepared.on_virtual_display(),
        prepared.display.prepared_display_target().0,
    ))
}

fn refusal(codec: Codec, error: anyhow::Error) -> Option<String> {
    if error.is::<SizeTooLarge>() {
        return Some(format!("{error:#}"));
    }
    if error.is::<NotOnThisGpu>() {
        return Some(format!(
            "{} is unavailable on the graphics card for this display. Choose another codec on this device or use the PC's default display setting. {error:#}",
            codec.label()
        ));
    }
    // A dock or driver can disappear during the check. The real start
    // retries capture and has the actionable error if recovery fails.
    tracing::info!(error = %format!("{error:#}"), "display codec check inconclusive");
    None
}

fn probe_options(config: &Config, virtual_mode: bool, output: String) -> Config {
    let mut selected = crate::win_bridge::probe_config(config, Some(virtual_mode)).into_owned();
    selected.values.insert("output_name".into(), output);
    // Match startup. Neither an opt-in map nor long-term references
    // should blacklist the underlying codec if the driver crashes.
    selected.values.remove("encoder_focus");
    selected.values.remove("amd_ltr_frames");
    selected
}

impl Host {
    fn schedule_display_probe(self: &Arc<Self>) {
        if !self.display_codecs.scheduled.swap(true, Ordering::AcqRel) {
            self.probe_when_idle();
        }
    }

    pub(super) fn check_saved_display(self: &Arc<Self>, before: &Config) {
        if display::virtual_display_os()
            && configured(before) != configured(&self.config.read().unwrap())
            && capture::gpus().is_ok_and(|gpus| several_cards(&gpus))
        {
            self.schedule_display_probe();
        }
    }

    pub(crate) async fn display_codec_refusal(
        self: &Arc<Self>,
        launch: &Launch,
        config: &Config,
        stream: &Negotiated,
    ) -> Result<Option<String>> {
        // The reconnect harness supplies encoded pictures and no real
        // display. Never ask a graphics driver to probe that fixture.
        #[cfg(any(test, feature = "test-support"))]
        if self.reconnect_fixture().is_some() {
            return Ok(None);
        }
        if stream.codec > 2
            || stream.chroma_packing != 0
            || launch.role == butterpollo_session::session::Role::InputOnly
            || !display::virtual_display_os()
        {
            return Ok(None);
        }
        let Some((virtual_mode, output)) = prepared_output(launch) else {
            return Ok(None);
        };
        if !self.display_codecs.changed(config, virtual_mode) {
            return Ok(None);
        }
        let host = self.clone();
        let (config, requested) = (config.clone(), stream.clone());
        let native = launch.transport == butterpollo_session::session::Transport::Native;
        let result = tokio::task::spawn_blocking(move || {
            // Never queue a one-card launch behind an optional hardware probe.
            if !several_cards(&capture::gpus()?) {
                return Ok(());
            }
            if virtual_mode && configured(&host.config.read().unwrap()) {
                // A late driver can change the offer on a multi-card PC.
                host.schedule_display_probe();
            }
            let selected = probe_options(&config, virtual_mode, output);
            butterpollo_win_io::input::on_input_desktop(|| {
                host.announce_on(&selected, &requested, native, |cfg, stream, stop| {
                    host.check_display_codec(cfg, stream, stop)
                })
            })
        })
        .await;
        // The probe may take seconds. Renew the lease and reject an obsolete launch.
        self.sessions.lock().unwrap().claim(&launch.id)?;
        let error = match result {
            Ok(Ok(())) => return Ok(None),
            Ok(Err(error)) => error,
            Err(error) => error.into(),
        };
        Ok(refusal(
            Codec::new(stream.codec, stream.ten_bit(), stream.yuv444),
            error,
        ))
    }

    fn check_display_codec(
        &self,
        config: &Config,
        stream: &Negotiated,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if stop() || crate::win_bridge::encoder_stopped(config) {
            return Ok(());
        }
        let _com = capture::ComGuard::new()?;
        let output = config.get("output_name", "");
        let mut device = SharedDevice::default();
        let gpu = device.next_gpu(output, config)?;
        if gpu == self.encoder_starts.checked() {
            return Ok(());
        }
        if self.encoder_starts.left_out(&gpu, stream.codec, false) {
            self.encoder_starts.warn(&gpu, &self.warnings);
            return Err(NotOnThisGpu(format!(
                "This driver previously crashed starting the encoder on {}.",
                gpu.card
            ))
            .into());
        }
        let profile = Profile {
            gpu,
            codec: Codec::new(stream.codec, stream.ten_bit(), stream.yuv444),
            size: (stream.width, stream.height),
            rate: stream.fps_millihz(),
        };
        let cacheable = !profile.gpu.driver.is_empty() && config.get("encoder", "auto") == "auto";
        if stop()
            || (cacheable && self.display_codecs.last.lock().unwrap().as_ref() == Some(&profile))
        {
            return Ok(());
        }
        let _start = self.encoder_starts.begin(&profile.gpu, stream.codec, false);
        Encoder::new_checking(stream, output, config, &mut device)?;
        if cacheable {
            *self.display_codecs.last.lock().unwrap() = Some(profile);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_recheck_counts_a_card_listed_twice_once() {
        let gpu = |name: &str, vendor, device, luid| capture::Gpu {
            name: name.into(),
            vendor,
            dedicated_memory: 0,
            device,
            luid: (luid, 0),
            pnp_id: None,
            preference: None,
        };
        let card = |luid| gpu("AMD Radeon RX 7900 XT", 0x1002, 0x744c, luid);
        assert!(!several_cards(&[]));
        assert!(!several_cards(&[card(1)]));
        // As Windows lists it beside the virtual display's driver.
        assert!(!several_cards(&[card(2), card(1)]));
        let chip = gpu("AMD Radeon(TM) Graphics", 0x1002, 0x164e, 3);
        assert!(several_cards(&[card(2), card(1), chip]));
    }

    #[test]
    fn display_override_compares_with_the_published_probe_even_after_a_save() {
        let default = Config::default();
        let physical = Config::parse("virtual_display_mode=disabled").unwrap();
        let duplication = Config::parse("capture=ddx").unwrap();
        let probes = DisplayCodecs::default();
        probes.publish(true);
        assert!(configured(&default));
        assert!(!configured(&physical));
        assert!(!configured(&duplication));
        assert!(!probes.changed(&default, true));
        assert!(probes.changed(&physical, false));
        assert!(probes.changed(&duplication, true));
        probes.publish(false);
        assert!(!probes.changed(&physical, false));
        assert!(probes.changed(&default, true));
        let pinned = Config::parse("adapter_name=Radeon").unwrap();
        assert!(!probes.changed(&pinned, true));
    }

    #[test]
    fn display_override_defers_driver_recovery_and_never_tries_focus() {
        let av1 = Codec::new(2, false, false);
        assert!(refusal(av1, anyhow::anyhow!("adapter not found")).is_none());
        assert!(
            refusal(av1, NotOnThisGpu("no AV1".into()).into())
                .unwrap()
                .contains("AV1")
        );
        let size = SizeTooLarge {
            encoder: "AMF",
            width: 8192,
            height: 8192,
            max: None,
        };
        assert!(
            refusal(av1, size.into())
                .unwrap()
                .contains("lower resolution")
        );
        let config = Config::parse("encoder_focus=on\namd_ltr_frames=true").unwrap();
        let selected = probe_options(&config, false, "DISPLAY1".into());
        for key in ["encoder_focus", "amd_ltr_frames"] {
            assert!(config.values.contains_key(key));
            assert!(!selected.values.contains_key(key));
        }
    }
}
