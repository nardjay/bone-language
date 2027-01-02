# Bone v0.4.1 (alpha) — Feature / Status List

Honest status of every spec item. Nothing is faked: a feature is either
implemented and tested, a real documented subset, or listed as not-yet.

## Implemented and tested

### Toolchain
- `bone new <name>` / `bone init` — project scaffold (main.bone +
  bone.toml), runnable immediately
- Package manager: `bone add <name> --path <dir>` /
  `--git <url> [--rev|--tag|--branch]`; `bone build`/`run`/`check`/`test`
  resolve dependencies from `bone.toml` ([package] name/version/edition,
  [dependencies] path or git), write a deterministic `bone.lock` with
  checksums, cache git deps in `~/.cache/bone`, import as
  `import depname.module`. No central registry yet — version-only
  dependencies error honestly (see `docs/package-manager.md`)
- `bone run` — compile to native code and run (host Linux x86_64), `-- args`;
  optimized by default since v0.2.1-alpha (`--debug` = unoptimized
  `opt_level=none`, `--release` still accepted; same for `build`/`test`)
- `bone build --target linux|windows|arm64` — cross-compile native executables
- `bone check` / `bone check --json` — type-check; up to 10 errors with
  source snippet + caret underline + did-you-mean suggestion;
  `--json` machine-readable diagnostics (incl. `suggestion` field).
  Parse errors report the first one only
- `bone fmt` / `bone fmt --check` — deterministic formatter, idempotent
- `bone test` — runs `#[test]` functions natively (optimized by default)
- `bone audit` — lists unsafe/asm/extern/pointer sites with file:line
- Self-hosting Stage 2: the compiler in `selfhost/` is written in Bone
  (frontend + stack-machine codegen 7,690 lines + x86_64 encoder/ELF
  writer + Bone runtime) and compiles itself to a byte-identical
  fixed point on Linux x86_64, shelling out to nothing. Limits:
  Linux x86_64 only, https `Err` (no TLS), small `extern "C"` shim
  set, path package deps only, never-freeing bump allocator,
  insertion-order maps. See `selfhost/README.md`
- `bone lsp` — language server over stdio: diagnostics, hover,
  completion, go-to-definition, document symbols. VS Code extension in
  `editors/vscode/` (syntax highlighting + LSP client; **not on the
  Marketplace**, `npm install` needed). Limits: package dependencies
  are not resolved in the editor, no formatting/rename/references/
  semantic tokens yet

### Language
- Style B indent syntax: colon + 4-space blocks, tabs = error, `elif`,
  no semicolons (except inside `[T; N]` array types), one-line blocks
- Types after name, inference, `let` immutable / `let mut` / `const`
- Int (i64), Float (f64), Bool, String, Char, Byte, exact ints
  (I8..I64, U8..U64), checked casts with `as`
- String interpolation `"{hp}"`, escapes, raw strings `r"..."`,
  `\{` / `\}` for literal braces, nested strings in interpolation
- Functions: default args, named args, recursion, generics with trait bounds
- Closures `|x| expr` with by-value captures, function values `fn(Int) -> Int`
- Structs + `impl` methods (`self`, `mut self`), struct update `Player(..p, hp=50)`
- Enums with payloads, exhaustive `match`, patterns, guards, or-patterns,
  range patterns, match expressions
- Traits with default methods, static dispatch
- `Option` / `Result` + `?`, `if let`, `while let`, `let ... else:`
- Vec / Map / tuple / fixed array `[T; N]` literals and methods, including
  `Vec.with_capacity(n)` / `list.with_capacity(n)`, `vec.reserve(n)`,
  `vec.capacity()` (runtime also supports map reserve/with-capacity)
- Modules: `import greeter`, `import game.player`, `pub` visibility enforced,
  circular import detection
- Control flow: if/elif/else, while, loop, for (range/vec/map/string/array),
  labeled `break outer` / `continue`, ternary `a if cond else b`
- Operators: arithmetic, comparison (no chaining), `and`/`or`/`not` + `&&`/`||`/`!`,
  bit ops, shifts, ranges `0..10` / `0..=10`
- Safety checks at runtime: integer overflow, division by zero, index bounds,
  shift range, cast range — all panic with message + file:line:column,
  exit 101 (index panics included).
  Checks are elided only where the compiler proves they cannot fire
  (interval analysis for overflow, proven-in-range loop indices for
  bounds, provably bounded recursion for the depth guard); every
  unproven check still panics. Overflow checks branch on the overflow
  flag; Vec get/set/push have inline fast paths; small
  single-expression functions are inlined in optimized builds
