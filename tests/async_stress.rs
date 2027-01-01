// Bone async stress tests (audit F-05): task-cap behaviour, panic
// propagation, timeout/select losers, ordering guarantees, and many
// concurrent tasks. Documented model (docs/SYNTAX.md, LANGUAGE.md):
// thread-per-task, max 511 live tasks, no cancellation (timeout and
// select losers keep running), a task panic exits the process.
// Each test compiles and runs a real .bone program in a subprocess,
// so a process-exiting panic is observed, not suffered.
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

fn run_src(src: &str) -> Output {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone_async_stress_test_{}_{}",
        std::process::id(),
        n
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(bone())
        .arg("run")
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

macro_rules! run_test {
    ($name:ident, $src:expr, $expected:expr) => {
        #[test]
        fn $name() {
            let out = run_src($src);
            assert_eq!(out.code, 0, "stderr: {}", out.stderr);
            assert_eq!(out.stdout.trim(), $expected);
        }
    };
}

// Exactly at the documented cap: 511 live tasks all complete.
// (async.spawn + thread.sleep_ms keeps it one thread per task;
// an async fn awaiting async.sleep_ms would use two.)
run_test!(
    cap_511_live_tasks_all_complete,
    r#"
import std.async
import std.thread

fn nap(n: Int) -> Int:
    thread.sleep_ms(100)
    return n

fn main():
    let mut futures: Vec<Future<Int>> = []
    for n in 0..511:
        futures.push(async.spawn(|| nap(n)))
    let values = async.join_all(futures)
    let mut total = 0
    for v in values:
        total += v
    println(values.len())
    println(total)
"#,
    "511\n130305"
);

// One past the cap: clean panic (exit 101, clear message), not a
// hang, crash signal, or silent drop. The 511 sleepers are still
// live when the 512th spawn is attempted.
#[test]
fn cap_512th_live_task_panics_cleanly() {
    let out = run_src(
        r#"
import std.async
import std.thread

fn nap(n: Int) -> Int:
    thread.sleep_ms(3000)
    return n

fn main():
    let mut futures: Vec<Future<Int>> = []
    for n in 0..512:
        futures.push(async.spawn(|| nap(n)))
    println("all spawned")
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stderr.contains("too many live threads (max 511)"),
        "stderr: {}",
        out.stderr
    );
    assert!(!out.stdout.contains("all spawned"), "stdout: {}", out.stdout);
}

// The cap counts live tasks, not cumulative spawns: after a batch
// completes, another large batch can spawn.
run_test!(
    cap_slots_are_freed_after_completion,
    r#"
import std.async
import std.thread

fn nap(n: Int) -> Int:
    thread.sleep_ms(30)
    return n

fn batch() -> Int:
    let mut futures: Vec<Future<Int>> = []
    for n in 0..300:
        futures.push(async.spawn(|| nap(n)))
    let mut total = 0
    for v in async.join_all(futures):
        total += v
    return total

fn main():
    println(batch())
    println(batch())
"#,
    "44850\n44850"
);

// A panic inside a task exits the whole process (documented):
// code after the await never runs.
#[test]
fn task_panic_exits_process() {
    let out = run_src(
        r#"
import std.async

async fn boom() -> Int:
    await async.sleep_ms(10)
    panic("task exploded")

fn main():
    println("before")
    println(async.block_on(boom()))
    println("after")
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(out.stdout.contains("before"), "stdout: {}", out.stdout);
    assert!(!out.stdout.contains("after"), "stdout: {}", out.stdout);
    assert!(out.stderr.contains("panic: task exploded"), "stderr: {}", out.stderr);
}

// Same through nesting: an inner task's panic, awaited by an outer
// task, still exits the process rather than becoming a value.
#[test]
fn nested_task_panic_exits_process() {
    let out = run_src(
        r#"
import std.async

async fn inner() -> Int:
    await async.sleep_ms(10)
    panic("inner exploded")

async fn outer() -> Int:
    let v = await inner()
    return v + 1

fn main():
    println(async.block_on(outer()))
    println("after")
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(!out.stdout.contains("after"), "stdout: {}", out.stdout);
    assert!(out.stderr.contains("panic: inner exploded"), "stderr: {}", out.stderr);
}

// Runtime panics (not just explicit panic()) in a task behave the
// same: index out of bounds exits with the usual message.
#[test]
fn runtime_panic_in_task_exits_process() {
    let out = run_src(
        r#"
import std.async

async fn oob() -> Int:
    await async.sleep_ms(10)
    let xs = [1, 2, 3]
    return xs[10]

fn main():
    println(async.block_on(oob()))
    println("after")
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(!out.stdout.contains("after"), "stdout: {}", out.stdout);
    assert!(out.stderr.contains("index out of bounds"), "stderr: {}", out.stderr);
}

// No cancellation: a future that loses a timeout keeps running,
// its side effect lands, and awaiting it later yields its value.
run_test!(
    timeout_loser_keeps_running_and_completes,
    r#"
import std.async
import std.thread

async fn slow(a: Atomic) -> Int:
    await async.sleep_ms(150)
    thread.atomic_add(a, 5)
    return 99

fn main():
    let a = thread.atomic_new(0)
    let f = slow(a)
    match async.timeout(f, 20):
        Some(v):
            println("early {v}")
        None:
            println("timed out")
    println(thread.atomic_load(a))
    println(async.block_on(f))
    println(thread.atomic_load(a))
"#,
    "timed out\n0\n99\n5"
);

// Same for select: every loser keeps running to completion.
run_test!(
    select_losers_keep_running_and_complete,
    r#"
import std.async
import std.thread

async fn loser(a: Atomic, add: Int, ms: Int) -> Int:
    await async.sleep_ms(ms)
    thread.atomic_add(a, add)
    return add

async fn fast() -> Int:
    await async.sleep_ms(10)
    return 1

fn main():
    let a = thread.atomic_new(0)
    let slow1 = loser(a, 10, 120)
    let slow2 = loser(a, 20, 180)
    println(async.select([slow1, fast(), slow2]))
    println(thread.atomic_load(a))
    println(async.block_on(slow1))
    println(async.block_on(slow2))
    println(thread.atomic_load(a))
"#,
    "1\n0\n10\n20\n30"
);

// join_all returns values in input order even when completion
// order is exactly reversed (later inputs sleep less).
run_test!(
    join_all_preserves_input_order,
    r#"
import std.async

async fn delayed(n: Int) -> Int:
    await async.sleep_ms((20 - n) * 10)
    return n * n

fn main():
    let mut futures: Vec<Future<Int>> = []
    for n in 0..20:
        futures.push(delayed(n))
    for v in async.join_all(futures):
        print("{v} ")
    println("")
    let empty: Vec<Future<Int>> = []
    println(async.join_all(empty).len())
"#,
    "0 1 4 9 16 25 36 49 64 81 100 121 144 169 196 225 256 289 324 361 \n0"
);

// Channel FIFO, strict: one producer task, exact sequence out.
run_test!(
    channel_fifo_single_producer,
    r#"
import std.async
import std.thread

fn producer(ch: Channel<Int>, n: Int):
    for i in 0..n:
        thread.send(ch, i)

fn main():
    let ch: Channel<Int> = thread.channel()
    let done = async.spawn(|| producer(ch, 500))
    let mut ok = true
    let mut total = 0
    for expected in 0..500:
        let v = thread.recv(ch)
        if v != expected:
            ok = false
        total += v
    async.block_on(done)
    println(ok)
    println(total)
"#,
    "true\n124750"
);

// Channel FIFO under concurrency: with several producer tasks the
// interleaving is free, but each producer's values must arrive in
// that producer's send order, with none lost or duplicated.
run_test!(
    channel_fifo_per_producer_under_concurrency,
    r#"
import std.async
import std.thread

fn producer(ch: Channel<Int>, base: Int):
    for i in 0..50:
        thread.send(ch, base + i)

fn main():
    let ch: Channel<Int> = thread.channel()
    let mut producers: Vec<Future<Unit>> = []
    for p in 0..4:
        producers.push(async.spawn(|| producer(ch, p * 1000)))
    let mut last: Vec<Int> = [-1, -1, -1, -1]
    let mut ok = true
    let mut total = 0
    for _ in 0..200:
        let v = thread.recv(ch)
        total += v
        let p = v / 1000
        let i = v % 1000
        if i != last[p] + 1:
            ok = false
        last.set(p, i)
    async.join_all(producers)
    println(ok)
    println(total)
"#,
    "true\n304900"
);

// Many tasks, exact arithmetic: 200 spawned computations.
run_test!(
    two_hundred_tasks_sum_of_squares,
    r#"
import std.async

fn square(n: Int) -> Int:
    return n * n

fn main():
    let mut futures: Vec<Future<Int>> = []
    for n in 0..200:
        futures.push(async.spawn(|| square(n)))
    let mut total = 0
    for v in async.join_all(futures):
        total += v
    println(total)
"#,
    "2646700"
);

// Many async-fn tasks with staggered sleeps: sum is exact and
// join_all order holds at this scale too.
run_test!(
    two_hundred_async_tasks_staggered_sum,
    r#"
import std.async

async fn work(n: Int) -> Int:
    await async.sleep_ms(n % 7)
    return n

fn main():
    let mut futures: Vec<Future<Int>> = []
    for n in 0..200:
        futures.push(work(n))
    let values = async.join_all(futures)
    let mut total = 0
    let mut ordered = true
    for (i, v) in values.enumerate():
        if v != i:
            ordered = false
        total += v
    println(ordered)
    println(total)
"#,
    "true\n19900"
);

// Nested spawn: tasks spawning tasks (branching tree, 3^4 leaves),
// plus spawn-inside-async-fn awaited by its parent.
run_test!(
    nested_spawn_tree,
    r#"
import std.async

async fn tree(depth: Int) -> Int:
    if depth == 0:
        return 1
    let a = tree(depth - 1)
    let b = tree(depth - 1)
    let c = tree(depth - 1)
    let values = async.join_all([a, b, c])
    return values[0] + values[1] + values[2]

async fn parent(n: Int) -> Int:
    let child = async.spawn(|| n * 10)
    let doubled = await child
    let grandchild = async.spawn(|| doubled + 2)
    return await grandchild

fn main():
    println(async.block_on(tree(4)))
    println(async.block_on(parent(4)))
"#,
    "81\n42"
);
