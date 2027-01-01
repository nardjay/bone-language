//! LSP integration test: scripted JSON-RPC session against the built
//! `bone lsp` binary over stdio.
//!
//! NOTE: this needs `bone lsp` wired in src/main.rs (`mod lsp;` plus a
//! `"lsp" => Ok(lsp::run_lsp())` dispatch arm). Until that wiring lands
//! the server answers "unknown command 'lsp'" and exits, so these tests
//! fail at initialize — that is expected, not a server bug.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const GOOD_MAIN: &str = "import std.math\n\
import greeter\n\
\n\
struct Player:\n    name: String\n    hp: Int\n\
\n\
fn heal(player: Player, amount: Int) -> Player:\n    let hp = math.min(100, player.hp + amount)\n    return Player(name=player.name, hp=hp)\n\
\n\
fn main():\n    let mut hero = Player(name=\"Elon\", hp=50)\n    hero = heal(hero, 10)\n    println(greeter.greet(hero.name))\n    println(\"{hero.hp}\")\n";

const GREETER: &str = "pub fn greet(name: String) -> String:\n    return \"Hello, {name}!\"\n";

const BAD_MAIN: &str = "fn main():\n    let x: Int = \"nope\"\n    println(x)\n";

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

struct Client {
    child: Child,
    stdin: ChildStdin,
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
                // Read headers.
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
        Client { child, stdin, messages: rx, pending: Vec::new() }
    }

    fn send_raw(&mut self, body: &str) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
        self.stdin.flush().unwrap();
    }

    fn send(&mut self, body: String) {
        self.send_raw(&body);
    }

    fn next_message(&mut self) -> String {
        if !self.pending.is_empty() {
            return self.pending.remove(0);
        }
        self.messages
            .recv_timeout(Duration::from_secs(15))
            .expect("timed out waiting for LSP message (server hung or exited)")
    }

    /// Wait for the response with this id, stashing notifications.
    fn wait_response(&mut self, id: i64) -> String {
        let needle = format!("\"id\":{}", id);
        for i in 0..self.pending.len() {
            if self.pending[i].contains(&needle) {
                return self.pending.remove(i);
            }
        }
        loop {
            let msg = self
                .messages
                .recv_timeout(Duration::from_secs(15))
                .expect("timed out waiting for LSP response");
            if msg.contains(&needle) {
                return msg;
            }
            self.pending.push(msg);
        }
    }

    /// Wait for a publishDiagnostics notification for `uri` whose body
    /// contains `needle` (use "\"diagnostics\":[]" for "no errors").
    fn wait_diagnostics(&mut self, uri: &str, needle: &str) -> String {
        loop {
            let msg = self.next_message();
            if msg.contains("textDocument/publishDiagnostics")
                && msg.contains(uri)
                && msg.contains(needle)
            {
                return msg;
            }
            // Keep waiting: earlier diagnostics may be stale.
        }
    }

    fn request(&mut self, id: i64, method: &str, params: &str) -> String {
        self.send(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"{}\",\"params\":{}}}",
            id, method, params
        ));
        self.wait_response(id)
    }

    fn notify(&mut self, method: &str, params: &str) {
        self.send(format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}",
            method, params
        ));
    }

    fn wait_exit(&mut self) -> i32 {
        for _ in 0..100 {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("bone lsp did not exit");
    }
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bone-lsp-test-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("greeter.bone"), GREETER).unwrap();
    std::fs::write(dir.join("main.bone"), GOOD_MAIN).unwrap();
    dir
}

fn uri_of(path: &PathBuf) -> String {
    format!("file://{}", path.display())
}

