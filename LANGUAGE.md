# The Bone Language — v0.4.1 (alpha)

Every example in this file is runnable with `bone run file.bone` unless noted.
Honest limits are at the end; see also `FEATURES.md`.

## 1. Hello, variables, types

```bone
fn main():
    println("Hello from Bone!")
    let name = "Elon"          // immutable, type inferred
    let mut hp: Int = 100      // mutable, type after name
    hp = hp - 35
    println("{name} HP {hp}")  // string interpolation
```

- Blocks are colon + 4-space indent. Tabs are an error. No semicolons.
- `let` is immutable; assigning to it is a compile error with a hint.
- Types: `Int` (i64), `Float` (f64), `Bool`, `String`, `Char`, `Byte`,
  exact ints `I8 I16 I32 I64 U8 U16 U32 U64`, `Vec<T>`, `Map<K, V>`,
  `Option<T>`, `Result<T, E>`, tuples `(Int, String)`, fixed arrays `[Int; 3]`,
  function types `fn(Int) -> Int`, raw pointers `*T` / `*mut T`.
- No null. Absence is `Option<T>`: `Some(v)` or `None`.
- No silent conversion: `let x: Int = "hi"` is an error. Use `to_int`,
  `to_float`, `to_string`, or checked cast `44 as U8` (out-of-range panics).
- Constants: `const MAX_HP: Int = 100`, evaluated at compile time.
- Comments start with `//`. Raw strings: `r"C:\path"`. Escapes: `\n \t \" \\ \{ \}`.

## 2. Functions and closures

```bone
fn greet(name: String, punct: String = "!") -> String:
    return "Hello {name}{punct}"

fn identity<T>(x: T) -> T:
    return x

fn main():
    println(greet("Elon"))                 // default arg
    println(greet("Elon", punct="?"))      // named arg
    println(identity(42))
    let base = 100
    let add_base = |x| x + base            // closure, captures by value
    println(add_base(5))
    println([1, 2, 3].map(|n| n * 10))
```

`main` may be `fn main()`, `fn main(args: Vec<String>)` (args exclude the
program name), and may return `Int` as the exit code.

## 3. Control flow

```bone
fn main():
    let mut total = 0
    for i in 1..=100:          // inclusive range; 0..10 excludes 10
        total += i
    if total > 5000:
        println("big")
    elif total > 100:
        println("mid")
    else:
        println("small")
    let label = "big" if total > 50 else "small"   // ternary
    let mut stack = [1, 2, 3]
    while let Some(v) = stack.pop():
        println(v)
    for i in 0..10 outer:      // labeled loop
        for j in 0..10:
            if i * j == 12:
                break outer
```

Also: `while cond:`, `loop:` / `loop label:`, `continue`, one-line blocks
(`if hp <= 0: return`), `and`/`or`/`not` (or `&&`/`||`/`!`).
Comparisons cannot chain: `1 < 2 < 3` is an error.

## 4. Structs, enums, traits, match

```bone
struct Player:
    name: String
    hp: Int

impl Player:
    fn heal(mut self, amount: Int):
        self.hp += amount

enum Event:
    Damage(amount: Int)
    Heal(amount: Int)
    LevelUp

fn apply(hp: Int, event: Event) -> Int:
    match event:                       // exhaustive: missing arm = error
        Event.Damage(amount):
            return hp - amount
        Event.Heal(amount):
            return hp + amount
        Event.LevelUp:
            return hp

trait Named:
    fn name(self) -> String
    fn shout(self) -> String:          // default method
        return self.name().upper() + "!"

fn main():
    let mut hero = Player(name="Elon", hp=65)
    hero.heal(10)
    let hurt = Player(..hero, hp=50)   // struct update
    println("{hero.name} {hero.hp} {hurt.hp}")
    println(apply(100, Event.Damage(35)))
```

