//! Integration tests for computer-use-core library behaviour.
use serde_json::json;
use computer_use_core::ax::condense_ax_tree;
use computer_use_core::backends::{normalize_window, Backend, MockBackend};
use computer_use_core::config::{ObserveCfg, PolicyCfg};
use computer_use_core::error::ErrorCode;
use computer_use_core::frames::FrameStore;
use computer_use_core::image_meta::{image_info, png_size, webp_size};
use computer_use_core::policy::{evaluate_policy, PolicyDecision};
use computer_use_core::protocol::{normalize_action, normalize_actions};
use computer_use_core::settle::{wait_for_settle, SettleOpts};
use computer_use_core::util::*;
use computer_use_core::webp::encode_webp;

#[test]
fn sha1_known_vectors() {
    assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(sha1_hex(b"hello world"), "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed");
}

#[test]
fn base64_known_vectors() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    assert_eq!(base64url_nopad(b"\xfb\xff\xfe"), "-__-");
}

#[test]
fn iso_time_format() {
    assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_from_ms(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
    assert_eq!(iso_from_ms(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
}

#[test]
fn strings_and_bytes() {
    assert_eq!(one_line("  hello\n  world  ", 50), "hello world");
    assert_eq!(truncate("abcdef", 4), "abc…");
    assert_eq!(truncate("abc", 10), "abc");
    assert_eq!(format_bytes(512.0), "512 B");
    assert_eq!(format_bytes(2048.0), "2.0 KB");
    assert_eq!(ms_human(999.0), "999ms");
    assert_eq!(ms_human(2500.0), "2.50s");
}

#[test]
fn pattern_matching() {
    assert!(match_pattern("Quarterly Report — Docs", "quarterly"));
    assert!(!match_pattern("Inbox", "quarterly"));
    assert!(match_pattern("Quarterly Report", "/^quarterly/"));
    assert!(match_pattern("Quarterly Report", "/report$/i"));
    assert!(!match_pattern("Quarterly Report", "/^report/"));
    assert!(matches_any("Firefox — mail", &["/firefox/i".into(), "chrome".into()]));
    assert!(!matches_any("Firefox", &["chrome".into()]));
    // An invalid regex falls back to a substring match (like the JS policy gate).
    assert!(match_pattern("x/a(b/y", "/a(b/"));
}

#[test]
fn normalize_action_ok_paths() {
    let a = normalize_action(&json!({"type": "click", "x": 10, "y": 20})).unwrap();
    assert_eq!(a["type"], "click");
    assert_eq!(a["button"], "left");
    assert_eq!(a["count"], 1);
    assert!(a.get("window_id").is_none());

    let b = normalize_action(&json!({"type": "click", "window_id": 1001, "element_id": "e:1", "button": "right"})).unwrap();
    assert_eq!(b["window_id"], 1001);
    assert_eq!(b["element_id"], "e:1");
    assert_eq!(b["button"], "right");

    let c = normalize_action(&json!({"type": "scroll", "direction": "down"})).unwrap();
    assert_eq!(c["pixels"], 240.0);

    let d = normalize_action(&json!({"type": "wait"})).unwrap();
    assert_eq!(d["ms"], 300);

    let e = normalize_action(&json!({"type": "settle"})).unwrap();
    assert_eq!((e["max_ms"].as_i64(), e["quiet_ms"].as_i64(), e["poll_ms"].as_i64()), (Some(4000), Some(250), Some(120)));

    let f = normalize_action(&json!({"type": "press_key", "key": "ctrl+a"})).unwrap();
    assert_eq!(f["key"], "ctrl+a");

    // perform_secondary_action carries an optional text (setvalue) through to helpers.
    let g = normalize_action(&json!({"type": "perform_secondary_action", "window_id": 1, "element_id": "e:1", "action": "setvalue", "text": "hi"})).unwrap();
    assert_eq!(g["text"], "hi");
    let h = normalize_action(&json!({"type": "perform_secondary_action", "window_id": 1, "element_id": "e:1", "action": "press"})).unwrap();
    assert!(h.get("text").is_none());
}

#[test]
fn normalize_action_errors() {
    let errs = [
        (json!({"x": 1}), "action.type is required"),
        (json!({"type": "nope"}), "unknown action type"),
        (json!({"type": "click", "x": 1}), "x and y must be given together"),
        (json!({"type": "click", "element_id": "e"}), "element_id requires window_id"),
        (json!({"type": "click", "x": 1, "y": 2, "element_id": "e", "window_id": 1}), "give either x/y or element_id"),
        (json!({"type": "move", "x": 1}), "x and y must be given together"),
        (json!({"type": "move"}), "x and y are required"),
        (json!({"type": "scroll"}), "direction must be up|down|left|right"),
        (json!({"type": "drag", "path": [{"x": 1, "y": 1}]}), "at least two points"),
        (json!({"type": "scroll", "direction": "up", "pixels": 0}), "pixels must be 1..20000"),
        (json!({"type": "press_key"}), "key must be a non-empty string"),
        (json!({"type": "type_text", "text": ""}), "text must be a non-empty string"),
        (json!({"type": "type_text", "text": "x", "window_id": 1, "element_id": 7}), "element_id must be a string"),
        (json!({"type": "wait", "ms": 100000}), "ms must be 0..60000"),
        (json!({"type": "settle", "quiet_ms": 10}), "quiet_ms must be"),
    ];
    for (v, needle) in errs {
        let e = normalize_action(&v).unwrap_err();
        assert_eq!(e.code, "invalid_params", "{:?}", e);
        assert!(e.message.contains(needle), "expected {:?} in {:?}", needle, e.message);
    }
    let e = normalize_action(&json!({"type": "wait", "ms": "soon"})).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidParams.as_str());
}

#[test]
fn normalize_actions_batch() {
    let out = normalize_actions(&json!([{"type": "wait", "ms": 1}, {"type": "move", "x": 1, "y": 2}]), 50).unwrap();
    assert_eq!(out.len(), 2);
    let err = normalize_actions(&json!([{"type": "wait", "ms": 1}, {"type": "bogus"}]), 50).unwrap_err();
    assert!(err.message.starts_with("actions[1]: "), "{}", err.message);
    let err = normalize_actions(&json!([]), 50).unwrap_err();
    assert!(err.message.contains("non-empty array"));
    let err = normalize_actions(&json!([{"type": "wait"}]), 0).unwrap_err();
    assert!(err.message.contains("too many actions"));
}

#[test]
fn ax_condenser_renders_and_filters() {
    let tree = json!({
        "id": "root", "role": "frame", "name": "Docs",
        "children": [
            {"id": "search", "role": "textfield", "name": "Search", "value": "abc", "states": ["editable"], "actions": ["click"]},
            {"id": "share", "role": "button", "name": "Share", "states": ["enabled"]},
            {"id": "list", "role": "list", "name": "Sections", "children": [
                {"id": "s1", "role": "listitem", "name": "Summary"}
            ]}
        ]
    });
    let s = condense_ax_tree(Some(&tree), 800, 24000, None);
    assert!(s.text.contains("textfield \"Search\" value=\"abc\""));
    assert!(s.text.contains("[editable]"));
    assert!(s.text.contains("actions=[click]"));
    assert!(s.text.contains("  listitem \"Summary\""));
    assert_eq!(s.total, 5);
    assert_eq!(s.nodes, 5);
    assert!(!s.truncated);
    assert_eq!(s.hash.len(), 40);

    let q = condense_ax_tree(Some(&tree), 800, 24000, Some("summary"));
    assert!(q.text.contains("listitem \"Summary\""));
    assert!(!q.text.contains("button"));
    assert!(q.text.contains("frame \"Docs\""));

    let none = condense_ax_tree(Some(&tree), 800, 24000, Some("zzzz"));
    assert_eq!(none.text, "(no accessibility nodes matched query \"zzzz\")");

    let small = condense_ax_tree(Some(&tree), 2, 24000, None);
    assert!(small.truncated);
    assert!(small.text.contains("truncated after 2 of 5 nodes"));

    let empty = condense_ax_tree(Some(&json!(null)), 800, 24000, None);
    assert_eq!(empty.nodes, 0);
    assert_eq!(empty.hash, sha1_hex(b""));
}

fn gradient(w: usize, h: usize) -> Vec<u8> {
    let mut buf = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            buf[i] = (x * 255 / w.max(1)) as u8;
            buf[i + 1] = (y * 255 / h.max(1)) as u8;
            buf[i + 2] = ((x + y) % 256) as u8;
        }
    }
    buf
}

