//! End-to-end daemon test: spawns the real `computer-used` binary in an isolated
//! runtime directory (mock backend) and drives it over the local socket
//! (unix socket on POSIX, named pipe on Windows).
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use computer_use_core::transport::Stream;

#[test]
fn daemon_reader_and_flow_mock() {
    let mut d = Daemon::start();
    let mut c = d.connect();

    // page.read: readable text of the focused window, browser-chrome-free
    let r = c.rpc("page.read", json!({}));
    let res = &r["result"];
    assert_eq!(res["window_id"], 1001);
    let text = res["text"].as_str().unwrap();
    assert!(text.contains("# Quarterly Report"), "{}", text);
    assert!(text.contains("input: Search"), "{}", text);
    assert!(text.contains("button: Share"), "{}", text);
    assert!(text.contains("checkbox: Track changes (checked)"), "{}", text);
    assert_eq!(res["truncated"], false);
    assert_eq!(res["url"], Value::Null);

    // page.find: text-addressable element with element id
    let r = c.rpc("page.find", json!({"query": "Share", "window_id": 1001}));
    assert_eq!(r["result"]["count"], 1);
    assert_eq!(r["result"]["matches"][0]["role"], "button");
    assert_eq!(r["result"]["matches"][0]["element_id"], "m:1001:share");
    let r = c.rpc("page.find", json!({}));
    assert_eq!(r["error"]["code"], -32602);
    assert_eq!(r["error"]["data"]["code"], "invalid_params");

    // flow.run: type → wait(text) → read → extract in one call
    let r = c.rpc(
        "flow.run",
        json!({"window_id": 1001, "steps": [
            {"type": "hello"},
            {"wait": {"text": "hello", "timeout_ms": 1000, "poll_ms": 40}},
            {"read": {}},
            {"extract": {"regex": "h.llo"}}
        ]}),
    );
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert!(r["result"]["data"]["text"].as_str().unwrap().contains("input: Search = hello"));
    assert_eq!(r["result"]["data"]["matches"][0], "hello");
    assert_eq!(r["result"]["steps"][0]["output"]["typed"], 5);

    // flow.run: click_text by label
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"click_text": "Share"}, {"read": {}}]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["output"]["clicked"], "Share");
    assert_eq!(r["result"]["steps"][0]["output"]["role"], "button");
    assert!(r["result"]["data"]["text"].as_str().unwrap().contains("Shared!"));

    // flow.run: wait timeout is a step error with code timeout
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"wait": {"text": "zzz-nope", "timeout_ms": 100, "poll_ms": 25}}]}));
    assert_eq!(r["result"]["ok"], false);
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "timeout");

    // flow.run: window picked by app/title pattern
    let r = c.rpc("flow.run", json!({"window": {"app": "/inbox/i"}, "steps": [{"read": {}}]}));
    assert_eq!(r["result"]["window_id"], 1002);
    assert!(r["result"]["data"]["text"].as_str().unwrap().contains("# Inbox"));

    // flow.run: validation
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": []}));
    assert_eq!(r["error"]["code"], -32602);
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"bogus": 1}, {"read": {}}], "stop_on_error": false}));
    assert_eq!(r["result"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(r["result"]["steps"][1]["ok"], true);

    // flow actions are audited
    let r = c.rpc("audit.tail", json!({"n": 50}));
    let lines = r["result"]["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l["kind"] == "flow" && l["op"] == "click_text" && l["ok"] == true), "{:?}", lines);

    let r = c.rpc("system.shutdown", json!({}));
    assert_eq!(r["result"]["ok"], true);
    let t0 = Instant::now();
    loop {
        if let Ok(Some(_)) = d.child.try_wait() {
            break;
        }
        if t0.elapsed() > Duration::from_secs(5) {
            panic!("daemon did not exit after shutdown");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn tmp_root(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    // Unique per call: the e2e tests run in parallel threads of one process, and
    // a timestamp-derived name can collide when two of them start in the same
    // instant — two daemons would then share one runtime dir and one socket.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // Keep the path short: unix sockets are limited to ~104 bytes (macOS).
    let dir = std::env::temp_dir().join(format!(
        "cu-{}-{}-{}-{}",
        tag,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        nanos % 1000
    ));
    std::fs::create_dir_all(dir.join("runtime")).unwrap();
    dir
}

struct Daemon {
    child: Child,
    root: PathBuf,
    sock: PathBuf,
    stream: Option<Stream>,
}

impl Daemon {
    fn start() -> Daemon {
        Daemon::start_with_policy(None)
    }

    /// Start a daemon with an optional `policy` block written to its config.json.
    fn start_with_policy(policy: Option<Value>) -> Daemon {
        let root = tmp_root(if policy.is_some() { "policy" } else { "ok" });
        if let Some(p) = policy {
            let cfg_dir = root.join("config");
            std::fs::create_dir_all(&cfg_dir).unwrap();
            std::fs::write(cfg_dir.join("config.json"), json!({ "policy": p }).to_string()).unwrap();
        }
        let bin = env!("CARGO_BIN_EXE_computer-used");
        let child = Command::new(bin)
            .env("COMPUTER_USE_RUNTIME_DIR", root.join("runtime"))
            .env("COMPUTER_USE_STATE_DIR", root.join("state"))
            .env("COMPUTER_USE_CONFIG_DIR", root.join("config"))
            .env("COMPUTER_USE_BACKEND", "mock")
            .env("COMPUTER_USE_LOG", "error")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn computer-used");
        let sock = {
            #[cfg(windows)]
            {
                PathBuf::from(computer_use_core::paths::win_pipe_name_for(Some(&root.join("runtime"))))
            }
            #[cfg(not(windows))]
            {
                root.join("runtime").join("computer-used.sock")
            }
        };
        // Wait for the endpoint to accept connections (a unix socket file
        // appears on bind; a Windows named pipe accepts connects when created).
        let t0 = Instant::now();
        let stream = loop {
            match Stream::connect(&sock) {
                Ok(s) => break s,
                Err(_) => {
                    if t0.elapsed() > Duration::from_secs(10) {
                        panic!("daemon socket never appeared at {:?}", sock);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        };
        Daemon { child, root, sock, stream: Some(stream) }
    }

    fn connect(&self) -> Conn {
        let stream = match &self.stream {
            Some(s) => s.try_clone().expect("clone stream"),
            None => Stream::connect(&self.sock).expect("connect"),
        };
        Conn { stream: stream.try_clone().unwrap(), reader: BufReader::new(stream), id: 0 }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Conn {
    stream: Stream,
    reader: BufReader<Stream>,
    id: u64,
}

impl Conn {
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        self.stream.write_all(format!("{}\n", msg).as_bytes()).unwrap();
        self.stream.flush().unwrap();
        loop {
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).unwrap();
            assert!(n > 0, "socket closed while waiting for {}", method);
            let v: Value = serde_json::from_str(line.trim()).unwrap();
            if v.get("id").and_then(|i| i.as_u64()) == Some(self.id) {
                return v;
            }
        }
    }
    fn raw(&mut self, line: &str) -> Value {
        self.stream.write_all(line.as_bytes()).unwrap();
        self.stream.write_all(b"\n").unwrap();
        self.stream.flush().unwrap();
        let mut buf = String::new();
        self.reader.read_line(&mut buf).unwrap();
        serde_json::from_str(buf.trim()).unwrap()
    }
}

#[test]
fn daemon_end_to_end_mock() {
    let mut d = Daemon::start();
    let mut c = d.connect();

    let hello = c.rpc("system.hello", json!({}));
    assert_eq!(hello["result"]["name"], "computer-used");
    assert_eq!(hello["result"]["protocol"], "computer-use/1");
    assert_eq!(hello["result"]["backend"]["id"], "mock");

    let r = c.rpc("system.ping", json!({}));
    assert_eq!(r["result"]["pong"], true);

    let r = c.rpc("windows.list", json!({}));
    assert_eq!(r["result"]["count"], 3);

    let r = c.rpc("window.state", json!({"window_id": 1001}));
    let st = &r["result"];
    assert!(st["ax"]["text"].as_str().unwrap().contains("textfield \"Search\""), "{}", st["ax"]["text"]);
    let shot = &st["screenshots"][0];
    assert_eq!(shot["mime"], "image/webp");
    let frame_path = shot["path"].as_str().unwrap().to_string();
    let bytes = std::fs::read(&frame_path).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WEBP");
    let seq = shot["seq"].as_u64().unwrap();

    let r = c.rpc("frame.get", json!({"seq": seq}));
    assert_eq!(r["result"]["mime"], "image/webp");
    assert!(r["result"]["data_b64"].as_str().unwrap().len() > 100);

    // act: type into the search field, then see the change in the AX tree
    let r = c.rpc("act", json!({"actions": [{"type": "type_text", "text": "q4", "window_id": 1001, "element_id": "m:1001:search"}]}));
    assert_eq!(r["result"]["ok"], true);
    let r = c.rpc("window.state", json!({"window_id": 1001, "include_screenshot": false}));
    assert!(r["result"]["ax"]["text"].as_str().unwrap().contains("value=\"q4\""));

    // settle converges on a quiet window
    let r = c.rpc("act", json!({"actions": [{"type": "settle", "window_id": 1001, "quiet_ms": 60, "poll_ms": 25, "max_ms": 1000}]}));
    assert_eq!(r["result"]["results"][0]["output"]["settled"], true);

    // validation errors carry the computer-use/1 error payload
    let r = c.rpc("act", json!({"actions": [{"type": "bogus"}]}));
    assert_eq!(r["error"]["code"], -32602);
    assert_eq!(r["error"]["data"]["code"], "invalid_params");
    assert!(r["error"]["message"].as_str().unwrap().starts_with("actions[0]:"));

    let r = c.rpc("no.such.method", json!({}));
    assert_eq!(r["error"]["code"], -32601);

    let r = c.raw("{not json");
    assert_eq!(r["error"]["code"], -32700);

    let r = c.rpc("policy.get", json!({}));
    assert!(r["result"]["policy"]["denyActions"].is_array());

    // audit recorded the successful action
    let r = c.rpc("audit.tail", json!({"n": 10}));
    let lines = r["result"]["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l["kind"] == "action" && l["ok"] == true));

    // shutdown removes socket + daemon.json and clears session frames
    let r = c.rpc("system.shutdown", json!({}));
    assert_eq!(r["result"]["ok"], true);
    let t0 = Instant::now();
    loop {
        match d.child.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success(), "daemon exit status {:?}", status);
                break;
            }
            _ => {
                if t0.elapsed() > Duration::from_secs(5) {
                    panic!("daemon did not exit after system.shutdown");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    assert!(!d.sock.exists(), "socket should be removed on shutdown");
    assert!(!d.root.join("runtime").join("daemon.json").exists());
    let frames: Vec<_> = std::fs::read_dir(d.root.join("runtime").join("frames")).unwrap().filter_map(|e| e.ok()).collect();
    assert!(frames.is_empty(), "frames are session-scoped and must be cleared: {:?}", frames);
}


#[test]
fn daemon_flow_control_mock() {
    let mut d = Daemon::start();
    let mut c = d.connect();

    // if / then branch by exists-condition, then read
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"if": {"exists": "Share"}, "then": [{"click_text": "Share"}], "else": [{"type": "nope"}]},
        {"read": {}}
    ]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["op"], "if");
    assert_eq!(r["result"]["steps"][0]["output"]["branch"], "then");
    assert_eq!(r["result"]["steps"][0]["output"]["steps"], 1);
    assert!(r["result"]["data"]["text"].as_str().unwrap().contains("Shared!"));

    // else branch, no children
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"if": "definitely absent text", "then": [{"read": {}}]}
    ]}));
    assert_eq!(r["result"]["ok"], true);
    assert_eq!(r["result"]["steps"][0]["output"]["branch"], "else");
    assert_eq!(r["result"]["steps"][0]["output"]["steps"], 0);

    // failing nested step is labelled
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"if": "Quarterly Report", "then": [{"click_text": "NoSuchButton"}]}
    ]}));
    assert_eq!(r["result"]["ok"], false);
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "action_failed");
    assert!(r["result"]["steps"][0]["error"]["message"].as_str().unwrap().starts_with("if/then step 0 (click_text): "));

    // until: loop until text appears
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"until": {"text": "zebra42"}, "steps": [{"type": "zebra42"}], "timeout_ms": 4000, "poll_ms": 30}
    ]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["output"]["matched"], true);
    assert!(r["result"]["steps"][0]["output"]["iterations"].as_i64().unwrap() >= 1);

    // until: timeout
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"until": {"text": "never-appears-omega"}, "steps": [{"wait": {"ms": 10}}], "timeout_ms": 200, "poll_ms": 30}
    ]}));
    assert_eq!(r["result"]["ok"], false);
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "timeout");
    assert!(r["result"]["steps"][0]["error"]["message"].as_str().unwrap().contains("until: text \"never-appears-omega\" not met within 200 ms"));

    // repeat + read
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [
        {"repeat": 3, "steps": [{"type": "b"}]}, {"read": {}}
    ]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["output"]["repeated"], 3);
    assert!(r["result"]["data"]["text"].as_str().unwrap().contains("bbb"));

    // repeat validation
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"repeat": 0, "steps": [{"type": "b"}]}]}));
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "invalid_params");

    // scroll step
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"scroll": "down"}, {"scroll": {"direction": "up", "pixels": 120}}]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["output"]["direction"], "down");
    assert_eq!(r["result"]["steps"][0]["output"]["pixels"], 240);
    assert_eq!(r["result"]["steps"][1]["output"]["pixels"], 120);
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"scroll": "sideways"}]}));
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "invalid_params");

    // wait gone: absent text is immediate; present text times out
    let r = c.rpc("flow.run", json!({"window_id": 1002, "steps": [{"wait": {"gone": "nothing-like-this", "timeout_ms": 500}}]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
    assert_eq!(r["result"]["steps"][0]["output"]["gone"], "nothing-like-this");
    let r = c.rpc("flow.run", json!({"window_id": 1002, "steps": [{"wait": {"gone": "Inbox", "timeout_ms": 150, "poll_ms": 30}}]}));
    assert_eq!(r["result"]["ok"], false);
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "timeout");
    assert!(r["result"]["steps"][0]["error"]["message"].as_str().unwrap().contains("still present"));

    // unknown step message lists the new ops
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"bogusop": 1}]}));
    assert!(r["result"]["steps"][0]["error"]["message"].as_str().unwrap().contains("if|until|repeat"));

    let r = c.rpc("system.shutdown", json!({}));
    assert_eq!(r["result"]["ok"], true);
    let t0 = Instant::now();
    loop {
        if let Ok(Some(_)) = d.child.try_wait() {
            break;
        }
        if t0.elapsed() > Duration::from_secs(5) {
            panic!("daemon did not exit after shutdown");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn daemon_policy_gate_mock() {
    let mut d = Daemon::start_with_policy(Some(json!({
        "denyWindows": ["Quarterly Report"],
        "denyActions": ["launch_app"]
    })));
    let mut c = d.connect();

    // A window-targeted action on the denied window is refused — the window record
    // is resolved for the gate (the mock backend has no separate window listing here).
    let r = c.rpc("act", json!({"actions": [{"type": "click", "window_id": 1001, "x": 5, "y": 5}]}));
    assert_eq!(r["result"]["ok"], false, "{}", r);
    assert_eq!(r["result"]["results"][0]["error"]["code"], "policy_denied");

    // Another window is unaffected.
    let r = c.rpc("act", json!({"actions": [{"type": "click", "window_id": 1002, "x": 5, "y": 5}]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);

    // Flow steps go through the same gate.
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"click": {"x": 5, "y": 5}}]}));
    assert_eq!(r["result"]["steps"][0]["error"]["code"], "policy_denied");

    // apps.launch is gated too (denyActions), and nothing is audited for it.
    let r = c.rpc("apps.launch", json!({"app": "computer-use-docs"}));
    assert_eq!(r["error"]["data"]["code"], "policy_denied", "{}", r);

    let r = c.rpc("audit.tail", json!({"n": 50}));
    let lines = r["result"]["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l["type"] == "click" && l["ok"] == false), "denied act is audited: {:?}", lines);
    assert!(!lines.iter().any(|l| l["type"] == "launch_app"), "denied launch is not audited as executed: {:?}", lines);
}

