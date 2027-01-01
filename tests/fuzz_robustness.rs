// Fuzz robustness (review finding 8): deterministic seeded fuzzing of
// the lexer, parser, checker, and formatter. No new dependencies: a
// small xorshift PRNG in this file drives random, mutated, truncated,
// and structured-deep inputs. Every input must produce Ok or a
// diagnostic — never a panic, abort, or hang. (Before the depth
// guard, 5000 nested parentheses aborted the compiler with SIGABRT,
// and a literal NUL byte silently truncated the rest of the file.)
//
// The frontend modules are included directly because the crate is
// binary-only (no lib target); crate:: paths resolve to this test
// crate root, exactly as they resolve to main.rs in the binary.
#![allow(dead_code)]

#[path = "../src/diag.rs"]
mod diag;
#[path = "../src/ast.rs"]
mod ast;
#[path = "../src/lexer.rs"]
mod lexer;
#[path = "../src/parser.rs"]
mod parser;
#[path = "../src/checker.rs"]
mod checker;
#[path = "../src/checker_expr.rs"]
mod checker_expr;
#[path = "../src/stdlib.rs"]
mod stdlib;
#[path = "../src/fmt.rs"]
mod fmt;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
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

fn seeds() -> Vec<String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for dir in ["examples", "selfhost/corpus", "selfhost"] {
        if let Ok(entries) = std::fs::read_dir(root.join(dir)) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|e| e == "bone").unwrap_or(false))
                .collect();
            paths.sort();
            for p in paths {
                if let Ok(src) = std::fs::read_to_string(&p) {
                    out.push(src);
                }
            }
        }
    }
    assert!(out.len() >= 30, "seed corpus too small: {}", out.len());
    out
}

const FRAGMENTS: &[&str] = &[
    "fn main():\n    ", "let x = ", "println(", ")", "(", "[", "]", "{", "}", "if true:\n        ",
    "else:\n        ", "match x:\n        _:\n            ", "\"str {x} ,\"", "'c'", "','", "r\"raw,\"",
    "// comment,here\n    ", "/* block,comment */ ", "/* unterminated", "\"unterminated", "'\\''",
    "1 + 2 * 3", "x.a.b", "Vec<Vec<Int>>", "-> Int", ":", ",", ".", "..", "..=", "?", "!", "-",
    "9223372036854775807", "1e999", "0x", "\\u{110000}", "\t", "    ", "\n", "\0", "\u{feff}",
    "import std.math\n", "struct P:\n    x: Int\n", "enum E:\n    A\n    B(Int)\n", "|x| x + 1",
    "unsafe:\n        ", "asm!(\"nop\")", "comptime:\n        ", "#[test]\n", "é", "🦴", ";", "@",
];

fn gen_random_fragments(rng: &mut Rng) -> String {
    let n = 1 + rng.below(40);
    let mut s = String::new();
    for _ in 0..n {
        s.push_str(rng.pick(FRAGMENTS));
    }
    s
}

