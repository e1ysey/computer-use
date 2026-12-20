//! Small dependency-light helpers: hashing, base64, time, files, pattern matching.
use std::fs;
#[cfg(not(windows))]
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

// ------------------------------------------------------------------ SHA-1

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let ml = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&ml.to_be_bytes());
    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

pub fn sha1_hex(data: &[u8]) -> String {
    hex(&sha1(data))
}

// ------------------------------------------------------------------ base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// base64url without padding (Node's `toString("base64url")`).
pub fn base64url_nopad(data: &[u8]) -> String {
    let mut s = base64(data);
    s.retain(|c| c != '=');
    s.replace('+', "-").replace('/', "_")
}

#[cfg(windows)]
fn fill_random(buf: &mut [u8]) -> bool {
    // RtlGenRandom (exported as SystemFunction036) — the OS CSPRNG; /dev/urandom
    // does not exist on Windows and the token used to be 24 zero bytes there.
    #[link(name = "advapi32")]
    extern "system" {
        #[link_name = "SystemFunction036"]
        fn rtl_gen_random(buf: *mut u8, len: u32) -> u8;
    }
    let mut off = 0usize;
    while off < buf.len() {
        let n = (buf.len() - off).min(u32::MAX as usize);
        let ok = unsafe { rtl_gen_random(buf[off..].as_mut_ptr(), n as u32) };
        if ok == 0 {
            return false;
        }
        off += n;
    }
    true
}

#[cfg(not(windows))]
fn fill_random(buf: &mut [u8]) -> bool {
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        return f.read_exact(buf).is_ok();
    }
    false
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if !fill_random(&mut buf) {
        // Last-resort fallback: never hand out an all-zero token silently.
        let mut state = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e3779b97f4a7c15)
            ^ (std::process::id() as u64).wrapping_mul(0x100000001b3);
        for b in buf.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = (state >> 24) as u8;
        }
    }
    buf
}

pub fn random_token(bytes: usize) -> String {
    base64url_nopad(&random_bytes(bytes))
}

// ------------------------------------------------------------------ time strings (UTC)

/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn iso_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        millis
    )
}

pub fn iso_now() -> String {
    iso_from_ms(now_ms())
}

// ------------------------------------------------------------------ strings

pub fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = chars[..keep].iter().collect();
    out.push('…');
    out
}

pub fn one_line(s: &str, max: usize) -> String {
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&collapsed, max)
}

pub fn format_bytes(n: f64) -> String {
    if !n.is_finite() {
        return "-".into();
    }
    if n < 1024.0 {
        format!("{} B", n as i64)
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else if n < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

pub fn ms_human(ms: f64) -> String {
    if !ms.is_finite() {
        return "-".into();
    }
    if ms < 1000.0 {
        format!("{}ms", ms.round() as i64)
    } else {
        format!("{:.2}s", ms / 1000.0)
    }
}

// ------------------------------------------------------------------ files

/// Create a directory (0700) if missing.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub fn safe_unlink(file: &Path) {
    let _ = fs::remove_file(file);
}

pub fn read_json_file(file: &Path) -> Option<serde_json::Value> {
    fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok())
}

pub fn write_json_file(file: &Path, value: &serde_json::Value) {
    if let Some(parent) = file.parent() {
        let _ = ensure_dir(parent);
    }
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    let body = format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default());
    let _ = fs::write(&tmp, body);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    let _ = fs::rename(&tmp, file);
}

// ------------------------------------------------------------------ pattern matching (policy)

/// A pattern is a case-insensitive substring, or "/regex/flags".
pub fn match_pattern(text: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    if pattern.len() >= 2 && pattern.starts_with('/') {
        if let Some(last) = pattern.rfind('/') {
            if last > 0 {
                let body = &pattern[1..last];
                let flags = &pattern[last + 1..];
                // JS: /^\/(.*)\/([a-z]*)$/ — anything else is a plain substring.
                if flags.chars().all(|c| c.is_ascii_lowercase()) {
                    let mut prefix = String::new();
                    let eff = if flags.is_empty() { "i" } else { flags };
                    for f in eff.chars() {
                        match f {
                            'i' => prefix.push_str("(?i)"),
                            'm' => prefix.push_str("(?m)"),
                            's' => prefix.push_str("(?s)"),
                            _ => {}
                        }
                    }
                    let full = format!("{}{}", prefix, body);
                    // An invalid regex falls back to a plain substring match, like JS.
                    if let Ok(re) = regex::Regex::new(&full) {
                        return re.is_match(text);
                    }
                    return text.to_lowercase().contains(&pattern.to_lowercase());
                }
            }
        }
    }
    text.to_lowercase().contains(&pattern.to_lowercase())
}

pub fn matches_any(text: &str, patterns: &[String]) -> bool {
    for p in patterns {
        if match_pattern(text, p) {
            return true;
        }
    }
    false
}

pub fn uid() -> u32 {
    #[cfg(unix)]
    {
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}