Match also works as an expression, with guards (`n if n > 10:`), range
patterns (`50..100:`), or-patterns, and `_` wildcard. No classes, no
inheritance. Trait dispatch is static.

## 5. Option, Result, errors

```bone
fn maybe_div(a: Int, b: Int) -> Result<Int, String>:
    if b == 0:
        return Err("div by zero")
    return Ok(a / b)

fn compute() -> Result<Int, String>:
    let x = maybe_div(10, 2)?      // ? propagates Err
    return Ok(x + 1)

fn main():
    println(compute().unwrap())
    println(maybe_div(1, 0).unwrap_or(9))
    let o: Option<Int> = Some(5)
    if let Some(v) = o:
        println(v)
    let Some(w) = o else:          // let-else, else must diverge
        panic("missing")
    println(w)
```

No exceptions. Runtime safety failures (overflow, bounds, div-by-zero,
bad cast) panic with `panic: <msg> at <file>:<line>:<column>` and exit
code 101. Compile errors show the source line with a caret underline
and, for typos, a "did you mean ...?" suggestion; `bone check` reports
up to 10 independent errors at once (parse errors report the first).

## 6. Collections and strings

```bone
fn main():
    let mut scores = [42, 7, 99, 13]
    scores.push(56)
    scores.sort()
    println(scores)                          // [7, 13, 42, 56, 99]
    println(scores.filter(|s| s > 40))
    println(scores.fold(0, |acc, s| acc + s))
    println(scores[1..3])                    // slice
    let mut map: Map<String, Int> = {"elon": 100}
    map.set("bone", 90)
    println(map.get("elon").unwrap())
    println(map.get_or("missing", 7))
    let s = "  Bone Language  "
    println(s.trim().lower())
    println("a,b,c".split(","))
    println(["x", "y"].join("-"))
    println("héllo".char_count())            // 5 codepoints
    for ch in "bone":
        println(ch)
```

String `len()` is bytes; `char_count()`, `s[i]`, and iteration are
codepoints. Vec methods include push/pop/first/last/get/set/insert/remove/
contains/index_of/reverse/sort/slice/concat/clear/map/filter/find/any/all/
fold/enumerate/join/sum/min/max/is_empty, plus `reserve(n)` and
`capacity()`. Pre-size a Vec with `Vec.with_capacity(n)` (also
`list.with_capacity(n)` after `import std.list`):

```bone
let mut v: Vec<Int> = Vec.with_capacity(128)
v.push(1)
println(v.capacity() >= 128)   // true
v.reserve(256)
println(v.capacity() >= 256)   // true
```

Map methods: get/get_or/set/insert/has/remove/keys/values/clear/len/
is_empty. (The runtime also has map reserve/with-capacity support; it is
not yet exposed as a Map method.)

## 7. Modules

```bone
// greeter.bone
pub fn greet(name: String) -> String:
    return "Hello, {name}!"
```

```bone
// main.bone
import greeter

fn main():
    println(greeter.greet("Elon"))
```

`import game.player` loads `game/player.bone`. Non-`pub` items are private
to their module (enforced). Circular imports are an error. Duplicate function **and type** names in
different modules are fine (per-module namespacing): use `module.Type`
(e.g. `let p: a.Point = a.Point(x=1)`) to pick one; unqualified names
resolve to your own module first, then main, then a unique imported
`pub` item — ambiguity and private access are clear errors. Duplicate
const/macro names are still an error (cross-module const/macro
namespacing is deferred; see `docs/module-namespacing-plan.md`).

### Packages (`bone.toml`)

A project folder carries a `bone.toml`. Dependencies are path or git
only — **there is no central registry yet**, and a version-only
dependency is an honest error.

```toml
[package]
name = "myproj"
version = "0.1.0"
edition = "2027"

[dependencies]
mylib = { path = "../mylib" }
other = { git = "https://example.com/other.git", tag = "v0.1.0" }
# git pins: rev = "<sha>", tag = "<tag>", or branch = "<name>"
```

