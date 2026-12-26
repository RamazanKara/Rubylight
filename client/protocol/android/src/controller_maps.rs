//! A PC's and a game's controller remaps over the main ones, for the Android app: the same rule
//! desktop Nightjar uses (`nightjar_policy::controller::map_layers`). One JSON request in, one JSON
//! answer out (`map_layers::json::call`).

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

use crate::native_api;

pub fn call(request: Option<&str>) -> String {
    match request {
        Some(request) => nightjar_policy::controller::map_layers::json::call(request),
        None => serde_json::json!({"error": "invalid", "detail": "the request is not a string"})
            .to_string(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_controllerMapLayers(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = native_api::string(&mut env, &request);
    match env.new_string(call(request.as_deref())) {
        Ok(answer) => answer.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Android's key codes: A is X in the main mapping and itself again in the game.
    #[test]
    fn answers_with_each_control_and_its_layer() {
        let request = r#"{"layers":[{"b96":99,"b97":100},{},{"b96":"own"}]}"#;
        let answer: serde_json::Value = serde_json::from_str(&call(Some(request))).unwrap();
        assert_eq!(
            answer,
            serde_json::json!({"controls": {
                "b96": {"to": "own", "layer": 2},
                "b97": {"to": 100, "layer": 0},
            }})
        );
        let answer: serde_json::Value = serde_json::from_str(&call(None)).unwrap();
        assert_eq!(answer["error"], "invalid");
    }
}
