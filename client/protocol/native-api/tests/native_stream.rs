//! Exact request and answer bytes shared by the two ends of native Play.
use rubylight_native_api::stream::*;
use serde::{Serialize, de::DeserializeOwned};

fn bytes<T: Serialize + DeserializeOwned>(json: &str) -> T {
    let v: T = serde_json::from_slice(json.as_bytes()).unwrap();
    assert_eq!(serde_json::to_vec(&v).unwrap(), json.as_bytes());
    v
}

#[test]
fn native_stream_launch_plan_return_and_refusal() {
    let attachment = r#"{"run":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16],"session":23,"id":77,"owner_revision":3}"#;
    let plan = r#"{"revision":0,"picture":{"width":1280,"height":720,"rate_millihz":59940,"bitrate_kbps":12000,"codec":2,"bits":8,"chroma":1,"hdr":0,"vrr":false,"full_range":false},"sound":{"codec":1,"channels":2,"packet_ms":5,"high_quality":false,"pcm_rate_hz":0,"pcm_bits":0},"microphone":false}"#;
    let launch = bytes::<Launch>(&format!(r#"{{"app_id":42,"plan":{plan}}}"#));
    assert_eq!(launch.plan.picture.rate_millihz, 59940);
    let id = bytes::<Attachment>(attachment);
    let plan = plan.replacen(":0", ":1", 1);
    let change = bytes::<PlanRequest>(&format!(r#"{{"attachment":{attachment},"plan":{plan}}}"#));
    let tracks = r#"{"picture":{"id":1,"epoch":1},"sound":{"id":2,"epoch":1},"microphone":null,"surface":1,"transform":1,"format":1}"#;
    let answer = format!(
        r#"{{"attachment":{attachment},"plan":{plan},"tracks":{tracks},"game":null,"desktop":true,"warnings":[]}}"#
    );
    let accepted = bytes::<Answer>(&answer);
    assert_eq!(accepted.attachment, id);
    assert_eq!(accepted.plan, change.plan);
    let refused = bytes::<Refusal>(&format!(
        r#"{{"reason":"would_interrupt","message":"busy","holding":{answer}}}"#
    ));
    assert_eq!(refused.holding.as_deref(), Some(&accepted));
    assert_eq!(
        bytes::<Refusal>(r#"{"reason":"moved","message":"moved to another device"}"#).reason,
        Reason::Moved
    );
    assert!(
        serde_json::from_str::<Launch>(&format!(r#"{{"app_id":42,"plan":{plan},"guest":true}}"#))
            .is_err()
    );
    assert!(serde_json::from_str::<Attachment>(&attachment.replace("77", "4294967296")).is_err());
    assert!(serde_json::from_str::<Plan>(&plan.replace("1280", "65536")).is_err());
    let future: Refusal =
        serde_json::from_str(r#"{"reason":"later","message":"","new":1}"#).unwrap();
    assert_eq!(future.reason, Reason::Unknown);
}
