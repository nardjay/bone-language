// Bone std.net / std.thread integration tests: compile real .bone
// programs to native code and run them against loopback sockets and
// real OS threads. No external network is touched: every server is
// a thread in the same program bound to an ephemeral port.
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
        "bone_net_thread_test_{}_{}",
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

run_test!(
    tcp_echo_loopback,
    r#"
import std.net
import std.thread

fn echo_server(listener: TcpListener):
    let conn = net.tcp_accept(listener).unwrap()
    let data = net.tcp_read(conn, 1024).unwrap()
    net.tcp_write(conn, "echo:" + data).unwrap()
    net.tcp_close(conn)

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let port = net.listener_port(listener)
    assert(port > 0)
    let server = thread.spawn(|| echo_server(listener))
    let conn = net.tcp_connect("127.0.0.1", port).unwrap()
    assert_eq(net.tcp_write(conn, "hello bone").unwrap(), 10)
    println(net.tcp_read(conn, 1024).unwrap())
    net.tcp_close(conn)
    net.tcp_close(conn)
    thread.join(server)
    thread.join(server)
    net.listener_close(listener)
"#,
    "echo:hello bone"
);

run_test!(
    tcp_read_eof_is_empty_string,
    r#"
import std.net
import std.thread

fn closer(listener: TcpListener):
    let conn = net.tcp_accept(listener).unwrap()
    net.tcp_write(conn, "bye").unwrap()
    net.tcp_close(conn)

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let server = thread.spawn(|| closer(listener))
    let conn = net.tcp_connect("localhost", net.listener_port(listener)).unwrap()
    println(net.tcp_read(conn, 1024).unwrap())
    println(net.tcp_read(conn, 1024).unwrap().len())
    net.tcp_close(conn)
    thread.join(server)
    net.listener_close(listener)
"#,
    "bye\n0"
);

run_test!(
    udp_loopback,
    r#"
import std.net

fn main():
    let a = net.udp_bind(0).unwrap()
    let b = net.udp_bind(0).unwrap()
    assert(net.udp_port(a) > 0)
    assert_eq(net.udp_send(a, "127.0.0.1", net.udp_port(b), "ping").unwrap(), 4)
    println(net.udp_recv(b, 1024).unwrap())
    assert_eq(net.udp_send(b, "localhost", net.udp_port(a), "pong").unwrap(), 4)
    println(net.udp_recv(a, 1024).unwrap())
    net.udp_close(a)
    net.udp_close(b)
"#,
    "ping\npong"
);

