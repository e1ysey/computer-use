//! Append-only JSONL audit trail (port of src/daemon/audit.js).
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::util::{ensure_dir, iso_now};

pub struct AuditLog {
    pub file: PathBuf,
    pub max_bytes: u64,
    pub size: u64,
    /// Kept open (append mode, 0600) so each action costs one write, not open+chmod.
    handle: Option<fs::File>,
}

impl AuditLog {
    pub fn new(file: impl AsRef<Path>, max_bytes: u64) -> AuditLog {
        let file = file.as_ref().to_path_buf();
        let size = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let mut log = AuditLog { file, max_bytes, size, handle: None };
        log.handle = log.open_handle();
        log
    }

    fn open_handle(&self) -> Option<fs::File> {
        if let Some(parent) = self.file.parent() {
            let _ = ensure_dir(parent);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .custom_flags(libc::O_CLOEXEC)
                .open(&self.file)
                .ok()
        }
        #[cfg(not(unix))]
        {
            OpenOptions::new().create(true).append(true).open(&self.file).ok()
        }
    }

    pub fn append(&mut self, entry: &Value) {
        let mut rec = serde_json::Map::new();
        rec.insert("ts".into(), Value::String(iso_now()));
        if let Value::Object(o) = entry {
            for (k, v) in o {
                rec.insert(k.clone(), v.clone());
            }
        }
        let mut line = match serde_json::to_string(&Value::Object(rec)) {
            Ok(s) => s,
            Err(_) => return,
        };
        line.push('\n');
        if self.handle.is_none() {
            self.handle = self.open_handle();
        }
        let res = match self.handle.as_mut() {
            Some(f) => f.write_all(line.as_bytes()),
            None => return,
        };
        if res.is_ok() {
            self.size += line.len() as u64;
            if self.size > self.max_bytes {
                self.rotate();
            }
        }
    }

    pub fn rotate(&mut self) {
        self.handle = None; // close before renaming
        let mut rotated = self.file.clone().into_os_string();
        rotated.push(".1");
        let _ = fs::rename(&self.file, PathBuf::from(rotated));
        self.size = 0;
        self.handle = self.open_handle();
    }

    pub fn tail(&self, n: usize) -> Vec<Value> {
        let text = match fs::read_to_string(&self.file) {
            Ok(t) => t,
            Err(_) => return vec![],
        };
        let text = text.trim();
        if text.is_empty() {
            return vec![];
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let want = n.clamp(1, 1000);
        let start = lines.len().saturating_sub(want);
        lines[start..]
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap_or_else(|_| serde_json::json!({ "raw": l })))
            .collect()
    }
}
