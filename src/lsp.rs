//! Bone language server (`bone lsp`): LSP over stdio, JSON-RPC 2.0.
//!
//! Wiring (coordinator, in `src/main.rs`): add `mod lsp;` with the other
//! modules and a dispatch arm in `run()`:
//!
//! ```ignore
//! "lsp" => Ok(lsp::run_lsp()),
//! ```
//!
//! plus a usage line `bone lsp    language server (LSP over stdio)`.
//! `run_lsp` returns the process exit code (0 after a clean
//! shutdown/exit sequence, 1 otherwise), matching the `i32` the other
//! `cmd_*` functions return inside their `Result`.
//!
//! No new dependencies: Cargo.toml has no serde, so this file carries a
//! small hand-rolled JSON parser/serializer. Diagnostics, hover types,
//! symbols, completion and definition are built from the real lexer /
//! parser / checker (`crate::parser::parse`, `crate::checker::check`)
//! run on the editor buffer plus its imports (open buffers win over
//! disk contents for imported files, mirroring `crate::loader`
//! resolution rules for local modules and for bone.toml package
//! dependencies, so definition/completion reach into dependency
//! packages; resolution is read-only here — the server never writes
//! bone.lock — and is cached per manifest, invalidated by manifest
//! mtimes).
//!
//! Diagnostics: the checker itself is first-error-only (it returns a
//! single `Diagnostic`). Publishing therefore re-runs it on a clone
//! with the offending statement blanked (replaced by `panic(...)`,
//! which type-checks as `!`), collecting up to `MAX_DIAGNOSTICS`
//! independent errors per publish. Errors the blanking cannot move
//! past (collect-phase errors such as duplicate definitions, bad
//! signatures, const/struct errors) still report just the first.
//! Annotated `let`s are blanked with a typed default value so later
//! uses keep checking against the annotation; unannotated ones get
//! the `panic(...)` placeholder, whose `!` type can leak into
//! follow-on errors — those cascade diagnostics (messages naming
//! `!` as a type, after the first error) are suppressed and blanked
//! past, which can in principle also hide a genuine error in code
//! that misuses a real `panic(...)` value. Parse and import errors
//! remain first-error-only.
//!
//! Robustness: malformed JSON bodies get a -32700 parse error and the
//! server keeps running; unknown request methods get -32601; bad params
//! get -32602; requests before `initialize` get -32002 and after
//! `shutdown` get -32600. Analysis runs under `catch_unwind`, so a
//! checker panic on adversarial input becomes a diagnostic instead of
//! killing the server. Only unrecoverable framing errors (missing or
//! oversized Content-Length) end the loop, because the byte stream
//! cannot be resynchronised after them.

use crate::ast::*;
use crate::checker;
use crate::diag::{Diagnostic, Span};
use crate::lexer::KEYWORDS;
use crate::loader::DepRoot;
use crate::package;
use crate::parser::parse;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Largest accepted message body. Editor documents are far below this;
/// the cap only stops a corrupt Content-Length from making the server
/// try to allocate unbounded memory.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// JSON nesting cap: deep enough for any real LSP params, shallow
/// enough that `[[[[...` cannot overflow the stack.
const MAX_JSON_DEPTH: usize = 200;
/// Cap on checker diagnostics published at once. The checker is
/// first-error-only, so each extra diagnostic costs one re-check of
/// a blanked clone (see module docs); the cap bounds that work on
/// badly broken large files.
const MAX_DIAGNOSTICS: usize = 10;

// ---------------------------------------------------------------------------
// Minimal JSON value, parser and serializer.
// Numbers keep their raw text so request ids round-trip exactly.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn s(v: &str) -> Json {
        Json::Str(v.to_string())
    }
    fn n(v: i64) -> Json {
        Json::Num(v.to_string())
    }
    fn obj(pairs: Vec<(&str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            // Last duplicate key wins, matching common JSON behaviour.
            Json::Obj(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(raw) => raw.parse::<i64>().ok().or_else(|| {
                raw.parse::<f64>().ok().and_then(|f| {
                    if f.is_finite() && f >= i64::MIN as f64 && f <= i64::MAX as f64 {
                        Some(f as i64)
                    } else {
                        None
                    }
                })
            }),
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    fn parse(text: &str) -> Result<Json, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut p = JsonParser { chars: &chars, pos: 0 };
        p.skip_ws();
        let v = p.value(0)?;
        p.skip_ws();
        if p.pos != p.chars.len() {
            return Err(format!("trailing characters at offset {}", p.pos));
        }
        Ok(v)
    }

    fn to_string(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(raw) => out.push_str(raw),
            Json::Str(s) => write_json_string(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(pairs) => {
                out.push('{');
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_string(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct JsonParser<'a> {
    chars: &'a [char],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }
    fn expect_lit(&mut self, lit: &str) -> Result<(), String> {
        for want in lit.chars() {
            if self.bump() != Some(want) {
                return Err(format!("invalid literal, expected `{}`", lit));
            }
        }
        Ok(())
    }
    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nested too deeply".to_string());
        }
        match self.peek() {
            Some('{') => {
                self.pos += 1;
                let mut pairs = Vec::new();
                self.skip_ws();
                if self.peek() == Some('}') {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                loop {
                    self.skip_ws();
                    let key = match self.value(depth + 1)? {
                        Json::Str(s) => s,
                        _ => return Err("object key must be a string".to_string()),
                    };
                    self.skip_ws();
                    if self.bump() != Some(':') {
                        return Err("expected ':' in object".to_string());
                    }
                    self.skip_ws();
                    let v = self.value(depth + 1)?;
                    pairs.push((key, v));
                    self.skip_ws();
                    match self.bump() {
                        Some(',') => continue,
                        Some('}') => break,
                        _ => return Err("expected ',' or '}' in object".to_string()),
                    }
                }
                Ok(Json::Obj(pairs))
            }
            Some('[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.peek() == Some(']') {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                loop {
                    self.skip_ws();
                    items.push(self.value(depth + 1)?);
                    self.skip_ws();
                    match self.bump() {
                        Some(',') => continue,
                        Some(']') => break,
                        _ => return Err("expected ',' or ']' in array".to_string()),
                    }
                }
                Ok(Json::Arr(items))
            }
            Some('"') => Ok(Json::Str(self.string()?)),
            Some('t') => {
                self.expect_lit("true")?;
                Ok(Json::Bool(true))
            }
            Some('f') => {
                self.expect_lit("false")?;
                Ok(Json::Bool(false))
            }
            Some('n') => {
                self.expect_lit("null")?;
                Ok(Json::Null)
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            _ => Err(format!("unexpected character at offset {}", self.pos)),
        }
    }
    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        // int part: 0 | [1-9][0-9]*
        match self.peek() {
            Some('0') => self.pos += 1,
            Some(c) if c.is_ascii_digit() => {
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err("invalid number".to_string()),
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err("invalid number fraction".to_string());
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err("invalid number exponent".to_string());
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        Ok(Json::Num(self.chars[start..self.pos].iter().collect()))
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let mut v: u32 = 0;
        for _ in 0..4 {
            let c = self.bump().ok_or("truncated \\u escape")?;
            let d = c.to_digit(16).ok_or("invalid \\u escape")?;
            v = v * 16 + d;
        }
        Ok(v)
    }
    fn string(&mut self) -> Result<String, String> {
        // Caller checked the opening quote.
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = self.bump().ok_or("unterminated string")?;
            match c {
                '"' => break,
                '\\' => {
                    let e = self.bump().ok_or("unterminated escape")?;
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{08}'),
                        'f' => out.push('\u{0c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let hi = self.hex4()?;
                            if (0xD800..0xDC00).contains(&hi) {
                                // High surrogate: a low one must follow.
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err("unpaired surrogate in \\u escape".to_string());
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("unpaired surrogate in \\u escape".to_string());
                                }
                                let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                                out.push(char::from_u32(cp).ok_or("invalid unicode escape")?);
                            } else if (0xDC00..0xE000).contains(&hi) {
                                return Err("unpaired surrogate in \\u escape".to_string());
                            } else {
                                out.push(char::from_u32(hi).ok_or("invalid unicode escape")?);
                            }
                        }
                        _ => return Err(format!("invalid escape '\\{}'", e)),
                    }
                }
                c if (c as u32) < 0x20 => return Err("control character in string".to_string()),
                c => out.push(c),
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Content-Length framing (LSP base protocol).
// ---------------------------------------------------------------------------

/// Read one message. `Ok(None)` = clean EOF before any header byte.
/// `Ok(Some(Err(msg)))` = a framed body that is not valid JSON/UTF-8;
/// the stream is still in sync, so the caller answers -32700 and
/// continues. `Err(_)` = framing itself is broken (missing/oversized
/// Content-Length, truncated body); the stream cannot be resynced.
fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Result<Json, String>>> {
    let mut content_length: Option<usize> = None;
    let mut saw_any_header = false;
    loop {
        let line = read_header_line(reader)?;
        match line {
            None => {
                if !saw_any_header {
                    return Ok(None);
                }
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF inside LSP headers"));
            }
            Some(line) if line.is_empty() => break,
            Some(line) => {
                saw_any_header = true;
                if let Some((name, value)) = line.split_once(':') {
                    if name.trim().eq_ignore_ascii_case("content-length") {
                        let parsed = value
                            .trim()
                            .parse::<usize>()
                            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Content-Length"))?;
                        if parsed > MAX_MESSAGE_BYTES {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Content-Length exceeds limit",
                            ));
                        }
                        content_length = Some(parsed);
                    }
                    // Content-Type and unknown headers are ignored.
                }
                // Header lines without ':' are ignored, not fatal.
            }
        }
    }
    let len = content_length
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header"))?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let text = match String::from_utf8(body) {
        Ok(t) => t,
        Err(_) => return Ok(Some(Err("message body is not valid UTF-8".to_string()))),
    };
    Ok(Some(Json::parse(&text)))
}

/// One header line without its CRLF/LF, capped so a peer that never
/// sends a newline cannot grow memory without bound. `Ok(None)` = EOF
/// before any byte of the line.
fn read_header_line<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    const MAX_HEADER_LINE: usize = 8192;
    let mut buf: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte)?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF inside LSP header line"));
        }
        if byte[0] == b'\n' {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > MAX_HEADER_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "LSP header line too long"));
        }
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn write_message<W: Write>(writer: &mut W, msg: &Json) -> io::Result<()> {
    let body = msg.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

// ---------------------------------------------------------------------------
// Static language tables for hover/completion. Names and signatures are
// taken from src/stdlib.rs (builtin_call / std_call) and LANGUAGE.md;
// keep them in sync when the stdlib grows.
// ---------------------------------------------------------------------------

/// (name, signature) for functions callable without any import.
const BUILTINS: &[(&str, &str)] = &[
    ("println", "fn println(value)"),
    ("print", "fn print(value)"),
    ("eprintln", "fn eprintln(value)"),
    ("panic", "fn panic(message: String) -> !"),
    ("assert", "fn assert(condition: Bool, message: String = ...)"),
    ("assert_eq", "fn assert_eq(actual, expected)"),
    ("read_line", "fn read_line(prompt: String = ...) -> String"),
    ("input", "fn input(prompt: String = ...) -> String"),
    ("to_float", "fn to_float(value) -> Float"),
    ("to_int", "fn to_int(value) -> Int"),
    ("to_string", "fn to_string(value) -> String"),
    ("parse_int", "fn parse_int(text: String) -> Result<Int, String>"),
    ("parse_float", "fn parse_float(text: String) -> Result<Float, String>"),
    ("len", "fn len(value) -> Int"),
    ("sqrt", "fn sqrt(x: Float) -> Float"),
    ("sin", "fn sin(x: Float) -> Float"),
    ("cos", "fn cos(x: Float) -> Float"),
    ("tan", "fn tan(x: Float) -> Float"),
    ("exp", "fn exp(x: Float) -> Float"),
    ("log", "fn log(x: Float) -> Float"),
    ("floor", "fn floor(x: Float) -> Float"),
    ("ceil", "fn ceil(x: Float) -> Float"),
    ("round", "fn round(x: Float) -> Float"),
    ("pow", "fn pow(base: Float, exponent: Float) -> Float"),
    ("abs", "fn abs(x)"),
    ("min", "fn min(a, b)"),
    ("max", "fn max(a, b)"),
    ("clamp", "fn clamp(value, low, high)"),
    ("ptr_of", "unsafe fn ptr_of(value) -> *T"),
    ("ptr_mut_of", "unsafe fn ptr_mut_of(value) -> *mut T"),
    ("exit", "fn exit(code: Int) -> !"),
    ("range", "fn range(end: Int) -> Vec<Int>"),
    ("size_of", "fn size_of<T>() -> Int"),
    ("align_of", "fn align_of<T>() -> Int"),
    ("Ok", "fn Ok(value) -> Result<T, E>"),
    ("Err", "fn Err(error) -> Result<T, E>"),
    ("Some", "fn Some(value) -> Option<T>"),
    ("None", "None: Option<T>"),
];

const BUILTIN_TYPES: &[(&str, &str)] = &[
    ("Int", "64-bit signed integer"),
    ("Float", "64-bit floating point"),
    ("Bool", "true or false"),
    ("String", "UTF-8 text"),
    ("Char", "a single character"),
    ("Byte", "a single byte"),
    ("Vec", "Vec<T>: growable list"),
    ("Map", "Map<K, V>: hash map"),
    ("Option", "Option<T>: Some(value) or None, no null"),
    ("Result", "Result<T, E>: Ok(value) or Err(error), use ? to propagate"),
    ("Json", "a parsed JSON value (std.json)"),
    ("I8", "8-bit signed integer"),
    ("I16", "16-bit signed integer"),
    ("I32", "32-bit signed integer"),
    ("I64", "64-bit signed integer"),
    ("U8", "8-bit unsigned integer"),
    ("U16", "16-bit unsigned integer"),
    ("U32", "32-bit unsigned integer"),
    ("U64", "64-bit unsigned integer"),
    ("F32", "32-bit floating point"),
    ("F64", "64-bit floating point"),
    ("TcpStream", "std.net TCP connection handle"),
    ("TcpListener", "std.net TCP listener handle"),
    ("UdpSocket", "std.net UDP socket handle"),
    ("Thread", "std.thread thread handle"),
    ("Channel", "Channel<T>: std.thread channel"),
    ("Future", "Future<T>: async task handle; await it inside an async fn"),
    ("Mutex", "std.thread mutex handle"),
    ("Atomic", "std.thread atomic integer handle"),
];

/// (module, members as (name, signature)) for `import std.<module>`.
/// Called as `<module>.<member>(...)` after the import.
const STD_MODULES: &[(&str, &[(&str, &str)])] = &[
    ("math", &[
        ("abs", "fn math.abs(x)"), ("min", "fn math.min(a, b)"), ("max", "fn math.max(a, b)"),
        ("clamp", "fn math.clamp(value, low, high)"), ("sqrt", "fn math.sqrt(x: Float) -> Float"),
        ("sin", "fn math.sin(x: Float) -> Float"), ("cos", "fn math.cos(x: Float) -> Float"),
        ("tan", "fn math.tan(x: Float) -> Float"), ("exp", "fn math.exp(x: Float) -> Float"),
        ("log", "fn math.log(x: Float) -> Float"), ("floor", "fn math.floor(x: Float) -> Float"),
        ("ceil", "fn math.ceil(x: Float) -> Float"), ("round", "fn math.round(x: Float) -> Float"),
        ("pow", "fn math.pow(base: Float, exponent: Float) -> Float"),
        ("pi", "fn math.pi() -> Float"), ("e", "fn math.e() -> Float"),
    ]),
    ("string", &[
        ("split", "fn string.split(text: String, separator: String) -> Vec<String>"),
        ("join", "fn string.join(parts: Vec<String>, separator: String) -> String"),
        ("trim", "fn string.trim(text: String) -> String"),
        ("upper", "fn string.upper(text: String) -> String"),
        ("lower", "fn string.lower(text: String) -> String"),
        ("contains", "fn string.contains(text: String, part: String) -> Bool"),
        ("starts_with", "fn string.starts_with(text: String, prefix: String) -> Bool"),
        ("ends_with", "fn string.ends_with(text: String, suffix: String) -> Bool"),
        ("replace", "fn string.replace(text: String, from: String, to: String) -> String"),
        ("repeat", "fn string.repeat(text: String, count: Int) -> String"),
        ("len", "fn string.len(text: String) -> Int"),
        ("index_of", "fn string.index_of(text: String, part: String) -> Int"),
        ("parse_int", "fn string.parse_int(text: String) -> Result<Int, String>"),
        ("parse_float", "fn string.parse_float(text: String) -> Result<Float, String>"),
    ]),
    ("list", &[
        ("map", "fn list.map(items: Vec<T>, f: fn(T) -> U) -> Vec<U>"),
        ("filter", "fn list.filter(items: Vec<T>, keep: fn(T) -> Bool) -> Vec<T>"),
        ("fold", "fn list.fold(items: Vec<T>, init: U, f: fn(U, T) -> U) -> U"),
        ("find", "fn list.find(items: Vec<T>, matches: fn(T) -> Bool) -> Option<T>"),
        ("any", "fn list.any(items: Vec<T>, matches: fn(T) -> Bool) -> Bool"),
        ("all", "fn list.all(items: Vec<T>, matches: fn(T) -> Bool) -> Bool"),
        ("with_capacity", "fn list.with_capacity(capacity: Int) -> Vec<T>"),
        ("sort", "fn list.sort(items: Vec<T>) -> Vec<T>"),
        ("reverse", "fn list.reverse(items: Vec<T>) -> Vec<T>"),
        ("sum", "fn list.sum(items: Vec<T>) -> T"),
        ("min", "fn list.min(items: Vec<T>) -> Option<T>"),
        ("max", "fn list.max(items: Vec<T>) -> Option<T>"),
        ("range", "fn list.range(end: Int) -> Vec<Int>"),
    ]),
    ("map", &[
        ("new", "fn map.new() -> Map<K, V>"),
        ("keys", "fn map.keys(m: Map<K, V>) -> Vec<K>"),
        ("values", "fn map.values(m: Map<K, V>) -> Vec<V>"),
        ("len", "fn map.len(m: Map<K, V>) -> Int"),
        ("get", "fn map.get(m: Map<K, V>, key: K) -> Option<V>"),
        ("has", "fn map.has(m: Map<K, V>, key: K) -> Bool"),
        ("remove", "fn map.remove(m: Map<K, V>, key: K) -> Bool"),
        ("set", "fn map.set(m: Map<K, V>, key: K, value: V)"),
        ("insert", "fn map.insert(m: Map<K, V>, key: K, value: V)"),
    ]),
    ("file", &[
        ("read", "fn file.read(path: String) -> Result<String, String>"),
        ("write", "fn file.write(path: String, contents: String) -> Result<(), String>"),
        ("append", "fn file.append(path: String, contents: String) -> Result<(), String>"),
        ("exists", "fn file.exists(path: String) -> Bool"),
        ("delete", "fn file.delete(path: String) -> Result<(), String>"),
    ]),
    ("json", &[
        ("parse", "fn json.parse(text: String) -> Result<Json, String>"),
        ("stringify", "fn json.stringify(value: Json) -> String"),
        ("null", "fn json.null() -> Json"),
        ("bool", "fn json.bool(value: Bool) -> Json"),
        ("int", "fn json.int(value: Int) -> Json"),
        ("float", "fn json.float(value: Float) -> Json"),
        ("string", "fn json.string(value: String) -> Json"),
        ("array", "fn json.array(items: Vec<Json>) -> Json"),
        ("object", "fn json.object(fields: Map<String, Json>) -> Json"),
    ]),
    ("time", &[
        ("now_ms", "fn time.now_ms() -> Int"),
        ("sleep_ms", "fn time.sleep_ms(ms: Int)"),
        ("format", "fn time.format(ms: Int) -> String"),
        ("now_string", "fn time.now_string() -> String"),
    ]),
    ("random", &[
        ("seed", "fn random.seed(seed: Int)"),
        ("next", "fn random.next() -> Int"),
        ("range", "fn random.range(low: Int, high: Int) -> Int"),
        ("float", "fn random.float() -> Float"),
        ("choice", "fn random.choice(items: Vec<T>) -> Option<T>"),
        ("shuffle", "fn random.shuffle(items: Vec<T>) -> Vec<T>"),
    ]),
    ("test", &[
        ("assert", "fn test.assert(condition: Bool, message: String = ...)"),
        ("assert_eq", "fn test.assert_eq(actual, expected)"),
    ]),
    ("sys", &[
        ("exit", "fn sys.exit(code: Int) -> !"),
        ("getenv", "fn sys.getenv(name: String) -> Option<String>"),
        ("platform", "fn sys.platform() -> String"),
        ("arch", "fn sys.arch() -> String"),
    ]),
    ("net", &[
        ("tcp_connect", "fn net.tcp_connect(host: String, port: Int) -> Result<TcpStream, String>"),
        ("tcp_listen", "fn net.tcp_listen(port: Int) -> Result<TcpListener, String>"),
        ("listener_port", "fn net.listener_port(listener: TcpListener) -> Int"),
        ("tcp_accept", "fn net.tcp_accept(listener: TcpListener) -> Result<TcpStream, String>"),
        ("tcp_read", "fn net.tcp_read(stream: TcpStream, max_bytes: Int) -> Result<String, String>"),
        ("tcp_write", "fn net.tcp_write(stream: TcpStream, data: String) -> Result<Int, String>"),
        ("tcp_close", "fn net.tcp_close(stream: TcpStream)"),
        ("listener_close", "fn net.listener_close(listener: TcpListener)"),
        ("tcp_set_timeout", "fn net.tcp_set_timeout(stream: TcpStream, ms: Int) -> Result<(), String>"),
        ("udp_bind", "fn net.udp_bind(port: Int) -> Result<UdpSocket, String>"),
        ("udp_port", "fn net.udp_port(socket: UdpSocket) -> Int"),
        ("udp_send", "fn net.udp_send(socket: UdpSocket, host: String, port: Int, data: String) -> Result<Int, String>"),
        ("udp_recv", "fn net.udp_recv(socket: UdpSocket, max_bytes: Int) -> Result<String, String>"),
        ("udp_close", "fn net.udp_close(socket: UdpSocket)"),
        ("resolve", "fn net.resolve(host: String) -> Result<String, String>"),
        ("http_get", "fn net.http_get(url: String) -> Result<String, String>"),
        ("http_post", "fn net.http_post(url: String, body: String, content_type: String) -> Result<String, String>"),
    ]),
    ("thread", &[
        ("spawn", "fn thread.spawn(f: fn() -> ()) -> Thread"),
        ("join", "fn thread.join(handle: Thread)"),
        ("sleep_ms", "fn thread.sleep_ms(ms: Int)"),
        ("yield", "fn thread.yield()"),
        ("channel", "fn thread.channel() -> Channel<T>"),
        ("send", "fn thread.send(channel: Channel<T>, value: T)"),
        ("recv", "fn thread.recv(channel: Channel<T>) -> T"),
        ("try_recv", "fn thread.try_recv(channel: Channel<T>) -> Option<T>"),
        ("channel_close", "fn thread.channel_close(channel: Channel<T>)"),
        ("mutex_new", "fn thread.mutex_new() -> Mutex"),
        ("lock", "fn thread.lock(mutex: Mutex)"),
        ("unlock", "fn thread.unlock(mutex: Mutex)"),
        ("mutex_lock", "fn thread.mutex_lock(mutex: Mutex)"),
        ("mutex_unlock", "fn thread.mutex_unlock(mutex: Mutex)"),
        ("atomic_new", "fn thread.atomic_new(initial: Int) -> Atomic"),
        ("atomic_load", "fn thread.atomic_load(atomic: Atomic) -> Int"),
        ("atomic_store", "fn thread.atomic_store(atomic: Atomic, value: Int)"),
        ("atomic_add", "fn thread.atomic_add(atomic: Atomic, delta: Int) -> Int"),
        ("atomic_cas", "fn thread.atomic_cas(atomic: Atomic, expected: Int, value: Int) -> Bool"),
    ]),
    ("async", &[
        ("spawn", "fn async.spawn(f: fn() -> T) -> Future<T>"),
        ("sleep_ms", "fn async.sleep_ms(ms: Int) -> Future<Unit>"),
        ("block_on", "fn async.block_on(future: Future<T>) -> T"),
        ("try_await", "fn async.try_await(future: Future<T>) -> Option<T>"),
        ("timeout", "fn async.timeout(future: Future<T>, ms: Int) -> Option<T>"),
        ("join_all", "fn async.join_all(futures: Vec<Future<T>>) -> Vec<T>"),
        ("select", "fn async.select(futures: Vec<Future<T>>) -> T"),
    ]),
];

fn std_module(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    STD_MODULES.iter().find(|(m, _)| *m == name).map(|(_, members)| *members)
}

fn keyword_doc(word: &str) -> Option<&'static str> {
    Some(match word {
        "fn" => "function declaration: `fn name(x: Int) -> Int:` then an indented body",
        "let" => "immutable binding: `let x = 1` (add `mut` to allow reassignment)",
        "mut" => "mutable: `let mut x = 1`, `&mut T`, `*mut T`",
        "const" => "compile-time constant: `const MAX: Int = 100`",
        "struct" => "struct declaration with indented `name: Type` fields",
        "enum" => "enum declaration with indented variants; match must be exhaustive",
        "trait" => "trait declaration: method signatures an impl must provide (static dispatch)",
        "impl" => "implement methods (or a trait) for a type",
        "match" => "exhaustive pattern matching",
        "if" => "conditional; also `value if cond else other` as an expression",
        "elif" => "else-if branch",
        "else" => "fallback branch",
        "while" => "loop while a condition holds",
        "for" => "`for item in items:` loop",
        "loop" => "loop forever until `break`",
        "in" => "iterates in a `for` loop",
        "return" => "return from the current function",
        "break" => "leave the current loop",
        "continue" => "skip to the next loop iteration",
        "import" => "`import std.math` or `import game.player` (game/player.bone)",
        "pub" => "public: visible from other modules",
        "as" => "import alias (`import std.math as m`) or cast (`x as Float`)",
        "unsafe" => "visible danger: raw pointers, asm!, ptr_of inside `unsafe:` blocks",
        "extern" => "foreign functions: `extern \"C\":` then signatures",
        "comptime" => "compile-time evaluation block",
        "macro" => "declarative expression macro, called as `name!(...)`",
        "true" | "false" => "Bool literal",
        "self" => "the receiver inside a method",
        "Self" => "the implementing type inside a trait/impl",
        "type" => "reserved keyword",
        "where" => "reserved keyword",
        "async" => "async fn: calling it starts a task and returns Future<T>",
        "await" => "await future: wait for a Future<T> inside an async fn, yields T",
        _ => return None,
    })
}

