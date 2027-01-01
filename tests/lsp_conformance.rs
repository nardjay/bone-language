//! LSP protocol conformance tests (audit F-08/F-09): Content-Length
//! framing under split/coalesced writes, Unicode positions, JSON
//! string escapes, numeric/string request ids, malformed messages,
//! lifecycle edges, a 10k-line document, multi-diagnostic
//! publishing, and package-aware (bone.toml path dependency)
//! resolution. Scripted JSON-RPC against the built `bone lsp`.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn frame(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: Receiver<String>,
    pending: Vec<String>,
}

impl Client {
    fn spawn() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_bone"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn bone lsp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut len: Option<usize> = None;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let line = line.trim_end_matches(['\r', '\n']);
                    if line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.trim().eq_ignore_ascii_case("content-length") {
                            len = value.trim().parse().ok();
                        }
                    }
                }
                let len = match len {
                    Some(l) => l,
                    None => return,
                };
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                if tx.send(String::from_utf8_lossy(&body).into_owned()).is_err() {
                    return;
                }
            }
        });
        Client { child, stdin: Some(stdin), messages: rx, pending: Vec::new() }
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin closed");
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    fn send_raw(&mut self, body: &str) {
        self.write_bytes(&frame(body));
    }

    fn next_message(&mut self) -> String {
        if !self.pending.is_empty() {
            return self.pending.remove(0);
        }
        self.messages
            .recv_timeout(Duration::from_secs(20))
            .expect("timed out waiting for LSP message (server hung or exited)")
    }

    /// Wait for a message containing `needle`, stashing others.
    fn wait_for(&mut self, needle: &str) -> String {
        for i in 0..self.pending.len() {
            if self.pending[i].contains(needle) {
                return self.pending.remove(i);
            }
        }
        loop {
            let msg = self
                .messages
                .recv_timeout(Duration::from_secs(20))
                .expect("timed out waiting for LSP message");
            if msg.contains(needle) {
                return msg;
            }
            self.pending.push(msg);
        }
    }

    fn request_raw_id(&mut self, id_json: &str, method: &str, params: &str) -> String {
        self.send_raw(&format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"{}\",\"params\":{}}}",
            id_json, method, params
        ));
        self.wait_for(&format!("\"id\":{}", id_json))
    }

    fn request(&mut self, id: i64, method: &str, params: &str) -> String {
        self.request_raw_id(&id.to_string(), method, params)
    }

    fn notify(&mut self, method: &str, params: &str) {
        self.send_raw(&format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}",
            method, params
        ));
    }

    fn initialize(&mut self) {
        let resp = self.request(1, "initialize", "{\"capabilities\":{}}");
        assert!(resp.contains("\"result\""), "initialize: {}", resp);
        self.notify("initialized", "{}");
    }

    fn did_open(&mut self, uri: &str, text: &str) -> String {
        self.notify(
            "textDocument/didOpen",
            &format!(
                "{{\"textDocument\":{{\"uri\":\"{}\",\"languageId\":\"bone\",\"version\":1,\"text\":\"{}\"}}}}",
                uri,
                json_escape(text)
            ),
        );
        self.wait_for("textDocument/publishDiagnostics")
    }

    fn shutdown_exit(&mut self) {
        let resp = self.request(900, "shutdown", "null");
        assert!(resp.contains("\"result\":null"), "shutdown: {}", resp);
        self.notify("exit", "null");
        assert_eq!(self.wait_exit(), 0);
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn wait_exit(&mut self) -> i32 {
        for _ in 0..200 {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("bone lsp did not exit");
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone-lsp-conf-{}-{}-{}",
        tag,
        std::process::id(),
        n
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SMALL_DOC: &str = "fn greet() -> String:\n    return \"hi\"\n\nfn main():\n    println(greet())\n";

#[test]
fn framing_split_coalesced_and_header_variants() {
    let mut client = Client::spawn();

    // Split: initialize frame dribbled in a few bytes at a time,
    // splitting inside the header, the CRLFCRLF, and the body.
    let body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{}}}";
    let bytes = frame(body);
    for chunk in bytes.chunks(3) {
        client.write_bytes(chunk);
        std::thread::sleep(Duration::from_millis(2));
    }
    let resp = client.wait_for("\"id\":1");
    assert!(resp.contains("\"hoverProvider\":true"), "split initialize: {}", resp);
    client.notify("initialized", "{}");

    let uri = "file:///tmp/bone-lsp-conf-small.bone";
    let diag = client.did_open(uri, SMALL_DOC);
    assert!(diag.contains("\"diagnostics\":[]"), "diag: {}", diag);

    // Coalesced: three request frames in a single write, plus a
    // Content-Type header and lowercase content-length on one.
    let hover = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"textDocument/hover\",\"params\":{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":4,\"character\":13}}}}}}",
        uri
    );
    let symbols = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"textDocument/documentSymbol\",\"params\":{{\"textDocument\":{{\"uri\":\"{}\"}}}}}}",
        uri
    );
    let completion = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"textDocument/completion\",\"params\":{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":4,\"character\":4}}}}}}",
        uri
    );
    let mut blob = frame(&hover);
    blob.extend(
        format!(
            "content-length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}",
            symbols.len(),
            symbols
        )
        .into_bytes(),
    );
    blob.extend(frame(&completion));
    client.write_bytes(&blob);

    let resp = client.wait_for("\"id\":2");
    assert!(resp.contains("fn greet() -> String"), "coalesced hover: {}", resp);
    let resp = client.wait_for("\"id\":3");
    assert!(resp.contains("\"name\":\"greet\""), "coalesced symbols: {}", resp);
    let resp = client.wait_for("\"id\":4");
    assert!(resp.contains("\"label\":\"greet\""), "coalesced completion: {}", resp);

    client.shutdown_exit();
}

