// Bone https:// (TLS) integration tests.
//
// A local Python TLS server (ephemeral ports, certificates
// generated in a temp dir with the openssl command) serves:
//   - a CA-signed cert for DNS:localhost (no IP SAN),
//   - a self-signed cert for DNS:localhost,
//   - a plain-HTTP listener that redirects to https.
// The Bone programs under test must verify certificates: the
// self-signed and untrusted-CA cases must be Err, and the
// BONE_CA_BUNDLE override pointing at the test CA must make
// GET/POST/chunked/redirects succeed. Plain http must keep
// working. A real https://example.com/ fetch is attempted and
// skipped gracefully when the network is unavailable, but a
// certificate-verification failure there is a hard failure
// (it would mean the system CA store is not being used).
//
// Linux only: https on Windows is an honest Err for now, and
// the runtime's TLS backend is the system OpenSSL command.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

/// Compile+run a Bone program with `args` after `--` and extra
/// environment. BONE_CA_BUNDLE / SSL_CERT_FILE are always
/// cleared first so the caller's environment cannot leak a CA
/// override into a test that expects the system store.
fn run_src(src: &str, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone_tls_test_{}_{}",
        std::process::id(),
        n
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let mut cmd = Command::new(bone());
    cmd.arg("run").arg(&file).arg("--").args(args);
    cmd.current_dir(&dir);
    cmd.env_remove("BONE_CA_BUNDLE");
    cmd.env_remove("SSL_CERT_FILE");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

fn run_ok(src: &str, args: &[&str], envs: &[(&str, &str)]) -> String {
    let out = run_src(src, args, envs);
    assert_eq!(
        out.code, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    out.stdout.trim().to_string()
}

const SHOW_PROGRAM: &str = r#"
import std.net

fn show(label: String, r: Result<String, String>):
    match r:
        Ok(body):
            println("{label}: {body}")
        Err(e):
            println("{label}: Err {e}")

fn main(args: Vec<String>):
    let tls = args[0]
    let plain = args[1]
    let self_signed = args[2]
    show("get", net.http_get(tls + "/hello"))
    show("post", net.http_post(tls + "/echo", "post-body", "text/plain"))
    show("chunked", net.http_get(tls + "/chunked"))
    show("https-redirect", net.http_get(tls + "/to-https"))
    show("http-to-https", net.http_get(plain + "/to-https"))
    show("plain", net.http_get(plain + "/hello"))
    show("self-signed", net.http_get(self_signed + "/hello"))
"#;

const ONE_PROGRAM: &str = r#"
import std.net

fn main(args: Vec<String>):
    match net.http_get(args[0]):
        Ok(body):
            println("ok: {body}")
        Err(e):
            println("err: {e}")
"#;

struct TestServer {
    child: Child,
    dir: PathBuf,
    tls_base: String,   // https://localhost:<port>
    plain_base: String, // http://127.0.0.1:<port>
    self_base: String,  // https://localhost:<port> (self-signed)
    ca_bundle: PathBuf,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("openssl command required for TLS tests: {e}"));
    assert!(
        out.status.success(),
        "openssl {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const SERVER_PY: &str = r#"
import socket, ssl, sys, threading

def read_request(s):
    data = b''
    while b'\r\n\r\n' not in data:
        chunk = s.recv(4096)
        if not chunk:
            return None, b''
        data += chunk
    head, _, rest = data.partition(b'\r\n\r\n')
    clen = 0
    for line in head.split(b'\r\n'):
        if line.lower().startswith(b'content-length:'):
            clen = int(line.split(b':')[1])
    while len(rest) < clen:
        chunk = s.recv(4096)
        if not chunk:
            break
        rest += chunk
    path = head.split(b' ')[1].decode()
    return path, rest[:clen]

def respond(s, path, body, tls_port):
    if path == '/hello':
        payload = b'hello tls'
        s.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n' % len(payload) + payload)
    elif path == '/echo':
        payload = b'echo:' + body
        s.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n' % len(payload) + payload)
    elif path == '/chunked':
        s.sendall(b'HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n'
                  b'5\r\nhello\r\n6\r\n chunk\r\n0\r\n\r\n')
    elif path == '/error':
        payload = b'boom'
        s.sendall(b'HTTP/1.1 500 Internal Server Error\r\nContent-Length: %d\r\nConnection: close\r\n\r\n' % len(payload) + payload)
    elif path == '/to-https':
        loc = ('https://localhost:%d/hello' % tls_port).encode()
        s.sendall(b'HTTP/1.1 302 Found\r\nLocation: ' + loc + b'\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
    else:
        s.sendall(b'HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope')

def serve(listener, ctx, tls_port):
    while True:
        conn, _ = listener.accept()
        def handle(conn=conn):
            try:
                s = ctx.wrap_socket(conn, server_side=True) if ctx else conn
                path, body = read_request(s)
                if path is not None:
                    respond(s, path, body, tls_port)
                s.close()
            except Exception:
                try:
                    conn.close()
                except Exception:
                    pass
        threading.Thread(target=handle, daemon=True).start()

def listen():
    ls = socket.socket()
    ls.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    ls.bind(('127.0.0.1', 0))
    ls.listen(16)
    return ls

tls_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls_ctx.load_cert_chain('srv.crt', 'srv.key')
self_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
self_ctx.load_cert_chain('self.crt', 'self.key')

tls_ls, plain_ls, self_ls = listen(), listen(), listen()
tls_port = tls_ls.getsockname()[1]
print('TLS=%d PLAIN=%d SELF=%d' % (
    tls_port, plain_ls.getsockname()[1], self_ls.getsockname()[1]), flush=True)
threading.Thread(target=serve, args=(plain_ls, None, tls_port), daemon=True).start()
threading.Thread(target=serve, args=(self_ls, self_ctx, tls_port), daemon=True).start()
serve(tls_ls, tls_ctx, tls_port)
"#;

fn start_server() -> TestServer {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone_tls_server_{}_{}",
        std::process::id(),
        n
    ));
    std::fs::create_dir_all(&dir).unwrap();
    // Test CA + CA-signed server cert (DNS:localhost only, so an
    // https://127.0.0.1 URL must fail hostname/IP verification).
    openssl(&dir, &[
        "req", "-x509", "-newkey", "rsa:2048", "-keyout", "ca.key",
        "-out", "ca.crt", "-days", "2", "-nodes",
        "-subj", "/CN=Bone Test CA",
        "-addext", "basicConstraints=critical,CA:TRUE",
    ]);
    openssl(&dir, &[
        "req", "-newkey", "rsa:2048", "-keyout", "srv.key",
        "-out", "srv.csr", "-nodes", "-subj", "/CN=localhost",
    ]);
    std::fs::write(dir.join("ext.cnf"), "subjectAltName=DNS:localhost\n").unwrap();
    openssl(&dir, &[
        "x509", "-req", "-in", "srv.csr", "-CA", "ca.crt",
        "-CAkey", "ca.key", "-CAcreateserial", "-out", "srv.crt",
        "-days", "2", "-extfile", "ext.cnf",
    ]);
    // Self-signed server cert.
    openssl(&dir, &[
        "req", "-x509", "-newkey", "rsa:2048", "-keyout", "self.key",
        "-out", "self.crt", "-days", "2", "-nodes",
        "-subj", "/CN=localhost",
        "-addext", "subjectAltName=DNS:localhost",
    ]);
    std::fs::write(dir.join("server.py"), SERVER_PY).unwrap();
    let mut child = Command::new("python3")
        .arg("server.py")
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 required for TLS tests");
    let stdout = child.stdout.take().unwrap();
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("TLS test server did not start");
    let mut ports = (0u16, 0u16, 0u16);
    for part in line.split_whitespace() {
        let (k, v) = part.split_once('=').unwrap();
        let port: u16 = v.parse().unwrap();
        match k {
            "TLS" => ports.0 = port,
            "PLAIN" => ports.1 = port,
            "SELF" => ports.2 = port,
            _ => {}
        }
    }
    assert!(ports.0 > 0 && ports.1 > 0 && ports.2 > 0, "bad server line: {line}");
    TestServer {
        child,
        ca_bundle: dir.join("ca.crt"),
        tls_base: format!("https://localhost:{}", ports.0),
        plain_base: format!("http://127.0.0.1:{}", ports.1),
        self_base: format!("https://localhost:{}", ports.2),
        dir,
    }
}

#[test]
fn https_with_ca_bundle_get_post_chunked_redirects_and_plain_http() {
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    let out = run_ok(
        SHOW_PROGRAM,
        &[&srv.tls_base, &srv.plain_base, &srv.self_base],
        &[("BONE_CA_BUNDLE", &ca)],
    );
    // Everything through the test CA works; the self-signed
    // server must still fail verification even with a CA bundle
    // configured (the bundle is a trust root, not a bypass).
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 7, "output:\n{out}");
    assert_eq!(lines[0], "get: hello tls");
    assert_eq!(lines[1], "post: echo:post-body");
    assert_eq!(lines[2], "chunked: hello chunk");
    assert_eq!(lines[3], "https-redirect: hello tls");
    assert_eq!(lines[4], "http-to-https: hello tls");
    assert_eq!(lines[5], "plain: hello tls");
    assert!(
        lines[6].starts_with("self-signed: Err ")
            && lines[6].contains("certificate verification failed")
            && lines[6].contains("self-signed"),
        "self-signed line: {}",
        lines[6]
    );
}

#[test]
fn https_untrusted_and_self_signed_fail_without_ca_bundle() {
    let srv = start_server();
    // No CA override: the system store does not trust the test
    // CA, so even the properly CA-signed server must be Err.
    let out = run_ok(
        ONE_PROGRAM,
        &[&format!("{}/hello", srv.tls_base)],
        &[],
    );
    assert!(
        out.starts_with("err: ")
            && out.contains("certificate verification failed"),
        "untrusted CA output: {out}"
    );
    // Self-signed against the system store: Err, never Ok.
    let out = run_ok(
        ONE_PROGRAM,
        &[&format!("{}/hello", srv.self_base)],
        &[],
    );
    assert!(
        out.starts_with("err: ")
            && out.contains("certificate verification failed")
            && out.contains("self-signed"),
        "self-signed output: {out}"
    );
}

#[test]
fn https_hostname_mismatch_fails_with_ca_bundle() {
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    // The cert is valid for DNS:localhost only; the same server
    // reached as 127.0.0.1 must fail IP verification.
    let ip_base = srv.tls_base.replace("localhost", "127.0.0.1");
    let out = run_ok(
        ONE_PROGRAM,
        &[&format!("{ip_base}/hello")],
        &[("BONE_CA_BUNDLE", &ca)],
    );
    assert!(
        out.starts_with("err: ")
            && out.contains("certificate verification failed"),
        "hostname mismatch output: {out}"
    );
}

#[test]
fn https_bad_ca_bundle_path_is_clear_err() {
    let srv = start_server();
    let out = run_ok(
        ONE_PROGRAM,
        &[&format!("{}/hello", srv.tls_base)],
        &[("BONE_CA_BUNDLE", "/nonexistent/bone-ca.pem")],
    );
    assert!(
        out.starts_with("err: ") && out.contains("CA bundle not readable"),
        "bad CA bundle output: {out}"
    );
}

#[test]
fn https_ssl_cert_file_override_also_works() {
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    let out = run_ok(
        ONE_PROGRAM,
        &[&format!("{}/hello", srv.tls_base)],
        &[("SSL_CERT_FILE", &ca)],
    );
    assert_eq!(out, "ok: hello tls");
}

#[test]
fn https_example_com_system_ca_if_network_allows() {
    let out = run_ok(ONE_PROGRAM, &["https://example.com/"], &[]);
    if let Some(body) = out.strip_prefix("ok: ") {
        assert!(
            body.contains("Example Domain"),
            "unexpected example.com body: {body:.200}"
        );
    } else {
        // No network / DNS / egress in this environment is fine,
        // but a verification failure would mean the system CA
        // store is not being honoured: that is a real bug.
        assert!(
            !out.contains("certificate verification failed"),
            "system CA verification failed for example.com: {out}"
        );
        eprintln!("skipping example.com assertion, network result: {out}");
    }
}

#[test]
fn https_non_2xx_status_is_err_with_status() {
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    // 404 and 500 over verified https: Err carrying the status,
    // never Ok(body) and never a TLS-flavoured error.
    let out = run_ok(
        r#"
import std.net

fn show(label: String, r: Result<String, String>):
    match r:
        Ok(body):
            println("{label}: ok {body}")
        Err(e):
            println("{label}: err {e}")

fn main(args: Vec<String>):
    show("missing", net.http_get(args[0] + "/missing"))
    show("error", net.http_get(args[0] + "/error"))
"#,
        &[&srv.tls_base],
        &[("BONE_CA_BUNDLE", &ca)],
    );
    assert_eq!(
        out,
        "missing: err HTTP 404 Not Found\nerror: err HTTP 500 Internal Server Error"
    );
}

/// Build a standalone executable from `src`; returns (dir, exe).
/// The caller removes `dir` when done. Building first (with a
/// normal PATH, so the compiler finds clang/lld) lets the tests
/// below run the program itself under a hostile PATH / mount
/// namespace, which is where the runtime looks for openssl.
fn build_exe(src: &str) -> (PathBuf, PathBuf) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "bone_tls_exe_test_{}_{}",
        std::process::id(),
        n
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let exe = dir.join("prog");
    let out = Command::new(bone())
        .arg("build")
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "bone build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (dir, exe)
}