/// Method names offered after a `.` when the receiver type is unknown:
/// the union of the built-in method sets from src/stdlib.rs. The
/// checker still rejects a method that does not fit the receiver.
const COMMON_METHODS: &[&str] = &[
    // Vec / list
    "push", "pop", "first", "last", "get", "set", "insert", "remove", "contains",
    "index_of", "reverse", "sort", "clear", "slice", "concat", "join", "sum", "min",
    "max", "map", "filter", "find", "any", "all", "fold", "enumerate", "reserve",
    "capacity",
    // String
    "upper", "lower", "trim", "split", "replace", "repeat", "starts_with", "ends_with",
    // Map
    "has", "keys", "values", "get_or",
    // Option / Result
    "is_some", "is_none", "is_ok", "is_err", "unwrap", "unwrap_or",
    // Json
    "at", "kind", "is_null", "is_bool", "is_int", "is_float", "is_string", "is_array",
    "is_object", "as_int", "as_float", "as_bool", "as_string", "stringify",
    // shared
    "len", "is_empty",
];

// ---------------------------------------------------------------------------
// Server state and JSON-RPC dispatch.
// ---------------------------------------------------------------------------

struct Doc {
    text: String,
    version: Option<i64>,
}

/// Cached bone.toml resolution for one manifest directory.
/// `package::resolve` checksums dependency trees (and fetches git
/// dependencies), far too heavy to redo per keystroke/hover, so it
/// runs once and is reused until a manifest mtime changes. Only the
/// dependency roots are cached; dependency *sources* are re-read on
/// every analysis, so editing a dependency file is picked up at once.
struct PkgCacheEntry {
    /// (manifest path, mtime) for the root and each dependency
    /// manifest that existed at resolve time.
    stamps: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// (direct dependency names, all resolved dependency roots), or
    /// the resolution error to surface if an import needs it.
    result: Result<(Vec<String>, Vec<DepRoot>), Diagnostic>,
}

struct Server {
    docs: HashMap<String, Doc>,
    initialized: bool,
    shutdown: bool,
    /// doc uri -> uris we last published non-empty diagnostics for on
    /// its behalf (itself plus imported files), so stale ones can be
    /// cleared when the errors go away.
    diag_uris: HashMap<String, HashSet<String>>,
    /// manifest dir -> cached package resolution.
    pkg_cache: HashMap<PathBuf, PkgCacheEntry>,
}

/// Entry point for `bone lsp`. Speaks LSP on stdin/stdout; logs go to
/// stderr only. Returns 0 after shutdown+exit, 1 on exit without
/// shutdown or a broken stream.
pub fn run_lsp() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());
    let mut server = Server {
        docs: HashMap::new(),
        initialized: false,
        shutdown: false,
        diag_uris: HashMap::new(),
        pkg_cache: HashMap::new(),
    };
    loop {
        let msg = match read_message(&mut reader) {
            Ok(Some(Ok(msg))) => msg,
            Ok(Some(Err(parse_err))) => {
                let resp = error_response(Json::Null, -32700, &format!("parse error: {}", parse_err));
                if write_message(&mut writer, &resp).is_err() {
                    return 1;
                }
                continue;
            }
            Ok(None) => return if server.shutdown { 0 } else { 1 },
            Err(e) => {
                eprintln!("bone lsp: stream error: {}", e);
                return 1;
            }
        };
        // A panic while handling one message must not kill the server.
        let (outgoing, exit) = match catch_unwind(AssertUnwindSafe(|| server.handle(&msg))) {
            Ok(result) => result,
            Err(_) => {
                eprintln!("bone lsp: internal error handling message (recovered)");
                let mut out = Vec::new();
                if let Some(id) = msg.get("id") {
                    out.push(error_response(id.clone(), -32603, "internal error"));
                }
                (out, None)
            }
        };
        for m in &outgoing {
            if write_message(&mut writer, m).is_err() {
                return 1;
            }
        }
        if let Some(code) = exit {
            return code;
        }
    }
}

fn result_response(id: Json, result: Json) -> Json {
    Json::obj(vec![("jsonrpc", Json::s("2.0")), ("id", id), ("result", result)])
}

fn error_response(id: Json, code: i64, message: &str) -> Json {
    Json::obj(vec![
        ("jsonrpc", Json::s("2.0")),
        ("id", id),
        ("error", Json::obj(vec![("code", Json::n(code)), ("message", Json::s(message))])),
    ])
}

fn notification(method: &str, params: Json) -> Json {
    Json::obj(vec![
        ("jsonrpc", Json::s("2.0")),
        ("method", Json::s(method)),
        ("params", params),
    ])
}

impl Server {
    /// Handle one parsed message; returns (outgoing messages, exit code
    /// if the client sent `exit`).
    fn handle(&mut self, msg: &Json) -> (Vec<Json>, Option<i32>) {
        let mut out = Vec::new();
        if !matches!(msg, Json::Obj(_)) {
            // LSP has no batch requests; anything non-object is invalid.
            out.push(error_response(Json::Null, -32600, "invalid request: expected a JSON object"));
            return (out, None);
        }
        let id = msg.get("id").cloned();
        let method = match msg.get("method").and_then(|m| m.as_str()) {
            Some(m) => m.to_string(),
            None => {
                // A response from the client (we send no requests that
                // need answers) or garbage: only answer if it has an id
                // and no result/error, i.e. a malformed request.
                if let Some(id) = id {
                    if msg.get("result").is_none() && msg.get("error").is_none() {
                        out.push(error_response(id, -32600, "invalid request: missing method"));
                    }
                }
                return (out, None);
            }
        };
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        let is_request = id.is_some();

        if method == "exit" {
            return (out, Some(if self.shutdown { 0 } else { 1 }));
        }
        if !self.initialized && method != "initialize" {
            if is_request {
                out.push(error_response(id.unwrap(), -32002, "server not initialized"));
            }
            // Notifications before initialize are dropped.
            return (out, None);
        }
        if self.shutdown {
            if is_request {
                out.push(error_response(id.unwrap(), -32600, "server is shut down"));
            }
            return (out, None);
        }

        match method.as_str() {
            "initialize" => {
                if self.initialized {
                    if let Some(id) = id {
                        out.push(error_response(id, -32600, "already initialized"));
                    }
                } else {
                    self.initialized = true;
                    if let Some(id) = id {
                        out.push(result_response(id, initialize_result()));
                    }
                }
            }
            "initialized" => {}
            "shutdown" => {
                self.shutdown = true;
                if let Some(id) = id {
                    out.push(result_response(id, Json::Null));
                }
            }
            "textDocument/didOpen" => self.did_open(&params, &mut out),
            "textDocument/didChange" => self.did_change(&params, &mut out),
            "textDocument/didClose" => self.did_close(&params, &mut out),
            "textDocument/didSave" => {}
            "textDocument/hover" => self.request(&id, &mut out, |s| s.hover(&params)),
            "textDocument/completion" => self.request(&id, &mut out, |s| s.completion(&params)),
            "textDocument/definition" => self.request(&id, &mut out, |s| s.definition(&params)),
            "textDocument/documentSymbol" => {
                self.request(&id, &mut out, |s| s.document_symbols(&params))
            }
            _ => {
                if let Some(id) = id {
                    out.push(error_response(id, -32601, &format!("method not found: {}", method)));
                }
                // Unknown notifications (incl. $/cancelRequest,
                // workspace/didChangeConfiguration) are ignored.
            }
        }
        (out, None)
    }