run_test!(
    http_client_against_local_server,
    r#"
import std.net
import std.thread

fn respond(conn: TcpStream, response: String):
    net.tcp_write(conn, response).unwrap()
    net.tcp_close(conn)

fn http_server(listener: TcpListener, count: Int):
    let mut served = 0
    while served < count:
        let conn = net.tcp_accept(listener).unwrap()
        let request = net.tcp_read(conn, 8192).unwrap_or("")
        if request.contains("/chunked"):
            respond(conn, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n chunk\r\n0\r\n\r\n")
        elif request.contains("/redirect"):
            respond(conn, "HTTP/1.1 302 Found\r\nLocation: /hello\r\nContent-Length: 0\r\n\r\n")
        elif request.contains("/missing"):
            respond(conn, "HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\nnope")
        elif request.contains("/echo"):
            let parts = request.split("\r\n\r\n")
            let body = parts[1] if parts.len() > 1 else ""
            respond(conn, "HTTP/1.1 200 OK\r\nContent-Length: {body.len()}\r\n\r\n" + body)
        else:
            respond(conn, "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello http")
        served += 1

fn show(label: String, r: Result<String, String>):
    match r:
        Ok(body):
            println("{label}: {body}")
        Err(e):
            println("{label}: Err {e}")

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let base = "http://127.0.0.1:{net.listener_port(listener)}"
    let server = thread.spawn(|| http_server(listener, 6))
    show("hello", net.http_get(base + "/hello"))
    show("chunked", net.http_get(base + "/chunked"))
    show("redirect", net.http_get(base + "/redirect"))
    show("missing", net.http_get(base + "/missing"))
    show("echo", net.http_post(base + "/echo", "post-body", "text/plain"))
    thread.join(server)
    net.listener_close(listener)
"#,
    "hello: hello http\nchunked: hello chunk\nredirect: hello http\nmissing: Err HTTP 404 Not Found\necho: post-body"
);

run_test!(
    channel_producer_consumer,
    r#"
import std.thread

fn producer(ch: Channel<Int>, n: Int):
    for i in 0..n:
        thread.send(ch, i)
    thread.channel_close(ch)

fn main():
    let ch: Channel<Int> = thread.channel()
    let t = thread.spawn(|| producer(ch, 1000))
    let mut total = 0
    let mut received = 0
    while received < 1000:
        total += thread.recv(ch)
        received += 1
    thread.join(t)
    println(total)
    println(thread.try_recv(ch).is_none())
"#,
    "499500\ntrue"
);

run_test!(
    channel_type_inferred_from_send,
    r#"
import std.thread

fn main():
    let ch = thread.channel()
    thread.send(ch, "inferred")
    println(thread.recv(ch))
    let words: Channel<String> = thread.channel()
    thread.send(words, "annotated")
    println(thread.recv(words))
"#,
    "inferred\nannotated"
);

run_test!(
    mutex_counter_exact,
    r#"
import std.thread

fn count_up(m: Mutex, mut box: Vec<Int>, n: Int):
    let mut i = 0
    while i < n:
        thread.mutex_lock(m)
        box.set(0, box[0] + 1)
        thread.mutex_unlock(m)
        i += 1

fn main():
    let m = thread.mutex_new()
    let mut box = [0]
    let mut threads: Vec<Thread> = []
    for _ in 0..4:
        threads.push(thread.spawn(|| count_up(m, box, 25000)))
    for t in threads:
        thread.join(t)
    println(box[0])
"#,
    "100000"
);

run_test!(
    atomic_add_exact_and_cas,
    r#"
import std.thread

fn atomic_up(a: Atomic, n: Int):
    let mut i = 0
    while i < n:
        thread.atomic_add(a, 1)
        i += 1

fn main():
    let a = thread.atomic_new(0)
    let mut threads: Vec<Thread> = []
    for _ in 0..4:
        threads.push(thread.spawn(|| atomic_up(a, 25000)))
    for t in threads:
        thread.join(t)
    println(thread.atomic_load(a))
    println(thread.atomic_cas(a, 100000, 7))
    println(thread.atomic_cas(a, 100000, 9))
    println(thread.atomic_load(a))
    thread.atomic_store(a, 42)
    println(thread.atomic_load(a))
"#,
    "100000\ntrue\nfalse\n7\n42"
);

run_test!(
    parallel_sum,
    r#"
import std.thread

fn sum_range(ch: Channel<Int>, lo: Int, hi: Int):
    let mut total = 0
    for i in lo..hi:
        total += i
    thread.send(ch, total)

fn main():
    let ch: Channel<Int> = thread.channel()
    let mut workers: Vec<Thread> = []
    for w in 0..4:
        let lo = w * 100000
        workers.push(thread.spawn(|| sum_range(ch, lo, lo + 100000)))
    let mut total = 0
    for _ in 0..4:
        total += thread.recv(ch)
    for t in workers:
        thread.join(t)
    println(total)
"#,
    "79999800000"
);

run_test!(
    resolve_localhost_and_dotted_quad,
    r#"
import std.net

fn main():
    println(net.resolve("localhost").unwrap())
    println(net.resolve("127.0.0.1").unwrap())
    match net.resolve("999.1.1.1"):
        Ok(ip):
            println("unexpected {ip}")
        Err(e):
            println("err")
"#,
    "127.0.0.1\n127.0.0.1\nerr"
);

run_test!(
    https_is_an_error_not_a_panic,
    r#"
import std.net

fn main():
    match net.http_get("https://example.com/"):
        Ok(body):
            println("unexpected ok")
        Err(e):
            println(e)
"#,
    "https not supported yet (no TLS)"
);

run_test!(
    connect_refused_is_err,
    r#"
import std.net

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let port = net.listener_port(listener)
    net.listener_close(listener)
    match net.tcp_connect("127.0.0.1", port):
        Ok(conn):
            println("unexpected connect")
            net.tcp_close(conn)
        Err(e):
            println(e.contains("refused"))
"#,
    "true"
);

run_test!(
    tcp_read_timeout_is_err,
    r#"
import std.net
import std.thread

fn slow_server(listener: TcpListener):
    let conn = net.tcp_accept(listener).unwrap()
    thread.sleep_ms(1500)
    net.tcp_close(conn)

fn main():
    let listener = net.tcp_listen(0).unwrap()
    let server = thread.spawn(|| slow_server(listener))
    let conn = net.tcp_connect("127.0.0.1", net.listener_port(listener)).unwrap()
    net.tcp_set_timeout(conn, 200).unwrap()
    match net.tcp_read(conn, 1024):
        Ok(data):
            println("unexpected {data.len()}")
        Err(e):
            println(e.contains("timed out"))
    net.tcp_close(conn)
    thread.join(server)
    net.listener_close(listener)
"#,
    "true"
);

run_test!(
    spawn_closure_captures_and_yield_sleep,
    r#"
import std.thread

fn main():
    let ch: Channel<Int> = thread.channel()
    let base = 40
    let t = thread.spawn(|| thread.send(ch, base + 2))
    thread.yield()
    thread.sleep_ms(10)
    println(thread.recv(ch))
    thread.join(t)
"#,
    "42"
);

run_test!(
    recursion_depth_is_per_thread,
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
    "16000"
);

#[test]
fn recv_on_closed_drained_channel_panics() {
    let out = run_src(
        r#"
import std.thread

fn main():
    let ch: Channel<Int> = thread.channel()
    thread.send(ch, 1)
    thread.channel_close(ch)
    println(thread.recv(ch))
    println(thread.recv(ch))
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(out.stdout.contains('1'), "stdout: {}", out.stdout);
    assert!(
        out.stderr.contains("recv on closed channel"),
        "stderr: {}",
        out.stderr
    );
}

#[test]
fn send_on_closed_channel_panics() {
    let out = run_src(
        r#"
import std.thread

fn main():
    let ch: Channel<Int> = thread.channel()
    thread.channel_close(ch)
    thread.send(ch, 1)
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stderr.contains("send on closed channel"),
        "stderr: {}",
        out.stderr
    );
}

#[test]
fn recursion_too_deep_still_panics_cleanly() {
    let out = run_src(
        r#"
fn dive(n: Int) -> Int:
    return dive(n + 1)

fn main():
    println(dive(0))
"#,
    );
    assert_eq!(out.code, 101, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stderr.contains("recursion too deep"),
        "stderr: {}",
        out.stderr
    );
}

#[test]
fn unknown_std_module_hint_lists_net_and_thread() {
    let out = run_src("import std.nope\n\nfn main():\n    println(1)\n");
    assert_ne!(out.code, 0);
    assert!(
        out.stderr.contains("std.net") && out.stderr.contains("std.thread"),
        "stderr: {}",
        out.stderr
    );
}