#[test]
fn lsp_full_session() {
    let dir = fixture_dir("full");
    let main_path = dir.join("main.bone");
    let main_uri = uri_of(&main_path);
    let greeter_uri = uri_of(&dir.join("greeter.bone"));
    let mut client = Client::spawn();

    // initialize: capabilities advertise full sync + our providers.
    let resp = client.request(
        1,
        "initialize",
        "{\"processId\":null,\"rootUri\":null,\"capabilities\":{}}",
    );
    assert!(resp.contains("\"hoverProvider\":true"), "initialize: {}", resp);
    assert!(resp.contains("\"completionProvider\""), "initialize: {}", resp);
    assert!(resp.contains("\"definitionProvider\":true"), "initialize: {}", resp);
    assert!(resp.contains("\"documentSymbolProvider\":true"), "initialize: {}", resp);
    assert!(resp.contains("\"change\":1"), "full sync: {}", resp);
    assert!(resp.contains("\"name\":\"bone-lsp\""), "serverInfo: {}", resp);
    client.notify("initialized", "{}");

    // didOpen with good code (imports resolve greeter.bone from disk):
    // diagnostics must be empty.
    client.notify(
        "textDocument/didOpen",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"languageId\":\"bone\",\"version\":1,\"text\":\"{}\"}}}}",
            main_uri,
            json_escape(GOOD_MAIN)
        ),
    );
    client.wait_diagnostics(&main_uri, "\"diagnostics\":[]");

    // Hover on the heal(...) call shows the real signature.
    let resp = client.request(
        2,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":13,\"character\":12}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("fn heal(player: Player, amount: Int) -> Player"), "hover heal: {}", resp);

    // Hover on `hero` inside string interpolation shows the inferred type.
    let resp = client.request(
        3,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":15,\"character\":15}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("hero: Player"), "hover hero: {}", resp);

    // Hover on math.min shows the std signature.
    let resp = client.request(
        4,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":8,\"character\":19}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("math.min"), "hover math.min: {}", resp);

    // Completion right after `math.` offers std.math members only-ish.
    let resp = client.request(
        5,
        "textDocument/completion",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":8,\"character\":18}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("\"label\":\"min\""), "completion math.: {}", resp);
    assert!(resp.contains("\"label\":\"pi\""), "completion math.: {}", resp);
    assert!(!resp.contains("\"label\":\"println\""), "completion math. must be scoped: {}", resp);

    // General completion offers locals, decls, builtins, keywords.
    let resp = client.request(
        6,
        "textDocument/completion",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":13,\"character\":4}}}}",
            main_uri
        ),
    );
    for label in ["hero", "heal", "Player", "println", "fn", "math.max"] {
        assert!(
            resp.contains(&format!("\"label\":\"{}\"", label)),
            "general completion missing {}: {}",
            label,
            resp
        );
    }

    // Definition of greeter.greet jumps into greeter.bone line 0.
    let resp = client.request(
        7,
        "textDocument/definition",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":14,\"character\":21}}}}",
            main_uri
        ),
    );
    assert!(resp.contains(&greeter_uri), "definition greet uri: {}", resp);
    assert!(resp.contains("\"line\":0"), "definition greet line: {}", resp);

    // Definition of heal jumps to its declaration in the same file.
    let resp = client.request(
        8,
        "textDocument/definition",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":13,\"character\":12}}}}",
            main_uri
        ),
    );
    assert!(resp.contains(&main_uri), "definition heal uri: {}", resp);
    assert!(resp.contains("\"line\":7"), "definition heal line: {}", resp);

    // Document symbols: struct with field children, functions, imports.
    let resp = client.request(
        9,
        "textDocument/documentSymbol",
        &format!("{{\"textDocument\":{{\"uri\":\"{}\"}}}}", main_uri),
    );
    for name in ["Player", "name", "hp", "heal", "main", "std.math", "greeter"] {
        assert!(
            resp.contains(&format!("\"name\":\"{}\"", name)),
            "documentSymbol missing {}: {}",
            name,
            resp
        );
    }
    assert!(resp.contains("\"kind\":23"), "struct symbol kind: {}", resp);

    // didChange to bad code: real checker diagnostic (E3001, line 1).
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":2}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            main_uri,
            json_escape(BAD_MAIN)
        ),
    );
    let diag = client.wait_diagnostics(&main_uri, "\"severity\":1");
    assert!(diag.contains("\"code\":\"E3001\""), "diagnostic code: {}", diag);
    assert!(diag.contains("\"line\":1"), "diagnostic line: {}", diag);
    assert!(diag.contains("type mismatch"), "diagnostic message: {}", diag);
    assert!(diag.contains("\"source\":\"bone\""), "diagnostic source: {}", diag);

    // didChange back to good code clears diagnostics.
    client.notify(
        "textDocument/didChange",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\",\"version\":3}},\"contentChanges\":[{{\"text\":\"{}\"}}]}}",
            main_uri,
            json_escape(GOOD_MAIN)
        ),
    );
    client.wait_diagnostics(&main_uri, "\"diagnostics\":[]");

    // didClose clears diagnostics too.
    client.notify(
        "textDocument/didClose",
        &format!("{{\"textDocument\":{{\"uri\":\"{}\"}}}}", main_uri),
    );
    client.wait_diagnostics(&main_uri, "\"diagnostics\":[]");

    // shutdown -> null result; further requests are rejected; exit -> 0.
    let resp = client.request(10, "shutdown", "null");
    assert!(resp.contains("\"result\":null"), "shutdown: {}", resp);
    let resp = client.request(
        11,
        "textDocument/hover",
        &format!(
            "{{\"textDocument\":{{\"uri\":\"{}\"}},\"position\":{{\"line\":0,\"character\":0}}}}",
            main_uri
        ),
    );
    assert!(resp.contains("\"code\":-32600"), "request after shutdown: {}", resp);
    client.notify("exit", "null");
    assert_eq!(client.wait_exit(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lsp_robustness() {
    let mut client = Client::spawn();

    // Request before initialize -> -32002.
    let resp = client.request(
        1,
        "textDocument/hover",
        "{\"textDocument\":{\"uri\":\"file:///nope.bone\"},\"position\":{\"line\":0,\"character\":0}}",
    );
    assert!(resp.contains("\"code\":-32002"), "before initialize: {}", resp);

    // Malformed JSON body -> -32700, server keeps running.
    client.send_raw("{not json");
    let resp = client.next_message();
    assert!(resp.contains("\"code\":-32700"), "parse error: {}", resp);
    assert!(resp.contains("\"id\":null"), "parse error id: {}", resp);

    // Initialize still works after the garbage.
    let resp = client.request(2, "initialize", "{\"capabilities\":{}}");
    assert!(resp.contains("\"result\""), "initialize after garbage: {}", resp);
    client.notify("initialized", "{}");

    // Unknown method -> -32601; unknown notification is ignored.
    let resp = client.request(3, "textDocument/references", "{}");
    assert!(resp.contains("\"code\":-32601"), "unknown method: {}", resp);
    client.notify("workspace/didChangeConfiguration", "{\"settings\":{}}");
    client.notify("$/cancelRequest", "{\"id\":99}");

    // Bad params -> -32602, not a crash.
    let resp = client.request(4, "textDocument/hover", "{}");
    assert!(resp.contains("\"code\":-32602"), "bad params: {}", resp);

    // Hover in a document that was never opened -> null, not a crash.
    let resp = client.request(
        5,
        "textDocument/hover",
        "{\"textDocument\":{\"uri\":\"file:///never-opened.bone\"},\"position\":{\"line\":0,\"character\":0}}",
    );
    assert!(resp.contains("\"result\":null"), "unopened doc hover: {}", resp);

    // exit without shutdown -> exit code 1.
    client.notify("exit", "null");
    assert_eq!(client.wait_exit(), 1);
}