    fn request<F>(&mut self, id: &Option<Json>, out: &mut Vec<Json>, f: F)
    where
        F: FnOnce(&mut Server) -> Result<Json, (i64, String)>,
    {
        if let Some(id) = id {
            match f(self) {
                Ok(result) => out.push(result_response(id.clone(), result)),
                Err((code, message)) => out.push(error_response(id.clone(), code, &message)),
            }
        }
    }

    fn did_open(&mut self, params: &Json, out: &mut Vec<Json>) {
        let td = match params.get("textDocument") {
            Some(td) => td,
            None => return,
        };
        let (uri, text) = match (td.get("uri").and_then(|u| u.as_str()), td.get("text").and_then(|t| t.as_str())) {
            (Some(u), Some(t)) => (u.to_string(), t.to_string()),
            _ => return,
        };
        let version = td.get("version").and_then(|v| v.as_i64());
        self.docs.insert(uri.clone(), Doc { text, version });
        self.publish_diagnostics(&uri, out);
    }

    fn did_change(&mut self, params: &Json, out: &mut Vec<Json>) {
        let td = match params.get("textDocument") {
            Some(td) => td,
            None => return,
        };
        let uri = match td.get("uri").and_then(|u| u.as_str()) {
            Some(u) => u.to_string(),
            None => return,
        };
        let changes = match params.get("contentChanges").and_then(|c| c.as_arr()) {
            Some(c) if !c.is_empty() => c.to_vec(),
            _ => return,
        };
        let version = td.get("version").and_then(|v| v.as_i64());
        let doc = match self.docs.get_mut(&uri) {
            Some(d) => d,
            None => {
                // Change for a document we never saw opened: adopt the
                // last full text if present, else ignore.
                if let Some(text) = changes.last().and_then(|c| c.get("text")).and_then(|t| t.as_str()) {
                    self.docs.insert(uri.clone(), Doc { text: text.to_string(), version });
                    self.publish_diagnostics(&uri, out);
                }
                return;
            }
        };
        // We advertise full sync, but apply ranged edits correctly too
        // so a client that sends them anyway stays in sync.
        for change in &changes {
            let new_text = match change.get("text").and_then(|t| t.as_str()) {
                Some(t) => t,
                None => continue,
            };
            match change.get("range") {
                Some(range) => {
                    if let Some(spliced) = apply_range_edit(&doc.text, range, new_text) {
                        doc.text = spliced;
                    }
                }
                None => doc.text = new_text.to_string(),
            }
        }
        if version.is_some() {
            doc.version = version;
        }
        self.publish_diagnostics(&uri, out);
    }

    fn did_close(&mut self, params: &Json, out: &mut Vec<Json>) {
        let uri = match params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(|u| u.as_str())
        {
            Some(u) => u.to_string(),
            None => return,
        };
        self.docs.remove(&uri);
        // Clear diagnostics we published for this document and for any
        // imported files on its behalf.
        let mut uris = self.diag_uris.remove(&uri).unwrap_or_default();
        uris.insert(uri);
        for u in uris {
            out.push(notification(
                "textDocument/publishDiagnostics",
                Json::obj(vec![("uri", Json::s(&u)), ("diagnostics", Json::Arr(vec![]))]),
            ));
        }
    }

    fn publish_diagnostics(&mut self, uri: &str, out: &mut Vec<Json>) {
        let analysis = self.analyze(uri, true);
        let mut by_uri: HashMap<String, Vec<Json>> = HashMap::new();
        by_uri.entry(uri.to_string()).or_default();
        for (diag_uri, diag) in analysis.diagnostics {
            by_uri.entry(diag_uri).or_default().push(diag);
        }
        let previous = self.diag_uris.get(uri).cloned().unwrap_or_default();
        let mut now_nonempty: HashSet<String> = HashSet::new();
        for (diag_uri, diags) in &by_uri {
            if !diags.is_empty() {
                now_nonempty.insert(diag_uri.clone());
            }
            out.push(notification(
                "textDocument/publishDiagnostics",
                Json::obj(vec![
                    ("uri", Json::s(diag_uri)),
                    ("diagnostics", Json::Arr(diags.clone())),
                ]),
            ));
        }
        // Clear files that had errors last time but not now.
        for stale in previous.difference(&now_nonempty) {
            if !by_uri.contains_key(stale) {
                out.push(notification(
                    "textDocument/publishDiagnostics",
                    Json::obj(vec![
                        ("uri", Json::s(stale)),
                        ("diagnostics", Json::Arr(vec![])),
                    ]),
                ));
            }
        }
        self.diag_uris.insert(uri.to_string(), now_nonempty);
    }
}

fn initialize_result() -> Json {
    Json::obj(vec![
        (
            "capabilities",
            Json::obj(vec![
                (
                    "textDocumentSync",
                    Json::obj(vec![
                        ("openClose", Json::Bool(true)),
                        // 1 = Full sync.
                        ("change", Json::n(1)),
                    ]),
                ),
                ("hoverProvider", Json::Bool(true)),
                (
                    "completionProvider",
                    Json::obj(vec![
                        ("triggerCharacters", Json::Arr(vec![Json::s(".")])),
                        ("resolveProvider", Json::Bool(false)),
                    ]),
                ),
                ("definitionProvider", Json::Bool(true)),
                ("documentSymbolProvider", Json::Bool(true)),
            ]),
        ),
        (
            "serverInfo",
            Json::obj(vec![
                ("name", Json::s("bone-lsp")),
                ("version", Json::s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
    ])
}

// ---------------------------------------------------------------------------
// Positions and URIs. LSP positions are (0-based line, UTF-16 code units);
// Bone spans are (1-based line, 1-based character column). Convert both
// ways against the actual line text so non-ASCII code stays correct.
// ---------------------------------------------------------------------------

fn line_text(text: &str, line0: usize) -> &str {
    text.lines().nth(line0).unwrap_or("")
}

/// UTF-16 column -> character index within the line (clamped).
fn utf16_to_char_idx(line: &str, utf16_col: usize) -> usize {
    let mut units = 0usize;
    for (i, c) in line.chars().enumerate() {
        if units >= utf16_col {
            return i;
        }
        units += c.len_utf16();
    }
    line.chars().count()
}

/// Character index within the line -> UTF-16 column.
fn char_idx_to_utf16(line: &str, char_idx: usize) -> usize {
    line.chars().take(char_idx).map(|c| c.len_utf16()).sum()
}

fn position_json(line0: usize, utf16_col: usize) -> Json {
    Json::obj(vec![
        ("line", Json::n(line0 as i64)),
        ("character", Json::n(utf16_col as i64)),
    ])
}

fn range_json(start: (usize, usize), end: (usize, usize)) -> Json {
    Json::obj(vec![
        ("start", position_json(start.0, start.1)),
        ("end", position_json(end.0, end.1)),
    ])
}

/// LSP range for a Bone span in `text`, covering the identifier at the
/// span (or one character when there is none).
fn span_range(text: &str, span: &Span) -> Json {
    let line0 = span.line.saturating_sub(1) as usize;
    let line = line_text(text, line0);
    let start_char = (span.col.saturating_sub(1) as usize).min(line.chars().count());
    let mut end_char = start_char;
    for c in line.chars().skip(start_char) {
        if c.is_alphanumeric() || c == '_' {
            end_char += 1;
        } else {
            break;
        }
    }
    if end_char == start_char {
        end_char = (start_char + 1).min(line.chars().count().max(start_char));
        if end_char == start_char {
            end_char = start_char + 1;
        }
    }
    range_json(
        (line0, char_idx_to_utf16(line, start_char)),
        (line0, char_idx_to_utf16(line, end_char)),
    )
}

/// Byte offset of an LSP position in `text` (clamped to the document).
fn position_to_byte(text: &str, line0: usize, utf16_col: usize) -> usize {
    let mut offset = 0usize;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i == line0 {
            let content = line.trim_end_matches(['\n', '\r']);
            let char_idx = utf16_to_char_idx(content, utf16_col);
            let byte_idx = content
                .char_indices()
                .nth(char_idx)
                .map(|(b, _)| b)
                .unwrap_or(content.len());
            return offset + byte_idx;
        }
        offset += line.len();
    }
    text.len()
}

fn apply_range_edit(text: &str, range: &Json, new_text: &str) -> Option<String> {
    let start = range.get("start")?;
    let end = range.get("end")?;
    let s = position_to_byte(
        text,
        start.get("line")?.as_i64()?.max(0) as usize,
        start.get("character")?.as_i64()?.max(0) as usize,
    );
    let e = position_to_byte(
        text,
        end.get("line")?.as_i64()?.max(0) as usize,
        end.get("character")?.as_i64()?.max(0) as usize,
    );
    if s > e || e > text.len() {
        return None;
    }
    let mut out = String::with_capacity(text.len() - (e - s) + new_text.len());
    out.push_str(&text[..s]);
    out.push_str(new_text);
    out.push_str(&text[e..]);
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file://` URI -> filesystem path. None for untitled:/other schemes.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = if let Some(after_host) = rest.strip_prefix("localhost") {
        after_host
    } else if rest.starts_with('/') {
        rest
    } else {
        // file://host/path — only local files are supported.
        return None;
    };
    let decoded = percent_decode(path_part);
    // Windows drive: /C:/... -> C:/...
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(PathBuf::from(&decoded[1..]));
    }
    Some(PathBuf::from(decoded))
}

fn path_to_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !raw.starts_with('/') {
        out.push('/');
    }
    for c in raw.chars() {
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' | '/' | ':' => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
        }
    }
    out
}

/// Canonical form for comparing paths (symlinks, `.`/`..`); falls back
/// to the path itself when it does not exist on disk yet.
fn canon(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

// ---------------------------------------------------------------------------
// Analysis: parse the buffer, pull in local imports the way loader.rs
// does, run the real checker, and index declarations.
// ---------------------------------------------------------------------------

struct FileInfo {
    uri: String,
    text: Rc<String>,
}

struct Analysis {
    /// Parsed program (buffer + imports). None only when the buffer
    /// itself does not parse.
    program: Option<Program>,
    /// span.file -> file info, for range conversion and URIs.
    files: HashMap<String, FileInfo>,
    /// (uri, diagnostic JSON) pairs to publish.
    diagnostics: Vec<(String, Json)>,
    /// Checker-inferred type display per expression id (empty when the
    /// checker did not run cleanly).
    expr_types: HashMap<u32, String>,
}

struct LoadCtx<'a> {
    docs: &'a HashMap<String, Doc>,
    decls: Vec<Decl>,
    files: HashMap<String, FileInfo>,
    visited: HashSet<PathBuf>,
    stack: Vec<PathBuf>,
    /// Resolved bone.toml dependencies by package name (empty when
    /// the document is not in a package or resolution failed).
    deps: HashMap<String, DepRoot>,
    /// The root package's direct dependency names: only these may be
    /// imported by the edited file (loader.rs rule).
    root_deps: Vec<String>,
    /// Why package resolution failed, if it did. Surfaced only when
    /// an import cannot be resolved locally either, so a broken
    /// manifest does not spam diagnostics into unrelated files.
    pkg_error: Option<Diagnostic>,
}

impl<'a> LoadCtx<'a> {
    /// Text for a path: an open editor buffer wins over disk.
    fn text_for(&self, path: &Path) -> Option<(String, String)> {
        let target = canon(path);
        for (uri, doc) in self.docs {
            if let Some(p) = uri_to_path(uri) {
                if canon(&p) == target {
                    return Some((uri.clone(), doc.text.clone()));
                }
            }
        }
        std::fs::read_to_string(path).ok().map(|t| (path_to_uri(path), t))
    }

    fn allowed_deps(&self, pkg: Option<&str>) -> Vec<String> {
        match pkg {
            None => self.root_deps.clone(),
            Some(name) => self
                .deps
                .get(name)
                .map(|d| d.dependencies.clone())
                .unwrap_or_default(),
        }
    }