#[test]
fn request_ids_numeric_and_string_echoed_exactly() {
    let mut client = Client::spawn();
    client.initialize();
    let uri = "file:///tmp/bone-lsp-conf-ids.bone";
    client.did_open(uri, SMALL_DOC);
    let hover_params = format!(
        "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":4,\"character\":13}}}}",
        uri
    );

    // Zero, negative, and a >2^53 integer id round-trip exactly
    // (raw number text is preserved, no float mangling).
    for id in ["0", "-7", "9007199254740993"] {
        let resp = client.request_raw_id(id, "textDocument/hover", &hover_params);
        assert!(resp.contains(&format!("\"id\":{}", id)), "id {} echo: {}", id, resp);
        assert!(resp.contains("fn greet"), "id {} hover: {}", id, resp);
    }
    // String ids, including ones needing JSON escapes, echo back
    // as the same string value (re-escaping may differ: a \u00e9
    // id legitimately returns as raw UTF-8 é).
    for id in ["\"abc-123\"", "\"a\\\"b\\\\c\\nd\""] {
        let resp = client.request_raw_id(id, "textDocument/hover", &hover_params);
        assert!(resp.contains("fn greet"), "string id {} hover: {}", id, resp);
    }
    client.send_raw(&format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":\"caf\\u00e9\",\"method\":\"textDocument/hover\",\"params\":{}}}",
        hover_params
    ));
    let resp = client.wait_for("fn greet");
    assert!(
        resp.contains("\"id\":\"caf\u{e9}\""),
        "unicode string id echo: {}",
        resp
    );
    // The escaped string id must not come back raw/unescaped.
    let resp = client.request_raw_id("\"x\\\"y\"", "textDocument/hover", &hover_params);
    assert!(resp.contains("\"id\":\"x\\\"y\""), "escaped id echo: {}", resp);

    client.shutdown_exit();
}

