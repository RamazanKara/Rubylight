//! Reconnect and membership checks on a real guest socket with a test child session.
use super::*;
use butterpollo_stream::workstation::runtime::{BrowserCommand, BrowserLink, Management};
use butterpollo_webrtc::test_support::Ws;

async fn invited(role: &str) -> (Setup, Arc<Stub>, wire::AttachmentTicket, Value) {
    butterpollo_webrtc::sdp::testing::install_crypto();
    let s = Setup::with(VIEW_BIT);
    let (_failed, stub) = register_stub_with_tracked(&s, true, true);
    grant_owner_control(&s);
    let owner = start_ticket(&s).await;
    let code = issue_browser_code(&s, &owner, 2).await;
    let grant = exchange_browser_ok(&s, &code, "Laptop", role).await;
    let auth = json!({"version":2,"type":"work-authenticate","grant_token":grant["grant_token"],
        "role":role,"generation":grant["generation"]});
    (s, stub, owner, auth)
}

async fn away(s: &Setup, auth: &Value) -> u64 {
    let (addr, server) = spawn_guest_ws_server(s).await;
    let mut ws = Ws::connect_with(addr, "/work/signal", GUEST_WS_HEADERS).await;
    sign_in_browser(&mut ws, auth.clone()).await;
    let reply = ws.expect("work-authenticated").await;
    let link = BrowserLink {
        visit: reply["visit"].as_u64().unwrap(),
        connection: reply["connection"].as_u64().unwrap(),
    };
    s.host()
        .work_runtime
        .get()
        .unwrap()
        .browser(s.host(), BrowserCommand::Close(link))
        .unwrap();
    server.abort();
    link.visit
}

async fn rejected(s: &Setup, auth: Value) {
    let (addr, server) = spawn_guest_ws_server(s).await;
    let mut ws = Ws::connect_with(addr, "/work/signal", GUEST_WS_HEADERS).await;
    sign_in_browser(&mut ws, auth).await;
    ws.closed().await;
    assert_eq!(ws.close_reason.as_deref(), Some("visit-ended"));
    server.abort();
}

#[tokio::test]
async fn paused_controller_can_be_seen_and_removed_before_return() {
    let (s, _, _, auth) = invited("controller").await;
    let visit = away(&s, &auth).await;
    let paired = status_json(&s, &s.connection).await;
    assert_eq!(paired["controller"]["device"], "Laptop");
    assert_eq!(paired["controller"]["away"], true);
    let login = login(&s);
    let status = web(&s, "/api/workstations", None, Some(&login))
        .await
        .json();
    let row = &status["session"]["controller"];
    assert_eq!(row["name"], "Laptop");
    assert_eq!(row["id"], visit.to_string());
    assert_eq!(row["away"], true);
    let cmd = json!({"op":"disconnect_controller", "expected_revision":status["access"]["revision"],
        "generation":status["session"]["generation"]});
    assert_eq!(
        web(&s, "/api/workstations", Some(cmd), Some(&login))
            .await
            .status,
        StatusCode::OK
    );
    rejected(&s, auth).await;
}

#[tokio::test]
async fn paused_viewer_stays_removable_by_visit_in_nightjar_and_console() {
    let (s, _, owner, auth) = invited("viewer").await;
    let visit = away(&s, &auth).await;
    let status = status_json(&s, &s.connection).await;
    assert_eq!(status["viewers"][0]["away"], true);
    let login = login(&s);
    let console = web(&s, "/api/workstations", None, Some(&login))
        .await
        .json();
    assert_eq!(console["session"]["viewers"][0]["away"], true);
    let list = post_json(
        &s,
        &s.connection,
        wire::VIEWERS_PATH,
        request(&owner, 3, json!({"op":"list"})),
    )
    .await
    .json();
    let row = &list["viewers"][0];
    assert_eq!(row["device"], "Laptop");
    assert_eq!(row["visit"], visit);
    assert_eq!(row["away"], true);
    let removed = post_json(
        &s,
        &s.connection,
        wire::VIEWERS_PATH,
        request(&owner, 4, json!({"op":"remove","viewer":visit})),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    rejected(&s, auth).await;
}

#[tokio::test]
async fn continue_here_takes_back_an_away_browser_even_during_grace() {
    let (s, _, owner, auth) = invited("controller").await;
    away(&s, &auth).await;
    let rev = status_revision(&s, &s.connection).await;
    let body = session_body("", 3, owner.generation, rev, json!({"action":"handoff"}));
    let reply = post_json(&s, &s.connection, wire::SESSION_PATH, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json()["ticket"]["role"], "control");
    rejected(&s, auth).await;
}

#[tokio::test]
async fn ending_during_the_question_takes_priority_over_a_refusal() {
    for reason in ["emergency", "unpair", "revoke", "end"] {
        let (s, stub, owner, auth) = invited("controller").await;
        away(&s, &auth).await;
        s.host()
            .work_runtime
            .get()
            .unwrap()
            .browser(s.host(), BrowserCommand::TestLapseControl)
            .unwrap();
        let host = s.host().clone();
        let hold = Arc::new(std::sync::Mutex::new(None));
        let interrupt = hold.clone();
        *stub.during_question.lock().unwrap() = Some(Box::new(move || match reason {
            "emergency" => *interrupt.lock().unwrap() = host.work_access.interrupt(),
            "unpair" => host.paired.write().unwrap().clients.clear(),
            _ => {
                let runtime = host.work_runtime.get().unwrap();
                let status = runtime.management(&host, Management::Status).unwrap();
                let expected_revision = status["access"]["revision"].as_u64().unwrap();
                let op = if reason == "end" {
                    Management::EndSession {
                        expected_revision,
                        generation: owner.generation,
                    }
                } else {
                    Management::RevokeAll { expected_revision }
                };
                runtime.management(&host, op).unwrap();
            }
        }));
        rejected(&s, auth).await;
        assert_eq!(stub.approvals.load(Ordering::Relaxed), 2);
    }
}

#[tokio::test]
async fn a_lan_only_visit_cannot_roam_to_wan() {
    let (mut s, _, _, auth) = invited("viewer").await;
    away(&s, &auth).await;
    s.connection.peer = "203.0.113.8:7890".parse().unwrap();
    rejected(&s, auth).await;
}

#[tokio::test]
async fn controller_proof_cannot_choose_the_viewer_role() {
    let (s, _, _, mut auth) = invited("controller").await;
    auth["role"] = "viewer".into();
    rejected(&s, auth).await;
}

#[tokio::test]
async fn unanswered_guest_challenge_closes_after_three_seconds() {
    let (s, _, _, _) = invited("viewer").await;
    let (addr, server) = spawn_guest_ws_server(&s).await;
    let mut ws = Ws::connect_with(addr, "/work/signal", GUEST_WS_HEADERS).await;
    ws.expect("work-challenge").await;
    tokio::time::timeout(std::time::Duration::from_secs(5), ws.closed())
        .await
        .unwrap();
    server.abort();
}