    /// Load one file (buffer text supplied for the main document) and,
    /// recursively, its imports. `root` is the directory local imports
    /// resolve against (the main file's directory, or a dependency's
    /// root inside that dependency); `pkg` is the owning dependency
    /// name, if any. Mirrors loader.rs. Returns the first error hit.
    #[allow(clippy::too_many_arguments)]
    fn load_file(
        &mut self,
        path: &Path,
        display: &str,
        uri: &str,
        text: &str,
        module: &str,
        root: Option<&Path>,
        pkg: Option<&str>,
    ) -> Result<(), Diagnostic> {
        let key = canon(path);
        if self.stack.contains(&key) {
            return Err(Diagnostic::new(
                Span::new(display, 1, 1),
                "E4002",
                format!("circular import involving {}", display),
            )
            .hint("break the cycle: move shared code into a third module"));
        }
        if self.visited.contains(&key) {
            return Ok(());
        }
        if self.stack.len() >= 128 {
            return Err(Diagnostic::new(
                Span::new(display, 1, 1),
                "E4004",
                "import chain is nested too deeply (limit 128 modules)",
            )
            .hint("flatten the module structure"));
        }
        self.visited.insert(key.clone());
        self.stack.push(key);
        let result = self.load_file_inner(path, display, uri, text, module, root, pkg);
        self.stack.pop();
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn load_file_inner(
        &mut self,
        path: &Path,
        display: &str,
        uri: &str,
        text: &str,
        module: &str,
        root: Option<&Path>,
        pkg: Option<&str>,
    ) -> Result<(), Diagnostic> {
        self.files.insert(
            display.to_string(),
            FileInfo { uri: uri.to_string(), text: Rc::new(text.to_string()) },
        );
        let program = parse(text, display)?;
        // Resolve imports first so imported decls come first (loader.rs).
        let mut resolved_imports: Vec<(Vec<String>, String)> = Vec::new();
        for decl in &program.decls {
            if let DeclKind::Import { path: ipath, .. } = &decl.kind {
                if ipath.first().map(|s| s.as_str()) == Some("std") {
                    continue;
                }
                let target = self.resolve_import(decl, ipath, path, root, pkg)?;
                resolved_imports.push((ipath.clone(), target));
            }
        }
        for mut decl in program.decls {
            decl.module = module.to_string();
            if let DeclKind::Import { path: ipath, resolved, .. } = &mut decl.kind {
                if let Some((_, target)) = resolved_imports.iter().find(|(p, _)| p == ipath) {
                    *resolved = Some(target.clone());
                }
            }
            if let DeclKind::Fn(f) = &mut decl.kind {
                f.module = module.to_string();
            }
            if let DeclKind::Impl { methods, .. } = &mut decl.kind {
                for m in methods {
                    m.module = module.to_string();
                }
            }
            self.decls.push(decl);
        }
        Ok(())
    }

    /// Load a candidate file if it exists (disk or open buffer).
    /// Returns Ok(Some(module)) when loaded, Ok(None) to keep trying
    /// further candidates.
    #[allow(clippy::too_many_arguments)]
    fn try_load_candidate(
        &mut self,
        cand: &Path,
        modname: &str,
        root: Option<&Path>,
        pkg: Option<&str>,
    ) -> Result<Option<String>, Diagnostic> {
        if !cand.exists() && self.text_for(cand).is_none() {
            return Ok(None);
        }
        let (cand_uri, cand_text) = match self.text_for(cand) {
            Some(pair) => pair,
            None => return Ok(None),
        };
        let display = cand.display().to_string();
        self.load_file(cand, &display, &cand_uri, &cand_text, modname, root, pkg)?;
        Ok(Some(modname.to_string()))
    }

    /// Mirror loader.rs import resolution, including bone.toml
    /// dependencies: `import depname` loads the dependency's library
    /// entry as module `depname`, `import depname.helper` loads
    /// `helper.bone` under the dependency root (or its `src/`) as
    /// `depname.helper`, and only direct dependencies may be
    /// imported. Locally, `import a.b` -> root/a/b.bone, else
    /// root/a.bone (item import), else <importer dir>/a/b.bone.
    /// Returns the module name.
    fn resolve_import(
        &mut self,
        decl: &Decl,
        ipath: &[String],
        importer: &Path,
        root: Option<&Path>,
        pkg: Option<&str>,
    ) -> Result<String, Diagnostic> {
        let first = ipath[0].as_str();
        // Dependency import (a dep import of the package we are
        // already inside is a local module reference, as in loader.rs).
        if self.deps.contains_key(first) && pkg != Some(first) {
            if !self.allowed_deps(pkg).iter().any(|d| d == first) {
                return Err(Diagnostic::new(
                    decl.span.clone(),
                    "E4005",
                    format!(
                        "`{}` is not a direct dependency of {}",
                        first,
                        pkg.map(|p| format!("package `{}`", p))
                            .unwrap_or_else(|| "this package".to_string())
                    ),
                )
                .hint(format!(
                    "add it to [dependencies] in bone.toml (bone add {} --path <dir> or --git <url>)",
                    first
                )));
            }
            let dep = self.deps[first].clone();
            if ipath.len() == 1 {
                let display = dep.entry.display().to_string();
                let (entry_uri, entry_text) = self.text_for(&dep.entry).ok_or_else(|| {
                    Diagnostic::new(
                        decl.span.clone(),
                        "E4003",
                        format!("cannot find module {} in dependency `{}`", ipath.join("."), first),
                    )
                })?;
                self.load_file(
                    &dep.entry,
                    &display,
                    &entry_uri,
                    &entry_text,
                    &dep.name,
                    Some(&dep.root),
                    Some(&dep.name),
                )?;
                return Ok(dep.name.clone());
            }
            let rest = &ipath[1..];
            for take in [rest.len(), rest.len() - 1] {
                if take == 0 {
                    continue;
                }
                let rel: PathBuf = rest[..take].iter().collect();
                for base in [dep.root.clone(), dep.root.join("src")] {
                    let cand = base.join(&rel).with_extension("bone");
                    let modname = format!("{}.{}", dep.name, rest[..take].join("."));
                    if let Some(m) =
                        self.try_load_candidate(&cand, &modname, Some(&dep.root), Some(&dep.name))?
                    {
                        return Ok(m);
                    }
                }
            }
            return Err(Diagnostic::new(
                decl.span.clone(),
                "E4003",
                format!("cannot find module {} in dependency `{}`", ipath.join("."), first),
            )
            .hint(format!(
                "expected {}.bone or src/{}.bone inside the `{}` package",
                rest.join("/"),
                rest.join("/"),
                first
            )));
        }
        // Local import. Inside a dependency, `import helper` and
        // `import depname.helper` both mean a module of that package,
        // namespaced depname.helper (loader.rs).
        let root = match root {
            Some(r) => r.to_path_buf(),
            None => {
                return Err(Diagnostic::new(
                    decl.span.clone(),
                    "E4003",
                    format!("cannot find module {}", ipath.join(".")),
                )
                .hint("save the file first so imports can resolve next to it"));
            }
        };
        let local_path: &[String] = if pkg == Some(first) && ipath.len() > 1 {
            &ipath[1..]
        } else {
            ipath
        };
        let rel: PathBuf = local_path.iter().collect();
        let mut candidates: Vec<(PathBuf, Vec<String>)> =
            vec![(root.join(&rel).with_extension("bone"), local_path.to_vec())];
        if pkg.is_some() {
            candidates.push((root.join("src").join(&rel).with_extension("bone"), local_path.to_vec()));
        }
        if local_path.len() > 1 {
            let rel2: PathBuf = local_path[..local_path.len() - 1].iter().collect();
            let used = local_path[..local_path.len() - 1].to_vec();
            candidates.push((root.join(&rel2).with_extension("bone"), used.clone()));
            if pkg.is_some() {
                candidates.push((root.join("src").join(&rel2).with_extension("bone"), used));
            }
        }
        if let Some(dir) = importer.parent() {
            candidates.push((dir.join(&rel).with_extension("bone"), local_path.to_vec()));
        }
        for (cand, used) in candidates {
            let modname = match pkg {
                Some(name) => self.dep_module_name(name, &cand, &used),
                None => used.join("."),
            };
            if let Some(m) = self.try_load_candidate(&cand, &modname, Some(&root), pkg)? {
                return Ok(m);
            }
        }
        // Nothing local matched: if package resolution itself failed,
        // that is the more useful error (the import may well be a
        // dependency the broken manifest could not resolve).
        if let Some(err) = &self.pkg_error {
            return Err(err.clone());
        }
        Err(Diagnostic::new(
            decl.span.clone(),
            "E4003",
            format!("cannot find module {}", ipath.join(".")),
        )
        .hint(format!("expected a file like {}.bone next to your main file", ipath.join("/"))))
    }

    /// Module name for a file inside dependency `pkg`, mirroring
    /// loader.rs: path under the package root (or `src/`), prefixed
    /// with the package name; the entry file itself is just `pkg`.
    fn dep_module_name(&self, pkg: &str, file: &Path, import_path: &[String]) -> String {
        if let Some(dep) = self.deps.get(pkg) {
            if let Ok(canon_file) = file.canonicalize() {
                if canon_file == dep.entry.canonicalize().unwrap_or_else(|_| dep.entry.clone()) {
                    return pkg.to_string();
                }
                for base in [dep.root.join("src"), dep.root.clone()] {
                    let base = base.canonicalize().unwrap_or(base);
                    if let Ok(rel) = canon_file.strip_prefix(&base) {
                        let mut parts: Vec<String> = rel
                            .with_extension("")
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().to_string())
                            .collect();
                        if !parts.is_empty() {
                            parts.insert(0, pkg.to_string());
                            return parts.join(".");
                        }
                    }
                }
            }
        }
        format!("{}.{}", pkg, import_path.join("."))
    }
}

impl Server {
    /// Package dependencies for a document: find bone.toml upward
    /// from the document's directory and resolve it (cached; see
    /// PkgCacheEntry). Read-only: `package::resolve`, never
    /// `resolve_and_lock`, so the editor never writes bone.lock.
    /// Returns (direct dependency names, deps by name, resolve error).
    fn package_deps(
        &mut self,
        doc_path: Option<&Path>,
    ) -> (Vec<String>, HashMap<String, DepRoot>, Option<Diagnostic>) {
        let empty = (Vec::new(), HashMap::new(), None);
        let parent = match doc_path.and_then(|p| p.parent()) {
            Some(d) => d.to_path_buf(),
            None => return empty,
        };
        let manifest_dir = match package::find_manifest_dir(&parent) {
            Some(d) => d,
            None => return empty,
        };
        let stamp_of = |path: &Path| {
            std::fs::metadata(path).and_then(|m| m.modified()).ok()
        };
        if let Some(entry) = self.pkg_cache.get(&manifest_dir) {
            let fresh = entry
                .stamps
                .iter()
                .all(|(path, stamp)| stamp_of(path) == *stamp);
            if fresh {
                return match &entry.result {
                    Ok((root_deps, deps)) => (
                        root_deps.clone(),
                        deps.iter().map(|d| (d.name.clone(), d.clone())).collect(),
                        None,
                    ),
                    Err(d) => (Vec::new(), HashMap::new(), Some(d.clone())),
                };
            }
        }
        // Resolution reads manifests and checksums dependency trees
        // (and may fetch git dependencies, exactly as `bone check`
        // would); keep a panic there from killing the server.
        let resolved = catch_unwind(AssertUnwindSafe(|| package::resolve(&manifest_dir)));
        let result = match resolved {
            Ok(Ok(res)) => Ok((res.root_dependencies(), res.dep_roots())),
            Ok(Err(d)) => Err(d),
            Err(_) => Err(Diagnostic::new(
                Span::new(&manifest_dir.join(package::MANIFEST).display().to_string(), 1, 1),
                "E9999",
                "internal error while resolving package dependencies",
            )),
        };
        let mut stamps = vec![(
            manifest_dir.join(package::MANIFEST),
            stamp_of(&manifest_dir.join(package::MANIFEST)),
        )];
        if let Ok((_, deps)) = &result {
            for dep in deps {
                let manifest = dep.root.join(package::MANIFEST);
                if manifest.is_file() {
                    stamps.push((manifest.clone(), stamp_of(&manifest)));
                }
            }
        }
        let out = match &result {
            Ok((root_deps, deps)) => (
                root_deps.clone(),
                deps.iter().map(|d| (d.name.clone(), d.clone())).collect(),
                None,
            ),
            Err(d) => (Vec::new(), HashMap::new(), Some(d.clone())),
        };
        self.pkg_cache.insert(manifest_dir, PkgCacheEntry { stamps, result });
        out
    }

    /// Analyse one open document. `collect_multiple` (diagnostics
    /// publishing only) re-runs the first-error-only checker on
    /// blanked clones to report several independent errors at once;
    /// hover/completion/definition use a single check so they stay
    /// fast on large broken files.
    fn analyze(&mut self, uri: &str, collect_multiple: bool) -> Analysis {
        let text = self.docs.get(uri).map(|d| d.text.clone()).unwrap_or_default();
        let path = uri_to_path(uri);
        let display = path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| uri.to_string());
        let root = path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let main_path = path.clone().unwrap_or_else(|| PathBuf::from(&display));
        let (root_deps, deps, pkg_error) = self.package_deps(path.as_deref());

        let mut ctx = LoadCtx {
            docs: &self.docs,
            decls: Vec::new(),
            files: HashMap::new(),
            visited: HashSet::new(),
            stack: Vec::new(),
            deps,
            root_deps,
            pkg_error,
        };
        // Parse/check under catch_unwind: adversarial input must become
        // a diagnostic, never a dead server.
        let load_result = catch_unwind(AssertUnwindSafe(|| {
            ctx.load_file(&main_path, &display, uri, &text, "", root.as_deref(), None)
        }));
        let (load_error, import_failed) = match load_result {
            Ok(Ok(())) => (None, false),
            Ok(Err(d)) => {
                // A parse error in the buffer itself leaves no decls;
                // import errors leave a partial program for hover etc.
                let buffer_parsed = !ctx.decls.is_empty()
                    || parse(&text, &display).is_ok();
                (Some(d), buffer_parsed)
            }
            Err(_) => (
                Some(Diagnostic::new(
                    Span::new(&display, 1, 1),
                    "E9999",
                    "internal error while analysing this file",
                )),
                false,
            ),
        };

        let buffer_parsed = load_error.is_none() || import_failed;
        if import_failed && !ctx.decls.iter().any(|d| d.span.file == display) {
            // The loader resolves imports before pushing the buffer's own
            // decls, so a failed import leaves them out. Add them back
            // (checker is skipped) so hover/completion still see them.
            if let Ok(buffer_program) = parse(&text, &display) {
                ctx.decls.extend(buffer_program.decls);
            }
        }
        let program = if buffer_parsed {
            Some(Program { decls: ctx.decls })
        } else {
            None
        };

        let mut diagnostics: Vec<(String, Json)> = Vec::new();
        let mut expr_types: HashMap<u32, String> = HashMap::new();
        if let Some(d) = &load_error {
            diagnostics.push(diag_json(&ctx.files, uri, &text, d, 1));
        } else if let Some(program) = &program {
            let (errors, checked, internal) =
                check_collecting(program, collect_multiple);
            for d in &errors {
                diagnostics.push(diag_json(&ctx.files, uri, &text, d, 1));
            }
            if internal {
                diagnostics.push(diag_json(
                    &ctx.files,
                    uri,
                    &text,
                    &Diagnostic::new(
                        Span::new(&display, 1, 1),
                        "E9999",
                        "internal error while type-checking this file",
                    ),
                    1,
                ));
            }
            if let Some(checked) = checked {
                // Warnings only from a clean first check: after
                // blanking, unreachable-code warnings would point at
                // code after our panic placeholders, not real issues.
                if errors.is_empty() {
                    for w in &checked.warnings {
                        if let Some(pair) = warning_json(&ctx.files, uri, &text, w) {
                            diagnostics.push(pair);
                        }
                    }
                }
                expr_types = checked
                    .ann
                    .types
                    .iter()
                    .map(|(id, ty)| (*id, ty.display()))
                    .collect();
            }
        }

        Analysis {
            program,
            files: ctx.files,
            diagnostics,
            expr_types,
        }
    }
}

/// Marker string inside blanking placeholders, so a repeated error
/// at an already-blanked site is recognised as "no progress".
const BLANK_MARKER: &str = "bone-lsp-blanked";

fn blank_panic_expr(span: &Span) -> Expr {
    Expr::new(
        ExprKind::Call {
            callee: Box::new(Expr::new(ExprKind::Ident("panic".to_string()), span.clone())),
            args: vec![Arg {
                name: None,
                value: Expr::new(
                    ExprKind::StrLit(vec![StrPart::Text(BLANK_MARKER.to_string())]),
                    span.clone(),
                ),
            }],
        },
        span.clone(),
    )
}

fn is_blank_placeholder(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            matches!(&callee.kind, ExprKind::Ident(n) if n == "panic")
                && args.len() == 1
                && matches!(&args[0].value.kind,
                    ExprKind::StrLit(parts) if parts.len() == 1
                        && matches!(&parts[0], StrPart::Text(t) if t == BLANK_MARKER))
        }
        _ => false,
    }
}

/// Placeholder value for a blanked `let`: a typed default when the
/// annotation has an obvious one, so later uses of the binding keep
/// checking against the annotated type instead of cascading from
/// the placeholder's `!` type. Falls back to `panic(...)`.
fn blank_value_for(ty: Option<&Type>, span: &Span) -> Expr {
    let kind = match ty {
        Some(Type::Int) | Some(Type::Byte) => ExprKind::IntLit(0),
        Some(Type::Exact(name)) if name.starts_with('F') => ExprKind::FloatLit(0.0),
        Some(Type::Exact(_)) => ExprKind::IntLit(0),
        Some(Type::Float) => ExprKind::FloatLit(0.0),
        Some(Type::Bool) => ExprKind::BoolLit(true),
        Some(Type::Char) => ExprKind::CharLit('a'),
        Some(Type::StringT) => ExprKind::StrLit(vec![StrPart::Text(String::new())]),
        Some(Type::VecT(_)) | Some(Type::Slice(_)) => ExprKind::VecLit(Vec::new()),
        Some(Type::Array(elem, n)) => ExprKind::VecLit(
            (0..*n).map(|_| blank_value_for(Some(elem), span)).collect(),
        ),
        Some(Type::MapT(_, _)) => ExprKind::MapLit(Vec::new()),
        Some(Type::OptionT(_)) => ExprKind::Ident("None".to_string()),
        Some(Type::Tuple(elems)) => ExprKind::TupleLit(
            elems.iter().map(|t| blank_value_for(Some(t), span)).collect(),
        ),
        Some(Type::Unit) => ExprKind::TupleLit(Vec::new()),
        _ => return blank_panic_expr(span),
    };
    Expr::new(kind, span.clone())
}

