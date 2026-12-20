//! Tests for the reader-mode content extraction + text-addressable lookup.
use serde_json::json;
use computer_use_core::content::{content_text, find_content_root, find_nodes, page_url, pick_clickable};

fn sample_tree() -> serde_json::Value {
    json!({
        "id": "root:frame",
        "role": "frame",
        "name": "Browser chrome",
        "children": [
            { "id": "chrome:btn", "role": "push button", "name": "Reload" },
            {
                "id": "doc:1",
                "role": "document web",
                "name": "Example — News",
                "children": [
                    { "id": "h1", "role": "heading", "name": "Act II becomes law" },
                    { "id": "a1", "role": "link", "name": "Act II becomes law" },
                    { "id": "a2", "role": "link", "name": "https://news.example.com/story" },
                    { "id": "p1", "role": "paragraph", "name": "", "children": [
                        { "id": "t0", "role": "static", "name": "The Act passed" },
                        { "id": "t1", "role": "static", "name": "with a veto override." }
                    ] },
                    { "id": "b1", "role": "push button", "name": "Read more" },
                    { "id": "c1", "role": "checkbox", "name": "Track", "states": ["checkable", "checked"] },
                    { "id": "f1", "role": "entry", "name": "Address and search bar", "value": "https://news.example.com/" }
                ]
            }
        ]
    })
}

#[test]
fn content_text_reads_only_the_document_subtree() {
    let tree = sample_tree();
    let ct = content_text(&tree, 300, 24000);
    let lines: Vec<&str> = ct.text.split('\n').collect();
    assert_eq!(lines[0], "# Act II becomes law");
    assert_eq!(lines[1], "link: https://news.example.com/story");
    assert_eq!(lines[2], "The Act passed with a veto override.");
    assert_eq!(lines[3], "button: Read more");
    assert_eq!(lines[4], "checkbox: Track (checked)");
    assert_eq!(lines[5], "input: Address and search bar = https://news.example.com/");
    assert_eq!(ct.lines, 6);
    assert!(!ct.text.contains("Reload"), "browser chrome must not appear");
    assert!(!ct.text.contains("Browser chrome"));
    assert!(!ct.truncated);
    assert_eq!(page_url(&sample_tree()).as_deref(), Some("https://news.example.com/"));
    assert_eq!(find_content_root(&tree).unwrap()["id"], "doc:1");
}

#[test]
fn content_text_reads_document_value_pattern() {
    // Windows 11's WinUI Notepad exposes the editor as role "document" whose text
    // is the Value pattern rather than child text nodes.
    let tree = json!({
        "id": "ax:1", "role": "window", "name": "*hello-windows-11 - Notepad",
        "children": [
            {"id": "ax:2", "role": "pane", "children": [
                {"id": "ax:3", "role": "document", "name": "Text editor", "value": "hello-windows-11\r\nsecond-line",
                 "states": ["enabled", "focused", "editable"], "actions": ["setValue"]}
            ]},
            {"id": "ax:4", "role": "pane", "children": [{"id": "ax:5", "role": "text", "name": "Line 2, Column 12"}]}
        ]
    });
    let ct = content_text(&tree, 300, 24000);
    assert_eq!(ct.text, "hello-windows-11\nsecond-line");
    assert_eq!(ct.lines, 2);
    assert!(!ct.truncated);
}

#[test]
fn content_text_reads_text_role_value_pattern() {
    // macOS TextEdit exposes the document as role "text" whose content is in the
    // value (no name) — the reader must fall back to value for texty roles.
    let tree = json!({
        "id": "ax:1", "role": "window", "name": "Untitled 2",
        "children": [
            {"id": "ax:2", "role": "scroll pane", "children": [
                {"id": "ax:3", "role": "text", "name": "", "value": "hello-macos-15\nsecond-line",
                 "states": ["editable", "focused"], "actions": ["AXShowMenu"]}
            ]}
        ]
    });
    let ct = content_text(&tree, 300, 24000);
    assert_eq!(ct.text, "hello-macos-15 second-line");
    assert_eq!(ct.lines, 1);
}

#[test]
fn content_text_truncates_and_dedupes() {
    let kids: Vec<serde_json::Value> = (0..10).map(|i| json!({"id": format!("n{}", i), "role": "paragraph", "name": format!("line {}", i)})).collect();
    let tree = json!({"id": "d", "role": "document", "children": kids});
    let ct = content_text(&tree, 3, 24000);
    assert_eq!(ct.lines, 3);
    assert!(ct.truncated);
    assert_eq!(ct.text, "line 0\nline 1\nline 2");

    let dup = json!({"id": "d", "role": "document", "children": [
        {"id": "x0", "role": "paragraph", "name": "same 1"},
        {"id": "x1", "role": "paragraph", "name": "same 1"},
        {"id": "x2", "role": "paragraph", "name": "same 1"},
        {"id": "x3", "role": "paragraph", "name": "same 2"}
    ]});
    assert_eq!(content_text(&dup, 300, 24000).text, "same 1\nsame 2");

    // non-object / empty trees
    assert_eq!(content_text(&json!(null), 10, 1000).lines, 0);
    assert_eq!(content_text(&json!({}), 10, 1000).lines, 0);
}

#[test]
fn find_nodes_and_pick_clickable() {
    let tree = json!({
        "id": "doc", "role": "document web",
        "children": [
            { "id": "n1", "role": "static", "name": "Share this page" },
            { "id": "n2", "role": "link", "name": "Share this page with friends" },
            { "id": "n3", "role": "push button", "name": "Share", "actions": ["press"] },
            { "id": "n4", "role": "heading", "name": "Share" }
        ]
    });
    let hits = find_nodes(&tree, "share", 10);
    assert_eq!(hits.len(), 4);
    let best = pick_clickable(&hits).unwrap();
    assert_eq!(best["role"], "push button");
    assert_eq!(best["element_id"], "n3");
    assert!(pick_clickable(&[]).is_none());
    assert!(pick_clickable(&find_nodes(&tree, "nothing-here", 10)).is_none());
    assert!(find_nodes(&tree, "   ", 10).is_empty());
    // max cap
    assert_eq!(find_nodes(&tree, "s", 1).len(), 1);
}

#[test]
fn page_url_detection_edge_cases() {
    let with_addr = json!({"id": "f", "role": "entry", "name": "Address and search bar", "value": "duckduckgo.com/?q=x"});
    assert_eq!(page_url(&with_addr).as_deref(), Some("duckduckgo.com/?q=x"));
    let bare = json!({"id": "f", "role": "entry", "name": "field", "value": "example.com/path"});
    assert_eq!(page_url(&bare).as_deref(), Some("example.com/path"));
    let not_url = json!({"id": "f", "role": "entry", "name": "field", "value": "just some text"});
    assert!(page_url(&not_url).is_none());
    let empty = json!({"id": "f", "role": "entry", "name": "Address and search bar", "value": ""});
    assert!(page_url(&empty).is_none());
}
