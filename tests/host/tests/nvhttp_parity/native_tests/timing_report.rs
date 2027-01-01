//! Only a capable, paired foreground owner sees or operates a report.
use super::*;
use rubylight_native_api::timing_report::{CONTROL, Phase, Status};

#[tokio::test]
async fn timing_report_opt_in_owner_and_revoke() {
    let s = Setup::new();
    let caps = |r: Reply| {
        serde_json::from_slice::<Capabilities>(&r.body)
            .unwrap()
            .features
    };
    let feature = rubylight_native_api::feature::TIMING_REPORT.to_owned();
    assert!(!caps(s.get("/capabilities").await).contains(&feature));
    assert!(caps(s.get("/capabilities?timing_v1=1").await).contains(&feature));
    let stream = s.streaming();
    let status =
        include_str!("../../../../../client/protocol/native-api/tests/fixtures/timing_report.json");
    let reply = send(&s.f, true, &s.connection, "POST", CONTROL, None, status).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
    let state: Status = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.stream, stream.launch.id);
    s.host().paired.write().unwrap().clients[0].perm = LIST;
    send(&s.f, true, &s.connection, "POST", CONTROL, None, status)
        .await
        .assert_error(403, "permission_required");
}