#[test]
fn webp_encoder_contract() {
    // Flat image: extreme compression + valid container.
    let w = 64;
    let h = 48;
    let flat = vec![30u8; w * h * 3];
    let bytes = encode_webp(w, h, &flat).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WEBP");
    assert_eq!(&bytes[12..16], b"VP8L");
    assert!(bytes.len() < 200, "flat image should compress to a tiny file, got {}", bytes.len());
    assert_eq!(webp_size(&bytes), Some((w as u32, h as u32)));
    let info = image_info(&bytes).unwrap();
    assert_eq!(info.mime, "image/webp");
    assert_eq!(info.width, Some(w as u32));
    assert_eq!(info.height, Some(h as u32));

    // Deterministic.
    let again = encode_webp(w, h, &flat).unwrap();
    assert_eq!(bytes, again);

    // RGBA accepted; an opaque RGBA frame leaves the alpha hint clear…
    let rgba = vec![255u8; w * h * 4];
    let rbytes = encode_webp(w, h, &rgba).unwrap();
    assert_eq!(webp_size(&rbytes), Some((w as u32, h as u32)));
    let flag = |b: &[u8]| -> u8 {
        // bits (LSB-first) of the VP8L header after the 0x2f signature:
        // 14 (w-1) + 14 (h-1) then the alpha_is_used bit = bit 28 → byte 21+3, bit 4
        (b[21 + 3] >> 4) & 1
    };
    assert_eq!(flag(&rbytes), 0, "opaque RGBA must not set alpha_is_used");
    // …and a translucent frame sets it.
    let mut trans = vec![255u8; w * h * 4];
    trans[3] = 128;
    let tbytes = encode_webp(w, h, &trans).unwrap();
    assert_eq!(flag(&tbytes), 1, "alpha_is_used flag must be set for non-opaque input");

    // Gradient: valid and smaller than raw.
    let grad = gradient(w, h);
    let gbytes = encode_webp(w, h, &grad).unwrap();
    assert_eq!(webp_size(&gbytes), Some((w as u32, h as u32)));
    assert!(gbytes.len() < grad.len());

    // Bad dimensions / sizes are rejected.
    assert!(encode_webp(0, 10, &[]).is_err());
    assert!(encode_webp(2, 2, &[0u8; 3]).is_err());
}

