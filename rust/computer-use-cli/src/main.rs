//! computer-use — CLI for the Computer Use daemon.
//!
//! Port of `src/cli/computer-use.js`. Every command talks to `computer-used` over its
//! local socket (unix socket / named pipe) and auto-starts a daemon if none is running (except `daemon
//! stop` / `daemon status`).

use serde_json::{json, Map, Value};
use computer_use_client::{
    self as sk, Client, ClientError, PROTOCOL, SPAWN_TIMEOUT_MS, VERSION,
};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const SPAWN_TIMEOUT_DEFAULT_MS: u64 = SPAWN_TIMEOUT_MS;

// ------------------------------------------------------------------ tiny arg parser

#[derive(Debug, Clone, Default)]
struct Flags {
    json: bool,
    quiet: bool,
    no_spawn: bool,
    socket: Option<String>,
    timeout: Option<f64>,
}

#[derive(Debug, Clone, Default)]
struct Opt {
    window: Option<f64>,
    button: Option<String>,
    count: Option<f64>,
    query: Option<String>,
    no_shot: bool,
    out: Option<String>,
    fps: Option<f64>,
    seconds: Option<f64>,
    n: Option<f64>,
    max: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    title: bool,
    app: Option<String>,
    extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
struct ParsedArgs {
    flags: Flags,
    pos: Vec<String>,
    opt: Opt,
}

fn parse_js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    let lower = t.to_ascii_lowercase();
    if lower == "infinity" || lower == "+infinity" {
        return f64::INFINITY;
    }
    if lower == "-infinity" {
        return f64::NEG_INFINITY;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if let Ok(v) = u64::from_str_radix(hex, 16) {
            return v as f64;
        }
        return f64::NAN;
    }
    if let Some(bin) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        if let Ok(v) = u64::from_str_radix(bin, 2) {
            return v as f64;
        }
        return f64::NAN;
    }
    if let Some(oct) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        if let Ok(v) = u64::from_str_radix(oct, 8) {
            return v as f64;
        }
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

fn parse_argv(argv: &[String]) -> ParsedArgs {
    let mut flags = Flags::default();
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "--json" {
            flags.json = true;
        } else if a == "--quiet" || a == "-q" {
            flags.quiet = true;
        } else if a == "--no-spawn" {
            flags.no_spawn = true;
        } else if a == "--socket" {
            i += 1;
            flags.socket = argv.get(i).cloned();
        } else if a == "--timeout" {
            i += 1;
            flags.timeout = argv.get(i).map(|v| parse_js_number(v));
        } else {
            rest.push(argv[i].clone());
        }
        i += 1;
    }

    let mut pos: Vec<String> = Vec::new();
    let mut opt = Opt::default();
    let mut i = 0usize;
    while i < rest.len() {
        let a = rest[i].as_str();
        if a == "--window" || a == "-w" {
            i += 1;
            opt.window = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--button" {
            i += 1;
            opt.button = rest.get(i).cloned();
        } else if a == "--count" {
            i += 1;
            opt.count = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--query" {
            i += 1;
            opt.query = rest.get(i).cloned();
        } else if a == "--no-shot" {
            opt.no_shot = true;
        } else if a == "--out" || a == "-o" {
            i += 1;
            opt.out = rest.get(i).cloned();
        } else if a == "--fps" {
            i += 1;
            opt.fps = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--seconds" || a == "-s" {
            i += 1;
            opt.seconds = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--n" {
            i += 1;
            opt.n = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--max" {
            i += 1;
            opt.max = rest.get(i).map(|v| parse_js_number(v));
        } else if a == "--at" {
            i += 1;
            let raw = rest
                .get(i)
                .cloned()
                .unwrap_or_else(|| "undefined".to_string());
            let parts: Vec<&str> = raw.split(',').collect();
            opt.x = parts.first().map(|p| parse_js_number(p));
            opt.y = parts.get(1).map(|p| parse_js_number(p));
        } else if a == "--title" {
            opt.title = true;
        } else if a == "--app" {
            i += 1;
            opt.app = rest.get(i).cloned();
        } else if a == "--" {
            i += 1;
            while i < rest.len() {
                pos.push(rest[i].clone());
                i += 1;
            }
            break;
        } else if a.starts_with("--") && a.contains('=') {
            let body = &a[2..];
            if let Some((k, v)) = body.split_once('=') {
                opt.extra.insert(k.to_string(), v.to_string());
            }
        } else {
            pos.push(rest[i].clone());
        }
        i += 1;
    }
    ParsedArgs { flags, pos, opt }
}

fn wants_version(argv: &[String]) -> bool {
    argv.iter().any(|a| a == "--version" || a == "-V")
        || argv.first().map(|s| s == "version").unwrap_or(false)
}

fn wants_help(argv: &[String]) -> bool {
    argv.is_empty()
        || argv.first().map(|s| s == "help").unwrap_or(false)
        || argv.iter().any(|a| a == "--help" || a == "-h")
}

// ------------------------------------------------------------------ value formatting helpers

fn number_to_json(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        let i = n as i64;
        return Value::Number(serde_json::Number::from(i));
    }
    serde_json::Number::from_f64(n)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn js_number_str(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e21 {
        return format!("{:.0}", n);
    }
    format!("{}", n)
}

fn js_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                js_number_str(f)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_to_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn field_truthy(obj: &Value, key: &str) -> bool {
    obj.get(key).map(truthy).unwrap_or(false)
}

/// `${obj.key}` — "undefined" when missing (matches JS template interpolation).
fn field_string(obj: &Value, key: &str) -> String {
    match obj.get(key) {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(v) => js_to_string(v),
    }
}

/// `${obj.key ?? fallback}`.
fn field_or(obj: &Value, key: &str, fallback: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => fallback.to_string(),
        Some(v) => js_to_string(v),
    }
}

fn format_bytes(v: Option<&Value>) -> String {
    let n = match v.and_then(|x| x.as_f64()) {
        Some(n) if n.is_finite() => n,
        _ => return "-".to_string(),
    };
    if n < 1024.0 {
        return format!("{} B", js_number_str(n));
    }
    if n < 1024.0 * 1024.0 {
        return format!("{:.1} KB", n / 1024.0);
    }
    if n < 1024.0 * 1024.0 * 1024.0 {
        return format!("{:.1} MB", n / 1024.0 / 1024.0);
    }
    format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
}

