// Bone async/await integration tests: compile real .bone programs
// to native code and run them. Tasks are thread-per-task futures;
// these tests check values, real overlap (timing), timeout/select,
// error cases, and a concurrent TCP echo server on loopback.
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

fn run_bone(args: &[&str], src: &str) -> Output {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone_async_test_{}_{}",
        std::process::id(),
        n
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let mut cmd = Command::new(bone());
    for a in args {
        cmd.arg(a);
    }
    let out = cmd.arg(&file).current_dir(&dir).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

fn run_src(src: &str) -> Output {
    run_bone(&["run"], src)
}

fn check_src(src: &str) -> Output {
    run_bone(&["check"], src)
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

macro_rules! check_error_test {
    ($name:ident, $src:expr, $needle:expr) => {
        #[test]
        fn $name() {
            let out = check_src($src);
            assert_ne!(out.code, 0, "expected check failure, stdout: {}", out.stdout);
            assert!(
                out.stderr.contains($needle),
                "stderr should contain {:?}, got: {}",
                $needle,
                out.stderr
            );
        }
    };
}

run_test!(
    hundred_tasks_sleep_and_sum,
    r#"
import std.async
import std.time

async fn work(n: Int) -> Int:
    await async.sleep_ms(20)
    return n

fn main():
    let start = time.now_ms()
    let mut futures: Vec<Future<Int>> = []
    for n in 0..100:
        futures.push(work(n))
    let values = async.join_all(futures)
    let mut total = 0
    for v in values:
        total += v
    println(total)
    // Sequential would take 100 * 20ms = 2000ms of sleep alone.
    println(time.now_ms() - start < 1000)
"#,
    "4950\ntrue"
);

run_test!(
    await_chain_and_result,
    r#"
import std.async

async fn load() -> Result<Int, String>:
    await async.sleep_ms(10)
    return Ok(41)

async fn compute() -> Result<Int, String>:
    let value = (await load())?
    let doubled = await async.spawn(|| value * 2)
    return Ok(doubled - value)

fn main():
    match async.block_on(compute()):
        Ok(v):
            println(v)
        Err(msg):
            println("err {msg}")
"#,
    "41"
);

run_test!(
    timeout_fires_then_future_still_completes,
    r#"
import std.async

async fn slow() -> Int:
    await async.sleep_ms(250)
    return 7

fn main():
    let f = slow()
    match async.timeout(f, 30):
        Some(v):
            println("early {v}")
        None:
            println("timed out")
    // The task kept running; awaiting it later still works.
    println(async.block_on(f))
    // A ready future times out as Some, even with a 0ms budget.
    let ready = async.spawn(|| 9)
    println(async.block_on(ready))
    match async.timeout(ready, 0):
        Some(v):
            println("ready {v}")
        None:
            println("ready missed")
    // A pending future with a 0ms budget is None immediately.
    let pending = async.sleep_ms(5000)
    match async.timeout(pending, 0):
        Some(_):
            println("pending early")
        None:
            println("pending none")
"#,
    "timed out\n7\n9\nready 9\npending none"
);

run_test!(
    select_try_await_and_double_await,
    r#"
import std.async

async fn race(ms: Int, label: String) -> String:
    await async.sleep_ms(ms)
    return label

fn main():
    let slow = race(120, "slow")
    let fast = race(10, "fast")
    println(async.select([slow, fast]))
    match async.try_await(slow):
        Some(v):
            println("try early {v}")
        None:
            println("try none")
    println(async.block_on(slow))
    // Awaiting a completed future again reads the cached value.
    println(async.block_on(slow))
    match async.try_await(slow):
        Some(v):
            println("try {v}")
        None:
            println("try missed")
"#,
    "fast\ntry none\nslow\nslow\ntry slow"
);

run_test!(
    same_future_awaited_by_two_tasks,
    r#"
import std.async

async fn produce() -> Int:
    await async.sleep_ms(40)
    return 123

async fn waiter(f: Future<Int>) -> Int:
    return await f

fn main():
    let f = produce()
    let both = async.join_all([waiter(f), waiter(f)])
    println("{both[0]} {both[1]}")
    println(async.block_on(f))
"#,
    "123 123\n123"
);

run_test!(
    spawn_capture_fn_value_and_generic,
    r#"
import std.async

async fn double(n: Int) -> Int:
    await async.sleep_ms(5)
    return n * 2

async fn identity<T>(value: T) -> T:
    await async.sleep_ms(5)
    return value

fn main():
    let base = 20
    println(async.block_on(async.spawn(|| base + 1)))
    let f = double
    println(async.block_on(f(21)))
    println(async.block_on(identity(7)))
    println(async.block_on(identity("hi")))
"#,
    "21\n42\n7\nhi"
);

run_test!(
    async_method,
    r#"
import std.async

struct Counter:
    value: Int

impl Counter:
    async fn plus(self, add: Int) -> Int:
        await async.sleep_ms(5)
        return self.value + add

fn main():
    let c = Counter(value=100)
    println(async.block_on(c.plus(23)))
"#,
    "123"
);

run_test!(
    async_recursion,
    r#"
import std.async

async fn count(n: Int) -> Int:
    if n == 0:
        return 0
    let rest = await count(n - 1)
    return rest + 1

fn main():
    println(async.block_on(count(50)))
"#,
    "50"
);

run_test!(
    dropped_future_task_still_runs,
    r#"
import std.async
import std.thread

async fn bump(a: Atomic):
    await async.sleep_ms(30)
    thread.atomic_add(a, 1)

fn main():
    let a = thread.atomic_new(0)
    let _ = bump(a)
    thread.sleep_ms(200)
    println(thread.atomic_load(a))
"#,
    "1"
);

run_test!(
    async_echo_multiple_clients,
    r#"
import std.async
import std.net

async fn handle(conn: TcpStream) -> String:
    let data = net.tcp_read(conn, 1024).unwrap_or("")
    net.tcp_write(conn, "echo:" + data).unwrap()
    net.tcp_close(conn)
    return data

async fn serve(listener: TcpListener, count: Int) -> Int:
    let mut handlers: Vec<Future<String>> = []
    for _ in 0..count:
        let conn = net.tcp_accept(listener).unwrap()
        handlers.push(handle(conn))
    let mut served = 0
    for h in handlers:
        await h
        served += 1
    return served

async fn client(port: Int, id: Int, delay_ms: Int) -> String:
    await async.sleep_ms(delay_ms)
    let conn = net.tcp_connect("127.0.0.1", port).unwrap()
    net.tcp_write(conn, "client {id}").unwrap()
    let reply = net.tcp_read(conn, 1024).unwrap()
    net.tcp_close(conn)
    return reply

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let port = net.listener_port(listener)
    let server = serve(listener, 8)
    let mut clients: Vec<Future<String>> = []
    for id in 0..8:
        clients.push(client(port, id, (7 - id) * 10))
    let replies = async.join_all(clients)
    for reply in replies:
        println(reply)
    println(async.block_on(server))
    net.listener_close(listener)
"#,
    "echo:client 0\necho:client 1\necho:client 2\necho:client 3\necho:client 4\necho:client 5\necho:client 6\necho:client 7\n8"
);

run_test!(
    slow_client_does_not_block_fast_client,
    r#"
import std.async
import std.net

async fn handle(conn: TcpStream) -> String:
    let data = net.tcp_read(conn, 1024).unwrap_or("")
    net.tcp_write(conn, "echo:" + data).unwrap()
    net.tcp_close(conn)
    return data

async fn serve(listener: TcpListener, count: Int) -> Int:
    let mut handlers: Vec<Future<String>> = []
    for _ in 0..count:
        let conn = net.tcp_accept(listener).unwrap()
        handlers.push(handle(conn))
    let mut served = 0
    for h in handlers:
        await h
        served += 1
    return served

async fn slow_client(port: Int) -> String:
    let conn = net.tcp_connect("127.0.0.1", port).unwrap()
    await async.sleep_ms(300)
    net.tcp_write(conn, "slow").unwrap()
    let reply = net.tcp_read(conn, 1024).unwrap()
    net.tcp_close(conn)
    return reply

async fn fast_client(port: Int) -> String:
    await async.sleep_ms(30)
    let conn = net.tcp_connect("127.0.0.1", port).unwrap()
    net.tcp_write(conn, "fast").unwrap()
    let reply = net.tcp_read(conn, 1024).unwrap()
    net.tcp_close(conn)
    return reply

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let port = net.listener_port(listener)
    let server = serve(listener, 2)
    let slow = slow_client(port)
    let fast = fast_client(port)
    // Both connections are accepted; the slow handler is blocked in
    // tcp_read while the fast one completes first.
    println(async.select([slow, fast]))
    println(async.block_on(slow))
    println(async.block_on(server))
    net.listener_close(listener)
"#,
    "echo:fast\necho:slow\n2"
);

#[test]
fn select_empty_panics() {
    let out = run_src(
        r#"
import std.async

fn main():
    let empty: Vec<Future<Int>> = []
    println(async.select(empty))
"#,
    );
    assert_ne!(out.code, 0, "stdout: {}", out.stdout);
    assert!(
        out.stderr.contains("async.select needs at least one future"),
        "stderr: {}",
        out.stderr
    );
}

check_error_test!(
    await_outside_async_is_error,
    r#"
import std.async

async fn work() -> Int:
    return 1

fn main():
    println(await work())
"#,
    "await is only allowed inside an async fn"
);

check_error_test!(
    await_non_future_is_error,
    r#"
import std.async

async fn work() -> Int:
    return await 42

fn main():
    println(async.block_on(work()))
"#,
    "await needs a Future, found Int"
);

check_error_test!(
    await_inside_closure_is_error,
    r#"
import std.async

async fn work() -> Int:
    let f = async.spawn(|| await async.sleep_ms(1))
    return 1

fn main():
    println(async.block_on(work()))
"#,
    "await is only allowed inside an async fn"
);

check_error_test!(
    async_main_is_error,
    r#"
async fn main():
    println("hi")
"#,
    "fn main cannot be async"
);

check_error_test!(
    async_trait_method_is_error,
    r#"
trait Runner:
    async fn run(self) -> Int

fn main():
    println("hi")
"#,
    "cannot be async yet"
);

check_error_test!(
    future_type_mismatch_is_error,
    r#"
import std.async

async fn work() -> Int:
    return 1

fn main():
    let f: Future<String> = work()
    println(async.block_on(f))
"#,
    "type mismatch"
);
