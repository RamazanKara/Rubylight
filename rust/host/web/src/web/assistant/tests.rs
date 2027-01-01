//! The owner's clicks over the real bridge and a host fixture: what the console
//! gets, what a click changes, and who may not click.
use super::*;
use crate::test_support::value;
use butterpollo_session::mcp_bridge::unix_time_ms;
use butterpollo_stream::{
    mcp_bridge::{StreamMcpBridge, install_bridge, remove_bridge},
    state::test_support::Fixture,
};
use rubylight_native_api::mcp_ipc::{
    AgentControlAction, AgentGuardConfig, AssistCall, AssistToken, IPC_PROTOCOL_VERSION,
    McpIpcRequest, McpOp, McpResult,
    assist::{AssistChange, TOKEN_CHARS},
};
use std::sync::Arc;

fn bridge(f: &Fixture, computer_use: bool) -> Arc<StreamMcpBridge> {
    let config = AgentGuardConfig {
        enabled: computer_use,
        require_session_approval: true,
        prefer_spectator_virtual_display: false,
        ..Default::default()
    };
    let bridge = Arc::new(StreamMcpBridge::new(Arc::clone(&f.host), config, false));
    bridge.assist().set_enabled(true);
    install_bridge(&f.host, Arc::clone(&bridge));
    bridge
}

fn ask(bridge: &StreamMcpBridge, op: McpOp) -> Result<McpResult, String> {
    let response = bridge.dispatcher().handle_request(
        McpIpcRequest {
            id: 1,
            version: IPC_PROTOCOL_VERSION,
            profile: op.required_profile(),
            op,
        },
        unix_time_ms(),
    );
    response
        .result
        .ok_or_else(|| response.error.unwrap().message)
}

fn assist(bridge: &StreamMcpBridge, call: AssistCall) -> Result<Value, String> {
    let token = AssistToken::new("b".repeat(TOKEN_CHARS));
    match ask(bridge, McpOp::Assist { token, call })? {
        McpResult::Assist { json } => Ok(serde_json::from_str(&json).unwrap()),
        other => panic!("{other:?}"),
    }
}

fn request(bridge: &StreamMcpBridge) {
    let call = AssistCall::Request {
        client: "Claude".into(),
        reason: "stutter".into(),
    };
    assist(bridge, call).unwrap();
}

async fn click(f: &Fixture, body: Value) -> Response {
    handle(
        &f.host,
        Method::POST,
        Bytes::from(serde_json::to_vec(&body).unwrap()),
        false,
    )
    .await
}

#[tokio::test]
async fn without_a_bridge_the_console_reads_off_and_a_click_is_refused() {
    let f = Fixture::new();
    let shown = value(
        handle(&f.host, Method::GET, Bytes::new(), false).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(shown["enabled"], json!(false));
    let refused = click(&f, json!({"action": "allow", "id": "ask-1"})).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_allowed_proposal_changes_the_settings_file_and_undo_takes_it_back() {
    let f = Fixture::new();
    let bridge = bridge(&f, false);
    request(&bridge);
    let shown = value(
        handle(&f.host, Method::GET, Bytes::new(), false).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(shown["pending"]["client"], "Claude");
    let id = shown["pending"]["id"].clone();
    let stale = click(&f, json!({"action": "allow", "id": "ask-99"})).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let shown = value(
        click(&f, json!({"action": "allow", "id": id})).await,
        StatusCode::OK,
    )
    .await;
    assert!(shown["grant"]["remaining_seconds"].as_u64().unwrap() > 3500);

    let id = shown["grant"]["id"].clone();
    assert_eq!(
        shown["grant"]["rights"],
        json!({"log": false, "suggest": false})
    );
    let right = json!({"action": "right", "id": id, "right": "suggest", "on": true});
    let shown = value(click(&f, right).await, StatusCode::OK).await;
    assert_eq!(
        shown["grant"]["rights"],
        json!({"log": false, "suggest": true})
    );

    let overview = assist(&bridge, AssistCall::Overview).unwrap();
    assert_eq!(overview["encoder"]["state"], "ready");
    let change = AssistCall::Propose {
        changes: vec![AssistChange {
            setting: "max_bitrate".into(),
            value: "40000".into(),
            device: None,
        }],
        reason: "less load".into(),
    };
    let proposed = assist(&bridge, change).unwrap()["id"].clone();
    let saved = || std::fs::read_to_string(&f.host.config_path).unwrap_or_default();
    assert!(!saved().contains("40000"));
    click(&f, json!({"action": "apply", "id": proposed})).await;
    assert!(saved().contains("max_bitrate = 40000"), "{}", saved());
    let twice = click(&f, json!({"action": "apply", "id": proposed})).await;
    assert_eq!(twice.status(), StatusCode::CONFLICT);
    let undone = value(
        click(&f, json!({"action": "undo", "id": proposed})).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(undone["proposals"][0]["state"], "undone");
    assert!(!saved().contains("max_bitrate"), "{}", saved());

    value(click(&f, json!({"action": "end"})).await, StatusCode::OK).await;
    assert!(assist(&bridge, AssistCall::Overview).is_err());
    let _ = remove_bridge(&f.host);
}

#[tokio::test]
async fn an_agent_in_control_of_the_mouse_cannot_click_allow_or_apply() {
    let f = Fixture::new();
    let bridge = bridge(&f, true);

    ask(
        &bridge,
        McpOp::AgentControl {
            action: AgentControlAction::RequestControl,
            reason: None,
            limit: None,
        },
    )
    .unwrap();
    let id = bridge
        .dispatcher()
        .pending_request_id(unix_time_ms())
        .unwrap();
    assert!(
        assist(
            &bridge,
            AssistCall::Request {
                client: "test".into(),
                reason: "check".into()
            }
        )
        .is_err()
    );
    bridge
        .dispatcher()
        .approve_local_for_request(&id, unix_time_ms())
        .unwrap();
    assert!(bridge.hud_snapshot(unix_time_ms()).active);
    let refused = click(&f, json!({"action": "allow", "id": "ask-1"})).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    // Button down, then control given up: the release would finish the click.
    ask(
        &bridge,
        McpOp::AgentControl {
            action: AgentControlAction::ReleaseControl,
            reason: None,
            limit: None,
        },
    )
    .unwrap();
    assert!(!bridge.hud_snapshot(unix_time_ms()).active);
    request(&bridge);
    let refused = click(&f, json!({"action": "allow", "id": "ask-1"})).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let right = json!({"action": "right", "id": "ask-1", "right": "log", "on": true});
    let refused = value(click(&f, right).await, StatusCode::CONFLICT).await;
    assert!(refused.to_string().contains("An AI agent"), "{refused}");
    // Saying no is always possible.
    value(
        click(&f, json!({"action": "deny", "id": "ask-1"})).await,
        StatusCode::OK,
    )
    .await;
    let _ = remove_bridge(&f.host);
}

#[tokio::test]
async fn unknown_or_oversized_clicks_are_refused() {
    let f = Fixture::new();
    for body in [
        json!({"action": "allow"}),
        json!({"action": "allow", "id": "ask-1", "minutes": 9999}),
        json!({"action": "format"}),
        json!({"action": "right", "id": "ask-1", "right": "input", "on": true}),
    ] {
        let status = click(&f, body).await.status();
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let large = click(&f, json!({"action": "allow", "id": "x".repeat(MAX_BODY)})).await;
    assert_eq!(large.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
