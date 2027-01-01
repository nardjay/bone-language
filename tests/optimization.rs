// Optimization regression tests: default-release builds, the inline
// depth guard, proof-based overflow/bounds elision, inline Vec
// access, Vec.with_capacity, and small-function inlining.
//
// The safety contract under test: every check that cannot be proven
// away still panics with the same message and exit code 101.
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bone() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("bone_opt_test_{}_{}", std::process::id(), n));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Output {
    stdout: String,
    stderr: String,
    code: i32,
}

fn run_src(src: &str) -> Output {
    run_src_flags(src, &[])
}

fn run_src_flags(src: &str, flags: &[&str]) -> Output {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(bone())
        .arg("run")
        .args(flags)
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

fn build_src(src: &str, flags: &[&str]) -> Vec<u8> {
    // Fixed directory: the source path is embedded in the binary,
    // so byte comparisons need the same path for every build.
    let dir = std::env::temp_dir().join(format!("bone_opt_build_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    let exe = dir.join("out");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(bone())
        .arg("build")
        .args(flags)
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "build {:?} failed: {}",
        flags,
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read(&exe).unwrap()
}

fn assert_panics(src: &str, needle: &str) {
    let out = run_src(src);
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stderr.contains(needle),
        "stderr {:?} should contain {:?}",
        out.stderr,
        needle
    );
}

fn assert_runs(src: &str, expected: &str) {
    let out = run_src(src);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), expected);
}

// ---- (1) default release, --debug opt-none, --release accepted ----

#[test]
fn default_build_is_release_and_debug_differs() {
    // A small helper that release inlines and debug does not.
    let src = "fn inc(x: Int) -> Int:\n    return x + 1\n\nfn main():\n    println(inc(41))\n";
    let default = build_src(src, &[]);
    let release = build_src(src, &["--release"]);
    let debug = build_src(src, &["--debug"]);
    assert_eq!(default, release, "default build must be the release build");
    assert_ne!(default, debug, "--debug must produce the unoptimized build");
    // Last flag wins, both orders accepted.
    assert_eq!(build_src(src, &["--debug", "--release"]), release);
    assert_eq!(build_src(src, &["--release", "--debug"]), debug);
}

#[test]
fn run_default_debug_release_all_work() {
    let src = "fn fib(n: Int) -> Int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\n\nfn main():\n    println(fib(20))\n";
    for flags in [&[][..], &["--debug"][..], &["--release"][..]] {
        let out = run_src_flags(src, flags);
        assert_eq!(out.code, 0, "flags {:?} stderr: {}", flags, out.stderr);
        assert_eq!(out.stdout.trim(), "6765");
    }
}

#[test]
fn help_documents_default_optimized() {
    let out = Command::new(bone()).arg("--help").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("--release|--debug"), "help: {}", text);
    assert!(text.contains("optimized by default"), "help: {}", text);
}

// ---- (2) depth guard: inline counter, elision, per-thread ----

#[test]
fn deep_recursion_still_panics_cleanly() {
    assert_panics(
        "fn dive(n: Int) -> Int:\n    return dive(n + 1)\n\nfn main():\n    println(dive(0))\n",
        "stack overflow: recursion too deep",
    );
}

#[test]
fn mutual_recursion_still_panics_cleanly() {
    assert_panics(
        "fn ping(n: Int) -> Int:\n    return pong(n + 1)\n\nfn pong(n: Int) -> Int:\n    return ping(n + 1)\n\nfn main():\n    println(ping(0))\n",
        "recursion too deep",
    );
}

#[test]
fn recursion_through_closure_still_panics_cleanly() {
    assert_panics(
        "fn dive(n: Int) -> Int:\n    let f = |x| dive(x + 1)\n    return f(n)\n\nfn main():\n    println(dive(0))\n",
        "recursion too deep",
    );
}

#[test]
fn moderate_and_nonrecursive_calls_work() {
    assert_runs(
        "fn sum(n: Int) -> Int:\n    if n == 0:\n        return 0\n    return n + sum(n - 1)\n\nfn twice(x: Int) -> Int:\n    return x * 2\n\nfn main():\n    println(sum(5000))\n    println(twice(twice(twice(3))))\n",
        "12502500\n24",
    );
}

