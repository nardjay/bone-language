// Error-message quality tests (v0.4.1): source snippets with caret
// underlines, did-you-mean suggestions, multi-error `bone check`,
// JSON suggestion field, and panic locations (file:line:column).
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bone() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

struct Output {
    stdout: String,
    stderr: String,
    code: i32,
}

fn invoke(args: &[&str], src: &str) -> Output {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("bone_err_test_{}_{}", std::process::id(), n));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(bone())
        .args(args)
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

#[test]
fn unknown_name_snippet_and_did_you_mean() {
    let out = invoke(
        &["check"],
        "fn main():\n    let hero = 10\n    println(hreo)\n",
    );
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("error[E3101]: unknown name 'hreo'"), "{}", out.stderr);
    assert!(out.stderr.contains("3 |     println(hreo)"), "{}", out.stderr);
    assert!(out.stderr.contains("^^^^"), "{}", out.stderr);
    assert!(out.stderr.contains("hint: did you mean 'hero'?"), "{}", out.stderr);
}

#[test]
fn no_suggestion_when_nothing_close() {
    let out = invoke(&["check"], "fn main():\n    println(zzzzqq)\n");
    assert_eq!(out.code, 1);
    assert!(!out.stderr.contains("did you mean"), "{}", out.stderr);
}

#[test]
fn field_and_method_suggestions() {
    let out = invoke(
        &["check"],
        "struct Player:\n    hp: Int\nfn main():\n    let p = Player(hp=10)\n    println(p.hq)\n",
    );
    assert!(out.stderr.contains("did you mean 'hp'?"), "{}", out.stderr);
    let out = invoke(
        &["check"],
        "fn main():\n    let mut xs = [1, 2]\n    xs.psuh(3)\n",
    );
    assert!(out.stderr.contains("did you mean 'push'?"), "{}", out.stderr);
}

#[test]
fn check_reports_multiple_errors() {
    let out = invoke(
        &["check"],
        "fn main():\n    let hero = 10\n    println(hreo)\n    let hp: Int = \"full\"\n    println(hero)\n",
    );
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("E3101"), "{}", out.stderr);
    assert!(out.stderr.contains("E3001"), "{}", out.stderr);
    assert!(out.stderr.contains("2 errors found"), "{}", out.stderr);
}

#[test]
fn check_json_has_suggestion_field() {
    let out = invoke(
        &["check", "--json"],
        "fn main():\n    let hero = 10\n    println(hreo)\n",
    );
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("\"suggestion\":\"hero\""), "{}", out.stdout);
    assert!(out.stdout.contains("\"ok\":false"), "{}", out.stdout);
}

#[test]
fn index_panic_has_location() {
    let out = invoke(
        &["run"],
        "fn main():\n    let mut xs = [1, 2]\n    println(xs[5])\n",
    );
    assert_eq!(out.code, 101);
    assert!(
        out.stderr.contains("panic: index out of bounds: index 5, length 2 at "),
        "{}",
        out.stderr
    );
    assert!(out.stderr.contains("main.bone:3:"), "{}", out.stderr);
}

#[test]
fn user_and_overflow_panics_have_column() {
    let out = invoke(&["run"], "fn main():\n    panic(\"boom\")\n");
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("panic: boom at "), "{}", out.stderr);
    assert!(out.stderr.contains("main.bone:2:"), "{}", out.stderr);
    let out = invoke(
        &["run"],
        "fn main():\n    let x = 9223372036854775807\n    println(x + 1)\n",
    );
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("integer overflow"), "{}", out.stderr);
    assert!(out.stderr.contains("main.bone:3:"), "{}", out.stderr);
}
