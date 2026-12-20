//! Minimal structured logger — never writes to stdout (port of src/shared/logger.js).
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;
use computer_use_core::util::iso_now;

const LEVELS: [(&str, u8); 5] = [("debug", 10), ("info", 20), ("warn", 30), ("error", 40), ("silent", 99)];

pub struct Logger {
    name: String,
    level: u8,
    file: Option<Mutex<File>>,
}

impl Logger {
    pub fn new(name: &str, file: Option<PathBuf>) -> Logger {
        let level_name = std::env::var("COMPUTER_USE_LOG").unwrap_or_else(|_| "info".into()).to_lowercase();
        let level = LEVELS.iter().find(|(n, _)| *n == level_name).map(|(_, l)| *l).unwrap_or(20);
        let f = file.and_then(|p| {
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            OpenOptions::new().create(true).append(true).open(&p).ok()
        });
        Logger { name: name.to_string(), level, file: f.map(Mutex::new) }
    }

    fn emit(&self, lvl: &str, msg: &str, fields: Option<&Value>) {
        let lv = LEVELS.iter().find(|(n, _)| *n == lvl).map(|(_, l)| *l).unwrap_or(20);
        if lv < self.level {
            return;
        }
        let mut line = format!("{} {:<5} {} {}", iso_now(), lvl.to_uppercase(), self.name, msg);
        if let Some(f) = fields {
            line.push(' ');
            line.push_str(&serde_json::to_string(f).unwrap_or_default());
        }
        line.push('\n');
        match &self.file {
            Some(m) => {
                if let Ok(mut f) = m.lock() {
                    let _ = f.write_all(line.as_bytes());
                }
            }
            None => {
                if lvl == "debug" && std::env::var("COMPUTER_USE_LOG").as_deref() != Ok("debug") {
                    return;
                }
                eprint!("{}", line);
            }
        }
    }

    pub fn info(&self, msg: &str) {
        self.emit("info", msg, None);
    }
    pub fn info_f(&self, msg: &str, fields: Value) {
        self.emit("info", msg, Some(&fields));
    }
    pub fn warn_f(&self, msg: &str, fields: Value) {
        self.emit("warn", msg, Some(&fields));
    }
    pub fn error_f(&self, msg: &str, fields: Value) {
        self.emit("error", msg, Some(&fields));
    }
}