fn ms_human(v: Option<&Value>) -> String {
    let ms = match v.and_then(|x| x.as_f64()) {
        Some(n) if n.is_finite() => n,
        _ => return "-".to_string(),
    };
    if ms < 1000.0 {
        return format!("{}ms", ms.round() as i64);
    }
    format!("{:.2}s", ms / 1000.0)
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn truncate_str(s: &str, max: usize) -> String {
    let count = char_len(s);
    if count <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = s.chars().take(keep).collect();
    out.push('…');
    out
}

fn pad_end(s: &str, width: usize) -> String {
    let len = char_len(s);
    if len >= width {
        s.to_string()
    } else {
        let mut out = s.to_string();
        out.push_str(&" ".repeat(width - len));
        out
    }
}

fn pad_start(s: &str, width: usize) -> String {
    let len = char_len(s);
    if len >= width {
        s.to_string()
    } else {
        let mut out = " ".repeat(width - len);
        out.push_str(s);
        out
    }
}

fn pad_start_zero(s: &str, width: usize) -> String {
    let len = char_len(s);
    if len >= width {
        s.to_string()
    } else {
        let mut out = "0".repeat(width - len);
        out.push_str(s);
        out
    }
}

fn json_compact(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".to_string())
}

fn json_pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "null".to_string())
}

// ------------------------------------------------------------------ errors

#[derive(Debug, Clone)]
struct CliError {
    code: String,
    message: String,
}

impl CliError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(sk::codes::INVALID_PARAMS, message)
    }
    fn generic(message: impl Into<String>) -> Self {
        Self::new("error", message)
    }
}

impl From<ClientError> for CliError {
    fn from(err: ClientError) -> Self {
        Self {
            code: err.code,
            message: err.message,
        }
    }
}

// ------------------------------------------------------------------ context

struct Ctx {
    flags: Flags,
    pos: Vec<String>,
    opt: Opt,
    exit_code: i32,
}

impl Ctx {
    fn socket_path_override(&self) -> Option<PathBuf> {
        self.flags.socket.as_ref().map(PathBuf::from)
    }

    fn resolved_socket_path(&self) -> PathBuf {
        self.socket_path_override()
            .unwrap_or_else(sk::socket_path)
    }

    fn spawn_timeout_ms(&self) -> u64 {
        match self.flags.timeout {
            Some(n) if n.is_finite() && n >= 0.0 => n as u64,
            Some(_) => 0,
            None => SPAWN_TIMEOUT_DEFAULT_MS,
        }
    }

    fn connect(&mut self, spawn: bool) -> Result<Client, CliError> {
        let socket = self.socket_path_override();
        let spawn_if_missing = spawn && !self.flags.no_spawn;
        let timeout = self.spawn_timeout_ms();
        let client = sk::ensure_daemon(socket.as_deref(), spawn_if_missing, timeout)?;
        Ok(client)
    }

    fn print_act_result(&self, res: &Value) {
        if self.flags.json {
            println!("{}", json_pretty(res));
            return;
        }
        let results = res
            .get("results")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for r in &results {
            let ok = field_truthy(r, "ok");
            let mark = if ok { "ok  " } else { "fail" };
            // JS: `${mark} ${padStart(2)} ${padEnd(16)} ${padStart(5)}ms  ${detail}` — no space inside detail
            let detail = if ok {
                match r.get("output") {
                    Some(Value::Object(map)) if !map.is_empty() => {
                        json_compact(r.get("output").unwrap())
                    }
                    _ => String::new(),
                }
            } else {
                let err = r.get("error").cloned().unwrap_or(Value::Null);
                format!(
                    "{}: {}",
                    field_string(&err, "code"),
                    field_string(&err, "message")
                )
            };
            let index = field_string(r, "index");
            let type_s = field_string(r, "type");
            let ms = field_string(r, "ms");
            println!(
                "{} {} {} {}ms  {}",
                mark,
                pad_start(&index, 2),
                pad_end(&type_s, 16),
                pad_start(&ms, 5),
                detail
            );
        }
        let count = results.len();
        let summary = if field_truthy(res, "ok") { "ok" } else { "FAILED" };
        println!(
            "{} — {} action(s), {}",
            summary,
            count,
            ms_human(res.get("ms"))
        );
    }

