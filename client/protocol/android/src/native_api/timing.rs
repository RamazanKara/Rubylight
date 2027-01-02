//! Start on a paired background request. All subsequent menu operations
//! address only the live session, never an endpoint supplied by the UI.
use super::{JClass, JNIEnv, JString, jstring, ok, string};
use crate::engine;
use nightjar_core::http::HostClient;
use nightjar_core::timing::{Event, Press};
use serde_json::json;

pub(super) fn connect(client: &HostClient) -> String {
    let Some(report) = engine::with_session(None, |s| Some(s.timing(tap()))) else {
        return ok(Ok(json!({})));
    };
    report.connect(client, None);
    ok(Ok(json!({})))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarSessionJni_timingReport(
    mut env: JNIEnv,
    class: JClass,
    command: JString,
    cache: JString,
) -> jstring {
    bind_generation_callback(&mut env, &class);
    let reply = (|| {
        let report = engine::with_session(None, |s| Some(s.timing(tap())))?;
        let command = string(&mut env, &command)?;
        let value = match command.as_str() {
            "local" => {
                report.local();
                return None;
            }
            "background" => {
                report.stop_for_background();
                return None;
            }
            "end" => {
                report.end();
                return None;
            }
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

use jni::sys::{jint, jlong};
use nightjar_core::timing::{Sample, Tap};
use std::sync::{Arc, OnceLock};

// One foreground Android decoder. No session mutex, JNI object construction,
// string conversion or lookup in the decoder and presentation callbacks.
static TAP: OnceLock<Arc<Tap>> = OnceLock::new();
static CALLBACK: OnceLock<(jni::JavaVM, jni::objects::GlobalRef)> = OnceLock::new();
fn tap() -> &'static Arc<Tap> {
    TAP.get_or_init(Default::default)
}
fn bind_generation_callback(env: &mut JNIEnv, class: &JClass) {
    if CALLBACK.get().is_some() {
        return;
    }
    if let (Ok(vm), Ok(global)) = (env.get_java_vm(), env.new_global_ref(class))
        && CALLBACK.set((vm, global)).is_ok()
    {
        tap().set_on_change(Arc::new(|token| {
            if let Some((vm, cls)) = CALLBACK.get()
                && let Ok(mut env) = vm.attach_current_thread()
            {
                let _ = env.call_static_method(
                    <&JClass>::from(cls.as_obj()),
                    "onTimingGeneration",
                    "(J)V",
                    &[jni::objects::JValue::Long(token as jlong)],
                );
            }
        }));
    }
}
pub(crate) fn exchange(client: u64, host_in: u64, host_out: u64, recv: u64) {
    if let Some(tap) = TAP.get()
        && tap.enabled()
    {
        tap.exchange(
            client,
            host_in,
            host_out,
            recv,
            (crate::renderers::session_to_monotonic_offset_ns() / 1000).max(0) as u64,
        );
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarSessionJni_timingGeneration(
    mut env: JNIEnv,
    class: JClass,
) -> jlong {
    bind_generation_callback(&mut env, &class);
    tap().generation() as jlong
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarSessionJni_timingFrame(
    _: JNIEnv,
    _: JClass,
    token: jlong,
    wire: jint,
    receive: jlong,
    enqueue: jlong,
    input: jlong,
    output: jlong,
    target: jlong,
    release: jlong,
    handoff: jlong,
    screen: jlong,
    queue: jint,
    reason: jint,
) {
    if let Some(tap) = TAP.get() {
        tap.picture_for(token as u64, || {
            let base = crate::renderers::session_to_monotonic_offset_ns();
            let us = |ns: i64| {
                if ns > 0 && ns > base {
                    (ns.saturating_sub(base) / 1000) as u64
                } else {
                    0
                }
            };
            Sample {
                wire: wire as u32,
                first_packet: us(receive),
                assembled: us(enqueue),
                input: us(input),
                output: us(output),
                target: us(target),
                release: us(release),
                handoff: us(handoff),
                render: us(screen),
                queue: u16::try_from(queue).ok(),
                drop_reason: reason as u8,
                ..Default::default()
            }
        });
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarSessionJni_timingSecond(
    _: JNIEnv,
    _: JClass,
    token: jlong,
    rate: jint,
    received: jint,
    shown: jint,
    late: jint,
    jitter: jint,
    thermal: jint,
    kbps: jint,
) {
    if let Some(tap) = TAP.get()
        && tap.generation() == token as u64
    {
        let known = |n: i32| (n >= 0).then_some(i64::from(n));
        tap.second(|| nightjar_core::http::native_api::timing_report::Second {
            rate_mhz: known(rate),
            received: known(received),
            shown: known(shown),
            late: known(late),
            jitter_us: known(jitter),
            thermal: known(thermal),
            kbps: known(kbps),
            ..Default::default()
        });
    }
}