#[test]
fn depth_guard_is_per_thread_after_spawn() {
    // Four threads each recursing 4000 deep: a shared counter would
    // sum past the 10000 limit and panic.
    assert_runs(
        r#"
import std.thread

fn dive(n: Int) -> Int:
    if n == 0:
        return 0
    return dive(n - 1) + 1

fn worker(ch: Channel<Int>):
    thread.send(ch, dive(4000))

fn main():
    let ch: Channel<Int> = thread.channel()
    let mut threads: Vec<Thread> = []
    for _ in 0..4:
        threads.push(thread.spawn(|| worker(ch)))
    let mut total = 0
    for _ in 0..4:
        total += thread.recv(ch)
    for t in threads:
        thread.join(t)
    println(total)
"#,
        "16000",
    );
}

#[test]
fn spawn_from_deep_recursion_syncs_counter() {
    // Spawning at depth ~2000 hands the inline counter to the
    // runtime; the worker recurses on its own stack and the main
    // thread unwinds through the runtime path afterwards.
    assert_runs(
        r#"
import std.thread

fn dive(n: Int) -> Int:
    if n == 0:
        return 0
    return dive(n - 1) + 1

fn spawn_at(n: Int, ch: Channel<Int>) -> Int:
    if n == 0:
        let t = thread.spawn(|| thread.send(ch, dive(3000)))
        thread.join(t)
        return thread.recv(ch)
    return spawn_at(n - 1, ch) + 1

fn main():
    let ch: Channel<Int> = thread.channel()
    println(spawn_at(2000, ch))
    println(dive(100))
"#,
        "5000\n100",
    );
}

// ---- (3) overflow: elision only when proven, panics preserved ----

#[test]
fn overflow_panics_preserved() {
    assert_panics(
        "fn main():\n    let x = 9223372036854775807\n    println(x + 1)\n",
        "integer overflow in +",
    );
    assert_panics(
        "fn main():\n    let x = -9223372036854775807 - 1\n    println(x - 1)\n",
        "integer overflow in -",
    );
    assert_panics(
        "fn main():\n    let x = 3037000500\n    println(x * x)\n",
        "integer overflow in *",
    );
    assert_panics(
        "fn main():\n    let x = -9223372036854775807 - 1\n    println(-x)\n",
        "integer overflow in negation",
    );
}

#[test]
fn loop_accumulator_overflow_still_panics() {
    // Regression: a pre-loop let-fact must not elide the check
    // inside the loop, where the accumulator changes every round.
    assert_panics(
        "fn main():\n    let mut sum = 9223372036854775800\n    for i in 0..100:\n        sum = sum + i\n    println(sum)\n",
        "integer overflow in +",
    );
    assert_panics(
        "fn main():\n    let mut x = 9223372036854775807\n    let mut i = 0\n    while i < 3:\n        x = x + 1\n        i += 1\n    println(x)\n",
        "integer overflow in +",
    );
}

#[test]
fn div_and_shift_panics_preserved() {
    assert_panics(
        "fn main():\n    let y = 0\n    println(10 / y)\n",
        "division by zero",
    );
    assert_panics(
        "fn main():\n    let x = -9223372036854775807 - 1\n    let y = -1\n    println(x / y)\n",
        "integer overflow in division",
    );
    assert_panics(
        "fn main():\n    let s = 64\n    println(1 << s)\n",
        "shift amount out of range",
    );
}

#[test]
fn proven_arithmetic_runs() {
    // Guard fact (n >= 2), bounded index math, proven divisor/shift.
    assert_runs(
        "fn fib(n: Int) -> Int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\n\nfn main():\n    let n = 256\n    let mut total = 0\n    for i in 0..n:\n        for j in 0..n:\n            total += (i * n + j) % 7\n    println(fib(15))\n    println(total)\n    println(100 / 7)\n    println(1 << 10)\n",
        "610\n196603\n14\n1024",
    );
}

// ---- (4) bounds: inline checks, proven-loop elision ----

