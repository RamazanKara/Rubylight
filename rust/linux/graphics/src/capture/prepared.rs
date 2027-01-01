//! Prepare the selected video device while the client and host agree on stream settings.
//! The launch owns one VA display until its encoder takes it or the launch ends. Neither
//! another launch nor a late worker can leave one in the next stream's place.
use crate::encoder;
use butterpollo_config::config::Config;
use rubylight_linux_encode::Vaapi;
use std::{
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

static READY: Mutex<(u64, Option<Vaapi>)> = Mutex::new((0, None));

pub struct Preparing(mpsc::Receiver<()>);
impl Preparing {
    pub fn wait(&self, limit: Duration, stop: &dyn Fn() -> bool) -> bool {
        let began = Instant::now();
        while !stop() {
            let Some(left) = limit.checked_sub(began.elapsed()) else {
                return false;
            };
            if self.0.recv_timeout(left.min(Duration::from_millis(50)))
                != Err(mpsc::RecvTimeoutError::Timeout)
            {
                break;
            }
        }
        true
    }
}

pub fn prepare(
    _output: &str,
    config: &Config,
    hdr: bool,
    done: impl FnOnce(Instant, Duration) + Send + 'static,
) -> Preparing {
    let (making, ready) = mpsc::channel();
    let generation = advance();
    if !encoder::software(config) && crate::device_loss::DeviceLost::selected(config).is_none() {
        encoder::apply_gpu_priority(config);
        let adapter = config.get("adapter_name", "").to_owned();
        let pnp_id = config.get("adapter_pnp_id", "").to_owned();
        let setting = config.get("encoder", "auto").to_owned();
        let result = std::thread::Builder::new()
            .name("encoder-prepare".into())
            .spawn(move || {
                let began = Instant::now();
                match encoder::prepare(&adapter, &pnp_id, &setting, hdr) {
                    Ok(Some(device)) => {
                        let mut state = READY.lock().unwrap_or_else(|e| e.into_inner());
                        if state.0 == generation {
                            state.1 = Some(device);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::debug!(error = %format!("{error:#}"), "GPU not prepared")
                    }
                }
                done(began, began.elapsed());
                drop(making);
            });
        if let Err(error) = result {
            tracing::debug!(%error, "GPU not prepared");
        }
    }
    Preparing(ready)
}

fn retire() -> (u64, Option<Vaapi>) {
    let mut state = READY.lock().unwrap_or_else(|e| e.into_inner());
    state.0 = state.0.wrapping_add(1);
    let old = state.1.take();
    let generation = state.0;
    drop(state);
    (generation, old)
}
fn advance() -> u64 {
    retire().0
}

/// Never hold up logind's wake signal inside a driver's destructor.
pub(crate) fn power_change() {
    if let (_, Some(old)) = retire() {
        std::thread::spawn(move || drop(old));
    }
}

pub fn release() {
    advance();
}

pub(crate) fn take(node: &str) -> Option<Vaapi> {
    let mut state = READY.lock().unwrap_or_else(|e| e.into_inner());
    state.1.take_if(|device| device.node() == node)
}