- Errors: file:line:column, error code, message, source snippet with
  caret underline, fix-it hint, did-you-mean for typos (names, fields,
  methods, module functions, parameters, enum variants); `bone check`
  reports up to 10 independent errors (parse errors: first only)

### Madaya (low-level, always visible)
- `unsafe:` blocks, raw pointers `*T` / `*mut T`, deref read/write,
  pointer arithmetic, `ptr_of` / `ptr_mut_of`, `string.as_ptr()`
- `#[repr(C)]`, `#[packed]`, `size_of<T>()`, `align_of<T>()`
- `extern "C":` FFI declarations (calls require `unsafe:`)
- Declarative expression macros: `macro double_it(x): x + x`, call `double_it!(21)`
- `#[deprecated("...")]` warnings, `#[test]`

### Standard library
- Global: println/print/eprintln, panic, assert, assert_eq, read_line/input,
  to_int/to_float/to_string, parse_int/parse_float, len, range, exit,
  math aliases (abs/min/max/clamp/sqrt/sin/cos/tan/exp/log/floor/ceil/round/pow)
- `std.math` — abs/min/max/clamp, sqrt/sin/cos/tan/exp/log/floor/ceil/round/pow, pi/e
- `std.string` — split/join/trim/upper/lower/contains/starts_with/ends_with/
  replace/repeat/len/index_of/parse_int/parse_float
- `std.list` — map/filter/fold/find/any/all/sort/reverse/sum/min/max/range
- `std.map` — new/get/set/insert/has/remove/keys/values/len
- `std.file` — read/write/append/exists/delete (Result-returning)
- `std.json` — parse/stringify + null/bool/int/float/string/array/object builders
- `std.time` — now_ms/sleep_ms/format/now_string
- `std.random` — seed/next/range/float/choice/shuffle (deterministic per seed)
- `std.test` — assert/assert_eq
- `std.sys` — exit/getenv/platform/arch
- `std.net` — TCP (`tcp_connect`/`tcp_listen` (0 = ephemeral port)/
  `listener_port`/`tcp_accept`/`tcp_read` (empty = EOF)/`tcp_write`/
  `tcp_close`/`listener_close`/`tcp_set_timeout`), UDP (`udp_bind`/
  `udp_port`/`udp_send`/`udp_recv`/`udp_close`), `resolve` (IPv4 DNS),
  `http_get`/`http_post` (`http://` and `https://`, non-2xx = `Err`;
  https is Linux-only via the system `openssl` command, verification
  always on — see subsets below). Types
  `TcpStream`/`TcpListener`/`UdpSocket`; fallible calls return
  `Result<_, String>`
- `std.thread` — `spawn(fn() -> Unit)`/`join`, `sleep_ms`/`yield`,
  `channel<T>` with `send`/`recv` (blocks)/`try_recv`/`channel_close`,
  `mutex_new`/`lock`/`unlock`, `atomic_new`/`load`/`store`/`add`/`cas`
- `std.async` — `async fn` -> `Future<T>` (starts immediately),
  `await` inside an `async fn`, `spawn`/`sleep_ms`/`block_on`/
  `try_await`/`timeout`/`join_all`/`select`; thread-per-task
  (see subsets below)
- Methods on String/Vec/Map/Option/Result/Json/Int/Float/Bool/Char/array

## Real subsets (documented limits)

- `asm!` — only `asm!("nop")` in v0.3.0-alpha, on all targets. Any other asm is a
  clear compile error, never faked.
- `comptime` — const values and in-function `let x = comptime:` blocks with
  let-lines + a final value. Const evaluator covers literals, consts,
  arithmetic, Vec consts, and pure function calls with limited statements.
  Top-level `comptime:` blocks are rejected with guidance.
- Macros — declarative expression macros with parameter substitution only.
  No preprocessor, no token-stream macros.
- Traits — static dispatch only. No dynamic trait objects (`dyn`) in this alpha.
- Modules — duplicate *function* and *type* names (struct/enum/trait)
  across modules work (per-module namespacing, qualified `module.Type`
  syntax, ambiguity/private errors). Duplicate const/macro names are an
  error; cross-module const/macro namespacing is deferred — see
  `docs/module-namespacing-plan.md`. `pub` visibility is enforced.
- Formatter — line-based: indent normalization, spacing, sorted top imports,
  blank-line collapse. Preserves comments/strings; does not reprint the AST.
- Closures capture by value (snapshot at creation), not by reference.
- String `len()`/`slice`/`index_of` use byte indices; `s[i]` and iteration
  use codepoint indices. `char_count()` counts codepoints.
