// Fuzz targets beyond the frontend (audit v0.3, F-12): the bone.toml
// manifest parser, the bone.lock parser, and the LSP framing/JSON
// layer. Deterministic seeded harness, no new dependencies (same
// xorshift PRNG style as tests/fuzz_robustness.rs). Every input must
// produce Ok or a clean diagnostic/error — never a panic, abort, or
// hang.
//
// Manifest/lock parsers are exercised directly (they are `pub` in
// src/package.rs; the crate is binary-only, so the modules are
// included by path like fuzz_robustness.rs does). The LSP JSON parser
// and framing reader are private to src/lsp.rs, so they are fuzzed
// black-box through the real `bone lsp` subprocess: correctly framed
// garbage bodies must each get a JSON-RPC error and leave the server
// in sync, and broken framing must end the process with a clean exit
// code (0/1), never a signal or a hang.
//
// Scale: BONE_FUZZ_SCALE multiplies every iteration count (default 1).
// A long local run, e.g. BONE_FUZZ_SCALE=3, exercises 50k+ inputs
// across the targets; the default keeps `cargo test` fast.
#![allow(dead_code)]

#[path = "../src/diag.rs"]
mod diag;
#[path = "../src/ast.rs"]
mod ast;
#[path = "../src/lexer.rs"]
mod lexer;
#[path = "../src/parser.rs"]
mod parser;
#[path = "../src/loader.rs"]
mod loader;
#[path = "../src/package.rs"]
mod package;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn scale() -> usize {
    std::env::var("BONE_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
}

fn mutate(rng: &mut Rng, seed: &str, fragments: &[&str]) -> String {
    let mut chars: Vec<char> = seed.chars().take(4000).collect();
    let edits = 1 + rng.below(20);
    for _ in 0..edits {
        if chars.is_empty() {
            break;
        }
        let pos = rng.below(chars.len());
        match rng.below(6) {
            0 => {
                chars[pos] = *rng.pick(&[
                    '[', ']', '{', '}', '"', '=', ',', '#', '\\', '\n', '\t', '\0', 'x', '1', '-',
                    '_', '.', '/', ':', 'é', '🦴',
                ])
            }
            1 => chars.insert(pos, *rng.pick(&['[', '"', '\n', ' ', '=', '#', '\\'])),
            2 => {
                chars.remove(pos);
            }
            3 => chars.truncate(pos),
            4 => {
                // Splice a fragment in.
                let frag: Vec<char> = rng.pick(fragments).chars().collect();
                for (i, c) in frag.iter().enumerate() {
                    chars.insert((pos + i).min(chars.len()), *c);
                }
            }
            _ => {
                // Duplicate a slice (duplicate keys/sections/entries).
                let len = rng.below(80).min(chars.len() - pos);
                let slice: Vec<char> = chars[pos..pos + len].to_vec();
                for (i, c) in slice.iter().enumerate() {
                    chars.insert((pos + len + i).min(chars.len()), *c);
                }
            }
        }
    }
    chars.into_iter().collect()
}

fn random_bytes(rng: &mut Rng) -> String {
    let n = rng.below(1024);
    let bytes: Vec<u8> = (0..n).map(|_| (rng.next() % 256) as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn fragments_join(rng: &mut Rng, fragments: &[&str]) -> String {
    let n = 1 + rng.below(30);
    let mut s = String::new();
    for _ in 0..n {
        s.push_str(rng.pick(fragments));
    }
    s
}

// ---------------------------------------------------------------- manifest

const MANIFEST_SEED: &str = "[package]\nname = \"my_app\"\nversion = \"0.1.0\"\nedition = \"2027\"\nentry = \"src/main.bone\"\n\n[dependencies]\nmathlib = { path = \"../mathlib\" }\nweblib = { git = \"https://example.com/weblib.git\", tag = \"v1.0\" }\noldlib = \"1.0\"\n";

const MANIFEST_FRAGMENTS: &[&str] = &[
    "[package]\n", "[dependencies]\n", "[[package]]\n", "[unknown]\n", "[]\n", "[ ]\n",
    "name = \"app\"\n", "name = \"bad-name\"\n", "name = \"\"\n", "name = 1\n", "name =\n",
    "version = \"1.0\"\n", "edition = \"2027\"\n", "edition = \"1999\"\n", "entry = \"main.bone\"\n",
    "dep = { path = \"../dep\" }\n", "dep = { git = \"https://x/y.git\", rev = \"abc\" }\n",
    "dep = { git = \"u\", branch = \"main\", tag = \"v1\" }\n", "dep = { path = \"p\", git = \"u\" }\n",
    "dep = { unknown = \"x\" }\n", "dep = {}\n", "dep = { path = }\n", "dep = \"1.0\"\n",
    "dep-name = { path = \"p\" }\n", "\"quoted\" = \"x\"\n", "= \"orphan\"\n", "key value\n",
    "# comment\n", "name = \"a#b\" # trailing\n", "name = \"unterminated\n",
    "name = \"esc\\nape\\t\\\"q\\\"\\\\\"\n", "name = \"bad\\qescape\"\n", "name = \"\\u0041\"\n",
    "\n", "   \n", "\t", "\0", "\u{feff}", "é = \"x\"\n", "🦴\n", "name=\"tight\"\n",
    "dep={path=\"p\",}\n", "dep = { path = \"p\" , }\n", "dep = { path = \"p\" extra }\n",
];

fn exercise_manifest(text: &str) {
    let dir = Path::new("/fuzz");
    if let Ok(m) = package::parse_manifest(text, dir) {
        assert!(package::valid_package_name(&m.name), "invalid name accepted: {:?}", m.name);
        assert_eq!(m.edition, package::EDITION);
        for dep_name in m.dependencies.keys() {
            assert!(package::valid_package_name(dep_name), "invalid dep name: {:?}", dep_name);
        }
        // Round-trip: re-render from the parsed value and reparse;
        // name and dependencies must survive exactly.
        let mut rendered = format!(
            "[package]\nname = \"{}\"\nversion = \"{}\"\nedition = \"{}\"\n",
            m.name.replace('\\', "\\\\").replace('"', "\\\""),
            m.version.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"),
            m.edition
        );
        if let Some(entry) = &m.entry {
            rendered.push_str(&format!(
                "entry = \"{}\"\n",
                entry.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t")
            ));
        }
        rendered.push_str("\n[dependencies]\n");
        for (name, dep) in &m.dependencies {
            rendered.push_str(&format!("{} = {}\n", name, dep.to_toml()));
        }
        let again = package::parse_manifest(&rendered, dir)
            .unwrap_or_else(|e| panic!("round-trip reparse failed: {} (rendered: {:?})", e, rendered));
        assert_eq!(again.name, m.name);
        assert_eq!(again.dependencies, m.dependencies);
    }
}

#[test]
fn fuzz_manifest_no_panic_no_hang() {
    let iterations = 6000 * scale();
    let mut rng = Rng(0xB0E5_7001);
    for i in 0..iterations {
        let text = match i % 5 {
            0 => mutate(&mut rng, MANIFEST_SEED, MANIFEST_FRAGMENTS),
            1 => fragments_join(&mut rng, MANIFEST_FRAGMENTS),
            2 => random_bytes(&mut rng),
            3 => {
                // Many dependencies / long lines / deep inline braces.
                let n = [10usize, 100, 1000][rng.below(3)];
                match rng.below(3) {
                    0 => format!("[package]\nname = \"app\"\n[dependencies]\n{}", "dep = { path = \"p\" }\n".repeat(n)),
                    1 => format!("[package]\nname = \"{}\"\n", "x".repeat(n * 10)),
                    _ => format!("[package]\nname = \"app\"\n[dependencies]\ndep = {}\n", "{".repeat(n)),
                }
            }
            _ => mutate(&mut rng, MANIFEST_SEED, MANIFEST_FRAGMENTS),
        };
        let result = std::panic::catch_unwind(|| exercise_manifest(&text));
        if result.is_err() {
            panic!("manifest fuzz iteration {} panicked on input:\n{:?}", i, &text[..text.len().min(2000)]);
        }
    }
    assert!(iterations >= 6000);
}

#[test]
fn manifest_duplicate_name_is_error_like_other_keys() {
    // Regression: `name` used to bypass the duplicate-key check that
    // version/edition/entry already had, silently keeping the last.
    let dir = Path::new("/fuzz");
    for text in [
        "[package]\nname = \"first\"\nname = \"second\"\n",
        "[package]\nversion = \"0.1.0\"\nversion = \"0.2.0\"\nname = \"app\"\n",
        "[package]\nname = \"app\"\n[dependencies]\ndep = { path = \"a\" }\ndep = { path = \"b\" }\n",
    ] {
        assert!(package::parse_manifest(text, dir).is_err(), "duplicate accepted: {:?}", text);
    }
    assert!(package::parse_manifest(MANIFEST_SEED, dir).is_ok());
}

// ---------------------------------------------------------------- lockfile

const LOCK_SEED: &str = "# This file is automatically @generated by Bone.\n# It is not intended for manual editing.\nversion = 1\n\n[[package]]\nname = \"mathlib\"\nversion = \"0.1.0\"\nsource = \"path+../mathlib\"\nchecksum = \"abc123\"\n\n[[package]]\nname = \"weblib\"\nversion = \"1.0.0\"\nsource = \"git+https://example.com/weblib.git#deadbeef\"\nchecksum = \"def456\"\ndependencies = [\"mathlib\"]\n";

const LOCK_FRAGMENTS: &[&str] = &[
    "[[package]]\n", "[package]\n", "version = 1\n", "version = \"x\"\n", "name = \"a\"\n",
    "version = \"0.1.0\"\n", "source = \"path+../a\"\n", "checksum = \"00ff\"\n",
    "dependencies = [\"a\", \"b\"]\n", "dependencies = []\n", "dependencies = [\"a\" \"b\"]\n",
    "dependencies = [\"a\",]\n", "dependencies = \"a\"\n", "dependencies = [\n",
    "unknown = \"x\"\n", "name = \"unterminated\n", "name = 1\n", "= \"orphan\"\n",
    "# comment\n", "\n", "\0", "\u{feff}", "é\n", "name = \"a#b\"\n",
    "checksum = \"esc\\n\\t\\\"\"\n", "dependencies = [1, 2]\n",
];

fn exercise_lock(text: &str) {
    let file = Path::new("/fuzz/bone.lock");
    if let Ok(entries) = package::parse_lock(text, file) {
        for e in &entries {
            assert!(!e.name.is_empty() && !e.source.is_empty() && !e.checksum.is_empty());
        }
        // Round-trip: render then reparse must give identical entries.
        let rendered = package::render_lock(&entries);
        let again = package::parse_lock(&rendered, file)
            .unwrap_or_else(|e| panic!("lock round-trip reparse failed: {} (rendered: {:?})", e, rendered));
        assert_eq!(again, entries, "lock round-trip changed entries (input: {:?})", &text[..text.len().min(500)]);
    }
}

#[test]
fn fuzz_lock_no_panic_no_hang() {
    let iterations = 6000 * scale();
    let mut rng = Rng(0xB0E5_7002);
    for i in 0..iterations {
        let text = match i % 5 {
            0 => mutate(&mut rng, LOCK_SEED, LOCK_FRAGMENTS),
            1 => fragments_join(&mut rng, LOCK_FRAGMENTS),
            2 => random_bytes(&mut rng),
            3 => {
                let n = [10usize, 100, 1000][rng.below(3)];
                match rng.below(3) {
                    0 => format!("version = 1\n{}", "[[package]]\nname = \"a\"\nsource = \"s\"\nchecksum = \"c\"\n".repeat(n)),
                    1 => format!("[[package]]\nname = \"a\"\nsource = \"s\"\nchecksum = \"c\"\ndependencies = [{}]\n", "\"d\", ".repeat(n)),
                    _ => format!("[[package]]\nname = \"{}\"\n", "x".repeat(n * 10)),
                }
            }
            _ => mutate(&mut rng, LOCK_SEED, LOCK_FRAGMENTS),
        };
        let result = std::panic::catch_unwind(|| exercise_lock(&text));
        if result.is_err() {
            panic!("lock fuzz iteration {} panicked on input:\n{:?}", i, &text[..text.len().min(2000)]);
        }
    }
    assert!(iterations >= 6000);
}

// ---------------------------------------------------------------- LSP (black-box)

fn bone_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

const JSON_FRAGMENTS: &[&str] = &[
    "{", "}", "[", "]", "\"jsonrpc\":\"2.0\"", "\"id\":1", "\"id\":\"x\"", "\"id\":null",
    // Near-miss lifecycle methods only: a well-formed exit would end
    // the session legitimately (covered by tests/lsp.rs, not here).
    "\"method\":\"initialize \"", "\"method\":\" shutdown\"", "\"method\":\"exit \"",
    "\"method\":\"textDocument/hover\"", "\"method\":123", "\"params\":{}",
    "\"params\":{\"textDocument\":{\"uri\":\"file:///x.bone\"},\"position\":{\"line\":0,\"character\":0}}",
    "\"params\":[1,2,3]", "true", "false", "null", "123", "-1.5e999", "01", "1.", ".5",
    "\"str\"", "\"esc\\n\\u0041\"", "\"bad\\q\"", "\"\\ud800\"", "\"\\ud800\\udc00\"",
    "\"unterminated", ",", ":", " ", "\n", "\t", "\0", "é", "🦴", "NaN", "Infinity",
];

/// One fuzz JSON body. Deliberately never a well-formed
/// initialize/shutdown/exit/didOpen, so the session stays in the
/// pre-initialize state where every request-shaped message is answered
/// and the stream stays in sync; the sentinel at the end proves it.
fn gen_json_body(rng: &mut Rng, i: usize) -> Vec<u8> {
    match i % 6 {
        0 => fragments_join(rng, JSON_FRAGMENTS).into_bytes(),
        1 => {
            // Mutated request with a fuzzed (never lifecycle) method.
            let method = rng.pick(&[
                "textDocument/hover", "textDocument/completion", "workspace/symbol", "",
                "initialize ", " shutdown", "exit ", "unknown/method", "é🦴",
            ]);
            let params = rng.pick(&[
                "{}", "null", "[]", "[1,{\"a\":[true,null]}]", "{\"line\":-1}",
                "{\"position\":{\"line\":999999999,\"character\":999999999}}",
                "{\"textDocument\":{\"uri\":123}}", "\"string params\"", "42",
            ]);
            mutate(
                rng,
                &format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"{}\",\"params\":{}}}", i, method, params),
                JSON_FRAGMENTS,
            )
            .into_bytes()
        }
        2 => {
            // Deep nesting, around and past the parser's depth cap.
            let n = [10usize, 100, 199, 200, 201, 500, 5000][rng.below(7)];
            match rng.below(3) {
                0 => format!("{}{}", "[".repeat(n), "]".repeat(n)).into_bytes(),
                1 => format!("{{\"a\":{}1{}}}", "[".repeat(n), "]".repeat(n)).into_bytes(),
                _ => format!("{{\"id\":1,\"method\":\"x\",\"params\":{}1{}}}", "{\"a\":".repeat(n.min(600)), "}".repeat(n.min(600))).into_bytes(),
            }
        }
        3 => {
            // Random bytes, often invalid UTF-8 (framing stays correct).
            let n = rng.below(512);
            (0..n).map(|_| (rng.next() % 256) as u8).collect()
        }
        4 => {
            // Number/string edge cases as whole bodies.
            rng.pick(&[
                "1e999", "-0", "0.1e-999", "123456789012345678901234567890", "\"\\ud83e\\uddb4\"",
                "\"\\ud800\\u0041\"", "\"\\u00\"", "\"\\uZZZZ\"", "\"a\rb\"", "\"a\nb\"",
                "truex", "nul", "nulll", "[1,]", "{\"a\":1,}", "{'a':1}", "{\"a\" 1}",
                "", " ", "\u{feff}{}", "{\"id\":1e999,\"method\":\"x\"}",
            ])
            .as_bytes()
            .to_vec()
        }
        _ => {
            // Long strings / many keys.
            let n = [100usize, 5000, 50000][rng.below(3)];
            if rng.below(2) == 0 {
                format!("{{\"id\":1,\"method\":\"x\",\"params\":\"{}\"}}", "y".repeat(n)).into_bytes()
            } else {
                let keys: Vec<String> = (0..n / 10).map(|k| format!("\"k{}\":{}", k, k)).collect();
                format!("{{{}}}", keys.join(",")).into_bytes()
            }
        }
    }
}

/// Read framed messages from the server until `want_id` appears in a
/// body or the deadline passes. Returns (frames seen, found).
fn read_until_id(rx: &mpsc::Receiver<String>, want: &str, deadline: Instant) -> (usize, bool) {
    let mut frames = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return (frames, false);
        }
        match rx.recv_timeout(remaining) {
            Ok(body) => {
                frames += 1;
                if body.contains(want) {
                    return (frames, true);
                }
            }
            Err(_) => return (frames, false),
        }
    }
}