#[test]
fn image_meta_sniffing() {
    // Minimal PNG header (IHDR dims 3x5)
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    png.extend_from_slice(&3u32.to_be_bytes());
    png.extend_from_slice(&5u32.to_be_bytes());
    png.extend_from_slice(&[0u8; 8]);
    assert_eq!(png_size(&png), Some((3, 5)));
    assert_eq!(image_info(&png).unwrap().mime, "image/png");
    // PNG magic without an IHDR first chunk is not a PNG header.
    let mut not_ihdr = png.clone();
    not_ihdr[12..16].copy_from_slice(b"IDAT");
    assert_eq!(png_size(&not_ihdr), None);

    // Minimal JPEG: SOI + SOF0 with height 7 width 11
    let jpg = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x07, 0x00, 0x0b, 0x03, 0, 0, 0, 0, 0, 0, 0, 0];
    let info = image_info(&jpg).unwrap();
    assert_eq!((info.mime, info.width, info.height), ("image/jpeg", Some(11), Some(7)));

    assert!(image_info(b"garbage bytes").is_none());
}

#[test]
fn normalize_window_records() {
    let w = normalize_window(&json!({"window_id": 7, "class": "Brave", "name": "Tab", "type": "dialog", "x": 1.5, "width": "300", "focused": 1})).unwrap();
    assert_eq!(w.id, 7);
    assert_eq!(w.app, "Brave");
    assert_eq!(w.title, "Tab");
    assert_eq!(w.window_type, "dialog");
    assert_eq!(w.x, 1); // fractional geometry is truncated to whole pixels
    assert_eq!(w.width, 300); // numeric strings coerce like JS Number()
    assert!(w.focused); // JS truthiness: 1 → true
    assert!(normalize_window(&json!({"title": "no id"})).is_none());
}

#[test]
fn mock_backend_flow() {
    let b = MockBackend::new(800, 24000);
    b.init().unwrap();
    let wins = b.list_windows().unwrap();
    assert_eq!(wins.len(), 3);
    assert_eq!(wins.iter().filter(|w| w.focused).count(), 1);

    let st = b.get_window_state(Some(1001), true, None, false).unwrap();
    assert!(st.ax.text.contains("textfield \"Search\""));
    assert_eq!(st.screenshots.len(), 1);
    assert_eq!(st.screenshots[0].mime, "image/webp");
    assert!(st.screenshots[0].bytes.len() > 200);

    // Memoised: same bytes object on repeat
    let st2 = b.get_window_state(Some(1001), true, None, false).unwrap();
    assert_eq!(st.screenshots[0].bytes, st2.screenshots[0].bytes);

    // Act mutates tree: type_text into search field
    b.act(&json!({"type": "click", "element_id": "m:1001:search", "window_id": 1001})).unwrap();
    b.act(&json!({"type": "type_text", "text": "revenue", "window_id": 1001})).unwrap();
    let st3 = b.get_window_state(Some(1001), false, None, false).unwrap();
    assert!(st3.ax.text.contains("value=\"revenue\""), "{}", st3.ax.text);
    assert!(st3.screenshots.is_empty());

    // backspace trims one char
    b.act(&json!({"type": "press_key", "key": "BackSpace", "window_id": 1001})).unwrap();
    let st4 = b.get_window_state(Some(1001), false, None, false).unwrap();
    assert!(st4.ax.text.contains("value=\"revenu\""), "{}", st4.ax.text);

    // unknown window → window_not_found with data
    let e = b.get_window_state(Some(4242), false, None, false).err().unwrap();
    assert_eq!(e.code, "window_not_found");
    assert_eq!(e.payload()["data"]["window_id"], 4242);

    // desktop screenshot is the full 1440x900 frame
    let ds = b.get_screenshot(None).unwrap();
    assert_eq!((ds.width, ds.height), (Some(1440), Some(900)));

    // clipboard read returns a handle, unknown action is unsupported
    let out = b.act(&json!({"type": "clipboard_read", "window_id": 1001})).unwrap();
    assert!(out["handle"].as_str().unwrap().starts_with("clip-"));
    let e = b.act(&json!({"type": "wait", "ms": 1})).unwrap_err();
    assert_eq!(e.code, "unsupported");

    // launch app
    b.launch_app("computer-use-docs").unwrap();
    let apps = b.list_apps().unwrap();
    assert_eq!(apps.len(), 3);
}