#[test]
fn json_escapes_in_document_text() {
    let mut client = Client::spawn();
    client.initialize();
    let uri = "file:///tmp/bone-lsp-conf-esc.bone";

    // Document sent with \u escapes (incl. a surrogate pair for
    // the emoji), \" \\ \t \/ in a string literal: the server
    // must decode them into the real buffer before analysis.
    // Buffer: fn main():\n    let s = "café 😀 \"q\" \\ \t /"\n    println(s)\n
    let body = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{{\"textDocument\":{{\"uri\":\"{}\",\"languageId\":\"bone\",\"version\":1,\"text\":\"fn main():\\n    let s = \\\"caf\\u00e9 \\ud83d\\ude00 \\\\\\\"q\\\\\\\" \\\\\\\\ \\t \\/\\\"\\n    println(s)\\n\"}}}}}}",
        uri
    );
    client.send_raw(&body);
    let diag = client.wait_for("textDocument/publishDiagnostics");
    assert!(diag.contains("\"diagnostics\":[]"), "escaped doc diag: {}", diag);

    // Hover on `s` in println(s): decoded buffer analysed fine.
    let resp = client.request(
        2,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":2,\"character\":12}}}}",
            uri
        ),
    );
    assert!(resp.contains("s: String"), "hover escaped doc: {}", resp);

    // Invalid escape and a raw control character in a string are
    // parse errors (-32700), and the server stays alive.
    client.send_raw("{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"shutdown\",\"params\":\"\\x\"}");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "invalid escape: {}", resp);
    client.send_raw("{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"shutdown\",\"params\":\"a\u{0001}b\"}");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "control char: {}", resp);

    client.shutdown_exit();
}

#[test]
fn malformed_messages_error_not_crash() {
    let mut client = Client::spawn();

    // Garbage before initialize: parse error, then initialize works.
    client.send_raw("{not json at all");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "garbage: {}", resp);
    assert!(resp.contains("\"id\":null"), "garbage id: {}", resp);
    client.initialize();

    // Non-object bodies (batch array, number, string, null) are
    // invalid requests, not crashes.
    for body in ["[]", "[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"shutdown\"}]", "42", "\"hi\"", "null", "true"] {
        client.send_raw(body);
        let resp = client.next_message();
        assert!(resp.contains("\"code\":-32600"), "body {}: {}", body, resp);
    }

    // Object with id but no method: invalid request echoing the id.
    client.send_raw("{\"jsonrpc\":\"2.0\",\"id\":55}");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32600") && resp.contains("\"id\":55"), "no method: {}", resp);

    // A client response (id + result, no method) is ignored silently:
    // the next thing we read must be the answer to our next request.
    client.send_raw("{\"jsonrpc\":\"2.0\",\"id\":56,\"result\":null}");
    let resp = client.request(57, "textDocument/hover", "{\"textDocument\":{\"uri\":\"file:///nope.bone\"},\"position\":{\"line\":0,\"character\":0}}");
    assert!(resp.contains("\"id\":57"), "after client response: {}", resp);

    // Deep nesting hits the depth cap as a parse error.
    let deep = format!("{}{}", "[".repeat(500), "]".repeat(500));
    client.send_raw(&deep);
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "deep nesting: {}", resp);

    // Invalid UTF-8 body and zero-length body: parse errors.
    let mut bad = b"Content-Length: 3\r\n\r\n".to_vec();
    bad.extend([0xff, 0xfe, 0xfd]);
    client.write_bytes(&bad);
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "invalid utf8: {}", resp);
    client.write_bytes(b"Content-Length: 0\r\n\r\n");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "empty body: {}", resp);

    // Wrong-typed params: -32602, still alive afterwards.
    let resp = client.request(58, "textDocument/hover", "[1,2,3]");
    assert!(resp.contains("\"code\":-32602"), "array params: {}", resp);
    let resp = client.request(59, "textDocument/hover", "{\"textDocument\":{\"uri\":42},\"position\":{\"line\":\"x\",\"character\":0}}");
    assert!(
        resp.contains("\"code\":-32602") || resp.contains("\"result\":null"),
        "typed params: {}",
        resp
    );

    client.shutdown_exit();
}