const TWO_PROGRAM: &str = r#"
import std.net

fn show(label: String, r: Result<String, String>):
    match r:
        Ok(body):
            println("{label}: ok {body}")
        Err(e):
            println("{label}: err {e}")

fn main(args: Vec<String>):
    show("https", net.http_get(args[0]))
    show("http", net.http_get(args[1]))
"#;

fn run_exe(exe: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    cmd.env_remove("BONE_CA_BUNDLE");
    cmd.env_remove("SSL_CERT_FILE");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

// The runtime finds openssl at fixed absolute paths, never via
// PATH: a fake `openssl` first on PATH must not be executed, and
// an empty PATH must not break https. (This is also why "remove
// openssl from PATH" cannot simulate a missing openssl; the next
// test hides the real binary in a mount namespace instead.)
#[test]
fn https_ignores_path_for_openssl() {
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    let (dir, exe) = build_exe(TWO_PROGRAM);
    let https_url = format!("{}/hello", srv.tls_base);
    let http_url = format!("{}/hello", srv.plain_base);

    // Fake openssl that records its execution and fails loudly.
    let fake_dir = dir.join("fakebin");
    std::fs::create_dir_all(&fake_dir).unwrap();
    let marker = dir.join("fake-openssl-ran");
    std::fs::write(
        fake_dir.join("openssl"),
        format!("#!/bin/sh\ntouch {}\necho fake >&2\nexit 42\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            fake_dir.join("openssl"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let fake_path = fake_dir.to_str().unwrap().to_string();
    let out = run_exe(
        &exe,
        &[&https_url, &http_url],
        &[("BONE_CA_BUNDLE", &ca), ("PATH", &fake_path)],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(
        out.stdout.trim(),
        "https: ok hello tls\nhttp: ok hello tls",
        "stderr: {}",
        out.stderr
    );
    assert!(!marker.exists(), "fake openssl on PATH was executed");

    // Empty PATH: https still works via the absolute path.
    let out = run_exe(
        &exe,
        &[&https_url, &http_url],
        &[("BONE_CA_BUNDLE", &ca), ("PATH", "")],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "https: ok hello tls\nhttp: ok hello tls");

    let _ = std::fs::remove_dir_all(&dir);
}

// Missing openssl (hidden behind /dev/null in a private mount
// namespace): https is a clear Err naming OpenSSL, never a silent
// downgrade to plain http (the https line must not come back ok,
// and the error must be the unavailable-backend error, not a
// plaintext-to-TLS-port failure). Plain http keeps working.
// Skipped where unprivileged user+mount namespaces are unavailable.
#[test]
fn https_missing_openssl_is_clear_err_no_downgrade() {
    let probe = Command::new("unshare").args(["-rm", "true"]).output();
    match probe {
        Ok(out) if out.status.success() => {}
        _ => {
            eprintln!("skipping missing-openssl test: unshare -rm unavailable");
            return;
        }
    }
    let srv = start_server();
    let ca = srv.ca_bundle.to_str().unwrap().to_string();
    let (dir, exe) = build_exe(TWO_PROGRAM);
    let https_url = format!("{}/hello", srv.tls_base);
    let http_url = format!("{}/hello", srv.plain_base);

    // Hide every absolute candidate the runtime probes.
    let script = "for p in /usr/bin/openssl /usr/local/bin/openssl \
                  /bin/openssl /opt/openssl/bin/openssl; do \
                    if [ -e \"$p\" ]; then mount --bind /dev/null \"$p\" || exit 99; fi; \
                  done; exec \"$@\"";
    let out = Command::new("unshare")
        .args(["-rm", "sh", "-c", script, "sh"])
        .arg(&exe)
        .arg(&https_url)
        .arg(&http_url)
        .env_remove("SSL_CERT_FILE")
        .env("BONE_CA_BUNDLE", &ca)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(0), "stdout: {stdout} stderr: {stderr}");
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines.len(), 2, "stdout: {stdout}");
    assert!(
        lines[0].starts_with("https: err ")
            && lines[0].contains("https unavailable")
            && lines[0].contains("OpenSSL"),
        "missing-openssl https line: {}",
        lines[0]
    );
    assert_eq!(lines[1], "http: ok hello tls");

    let _ = std::fs::remove_dir_all(&dir);
}