fn spawn_lsp() -> (Child, mpsc::Receiver<String>) {
    let mut child = Command::new(bone_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bone lsp");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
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
            let Some(len) = len else { return };
            let mut body = vec![0u8; len];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            if tx.send(String::from_utf8_lossy(&body).into_owned()).is_err() {
                return;
            }
        }
    });
    (child, rx)
}

#[test]
fn fuzz_lsp_json_bodies_stay_in_sync() {
    let total = 6000 * scale();
    let per_session = 500usize;
    let mut rng = Rng(0xB0E5_7003);
    let mut sent = 0usize;
    while sent < total {
        let batch = per_session.min(total - sent);
        let (mut child, rx) = spawn_lsp();
        let mut stdin = child.stdin.take().unwrap();
        let mut payload: Vec<u8> = Vec::new();
        for j in 0..batch {
            payload.extend(frame(&gen_json_body(&mut rng, sent + j)));
        }
        // Sentinel: a real initialize must still be answered, proving
        // framing never desynced across the whole batch.
        payload.extend(frame(br#"{"jsonrpc":"2.0","id":987654,"method":"initialize","params":{}}"#));
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
            let _ = stdin.flush();
            stdin
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        let (frames, found) = read_until_id(&rx, "987654", deadline);
        assert!(found, "LSP server desynced/died after {} fuzz bodies in session ({} responses seen)", batch, frames);
        assert!(frames >= 1);
        // Clean shutdown sequence, then the process must exit 0.
        let mut stdin = writer.join().unwrap();
        let _ = stdin.write_all(&frame(br#"{"jsonrpc":"2.0","id":987655,"method":"shutdown"}"#));
        let _ = stdin.write_all(&frame(br#"{"jsonrpc":"2.0","method":"exit"}"#));
        let _ = stdin.flush();
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match child.try_wait().unwrap() {
                Some(s) => break s,
                None => {
                    assert!(Instant::now() < deadline, "bone lsp hung on shutdown after fuzz batch");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        assert_eq!(status.code(), Some(0), "bone lsp exit after clean shutdown: {:?}", status);
        sent += batch;
    }
    assert!(sent >= 6000);
}

#[test]
fn fuzz_lsp_framing_clean_exit_never_signal_or_hang() {
    let iterations = 150 * scale();
    let mut rng = Rng(0xB0E5_7004);
    let templates: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"garbage\r\n\r\n{}".to_vec(),
        b"Content-Length: 2\r\n\r\n{}".to_vec(),
        b"Content-Length: 0\r\n\r\n".to_vec(),
        b"Content-Length: -1\r\n\r\n".to_vec(),
        b"Content-Length: +2\r\n\r\n{}".to_vec(),
        b"Content-Length: 999999999\r\n\r\n".to_vec(),
        b"Content-Length: 18446744073709551616\r\n\r\n".to_vec(),
        b"Content-Length: abc\r\n\r\n{}".to_vec(),
        b"Content-Length:2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}".to_vec(),
        b"content-length: 2\r\n\r\n{}".to_vec(),
        b"Content-Length: 5\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        b"Content-Length: 100\r\n\r\n{}".to_vec(),
        b"Content-Length: 2\r\n\r\n{}extra".to_vec(),
        b"Content-Length: 2\n\n{}".to_vec(),
        b"X-Unknown: v\r\n\r\n{}".to_vec(),
        b"Content-Length: 2".to_vec(),
        b"Content-Length: 2\r\n".to_vec(),
        b"\r\n\r\n".to_vec(),
        b"Content-Length:  2  \r\n\r\n{}".to_vec(),
        format!("{}: v\r\n\r\n", "H".repeat(9000)).into_bytes(),
        format!("Content-Length: {}\r\n\r\n", 64 * 1024 * 1024).into_bytes(),
        format!("Content-Length: {}\r\n\r\n", 64 * 1024 * 1024 + 1).into_bytes(),
    ];
    for i in 0..iterations {
        let input: Vec<u8> = match i % 3 {
            0 => {
                // Mutated template bytes.
                let mut bytes = rng.pick(&templates).clone();
                for _ in 0..1 + rng.below(12) {
                    if bytes.is_empty() {
                        break;
                    }
                    let pos = rng.below(bytes.len());
                    match rng.below(3) {
                        0 => bytes[pos] = (rng.next() % 256) as u8,
                        1 => bytes.insert(pos, (rng.next() % 256) as u8),
                        _ => {
                            bytes.remove(pos);
                        }
                    }
                }
                bytes
            }
            1 => {
                let n = rng.below(1024);
                (0..n).map(|_| (rng.next() % 256) as u8).collect()
            }
            _ => rng.pick(&templates).clone(),
        };
        let mut child = Command::new(bone_bin())
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bone lsp");
        let mut stdin = child.stdin.take().unwrap();
        // Input is small; the server may exit early (broken pipe is fine).
        let _ = stdin.write_all(&input);
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match child.try_wait().unwrap() {
                Some(s) => break s,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        panic!("bone lsp hung on framing fuzz iteration {} input {:?}", i, &input[..input.len().min(300)]);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        assert!(
            matches!(status.code(), Some(0) | Some(1)),
            "bone lsp framing fuzz iteration {} exited abnormally {:?} on input {:?}",
            i,
            status,
            &input[..input.len().min(300)]
        );
    }
    assert!(iterations >= 150);
}