fn gen_random_bytes(rng: &mut Rng) -> String {
    let n = rng.below(512);
    let bytes: Vec<u8> = (0..n).map(|_| (rng.next() % 256) as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn gen_mutated(rng: &mut Rng, seeds: &[String]) -> String {
    let seed = rng.pick(seeds);
    // Cap size so checker runs stay fast; keep a char boundary.
    let mut chars: Vec<char> = seed.chars().take(6000).collect();
    let edits = 1 + rng.below(24);
    for _ in 0..edits {
        if chars.is_empty() {
            break;
        }
        let pos = rng.below(chars.len());
        match rng.below(5) {
            0 => chars[pos] = *rng.pick(&['(', ')', '[', ']', '{', '}', '"', '\'', ':', ',', '.', '\n', '\t', '\0', 'x', '1', '/', '*', '<', '>']),
            1 => chars.insert(pos, *rng.pick(&['(', '"', '\n', ' ', 'x', ',', ':'])),
            2 => {
                chars.remove(pos);
            }
            3 => chars.truncate(pos),
            _ => {
                // splice in a fragment from another seed
                let other: Vec<char> = rng.pick(seeds).chars().take(200).collect();
                if !other.is_empty() {
                    let start = rng.below(other.len());
                    let len = rng.below(60).min(other.len() - start);
                    for (i, c) in other[start..start + len].iter().enumerate() {
                        chars.insert((pos + i).min(chars.len()), *c);
                    }
                }
            }
        }
    }
    chars.into_iter().collect()
}

fn gen_deep(rng: &mut Rng) -> String {
    let n = [10usize, 100, 200, 255, 256, 300, 1000, 5000][rng.below(8)];
    match rng.below(12) {
        0 => format!("fn main():\n    println({}1{})\n", "(".repeat(n), ")".repeat(n)),
        1 => format!("fn main():\n    println({}1)\n", "-".repeat(n)),
        2 => format!("fn main():\n    println({}1)\n", "1+".repeat(n)),
        3 => format!("fn main():\n    println(x{})\n", ".a".repeat(n)),
        4 => format!("fn main():\n    let x = {}1{}\n    println(1)\n", "[".repeat(n), "]".repeat(n)),
        5 => {
            let mut s = String::from("fn main():\n");
            for i in 0..n.min(600) {
                s.push_str(&"    ".repeat(i + 1));
                s.push_str("if true:\n");
            }
            s.push_str(&"    ".repeat(n.min(600) + 1));
            s.push_str("println(1)\n");
            s
        }
        6 => format!("fn f(x: {}Int{}):\n    println(1)\nfn main():\n    println(1)\n", "Vec<".repeat(n), ">".repeat(n)),
        7 => format!("fn main():\n    let {}x{} = 1\n    println(x)\n", "(".repeat(n), ")".repeat(n)),
        8 => format!("fn main():\n    println({}2)\n", "1 if true else ".repeat(n)),
        9 => format!("fn main():\n    let f = {}1\n    println(1)\n", "|| ".repeat(n)),
        10 => format!("fn main():\n    println({}1{})\n", "f(".repeat(n), ")".repeat(n)),
        _ => format!("fn main():\n    println(\"{}\")\n", "{x}".repeat(n)),
    }
}

/// Feed one input through lex/parse/check/fmt. Panics are caught by
/// the caller and reported as failures with the input attached.
fn exercise(src: &str) {
    let _ = lexer::lex(src, "fuzz.bone");
    if let Ok(program) = parser::parse(src, "fuzz.bone") {
        let _ = checker::check(&program);
    }
    let once = fmt::format_source(src);
    let twice = fmt::format_source(&once);
    assert_eq!(once, twice, "fmt not idempotent on input: {:?}", &src[..src.len().min(400)]);
}

#[test]
fn fuzz_frontend_no_panic_no_hang() {
    // Big stack, mirroring the CLI main thread, so the depth guard —
    // not the test harness stack size — is what bounds recursion.
    let handle = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let seeds = seeds();
            let mut rng = Rng(0xB0E5_2027_0101);
            // BONE_FUZZ_ITERS raises the count for a longer local run.
            let iterations: usize = std::env::var("BONE_FUZZ_ITERS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(4000);
            for i in 0..iterations {
                let src = match i % 4 {
                    0 => gen_random_fragments(&mut rng),
                    1 => gen_mutated(&mut rng, &seeds),
                    2 => gen_deep(&mut rng),
                    _ => gen_random_bytes(&mut rng),
                };
                let result = std::panic::catch_unwind(|| exercise(&src));
                if result.is_err() {
                    panic!(
                        "fuzz iteration {} panicked on input:\n{:?}",
                        i,
                        &src[..src.len().min(2000)]
                    );
                }
            }
            iterations
        })
        .unwrap();
    let iterations = handle.join().unwrap();
    assert!(iterations >= 2000);
}

#[test]
fn deep_nesting_is_diagnostic_not_crash() {
    // Big stack like the CLI main thread (debug frames are large;
    // the 2 MiB test-thread default is not what the compiler runs on).
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(deep_nesting_inner)
        .unwrap()
        .join()
        .unwrap();
}

fn deep_nesting_inner() {
    let cases: Vec<String> = vec![
        format!("fn main():\n    println({}1{})\n", "(".repeat(5000), ")".repeat(5000)),
        format!("fn main():\n    println({}1)\n", "-".repeat(5000)),
        format!("fn main():\n    println({}1)\n", "1+".repeat(20000)),
        format!("fn main():\n    println(x{})\n", ".a".repeat(20000)),
        format!("fn main():\n    let x = {}1{}\n    println(1)\n", "[".repeat(5000), "]".repeat(5000)),
        format!("fn f(x: {}Int{}):\n    println(1)\n", "Vec<".repeat(2000), ">".repeat(2000)),
        format!("fn main():\n    let {}x{} = 1\n    println(x)\n", "(".repeat(2000), ")".repeat(2000)),
    ];
    for src in &cases {
        let err = parser::parse(src, "deep.bone").unwrap_err();
        assert_eq!(err.code, "E2007", "{}", err);
    }
    // Moderate nesting still parses and checks.
    let ok = format!("fn main():\n    println({}1{})\n", "(".repeat(50), ")".repeat(50));
    let program = parser::parse(&ok, "ok.bone").unwrap();
    checker::check(&program).unwrap();
}

#[test]
fn nul_byte_is_error_not_silent_truncation() {
    for src in [
        "fn main():\n    println(1)\0 garbage (((\n",
        "\0fn main():\n    println(1)\n",
        "fn main():\n    // comment\0\n    println(1)\n",
    ] {
        let err = parser::parse(src, "nul.bone").unwrap_err();
        assert_eq!(err.code, "E1007", "{}", err);
    }
}

// ---- CLI-level: exit codes must be sane (0/1), never a signal ----

fn run_cli(args: &[&str], file_bytes: &[u8]) -> (Option<i32>, String) {
    let dir = std::env::temp_dir().join(format!("bone_fuzz_{}_{}", std::process::id(), args.join("_")));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, file_bytes).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bone"));
    cmd.args(args).arg(&file).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let start = Instant::now();
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break s,
            None => {
                if start.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    panic!("bone {:?} hung on input {:?}", args, &file_bytes[..file_bytes.len().min(200)]);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let mut stderr = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut stderr);
    }
    let _ = std::fs::remove_dir_all(&dir);
    (status.code(), stderr)
}

#[test]
fn cli_invalid_utf8_and_nul_and_deep_exit_1_not_signal() {
    let (code, stderr) = run_cli(&["check"], b"fn main():\n    println(\"\xff\xfe\")\n");
    assert_eq!(code, Some(1), "stderr: {}", stderr);
    assert!(stderr.contains("UTF-8"), "{}", stderr);

    let (code, stderr) = run_cli(&["check"], b"fn main():\n    println(1)\x00 garbage\n");
    assert_eq!(code, Some(1), "stderr: {}", stderr);
    assert!(stderr.contains("E1007"), "{}", stderr);

    let deep = format!("fn main():\n    println({}1{})\n", "(".repeat(5000), ")".repeat(5000));
    let (code, stderr) = run_cli(&["check"], deep.as_bytes());
    assert_eq!(code, Some(1), "stderr: {}", stderr);
    assert!(stderr.contains("E2007"), "{}", stderr);

    // fmt on garbage must not crash either.
    let (code, _) = run_cli(&["fmt"], b"\xff\xfe not bone (((");
    assert_eq!(code, Some(1));
    let mut f = std::io::sink();
    let _ = f.write_all(b"");
}
