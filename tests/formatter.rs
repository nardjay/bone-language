// Formatter safety (review finding 6): idempotence over the whole
// corpus, literal/comment preservation, malformed-input safety, and
// semantic preservation (formatted program runs identically).
// The formatter must never silently damage valid source.
#![allow(dead_code)]

#[path = "../src/fmt.rs"]
mod fmt;

use std::path::PathBuf;
use std::process::Command;

fn corpus() -> Vec<(PathBuf, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for dir in ["examples", "selfhost/corpus", "selfhost"] {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(root.join(dir))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "bone").unwrap_or(false))
            .collect();
        paths.sort();
        for p in paths {
            let src = std::fs::read_to_string(&p).unwrap();
            out.push((p, src));
        }
    }
    assert!(out.len() >= 30, "corpus too small: {}", out.len());
    out
}

#[test]
fn idempotent_on_entire_corpus() {
    for (path, src) in corpus() {
        let once = fmt::format_source(&src);
        let twice = fmt::format_source(&once);
        assert_eq!(once, twice, "fmt not idempotent on {}", path.display());
    }
}

#[test]
fn literals_and_comments_preserved() {
    // Each case: (input, substring that must survive verbatim).
    // Regression cases marked: fmt used to rewrite these.
    let cases: &[(&str, &str)] = &[
        // tab inside a string literal (was expanded to 4 spaces)
        ("fn main():\n    println(\"a\tb\")\n", "\"a\tb\""),
        // block-comment interior: indent, commas, blank lines
        (
            "fn main():\n    /* line1\n       indented,keep\n\n\n    */\n    println(1)\n",
            "       indented,keep\n\n\n    */",
        ),
        // inline block comment with comma and tab
        ("fn main():\n    let x = 1 /* a,b\tc */ + 2\n", "/* a,b\tc */"),
        // nested block comment
        (
            "fn main():\n    /* outer /* inner,keep */ still,comment\n       tail */\n    println(1)\n",
            "       tail */",
        ),
        // line comment content
        ("fn main():\n    // don't,panic\there\n    println(1)\n", "// don't,panic\there"),
        // string with comma, slashes, apostrophe
        ("fn main():\n    println(\"don't http://x,y\")\n", "\"don't http://x,y\""),
        // char literals that look like syntax
        ("fn main():\n    let a = ','\n    let b = '\"'\n    let c = '/'\n", "','"),
        ("fn main():\n    let a = ','\n    let b = '\"'\n    let c = '/'\n", "'\"'"),
        // raw string: backslash is literal, quote ends it
        ("fn main():\n    let s = r\"a,b\\\"\n    println(s)\n", "r\"a,b\\\""),
        // interpolation braces and commas inside string
        ("fn main():\n    let x = 1\n    println(\"a,b {x} c,d\")\n", "\"a,b {x} c,d\""),
        // trailing spaces inside a string before the closing quote
        ("fn main():\n    println(\"a  \")\n", "\"a  \""),
    ];
    for (src, needle) in cases {
        let out = fmt::format_source(src);
        assert!(out.contains(needle), "fmt damaged {:?}:\n{}", needle, out);
        assert_eq!(out, fmt::format_source(&out), "not idempotent: {:?}", src);
    }
}

#[test]
fn malformed_input_never_panics_and_is_idempotent() {
    // fmt is line-based and does not parse, so malformed input is
    // normalized, not rejected — but it must converge in one pass
    // and never crash, whatever bytes (as text) it is given.
    let cases = [
        "",
        "\n\n\n",
        "((((",
        "\"unterminated",
        "'unterminated",
        "/* unterminated\n   block,comment\n",
        "fn main(:\n\t\tprintln(1)\n",
        ",,,\t,,,\n",
        "\0\0\0\n",
        "🦴🦴🦴\n",
        "import z\nimport a\nimport m\n",
        "let x = [1,\t2,\t\t3]\n",
    ];
    for src in cases {
        let once = fmt::format_source(src);
        assert_eq!(once, fmt::format_source(&once), "not idempotent on {:?}", src);
    }
}

fn run_bone(args: &[&str], file: &PathBuf, dir: &PathBuf) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bone"))
        .args(args)
        .arg(file)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn formatted_program_runs_identically() {
    // Semantic preservation end-to-end, including the tab-in-string
    // regression: output must be byte-identical before and after fmt.
    let src = "import std.math\nimport std.file\n\nfn main():\n    println(\"a\tb,c\")\n    /* keep,me\n       as,is */\n    let xs = [1,2,  3]\n    println(xs)\n";
    let dir = std::env::temp_dir().join(format!("bone_fmt_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let (code, before, stderr) = run_bone(&["run"], &file, &dir);
    assert_eq!(code, 0, "{}", stderr);
    let (code, _, stderr) = run_bone(&["fmt"], &file, &dir);
    assert_eq!(code, 0, "{}", stderr);
    let formatted = std::fs::read_to_string(&file).unwrap();
    assert!(formatted.contains("\"a\tb,c\""), "{:?}", formatted);
    assert!(formatted.contains("       as,is */"), "{:?}", formatted);
    let (code, after, stderr) = run_bone(&["run"], &file, &dir);
    assert_eq!(code, 0, "{}", stderr);
    assert_eq!(before, after);
    // --check passes after formatting.
    let (code, _, _) = run_bone(&["fmt", "--check"], &file, &dir);
    assert_eq!(code, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn formatted_examples_still_check() {
    // Every example that checks before fmt must check after fmt.
    // (Copied into a temp dir with the whole examples folder so
    // module imports resolve the same way.)
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("bone_fmt_examples_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut checked = 0;
    for entry in std::fs::read_dir(root.join("examples")).unwrap().flatten() {
        let path = entry.path();
        if path.extension().map(|e| e != "bone").unwrap_or(true) {
            continue;
        }
        let dest = dir.join(path.file_name().unwrap());
        std::fs::copy(&path, &dest).unwrap();
    }
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let file = entry.path();
        let (before, _, _) = run_bone(&["check"], &file, &dir);
        let (code, _, stderr) = run_bone(&["fmt"], &file, &dir);
        assert_eq!(code, 0, "fmt {}: {}", file.display(), stderr);
        let (after, _, stderr) = run_bone(&["check"], &file, &dir);
        assert_eq!(
            before, after,
            "fmt changed check result for {}: {}",
            file.display(),
            stderr
        );
        checked += 1;
    }
    assert!(checked >= 8);
    let _ = std::fs::remove_dir_all(&dir);
}
