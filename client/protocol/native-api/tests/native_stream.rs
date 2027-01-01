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
    let plan = r#"{"revision":0,"pictures":[{"id":5,"source":{"kind":"display"},"width":1280,"height":720,"rate_millihz":59940,"bitrate_kbps":12000,"codec":2,"bits":8,"chroma":1,"hdr":0,"vrr":false,"full_range":false}],"sounds":[{"id":9,"source":{"kind":"mix"},"codec":1,"channels":2,"packet_ms":5,"high_quality":false,"pcm_rate_hz":0,"pcm_bits":0}],"microphone":false}"#;
    let launch = bytes::<Launch>(&format!(r#"{{"app_id":42,"plan":{plan}}}"#));
    assert_eq!(launch.plan.pictures[0].rate_millihz, 59940);
    let id = bytes::<Attachment>(attachment);
    let plan = plan.replacen(":0", ":1", 1);
    let change = bytes::<PlanRequest>(&format!(r#"{{"attachment":{attachment},"plan":{plan}}}"#));
    let tracks = r#"{"pictures":[{"entry":5,"track":{"id":1,"epoch":1},"surface":1,"transform":1}],"sounds":[{"entry":9,"track":{"id":2,"epoch":1},"format":1}],"microphone":null}"#;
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

#[test]
fn native_stream_warning_count_and_utf8_bytes_are_bounded() {
    let warning = Warning {
        code: "x".repeat(64),
        message: "é".repeat(256),
    };
    let mut answer = Answer {
        warnings: vec![warning.clone(); 16],
        ..Default::default()
    };
    let read = |a: &Answer| serde_json::from_slice::<Answer>(&serde_json::to_vec(a).unwrap());
    assert_eq!(read(&answer).unwrap(), answer);
    answer.warnings.push(warning);
    assert!(read(&answer).is_err());
    answer.warnings.truncate(1);
    answer.warnings[0].code.push('x');
    assert!(read(&answer).is_err());
    answer.warnings[0].code.pop();
    answer.warnings[0].message.push('x');
    assert!(read(&answer).is_err());
}

#[test]
fn native_stream_list_limits_and_unknown_source() {
    let mut plan = Plan {
        pictures: vec![Picture::default(); 8],
        sounds: vec![Sound::default(); 16],
        ..Plan::default()
    };
    let read = |plan: &Plan| serde_json::from_slice::<Plan>(&serde_json::to_vec(plan).unwrap());
    assert_eq!(read(&plan).unwrap(), plan);
    plan.pictures.push(Picture::default());
    assert!(read(&plan).is_err());
    plan.pictures.pop();
    plan.sounds.push(Sound::default());
    assert!(read(&plan).is_err());
    assert_eq!(
        serde_json::from_str::<PictureSource>(r#"{"kind":"window","id":9}"#).unwrap(),
        PictureSource::Unknown
    );
    assert_eq!(
        serde_json::from_str::<SoundSource>(r#"{"kind":"program","id":9}"#).unwrap(),
        SoundSource::Unknown
    );
}
