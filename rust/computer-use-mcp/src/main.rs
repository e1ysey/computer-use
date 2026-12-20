//! computer-use-mcp — MCP (Model Context Protocol) server over stdio.
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout (stdout carries
//! protocol messages only; diagnostics go to stderr when COMPUTER_USE_DEBUG=1).
//!
//! Port of `src/mcp/main.js` + `src/mcp/tools.js`.

mod tools;

use serde_json::{json, Map, Value};
use computer_use_client::{self as sk, Client, ClientError, VERSION};
use std::io::{BufRead, Write};

const SUPPORTED_PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL: &str = SUPPORTED_PROTOCOLS[0];

// ------------------------------------------------------------------ server state

struct Server {
    client: Option<Client>,
}

impl Server {
    fn new() -> Self {
        Self { client: None }
    }

    fn drop_client(&mut self) {
        if let Some(mut c) = self.client.take() {
            c.close();
        }
    }

    fn get_client(&mut self) -> Result<&mut Client, ClientError> {
        if self.client.is_none() {
            let c = sk::ensure_daemon(None, true, sk::SPAWN_TIMEOUT_MS)?;
            self.client = Some(c);
        }
        Ok(self.client.as_mut().expect("client present"))
    }

    /// Run a read-only operation, reconnecting once if the connection died
    /// between calls.
    fn read_only<T, F>(&mut self, mut f: F) -> Result<T, ClientError>
    where
        F: FnMut(&mut Client) -> Result<T, ClientError>,
    {
        let first = match self.get_client() {
            Ok(c) => f(c),
            Err(err) => Err(err),
        };
        match first {
            Ok(v) => Ok(v),
            Err(err) if is_connection_failure(&err) => {
                self.drop_client();
                let c = self.get_client()?;
                f(c)
            }
            Err(err) => Err(err),
        }
    }

    /// Run a tool handler, reconnecting once when the connection died between
    /// calls. Mirrors `runTool` in main.js.
    fn run_tool(&mut self, name: &str, args: &Value) -> Result<Value, tools::HandlerError> {
        if tools::is_read_only_tool(name) {
            let first = match self.get_client() {
                Ok(c) => tools::call_handler(name, c, args),
                Err(err) => Err(tools::HandlerError::Client(err)),
            };
            return match first {
                Ok(v) => Ok(v),
                Err(tools::HandlerError::Client(err)) if is_connection_failure(&err) => {
                    self.drop_client();
                    let c = self
                        .get_client()
                        .map_err(tools::HandlerError::Client)?;
                    tools::call_handler(name, c, args)
                }
                Err(e) => Err(e),
            };
        }
        let first = match self.get_client() {
            Ok(c) => tools::call_handler(name, c, args),
            Err(err) => Err(tools::HandlerError::Client(err)),
        };
        match first {
            Ok(v) => Ok(v),
            Err(tools::HandlerError::Client(err)) if is_connection_failure(&err) => {
                let retry = never_sent(&err);
                self.drop_client();
                if retry {
                    let c = self
                        .get_client()
                        .map_err(tools::HandlerError::Client)?;
                    tools::call_handler(name, c, args)
                } else {
                    Err(tools::HandlerError::Client(err))
                }
            }
            Err(e) => Err(e),
        }
    }
}

fn is_connection_failure(err: &ClientError) -> bool {
    err.code == "daemon_unavailable" || err.code == "timeout"
}

fn never_sent(err: &ClientError) -> bool {
    err.code == "daemon_unavailable"
        && (err.message.contains("not connected")
            || err.message.contains("failed to send request"))
}

// ------------------------------------------------------------------ JSON-RPC helpers

fn response_result(id_present: bool, id: &Value, result: Value) -> Value {
    let mut obj = Map::new();
    obj.insert("jsonrpc".to_string(), json!("2.0"));
    if id_present {
        obj.insert("id".to_string(), id.clone());
    }
    obj.insert("result".to_string(), result);
    Value::Object(obj)
}

fn response_error(id: &Value, code: i64, message: &str) -> Value {
    let mut err = Map::new();
    err.insert("code".to_string(), json!(code));
    err.insert("message".to_string(), json!(message));
    let mut obj = Map::new();
    obj.insert("jsonrpc".to_string(), json!("2.0"));
    obj.insert("id".to_string(), id.clone());
    obj.insert("error".to_string(), Value::Object(err));
    Value::Object(obj)
}

fn resources_definition() -> Value {
    json!([
        {
            "uri": "computer-use://windows",
            "name": "windows",
            "title": "Open windows",
            "description": "Current desktop windows as text (id, app, title, geometry, focus).",
            "mimeType": "text/plain"
        },
        {
            "uri": "computer-use://state",
            "name": "state",
            "title": "Daemon session state",
            "description": "JSON snapshot: backend, status, observation seq, last frame, uptime.",
            "mimeType": "application/json"
        },
        {
            "uri": "computer-use://protocol",
            "name": "protocol",
            "title": "Computer Use protocol reference",
            "description": "Short reference of the Computer Use action schema and tool set.",
            "mimeType": "text/plain"
        }
    ])
}

enum ResourceError {
    NotFound(String),
    Failed(String),
}

fn read_resource(server: &mut Server, uri: &str) -> Result<Value, ResourceError> {
    if uri == "computer-use://windows" {
        let res = server
            .read_only(|c| c.list_windows())
            .map_err(|e| ResourceError::Failed(e.message))?;
        let windows = res
            .get("windows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/plain",
                "text": tools::format_window_list(&windows)
            }]
        }));
    }
    if uri == "computer-use://state" {
        let h = server
            .read_only(|c| c.hello())
            .map_err(|e| ResourceError::Failed(e.message))?;
        let mut snapshot = Map::new();
        if let Some(Value::Object(session)) = h.get("session") {
            for (k, v) in session {
                snapshot.insert(k.clone(), v.clone());
            }
        }
        for key in ["backend", "uptime_ms", "version"] {
            if let Some(v) = h.get(key) {
                snapshot.insert(key.to_string(), v.clone());
            }
        }
        let text = serde_json::to_string_pretty(&Value::Object(snapshot))
            .unwrap_or_else(|_| "{}".to_string());
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": text
            }]
        }));
    }
    if uri == "computer-use://protocol" {
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/plain",
                "text": tools::protocol_reference()
            }]
        }));
    }
    Err(ResourceError::NotFound(format!(
        "Resource not found: {}",
        uri
    )))
}