#[test]
fn bounds_panics_preserved() {
    assert_panics(
        "fn main():\n    let v = [1, 2, 3]\n    println(v[10])\n",
        "index out of bounds: index 10, length 3",
    );
    assert_panics(
        "fn main():\n    let v = [1, 2, 3]\n    let i = -1\n    println(v[i])\n",
        "index out of bounds: index -1, length 3",
    );
    assert_panics(
        "fn main():\n    let mut v = [1, 2, 3]\n    v[5] = 9\n    println(v)\n",
        "index out of bounds: index 5, length 3",
    );
}

#[test]
fn proven_index_loop_and_matmul_pattern() {
    assert_runs(
        r#"
fn main():
    let n = 32
    let mut a: Vec<Int> = []
    let mut b: Vec<Int> = []
    for i in 0..n * n:
        a.push(i % 7)
        b.push(i % 5)
    let mut c: Vec<Int> = []
    for i in 0..n * n:
        c.push(0)
    for i in 0..n:
        for k in 0..n:
            let aik = a[i * n + k]
            for j in 0..n:
                c[i * n + j] = c[i * n + j] + aik * b[k * n + j]
    let mut sum = 0
    for i in 0..c.len():
        sum += c[i]
    println(c[0])
    println(sum)
"#,
        "171\n196097",
    );
}

#[test]
fn shrinking_vec_in_index_loop_still_panics() {
    // The length is not stable in the body, so the bounds check
    // must stay and fire when the vec shrinks under the index.
    assert_panics(
        "fn main():\n    let mut v = [1, 2, 3]\n    for i in 0..v.len():\n        println(v[i])\n        v.pop()\n",
        "index out of bounds",
    );
}

// ---- (8) inline Vec push / with_capacity ----

#[test]
fn vec_push_growth_and_access() {
    assert_runs(
        r#"
fn main():
    let mut v: Vec<Int> = []
    for i in 0..1000:
        v.push(i)
    println(v.len())
    println(v[0] + v[999])
    println(v.first().unwrap())
    println(v.last().unwrap())
    println(v.get(1000).unwrap_or(-1))
    v.set(0, 42)
    println(v[0])
    let mut sum = 0
    for x in v:
        sum += x
    println(sum)
"#,
        "1000\n999\n0\n999\n-1\n42\n499542",
    );
}

#[test]
fn vec_with_capacity_forms() {
    assert_runs(
        r#"
import std.list

fn main():
    let mut a: Vec<Int> = Vec.with_capacity(128)
    println(a.len())
    println(a.capacity() >= 128)
    for i in 0..128:
        a.push(i * 2)
    println(a.len())
    println(a[127])
    let mut b: Vec<String> = list.with_capacity(4)
    b.push("bone")
    println(b[0])
    let mut c: Vec<Int> = []
    c.reserve(64)
    println(c.capacity() >= 64)
    c.push(7)
    println(c[0])
"#,
        "0\ntrue\n128\n254\nbone\ntrue\n7",
    );
}

// ---- (9) small-function inlining ----

#[test]
fn small_fn_inlining_semantics() {
    // Argument side effects happen exactly once, nested inlining
    // works, methods inline, and recursion is untouched.
    assert_runs(
        r#"
struct Point:
    x: Int
    y: Int

impl Point:
    fn sum(self) -> Int:
        return self.x + self.y

fn inc(x: Int) -> Int:
    return x + 1

fn double_inc(x: Int) -> Int:
    return inc(inc(x))

fn pick(a: Int, b: Int) -> Int:
    return a * 10 + b

fn main():
    let mut v: Vec<Int> = []
    let p = Point(x=3, y=4)
    println(p.sum())
    println(double_inc(40))
    println(pick(1, 2))
    println(inc(v.len()))
    v.push(inc(1))
    println(v[0])
"#,
        "7\n42\n12\n1\n2",
    );
}

#[test]
fn inlined_fn_still_panics_on_overflow() {
    assert_panics(
        "fn inc(x: Int) -> Int:\n    return x + 1\n\nfn main():\n    let x = 9223372036854775807\n    println(inc(x))\n",
        "integer overflow in +",
    );
}
