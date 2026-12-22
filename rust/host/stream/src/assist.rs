//! What the host hands to AI troubleshooting ([`butterpollo_session::assist`]),
//! read from what it already measures: nothing here samples, probes or waits
//! for a stream. Names stay in; the service takes them out of every answer.
use crate::{
    host_warnings, maintenance,
    mcp_bridge::save_config,
    state::{Host, Session, Shared},
};
use butterpollo_config::config::Config;
use butterpollo_session::{
    assist::{
        self, App, AssistHost, Device, Display, Gpu, Pc, Service,
        measured::Live,
        proposals::{Refusal, Step},
    },
    device_overrides,
    log_redact::Redactor,
    mcp_bridge::unix_time_ms,
    session::Role,
    session_history::Entry,
    state::Client,
};
use rubylight_native_api::mcp_ipc::{McpErrorCode, McpIpcError};
use serde_json::{Map, Value};
use std::sync::{Arc, PoisonError, atomic::Ordering};

/// The setting that turns AI troubleshooting on.
pub const SETTING: &str = "mcp_troubleshooting_enabled";

/// Whether the owner turned AI troubleshooting on.
pub fn enabled(config: &Config) -> bool {
    config.boolean(SETTING, false)
}

/// The service over `host`, as its setting stands.
pub(crate) fn service(host: &Shared) -> Service {
    let on = enabled(&host.config.read().unwrap_or_else(PoisonError::into_inner));
    Service::new(Arc::new(Facts(host.clone())), on)
}

/// The filter that takes names, addresses, paths and identifiers out of a text.
pub(crate) fn names(host: &Shared) -> assist::Names {
    assist::names(&Facts(host.clone()))
}

struct Facts(Shared);

