//! The real `rubylight-mcp --troubleshoot` over stdio against a made-up bridge
//! that holds the real consent guard: nothing before the owner's Allow, nothing
//! after End access, and no other tool in reach.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rubylight_native_api::mcp_ipc::assist::{AssistCall, AssistGuard};
use rubylight_native_api::mcp_ipc::{
    McpErrorCode, McpIpcRequest, McpIpcResponse, McpOp, McpProfile, McpResult,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// The program under test. nextest says where it is when the tests run on another PC than the one that built them.
fn program() -> std::ffi::OsString {
    std::env::var_os("NEXTEST_BIN_EXE_rubylight-mcp")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_rubylight-mcp").into())
}

/// The owner's side: allows a request the second time the assistant looks.
#[derive(Default)]
struct Bridge {
    guard: AssistGuard,
    looks: u32,
    now_ms: u64,
    calls: Vec<&'static str>,
    /// Everything received, to look for what must stay out of the tools' answers.
    tokens: Vec<String>,
}

impl Bridge {
    fn answer(&mut self, request: McpIpcRequest) -> McpIpcResponse {
        let id = request.id;
        let McpOp::Assist { token, call } = request.op else {
            return McpIpcResponse::err(id, McpErrorCode::Unsupported, "not in this test");
        };
        assert_eq!(request.profile, McpProfile::Troubleshoot);
        self.now_ms += 1_000;
        let now = self.now_ms;
        self.calls.push(call.name());
        self.tokens.push(json!(token).as_str().unwrap().to_owned());
        let answer = match call {
            AssistCall::Request { client, reason } => self
                .guard
                .request(&token, &client, &reason, now)
                .map(|status| json!(status)),
            AssistCall::Status => {
                self.looks += 1;
                if self.looks == 2 {
                    let id = self.guard.snapshot(now).pending.unwrap().id;
                    assert!(self.guard.allow(&id, now));
                }
                Ok(json!(self.guard.status(&token, now)))
            }
            other => self
                .guard
                .authorize(&token, &other, now)
                .map(|()| json!({"answered": other.name()})),
        };
        match answer {
            Ok(value) => McpIpcResponse::ok(
                id,
                McpResult::Assist {
                    json: value.to_string(),
                },
            ),
            Err(error) => McpIpcResponse::err(id, error.code, error.message),
        }
    }
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Unpin, bridge: Arc<Mutex<Bridge>>) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    while stream.read_line(&mut line).await.is_ok_and(|read| read > 0) {
        let request: McpIpcRequest = serde_json::from_str(&line).expect("a request");
        line.clear();
        let mut reply = serde_json::to_vec(&bridge.lock().unwrap().answer(request)).unwrap();
        reply.push(b'\n');
        if stream.get_mut().write_all(&reply).await.is_err() {
            return;
        }
    }
}

/// Listens where only this test looks and returns that place.
#[cfg(windows)]
fn listen(bridge: Arc<Mutex<Bridge>>) -> (String, ()) {
    use tokio::net::windows::named_pipe::ServerOptions;
    let path = format!(r"\\.\pipe\rubylight-mcp-test-{}", std::process::id());
    let create = |path: &str| ServerOptions::new().create(path).expect("a pipe");
    let mut pipe = create(&path);
    let name = path.clone();
    tokio::spawn(async move {
        while pipe.connect().await.is_ok() {
            let next = create(&name);
            tokio::spawn(serve(std::mem::replace(&mut pipe, next), bridge.clone()));
        }
    });
    (path, ())
}

/// Listens where only this test looks and returns that place with its folder.
// Unix domain socket on Linux and macOS.
#[cfg(unix)]
fn listen(bridge: Arc<Mutex<Bridge>>) -> (String, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("mcp.sock");
    let listener = tokio::net::UnixListener::bind(&path).expect("a socket");
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, bridge.clone()));
        }
    });
    (path.to_string_lossy().into_owned(), folder)
}

struct Assistant {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    sent: u64,
}

impl Assistant {
    async fn start(socket: &str) -> Self {
        let mut child = Command::new(program())
            .args(["--troubleshoot", "--socket", socket])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("rubylight-mcp");
        let mut assistant = Self {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            _child: child,
            sent: 0,
        };
        let hello = json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "Test assistant", "version": "1"},
        });
        assistant.ask("initialize", hello).await;
        assistant
            .send(json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}))
            .await;
        assistant
    }

    async fn send(&mut self, message: Value) {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .expect("the request goes out");
    }

    async fn ask(&mut self, method: &str, params: Value) -> Value {
        self.sent += 1;
        let id = self.sent;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(20), self.stdout.read_line(&mut line))
            .await
            .expect("an answer in time")
            .expect("an answer");
        let answer: Value = serde_json::from_str(&line).expect("JSON");
        assert_eq!(answer["id"], id, "{answer}");
        answer["result"].clone()
    }

    /// The tool's text and whether it failed.
    async fn tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let result = self
            .ask("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"] == true,
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assistant_reads_only_between_allow_and_end() {
    let bridge = Arc::new(Mutex::new(Bridge {
        guard: AssistGuard::new(true),
        ..Bridge::default()
    }));
    let (socket, _folder) = listen(bridge.clone());
    let mut assistant = Assistant::start(&socket).await;

    let tools = assistant.ask("tools/list", json!({})).await;
    let mut tools: Vec<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    tools.sort();
    assert_eq!(
        tools,
        [
            "access_status",
            "overview",
            "proposal_status",
            "propose_settings",
            "read_logs",
            "read_settings",
            "recent_streams",
            "request_access",
            "stream_doctor",
            "stream_watch",
        ]
    );

    let (text, failed) = assistant.tool("stream_doctor", json!({})).await;
    assert!(failed && text.contains("request_access"), "{text}");

    let reason = json!({"reason": "The stream on the TV stutters"});
    let (text, failed) = assistant.tool("request_access", reason).await;
    assert!(!failed && text.contains("Access granted"), "{text}");
    let (text, failed) = assistant.tool("stream_doctor", json!({})).await;
    assert!(!failed && text.contains("doctor"), "{text}");

    // The access alone covers neither the log nor suggestions.
    let (text, failed) = assistant.tool("read_logs", json!({})).await;
    assert!(failed, "{text}");
    assert!(!text.contains("answered"), "{text}");
    {
        let mut bridge = bridge.lock().unwrap();
        let now = bridge.now_ms;
        let grant = bridge.guard.snapshot(now).grant.unwrap();
        assert_eq!(grant.client, "Test assistant");
        assert!(bridge.guard.end(now));
    }
    let (text, failed) = assistant.tool("overview", json!({})).await;
    assert!(failed, "{text}");
    assert!(!text.contains("answered"), "{text}");

    let bridge = bridge.lock().unwrap();
    assert!(bridge.calls.contains(&"doctor"));
    // One secret for the whole session, and never in what the model reads.
    assert!(bridge.tokens.windows(2).all(|pair| pair[0] == pair[1]));
    assert!(!text.contains(&bridge.tokens[0]));
}