#[test]
fn lifecycle_edges() {
    // Notifications before initialize are dropped: a didOpen sent
    // early does not register the document.
    let mut client = Client::spawn();
    let uri = "file:///tmp/bone-lsp-conf-life.bone";
    client.notify(
        "textDocument/didOpen",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"languageId\":\"bone\",\"version\":1,\"text\":\"{}\"}}}}",
            uri,
            json_escape(SMALL_DOC)
        ),
    );
    client.initialize();
    let resp = client.request(
        2,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":4,\"character\":13}}}}",
            uri
        ),
    );
    assert!(resp.contains("\"result\":null"), "dropped didOpen hover: {}", resp);

    // Second initialize is rejected.
    let resp = client.request(3, "initialize", "{\"capabilities\":{}}");
    assert!(resp.contains("\"code\":-32600"), "double initialize: {}", resp);

    // After shutdown: requests rejected, notifications dropped,
    // exit still 0. (shutdown_exit asserts the clean path; do it
    // manually here to interleave the rejected request.)
    let resp = client.request(4, "shutdown", "null");
    assert!(resp.contains("\"result\":null"), "shutdown: {}", resp);
    let resp = client.request(5, "shutdown", "null");
    assert!(resp.contains("\"code\":-32600"), "double shutdown: {}", resp);
    client.notify("textDocument/didOpen", "{\"textDocument\":{\"uri\":\"file:///x.bone\",\"text\":\"fn main():\\n    println(1)\\n\"}}");
    client.notify("exit", "null");
    assert_eq!(client.wait_exit(), 0);

    // exit before initialize: code 1.
    let mut client = Client::spawn();
    client.notify("exit", "null");
    assert_eq!(client.wait_exit(), 1);

    // EOF without shutdown: code 1. EOF after shutdown: code 0.
    let mut client = Client::spawn();
    client.initialize();
    client.close_stdin();
    assert_eq!(client.wait_exit(), 1);

    let mut client = Client::spawn();
    client.initialize();
    let resp = client.request(2, "shutdown", "null");
    assert!(resp.contains("\"result\":null"), "shutdown: {}", resp);
    client.close_stdin();
    assert_eq!(client.wait_exit(), 0);
}