    fn run_actions(
        &mut self,
        actions: Value,
        stop_on_error: bool,
        timeout_ms: Option<u64>,
    ) -> Result<(), CliError> {
        let mut client = self.connect(true)?;
        let res = client.act_with_options(actions, stop_on_error, timeout_ms)?;
        client.close();
        self.print_act_result(&res);
        if !field_truthy(&res, "ok") {
            self.exit_code = 1;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ main

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&argv);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

fn run(argv: &[String]) -> i32 {
    if wants_version(argv) {
        println!("computer-use {} (protocol {})", VERSION, PROTOCOL);
        return 0;
    }
    if wants_help(argv) {
        print_help();
        return 0;
    }
    let parsed = parse_argv(argv);
    let mut ctx = Ctx {
        flags: parsed.flags,
        pos: parsed.pos,
        opt: parsed.opt,
        exit_code: 0,
    };
    let cmd = if ctx.pos.is_empty() {
        None
    } else {
        Some(ctx.pos.remove(0))
    };
    let cmd_name = cmd.clone().unwrap_or_else(|| "undefined".to_string());
    let result = match cmd.as_deref() {
        Some("status") => cmd_status(&mut ctx),
        Some("windows") | Some("ls") => cmd_windows(&mut ctx),
        Some("state") | Some("observe-window") => cmd_state(&mut ctx),
        Some("shot") | Some("screenshot") => cmd_shot(&mut ctx),
        Some("apps") => cmd_apps(&mut ctx),
        Some("launch") => cmd_launch(&mut ctx),
        Some("click") => cmd_click(&mut ctx),
        Some("move") => cmd_move(&mut ctx),
        Some("type") => cmd_type(&mut ctx),
        Some("key") => cmd_key(&mut ctx),
        Some("scroll") => cmd_scroll(&mut ctx),
        Some("drag") => cmd_drag(&mut ctx),
        Some("act") => cmd_act(&mut ctx),
        Some("flow") => cmd_flow(&mut ctx),
        Some("text") | Some("read") => cmd_text(&mut ctx),
        Some("find") => cmd_find(&mut ctx),
        Some("click-text") | Some("clicktext") => cmd_click_text(&mut ctx),
        Some("observe") => cmd_observe(&mut ctx),
        Some("status-set") => cmd_status_set(&mut ctx),
        Some("cancel") | Some("stop") => cmd_cancel(&mut ctx),
        Some("audit") => cmd_audit(&mut ctx),
        Some("doctor") => cmd_doctor(&mut ctx),
        Some("daemon") => cmd_daemon(&mut ctx),
        Some("demo") => cmd_demo(&mut ctx),
        _ => {
            eprintln!("unknown command: {}", cmd_name);
            print_help();
            return 2;
        }
    };
    match result {
        Ok(()) => ctx.exit_code,
        Err(err) => {
            eprintln!("error: {} [{}]", err.message, err.code);
            1
        }
    }
}

// ------------------------------------------------------------------ commands

fn cmd_status(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let h = client.hello()?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&h));
        return Ok(());
    }
    let session = h.get("session").cloned().unwrap_or(Value::Null);
    let st = field_or(&session, "status", "idle");
    let st_label = session
        .get("statusLabel")
        .filter(|v| truthy(v))
        .map(|v| format!(" · {}", js_to_string(v)))
        .unwrap_or_default();
    let backend = h.get("backend").cloned().unwrap_or(Value::Null);
    let backend_native = field_truthy(&backend, "native");
    // serde_json maps are key-sorted; print capabilities in the canonical JS
    // order (anything unknown is appended afterwards).
    let caps = backend
        .get("capabilities")
        .and_then(|v| v.as_object())
        .map(|m| {
            const CANON: [&str; 6] = ["windows", "ax", "screenshot", "input", "apps", "clipboard"];
            let mut names: Vec<&str> = CANON
                .iter()
                .filter(|k| m.get(**k).map(truthy).unwrap_or(false))
                .copied()
                .collect();
            for (k, v) in m.iter() {
                if truthy(v) && !CANON.contains(&k.as_str()) {
                    names.push(k.as_str());
                }
            }
            names.join(" · ")
        })
        .unwrap_or_default();
    let last_frame = session
        .get("lastFrame")
        .filter(|v| truthy(v))
        .map(|lf| format!("#{}", field_string(lf, "seq")))
        .unwrap_or_else(|| "none".to_string());
    println!(
        "◆ computer-use v{}   ● {}{}   pid {} · up {}",
        field_string(&h, "version"),
        st,
        st_label,
        field_string(&h, "pid"),
        ms_human(h.get("uptime_ms"))
    );
    println!(
        "  backend   {}{}  display {}",
        field_string(&backend, "id"),
        if backend_native { "" } else { " (non-native)" },
        field_or(&h, "display", "-")
    );
    println!("  caps      {}", caps);
    println!(
        "  session   seq {}  observing {}  last frame {}",
        field_or(&session, "seq", "0"),
        if field_truthy(&session, "observing") { "yes" } else { "no" },
        last_frame
    );
    println!("  runtime   {}", field_string(&h, "runtime_dir"));
    println!("  state     {}", field_string(&h, "state_dir"));
    println!("  config    {}", field_string(&h, "config_path"));
    println!(
        "  dashboard http://127.0.0.1:{}/  (token in daemon.json)",
        field_string(&h, "http_port")
    );
    Ok(())
}

struct Column {
    key: &'static str,
    header: &'static str,
    max: usize,
}

fn print_table(rows: &[Value], columns: &[Column]) {
    let widths: Vec<usize> = columns
        .iter()
        .map(|col| {
            let mut w = char_len(col.header);
            for r in rows {
                let cell = field_or(r, col.key, "");
                w = w.max(char_len(&cell));
            }
            w.min(col.max)
        })
        .collect();
    let head = columns
        .iter()
        .enumerate()
        .map(|(i, col)| pad_end(col.header, widths[i]))
        .collect::<Vec<_>>()
        .join("  ");
    println!("{}", head);
    let sep_len = 96usize.min(20usize.max(char_len(&head)));
    println!("{}", "─".repeat(sep_len));
    for r in rows {
        let line = columns
            .iter()
            .enumerate()
            .map(|(i, col)| {
                let text = truncate_str(&field_or(r, col.key, ""), widths[i]);
                pad_end(&text, widths[i])
            })
            .collect::<Vec<_>>()
            .join("  ");
        println!("{}", line);
    }
}

