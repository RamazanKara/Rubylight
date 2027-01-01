//! Start on a paired background request. All subsequent menu operations
//! address only the live session, never an endpoint supplied by the UI.
use super::{JClass, JNIEnv, JString, jstring, ok, string};
use crate::engine;
use nightjar_core::http::HostClient;
use nightjar_core::timing::{Event, Press};
use serde_json::json;

pub(super) fn connect(client: &HostClient) -> String {
    let Some(report) = engine::with_session(None, |s| Some(s.timing())) else {
        return ok(Ok(json!({})));
    };
    ok(client.server_info_https().map(|info| {
        report.connect(client, info.capabilities);
        json!({})
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarSessionJni_timingReport(
    mut env: JNIEnv,
    _: JClass,
    command: JString,
    cache: JString,
) -> jstring {
    let reply = (|| {
        let report = engine::with_session(None, |s| Some(s.timing()))?;
        let command = string(&mut env, &command)?;
        let value = match command.as_str() {
            "view" => serde_json::to_value(report.view()).ok()?,
            "event" => match report.event()? {
                Event::Consent => json!({"event":"consent"}),
                Event::Recording => json!({"event":"recording"}),
                Event::Saved(file) => json!({"event":"share","file":file}),
                Event::Failed => json!({"event":"failed"}),
            },
            "download" => {
                report.save(string(&mut env, &cache)?.into());
                return None;
            }
            _ => {
                let press: Press = serde_json::from_value(json!(command)).ok()?;
                report.press(press);
                return None;
            }
        };
        env.new_string(value.to_string()).ok()
    })();
    reply.map_or(std::ptr::null_mut(), |s| s.into_raw())
}