// ------------------------------------------------------------------ request handling

fn handle_message(server: &mut Server, msg: &Value) -> Option<Value> {
    let id_present = msg.get("id").is_some();
    let id_val = msg.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = !id_present || id_val.is_null();
    let method = match msg.get("method") {
        Some(Value::String(s)) => s.clone(),
        _ => {
            if !is_notification {
                return Some(response_error(&id_val, -32600, "Invalid Request"));
            }
            return None;
        }
    };
    let params_raw = msg.get("params").cloned().unwrap_or(Value::Null);
    let params = if params_raw.is_null() {
        json!({})
    } else {
        params_raw
    };

    match method.as_str() {
        "initialize" => {
            let requested = match params.get("protocolVersion") {
                None | Some(Value::Null) => String::new(),
                Some(v) => tools::js_to_string(v),
            };
            let protocol_version = if SUPPORTED_PROTOCOLS.contains(&requested.as_str()) {
                requested
            } else {
                LATEST_PROTOCOL.to_string()
            };
            if is_notification {
                return None;
            }
            let result = json!({
                "protocolVersion": protocol_version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "computer-use",
                    "title": "Computer Use",
                    "version": VERSION
                },
                "instructions": tools::INSTRUCTIONS
            });
            Some(response_result(id_present, &id_val, result))
        }
        "notifications/initialized" | "notifications/cancelled" | "notifications/roots/list_changed" => {
            None
        }
        "ping" => {
            if is_notification {
                None
            } else {
                Some(response_result(id_present, &id_val, json!({})))
            }
        }
        "logging/setLevel" => {
            if is_notification {
                None
            } else {
                Some(response_result(id_present, &id_val, json!({})))
            }
        }
        "tools/list" => Some(response_result(
            id_present,
            &id_val,
            json!({ "tools": tools::public_tool_defs().clone() }),
        )),
        "tools/call" => {
            let name = match params.get("name") {
                None => "undefined".to_string(),
                Some(v) => tools::js_to_string(v),
            };
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) => v.clone(),
            };
            if !tools::is_known_tool(&name) {
                let result = json!({
                    "content": [{ "type": "text", "text": format!("Unknown tool: {}", name) }],
                    "isError": true
                });
                return Some(response_result(id_present, &id_val, result));
            }
            let result = match server.run_tool(&name, &args) {
                Ok(v) => v,
                Err(err) => tools::error_result_for(&err),
            };
            Some(response_result(id_present, &id_val, result))
        }
        "resources/list" => Some(response_result(
            id_present,
            &id_val,
            json!({ "resources": resources_definition() }),
        )),
        "resources/read" => {
            let uri = match params.get("uri") {
                None | Some(Value::Null) => String::new(),
                Some(v) => tools::js_to_string(v),
            };
            match read_resource(server, &uri) {
                Ok(res) => Some(response_result(id_present, &id_val, res)),
                Err(ResourceError::NotFound(msg)) => {
                    Some(response_error(&id_val, -32002, &msg))
                }
                Err(ResourceError::Failed(msg)) => {
                    Some(response_error(&id_val, -32602, &msg))
                }
            }
        }
        "resources/templates/list" => Some(response_result(
            id_present,
            &id_val,
            json!({ "resourceTemplates": [] }),
        )),
        "prompts/list" => Some(response_result(
            id_present,
            &id_val,
            json!({
                "prompts": [{
                    "name": "computer-use",
                    "title": "Computer-use playbook",
                    "description": "How to operate the desktop with the computer_* tools",
                    "arguments": []
                }]
            }),
        )),
        "prompts/get" => {
            let pname = match params.get("name") {
                None => "undefined".to_string(),
                Some(v) => tools::js_to_string(v),
            };
            if pname != "computer-use" {
                return Some(response_error(
                    &id_val,
                    -32602,
                    &format!("Unknown prompt: {}", pname),
                ));
            }
            let result = json!({
                "description": "How to operate the desktop with the computer_* tools",
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": tools::COMPUTER_USE_PROMPT }
                }]
            });
            Some(response_result(id_present, &id_val, result))
        }
        _ => {
            if !is_notification {
                Some(response_error(
                    &id_val,
                    -32601,
                    &format!("Method not found: {}", method),
                ))
            } else {
                None
            }
        }
    }
}

