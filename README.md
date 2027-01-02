# Bone

**Bone** is an experimental, serious general-purpose programming language
in the spirit of Rust, built to compile **directly to native machine
code** — no bytecode, no VM, no interpreter, no transpiling to another
language.

> **Status: Bone v0.4.1-alpha, early alpha.** New in v0.4.1-alpha:
> Rust-level error messages in both compilers — source snippet with
> caret underline, "did you mean" suggestions, up to 10 errors per
> `bone check`, and runtime panics that carry `file:line:column`
> (index panics included). The website playground got a real editor
> (line numbers + syntax highlighting) with a terminal below.
> Earlier v0.4.0-alpha:
> **Stage 2 self-hosting** — codegen, x86_64 encoder + ELF writer, and
> runtime written in Bone itself (`selfhost/`); the Bone-written
> compiler compiles itself to a byte-identical fixed point on Linux
> x86_64 (no Rust/Cranelift/clang/linker on that path; honest limits
> in [`selfhost/README.md`](selfhost/README.md)). Earlier v0.3.0-alpha:
> TLS/https in `std.net` `http_get`/`http_post` (Linux, via the system
> `openssl` command — see [Networking](#networking-threads-and-async)
> for the exact limits; Windows https is an honest `Err` for now),
> async/await (`async fn` -> `Future<T>`, `std.async`, thread-per-task),
> and a language server (`bone lsp`, stdio) with a VS Code extension in
> `editors/vscode/` (not on the Marketplace yet). Earlier: v0.2.1-alpha
> added an optimization pass (optimized builds by default — `--debug`
> for unoptimized) and published benchmarks in
> [`benchmarks/`](benchmarks/RESULTS.md); v0.2.0-alpha added a package
> manager (`bone.toml` + `bone.lock`, path and git dependencies — no
> central registry yet), `std.net`, and `std.thread`. Bone is a young,
> experimental compiler project — not production-ready. Syntax, stdlib,
> and behavior may still change, and some headline features are
> documented subsets (see [Known limitations](#known-limitations) and
> `FEATURES.md` for the honest implemented-vs-subset-vs-not-yet list).

## Features at a glance

Bone's goals keep their Filipino names, with the precise English meaning
next to each:

- **Mabilis (fast)** — AOT native code, small static executables
  (hello-world measured at 131,880 bytes on Linux x86_64; see
  [`benchmarks/RESULTS.md`](benchmarks/RESULTS.md)), no
  garbage-collector pauses. Published benchmarks there show Bone fastest
  at startup and ahead of Rust/Go/Python on the hashmap task, roughly
  tied with Go on sort/loopsum, and still behind Rust/C on fib/matmul —
  read the caveats before quoting.
- **Madaya (low-level trick power)** — power when you ask for it, always
  visible in the code: `unsafe:` blocks, raw pointers, pointer
  arithmetic, bit operations, `#[repr(C)]` / `#[packed]` layout,
  `extern "C"` FFI, plus current subsets of `comptime` (consts +
  in-function blocks only), macros (declarative expression macros only),
  and `asm!` (currently `asm!("nop")` only — anything else is a clear
  compile error). `bone audit` lists every unsafe site.
- **Secured na nakakamatay (literally "secured to a deadly degree")** —
  the aspiration, stated precisely as: **memory safety by default, with
  explicit unsafe escape hatches.** So far that means no null (`Option`
  instead), `Result` + `?` instead of exceptions, bounds checks, integer
  overflow checks, checked casts, and hardened binaries where the OS
  supports it (NX stack, RELRO, Windows NXCompat + ASLR flags). This is
  a design goal backed by the checks above, not a proven security
  guarantee — Bone has had no independent security audit or fuzzing
  campaign yet (see `SECURITY.md`).
- **Madali sa tao at AI (easy for humans and AI)** — one obvious way to
  do things, clear errors with file + line + hint, `bone check --json`
  machine-readable diagnostics for AI tools, one deterministic formatter
  style.

## Syntax example

```bone
fn main():
    let mut hp = 100
    hp = hp - 35
    println("HP {hp}")
```

Blocks are colon + 4-space indent (no braces, no semicolons). The full
language reference is `LANGUAGE.md`; this README only introduces the
project.

## Installation

There is no prebuilt compiler release yet: you build the compiler
(Stage 0, written in Rust) from source. (Bone's own package manager
for Bone projects — `bone init` / `bone add` — is separate; see
[Packages](#packages) below.)

### Prerequisites

- **Rust toolchain** (`cargo` + `rustc`, stable) — to build the compiler.
  Install via <https://rustup.rs> if you don't have it.
- **`clang` + `ld.lld`** on PATH — the compiler embeds its freestanding
  native runtime (`runtime/bone_runtime.c`, no libc) and uses these to
  assemble/link Linux x86_64 and Linux ARM64 executables.
- **Additionally `lld-link` + `llvm-dlltool`** on PATH — only needed for
  `--target windows` (linking the `.exe` and generating the kernel32
  import library).

On Debian/Ubuntu, the `clang` and `lld` packages provide all four tools
(versioned names like `lld-link-18` also work if the unversioned name is
missing — Bone tries both).

### Build

From the repository root:

```sh
cargo build --release      # produces target/release/bone
cp target/release/bone ./bone
./bone --version           # bone 0.3.0-alpha
```

Invoke it as `./bone` from the repo root, or use the full path
`target/release/bone`. Nothing is installed system-wide by the build.

### Optional: put `bone` on your PATH

Linux/macOS shell:

```sh
mkdir -p ~/.local/bin
cp target/release/bone ~/.local/bin/bone   # ensure ~/.local/bin is on PATH
bone --version
```

Windows (PowerShell, after building with a Windows Rust toolchain —
note the built compiler itself is only verified on Linux x86_64 so far,
see the verification matrix below):

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE\bin"
Copy-Item target\release\bone.exe "$env:USERPROFILE\bin\bone.exe"
# add $env:USERPROFILE\bin to your user PATH, then open a new terminal
bone --version
```

The examples below write `bone`; if you skipped the PATH step, read that
as `./bone`.

## Quick start

```sh
bone new myproj            # create a project (main.bone + bone.toml)
bone run myproj/main.bone  # compile to native code and run
# Hello from Bone!

bone init                  # same scaffold, in the current directory
bone add mylib --path ../mylib          # add a path dependency
bone add other --git https://example.com/other.git --tag v0.1.0

bone build main.bone --target linux     # Linux x86_64 executable (optimized by default; --debug = unoptimized)
bone build main.bone --target windows   # cross-compile a Windows .exe
bone build main.bone --target arm64     # Linux ARM64 executable
bone check main.bone       # type-check only
bone check --json main.bone
bone fmt main.bone         # official formatting
bone test main.bone        # run #[test] functions
bone audit main.bone       # list unsafe / asm / extern sites
bone lsp                   # language server (stdio, for editors)
```

## Packages

A project is a folder with a `bone.toml`:

```toml
[package]
name = "myproj"
version = "0.1.0"
edition = "2027"

[dependencies]
mylib = { path = "../mylib" }
other = { git = "https://example.com/other.git", tag = "v0.1.0" }
```

- `bone new <name>` / `bone init` scaffold a project;
  `bone add <name> --path <dir>` or
  `bone add <name> --git <url> [--rev <sha> | --tag <tag> | --branch <name>]`
  records a dependency in `bone.toml`.
- `bone build` / `run` / `check` / `test` resolve dependencies,
  write a deterministic `bone.lock` (exact revisions + checksums),
  and cache fetched git dependencies under `~/.cache/bone`.
- Import a dependency module as `import mylib.greeter`, then call
  `greeter.greet(...)` — `pub` visibility is enforced as usual.
- **No central registry yet.** Path and git dependencies only; a
  version-only dependency (`mylib = "1.0"`) is an honest error, not a
  silent no-op. Details: `docs/package-manager.md`.

## Networking, threads, and async

`std.net` — TCP, UDP, DNS (IPv4), and HTTP/HTTPS. All fallible calls
return `Result<_, String>`; `tcp_read` returning an empty string means
EOF; `http_get`/`http_post` treat a non-2xx status as `Err` and accept
both `http://` and `https://` URLs. `https://` works on Linux via the system `openssl` command (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl` — the command, not libssl alone); certificate + hostname verification is always on (system CA store, or `BONE_CA_BUNDLE` / `SSL_CERT_FILE` override; no way to disable it), TLS >= 1.2, and each https request spawns an `openssl` process. On Windows https returns an honest `Err` (no TLS backend yet). No proxy, client certificates, or revocation checking.

```bone
import std.net

fn main():
    let listener = net.tcp_listen(0).unwrap()   // 0 = ephemeral port
    println("listening on {net.listener_port(listener)}")
    net.listener_close(listener)
    let body = net.http_get("http://127.0.0.1:8080/").unwrap()
    println(body)
```

`std.thread` — OS threads with channels, mutexes, and atomics. The
safe paths are channel/mutex/atomic; mutating a shared
`Vec`/`Map`/`String` from two threads is a data race (no borrow
checker yet).

Async/await: `async fn` returns `Future<T>` and starts immediately; `await` inside an `async fn`, plus `std.async` spawn/sleep_ms/block_on/try_await/timeout/join_all/select. Thread-per-task (max 511 live tasks, no cancellation, a task panic exits the process, blocking IO blocks only that task's thread).
See `examples/async.bone` and `examples/async_server.bone`.

> **Concurrency warning (threads and async tasks alike):** Bone has
> **no borrow checker yet**, so the compiler cannot stop data races.
> Mutating a shared `Vec`/`Map`/`String` from two threads or two
> async tasks is a **data race (undefined behavior)**. The safe ways
> to share data are channels, mutexes, and atomics (`std.thread`);
> give each task its own copy, or guard shared state with a mutex.
> See the borrow-checker plan in `docs/production-roadmap.md`.

Editor support: `bone lsp` (stdio) provides diagnostics, hover, completion, go-to-definition, and document symbols; the VS Code extension in `editors/vscode/` is not on the Marketplace (`npm install` needed), package dependencies are not resolved in the editor, and diagnostics show one error at a time.

```bone
import std.thread

fn main():
    let ch = thread.channel()
    let worker = || thread.send(ch, 42)
    let handle = thread.spawn(worker)
    println(thread.recv(ch))   // 42
    thread.join(handle)
```

Full API tables: `LANGUAGE.md` §9. Runnable demos:
`examples/http_server.bone`, `examples/http_client.bone`,
`examples/https_client.bone`, `examples/threads.bone`,
`examples/async.bone`, `examples/async_server.bone`.

## Benchmarks

Reproducible benchmarks vs Rust, C, Go, and Python live in
[`benchmarks/`](benchmarks/RESULTS.md) (sources, `run.py`, raw
`results.json`, methodology, and caveats). Headline, median ms on an idle
shared VM (lower is better; process startup included):

| Task | Bone | Rust | C | Go | Python |
|---|---:|---:|---:|---:|---:|
| fib | 141.8 | 44.6 | 42.1 | 79.0 | 1593.2 |
| loopsum | 62.3 | 1.4 | 0.9 | 60.0 | 10362.1 |
| sort | 168.0 | 34.6 | 226.5 | 171.2 | 785.9 |
| string | 5.7 | 4.7 | 0.9 | 7.5 | 30.9 |
| hashmap | 315.9 | 453.6 | 196.5 | 447.9 | 518.9 |
| matmul | 69.2 | 14.1 | 14.1 | 24.5 | 3261.6 |
| hello | 0.3 | 1.2 | 0.9 | 1.7 | 25.8 |

Honest reading: fastest startup, hashmap ahead of Rust/Go/Python, sort
ahead of C and tied with Go, string close behind Rust, ahead of Go — and fib/matmul/sort
still well behind Rust/C (Cranelift has no LLVM-style vectorizer or
closed-form loop optimization, and Bone keeps overflow/bounds/depth
checks). loopsum Rust/C is a closed-form result, not like-for-like work.
Full caveats, binary sizes, and the pre-optimization run (measured under
concurrent load, so absolute before/after times are not directly
comparable) are in `benchmarks/RESULTS.md`.

## Architecture

```text
.bone source
  -> lexer (INDENT/DEDENT)
  -> parser
  -> type checker
  -> Cranelift backend (native machine code)
  -> linker (ld.lld / lld-link, freestanding runtime, no libc)
  -> standalone executable
```

Details: [`docs/architecture/compiler-pipeline.md`](docs/architecture/compiler-pipeline.md)
and [`docs/architecture/runtime-abi.md`](docs/architecture/runtime-abi.md);
the runtime contract is also in `runtime/README.md`.

## Platform support and verification

This matrix is the single source of truth for verification claims in
this repository. Other documents link here instead of restating it.

| Target | Output | Built | Executed | Physical hardware | GitHub CI |
|---|---|---|---|---|---|
| `--target linux` (Linux x86_64) | ELF, static PIE, stripped | Yes | **Yes — native run verified** locally | Yes (the build machine) | Not run (see below) |
| `--target windows` (Windows x86_64) | PE32+ `.exe`, kernel32 only | Yes | **Locally under Wine only** | **Not verified** on real Windows hardware | Not run (see below) |
| `--target arm64` (Linux ARM64) | ELF, static PIE, stripped | Yes | **Locally under QEMU only** | **Not verified** on real ARM64 hardware | Not run (see below) |

Precisely:

- Linux x86_64 executables are built and run natively; this is the only
  natively verified target.
- Windows x86_64 executables have been executed **locally under Wine
  only** (a compatibility layer, not Windows), and Linux ARM64
  executables **locally under QEMU only** (an emulator, not ARM64
  hardware). Neither target is verified on its physical hardware or
  real operating system yet.
- **GitHub CI is not operational.** A workflow
  (`.github/workflows/ci.yml`, `cargo test` + Wine/QEMU cross-run
  checks) is **implemented locally only**: it is **not committed to
  GitHub** (the automation connector gets 403 on workflow files) and has
  **never been executed on GitHub**. Until the owner adds it through the
  GitHub web UI (`docs/github-setup.md`) and a run passes there, no CI
  verification exists. Do not describe CI as added, running, or passing.

Test counts, kept separate because they measure different layers
(v0.4.0-alpha snapshot; see `docs/AUDIT-v0.3.0.md` for how the
v0.3.1 counts were checked):

| Layer | Command | Count |
|---|---|---:|
| Compiler test suite | `cargo test --release` | 298 tests (incl. Stage 2 fixed-point) |
| C runtime smoke test | `runtime/test_main.c` (see `runtime/README.md`) | 203 checks |
| Stage 0 / self-hosted parity | `python3 selfhost/parity.py` | 180/180 comparisons across 60 files |
| Stage 2 examples vs Stage 0 | `python3 selfhost/stage2_test.py` | 11/11 match stdout + exit |

For history: v0.2.1-alpha had **201** `cargo test` tests (the "234"
that briefly appeared in its changelog entry belongs to v0.3.0; v0.3.0 itself had 234); the
runtime smoke count and the parity comparison count are separate
numbers and were never part of either cargo total.

## Examples

In `examples/`: `hello`, `player` (struct/enum/match), `calculator`
(args), `sorting` (closures), `json_demo`, `file_tool`, `text_game`
(interactive), `madaya` (unsafe/pointers/repr), `modules_main` +
`greeter` (modules), `http_server` + `http_client` (`std.net` on
localhost), `https_client` (TLS/https), `threads` (`std.thread`
channels/atomics), `async` + `async_server` (async/await). Run one
with `bone run examples/player.bone`.

## Documentation

- [`LANGUAGE.md`](LANGUAGE.md) — every implemented feature + stdlib,
  with runnable examples and an honest limits section.
- [`FEATURES.md`](FEATURES.md) — feature/status list: implemented vs
  subset vs not-yet.
- [`docs/architecture/compiler-pipeline.md`](docs/architecture/compiler-pipeline.md)
  — compiler stages and module boundaries.
- [`docs/architecture/runtime-abi.md`](docs/architecture/runtime-abi.md)
  — runtime value representation, entry points, and ABI rules.
- [`runtime/README.md`](runtime/README.md) — native runtime contract.
- [`selfhost/README.md`](selfhost/README.md) — Stage 2 compiler written
  in Bone (frontend + codegen + runtime), fixed-point proof, parity
  harness, and honest limits.
- [`docs/SPEC.md`](docs/SPEC.md) / [`docs/SYNTAX.md`](docs/SYNTAX.md) —
  the original design spec and Style B indent syntax law (the superseded
  braces draft is archived at `docs/archive/SYNTAX-braces-v1.md`).
- [`docs/AUDIT-v0.3.0.md`](docs/AUDIT-v0.3.0.md) — our own audit of
  v0.3.0-alpha: what was run, what was only read, findings with
  evidence (not an independent security audit).
- [`docs/AUDIT-v0.1.0.md`](docs/AUDIT-v0.1.0.md) — pre-release audit
  with evidence (historical snapshot; see its update note).
- [`docs/github-setup.md`](docs/github-setup.md) — owner steps for repo
  metadata, the CI workflow file, and the alpha release.
- [`docs/package-manager.md`](docs/package-manager.md) — `bone.toml`,
  `bone.lock`, path/git dependencies (no central registry yet).
- [`docs/production-roadmap.md`](docs/production-roadmap.md) — what
  production still needs (borrow checker, registry, CI, hardware
  verification, and the remaining TLS/async/LSP limits).
- [`benchmarks/RESULTS.md`](benchmarks/RESULTS.md) — published
  benchmarks vs Rust/C/Go/Python with methodology and caveats
  (sources + `run.py` in `benchmarks/`).
- [`CHANGELOG.md`](CHANGELOG.md) — release notes (v0.4.1-alpha current;
  v0.1.0 alpha relabel kept as history).
- [`REVIEW-FIXES.md`](REVIEW-FIXES.md) — audit/review fix trail.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — how to build, test, and
  contribute.
- [`SECURITY.md`](SECURITY.md) — supported versions and how to report
  security issues.

## Known limitations

Honest alpha limits (full list in `FEATURES.md` / `LANGUAGE.md` §11):

- `asm!` is `asm!("nop")`-only; `comptime` and macros are documented
  subsets; trait dispatch is static only.
- No borrow checker/lifetimes yet. Async is thread-per-task (max 511
  live tasks, no cancellation); the LSP shows one diagnostic at a time
  and does not resolve package dependencies in the editor.
- Networking: https is Linux-only for now (system `openssl` command,
  verification always on; Windows https returns `Err`); DNS resolution
  is IPv4. The package manager has **no central registry yet** (path
  and git dependencies only; a version-only dependency is an error).
- Threads are real OS threads, but there is no borrow checker:
  mutating a shared `Vec`/`Map`/`String` from two threads is a data
  race. Use channels, mutexes, or atomics (`std.thread`) instead.
- Large allocations (≥256 KiB) return to the OS on free; small-object
  arena chunks are kept until exit, so small-allocation spikes are not
  returned.
- Recursion is depth-guarded (call depth limit 10000, clean panic exit
  101 instead of a segfault); the guard counts calls, not stack bytes,
  so functions with very large frames have less headroom.
- Windows/ARM64 verification and CI status: see the
  [verification matrix](#platform-support-and-verification) above —
  Wine/QEMU locally only, no physical-hardware verification, GitHub CI
  not committed and never executed.

## Roadmap: self-hosting

Stage 0: compiler written in Rust + Cranelift (reference compiler and
bootstrap seed). Stage 1 (done): frontend in Bone. **Stage 2 (done,
v0.4.0-alpha): codegen, x86_64 encoder + ELF writer, and runtime in
Bone; the Bone-written compiler compiles itself to a byte-identical
fixed point** (1,053,285 bytes, SHA-256
`f880a2de2f9d756b22ae80d1cdc833d57bf066868176e78d505b144136b0959c`;
proof and limits in `selfhost/README.md`). Parity is **180/180
comparisons across the documented test corpus (60 files)** — a finite
corpus, so this does not establish complete compiler equivalence; the
checker remains a documented subset. Stage 2 backend is Linux x86_64
only, https is an honest `Err` there, and its allocator never frees.
Stage 3: Rust retired to a frozen seed.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Security reports:
[`SECURITY.md`](SECURITY.md).

## Name note

An older "Bone Lisp" exists, so publishing/selling as just "Bone" may
conflict. Personal use is fine.

## License

MIT. The root `LICENSE` file in the GitHub repository contains the
MIT license text, and `Cargo.toml` declares `license = "MIT"`. (Some
older local checkouts/snapshots may not have the `LICENSE` file yet —
sync from the repository if yours is missing it; the license itself
is MIT either way.)