```sh
bone new myproj                       # scaffold (or: bone init)
bone add mylib --path ../mylib        # record a path dependency
bone add other --git https://example.com/other.git --tag v0.1.0
bone run main.bone                    # resolves deps, writes bone.lock
```

`bone build` / `run` / `check` / `test` resolve dependencies, write a
deterministic `bone.lock` (exact revisions + checksums, same input →
same lockfile), and cache fetched git dependencies under
`~/.cache/bone`. Import a dependency module by package name:

```bone
import mylib.greeter

fn main():
    println(greeter.greet("Elon"))
```

`pub` visibility applies across packages exactly as across local
modules. Full details: `docs/package-manager.md`.

## 8. Madaya: unsafe, pointers, FFI, comptime, macros

```bone
#[repr(C)]
struct Header:
    magic: U32
    version: U16
    flags: U16

extern "C":
    fn strlen(s: *Byte) -> Int

macro double_it(x):
    x + x

fn main():
    println(size_of<Header>())       // 8
    let mut hp = 100
    unsafe:                          // danger is always visible
        let p: *mut Int = ptr_mut_of(hp)
        *p = 9999
        asm!("nop")                  // only nop in this alpha
        println(strlen("hello bone".as_ptr()))
    println(hp)                      // 9999
    println(double_it!(21))
    let answer = comptime:
        6 * 7
    println(answer)
```

`bone audit file.bone` lists every unsafe/asm/extern/pointer site.
`#[packed]` removes struct padding. Pointer arithmetic works inside
`unsafe:`; cast to `Int` for pointer difference in this alpha.

## 9. Standard library

Import only what you use: `import std.math`, then call `math.max(3, 9)`.

- **Global** (no import): `println print eprintln panic assert assert_eq
  read_line input len range exit to_int to_float to_string parse_int
  parse_float abs min max clamp sqrt sin cos tan exp log floor ceil round pow`
- **std.math**: `abs min max clamp sqrt sin cos tan exp log floor ceil round
  pow pi e`
- **std.string**: `split join trim upper lower contains starts_with
  ends_with replace repeat len index_of parse_int parse_float`
- **std.list**: `map filter fold find any all sort reverse sum min max range`
- **std.map**: `new get set insert has remove keys values len`
- **std.file**: `read write append exists delete` — read/write/append/delete
  return `Result<_, String>`
- **std.json**: `parse stringify null bool int float string array object`;
  Json methods: `get at len kind as_int as_float as_bool as_string
  is_null/is_bool/is_int/is_float/is_string/is_array/is_object stringify`
- **std.time**: `now_ms sleep_ms format now_string`
- **std.random**: `seed next range float choice shuffle` (seeded =
  deterministic)
- **std.test**: `assert assert_eq`
- **std.sys**: `exit getenv platform arch` — `platform()` is
  `"linux"`/`"windows"`, `arch()` is `"x86_64"`/`"arm64"` per build target
- **std.net**: TCP/UDP/DNS/HTTP/HTTPS — table below
- **std.thread**: OS threads, channels, mutexes, atomics — table below
- **std.async**: `async fn` / `await` / `Future<T>` — table below

```bone
import std.file
import std.json

fn main():
    file.write("demo.txt", "native bone\n").unwrap()
    print(file.read("demo.txt").unwrap())
    let doc = json.parse("\{\"hp\": 75\}").unwrap()
    println(doc.get("hp").unwrap().as_int().unwrap())
```

### std.net — networking

`import std.net`, then call `net.tcp_connect(...)`. Types:
`TcpStream`, `TcpListener`, `UdpSocket`. Every fallible call returns
`Result<_, String>` (use `?` or `.unwrap()`). `tcp_read` returning an
empty string means EOF. `http_get`/`http_post` accept `http://` and
`https://`; `resolve` is IPv4 DNS; a non-2xx HTTP status is `Err`, not
a body.

