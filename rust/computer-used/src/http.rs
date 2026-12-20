//! Tiny loopback HTTP/1.1 server (GET/POST + chunked SSE streams) — no deps.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        let lname = name.to_lowercase();
        self.headers.iter().find(|(k, _)| k.to_lowercase() == lname).map(|(_, v)| v.as_str())
    }
    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

pub enum HttpResponse {
    Ready { status: u16, headers: Vec<(String, String)>, body: Vec<u8> },
    Sse { headers: Vec<(String, String)>, initial: Vec<String>, rx: Receiver<String> },
}

impl HttpResponse {
    pub fn json(status: u16, body: &Value) -> HttpResponse {
        HttpResponse::Ready {
            status,
            headers: vec![("content-type".into(), "application/json".into()), ("cache-control".into(), "no-store".into())],
            body: serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let h = match (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    (Some(a), Some(b)) => Some((a << 4) | b),
                    _ => None,
                };
                if let Some(c) = h {
                    out.push(c);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const MAX_HEADER_BYTES: usize = 64 * 1024;

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
        if let Some(p) = find_header_end(&buf) {
            break p;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end - 4]).to_string();
    let mut lines = head.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let clen: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body: Vec<u8> = buf[header_end..].to_vec();
    while body.len() < clen {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
        if body.len() > 8 * 1024 * 1024 {
            break;
        }
    }
    body.truncate(clen);
    let (path, query_str) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };
    let mut query = Vec::new();
    if !query_str.is_empty() {
        for pair in query_str.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            query.push((percent_decode(k), percent_decode(v)));
        }
    }
    Some(HttpRequest { method, path, query, headers, body })
}

fn write_chunk(stream: &mut TcpStream, data: &str) -> std::io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    stream.write_all(format!("{:x}\r\n", data.len()).as_bytes())?;
    stream.write_all(data.as_bytes())?;
    stream.write_all(b"\r\n")
}

fn handle_conn(mut stream: TcpStream, handler: Arc<dyn Fn(&HttpRequest) -> HttpResponse + Send + Sync>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let req = match read_request(&mut stream) {
        Some(r) => r,
        None => return,
    };
    let resp = handler(&req);
    match resp {
        HttpResponse::Ready { status, headers, body } => {
            let mut out = format!("HTTP/1.1 {} {}\r\n", status, reason(status));
            for (k, v) in &headers {
                out.push_str(&format!("{}: {}\r\n", k, v));
            }
            out.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", body.len()));
            let _ = stream.write_all(out.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
        HttpResponse::Sse { headers, initial, rx } => {
            let mut out = format!("HTTP/1.1 200 {}\r\n", reason(200));
            for (k, v) in &headers {
                out.push_str(&format!("{}: {}\r\n", k, v));
            }
            out.push_str("transfer-encoding: chunked\r\n\r\n");
            if stream.write_all(out.as_bytes()).is_err() {
                return;
            }
            for chunk in &initial {
                if write_chunk(&mut stream, chunk).is_err() {
                    return;
                }
            }
            let _ = stream.flush();
            loop {
                match rx.recv_timeout(Duration::from_secs(15)) {
                    Ok(ev) => {
                        if write_chunk(&mut stream, &ev).is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if write_chunk(&mut stream, ": ping\n\n").is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if stream.flush().is_err() {
                    break;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
        }
    }
}

/// Accept loop (never returns).
pub fn serve(listener: TcpListener, handler: Arc<dyn Fn(&HttpRequest) -> HttpResponse + Send + Sync>) {
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let h = handler.clone();
                thread::spawn(move || handle_conn(s, h));
            }
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}
