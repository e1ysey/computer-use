//! FrameStore — screenshots land in runtime/frames/<seq>.<ext> (0600) so large
//! image bytes never travel over the RPC socket. Port of src/daemon/frames.js.
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{ComputerUseError, ComputerUseResult, ErrorCode};
use crate::image_meta::image_info;
use crate::util::{ensure_dir, sha1_hex};

#[derive(Clone, Debug, Serialize)]
pub struct FrameMeta {
    pub seq: u64,
    pub ts: i64,
    pub path: String,
    pub mime: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: usize,
    pub sha1: String,
}

pub struct FrameStore {
    pub dir: PathBuf,
    pub keep: usize,
    saves_since_gc: usize,
}

fn is_frame_file(name: &str) -> bool {
    // ^\d+\.(jpg|png|webp)$
    let (stem, ext) = match name.rsplit_once('.') {
        Some(p) => p,
        None => return false,
    };
    if !matches!(ext, "jpg" | "png" | "webp") {
        return false;
    }
    !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit())
}

impl FrameStore {
    pub fn new(dir: impl AsRef<Path>, keep: usize) -> FrameStore {
        let dir = dir.as_ref().to_path_buf();
        let _ = ensure_dir(&dir);
        FrameStore { dir, keep, saves_since_gc: 0 }
    }

    pub fn ext_for(mime: &str) -> &'static str {
        match mime {
            "image/png" => "png",
            "image/webp" => "webp",
            _ => "jpg",
        }
    }

    pub fn mime_for(ext: &str) -> &'static str {
        match ext {
            "png" => "image/png",
            "webp" => "image/webp",
            _ => "image/jpeg",
        }
    }

    pub fn save(&mut self, seq: u64, bytes: &[u8], ts: i64) -> ComputerUseResult<FrameMeta> {
        let info = image_info(bytes);
        let mime = info.as_ref().map(|i| i.mime).unwrap_or("image/jpeg");
        let file = self.dir.join(format!("{:06}.{}", seq, FrameStore::ext_for(mime)));
        // One syscall path: create/truncate with mode 0600 directly (no chmod).
        #[cfg(unix)]
        let write_res = {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_CLOEXEC)
                .open(&file)
                .and_then(|mut f| f.write_all(bytes))
        };
        #[cfg(not(unix))]
        let write_res = fs::write(&file, bytes);
        write_res.map_err(|e| {
            ComputerUseError::new(
                ErrorCode::Internal,
                format!("failed to write frame {}: {}", file.to_string_lossy(), e),
            )
        })?;
        let meta = FrameMeta {
            seq,
            ts,
            path: file.to_string_lossy().to_string(),
            mime: mime.to_string(),
            width: info.as_ref().and_then(|i| i.width),
            height: info.as_ref().and_then(|i| i.height),
            bytes: bytes.len(),
            sha1: sha1_hex(bytes),
        };
        self.saves_since_gc += 1;
        if self.saves_since_gc >= 25 {
            self.saves_since_gc = 0;
            self.gc();
        }
        Ok(meta)
    }

    pub fn gc(&mut self) {
        let mut files: Vec<String> = match fs::read_dir(&self.dir) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| is_frame_file(n))
                .collect(),
            Err(_) => return,
        };
        files.sort();
        while files.len() > self.keep {
            let f = files.remove(0);
            let _ = fs::remove_file(self.dir.join(f));
        }
    }

    /// Returns (bytes, path, mime), trying webp → jpg → png.
    pub fn read(&self, seq: u64) -> Option<(Vec<u8>, String, String)> {
        let base = format!("{:06}", seq);
        for ext in ["webp", "jpg", "png"] {
            let p = self.dir.join(format!("{}.{}", base, ext));
            if let Ok(bytes) = fs::read(&p) {
                return Some((bytes, p.to_string_lossy().to_string(), FrameStore::mime_for(ext).to_string()));
            }
        }
        None
    }

    /// Remove every frame file — used at session start and session end.
    pub fn clear(&mut self) -> usize {
        let rd = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(_) => return 0,
        };
        let mut removed = 0usize;
        for e in rd.filter_map(|e| e.ok()) {
            if let Ok(name) = e.file_name().into_string() {
                if is_frame_file(&name) {
                    if fs::remove_file(e.path()).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
        self.saves_since_gc = 0;
        removed
    }
}