fn process_line(server: &mut Server, line: &str, debug: bool) -> Option<Value> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let msg: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(err) => {
            if debug {
                eprintln!("[computer-use-mcp] parse error: {}", err);
            }
            return Some(response_error(&Value::Null, -32700, "Parse error"));
        }
    };
    match handle_message(server, &msg) {
        Some(resp) => Some(resp),
        None => None,
    }
}

fn write_message(msg: &Value) {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    if serde_json::to_writer(&mut lock, msg).is_ok() {
        let _ = lock.write_all(b"\n");
        let _ = lock.flush();
    }
}

fn is_cancel_call(msg: &Value) -> bool {
    msg.get("method").and_then(|m| m.as_str()) == Some("tools/call")
        && msg.get("params").and_then(|p| p.get("name")).and_then(|n| n.as_str()) == Some("computer_cancel")
}

/// Answer `tools/call computer_cancel` on its own short-lived daemon connection.
/// Tool calls are serialized on the worker thread, so a cancel routed through it
/// would only be read after the blocking act/flow returned.
fn cancel_fast_path(msg: &Value) -> Option<Value> {
    let id_present = msg.get("id").is_some();
    let id_val = msg.get("id").cloned().unwrap_or(Value::Null);
    if !id_present || id_val.is_null() {
        return None; // notification — nothing to answer
    }
    let result = match (|| -> Result<Value, tools::HandlerError> {
        let mut c = Client::connect(&sk::socket_path())?;
        let r = tools::call_handler("computer_cancel", &mut c, &json!({}));
        c.close();
        r
    })() {
        Ok(v) => v,
        Err(err) => tools::error_result_for(&err),
    };
    Some(response_result(id_present, &id_val, result))
}