#[test]
fn frames_store_lifecycle() {
    let dir = std::env::temp_dir().join(format!("cu-test-frames-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = FrameStore::new(&dir, 3);
    let bytes = encode_webp(8, 8, &vec![9u8; 8 * 8 * 3]).unwrap();
    let meta = store.save(1, &bytes, 1234).unwrap();
    assert_eq!(meta.mime, "image/webp");
    assert_eq!(meta.width, Some(8));
    assert_eq!(meta.sha1, sha1_hex(&bytes));
    assert!(meta.path.ends_with("000001.webp"));
    let (b, p, m) = store.read(1).unwrap();
    assert_eq!(b, bytes);
    assert_eq!(m, "image/webp");
    assert!(p.ends_with("000001.webp"));
    let mut buf = [0u8; 16];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(&meta.path).unwrap();
        let n = f.read(&mut buf).unwrap();
        assert!(n > 0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&meta.path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // gc runs every 25 saves; an explicit gc() keeps only the `keep` newest files
    for seq in 2..=30 {
        store.save(seq, &bytes, 1234).unwrap();
    }
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    let before = names.len();
    assert_eq!(before, 3 + 5, "one gc at save 25, then 5 more saves: {:?}", names);
    store.gc();
    let left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(left.len(), 3, "gc should keep at most 3 frames, found {:?}", left);
    assert!(store.read(1).is_none());
    assert!(store.read(30).is_some());
    // clear removes everything
    store.save(100, &bytes, 1).unwrap();
    assert!(store.clear() >= 1);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn policy_gate() {
    let pol = PolicyCfg { deny_actions: vec!["launch_app".into()], deny_windows: vec!["/inbox/i".into()], allow_windows: vec![], dry_run: false };
    let act = json!({"type": "click", "x": 1, "y": 2});
    assert!(matches!(evaluate_policy(&pol, &act, None), PolicyDecision::Allowed));
    let launch = json!({"type": "launch_app", "app": "x"});
    match evaluate_policy(&pol, &launch, None) {
        PolicyDecision::Denied(r) => assert!(r.contains("denyActions")),
        _ => panic!("expected deny"),
    }
    let win = computer_use_core::backends::Window {
        id: 1, app: "Mail".into(), title: "Inbox (3)".into(), x: 0, y: 0, width: 10, height: 10, focused: false, modal: false,
        window_type: "normal".into(),
    };
    match evaluate_policy(&pol, &act, Some(&win)) {
        PolicyDecision::Denied(r) => assert!(r.contains("denyWindows")),
        _ => panic!("expected deny"),
    }
    let pol2 = PolicyCfg { allow_windows: vec!["docs".into()], ..Default::default() };
    match evaluate_policy(&pol2, &act, Some(&win)) {
        PolicyDecision::Denied(r) => assert!(r.contains("allowWindows")),
        _ => panic!("expected deny"),
    }
    let docs = computer_use_core::backends::Window { title: "Quarterly Report — Docs".into(), ..win };
    assert!(matches!(evaluate_policy(&pol2, &act, Some(&docs)), PolicyDecision::Allowed));
    // Default config sanity
    let o = ObserveCfg::default();
    assert_eq!((o.fps, o.jpeg_quality, o.max_width), (2.0, 70.0, 1280));
}

#[test]
fn settle_waits_for_quiet_window() {
    let b = MockBackend::new(800, 24000);
    let t0 = now_ms();
    let r = wait_for_settle(&b, Some(1001), SettleOpts { max_ms: 2000, quiet_ms: 80, poll_ms: 30 }).unwrap();
    let dt = now_ms() - t0;
    assert!(r.settled, "{:?}", r);
    assert!(r.polls >= 2);
    assert!(dt >= 80 && dt < 600, "settle took {} ms", dt);
    assert!(r.hash.is_some());
}
