//! Filesystem layout — identical to src/shared/paths.js.
//!
//!   runtime (0600, ephemeral): socket, daemon.json, frames/, tmp/
//!   state   (persistent):      logs/, audit.jsonl
//!   config  (persistent):      config.json
use std::path::PathBuf;

use crate::util::{ensure_dir, uid};

/// Home directory — same precedence as the CLI/client (`USERPROFILE` on Windows, then `HOME`),
/// so the daemon and `computer-use doctor` agree on where state/config live.
fn home_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(v) = std::env::var("USERPROFILE") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    match std::env::var("HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from("/"),
    }
}

pub fn runtime_dir() -> PathBuf {
    if let Ok(v) = std::env::var("COMPUTER_USE_RUNTIME_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Ok(v) = std::env::var("XDG_RUNTIME_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v).join("computer-use");
        }
    }
    std::env::temp_dir().join(format!("computer-use-{}", uid()))
}

pub fn state_dir() -> PathBuf {
    if let Ok(v) = std::env::var("COMPUTER_USE_STATE_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let base = match std::env::var("XDG_STATE_HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".local").join("state"),
    };
    base.join("computer-use")
}

pub fn config_dir() -> PathBuf {
    if let Ok(v) = std::env::var("COMPUTER_USE_CONFIG_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let base = match std::env::var("XDG_CONFIG_HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".config"),
    };
    base.join("computer-use")
}

pub fn socket_path() -> PathBuf {
    // Windows local IPC is a per-user named pipe (must match src/shared/paths.js).
    #[cfg(windows)]
    {
        return PathBuf::from(win_pipe_name());
    }
    #[cfg(not(windows))]
    {
        runtime_dir().join("computer-used.sock")
    }
}

/// Per-user named pipe name for Windows, matching the Node/Python clients.
/// When COMPUTER_USE_RUNTIME_DIR is set, a short FNV-1a hash of it is appended so
/// sandboxes get their own pipe (mirrors the unix socket living in the runtime
/// dir).
pub fn win_pipe_name() -> String {
    let rt = std::env::var("COMPUTER_USE_RUNTIME_DIR").ok().filter(|s| !s.is_empty());
    win_pipe_name_for(rt.as_deref().map(std::path::Path::new))
}

/// `win_pipe_name` for an explicit runtime dir (used by tests and by callers
/// that know the sandbox dir without mutating the process env).
pub fn win_pipe_name_for(runtime_dir: Option<&std::path::Path>) -> String {
    let user = std::env::var("USERNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let user: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let user = if user.is_empty() { "default".to_string() } else { user };
    let mut name = format!("computer-use-{}", user);
    if let Some(rt) = runtime_dir {
        let raw = rt.to_string_lossy();
        let norm = raw.trim_end_matches(['\\', '/']);
        let norm = if norm.is_empty() { "/" } else { norm };
        let mut h: u32 = 0x811c_9dc5;
        for b in norm.as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        name.push_str(&format!("-{:08x}", h));
    }
    format!("\\\\.\\pipe\\{}", name)
}

pub fn daemon_info_path() -> PathBuf {
    runtime_dir().join("daemon.json")
}

pub fn frames_dir() -> PathBuf {
    runtime_dir().join("frames")
}

pub fn tmp_dir() -> PathBuf {
    runtime_dir().join("tmp")
}

pub fn logs_dir() -> PathBuf {
    state_dir().join("logs")
}

pub fn audit_path() -> PathBuf {
    state_dir().join("audit.jsonl")
}

pub fn config_path() -> PathBuf {
    if let Ok(v) = std::env::var("COMPUTER_USE_CONFIG") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    config_dir().join("config.json")
}

/// Repo/package root: the directory that contains `helpers/` (walk up from the
/// executable, then the current directory).
pub fn package_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let mut p = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            if let Some(dir) = &p {
                if dir.join("helpers").join("linux").join("computer-use-helper-linux").exists() {
                    return dir.clone();
                }
                p = dir.parent().map(|x| x.to_path_buf());
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        return cwd;
    }
    PathBuf::from(".")
}

pub fn ensure_runtime_layout() -> std::io::Result<()> {
    ensure_dir(&runtime_dir())?;
    ensure_dir(&frames_dir())?;
    ensure_dir(&tmp_dir())?;
    ensure_dir(&state_dir())?;
    ensure_dir(&logs_dir())?;
    ensure_dir(&config_dir())?;
    Ok(())
}
