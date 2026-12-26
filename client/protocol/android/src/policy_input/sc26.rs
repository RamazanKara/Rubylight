//! JNI exports for `nightjar_policy::sc26_hid`.

use jni::JNIEnv;
use jni::objects::JClass;
use jni::sys::jint;
use nightjar_policy::sc26_hid::{STATE_SILENCE_TIMEOUT_MS, state_silence_step};

/// One read of `waited_ms` that brought no state report, after `silent_ms` of them. The new count,
/// or -1 when the controller has been silent for too long and is to be released.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_sc26StateSilenceStep(
    _: JNIEnv,
    _: JClass,
    silent_ms: jint,
    waited_ms: jint,
) -> jint {
    let millis = |value: jint| u32::try_from(value).unwrap_or(0);
    state_silence_step(
        millis(silent_ms),
        millis(waited_ms),
        STATE_SILENCE_TIMEOUT_MS,
    )
    .map_or(-1, |silent_ms| silent_ms as jint)
}