fn cmd_windows(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let res = client.list_windows()?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    let count = res.get("count").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if count == 0.0 {
        println!("no windows");
        return Ok(());
    }
    let windows = res
        .get("windows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let rows: Vec<Value> = windows
        .iter()
        .map(|w| {
            json!({
                "id": w.get("id").cloned().unwrap_or(Value::Null),
                "app": w.get("app").cloned().unwrap_or(Value::Null),
                "type": w.get("window_type").cloned().unwrap_or(Value::Null),
                "f": if field_truthy(w, "focused") { "*" } else { "" },
                "geometry": format!(
                    "{}×{} @ {},{}",
                    field_string(w, "width"),
                    field_string(w, "height"),
                    field_string(w, "x"),
                    field_string(w, "y")
                ),
                "title": w.get("title").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    let columns = [
        Column { key: "id", header: "ID", max: 12 },
        Column { key: "app", header: "APP", max: 22 },
        Column { key: "type", header: "TYPE", max: 10 },
        Column { key: "f", header: "", max: 1 },
        Column { key: "geometry", header: "GEOMETRY", max: 18 },
        Column { key: "title", header: "TITLE", max: 70 },
    ];
    print_table(&rows, &columns);
    println!("{} window(s)", js_number_str(count));
    Ok(())
}

fn cmd_state(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    if let Some(raw) = ctx.pos.first() {
        let n = parse_js_number(raw);
        if !n.is_finite() {
            client.close();
            return Err(CliError::invalid_params(format!(
                "window id must be a number, got \"{}\"",
                raw
            )));
        }
    }
    let window_id: Option<f64> = match ctx.pos.first() {
        Some(raw) if !raw.is_empty() => Some(parse_js_number(raw)),
        _ => ctx.opt.window,
    };
    let mut params = Map::new();
    if let Some(id) = window_id {
        params.insert("window_id".to_string(), number_to_json(id));
    }
    params.insert(
        "include_screenshot".to_string(),
        Value::Bool(!ctx.opt.no_shot),
    );
    if let Some(q) = &ctx.opt.query {
        if !q.is_empty() {
            params.insert("query".to_string(), Value::String(q.clone()));
        }
    }
    let res = client.window_state(Value::Object(params))?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    let w = res.get("window").cloned().unwrap_or(Value::Null);
    println!(
        "◆ window {}  {}  ({})  {}×{} @ {},{}{}",
        field_or(&w, "id", "?"),
        field_or(&w, "title", ""),
        field_or(&w, "app", "?"),
        field_string(&w, "width"),
        field_string(&w, "height"),
        field_string(&w, "x"),
        field_string(&w, "y"),
        if field_truthy(&w, "focused") { "  ● focused" } else { "" }
    );
    if let Some(shots) = res.get("screenshots").and_then(|v| v.as_array()) {
        for s in shots {
            println!(
                "screenshot  {}  {}×{}  {}",
                field_string(s, "path"),
                field_or(s, "width", "?"),
                field_or(s, "height", "?"),
                format_bytes(s.get("bytes"))
            );
        }
    }
    let ax = res.get("ax").cloned().unwrap_or(Value::Null);
    println!(
        "ax source {}   nodes {}{}",
        field_string(&res, "ax_tree_source"),
        field_string(&ax, "nodes"),
        if field_truthy(&ax, "truncated") { " (truncated)" } else { "" }
    );
    println!();
    let text = ax.get("text").map(|v| js_to_string(v)).unwrap_or_default();
    if text.is_empty() {
        println!("(empty accessibility tree)");
    } else {
        println!("{}", text);
    }
    Ok(())
}

fn cmd_shot(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let window_id: Option<f64> = match ctx.pos.first() {
        Some(raw) if !raw.is_empty() => Some(parse_js_number(raw)),
        _ => ctx.opt.window,
    };
    let mut params = Map::new();
    if let Some(id) = window_id {
        params.insert("window_id".to_string(), number_to_json(id));
    }
    let mut res = client.screenshot(Value::Object(params))?;
    client.close();
    let mut final_path = field_string(&res, "path");
    if let Some(out) = &ctx.opt.out {
        let src = field_string(&res, "path");
        std::fs::copy(&src, out).map_err(|e| {
            CliError::generic(format!("failed to copy {} to {}: {}", src, out, e))
        })?;
        let out_path = Path::new(out);
        if out_path.is_absolute() {
            final_path = out.to_string();
        } else {
            let cwd = std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".to_string());
            final_path = format!("{}/{}", cwd.trim_end_matches('/'), out);
        }
    }
    if ctx.flags.json {
        let mut obj = match res.take() {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        obj.insert("path".to_string(), Value::String(final_path));
        println!("{}", json_pretty(&Value::Object(obj)));
        return Ok(());
    }
    println!("{}", final_path);
    Ok(())
}

fn cmd_apps(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let res = client.apps_list()?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    let apps = res
        .get("apps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if apps.is_empty() {
        println!("no apps");
        return Ok(());
    }
    for a in &apps {
        let win_count = a
            .get("windows")
            .and_then(|v| v.as_array())
            .map(|v| v.len())
            .unwrap_or(0);
        let suffix = if win_count > 0 {
            format!("  ({} window{})", win_count, if win_count > 1 { "s" } else { "" })
        } else {
            String::new()
        };
        println!("{}  {}{}", field_string(a, "id"), field_string(a, "name"), suffix);
    }
    Ok(())
}

fn cmd_launch(ctx: &mut Ctx) -> Result<(), CliError> {
    let joined = ctx.pos.join(" ");
    let app = if !joined.is_empty() {
        Some(joined)
    } else {
        ctx.opt.app.clone().filter(|s| !s.is_empty())
    };
    let app = match app {
        Some(a) => a,
        None => return Err(CliError::invalid_params("usage: computer-use launch <app>")),
    };
    let mut client = ctx.connect(true)?;
    let res = client.apps_launch(&app)?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_compact(&res));
        return Ok(());
    }
    println!("launched {}", app);
    Ok(())
}

fn num_arg(s: Option<&String>, name: &str) -> Result<Value, CliError> {
    let display = match s {
        Some(v) => v.as_str(),
        None => "undefined",
    };
    let n = match s {
        Some(v) => parse_js_number(v),
        None => f64::NAN,
    };
    if !n.is_finite() {
        return Err(CliError::invalid_params(format!(
            "expected a number for {}, got \"{}\"",
            name, display
        )));
    }
    Ok(number_to_json(n))
}

fn cmd_click(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut action = Map::new();
    action.insert("type".to_string(), json!("click"));
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    if let (Some(x), Some(y)) = (ctx.pos.first(), ctx.pos.get(1)) {
        action.insert("x".to_string(), num_arg(Some(x), "x")?);
        action.insert("y".to_string(), num_arg(Some(y), "y")?);
    }
    if let Some(button) = &ctx.opt.button {
        if !button.is_empty() {
            action.insert("button".to_string(), Value::String(button.clone()));
        }
    }
    if let Some(count) = ctx.opt.count {
        if count != 0.0 && !count.is_nan() {
            action.insert("count".to_string(), number_to_json(count));
        }
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn cmd_move(ctx: &mut Ctx) -> Result<(), CliError> {
    let x = num_arg(ctx.pos.first(), "x")?;
    let y = num_arg(ctx.pos.get(1), "y")?;
    let mut action = Map::new();
    action.insert("type".to_string(), json!("move"));
    action.insert("x".to_string(), x);
    action.insert("y".to_string(), y);
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn cmd_type(ctx: &mut Ctx) -> Result<(), CliError> {
    let text = ctx.pos.join(" ");
    if text.is_empty() {
        return Err(CliError::invalid_params("usage: computer-use type <text>"));
    }
    let mut action = Map::new();
    action.insert("type".to_string(), json!("type_text"));
    action.insert("text".to_string(), Value::String(text));
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn cmd_key(ctx: &mut Ctx) -> Result<(), CliError> {
    let key = match ctx.pos.first() {
        Some(k) if !k.is_empty() => k.clone(),
        _ => {
            return Err(CliError::invalid_params(
                "usage: computer-use key <chord>  e.g. ctrl+a",
            ))
        }
    };
    let mut action = Map::new();
    action.insert("type".to_string(), json!("press_key"));
    action.insert("key".to_string(), Value::String(key));
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn cmd_scroll(ctx: &mut Ctx) -> Result<(), CliError> {
    let direction = match ctx.pos.first() {
        Some(d) if !d.is_empty() => d.clone(),
        _ => {
            return Err(CliError::invalid_params(
                "usage: computer-use scroll <up|down|left|right> [pixels] [--at x,y]",
            ))
        }
    };
    let mut action = Map::new();
    action.insert("type".to_string(), json!("scroll"));
    action.insert("direction".to_string(), Value::String(direction));
    if let Some(pixels) = ctx.pos.get(1) {
        if !pixels.is_empty() {
            action.insert("pixels".to_string(), num_arg(Some(pixels), "pixels")?);
        }
    }
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    if let Some(x) = ctx.opt.x {
        action.insert("x".to_string(), number_to_json(x));
        if let Some(y) = ctx.opt.y {
            action.insert("y".to_string(), number_to_json(y));
        }
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn cmd_drag(ctx: &mut Ctx) -> Result<(), CliError> {
    let x1 = num_arg(ctx.pos.first(), "x1")?;
    let y1 = num_arg(ctx.pos.get(1), "y1")?;
    let x2 = num_arg(ctx.pos.get(2), "x2")?;
    let y2 = num_arg(ctx.pos.get(3), "y2")?;
    let path = json!([
        { "x": x1, "y": y1 },
        { "x": x2, "y": y2 },
    ]);
    let mut action = Map::new();
    action.insert("type".to_string(), json!("drag"));
    action.insert("path".to_string(), path);
    if let Some(w) = ctx.opt.window.map(number_to_json) {
        action.insert("window_id".to_string(), w);
    }
    ctx.run_actions(json!([Value::Object(action)]), true, None)
}

fn read_stdin_all() -> Result<String, CliError> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| CliError::generic(format!("failed to read stdin: {}", e)))?;
    Ok(buf)
}

fn cmd_act(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut text = ctx.pos.join(" ");
    if text == "-" || text.is_empty() {
        text = read_stdin_all()?;
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| CliError::invalid_params(format!("invalid JSON for act: {}", e)))?;
    let actions = if parsed.is_array() {
        parsed.clone()
    } else if let Some(actions) = parsed.get("actions").filter(|v| !v.is_null()) {
        actions.clone()
    } else {
        json!([parsed])
    };
    let stop_on_error = if parsed.is_object() {
        parsed.get("stop_on_error").map(|v| v != &Value::Bool(false)).unwrap_or(true)
    } else {
        true
    };
    ctx.run_actions(actions, stop_on_error, None)
}


// ------------------------------------------------------------------ flows + reader (text-first, no screenshots)

fn parse_flow_arg(raw: Option<&String>) -> Result<Value, CliError> {
    let src = match raw {
        None => read_stdin_all()?,
        Some(s) if s == "-" => read_stdin_all()?,
        Some(s) => s.clone(),
    };
    let v: Value = serde_json::from_str(&src)
        .map_err(|e| CliError::invalid_params(format!("flow: invalid JSON: {}", e)))?;
    if v.is_array() {
        return Ok(json!({ "steps": v }));
    }
    if v.is_object() && v.get("steps").map(|s| s.is_array()).unwrap_or(false) {
        return Ok(v);
    }
    Err(CliError::invalid_params(
        "flow: expected a JSON array of steps or {\"steps\": [...]}",
    ))
}

fn cmd_flow(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut flow = parse_flow_arg(ctx.pos.first())?;
    if let Some(w) = ctx.opt.window {
        if let Some(o) = flow.as_object_mut() {
            if o.get("window_id").map(|v| v.is_null()).unwrap_or(true) {
                o.insert("window_id".to_string(), number_to_json(w));
            }
        }
    }
    let mut client = ctx.connect(true)?;
    let res = client.flow(flow)?;
    client.close();
    let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        if !ok {
            ctx.exit_code = 1;
        }
        return Ok(());
    }
    println!(
        "◆ flow  {}  {}  window {}",
        if ok { "ok" } else { "FAILED" },
        ms_human(res.get("ms")),
        field_string(&res, "window_id")
    );
    let steps = res.get("steps").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    for s in &steps {
        let s_ok = s.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let mark = if s_ok { "ok  " } else { "fail" };
        let op = s.get("op").and_then(|v| v.as_str()).unwrap_or("?").to_string();
        let detail = if s_ok {
            match s.get("output") {
                Some(Value::Object(m)) if !m.is_empty() => json_compact(s.get("output").unwrap()),
                _ => String::new(),
            }
        } else {
            let err = s.get("error").cloned().unwrap_or(Value::Null);
            format!("{}: {}", field_string(&err, "code"), field_string(&err, "message"))
        };
        println!(
            "  [{}] {} {} {}ms  {}",
            pad_start(&field_string(s, "index"), 2),
            pad_end(&op, 10),
            mark,
            pad_start(&field_string(s, "ms"), 6),
            detail
        );
    }
    if let Some(data) = res.get("data") {
        if let Some(text) = data.get("text").and_then(|v| v.as_str()) {
            println!();
            println!("--- text ---");
            println!("{}", text);
        }
        if let Some(matches) = data.get("matches").and_then(|v| v.as_array()) {
            println!("matches: {}", json_compact(&Value::Array(matches.clone())));
        }
        if let Some(shots) = data.get("screenshots").and_then(|v| v.as_array()) {
            for s in shots {
                println!("screenshot: {}", field_string(s, "path"));
            }
        }
    }
    if !ok {
        ctx.exit_code = 1;
    }
    Ok(())
}

fn cmd_text(ctx: &mut Ctx) -> Result<(), CliError> {
    let window_id = match ctx.pos.first() {
        Some(raw) => {
            let n = parse_js_number(raw);
            if !n.is_finite() {
                return Err(CliError::invalid_params(format!(
                    "window id must be a number, got \"{}\"",
                    raw
                )));
            }
            Some(number_to_json(n))
        }
        None => ctx.opt.window.map(number_to_json),
    };
    let mut params = Map::new();
    if let Some(w) = window_id {
        params.insert("window_id".to_string(), w);
    }
    if let Some(m) = ctx.opt.max {
        if m.is_finite() {
            params.insert("max_lines".to_string(), number_to_json(m));
        }
    }
    let mut client = ctx.connect(true)?;
    let res = client.page_read(Value::Object(params))?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    let truncated = res.get("truncated").and_then(|v| v.as_bool()).unwrap_or(false);
    println!(
        "◆ text {}  {}{}  {} lines",
        field_string(&res, "window_id"),
        field_string(&res, "title"),
        if truncated { "  (truncated)" } else { "" },
        field_string(&res, "lines")
    );
    let url = res.get("url").and_then(|v| v.as_str()).unwrap_or("");
    if !url.is_empty() {
        println!("  url {}", url);
    }
    println!();
    let text = res.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if text.is_empty() {
        println!("(no readable text)");
    } else {
        println!("{}", text);
    }
    Ok(())
}

fn cmd_find(ctx: &mut Ctx) -> Result<(), CliError> {
    let query = ctx.pos.join(" ");
    if query.is_empty() {
        return Err(CliError::invalid_params("usage: computer-use find <text> [--window ID]"));
    }
    let mut params = Map::new();
    params.insert("query".to_string(), Value::String(query.clone()));
    if let Some(w) = ctx.opt.window {
        params.insert("window_id".to_string(), number_to_json(w));
    }
    let mut client = ctx.connect(true)?;
    let res = client.page_find(Value::Object(params))?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    println!(
        "◆ find \"{}\"  window {}  {} match(es)",
        query,
        field_string(&res, "window_id"),
        field_string(&res, "count")
    );
    let matches = res.get("matches").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    for m in &matches {
        let value = m.get("value").and_then(|v| v.as_str()).unwrap_or("");
        let eid = m.get("element_id").and_then(|v| v.as_str()).unwrap_or("");
        let actions: Vec<String> = m
            .get("actions")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(|x| js_to_string(x)).collect())
            .unwrap_or_default();
        let mut line = format!(
            "  {} \"{}\"",
            field_string(m, "role"),
            field_string(m, "name")
        );
        if !value.is_empty() {
            line.push_str(&format!(" = \"{}\"", value));
        }
        if !eid.is_empty() {
            line.push_str(&format!("  id={}", eid));
        }
        if !actions.is_empty() {
            line.push_str(&format!("  actions=[{}]", actions.join(",")));
        }
        println!("{}", line);
    }
    Ok(())
}

fn cmd_click_text(ctx: &mut Ctx) -> Result<(), CliError> {
    let needle = ctx.pos.join(" ");
    if needle.is_empty() {
        return Err(CliError::invalid_params("usage: computer-use click-text <text> [--window ID]"));
    }
    let mut params = Map::new();
    params.insert("steps".to_string(), json!([{ "click_text": needle }]));
    if let Some(w) = ctx.opt.window {
        params.insert("window_id".to_string(), number_to_json(w));
    }
    let mut client = ctx.connect(true)?;
    let res = client.flow(Value::Object(params))?;
    client.close();
    let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        if !ok {
            ctx.exit_code = 1;
        }
        return Ok(());
    }
    let step = res.get("steps").and_then(|v| v.as_array()).and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
    let s_ok = step.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if s_ok {
        let out = step.get("output").cloned().unwrap_or(Value::Null);
        let clicked = out.get("clicked").and_then(|v| v.as_str()).unwrap_or(&needle).to_string();
        let role = out.get("role").and_then(|v| v.as_str()).unwrap_or("?").to_string();
        println!("clicked \"{}\"  ({})  {}", clicked, role, ms_human(res.get("ms")));
    } else {
        let err = step.get("error").cloned().unwrap_or(Value::Null);
        println!("click-text failed: {}: {}", field_string(&err, "code"), field_string(&err, "message"));
        ctx.exit_code = 1;
    }
    Ok(())
}

fn cmd_observe(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let fps = ctx.opt.fps.unwrap_or(2.0);
    let seconds = ctx.opt.seconds.unwrap_or(5.0);
    let mut params = Map::new();
    params.insert("fps".to_string(), number_to_json(fps));
    if let Some(w) = ctx.opt.window {
        params.insert("window_id".to_string(), number_to_json(w));
    }
    let info = client.observe_start(Value::Object(params))?;
    if ctx.flags.json {
        println!("{}", json_compact(&info));
    } else {
        println!(
            "observing at {} fps ({} ms) — {}s, ctrl-c to stop",
            field_string(&info, "fps"),
            field_string(&info, "interval_ms"),
            js_number_str(seconds)
        );
    }
    let _ = client.subscribe_events();
    let total_ms = if seconds.is_finite() {
        (seconds.max(1.0) * 1000.0) as u64
    } else {
        1000
    };
    let deadline = Instant::now() + Duration::from_millis(total_ms);
    let mut frames: u64 = 0;
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining_ms = deadline.saturating_duration_since(now).as_millis() as u64;
        if remaining_ms == 0 {
            break;
        }
        match client.poll_event(remaining_ms) {
            Ok(Some(ev)) => {
                let ev_type = field_string(&ev, "type");
                if ev_type == "obs.frame" {
                    frames += 1;
                    if ctx.flags.json {
                        println!("{}", json_compact(&ev));
                    } else {
                        let seq = pad_start_zero(&field_string(&ev, "seq"), 4);
                        println!(
                            "#{}  {}  {}×{}  {}  {}",
                            seq,
                            if field_truthy(&ev, "changed") { "changed" } else { "same   " },
                            field_or(&ev, "width", "?"),
                            field_or(&ev, "height", "?"),
                            format_bytes(ev.get("bytes")),
                            field_string(&ev, "path")
                        );
                    }
                } else if ev_type == "obs.error" && !ctx.flags.json {
                    eprintln!("obs error: {}", field_string(&ev, "message"));
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
    let _ = client.observe_stop();
    client.close();
    if !ctx.flags.json {
        println!("{} frame(s)", frames);
    }
    Ok(())
}

fn cmd_status_set(ctx: &mut Ctx) -> Result<(), CliError> {
    let state = ctx.pos.first().cloned();
    let label = if ctx.pos.len() > 1 {
        ctx.pos[1..].join(" ")
    } else {
        String::new()
    };
    let state_for_send = state.clone().unwrap_or_default();
    let mut client = ctx.connect(true)?;
    client.status_set(
        &state_for_send,
        if label.is_empty() {
            None
        } else {
            Some(label.as_str())
        },
    )?;
    client.close();
    println!(
        "status set to {}",
        state.unwrap_or_else(|| "undefined".to_string())
    );
    Ok(())
}

fn cmd_cancel(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    client.cancel()?;
    client.close();
    println!("cancel signalled");
    Ok(())
}

fn cmd_audit(ctx: &mut Ctx) -> Result<(), CliError> {
    let n = match ctx.opt.n {
        Some(v) if v.is_finite() => v as i64,
        _ => 20,
    };
    let mut client = ctx.connect(true)?;
    let res = client.audit_tail(n)?;
    client.close();
    if ctx.flags.json {
        println!("{}", json_pretty(&res));
        return Ok(());
    }
    let lines = res
        .get("lines")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if lines.is_empty() {
        println!("audit log is empty");
        return Ok(());
    }
    for l in &lines {
        let ts = field_or(l, "ts", "");
        let mark = if field_truthy(l, "ok") { "ok  " } else { "fail" };
        let type_s = field_or(l, "type", "");
        let ms = field_or(l, "ms", "");
        let err = match l.get("error") {
            Some(v) if truthy(v) => js_to_string(v),
            _ => String::new(),
        };
        println!(
            "{}  {}  {} {}ms  {}",
            ts,
            mark,
            pad_end(&type_s, 18),
            pad_start(&ms, 5),
            err
        );
    }
    Ok(())
}

fn pid_alive(pid: i64) -> bool {
    pid > 0 && Path::new(&format!("/proc/{}", pid)).exists()
}

fn cmd_daemon(ctx: &mut Ctx) -> Result<(), CliError> {
    let sub = ctx
        .pos
        .first()
        .cloned()
        .unwrap_or_else(|| "status".to_string());
    if sub == "logs" {
        let f = sk::logs_dir().join("daemon.log");
        if !f.exists() {
            println!("no daemon log yet");
            return Ok(());
        }
        let content = std::fs::read_to_string(&f)
            .map_err(|e| CliError::generic(format!("failed to read {}: {}", f.display(), e)))?;
        let trimmed = content.trim();
        let lines: Vec<&str> = trimmed.split('\n').collect();
        let n = match ctx.opt.n {
            Some(v) if v.is_finite() => v as i64,
            _ => 30,
        };
        let selected: Vec<&str> = if n > 0 {
            let n_usize = n as usize;
            if lines.len() > n_usize {
                lines[lines.len() - n_usize..].to_vec()
            } else {
                lines.clone()
            }
        } else if n < 0 {
            let skip = (-n) as usize;
            if skip < lines.len() {
                lines[skip..].to_vec()
            } else {
                Vec::new()
            }
        } else {
            lines.clone()
        };
        println!("{}", selected.join("\n"));
        return Ok(());
    }
    if sub == "stop" {
        let sock = ctx.resolved_socket_path();
        let stopped = (|| -> Result<(), ClientError> {
            let mut client = Client::connect(&sock)?;
            client.shutdown()?;
            client.close();
            Ok(())
        })();
        if stopped.is_ok() {
            println!("daemon stopped");
            return Ok(());
        }
        if let Some(info) = sk::read_daemon_info() {
            if let Some(pid) = info.get("pid").and_then(|v| v.as_i64()) {
                if pid_alive(pid) {
                    let signalled = Command::new("kill")
                        .arg(pid.to_string())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if signalled {
                        println!("daemon stopped (signalled pid {})", pid);
                    } else {
                        println!("daemon not running (could not signal pid {})", pid);
                    }
                } else {
                    println!(
                        "daemon not running (stale daemon.json: pid {} is not alive)",
                        pid
                    );
                }
                return Ok(());
            }
        }
        println!("daemon not running");
        return Ok(());
    }
    if sub == "start" {
        let mut client = ctx.connect(true)?;
        let h = client.hello()?;
        client.close();
        let backend = h.get("backend").cloned().unwrap_or(Value::Null);
        println!(
            "daemon running (pid {}, backend {})",
            field_string(&h, "pid"),
            field_string(&backend, "id")
        );
        return Ok(());
    }
    // status
    let sock = ctx.resolved_socket_path();
    match Client::connect(&sock).and_then(|mut c| {
        let h = c.hello();
        c.close();
        h
    }) {
        Ok(h) => {
            let backend = h.get("backend").cloned().unwrap_or(Value::Null);
            println!(
                "running  pid {}  backend {}  socket {}/computer-used.sock",
                field_string(&h, "pid"),
                field_string(&backend, "id"),
                field_string(&h, "runtime_dir")
            );
        }
        Err(_) => {
            println!("not running");
            ctx.exit_code = 1;
        }
    }
    Ok(())
}

struct DoctorCheck {
    name: &'static str,
    ok: bool,
    detail: String,
}

fn node_version_check() -> (bool, String) {
    match Command::new("node").arg("--version").output() {
        Ok(out) if out.status.success() => {
            let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let major = version
                .trim_start_matches('v')
                .split('.')
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            (major >= 20, version)
        }
        _ => (true, "not required (rust build)".to_string()),
    }
}

fn cmd_doctor(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut checks: Vec<DoctorCheck> = Vec::new();
    let (node_ok, node_detail) = node_version_check();
    checks.push(DoctorCheck {
        name: "node version",
        ok: node_ok,
        detail: node_detail,
    });
    let runtime = sk::runtime_dir();
    checks.push(DoctorCheck {
        name: "runtime dir",
        ok: runtime.exists(),
        detail: runtime.to_string_lossy().into_owned(),
    });
    let state = sk::state_dir();
    checks.push(DoctorCheck {
        name: "state dir",
        ok: state.exists(),
        detail: state.to_string_lossy().into_owned(),
    });
    let cfg = sk::config_path();
    let cfg_exists = cfg.exists();
    checks.push(DoctorCheck {
        name: "config file",
        ok: cfg_exists,
        detail: if cfg_exists {
            cfg.to_string_lossy().into_owned()
        } else {
            "(defaults in use)".to_string()
        },
    });
    let display = std::env::var("DISPLAY").ok().filter(|s| !s.is_empty());
    checks.push(DoctorCheck {
        name: "DISPLAY",
        ok: display.is_some(),
        detail: display.unwrap_or_else(|| "(unset)".to_string()),
    });
    let sock = ctx.resolved_socket_path();
    match Client::connect(&sock).and_then(|mut c| {
        let h = c.hello();
        c.close();
        h
    }) {
        Ok(h) => {
            let backend = h.get("backend").cloned().unwrap_or(Value::Null);
            checks.push(DoctorCheck {
                name: "daemon",
                ok: true,
                detail: format!(
                    "pid {}  {}",
                    field_string(&h, "pid"),
                    field_string(&backend, "id")
                ),
            });
            checks.push(DoctorCheck {
                name: "backend native",
                ok: field_truthy(&backend, "native"),
                detail: field_string(&backend, "id"),
            });
        }
        Err(_) => {
            checks.push(DoctorCheck {
                name: "daemon",
                ok: false,
                detail: "not running (will auto-start on use)".to_string(),
            });
        }
    }
    if ctx.flags.json {
        let arr: Vec<Value> = checks
            .iter()
            .map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail}))
            .collect();
        println!("{}", json_pretty(&json!({ "checks": arr })));
        return Ok(());
    }
    for ch in &checks {
        println!(
            "{} {} {}",
            if ch.ok { "✔" } else { "•" },
            pad_end(ch.name, 16),
            ch.detail
        );
    }
    Ok(())
}

fn cmd_demo(ctx: &mut Ctx) -> Result<(), CliError> {
    let mut client = ctx.connect(true)?;
    let h = client.hello()?;
    let wins = client.list_windows()?;
    let windows = wins
        .get("windows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let target = windows
        .iter()
        .find(|w| w.get("window_type").and_then(|v| v.as_str()) == Some("normal"))
        .or_else(|| windows.first())
        .cloned();
    let target = match target {
        Some(t) => t,
        None => {
            return Err(CliError::generic(
                "Cannot read properties of undefined (reading 'title')",
            ))
        }
    };
    let backend = h.get("backend").cloned().unwrap_or(Value::Null);
    println!(
        "backend {}: {} window(s); target: {}",
        field_string(&backend, "id"),
        field_string(&wins, "count"),
        field_string(&target, "title")
    );
    let target_id = target.get("id").cloned().unwrap_or(Value::Null);
    let target_id_str = js_to_string(&target_id);
    let actions = json!([
        { "type": "activate_window", "window_id": target_id },
        { "type": "click", "element_id": format!("m:{}:search", target_id_str), "window_id": target_id },
        { "type": "type_text", "text": "computer-use demo", "window_id": target_id },
    ]);
    let res = client.act_with_options(actions, true, None)?;
    let ok = field_truthy(&res, "ok");
    println!("actions: {}", if ok { "ok" } else { "FAILED" });
    println!("demo done");
    client.close();
    Ok(())
}

// ------------------------------------------------------------------ help

fn print_help() {
    println!(
        "◆ computer-use v{}  —  computer use for any harness

USAGE
  computer-use <command> [args] [--json] [--socket PATH] [--timeout MS] [--no-spawn]

OBSERVE
  status                        daemon + session status
  windows | ls                  list windows
  state [window_id] [--query Q] [--no-shot]   window accessibility tree + screenshot path
  text [window_id] [--max N]    readable page text (AX tree, no screenshot): \"what does this window say?\"
  find <text> [--window ID]     text-addressable element lookup (role, element_id, actions)
  flow '<json>' | flow -        one-call recipe: goto/wait/read/extract/click_text/click/key/type/screenshot/sleep
  click-text <text>             click the element whose label matches (no coordinates needed)
  shot [window_id] [-o FILE]    screenshot (saved, path printed)
  observe [--fps N] [--seconds S] [--window ID]   stream observation frames
  apps                          list launchable apps

ACT
  click <x> <y> [--window ID]       (add --button left|right|middle, --count N)
  move <x> <y>                  move pointer
  type <text...>                type text
  key <chord>                   press key chord (e.g. \"ctrl+a\", \"Return\")
  scroll <up|down|left|right> [pixels] [--at x,y]
  drag <x1> <y1> <x2> <y2> [--window ID]
  launch <app>                  launch app
  act '<json>' | act -          run raw action(s) JSON (array or {{actions:[…]}})
  cancel                        signal user takeover (stops current batch)

SESSION
  status-set <state> [label]    idle|watching|acting|paused

DAEMON
  daemon start|stop|status|logs [-n N]
  audit [--n N]                 recent audited actions
  doctor                        environment check
  demo                          run the mock tour (mock backend only)

EXAMPLES
  computer-use windows
  computer-use state 1001 --query \"Search\"
  computer-use click 640 360 --window 1001
  computer-use type \"hello world\"; computer-use key Return

Environment: COMPUTER_USE_RUNTIME_DIR, COMPUTER_USE_STATE_DIR, COMPUTER_USE_CONFIG_DIR,
             COMPUTER_USE_BACKEND (auto|mock|vendor-linux|helper), COMPUTER_USE_LINUX_BIN, COMPUTER_USE_LOG.
",
        VERSION
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_help_detection_matches_js() {
        let v = vec!["status".to_string(), "--version".to_string()];
        assert!(wants_version(&v));
        assert!(!wants_help(&v));
        let v2 = vec!["version".to_string()];
        assert!(wants_version(&v2));
        let h = Vec::<String>::new();
        assert!(wants_help(&h));
        let h2 = vec!["help".to_string(), "state".to_string()];
        assert!(wants_help(&h2));
        let h3 = vec!["status".to_string(), "-h".to_string()];
        assert!(wants_help(&h3));
    }

    #[test]
    fn parses_global_flags_and_rest() {
        let argv: Vec<String> = vec![
            "status", "--json", "--quiet", "--no-spawn", "--socket", "/tmp/s.sock",
            "--timeout", "2500",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let p = parse_argv(&argv);
        assert!(p.flags.json);
        assert!(p.flags.quiet);
        assert!(p.flags.no_spawn);
        assert_eq!(p.flags.socket.as_deref(), Some("/tmp/s.sock"));
        assert_eq!(p.flags.timeout, Some(2500.0));
        assert_eq!(p.pos, vec!["status".to_string()]);
    }

    #[test]
    fn parses_command_flags() {
        let argv: Vec<String> = vec![
            "state", "1001", "--window", "7", "--query", "Search", "--no-shot",
            "--out", "shot.png", "--fps", "5", "--seconds", "1", "--n", "5",
            "--at", "10,20", "--app", "demo", "--title",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let p = parse_argv(&argv);
        assert_eq!(p.pos, vec!["state".to_string(), "1001".to_string()]);
        assert_eq!(p.opt.window, Some(7.0));
        assert_eq!(p.opt.query.as_deref(), Some("Search"));
        assert!(p.opt.no_shot);
        assert_eq!(p.opt.out.as_deref(), Some("shot.png"));
        assert_eq!(p.opt.fps, Some(5.0));
        assert_eq!(p.opt.seconds, Some(1.0));
        assert_eq!(p.opt.n, Some(5.0));
        assert_eq!(p.opt.x, Some(10.0));
        assert_eq!(p.opt.y, Some(20.0));
        assert_eq!(p.opt.app.as_deref(), Some("demo"));
        assert!(p.opt.title);
    }

    #[test]
    fn double_dash_stops_positional_parsing_and_equals_flags_go_to_extra() {
        let argv: Vec<String> = vec![
            "act", "--foo=bar", "--", "--not-a-flag", "x",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let p = parse_argv(&argv);
        assert_eq!(p.pos, vec!["act".to_string(), "--not-a-flag".to_string(), "x".to_string()]);
        assert_eq!(p.opt.extra.get("foo").map(String::as_str), Some("bar"));
    }

    #[test]
    fn number_conversion_and_formatting() {
        assert_eq!(number_to_json(1001.0), json!(1001));
        assert_eq!(number_to_json(f64::NAN), Value::Null);
        assert_eq!(format_bytes(Some(&json!(512))), "512 B");
        assert_eq!(format_bytes(Some(&json!(2048))), "2.0 KB");
        assert_eq!(format_bytes(None), "-");
        assert_eq!(ms_human(Some(&json!(42))), "42ms");
        assert_eq!(ms_human(Some(&json!(1500))), "1.50s");
        assert_eq!(pad_start_zero("5", 4), "0005");
        assert_eq!(pad_start("5", 3), "  5");
        assert_eq!(pad_end("ab", 4), "ab  ");
        assert_eq!(truncate_str("abcdef", 4), "abc…");
    }
}