/// Blank the top-level statement of the function/method containing
/// `err` (replaced by `panic(BLANK_MARKER)`, preserving any `let`
/// pattern so later uses still resolve; `panic` has type `!`, which
/// unifies with the binding's expected type). Returns false when
/// the error is not inside a function body statement (signature,
/// const, struct, collect-phase errors) or the site was already
/// blanked — in both cases re-checking cannot move past it.
fn blank_error_site(program: &mut Program, err: &Diagnostic) -> bool {
    // Containing top-level declaration: last decl in the same file
    // starting at or before the error line.
    let mut containing: Option<usize> = None;
    for (i, decl) in program.decls.iter().enumerate() {
        if decl.span.file == err.span.file && decl.span.line <= err.span.line {
            let better = match containing {
                None => true,
                Some(j) => decl.span.line >= program.decls[j].span.line,
            };
            if better {
                containing = Some(i);
            }
        }
    }
    let decl = match containing {
        Some(i) => &mut program.decls[i],
        None => return false,
    };
    let body: &mut Vec<Stmt> = match &mut decl.kind {
        DeclKind::Fn(f) => match &mut f.body {
            Some(b) => b,
            None => return false,
        },
        DeclKind::Impl { methods, .. } => {
            // Last method starting at or before the error line.
            let mut chosen: Option<usize> = None;
            for (i, m) in methods.iter().enumerate() {
                if m.span.line <= err.span.line {
                    let better = match chosen {
                        None => true,
                        Some(j) => m.span.line >= methods[j].span.line,
                    };
                    if better {
                        chosen = Some(i);
                    }
                }
            }
            match chosen.and_then(|i| methods[i].body.as_mut()) {
                Some(b) => b,
                None => return false,
            }
        }
        _ => return false,
    };
    // Last top-level statement starting at or before the error.
    let mut stmt_idx: Option<usize> = None;
    for (i, stmt) in body.iter().enumerate() {
        if stmt.span.line <= err.span.line {
            stmt_idx = Some(i);
        }
    }
    let idx = match stmt_idx {
        Some(i) => i,
        None => {
            // Error is in the signature/params, before any statement:
            // blanking the body cannot fix it.
            return false;
        }
    };
    let stmt = &mut body[idx];
    let span = stmt.span.clone();
    let replacement = match std::mem::replace(
        &mut stmt.kind,
        StmtKind::Expr(blank_panic_expr(&span)),
    ) {
        StmtKind::Let { pattern, ty, value, mutable } => {
            if is_blank_placeholder(&value) {
                // Already blanked; restore and report no progress.
                stmt.kind = StmtKind::Let { pattern, ty, value, mutable };
                return false;
            }
            let value = blank_value_for(ty.as_ref(), &span);
            StmtKind::Let { pattern, ty, value, mutable }
        }
        StmtKind::LetElse { pattern, value, .. } => {
            if is_blank_placeholder(&value) {
                return false;
            }
            StmtKind::Let {
                pattern,
                ty: None,
                value: blank_panic_expr(&span),
                mutable: false,
            }
        }
        StmtKind::Expr(expr) if is_blank_placeholder(&expr) => {
            stmt.kind = StmtKind::Expr(expr);
            return false;
        }
        _ => StmtKind::Expr(blank_panic_expr(&span)),
    };
    stmt.kind = replacement;
    true
}

/// Run the checker, optionally collecting several independent
/// errors by blanking each error site in a clone and re-checking
/// (see module docs). Returns (errors, checked-if-eventually-clean,
/// checker-panicked). The checked result comes from the final
/// (possibly blanked) program, so expression types for unblanked
/// code are available even when other statements have errors.
pub(crate) fn check_collecting(
    program: &Program,
    collect_multiple: bool,
) -> (Vec<Diagnostic>, Option<checker::Checked>, bool) {
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut work: Option<Program> = None;
    // Bounded total checks: real diagnostics plus blanked-past
    // placeholder cascades.
    let mut checks_left = MAX_DIAGNOSTICS + 10;
    loop {
        if checks_left == 0 {
            return (errors, None, false);
        }
        checks_left -= 1;
        let target: &Program = match &work {
            Some(w) => w,
            None => program,
        };
        let result = catch_unwind(AssertUnwindSafe(|| checker::check(target)));
        match result {
            Ok(Ok(checked)) => return (errors, Some(checked), false),
            Ok(Err(d)) => {
                let duplicate = errors.iter().any(|e: &Diagnostic| {
                    e.span == d.span && e.code == d.code && e.message == d.message
                });
                if duplicate {
                    return (errors, None, false);
                }
                // Placeholder cascade: a blanked unannotated `let`
                // has type `!`, so later uses error with messages
                // naming `!` as a type. Suppress those (they are
                // artifacts of blanking, not user errors) and blank
                // past them to reach further real errors.
                let cascade = collect_multiple
                    && !errors.is_empty()
                    && (d.message.contains("found !")
                        || d.message.contains("expected !"));
                if !cascade {
                    errors.push(d.clone());
                    if !collect_multiple || errors.len() >= MAX_DIAGNOSTICS {
                        return (errors, None, false);
                    }
                }
                let mut next = work.take().unwrap_or_else(|| program.clone());
                if !blank_error_site(&mut next, &d) {
                    return (errors, None, false);
                }
                work = Some(next);
            }
            Err(_) => return (errors, None, true),
        }
    }
}

fn diag_json(
    files: &HashMap<String, FileInfo>,
    fallback_uri: &str,
    fallback_text: &str,
    d: &Diagnostic,
    severity: i64,
) -> (String, Json) {
    let (uri, text) = match files.get(&d.span.file) {
        Some(info) => (info.uri.clone(), info.text.as_str()),
        None => (fallback_uri.to_string(), fallback_text),
    };
    let mut message = d.message.clone();
    if let Some(hint) = &d.hint {
        message.push_str(&format!("\nhint: {}", hint));
    }
    (
        uri,
        Json::obj(vec![
            ("range", span_range(text, &d.span)),
            ("severity", Json::n(severity)),
            ("code", Json::s(d.code)),
            ("source", Json::s("bone")),
            ("message", Json::s(&message)),
        ]),
    )
}

/// Checker warnings are plain strings: `file:line: message`.
fn warning_json(
    files: &HashMap<String, FileInfo>,
    fallback_uri: &str,
    fallback_text: &str,
    warning: &str,
) -> Option<(String, Json)> {
    // Find the last ":<digits>: " so paths containing ':' survive.
    let bytes = warning.as_bytes();
    let mut split: Option<(usize, u32, usize)> = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j + 1 < bytes.len() && bytes[j] == b':' && bytes[j + 1] == b' ' {
                if let Ok(line) = warning[i + 1..j].parse::<u32>() {
                    split = Some((i, line, j + 2));
                }
            }
        }
        i += 1;
    }
    let (file_end, line, msg_start) = split?;
    let file = &warning[..file_end];
    let d = Diagnostic::new(Span::new(file, line, 1), "W0001", warning[msg_start..].to_string());
    Some(diag_json(files, fallback_uri, fallback_text, &d, 2))
}

// ---------------------------------------------------------------------------
// Declaration index for hover / completion / definition / symbols.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Sym {
    name: String,
    /// "fn", "struct", "field", "enum", "variant", "trait", "method",
    /// "impl", "const", "macro", "import", "extern fn"
    kind: &'static str,
    /// Signature/detail line shown in hover and document symbols.
    detail: String,
    uri: String,
    /// span.file of the declaration.
    file: String,
    module: String,
    container: Option<String>,
    /// 1-based line / character column of the declaration start.
    line: u32,
    col: u32,
    /// 1-based line / character column of the name itself.
    name_line: u32,
    name_col: u32,
    /// 1-based last line of the declaration (estimated from siblings).
    end_line: u32,
    children: Vec<Sym>,
}

fn generics_str(generics: &[String]) -> String {
    if generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", generics.join(", "))
    }
}

fn fn_signature(f: &FnDecl) -> String {
    let mut out = String::new();
    if f.is_pub {
        out.push_str("pub ");
    }
    if f.is_unsafe {
        out.push_str("unsafe ");
    }
    out.push_str(&format!("fn {}", f.name));
    if !f.generics.is_empty() {
        let parts: Vec<String> = f
            .generics
            .iter()
            .map(|(name, bounds)| {
                if bounds.is_empty() {
                    name.clone()
                } else {
                    format!("{}: {}", name, bounds.join(" + "))
                }
            })
            .collect();
        out.push_str(&format!("<{}>", parts.join(", ")));
    }
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let mut s = p.name.clone();
            if let Some(ty) = &p.ty {
                s.push_str(&format!(": {}", ty.display()));
            }
            if p.default.is_some() {
                s.push_str(" = ...");
            }
            s
        })
        .collect();
    out.push_str(&format!("({})", params.join(", ")));
    if let Some(ret) = &f.ret {
        out.push_str(&format!(" -> {}", ret.display()));
    }
    out
}

/// Find `name` as a whole word on the span's line at/after the span
/// column; returns 1-based (line, char col). Falls back to the span.
fn name_position(text: &str, span: &Span, name: &str) -> (u32, u32) {
    let first = name.split('.').next().unwrap_or(name);
    let line = line_text(text, span.line.saturating_sub(1) as usize);
    let chars: Vec<char> = line.chars().collect();
    let start = (span.col.saturating_sub(1) as usize).min(chars.len());
    let needle: Vec<char> = first.chars().collect();
    if !needle.is_empty() && chars.len() >= needle.len() {
        let mut i = start;
        while i + needle.len() <= chars.len() {
            if chars[i..i + needle.len()] == needle[..] {
                let before_ok = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
                let after = i + needle.len();
                let after_ok = after >= chars.len()
                    || !(chars[after].is_alphanumeric() || chars[after] == '_');
                if before_ok && after_ok {
                    return (span.line, (i + 1) as u32);
                }
            }
            i += 1;
        }
    }
    (span.line, span.col)
}

fn make_sym(
    files: &HashMap<String, FileInfo>,
    name: &str,
    kind: &'static str,
    detail: String,
    span: &Span,
    module: &str,
    container: Option<String>,
) -> Sym {
    let (uri, text) = match files.get(&span.file) {
        Some(info) => (info.uri.clone(), info.text.as_str()),
        None => (path_to_uri(Path::new(&span.file)), ""),
    };
    let (name_line, name_col) = name_position(text, span, name);
    Sym {
        name: name.to_string(),
        kind,
        detail,
        uri,
        file: span.file.clone(),
        module: module.to_string(),
        container,
        line: span.line,
        col: span.col,
        name_line,
        name_col,
        end_line: span.line,
        children: Vec::new(),
    }
}

/// Estimate end lines from sibling start lines within the same file,
/// trimming trailing blank lines. `bound` is the parent's end line.
fn assign_end_lines(syms: &mut [Sym], files: &HashMap<String, FileInfo>, bound: u32) {
    let starts: Vec<u32> = syms.iter().map(|s| s.line).collect();
    for i in 0..syms.len() {
        let mut end = if i + 1 < starts.len() {
            starts[i + 1].saturating_sub(1)
        } else {
            bound
        };
        if end < syms[i].line {
            end = syms[i].line;
        }
        if let Some(info) = files.get(&syms[i].file) {
            while end > syms[i].line && line_text(&info.text, (end - 1) as usize).trim().is_empty() {
                end -= 1;
            }
        }
        syms[i].end_line = end;
        let child_bound = end;
        assign_end_lines(&mut syms[i].children, files, child_bound);
    }
}

/// Top-level symbols of one file (for documentSymbol), in source order.
fn file_symbols(analysis: &Analysis, display: &str, text: &str) -> Vec<Sym> {
    let program = match &analysis.program {
        Some(p) => p,
        None => return text_scan_symbols(text),
    };
    let mut syms: Vec<Sym> = Vec::new();
    for decl in &program.decls {
        if decl.span.file != display {
            continue;
        }
        syms.extend(decl_symbols(analysis, decl));
    }
    syms.sort_by_key(|s| (s.line, s.col));
    let total = text.lines().count().max(1) as u32;
    assign_end_lines(&mut syms, &analysis.files, total);
    syms
}

/// All symbols in the whole program, flattened (children included),
/// for name resolution.
fn all_symbols(analysis: &Analysis) -> Vec<Sym> {
    let mut out = Vec::new();
    if let Some(program) = &analysis.program {
        for decl in &program.decls {
            for sym in decl_symbols(analysis, decl) {
                flatten_sym(sym, &mut out);
            }
        }
    }
    out
}

fn flatten_sym(sym: Sym, out: &mut Vec<Sym>) {
    let children = sym.children.clone();
    out.push(sym);
    for child in children {
        flatten_sym(child, out);
    }
}

fn decl_symbols(analysis: &Analysis, decl: &Decl) -> Vec<Sym> {
    let files = &analysis.files;
    let module = decl.module.as_str();
    match &decl.kind {
        DeclKind::Fn(f) => vec![make_sym(files, &f.name, "fn", fn_signature(f), &decl.span, module, None)],
        DeclKind::Struct { name, generics, fields } => {
            let field_list: Vec<String> =
                fields.iter().map(|(n, ty, _, _)| format!("{}: {}", n, ty.display())).collect();
            let detail = format!("struct {}{} {{ {} }}", name, generics_str(generics), field_list.join(", "));
            let mut sym = make_sym(files, name, "struct", detail, &decl.span, module, None);
            sym.children = fields
                .iter()
                .map(|(n, ty, pub_, span)| {
                    make_sym(
                        files,
                        n,
                        "field",
                        format!("{}{}: {}", if *pub_ { "pub " } else { "" }, n, ty.display()),
                        span,
                        module,
                        Some(name.clone()),
                    )
                })
                .collect();
            vec![sym]
        }
        DeclKind::Enum { name, generics, variants } => {
            let variant_list: Vec<String> = variants
                .iter()
                .map(|(n, payload, _)| variant_detail(n, payload))
                .collect();
            let detail = format!("enum {}{} {{ {} }}", name, generics_str(generics), variant_list.join(", "));
            let mut sym = make_sym(files, name, "enum", detail, &decl.span, module, None);
            sym.children = variants
                .iter()
                .map(|(n, payload, span)| {
                    make_sym(files, n, "variant", variant_detail(n, payload), span, module, Some(name.clone()))
                })
                .collect();
            vec![sym]
        }
        DeclKind::Trait { name, generics, methods } => {
            let detail = format!("trait {}{}", name, generics_str(generics));
            let mut sym = make_sym(files, name, "trait", detail, &decl.span, module, None);
            sym.children = methods
                .iter()
                .map(|m| make_sym(files, &m.name, "method", fn_signature(m), &m.span, module, Some(name.clone())))
                .collect();
            vec![sym]
        }
        DeclKind::Impl { trait_name, type_name, generics, methods } => {
            let label = match trait_name {
                Some(t) => format!("impl{} {} for {}", generics_str(generics), t, type_name),
                None => format!("impl{} {}", generics_str(generics), type_name),
            };
            let mut sym = make_sym(files, &label, "impl", label.clone(), &decl.span, module, None);
            // The impl "name" for selection range is the type name.
            let short_type = type_name.rsplit('.').next().unwrap_or(type_name);
            if let Some(info) = files.get(&decl.span.file) {
                let (l, c) = name_position(&info.text, &decl.span, short_type);
                sym.name_line = l;
                sym.name_col = c;
            }
            sym.children = methods
                .iter()
                .map(|m| {
                    make_sym(files, &m.name, "method", fn_signature(m), &m.span, module, Some(type_name.clone()))
                })
                .collect();
            vec![sym]
        }
        DeclKind::Const { name, ty, .. } => {
            let detail = match ty {
                Some(ty) => format!("const {}: {}", name, ty.display()),
                None => format!("const {}", name),
            };
            vec![make_sym(files, name, "const", detail, &decl.span, module, None)]
        }
        DeclKind::Extern { lib, fns } => fns
            .iter()
            .map(|f| {
                make_sym(
                    files,
                    &f.name,
                    "extern fn",
                    format!("extern \"{}\" {}", lib, fn_signature(f)),
                    &f.span,
                    module,
                    None,
                )
            })
            .collect(),
        DeclKind::Macro { name, params, .. } => {
            let detail = format!("macro {}({})", name, params.join(", "));
            vec![make_sym(files, name, "macro", detail, &decl.span, module, None)]
        }
        DeclKind::Import { path, alias, .. } => {
            let label = path.join(".");
            let detail = match alias {
                Some(a) => format!("import {} as {}", label, a),
                None => format!("import {}", label),
            };
            vec![make_sym(files, &label, "import", detail, &decl.span, module, None)]
        }
    }
}

fn variant_detail(name: &str, payload: &[(Option<String>, Type)]) -> String {
    if payload.is_empty() {
        return name.to_string();
    }
    let parts: Vec<String> = payload
        .iter()
        .map(|(n, ty)| match n {
            Some(n) => format!("{}: {}", n, ty.display()),
            None => ty.display(),
        })
        .collect();
    format!("{}({})", name, parts.join(", "))
}

/// Fallback declaration scan for buffers that do not parse yet (the
/// normal state mid-typing): top-level `fn/struct/enum/...` lines only.
/// Ranges are the declaration line; good enough for outline/completion.
fn text_scan_symbols(text: &str) -> Vec<Sym> {
    let mut syms = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        if raw_line.starts_with(|c: char| c.is_whitespace()) {
            continue; // top-level only
        }
        let line = raw_line.trim_end();
        let mut rest = line;
        for prefix in ["pub ", "unsafe "] {
            if let Some(stripped) = rest.strip_prefix(prefix) {
                rest = stripped;
            }
        }
        let (kind, after) = if let Some(a) = rest.strip_prefix("fn ") {
            ("fn", a)
        } else if let Some(a) = rest.strip_prefix("struct ") {
            ("struct", a)
        } else if let Some(a) = rest.strip_prefix("enum ") {
            ("enum", a)
        } else if let Some(a) = rest.strip_prefix("trait ") {
            ("trait", a)
        } else if let Some(a) = rest.strip_prefix("impl ") {
            ("impl", a)
        } else if let Some(a) = rest.strip_prefix("const ") {
            ("const", a)
        } else if let Some(a) = rest.strip_prefix("macro ") {
            ("macro", a)
        } else if let Some(a) = rest.strip_prefix("import ") {
            ("import", a)
        } else {
            continue;
        };
        let name: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
            .collect::<String>()
            .trim_end_matches('.')
            .to_string();
        if name.is_empty() {
            continue;
        }
        let name_col = (line.len() - after.len() + 1) as u32;
        syms.push(Sym {
            name,
            kind,
            detail: line.trim_end_matches(':').to_string(),
            uri: String::new(),
            file: String::new(),
            module: String::new(),
            container: None,
            line: (idx + 1) as u32,
            col: 1,
            name_line: (idx + 1) as u32,
            name_col,
            end_line: (idx + 1) as u32,
            children: Vec::new(),
        });
    }
    syms
}