fn main() {
    let debug = std::env::var("COMPUTER_USE_DEBUG")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    // The worker thread owns the Server (and its daemon connection) and handles
    // requests in arrival order; the main thread only reads stdin and answers
    // computer_cancel itself, so a blocking act/flow can still be interrupted.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let worker = std::thread::spawn(move || {
        let mut server = Server::new();
        while let Ok(line) = rx.recv() {
            if let Some(resp) = process_line(&mut server, &line, debug) {
                write_message(&resp);
            }
        }
        server.drop_client();
    });
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut buf: Vec<u8> = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.strip_suffix('\n').unwrap_or(&line);
                let line = line.strip_suffix('\r').unwrap_or(line);
                if let Ok(msg) = serde_json::from_str::<Value>(line.trim()) {
                    if is_cancel_call(&msg) {
                        if let Some(resp) = cancel_fast_path(&msg) {
                            write_message(&resp);
                        }
                        continue;
                    }
                }
                if tx.send(line.to_string()).is_err() {
                    break;
                }
            }
            Err(err) => {
                if debug {
                    eprintln!("[computer-use-mcp] stdin error: {}", err);
                }
                break;
            }
        }
    }
    drop(tx);
    let _ = worker.join();
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(server: &mut Server, v: Value) -> Value {
        handle_message(server, &v).expect("response")
    }

    #[test]
    fn initialize_negotiates_supported_protocols() {
        let mut server = Server::new();
        let r = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        );
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "computer-use");
        assert_eq!(r["result"]["serverInfo"]["version"], VERSION);
        assert!(r["result"]["capabilities"]["tools"].is_object());
        assert!(r["result"]["capabilities"]["resources"].is_object());
        assert!(r["result"]["capabilities"]["prompts"].is_object());
        assert!(r["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("computer_"));

        // Unknown protocol falls back to latest.
        let r2 = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
        );
        assert_eq!(r2["result"]["protocolVersion"], LATEST_PROTOCOL);

        // Older supported version is echoed back.
        let r3 = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        );
        assert_eq!(r3["result"]["protocolVersion"], "2024-11-05");
    }

    #[test]
    fn notifications_have_no_response() {
        let mut server = Server::new();
        assert!(handle_message(
            &mut server,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none());
        assert!(handle_message(
            &mut server,
            &json!({"jsonrpc":"2.0","method":"notifications/cancelled"})
        )
        .is_none());
        assert!(handle_message(
            &mut server,
            &json!({"jsonrpc":"2.0","method":"notifications/roots/list_changed"})
        )
        .is_none());
    }

    #[test]
    fn ping_and_logging() {
        let mut server = Server::new();
        let r = request(&mut server, json!({"jsonrpc":"2.0","id":1,"method":"ping"}));
        assert_eq!(r["result"], json!({}));
        let r2 = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":2,"method":"logging/setLevel","params":{"level":"info"}}),
        );
        assert_eq!(r2["result"], json!({}));
    }

    #[test]
    fn tools_list_and_unknown_tool() {
        let mut server = Server::new();
        let r = request(&mut server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
        let names: Vec<&str> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, tools::TOOL_NAMES.to_vec());

        let unknown = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"computer_nope","arguments":{}}}),
        );
        assert_eq!(unknown["result"]["isError"], true);
        assert_eq!(
            unknown["result"]["content"][0]["text"],
            "Unknown tool: computer_nope"
        );
    }

    #[test]
    fn resources_prompts_and_errors() {
        let mut server = Server::new();
        let res_list = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":1,"method":"resources/list"}),
        );
        let uris: Vec<&str> = res_list["result"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["uri"].as_str().unwrap())
            .collect();
        assert_eq!(
            uris,
            vec![
                "computer-use://windows",
                "computer-use://state",
                "computer-use://protocol"
            ]
        );
        let proto = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"computer-use://protocol"}}),
        );
        assert!(proto["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("computer_act"));
        let bad = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"computer-use://nope"}}),
        );
        assert_eq!(bad["error"]["code"], -32002);

        let prompts = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":4,"method":"prompts/list"}),
        );
        assert_eq!(prompts["result"]["prompts"][0]["name"], "computer-use");
        let get = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":5,"method":"prompts/get","params":{"name":"computer-use"}}),
        );
        let text = get["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("computer_observe"));
        assert!(text.contains("element_id"));
        let missing = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":6,"method":"prompts/get","params":{"name":"nope"}}),
        );
        assert_eq!(missing["error"]["code"], -32602);

        let templates = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":7,"method":"resources/templates/list"}),
        );
        assert_eq!(templates["result"]["resourceTemplates"], json!([]));
    }

    #[test]
    fn parse_errors_and_unknown_methods() {
        let mut server = Server::new();
        let pe = process_line(&mut server, "{not json", false).expect("parse error emitted");
        assert_eq!(pe["id"], Value::Null);
        assert_eq!(pe["error"]["code"], -32700);
        assert_eq!(pe["error"]["message"], "Parse error");

        let unk = request(
            &mut server,
            json!({"jsonrpc":"2.0","id":9,"method":"does/not/exist"}),
        );
        assert_eq!(unk["error"]["code"], -32601);
        assert!(unk["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Method not found:"));

        let invalid = request(&mut server, json!({"jsonrpc":"2.0","id":10}));
        assert_eq!(invalid["error"]["code"], -32600);
        assert_eq!(invalid["error"]["message"], "Invalid Request");
    }

    #[test]
    fn connection_failure_helpers_match_main_js() {
        let e = ClientError::daemon_unavailable("not connected");
        assert!(is_connection_failure(&e));
        assert!(never_sent(&e));
        let e2 = ClientError::daemon_unavailable("daemon connection closed");
        assert!(is_connection_failure(&e2));
        assert!(!never_sent(&e2));
        let e3 = ClientError::timeout("request timed out");
        assert!(is_connection_failure(&e3));
        assert!(!never_sent(&e3));
        let e4 = ClientError::new("invalid_params", "bad");
        assert!(!is_connection_failure(&e4));
        assert!(!never_sent(&e4));
    }
}