#[test]
fn unicode_positions_hover_diagnostic_and_ranged_edit() {
    let mut client = Client::spawn();
    client.initialize();
    let uri = "file:///tmp/bone-lsp-conf-uni.bone";

    // Emoji (2 UTF-16 units each) and CJK (1 unit, 3 bytes) before
    // the hover target on the same line, inside interpolation.
    let doc = "fn main():\n    let hero = 42\n    let villain = 7\n    println(\"\u{1F600}\u{1F600} \u{4F60}\u{597D} {hero}\")\n";
    let diag = client.did_open(uri, doc);
    assert!(diag.contains("\"diagnostics\":[]"), "unicode diag: {}", diag);

    let line = "    println(\"\u{1F600}\u{1F600} \u{4F60}\u{597D} {hero}\")";
    let hero_char = line.find("hero").unwrap();
    let hero_utf16 = line[..hero_char].encode_utf16().count();
    assert_eq!(hero_utf16, 22); // guards the fixture itself
    let resp = client.request(
        2,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":3,\"character\":{}}}}}",
            uri,
            hero_utf16 + 2
        ),
    );
    assert!(resp.contains("hero: Int"), "unicode hover: {}", resp);
    assert!(
        resp.contains(&format!(
            "\"range\":{{\"start\":{{\"line\":3,\"character\":{}}},\"end\":{{\"line\":3,\"character\":{}}}}}",
            hero_utf16,
            hero_utf16 + 4
        )),
        "unicode hover range: {}",
        resp
    );

    // Ranged edit addressed in UTF-16 units after the emoji:
    // hero -> villain inside the interpolation. A byte- or
    // char-based conversion would corrupt the buffer.
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":2}},\"contentChanges\":[{{\"range\":{{\"start\":{{\"line\":3,\"character\":{}}},\"end\":{{\"line\":3,\"character\":{}}}}},\"text\":\"villain\"}}]}}",
            uri,
            hero_utf16,
            hero_utf16 + 4
        ),
    );
    let diag = client.wait_for("textDocument/publishDiagnostics");
    assert!(diag.contains("\"diagnostics\":[]"), "ranged edit diag: {}", diag);
    let resp = client.request(
        3,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":3,\"character\":{}}}}}",
            uri,
            hero_utf16 + 2
        ),
    );
    assert!(resp.contains("villain: Int"), "hover after ranged edit: {}", resp);

    // Diagnostic range after emoji: the error span must be
    // reported in UTF-16 units, not chars or bytes.
    let bad = "fn main():\n    println(\"\u{1F600}\u{1F600}\" + 1)\n";
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":3}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            uri,
            json_escape(bad)
        ),
    );
    let diag = client.wait_for("\"severity\":1");
    let bad_line = "    println(\"\u{1F600}\u{1F600}\" + 1)";
    let plus_utf16 = bad_line[..bad_line.find('+').unwrap()].encode_utf16().count();
    assert!(
        diag.contains(&format!("\"character\":{}", plus_utf16)),
        "emoji diagnostic character {}: {}",
        plus_utf16,
        diag
    );

    // Same for CJK (1 UTF-16 unit but 3 UTF-8 bytes each).
    let bad_cjk = "fn main():\n    println(\"\u{4F60}\u{597D}\u{4E16}\u{754C}\" + 1)\n";
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":4}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            uri,
            json_escape(bad_cjk)
        ),
    );
    let diag = client.wait_for("\"severity\":1");
    let cjk_line = "    println(\"\u{4F60}\u{597D}\u{4E16}\u{754C}\" + 1)";
    let plus_utf16 = cjk_line[..cjk_line.find('+').unwrap()].encode_utf16().count();
    assert!(
        diag.contains(&format!("\"character\":{}", plus_utf16)),
        "CJK diagnostic character {}: {}",
        plus_utf16,
        diag
    );

    client.shutdown_exit();
}

#[test]
fn large_document_10k_lines() {
    let mut client = Client::spawn();
    client.initialize();
    let uri = "file:///tmp/bone-lsp-conf-large.bone";

    // 3333 functions x 3 lines + main = just over 10k lines.
    let mut doc = String::new();
    for i in 0..3333 {
        doc.push_str(&format!("fn f{}() -> Int:\n    return {}\n\n", i, i));
    }
    let main_line = doc.matches('\n').count();
    doc.push_str("fn main():\n    println(f3332())\n");
    assert!(doc.matches('\n').count() >= 10_000);

    let diag = client.did_open(uri, &doc);
    assert!(diag.contains("\"diagnostics\":[]"), "large diag: {:.200}", diag);

    // Hover on the call in main, ~10k lines in.
    let resp = client.request(
        2,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":{},\"character\":13}}}}",
            uri,
            main_line + 1
        ),
    );
    assert!(resp.contains("fn f3332() -> Int"), "large hover: {}", resp);

    // Document symbols cover the whole file.
    let resp = client.request(
        3,
        "textDocument/documentSymbol",
        &format!("{{\"textDocument\":{{\"uri\":\"{}\"}}}}", uri),
    );
    assert!(resp.contains("\"name\":\"f0\""), "large symbols head");
    assert!(resp.contains("\"name\":\"f3332\""), "large symbols tail");
    assert!(resp.contains("\"name\":\"main\""), "large symbols main");

    // An error on the last line is reported at the right line.
    let bad = format!("{}fn broken():\n    let x: Int = \"nope\"\n", doc);
    let bad_line0 = bad.matches('\n').count() - 1;
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":2}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            uri,
            json_escape(&bad)
        ),
    );
    let diag = client.wait_for("\"severity\":1");
    assert!(
        diag.contains(&format!("\"line\":{}", bad_line0)),
        "large doc diagnostic line {}: {:.300}",
        bad_line0,
        diag
    );

    client.shutdown_exit();
}