// ---------------------------------------------------------------------------
// Locals (params + let/for/match bindings) of the function at the cursor.
// ---------------------------------------------------------------------------

struct Local {
    name: String,
    /// "parameter", "let", "let mut", "for", "match", "closure parameter"
    kind: &'static str,
    ty: Option<String>,
    span: Span,
}

fn pattern_bindings(pattern: &Pattern, kind: &'static str, ty: Option<String>, out: &mut Vec<Local>) {
    match &pattern.kind {
        PatternKind::Binding(name) => out.push(Local {
            name: name.clone(),
            kind,
            ty,
            span: pattern.span.clone(),
        }),
        PatternKind::Variant { bindings, .. } => {
            for b in bindings {
                pattern_bindings(b, kind, None, out);
            }
        }
        PatternKind::Tuple(items) | PatternKind::Or(items) => {
            for item in items {
                pattern_bindings(item, kind, None, out);
            }
        }
        _ => {}
    }
}

fn collect_locals_stmts(stmts: &[Stmt], out: &mut Vec<Local>) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { pattern, ty, mutable, value } => {
                pattern_bindings(
                    pattern,
                    if *mutable { "let mut" } else { "let" },
                    ty.as_ref().map(|t| t.display()),
                    out,
                );
                collect_locals_expr(value, out);
            }
            StmtKind::LetElse { pattern, value, else_block } => {
                pattern_bindings(pattern, "let", None, out);
                collect_locals_expr(value, out);
                collect_locals_stmts(else_block, out);
            }
            StmtKind::Assign { target, value, .. } => {
                collect_locals_expr(target, out);
                collect_locals_expr(value, out);
            }
            StmtKind::If { cond, then, elifs, else_ } => {
                collect_locals_expr(cond, out);
                collect_locals_stmts(then, out);
                for (c, body) in elifs {
                    collect_locals_expr(c, out);
                    collect_locals_stmts(body, out);
                }
                if let Some(body) = else_ {
                    collect_locals_stmts(body, out);
                }
            }
            StmtKind::IfLet { pattern, value, then, else_ } => {
                pattern_bindings(pattern, "let", None, out);
                collect_locals_expr(value, out);
                collect_locals_stmts(then, out);
                if let Some(body) = else_ {
                    collect_locals_stmts(body, out);
                }
            }
            StmtKind::While { cond, body, .. } => {
                collect_locals_expr(cond, out);
                collect_locals_stmts(body, out);
            }
            StmtKind::WhileLet { pattern, value, body, .. } => {
                pattern_bindings(pattern, "let", None, out);
                collect_locals_expr(value, out);
                collect_locals_stmts(body, out);
            }
            StmtKind::For { pattern, iter, body, .. } => {
                pattern_bindings(pattern, "for", None, out);
                collect_locals_expr(iter, out);
                collect_locals_stmts(body, out);
            }
            StmtKind::Loop { body, .. } => collect_locals_stmts(body, out),
            StmtKind::Match { scrut, arms } => {
                collect_locals_expr(scrut, out);
                for arm in arms {
                    pattern_bindings(&arm.pattern, "match", None, out);
                    if let Some(guard) = &arm.guard {
                        collect_locals_expr(guard, out);
                    }
                    collect_locals_stmts(&arm.body, out);
                }
            }
            StmtKind::Return(Some(e)) => collect_locals_expr(e, out),
            StmtKind::Unsafe(body) | StmtKind::Comptime(body) => collect_locals_stmts(body, out),
            StmtKind::Expr(e) => collect_locals_expr(e, out),
            _ => {}
        }
    }
}