#[test]
fn daemon_cancel_and_param_coercion_mock() {
    let mut d = Daemon::start();
    let mut c = d.connect();

    // String window ids are coerced; a bogus id is an error instead of a silent
    // fallback to the focused window.
    let r = c.rpc("window.state", json!({"window_id": "1002", "include_screenshot": false}));
    assert_eq!(r["result"]["window"]["id"], 1002, "{}", r);
    let r = c.rpc("window.state", json!({"window_id": "nope"}));
    assert_eq!(r["error"]["code"], -32602, "{}", r);
    assert_eq!(r["error"]["data"]["code"], "invalid_params");
    let r = c.rpc("screenshot", json!({"window_id": "1001"}));
    assert_eq!(r["result"]["width"], 760, "{}", r);

    // events.subscribe is idempotent per connection (no doubled events).
    let r = c.rpc("events.subscribe", json!({}));
    assert_eq!(r["result"]["ok"], true);
    c.rpc("events.subscribe", json!({}));
    let r = c.rpc("system.hello", json!({}));
    assert_eq!(r["result"]["session"]["subscribers"], 1, "{}", r);

    // input.cancel on the same connection interrupts a running flow.run.
    let t0 = Instant::now();
    let flow = json!({"jsonrpc": "2.0", "id": 9001, "method": "flow.run", "params": {"window_id": 1001, "steps": [{"wait": {"ms": 1500}}, {"wait": {"ms": 1500}}]}});
    c.stream.write_all(format!("{}\n", flow).as_bytes()).unwrap();
    c.stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let cancel = json!({"jsonrpc": "2.0", "id": 9002, "method": "input.cancel", "params": {}});
    c.stream.write_all(format!("{}\n", cancel).as_bytes()).unwrap();
    c.stream.flush().unwrap();
    let mut got_cancel = false;
    let mut got_flow: Option<Value> = None;
    while !(got_cancel && got_flow.is_some()) {
        let mut line = String::new();
        let n = c.reader.read_line(&mut line).unwrap();
        assert!(n > 0, "socket closed while waiting for cancel/flow responses");
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        match v.get("id").and_then(|i| i.as_u64()) {
            Some(9001) => got_flow = Some(v),
            Some(9002) => got_cancel = true,
            _ => {}
        }
    }
    let elapsed = t0.elapsed();
    assert!(elapsed < Duration::from_millis(1500), "flow should stop on cancel, took {:?}", elapsed);
    let flow = got_flow.unwrap();
    assert_eq!(flow["result"]["ok"], false, "{}", flow);
    assert_eq!(flow["result"]["steps"][0]["error"]["code"], "cancelled", "{}", flow);

    // The cancel flag is reset per batch: a later flow runs normally.
    let r = c.rpc("flow.run", json!({"window_id": 1001, "steps": [{"wait": 10}]}));
    assert_eq!(r["result"]["ok"], true, "{}", r);
}
