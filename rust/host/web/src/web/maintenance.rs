//! Host update and lifecycle API handlers.

use butterpollo_stream::state::Shared;
use serde_json::{Value, json};

pub(super) fn handle(h: &Shared, method: &str, path: &str, data: &Value) -> anyhow::Result<Value> {
    Ok(match (method, path) {
        ("GET", "/api/updates") => butterpollo_stream::updater::status(h),
        ("POST", "/api/updates/install") => {
            butterpollo_stream::updater::queue(h, false, false, None)?;
            json!({"status":true})
        }
        ("POST", "/api/updates/install_now") => {
            if data.get("if_idle").and_then(Value::as_bool) == Some(true) {
                butterpollo_stream::updater::queue_if_idle(h)?;
            } else {
                butterpollo_stream::updater::queue(h, false, true, None)?;
            }
            json!({"status":true})
        }
        ("POST", "/api/updates/cancel") => {
            butterpollo_stream::updater::cancel(h)?;
            json!({"status":true})
        }
        ("POST", "/api/updates/check") => {
            butterpollo_stream::maintenance::trigger_update(h);
            json!({"status":true})
        }
        // Both would leave the USB driver's installation to itself.
        ("POST", "/api/restart" | "/api/quit") if h.usb_setup.running() => {
            anyhow::bail!(butterpollo_stream::usb_setup::RUNNING)
        }
        ("POST", "/api/restart") => {
            tracing::info!("host restart requested from the administration console");
            h.request_stop("console_restart", true);
            json!({"status":true})
        }
        ("POST", "/api/quit") => {
            tracing::info!("host shutdown requested from the administration console");
            h.request_stop("console_quit", false);
            json!({"status":true})
        }
        _ => return Err(anyhow::anyhow!("unknown API endpoint")),
    })
}
