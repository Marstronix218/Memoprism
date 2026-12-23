use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};
#[test]
fn stdio_lists_tools_while_app_is_closed() {
    let missing = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hushprism-mcp"))
        .args([
            "--socket",
            missing.path().join("missing.sock").to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut send = |value: Value| {
        writeln!(input, "{value}").unwrap();
        input.flush().unwrap();
    };
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test-client","version":"1"}}}),
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let initialized: Value =
            serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
        assert!(initialized["result"]["capabilities"]["tools"].is_object());
        send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
        let tools: Value =
            serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
        let tools = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        for name in ["get_project_context", "report_project_update"] {
            let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert!(tool["description"].as_str().unwrap().len() > 100);
        }
        send(
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_profile","arguments":{}}}),
        );
        let call: Value =
            serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
        assert_eq!(call["result"]["isError"], true);
        assert!(call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("isn't running"));
    }));
    let _ = child.kill();
    let _ = child.wait();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn inline_calls_forward_client_identity_without_initialize() {
    assert_forwarded_identity(true, "0.1.0", "0.1.0");
    assert_forwarded_identity(true, "", "unknown");
}

#[test]
fn legacy_calls_normalize_empty_client_version() {
    assert_forwarded_identity(false, "", "unknown");
}

fn assert_forwarded_identity(inline: bool, version: &str, expected_version: &str) {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
    };

    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (wire_tx, wire_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let count = if inline { 1 } else { 2 };
        for _ in 0..count {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut size = [0; 4];
            stream.read_exact(&mut size).unwrap();
            let mut bytes = vec![0; u32::from_be_bytes(size) as usize];
            stream.read_exact(&mut bytes).unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            let response = json!({
                "v": 1,
                "id": request["id"],
                "outcome": {
                    "status": "ok",
                    "content": {"connected": true},
                    "items": 1,
                    "truncated": false
                }
            });
            let response = serde_json::to_vec(&response).unwrap();
            stream
                .write_all(&(response.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&response).unwrap();
            wire_tx.send(request).unwrap();
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_hushprism-mcp"))
        .arg("--socket")
        .arg(&socket)
        .env("HUSHPRISM_CLIENT_TOKEN", "test-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let client = json!({"name": "codex-mcp-client", "version": version});
        let mut send = |value: Value| {
            writeln!(input, "{value}").unwrap();
            input.flush().unwrap();
        };
        if !inline {
            send(json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": client}
            }));
            let initialized: Value =
                serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
            assert!(initialized.get("result").is_some(), "{initialized}");
            send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }
        let mut params = json!({"name": "get_capabilities", "arguments": {}});
        if inline {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": client
            });
        }
        send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": params}));
        let call: Value =
            serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
        assert!(call.get("result").is_some(), "{call}");
        assert_ne!(call["result"]["isError"], true, "{call}");
        let count = if inline { 1 } else { 2 };
        let mut instance = None;
        for _ in 0..count {
            let request = wire_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(request["client"]["name"], "codex-mcp-client");
            assert_eq!(request["client"]["version"], expected_version);
            assert_eq!(request["token"], "test-token");
            let current = request["client"]["instance"].as_str().unwrap();
            assert!(!current.is_empty());
            if let Some(previous) = &instance {
                assert_eq!(current, previous);
            }
            instance = Some(current.to_owned());
        }
    }));
    let _ = child.kill();
    let _ = child.wait();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    server.join().unwrap();
}