fn collect_locals_expr(expr: &Expr, out: &mut Vec<Local>) {
    match &expr.kind {
        ExprKind::Closure { params, body } => {
            for p in params {
                out.push(Local {
                    name: p.name.trim_start_matches("mut ").to_string(),
                    kind: "closure parameter",
                    ty: p.ty.as_ref().map(|t| t.display()),
                    span: p.span.clone(),
                });
            }
            collect_locals_expr(body, out);
        }
        ExprKind::Binary(a, _, b) => {
            collect_locals_expr(a, out);
            collect_locals_expr(b, out);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::Try(a)
        | ExprKind::Ref(a, _)
        | ExprKind::Deref(a)
        | ExprKind::Cast(a, _) => collect_locals_expr(a, out),
        ExprKind::Call { callee, args } => {
            collect_locals_expr(callee, out);
            for arg in args {
                collect_locals_expr(&arg.value, out);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            collect_locals_expr(recv, out);
            for arg in args {
                collect_locals_expr(&arg.value, out);
            }
        }
        ExprKind::Index(a, b) => {
            collect_locals_expr(a, out);
            collect_locals_expr(b, out);
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for item in items {
                collect_locals_expr(item, out);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                collect_locals_expr(k, out);
                collect_locals_expr(v, out);
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            collect_locals_expr(value, out);
            collect_locals_expr(cond, out);
            collect_locals_expr(else_, out);
        }
        ExprKind::Range { lo, hi, .. } => {
            collect_locals_expr(lo, out);
            collect_locals_expr(hi, out);
        }
        ExprKind::MatchExpr { scrut, arms } => {
            collect_locals_expr(scrut, out);
            for arm in arms {
                pattern_bindings(&arm.pattern, "match", None, out);
                if let Some(guard) = &arm.guard {
                    collect_locals_expr(guard, out);
                }
                collect_locals_stmts(&arm.body, out);
            }
        }
        ExprKind::StructUpdate { fields, base, .. } => {
            for (_, v) in fields {
                collect_locals_expr(v, out);
            }
            collect_locals_expr(base, out);
        }
        ExprKind::Comptime(body) => collect_locals_stmts(body, out),
        ExprKind::StrLit(parts) => {
            for part in parts {
                if let StrPart::Expr(e) = part {
                    collect_locals_expr(e, out);
                }
            }
        }
        _ => {}
    }
}

/// All function-like bodies in the program: (decl, container type).
fn all_functions(program: &Program) -> Vec<(&FnDecl, Option<String>)> {
    let mut out = Vec::new();
    for decl in &program.decls {
        match &decl.kind {
            DeclKind::Fn(f) => out.push((f, None)),
            DeclKind::Trait { name, methods, .. } => {
                for m in methods {
                    out.push((m, Some(name.clone())));
                }
            }
            DeclKind::Impl { type_name, methods, .. } => {
                for m in methods {
                    out.push((m, Some(type_name.clone())));
                }
            }
            _ => {}
        }
    }
    out
}

/// Locals visible at (file, line): params and bindings of the innermost
/// function whose body spans the line, declared at or before it.
fn locals_at(analysis: &Analysis, display: &str, line1: u32) -> Vec<Local> {
    let program = match &analysis.program {
        Some(p) => p,
        None => return Vec::new(),
    };
    // Function extent = its start line to the next top-level decl in
    // the same file (or EOF). Pick the last function starting at or
    // before the cursor whose extent contains it.
    let mut decl_lines: Vec<u32> = program
        .decls
        .iter()
        .filter(|d| d.span.file == display)
        .map(|d| d.span.line)
        .collect();
    decl_lines.sort_unstable();
    let mut best: Option<&FnDecl> = None;
    for (f, _) in all_functions(program) {
        if f.span.file != display || f.span.line > line1 {
            continue;
        }
        let end = decl_lines
            .iter()
            .copied()
            .filter(|l| *l > f.span.line)
            .min()
            .map(|l| l - 1)
            .unwrap_or(u32::MAX);
        if line1 <= end && best.map(|b| f.span.line >= b.span.line).unwrap_or(true) {
            best = Some(f);
        }
    }
    let f = match best {
        Some(f) => f,
        None => return Vec::new(),
    };
    let mut out: Vec<Local> = f
        .params
        .iter()
        .map(|p| Local {
            name: p.name.trim_start_matches("mut ").to_string(),
            kind: "parameter",
            ty: p.ty.as_ref().map(|t| t.display()),
            span: p.span.clone(),
        })
        .collect();
    if let Some(body) = &f.body {
        collect_locals_stmts(body, &mut out);
    }
    out.retain(|l| l.span.line <= line1);
    out
}

/// Checker type of the identifier expression at (line1, char_col1), if
/// the checker ran and annotated it.
fn ident_type_at(analysis: &Analysis, display: &str, line1: u32, name: &str, char_col1: u32) -> Option<String> {
    let program = analysis.program.as_ref()?;
    fn walk_expr(
        e: &Expr,
        display: &str,
        line1: u32,
        name: &str,
        char_col1: u32,
        types: &HashMap<u32, String>,
    ) -> Option<String> {
        if e.span.file == display && e.span.line == line1 {
            if let ExprKind::Ident(n) = &e.kind {
                // char_col1 == u32::MAX means "any column on this line":
                // identifiers inside string interpolation carry columns
                // relative to the interpolation source, not the line.
                if n == name
                    && (char_col1 == u32::MAX
                        || (e.span.col <= char_col1
                            && char_col1 < e.span.col + n.chars().count() as u32))
                {
                    if let Some(ty) = types.get(&e.id) {
                        return Some(ty.clone());
                    }
                }
            }
        }
        match &e.kind {
            ExprKind::Binary(a, _, b) => walk_expr(a, display, line1, name, char_col1, types)
                .or_else(|| walk_expr(b, display, line1, name, char_col1, types)),
            ExprKind::Unary(_, a)
            | ExprKind::Field(a, _)
            | ExprKind::Try(a)
            | ExprKind::Ref(a, _)
            | ExprKind::Deref(a)
            | ExprKind::Cast(a, _) => walk_expr(a, display, line1, name, char_col1, types),
            ExprKind::Call { callee, args } => walk_expr(callee, display, line1, name, char_col1, types)
                .or_else(|| args.iter().find_map(|a| walk_expr(&a.value, display, line1, name, char_col1, types))),
            ExprKind::Method { recv, args, .. } => walk_expr(recv, display, line1, name, char_col1, types)
                .or_else(|| args.iter().find_map(|a| walk_expr(&a.value, display, line1, name, char_col1, types))),
            ExprKind::Index(a, b) => walk_expr(a, display, line1, name, char_col1, types)
                .or_else(|| walk_expr(b, display, line1, name, char_col1, types)),
            ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
                items.iter().find_map(|i| walk_expr(i, display, line1, name, char_col1, types))
            }
            ExprKind::MapLit(pairs) => pairs.iter().find_map(|(k, v)| {
                walk_expr(k, display, line1, name, char_col1, types)
                    .or_else(|| walk_expr(v, display, line1, name, char_col1, types))
            }),
            ExprKind::Closure { body, .. } => walk_expr(body, display, line1, name, char_col1, types),
            ExprKind::Ternary { value, cond, else_ } => {
                walk_expr(value, display, line1, name, char_col1, types)
                    .or_else(|| walk_expr(cond, display, line1, name, char_col1, types))
                    .or_else(|| walk_expr(else_, display, line1, name, char_col1, types))
            }
            ExprKind::Range { lo, hi, .. } => walk_expr(lo, display, line1, name, char_col1, types)
                .or_else(|| walk_expr(hi, display, line1, name, char_col1, types)),
            ExprKind::MatchExpr { scrut, arms } => walk_expr(scrut, display, line1, name, char_col1, types)
                .or_else(|| arms.iter().find_map(|arm| walk_stmts(&arm.body, display, line1, name, char_col1, types))),
            ExprKind::StructUpdate { fields, base, .. } => {
                walk_expr(base, display, line1, name, char_col1, types).or_else(|| {
                    fields.iter().find_map(|(_, v)| walk_expr(v, display, line1, name, char_col1, types))
                })
            }
            ExprKind::Comptime(body) => walk_stmts(body, display, line1, name, char_col1, types),
            ExprKind::StrLit(parts) => parts.iter().find_map(|p| match p {
                StrPart::Expr(e) => walk_expr(e, display, line1, name, char_col1, types),
                StrPart::Text(_) => None,
            }),
            _ => None,
        }
    }
    fn walk_stmts(
        stmts: &[Stmt],
        display: &str,
        line1: u32,
        name: &str,
        char_col1: u32,
        types: &HashMap<u32, String>,
    ) -> Option<String> {
        for stmt in stmts {
            let found = match &stmt.kind {
                StmtKind::Let { value, .. } | StmtKind::LetElse { value, .. } => {
                    walk_expr(value, display, line1, name, char_col1, types)
                }
                StmtKind::Assign { target, value, .. } => {
                    walk_expr(target, display, line1, name, char_col1, types)
                        .or_else(|| walk_expr(value, display, line1, name, char_col1, types))
                }
                StmtKind::If { cond, then, elifs, else_ } => walk_expr(cond, display, line1, name, char_col1, types)
                    .or_else(|| walk_stmts(then, display, line1, name, char_col1, types))
                    .or_else(|| {
                        elifs.iter().find_map(|(c, b)| {
                            walk_expr(c, display, line1, name, char_col1, types)
                                .or_else(|| walk_stmts(b, display, line1, name, char_col1, types))
                        })
                    })
                    .or_else(|| else_.as_ref().and_then(|b| walk_stmts(b, display, line1, name, char_col1, types))),
                StmtKind::IfLet { value, then, else_, .. } => {
                    walk_expr(value, display, line1, name, char_col1, types)
                        .or_else(|| walk_stmts(then, display, line1, name, char_col1, types))
                        .or_else(|| else_.as_ref().and_then(|b| walk_stmts(b, display, line1, name, char_col1, types)))
                }
                StmtKind::While { cond, body, .. } => walk_expr(cond, display, line1, name, char_col1, types)
                    .or_else(|| walk_stmts(body, display, line1, name, char_col1, types)),
                StmtKind::WhileLet { value, body, .. } => walk_expr(value, display, line1, name, char_col1, types)
                    .or_else(|| walk_stmts(body, display, line1, name, char_col1, types)),
                StmtKind::For { iter, body, .. } => walk_expr(iter, display, line1, name, char_col1, types)
                    .or_else(|| walk_stmts(body, display, line1, name, char_col1, types)),
                StmtKind::Loop { body, .. } => walk_stmts(body, display, line1, name, char_col1, types),
                StmtKind::Match { scrut, arms } => walk_expr(scrut, display, line1, name, char_col1, types)
                    .or_else(|| arms.iter().find_map(|arm| walk_stmts(&arm.body, display, line1, name, char_col1, types))),
                StmtKind::Return(Some(e)) => walk_expr(e, display, line1, name, char_col1, types),
                StmtKind::Unsafe(body) | StmtKind::Comptime(body) => {
                    walk_stmts(body, display, line1, name, char_col1, types)
                }
                StmtKind::Expr(e) => walk_expr(e, display, line1, name, char_col1, types),
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    for col in [char_col1, u32::MAX] {
        for (f, _) in all_functions(program) {
            if let Some(body) = &f.body {
                if let Some(ty) = walk_stmts(body, display, line1, name, col, &analysis.expr_types) {
                    return Some(ty);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Cursor, word extraction, string/comment context, name resolution.
// ---------------------------------------------------------------------------

struct Cursor {
    uri: String,
    display: String,
    text: String,
    line0: usize,
    /// Character index within the line.
    char_idx: usize,
}

impl Cursor {
    fn line1(&self) -> u32 {
        (self.line0 + 1) as u32
    }
    fn line(&self) -> &str {
        line_text(&self.text, self.line0)
    }
}

struct Word {
    name: String,
    /// Character range within the line.
    start: usize,
    end: usize,
    /// Dotted path segments up to and including this word,
    /// e.g. cursor on `greet` in `greeter.greet` -> ["greeter", "greet"].
    path: Vec<String>,
}

fn word_at(cursor: &Cursor) -> Option<Word> {
    let chars: Vec<char> = cursor.line().chars().collect();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut idx = cursor.char_idx.min(chars.len());
    // Cursor just past the end of a word still counts as on the word.
    if idx == chars.len() || !is_ident(chars[idx]) {
        if idx > 0 && is_ident(chars[idx - 1]) {
            idx -= 1;
        } else {
            return None;
        }
    }
    if !is_ident(chars[idx]) {
        return None;
    }
    let mut start = idx;
    while start > 0 && is_ident(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx;
    while end < chars.len() && is_ident(chars[end]) {
        end += 1;
    }
    let name: String = chars[start..end].iter().collect();
    // Walk left over `.segment` pairs to build the dotted path.
    let mut path = vec![name.clone()];
    let mut seg_start = start;
    loop {
        if seg_start >= 2 && chars[seg_start - 1] == '.' && is_ident(chars[seg_start - 2]) {
            let mut s = seg_start - 2;
            while s > 0 && is_ident(chars[s - 1]) {
                s -= 1;
            }
            let seg: String = chars[s..seg_start - 1].iter().collect();
            path.insert(0, seg);
            seg_start = s;
        } else {
            break;
        }
    }
    Some(Word { name, start, end, path })
}

/// True when the cursor sits inside a string, char literal or comment
/// (but not inside a `{...}` interpolation, which is real code).
fn in_string_or_comment(text: &str, byte_offset: usize) -> bool {
    #[derive(PartialEq)]
    enum Mode {
        Code { interp_depth: Option<usize> },
        Str,
        RawStr,
        LineComment,
        BlockComment(usize),
    }
    let chars: Vec<char> = text.chars().collect();
    // Character index corresponding to the byte offset.
    let target = text[..byte_offset.min(text.len())].chars().count();
    let mut stack: Vec<Mode> = vec![Mode::Code { interp_depth: None }];
    let mut i = 0usize;
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < target && i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match stack.last_mut() {
            Some(Mode::Code { interp_depth }) => {
                if c == '/' && next == Some('/') {
                    stack.push(Mode::LineComment);
                    i += 2;
                } else if c == '/' && next == Some('*') {
                    stack.push(Mode::BlockComment(1));
                    i += 2;
                } else if c == 'r' && next == Some('"')
                    && (i == 0 || !is_ident(chars[i - 1]))
                {
                    stack.push(Mode::RawStr);
                    i += 2;
                } else if c == '"' {
                    stack.push(Mode::Str);
                    i += 1;
                } else if c == '\'' {
                    // Char literal: 'x' or '\n' etc. Skip it whole so a
                    // quote inside cannot confuse the scan.
                    let mut j = i + 1;
                    if chars.get(j) == Some(&'\\') {
                        j += 2;
                    } else if j < chars.len() && chars[j] != '\n' {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'\'') {
                        i = j + 1;
                    } else {
                        i += 1;
                    }
                } else if c == '{' {
                    if let Some(depth) = interp_depth {
                        *depth += 1;
                    }
                    i += 1;
                } else if c == '}' {
                    let mut pop = false;
                    if let Some(depth) = interp_depth {
                        *depth = depth.saturating_sub(1);
                        pop = *depth == 0;
                    }
                    i += 1;
                    if pop {
                        stack.pop();
                    }
                } else {
                    i += 1;
                }
            }
            Some(Mode::Str) => {
                if c == '\\' {
                    i += 2;
                } else if c == '"' || c == '\n' {
                    stack.pop();
                    i += 1;
                } else if c == '{' {
                    stack.push(Mode::Code { interp_depth: Some(1) });
                    i += 1;
                } else {
                    i += 1;
                }
            }
            Some(Mode::RawStr) => {
                if c == '"' || c == '\n' {
                    stack.pop();
                }
                i += 1;
            }
            Some(Mode::LineComment) => {
                if c == '\n' {
                    stack.pop();
                }
                i += 1;
            }
            Some(Mode::BlockComment(depth)) => {
                if c == '/' && next == Some('*') {
                    *depth += 1;
                    i += 2;
                } else if c == '*' && next == Some('/') {
                    *depth -= 1;
                    let done = *depth == 0;
                    i += 2;
                    if done {
                        stack.pop();
                    }
                } else {
                    i += 1;
                }
            }
            None => break,
        }
    }
    !matches!(stack.last(), Some(Mode::Code { .. }) | None)
}

enum Resolved {
    Sym(Sym),
    Local { name: String, kind: &'static str, ty: Option<String>, span: Span },
    Builtin(&'static str),
    StdMember(&'static str),
    StdModule(String),
    Keyword(&'static str),
    Type(&'static str),
    Method(String),
}

/// `import std.math as m` aliases in the current file: alias -> module.
fn std_aliases(analysis: &Analysis, display: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(program) = &analysis.program {
        for decl in &program.decls {
            if decl.span.file != display {
                continue;
            }
            if let DeclKind::Import { path, alias, .. } = &decl.kind {
                if path.len() == 2 && path[0] == "std" {
                    if let Some(alias) = alias {
                        out.insert(alias.clone(), path[1].clone());
                    }
                }
            }
        }
    }
    out
}

fn resolve(analysis: &Analysis, cursor: &Cursor, word: &Word) -> Option<Resolved> {
    let syms = all_symbols(analysis);
    let name = word.name.as_str();

    if word.path.len() >= 2 {
        let qualifier = &word.path[..word.path.len() - 1];
        let qual_joined = qualifier.join(".");
        // std.math / std.math.max
        if qualifier == ["std"] {
            if std_module(name).is_some() {
                return Some(Resolved::StdModule(name.to_string()));
            }
            return None;
        }
        if qualifier.len() == 2 && qualifier[0] == "std" {
            if let Some(members) = std_module(&qualifier[1]) {
                if let Some((_, sig)) = members.iter().find(|(n, _)| *n == name) {
                    return Some(Resolved::StdMember(sig));
                }
            }
            return None;
        }
        // Local/imported module member: greeter.greet, game.player.spawn
        let module_match = syms.iter().find(|s| {
            s.name == name
                && s.container.is_none()
                && (s.module == qual_joined
                    || s.module.ends_with(&format!(".{}", qual_joined))
                    || s.module.rsplit('.').next() == Some(qualifier[qualifier.len() - 1].as_str())
                        && qualifier.len() == 1)
        });
        if let Some(sym) = module_match {
            return Some(Resolved::Sym(sym.clone()));
        }
        // Enum variant / field / method on a named type: Event.Damage
        let type_match = syms.iter().find(|s| {
            s.name == name
                && s.container
                    .as_deref()
                    .map(|c| c == qual_joined || c.rsplit('.').next() == Some(qualifier[qualifier.len() - 1].as_str()))
                    .unwrap_or(false)
        });
        if let Some(sym) = type_match {
            return Some(Resolved::Sym(sym.clone()));
        }
        // std member via module name or alias: math.max, m.max
        let aliases = std_aliases(analysis, &cursor.display);
        let std_name = if qualifier.len() == 1 {
            aliases.get(&qualifier[0]).map(|s| s.as_str()).or(Some(qualifier[0].as_str()))
        } else {
            None
        };
        if let Some(module) = std_name {
            if let Some(members) = std_module(module) {
                if let Some((_, sig)) = members.iter().find(|(n, _)| *n == name) {
                    return Some(Resolved::StdMember(sig));
                }
            }
        }
        // Field/method on a value: hero.hp, items.push
        if let Some(sym) = syms
            .iter()
            .find(|s| s.name == name && matches!(s.kind, "field" | "method" | "variant"))
        {
            return Some(Resolved::Sym(sym.clone()));
        }
        if COMMON_METHODS.contains(&name) {
            return Some(Resolved::Method(name.to_string()));
        }
        return None;
    }

    // Single name.
    let locals = locals_at(analysis, &cursor.display, cursor.line1());
    if let Some(local) = locals.iter().rev().find(|l| l.name == name) {
        return Some(Resolved::Local {
            name: local.name.clone(),
            kind: local.kind,
            ty: local.ty.clone(),
            span: local.span.clone(),
        });
    }
    // Own file first, then imported, top-level before children.
    let own = syms.iter().find(|s| s.name == name && s.file == cursor.display && s.container.is_none());
    let imported = syms.iter().find(|s| s.name == name && s.container.is_none());
    let child = syms.iter().find(|s| s.name == name);
    if let Some(sym) = own.or(imported).or(child) {
        return Some(Resolved::Sym(sym.clone()));
    }
    // Fallback scan when the buffer does not parse.
    if analysis.program.is_none() {
        if let Some(sym) = text_scan_symbols(&cursor.text).into_iter().find(|s| s.name == name) {
            let mut sym = sym;
            sym.uri = cursor.uri.clone();
            sym.file = cursor.display.clone();
            return Some(Resolved::Sym(sym));
        }
    }
    if let Some((_, sig)) = BUILTINS.iter().find(|(n, _)| *n == name) {
        return Some(Resolved::Builtin(sig));
    }
    if let Some((_, doc)) = BUILTIN_TYPES.iter().find(|(n, _)| *n == name) {
        return Some(Resolved::Type(doc));
    }
    if std_module(name).is_some() {
        return Some(Resolved::StdModule(name.to_string()));
    }
    if let Some(doc) = keyword_doc(name) {
        return Some(Resolved::Keyword(doc));
    }
    None
}

impl Server {
    fn cursor(&self, params: &Json) -> Result<Option<Cursor>, (i64, String)> {
        let invalid = |what: &str| (-32602i64, format!("invalid params: missing {}", what));
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(|u| u.as_str())
            .ok_or_else(|| invalid("textDocument.uri"))?
            .to_string();
        let position = params.get("position").ok_or_else(|| invalid("position"))?;
        let line0 = position
            .get("line")
            .and_then(|l| l.as_i64())
            .ok_or_else(|| invalid("position.line"))?
            .max(0) as usize;
        let utf16_col = position
            .get("character")
            .and_then(|c| c.as_i64())
            .ok_or_else(|| invalid("position.character"))?
            .max(0) as usize;
        let doc = match self.docs.get(&uri) {
            Some(d) => d,
            None => return Ok(None),
        };
        let display = uri_to_path(&uri)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| uri.clone());
        let char_idx = utf16_to_char_idx(line_text(&doc.text, line0), utf16_col);
        Ok(Some(Cursor { uri, display, text: doc.text.clone(), line0, char_idx }))
    }

    fn cursor_in_code(&self, cursor: &Cursor) -> bool {
        let byte = position_to_byte(
            &cursor.text,
            cursor.line0,
            char_idx_to_utf16(cursor.line(), cursor.char_idx),
        );
        !in_string_or_comment(&cursor.text, byte)
    }

    fn hover(&mut self, params: &Json) -> Result<Json, (i64, String)> {
        let cursor = match self.cursor(params)? {
            Some(c) => c,
            None => return Ok(Json::Null),
        };
        if !self.cursor_in_code(&cursor) {
            return Ok(Json::Null);
        }
        let word = match word_at(&cursor) {
            Some(w) => w,
            None => return Ok(Json::Null),
        };
        let analysis = self.analyze(&cursor.uri, false);
        let resolved = match resolve(&analysis, &cursor, &word) {
            Some(r) => r,
            None => return Ok(Json::Null),
        };
        let (code, note) = match &resolved {
            Resolved::Sym(sym) => {
                let mut note = format!("`{}`", sym.kind);
                if let Some(container) = &sym.container {
                    note.push_str(&format!(" of `{}`", container));
                }
                if !sym.module.is_empty() {
                    note.push_str(&format!(" in module `{}`", sym.module));
                }
                (sym.detail.clone(), note)
            }
            Resolved::Local { name, kind, ty, .. } => {
                let inferred = ident_type_at(
                    &analysis,
                    &cursor.display,
                    cursor.line1(),
                    name,
                    (word.start + 1) as u32,
                );
                let shown_ty = ty.clone().or(inferred);
                let code = match &shown_ty {
                    Some(ty) => format!("{} {}: {}", kind, name, ty),
                    None => format!("{} {}", kind, name),
                };
                (code, format!("`{}`", kind))
            }
            Resolved::Builtin(sig) => (sig.to_string(), "built-in function".to_string()),
            Resolved::StdMember(sig) => (sig.to_string(), "standard library".to_string()),
            Resolved::StdModule(module) => (
                format!("import std.{}", module),
                "standard library module".to_string(),
            ),
            Resolved::Keyword(doc) => (word.name.clone(), doc.to_string()),
            Resolved::Type(doc) => (word.name.clone(), doc.to_string()),
            Resolved::Method(name) => (
                format!("fn {}(...)", name),
                "built-in method (receiver type decides the exact signature)".to_string(),
            ),
        };
        let line = cursor.line();
        Ok(Json::obj(vec![
            (
                "contents",
                Json::obj(vec![
                    ("kind", Json::s("markdown")),
                    ("value", Json::s(&format!("```bone\n{}\n```\n\n{}", code, note))),
                ]),
            ),
            (
                "range",
                range_json(
                    (cursor.line0, char_idx_to_utf16(line, word.start)),
                    (cursor.line0, char_idx_to_utf16(line, word.end)),
                ),
            ),
        ]))
    }

    fn definition(&mut self, params: &Json) -> Result<Json, (i64, String)> {
        let cursor = match self.cursor(params)? {
            Some(c) => c,
            None => return Ok(Json::Null),
        };
        if !self.cursor_in_code(&cursor) {
            return Ok(Json::Null);
        }
        let word = match word_at(&cursor) {
            Some(w) => w,
            None => return Ok(Json::Null),
        };
        let analysis = self.analyze(&cursor.uri, false);
        let resolved = match resolve(&analysis, &cursor, &word) {
            Some(r) => r,
            None => return Ok(Json::Null),
        };
        let location = match &resolved {
            Resolved::Sym(sym) => {
                let text = analysis
                    .files
                    .get(&sym.file)
                    .map(|info| info.text.as_str())
                    .unwrap_or("");
                let line = line_text(text, sym.name_line.saturating_sub(1) as usize);
                let start_char = (sym.name_col.saturating_sub(1) as usize).min(line.chars().count());
                let mut end_char = start_char;
                for c in line.chars().skip(start_char) {
                    if c.is_alphanumeric() || c == '_' {
                        end_char += 1;
                    } else {
                        break;
                    }
                }
                if end_char == start_char {
                    end_char = start_char + sym.name.chars().count().max(1);
                }
                Json::obj(vec![
                    ("uri", Json::s(&sym.uri)),
                    (
                        "range",
                        range_json(
                            (sym.name_line.saturating_sub(1) as usize, char_idx_to_utf16(line, start_char)),
                            (sym.name_line.saturating_sub(1) as usize, char_idx_to_utf16(line, end_char)),
                        ),
                    ),
                ])
            }
            Resolved::Local { name, span, .. } => Json::obj(vec![
                ("uri", Json::s(&cursor.uri)),
                ("range", span_range(&cursor.text, &Span::new(&span.file, span.line, {
                    // Param spans may start at `mut`; point at the name.
                    name_position(&cursor.text, span, name).1
                }))),
            ]),
            _ => return Ok(Json::Null),
        };
        Ok(location)
    }

    fn document_symbols(&mut self, params: &Json) -> Result<Json, (i64, String)> {
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(|u| u.as_str())
            .ok_or((-32602i64, "invalid params: missing textDocument.uri".to_string()))?
            .to_string();
        let text = match self.docs.get(&uri) {
            Some(d) => d.text.clone(),
            None => return Ok(Json::Arr(vec![])),
        };
        let display = uri_to_path(&uri)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| uri.clone());
        let analysis = self.analyze(&uri, false);
        let syms = file_symbols(&analysis, &display, &text);
        Ok(Json::Arr(syms.iter().map(|s| symbol_json(s, &text)).collect()))
    }
}

fn symbol_kind(kind: &str) -> i64 {
    // LSP SymbolKind values.
    match kind {
        "fn" | "extern fn" | "macro" => 12, // Function
        "method" => 6,                      // Method
        "struct" => 23,                     // Struct
        "field" => 8,                       // Field
        "enum" => 10,                       // Enum
        "variant" => 22,                    // EnumMember
        "trait" => 11,                      // Interface
        "impl" => 5,                        // Class
        "const" => 14,                      // Constant
        "import" => 2,                      // Module
        _ => 13,                            // Variable
    }
}

fn symbol_json(sym: &Sym, text: &str) -> Json {
    let start_line0 = sym.line.saturating_sub(1) as usize;
    let end_line0 = sym.end_line.saturating_sub(1) as usize;
    let start_line = line_text(text, start_line0);
    let end_line = line_text(text, end_line0);
    let start_char = (sym.col.saturating_sub(1) as usize).min(start_line.chars().count());
    let name_line0 = sym.name_line.saturating_sub(1) as usize;
    let name_line = line_text(text, name_line0);
    let name_start = (sym.name_col.saturating_sub(1) as usize).min(name_line.chars().count());
    let mut name_end = name_start;
    for c in name_line.chars().skip(name_start) {
        if c.is_alphanumeric() || c == '_' {
            name_end += 1;
        } else {
            break;
        }
    }
    if name_end == name_start {
        name_end = name_start + 1;
    }
    let mut pairs = vec![
        ("name", Json::s(&sym.name)),
        ("detail", Json::s(&sym.detail)),
        ("kind", Json::n(symbol_kind(sym.kind))),
        (
            "range",
            range_json(
                (start_line0, char_idx_to_utf16(start_line, start_char)),
                (end_line0, char_idx_to_utf16(end_line, end_line.chars().count())),
            ),
        ),
        (
            "selectionRange",
            range_json(
                (name_line0, char_idx_to_utf16(name_line, name_start)),
                (name_line0, char_idx_to_utf16(name_line, name_end)),
            ),
        ),
    ];
    if !sym.children.is_empty() {
        pairs.push((
            "children",
            Json::Arr(sym.children.iter().map(|c| symbol_json(c, text)).collect()),
        ));
    }
    Json::obj(pairs)
}

// ---------------------------------------------------------------------------
// Completion.
// ---------------------------------------------------------------------------

fn completion_item(label: &str, kind: i64, detail: &str) -> Json {
    Json::obj(vec![
        ("label", Json::s(label)),
        ("kind", Json::n(kind)),
        ("detail", Json::s(detail)),
    ])
}

/// Function-like item whose insert text adds parentheses (snippet).
fn callable_item(label: &str, kind: i64, detail: &str, insert_name: &str) -> Json {
    Json::obj(vec![
        ("label", Json::s(label)),
        ("kind", Json::n(kind)),
        ("detail", Json::s(detail)),
        ("insertText", Json::s(&format!("{}($0)", insert_name))),
        ("insertTextFormat", Json::n(2)), // Snippet
    ])
}

fn sym_completion_kind(kind: &str) -> i64 {
    // LSP CompletionItemKind values.
    match kind {
        "fn" | "extern fn" | "macro" => 3, // Function
        "method" => 2,                     // Method
        "struct" => 22,                    // Struct
        "field" => 5,                      // Field
        "enum" => 13,                      // Enum
        "variant" => 20,                   // EnumMember
        "trait" => 8,                      // Interface
        "const" => 21,                     // Constant
        "import" => 9,                     // Module
        _ => 6,                            // Variable
    }
}

fn sym_item(sym: &Sym, label: &str, insert_name: &str) -> Json {
    let kind = sym_completion_kind(sym.kind);
    if matches!(sym.kind, "fn" | "extern fn" | "method") {
        callable_item(label, kind, &sym.detail, insert_name)
    } else if sym.kind == "macro" {
        Json::obj(vec![
            ("label", Json::s(label)),
            ("kind", Json::n(kind)),
            ("detail", Json::s(&sym.detail)),
            ("insertText", Json::s(&format!("{}!($0)", insert_name))),
            ("insertTextFormat", Json::n(2)),
        ])
    } else {
        completion_item(label, kind, &sym.detail)
    }
}

impl Server {
    fn completion(&mut self, params: &Json) -> Result<Json, (i64, String)> {
        let empty = || {
            Json::obj(vec![
                ("isIncomplete", Json::Bool(false)),
                ("items", Json::Arr(vec![])),
            ])
        };
        let cursor = match self.cursor(params)? {
            Some(c) => c,
            None => return Ok(empty()),
        };
        if !self.cursor_in_code(&cursor) {
            return Ok(empty());
        }
        let analysis = self.analyze(&cursor.uri, false);
        let line_chars: Vec<char> = cursor.line().chars().collect();
        let prefix: String = line_chars[..cursor.char_idx.min(line_chars.len())].iter().collect();
        let items = completion_items(&analysis, &cursor, &prefix);
        Ok(Json::obj(vec![
            ("isIncomplete", Json::Bool(false)),
            ("items", Json::Arr(items)),
        ]))
    }
}

fn completion_items(analysis: &Analysis, cursor: &Cursor, prefix: &str) -> Vec<Json> {
    let trimmed = prefix.trim_start();
    // `import ...` line: offer std modules and sibling local modules.
    if let Some(rest) = trimmed.strip_prefix("import") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let rest = rest.trim();
            if !rest.contains(char::is_whitespace) {
                return import_completions(cursor, rest);
            }
        }
    }

    // Dotted context: `chain.partial` with the cursor after the dot or
    // after a partial member name.
    if let Some(chain) = dot_chain(prefix) {
        return dot_completions(analysis, cursor, &chain);
    }

    // General context.
    let mut items: Vec<Json> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |item: Json, items: &mut Vec<Json>| {
        if let Some(label) = item.get("label").and_then(|l| l.as_str()) {
            if seen.insert(label.to_string()) {
                items.push(item);
            }
        }
    };

    // Locals in scope first (most relevant).
    for local in locals_at(analysis, &cursor.display, cursor.line1()) {
        let detail = match &local.ty {
            Some(ty) => format!("{} {}: {}", local.kind, local.name, ty),
            None => format!("{} {}", local.kind, local.name),
        };
        push(completion_item(&local.name, 6, &detail), &mut items);
    }
    // Declarations: own file, then imported (plain and qualified).
    let syms = all_symbols(analysis);
    let mut ordered: Vec<&Sym> = syms.iter().filter(|s| s.file == cursor.display).collect();
    ordered.extend(syms.iter().filter(|s| s.file != cursor.display));
    if analysis.program.is_none() {
        for sym in text_scan_symbols(&cursor.text) {
            push(sym_item(&sym, &sym.name.clone(), &sym.name.clone()), &mut items);
        }
    }
    for sym in ordered {
        if sym.kind == "impl" {
            continue;
        }
        if sym.container.is_some() {
            // Variants are useful qualified: Event.Damage.
            if sym.kind == "variant" {
                if let Some(container) = &sym.container {
                    let label = format!("{}.{}", container, sym.name);
                    push(sym_item(sym, &label, &label), &mut items);
                }
            }
            continue;
        }
        push(sym_item(sym, &sym.name, &sym.name), &mut items);
        if !sym.module.is_empty() {
            let label = format!("{}.{}", sym.module, sym.name);
            push(sym_item(sym, &label, &label), &mut items);
        }
    }
    // Builtins, types, std modules and qualified std members.
    for (name, sig) in BUILTINS {
        if *name == "None" {
            push(completion_item(name, 21, sig), &mut items);
        } else {
            push(callable_item(name, 3, sig, name), &mut items);
        }
    }
    for (name, doc) in BUILTIN_TYPES {
        push(completion_item(name, 7, doc), &mut items);
    }
    for (module, members) in STD_MODULES {
        push(
            completion_item(module, 9, &format!("std.{} (import std.{})", module, module)),
            &mut items,
        );
        for (name, sig) in *members {
            let label = format!("{}.{}", module, name);
            push(callable_item(&label, 3, sig, &label), &mut items);
        }
    }
    for keyword in KEYWORDS {
        let detail = keyword_doc(keyword).unwrap_or("keyword");
        push(completion_item(keyword, 14, detail), &mut items);
    }
    items
}

/// The dotted chain before the member being typed, e.g. prefix
/// `let x = math.ma` -> ["math"], `greeter.` -> ["greeter"].
/// None when the cursor is not in a dotted-member position.
fn dot_chain(prefix: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = prefix.chars().collect();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = chars.len();
    // Skip the partial member name being typed.
    while i > 0 && is_ident(chars[i - 1]) {
        i -= 1;
    }
    if i == 0 || chars[i - 1] != '.' {
        return None;
    }
    // `..` range or `...`: not member access.
    if i >= 2 && chars[i - 2] == '.' {
        return None;
    }
    i -= 1; // consume '.'
    let mut chain: Vec<String> = Vec::new();
    loop {
        let end = i;
        while i > 0 && is_ident(chars[i - 1]) {
            i -= 1;
        }
        if end == i {
            return None; // `.` with no receiver name (e.g. `1.` handled below)
        }
        let seg: String = chars[i..end].iter().collect();
        if seg.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            return None; // numeric literal, not a receiver
        }
        chain.insert(0, seg);
        if i >= 2 && chars[i - 1] == '.' && is_ident(chars[i - 2]) {
            i -= 1;
            continue;
        }
        break;
    }
    Some(chain)
}

fn dot_completions(analysis: &Analysis, cursor: &Cursor, chain: &[String]) -> Vec<Json> {
    let mut items = Vec::new();
    // std. -> module names
    if chain == ["std"] {
        for (module, _) in STD_MODULES {
            items.push(completion_item(module, 9, &format!("import std.{}", module)));
        }
        return items;
    }
    // std.math. / math. / alias. -> std members
    let aliases = std_aliases(analysis, &cursor.display);
    let std_name: Option<&str> = if chain.len() == 2 && chain[0] == "std" {
        Some(chain[1].as_str())
    } else if chain.len() == 1 {
        aliases.get(&chain[0]).map(|s| s.as_str()).or(Some(chain[0].as_str()))
    } else {
        None
    };
    let syms = all_symbols(analysis);
    // Local module members win over a same-named std module.
    let qual = chain.join(".");
    let module_syms: Vec<&Sym> = syms
        .iter()
        .filter(|s| {
            s.container.is_none()
                && (s.module == qual
                    || s.module.ends_with(&format!(".{}", qual))
                    || (chain.len() == 1
                        && s.module.rsplit('.').next() == Some(chain[0].as_str())))
        })
        .collect();
    if !module_syms.is_empty() {
        for sym in module_syms {
            items.push(sym_item(sym, &sym.name, &sym.name));
        }
        return items;
    }
    if let Some(module) = std_name {
        if let Some(members) = std_module(module) {
            for (name, sig) in members {
                items.push(callable_item(name, 3, sig, name));
            }
            return items;
        }
    }
    // Type members: Event. -> variants, Player. -> fields/methods.
    let type_name = chain.last().map(|s| s.as_str()).unwrap_or("");
    let type_syms: Vec<&Sym> = syms
        .iter()
        .filter(|s| {
            s.container
                .as_deref()
                .map(|c| c == qual || c.rsplit('.').next() == Some(type_name))
                .unwrap_or(false)
        })
        .collect();
    if !type_syms.is_empty() {
        for sym in type_syms {
            items.push(sym_item(sym, &sym.name, &sym.name));
        }
        return items;
    }
    // Unknown receiver: fields, user methods and built-in methods.
    let mut seen: HashSet<String> = HashSet::new();
    for sym in syms.iter().filter(|s| matches!(s.kind, "field" | "method")) {
        if seen.insert(sym.name.clone()) {
            items.push(sym_item(sym, &sym.name, &sym.name));
        }
    }
    for method in COMMON_METHODS {
        if seen.insert(method.to_string()) {
            items.push(callable_item(method, 2, "built-in method", method));
        }
    }
    items
}

fn import_completions(cursor: &Cursor, rest: &str) -> Vec<Json> {
    let mut items = Vec::new();
    if let Some(after_std) = rest.strip_prefix("std.") {
        let _ = after_std;
        for (module, _) in STD_MODULES {
            items.push(completion_item(module, 9, &format!("import std.{}", module)));
        }
        return items;
    }
    items.push(completion_item("std", 9, "standard library: import std.math, std.file, ..."));
    for (module, _) in STD_MODULES {
        let label = format!("std.{}", module);
        items.push(completion_item(&label, 9, &format!("import std.{}", module)));
    }
    // Sibling .bone files are importable local modules.
    if let Some(path) = uri_to_path(&cursor.uri) {
        if let Some(dir) = path.parent() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                let mut names: Vec<String> = entries
                    .filter_map(|e| e.ok())
                    .filter_map(|e| {
                        let p = e.path();
                        if p.extension().map(|x| x == "bone").unwrap_or(false) {
                            p.file_stem().map(|s| s.to_string_lossy().to_string())
                        } else {
                            None
                        }
                    })
                    .collect();
                names.sort();
                names.dedup();
                for name in names {
                    if Some(name.as_str()) != path.file_stem().and_then(|s| s.to_str()) {
                        items.push(completion_item(
                            &name,
                            9,
                            &format!("local module {}.bone", name),
                        ));
                    }
                }
            }
        }
    }
    items
}

// ---------------------------------------------------------------------------
// Unit tests for the pure pieces (protocol behaviour is covered by
// tests/lsp.rs against the built binary).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip_and_escapes() {
        let v = Json::parse(r#"{"a":[1,-2.5e3,true,null,"x\né😀"],"b":{"c":"d"}}"#).unwrap();
        assert_eq!(v.get("a").unwrap().as_arr().unwrap().len(), 5);
        let text = v.to_string();
        assert_eq!(Json::parse(&text).unwrap(), v);
        // Surrogate pair escape.
        assert_eq!(Json::parse(r#""\ud83d\ude00""#).unwrap(), Json::s("😀"));
        // Ids keep their exact raw form.
        assert_eq!(Json::parse("9007199254740993").unwrap().to_string(), "9007199254740993");
    }

    #[test]
    fn json_rejects_garbage() {
        for bad in ["", "{", "[1,]", "{\"a\":}", "tru", "01", "\"unterminated", "[1] extra", "\"\\ud83d x\""] {
            assert!(Json::parse(bad).is_err(), "should reject {:?}", bad);
        }
        let deep = "[".repeat(500);
        assert!(Json::parse(&deep).is_err());
    }

    #[test]
    fn framing_exact_and_recoverable_parse_errors() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#;
        let wire = format!("Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}garbage", body.len(), body);
        let mut reader = io::Cursor::new(wire.into_bytes());
        let msg = read_message(&mut reader).unwrap().unwrap().unwrap();
        assert_eq!(msg.get("method").unwrap().as_str(), Some("initialize"));

        // Framed but invalid JSON: recoverable error, stream stays in sync.
        let bad = "Content-Length: 5\r\n\r\n{nopeContent-Length: 2\r\n\r\n{}";
        let mut reader = io::Cursor::new(bad.as_bytes().to_vec());
        assert!(read_message(&mut reader).unwrap().unwrap().is_err());
        assert!(read_message(&mut reader).unwrap().unwrap().is_ok());

        // Clean EOF.
        let mut reader = io::Cursor::new(Vec::new());
        assert!(read_message(&mut reader).unwrap().is_none());
        // Missing Content-Length is a framing error.
        let mut reader = io::Cursor::new(b"X-Test: 1\r\n\r\n{}".to_vec());
        assert!(read_message(&mut reader).is_err());
    }

    #[test]
    fn utf16_position_conversion() {
        let line = "aé😀b";
        assert_eq!(utf16_to_char_idx(line, 0), 0);
        assert_eq!(utf16_to_char_idx(line, 2), 2); // a(1) é(1) -> char 2 is 😀
        assert_eq!(char_idx_to_utf16(line, 3), 4); // 😀 takes 2 units
        assert_eq!(char_idx_to_utf16(line, 4), 5);
    }

    #[test]
    fn string_comment_context() {
        let src = "let a = \"text {hero.hp} more\" // comment\nlet b = 1 /* block */ + 2\n";
        let at = |needle: &str| src.find(needle).unwrap();
        assert!(in_string_or_comment(src, at("text")));
        assert!(!in_string_or_comment(src, at("hero")));
        assert!(in_string_or_comment(src, at("more")));
        assert!(in_string_or_comment(src, at("comment")));
        assert!(!in_string_or_comment(src, at("let b")));
        assert!(in_string_or_comment(src, at("block")));
        assert!(!in_string_or_comment(src, at("+ 2")));
    }

    #[test]
    fn dot_chain_detection() {
        assert_eq!(dot_chain("let x = math.ma"), Some(vec!["math".to_string()]));
        assert_eq!(dot_chain("greeter."), Some(vec!["greeter".to_string()]));
        assert_eq!(
            dot_chain("std.math."),
            Some(vec!["std".to_string(), "math".to_string()])
        );
        assert_eq!(dot_chain("let x = 1"), None);
        assert_eq!(dot_chain("for i in 0..10"), None);
        assert_eq!(dot_chain("let x = 1."), None);
    }

    #[test]
    fn uri_path_round_trip() {
        let uri = "file:///home/user/my%20proj/main.bone";
        let path = uri_to_path(uri).unwrap();
        assert_eq!(path, PathBuf::from("/home/user/my proj/main.bone"));
        assert_eq!(path_to_uri(&path), uri);
        assert!(uri_to_path("untitled:Untitled-1").is_none());
    }
}