impl Facts {
    fn config_now(&self) -> Config {
        self.0
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn sessions(&self) -> Vec<Arc<Session>> {
        let sessions = self
            .0
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        sessions
            .active
            .values()
            .filter(|session| !session.stopping() && session.launch.role == Role::Stream)
            .cloned()
            .collect()
    }

    /// The console's hardware list. Without one it is read now, but never while
    /// a stream runs: listing the graphics cards can hold up a picture.
    fn hardware(&self) -> (Option<Vec<Gpu>>, Option<Vec<Display>>) {
        let cached = {
            let metadata = self
                .0
                .metadata
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            metadata.as_ref().map(|(_, value)| value.clone())
        };
        let value = match cached {
            Some(value) => value,
            None if !self.sessions().is_empty() => return (None, None),
            None => {
                let Ok(_com) = butterpollo_win_graphics::capture::ComGuard::new() else {
                    return (None, None);
                };
                serde_json::json!({
                    "gpus": butterpollo_win_graphics::capture::gpus().ok(),
                    "displays": butterpollo_win_graphics::capture::displays().ok(),
                })
            }
        };
        let whole = |value: &Value| {
            value
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .unwrap_or(0)
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let gpus = value["gpus"].as_array().map(|list| {
            list.iter()
                .map(|gpu| Gpu {
                    name: text(&gpu["name"]),
                    memory_mb: gpu["dedicated_memory"].as_u64().unwrap_or(0) / (1024 * 1024),
                })
                .collect()
        });
        let displays = value["displays"].as_array().map(|list| {
            list.iter()
                .map(|display| Display {
                    name: text(&display["friendly_name"]),
                    width: whole(&display["width"]),
                    height: whole(&display["height"]),
                    main: display["primary"].as_bool().unwrap_or(false),
                })
                .collect()
        });
        (gpus, displays)
    }
}

impl AssistHost for Facts {
    fn pc(&self) -> Pc {
        let h: &Host = &self.0;
        let codecs = h.codecs.load(Ordering::Acquire);
        let (gpus, displays) = self.hardware();
        Pc {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            encoder: if h.probing_codecs.load(Ordering::Acquire) {
                "checking"
            } else if codecs == 0 {
                "failed"
            } else {
                "ready"
            },
            // The bits `/api/metadata` reports.
            codecs: [
                (1, "h264"),
                (0x100, "hevc"),
                (0x10000, "av1"),
                (0x80_0000, "pyrowave"),
            ]
            .into_iter()
            .filter(|(bit, _)| codecs & bit != 0)
            .map(|(_, name)| name)
            .collect(),
            gpus,
            displays,
            virtual_display: butterpollo_win_display::display::virtual_display_available(),
            warnings: host_warnings::visible(&h.directory, &h.warnings),
        }
    }

    fn devices(&self) -> Vec<Device> {
        let agents = self
            .0
            .client_agents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let paired = self.0.paired.read().unwrap_or_else(PoisonError::into_inner);
        paired
            .clients
            .iter()
            .map(|client| Device {
                uuid: client.uuid.clone(),
                name: client.name.clone(),
                agent: agents.get(&client.uuid).cloned(),
                settings: overrides(client),
            })
            .collect()
    }

    fn apps(&self) -> Vec<App> {
        let apps = self.0.apps.read().unwrap_or_else(PoisonError::into_inner);
        apps.iter()
            .map(|app| App {
                id: app.id(),
                name: app.name.clone(),
                settings: own_settings(app.extra.get(device_overrides::CONFIG))
                    .chain(
                        app.extra
                            .get(device_overrides::SETTING)
                            .and_then(Value::as_object)
                            .into_iter()
                            .flat_map(Map::values)
                            .flat_map(|block| own_settings(block.get(device_overrides::CONFIG))),
                    )
                    .collect(),
            })
            .collect()
    }

    fn live(&self) -> Vec<Live> {
        self.sessions()
            .iter()
            .map(|session| Live {
                app_id: session.launch.app_id,
                info: session.info(),
                requested_bitrate_kbps: session.config.bitrate_kbps,
            })
            .collect()
    }

    fn history(&self) -> Vec<Entry> {
        self.0.session_history.entries()
    }

    fn config(&self) -> Config {
        self.config_now()
    }

    fn log(&self, max_bytes: u64) -> String {
        maintenance::log_end(&maintenance::log_path(&self.0), max_bytes)
    }

    fn redactor(&self) -> Redactor {
        maintenance::people_redactor(&self.0)
    }

    fn now_unix_ms(&self) -> u64 {
        unix_time_ms()
    }

    fn save_host(&self, steps: &[Step]) -> Result<(), Refusal> {
        // The save's own error type carries no refusal.
        let mut refused = None;
        save_config(&self.0, |config| match assist::stepped(config, steps) {
            Ok(next) => Ok((next, ())),
            Err(refusal) => {
                let error = McpIpcError::new(McpErrorCode::Invalid, refusal.to_string());
                refused = Some(refusal);
                Err(error)
            }
        })
        .map_err(|error| refused.unwrap_or(Refusal::Failed(error.message)))?;
        tracing::info!(settings = ?changed(steps), "an AI assistant's proposal was applied or undone by the owner");
        Ok(())
    }

    fn save_device(&self, uuid: &str, steps: &[Step]) -> Result<(), Refusal> {
        let failed = |error: anyhow::Error| Refusal::Failed(format!("{error:#}"));
        {
            let mut state = self
                .0
                .paired
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let mut next = state.clone();
            let client = next
                .clients
                .iter_mut()
                .find(|client| client.uuid == uuid)
                .ok_or(Refusal::Gone)?;
            assist::still_own(&overrides(client), steps)?;
            for step in steps {
                let value = step.next.clone().map_or(Value::Null, Value::String);
                device_overrides::set_client_config_override(client, step.setting, value)
                    .map_err(failed)?;
            }
            next.save(&self.0.paired_path).map_err(failed)?;
            *state = next;
        }
        self.0.notify_webrtc_clients_changed();
        tracing::info!(device = uuid, settings = ?changed(steps), "an AI assistant's proposal was applied or undone by the owner");
        Ok(())
    }
}

/// A paired device's own settings.
fn overrides(client: &Client) -> Map<String, Value> {
    client
        .extra
        .get("config_overrides")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn changed(steps: &[Step]) -> Vec<&'static str> {
    steps.iter().map(|step| step.setting).collect()
}

/// The keys an override map sets; an empty or null value is none of its own.
fn own_settings(overrides: Option<&Value>) -> impl Iterator<Item = String> {
    overrides
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null() && value.as_str() != Some(""))
        .map(|(key, _)| key.clone())
}

#[cfg(test)]
mod tests;