- Map/Json object iteration order is hash order (unspecified).
- Linux executables: static PIE (ET_DYN, ASLR, self-relocating `_start`,
  no dynamic linker/libc), NX stack, RELRO, BIND_NOW, stripped. Windows:
  NXCompat + DynamicBase + HighEntropyVA.
- Memory: bump + free-list arena for small allocations (16 MiB chunks kept
  until exit); allocations ≥256 KiB use a dedicated OS mapping and return
  to the OS on free (`munmap`/`VirtualFree`). No GC.
- Networking subset: `http_get`/`http_post` accept `http://` and
  `https://`. `https://` works on Linux via the system `openssl` command (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl` — the command, not libssl alone); certificate + hostname verification is always on (system CA store, or `BONE_CA_BUNDLE` / `SSL_CERT_FILE` override; no way to disable it), TLS >= 1.2, and each https request spawns an `openssl` process. On Windows https returns an honest `Err` (no TLS backend yet). No proxy, client certificates, or revocation checking.
  IPv4 DNS, no HTTP/2, no connection pooling — one-shot
  request/response helpers, non-2xx is `Err`.
- Threads subset: OS threads exist, but there is no borrow checker, so
  the compiler cannot stop data races. Mutating a shared
  Vec/Map/String from two threads is a data race (undefined behavior);
  channels, mutexes, and atomics are the safe paths.
- Async subset: `async fn` returns `Future<T>` and starts immediately; `await` inside an `async fn`, plus `std.async` spawn/sleep_ms/block_on/try_await/timeout/join_all/select. Thread-per-task (max 511 live tasks, no cancellation, a task panic exits the process, blocking IO blocks only that task's thread).
  There is no event loop; `fn main`, `#[test]`, trait, and `extern`
  functions cannot be `async`. `timeout`/`select` do not stop the
  losing task. **No borrow checker:** mutating a shared
  Vec/Map/String from two async tasks is a data race (undefined
  behavior), exactly as with `std.thread` — channels, mutexes, and
  atomics are the safe paths.
- Package manager subset: path + git dependencies only, no central
  registry, no version solver — a version-only dependency is an error.
- Capability-style stdlib is represented by explicit `import std.file` etc.;
  no separate capability declaration system yet.
- Recursion depth guard: call depth limit 10000 with a clean panic (exit
  101). Depth-based, not byte-based — very large frames reduce headroom.
  Elided only for provably bounded recursion; a stack-pointer limit check
  is not feasible in Cranelift today (documented, not faked).
- Map hashing is wyhash-style with cached hashes and a **fixed seed**:
  fast, but **not** hash-flooding (DoS) resistant like Rust's SipHash.
  Do not expose Bone maps to attacker-controlled keys expecting DoS
  resistance.
- Published benchmarks: `benchmarks/RESULTS.md` (vs Rust/C/Go/Python,
  with caveats). Bone leads on startup/hashmap, trails Rust/C on
  fib/matmul/sort — no blanket "fastest" claim.
- Pointer-pointer subtraction: cast to Int for pointer difference in this alpha.

## Not yet (roadmap, not in v0.4.1-alpha)

- Self-hosting Stage 3 — Stage 2 is done (Bone-written compiler,
  byte-identical fixed point, parity 180/180 across 60 files); that
  finite corpus does not establish complete compiler equivalence, and
  the checker remains a documented subset (see `selfhost/README.md`).
  Stage 3 retires Rust to a frozen seed; Stage 2 backend still needs
  Windows/ARM64 encoders, TLS, and an allocator that frees
- Full inline assembly per target
- Full comptime (arbitrary code at compile time)
- Dynamic trait objects
- Windows TLS backend, HTTP/2, IPv6 DNS, proxy/client-certificate/
  revocation support for https
- Async cancellation / event-loop executor (async today is
  thread-per-task, max 511 live tasks)
- Central package registry / version solver
- LSP formatting/rename/references, package-dependency resolution in
  the editor, Marketplace publishing (see `docs/production-roadmap.md`)
- Windows ARM64 target (ARM64 here is Linux ARM64)
- Borrow checker / lifetimes — this alpha uses heap values + allocator instead

## Platform verification

Linux x86_64 is built and run natively. Windows x86_64 has been executed locally under Wine only and
Linux ARM64 locally under QEMU only; neither is verified on physical
hardware, and GitHub CI is implemented locally only — not committed
to GitHub and never executed there. See the verification matrix in
`README.md` ("Platform support and verification").