#[test]
fn multiple_diagnostics_published_together() {
    let mut client = Client::spawn();
    client.initialize();
    let uri = "file:///tmp/bone-lsp-conf-multi.bone";

    // Three independent type errors: two in main, one in another
    // function. All must arrive in one publishDiagnostics.
    let doc = "fn helper() -> Int:\n    let a: Int = \"x\"\n    return a\n\nfn main():\n    let b: Int = \"y\"\n    let c: String = 42\n    println(helper())\n";
    let diag = client.did_open(uri, doc);
    let count = diag.matches("\"severity\":1").count();
    assert!(count >= 3, "expected >=3 diagnostics, got {}: {}", count, diag);
    for line in [1, 5, 6] {
        assert!(
            diag.contains(&format!("\"line\":{}", line)),
            "missing diagnostic at line {}: {}",
            line,
            diag
        );
    }

    // Fixing the document clears them all.
    let good = "fn helper() -> Int:\n    let a: Int = 1\n    return a\n\nfn main():\n    let b: Int = 2\n    let c: String = \"z\"\n    println(helper())\n";
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":2}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            uri,
            json_escape(good)
        ),
    );
    let diag = client.wait_for("\"diagnostics\":[]");
    assert!(diag.contains(uri), "cleared diag: {}", diag);

    client.shutdown_exit();
}

#[test]
fn package_dependency_resolved_for_diagnostics_definition_completion() {
    let root = temp_dir("pkg");
    let app = root.join("app");
    let lib = root.join("mylib");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::create_dir_all(lib.join("src")).unwrap();
    std::fs::write(
        app.join("bone.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n\n[dependencies]\nmylib = { path = \"../mylib\" }\n",
    )
    .unwrap();
    std::fs::write(
        lib.join("bone.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\nedition = \"2027\"\n\n[dependencies]\n",
    )
    .unwrap();
    std::fs::write(
        lib.join("src/lib.bone"),
        "pub fn greet(name: String) -> String:\n    return \"hi {name}\"\n",
    )
    .unwrap();
    let main_text = "import mylib\n\nfn main():\n    println(mylib.greet(\"elon\"))\n";
    let main_path = app.join("src/main.bone");
    std::fs::write(&main_path, main_text).unwrap();
    let main_uri = format!("file://{}", main_path.display());
    let lib_uri = format!("file://{}", lib.join("src/lib.bone").display());

    let mut client = Client::spawn();
    client.initialize();

    // No E4003 "cannot find module": the path dependency resolves.
    let diag = client.did_open(&main_uri, main_text);
    assert!(diag.contains("\"diagnostics\":[]"), "package diag: {}", diag);

    // Definition of mylib.greet jumps into the dependency.
    let resp = client.request(
        2,
        "textDocument/definition",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":3,\"character\":19}}}}",
            main_uri
        ),
    );
    assert!(resp.contains(&lib_uri), "package definition uri: {}", resp);
    assert!(resp.contains("\"line\":0"), "package definition line: {}", resp);

    // Hover shows the dependency signature.
    let resp = client.request(
        3,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":3,\"character\":19}}}}",
            main_uri
        ),
    );
    assert!(
        resp.contains("fn greet(name: String) -> String"),
        "package hover: {}",
        resp
    );

    // Completion after `mylib.` offers the dependency's members.
    let resp = client.request(
        4,
        "textDocument/completion",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":3,\"character\":18}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("\"label\":\"greet\""), "package completion: {}", resp);

    client.shutdown_exit();

    // The language server must not write bone.lock (resolution is
    // read-only in the editor; locking is a build-time action).
    assert!(
        !app.join("bone.lock").exists(),
        "LSP wrote bone.lock into the app package"
    );
    let _ = std::fs::remove_dir_all(&root);
}