**TLS/https, precisely:** `https://` works on Linux via the system `openssl` command (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl` — the command, not libssl alone); certificate + hostname verification is always on (system CA store, or `BONE_CA_BUNDLE` / `SSL_CERT_FILE` override; no way to disable it), TLS >= 1.2, and each https request spawns an `openssl` process. On Windows https returns an honest `Err` (no TLS backend yet). No proxy, client certificates, or revocation checking.

| Function | Signature | Notes |
|---|---|---|
| `net.tcp_connect` | `(host: String, port: Int) -> Result<TcpStream, String>` | host may be a name or IPv4 literal |
| `net.tcp_listen` | `(port: Int) -> Result<TcpListener, String>` | port `0` = ephemeral; read it back with `listener_port` |
| `net.listener_port` | `(listener: TcpListener) -> Int` | actual bound port |
| `net.tcp_accept` | `(listener: TcpListener) -> Result<TcpStream, String>` | blocks until a client connects |
| `net.tcp_read` | `(stream: TcpStream, max_bytes: Int) -> Result<String, String>` | empty string = EOF |
| `net.tcp_write` | `(stream: TcpStream, data: String) -> Result<Int, String>` | bytes written |
| `net.tcp_close` | `(stream: TcpStream)` | close the stream |
| `net.listener_close` | `(listener: TcpListener)` | stop listening |
| `net.tcp_set_timeout` | `(stream: TcpStream, ms: Int) -> Result<Unit, String>` | read/write timeout |
| `net.udp_bind` | `(port: Int) -> Result<UdpSocket, String>` | port `0` = ephemeral |
| `net.udp_port` | `(socket: UdpSocket) -> Int` | actual bound port |
| `net.udp_send` | `(socket: UdpSocket, host: String, port: Int, data: String) -> Result<Int, String>` | bytes sent |
| `net.udp_recv` | `(socket: UdpSocket, max_bytes: Int) -> Result<String, String>` | one datagram's payload; blocks |
| `net.udp_close` | `(socket: UdpSocket)` | close the socket |
| `net.resolve` | `(host: String) -> Result<String, String>` | DNS name → IPv4 address |
| `net.http_get` | `(url: String) -> Result<String, String>` | `http://` or `https://` (Linux TLS, see above); non-2xx = `Err`; returns body |
| `net.http_post` | `(url: String, body: String, content_type: String) -> Result<String, String>` | `http://` or `https://` (Linux TLS, see above); non-2xx = `Err`; returns body |

```bone
import std.net

fn main():
    let listener = net.tcp_listen(0).unwrap()   // 0 = ephemeral port
    println("listening on {net.listener_port(listener)}")
    net.listener_close(listener)
    println(net.resolve("localhost").unwrap())
```

See `examples/http_server.bone` and `examples/http_client.bone` for a
full HTTP request/response pair on localhost, and
`examples/https_client.bone` for https.

### std.thread — threads, channels, mutexes, atomics

`import std.thread`, then call `thread.spawn(...)`. Threads are real
OS threads. The safe ways to share data are channels, mutexes, and
atomics: **mutating a shared `Vec`/`Map`/`String` from two threads is
a data race** — there is no borrow checker yet to stop you, and the
result is undefined. For task-style concurrency see `std.async`
below (same thread-per-task model).

| Function | Signature | Notes |
|---|---|---|
| `thread.spawn` | `(f: fn() -> Unit) -> handle` | start an OS thread running `f`; returns a handle for `join` |
| `thread.join` | `(handle)` | block until that thread finishes |
| `thread.sleep_ms` | `(ms: Int)` | sleep the current thread |
| `thread.yield` | `()` | yield the CPU to another thread |
| `thread.channel` | `() -> Channel<T>` | create a channel; T inferred from send/recv or annotation `let ch: Channel<Int> = thread.channel()` |
| `thread.send` | `(ch, value: T)` | send a value (copy) to the channel |
| `thread.recv` | `(ch: Channel<T>) -> T` | blocks; panics if closed and drained |
| `thread.try_recv` | `(ch) -> Option<T>` | non-blocking; `None` if nothing is waiting |
| `thread.channel_close` | `(ch)` | close; receivers drain what remains, then get `None` |
| `thread.mutex_new` | `() -> mutex` | create a mutex |
| `thread.lock` | `(mutex)` | block until acquired |
| `thread.unlock` | `(mutex)` | release |
| `thread.atomic_new` | `(initial: Int) -> atomic` | create an atomic integer |
| `thread.atomic_load` | `(atomic) -> Int` | read |
| `thread.atomic_store` | `(atomic, value: Int)` | write |
| `thread.atomic_add` | `(atomic, delta: Int) -> Int` | add; returns the new value |
| `thread.atomic_cas` | `(atomic, expected: Int, value: Int) -> Bool` | compare-and-swap; true if it swapped |

```bone
import std.thread

fn main():
    let ch = thread.channel()
    let worker = || thread.send(ch, 42)   // closure captures ch by value
    let handle = thread.spawn(worker)
    println(thread.recv(ch))     // 42
    thread.join(handle)
    let counter = thread.atomic_new(0)
    println(thread.atomic_add(counter, 1))   // 1
```

See `examples/threads.bone`.

### std.async — async/await

`import std.async`. An `async fn` call **starts its task immediately**
and returns a `Future<T>`; inside another `async fn`, `await future`
waits for the value. In plain `fn main`, wait with
`async.block_on(future)`. `fn main`, `#[test]`, trait, and `extern`
functions cannot be `async`.

```bone
import std.async

async fn square(n: Int) -> Int:
    await async.sleep_ms(50)
    return n * n

fn main():
    let a = square(3)   // task starts now
    let b = square(4)   // runs concurrently with a
    println(async.block_on(a) + async.block_on(b))   // 25
```

| Function | Signature | Notes |
|---|---|---|
| `async.spawn` | `(f: fn() -> T) -> Future<T>` | run a closure as a task; captures come along |
| `async.sleep_ms` | `(ms: Int) -> Future<Unit>` | completes after `ms`; `await` it inside an `async fn` |
| `async.block_on` | `(future: Future<T>) -> T` | block the current thread until done |
| `async.try_await` | `(future: Future<T>) -> Option<T>` | non-blocking; `None` if not finished |
| `async.timeout` | `(future: Future<T>, ms: Int) -> Option<T>` | wait at most `ms`; the task keeps running after a timeout |
| `async.join_all` | `(futures: Vec<Future<T>>) -> Vec<T>` | results in list order |
| `async.select` | `(futures: Vec<Future<T>>) -> T` | first to finish; losers keep running and can still be awaited |

**Honest model:** thread-per-task — each task is a real OS thread (the
same spawn `std.thread` uses); there is no event loop. At most **511
tasks can be live at once** (spawning past that is a clean panic, not a
hang). There is **no cancellation**: `timeout`/`select` never stop a
task. A **panic inside a task exits the whole process**. Blocking IO
inside a task blocks only that task's thread, so other tasks still
run. `block_on`/`timeout`/`join_all`/`select` wait by blocking the
current task's thread — inside an `async fn`, prefer `await`.

> **Warning — no borrow checker yet:** async tasks are real threads,
> so the thread warning above applies unchanged. Mutating a shared
> `Vec`/`Map`/`String` from two async tasks (or a task and `main`)
> is a **data race** and the result is undefined; the compiler
> cannot catch it. Share data through channels, mutexes, or atomics
> (`std.thread`), or give each task its own copy.

See `examples/async.bone` and `examples/async_server.bone`.

### Editor support — `bone lsp`

`bone lsp` (stdio) provides diagnostics, hover, completion, go-to-definition, and document symbols; the VS Code extension in `editors/vscode/` is not on the Marketplace (`npm install` needed), package dependencies are not resolved in the editor, and diagnostics show one error at a time.
The extension also provides syntax highlighting without the server.
No formatting, rename, references, or semantic tokens yet.

## 10. Tests in Bone

```bone
fn add(a: Int, b: Int) -> Int:
    return a + b

#[test]
fn test_add():
    assert_eq(add(2, 3), 5)
```

Run with `bone test file.bone`.

## 11. Honest limits (v0.3.0-alpha)

- `asm!` supports only `asm!("nop")`; other asm is a compile error.
- `comptime` is a subset: consts + in-function blocks (lets + final value),
  const evaluator covers literals/consts/arithmetic/Vec consts/pure calls.
  Top-level `comptime:` blocks are rejected with guidance.
- Macros are declarative expression macros only.
- No dynamic trait objects or borrow checker/lifetimes in this alpha.
- Async: thread-per-task (max 511 live tasks), no cancellation, no
  event loop; a task panic exits the process; blocking IO blocks that
  task's thread.
- LSP: one diagnostic at a time, package dependencies not resolved in
  the editor, VS Code extension not on the Marketplace (`npm install`
  needed), no formatting/rename/references yet.
- Networking: https is Linux-only (system `openssl` command >= 1.1.1,
  verification always on, one `openssl` process per request; Windows
  https returns `Err`; no proxy/client certs/revocation), IPv4 DNS, no
  HTTP/2 or connection pooling; non-2xx HTTP status is `Err`.
- Packages: path + git dependencies only (**no central registry**, no
  version solver); a version-only dependency is an error.
- Threads: real OS threads, but no borrow checker — mutating a shared
  Vec/Map/String across threads is a data race. Channels, mutexes,
  and atomics are the safe paths.
- Closures capture by value. Map iteration order is hash order.
- Memory: bump + free-list arena for small allocations (chunks kept until
  exit), dedicated OS mappings returned on free for allocations ≥256 KiB,
  no GC. Recursion is depth-guarded (limit 10000, clean panic exit 101;
  guard elided only where recursion is provably bounded).
- Builds are optimized by default (`bone build`/`run`/`test`,
  Cranelift `opt_level=speed`); `--debug` selects unoptimized codegen.
  Overflow/bounds checks are elided only where proven unnecessary —
  unproven checks still panic with file:line, exit 101.
- Map hashing uses a fixed seed (wyhash-style, cached hashes): fast, but
  not hash-flooding (DoS) resistant. Published benchmarks with caveats:
  `benchmarks/RESULTS.md`.
- Linux binaries are static PIEs with ASLR (NX/RELRO/BIND_NOW/stripped,
  self-relocating, no dynamic linker/libc); Windows
  binaries use NXCompat + ASLR flags. ARM64 target is Linux ARM64.
- Platform verification: Linux x86_64 executables are built and run
  natively in tests. Windows x86_64 has been executed locally under Wine only and
  Linux ARM64 locally under QEMU only; neither is verified on physical
  hardware, and GitHub CI is implemented locally only — not committed
  to GitHub and never executed there. See the verification matrix in
  `README.md` ("Platform support and verification").
- Self-hosting: Stage 0 compiler is Rust + Cranelift (reference +
  bootstrap seed). Stage 2 is done: the compiler under `selfhost/`
  (frontend, codegen, x86_64 encoder/ELF writer, runtime) is written
  in Bone and compiles itself to a byte-identical fixed point on
  Linux x86_64; parity 180/180 comparisons across the documented
  test corpus (60 files) — a finite corpus, not proof of complete
  compiler equivalence; the checker is a documented subset (see
  `selfhost/README.md`). Stage 2 limits: Linux x86_64 only, https
  `Err`, small extern shim set, path deps only, never-freeing
  allocator, insertion-order maps. Stage 3 retires Rust to a frozen
  seed.
