//! JNI for the Steam Controller (2026) decisions the Android drivers share with desktop Nightjar
//! (`nightjar_policy::sc26_hid`).

use jni::JNIEnv;
use jni::objects::JClass;
use jni::sys::{jboolean, jint};
use nightjar_policy::sc26_hid::is_host_setting_reserved;

use crate::policy::jbool;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_sc26HostSettingReserved(
    _: JNIEnv,
    _: JClass,
    setting_id: jint,
) -> jboolean {
    jbool(u8::try_from(setting_id).is_ok_and(is_host_setting_reserved))
}
