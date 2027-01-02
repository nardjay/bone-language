# Changelog

All notable changes to Bone are documented here.

## v0.4.1-alpha

Error messages to Rust level, in both compilers (Stage 0 Rust and
the Bone-written self-host), plus a real playground editor. Still
early alpha, not production-ready.

- **Source snippets**: compile errors now show the source line with
  a caret underline at the span, then the hint:
  `main.bone:3:13: error[E3101]: unknown name 'hreo'` followed by
  `3 |     println(hreo)` / `  |             ^^^^`.
  Tabs expand for alignment; lines over 100 chars are windowed
  around the column with `...`.
- **Did-you-mean**: typo suggestions (edit distance, only when
  close) for unknown names/functions/variables, struct fields,
  methods, module functions, named parameters, and enum variants.
  JSON diagnostics gain a compatible `"suggestion"` field.
- **Multi-error check**: `bone check` (text and `--json`) reports
  up to 10 independent checker errors, like the LSP already did.
  Parse/load errors still report the first one only.
- **Panic locations**: bounds, overflow, division by zero, cast,
  shift, stack-depth, unwrap/expect, assert, and user `panic(...)`
  all print `panic: <msg> at <file>:<line>:<column>`, exit 101
  unchanged, in both codegens/runtimes. Index panics previously had
  no location at all. Hot paths unchanged: location-aware runtime
  variants are only called on the slow/out-of-bounds path.
- **Out-of-memory message**: the Bone runtime's arena-reservation
  failure printed nothing (0-byte write) and exited 101; it now
  prints a real `panic: out of memory (could not reserve the
  16 GiB arena; ...)` message.
- **Playground editor**: mobile-first editor + terminal layout with
  line numbers, current-line highlight, and live syntax
  highlighting (transparent textarea over a highlighted overlay);
  surrounding text shrunk to one bar + one note line. Same API and
  limits; embedded compiler re-embedded from the new fixed point.
- **Phone (ARM64)**: `Target::host()` so `bone run`/`build` default
  to ARM64 when the compiler itself runs on ARM64 (Termux). A static
  aarch64-musl build of the compiler (4.0 MB) was verified under
  qemu-aarch64 compiling `examples/player.bone` to a native ARM64
  static-PIE that runs; on the phone it still needs Termux
  `pkg install clang lld` (~65-110 MB download) because Stage 0
  shells out to clang (runtime C) + ld.lld (link). The self-contained
  Bone-written compiler remains x86_64-only until ARM64 codegen lands.
- **Verification**: 298 tests, parity 180/180 across 60 files,
  fixed point re-verified byte-identical (1,053,285 bytes,
  SHA-256 `f880a2de2f9d756b22ae80d1cdc833d57bf066868176e78d505b144136b0959c`).

## v0.4.0-alpha

Stage 2 self-hosting: codegen written in Bone, and the Bone-written
compiler compiles itself to a byte-identical fixed point. Still early
alpha, not production-ready.

- **Bone-written codegen** (`selfhost/codegen.bone`, 7,690 lines):
  stack-machine lowering to x86_64, with its own encoder + ELF writer
  (`selfhost/emit.bone`, 278 lines) and a runtime written in Bone
  (`selfhost/runtime_src.bone`, 3,974 lines, embedded via
  `selfhost/runtime_embed.bone`). The Bone-written path shells out to
  nothing: no Rust `bone`, no Cranelift, no clang, no linker. It
  writes a static Linux x86_64 ELF directly (output needs `chmod +x`;
  Bone `std.file` has no permission API yet).
- **Fixed point verified**: Stage 0 builds `selfhost/main.bone` ->
  `bone2`; `bone2` builds `selfhost/main.bone` -> `bone-frontend2`;
  `bone-frontend2` builds `selfhost/main.bone` -> `bone-stage3`.
  `bone-frontend2` and `bone-stage3` are byte-identical
  (993,797 bytes, SHA-256
  `09cafbd18d1a88f4908ca18163fbc41755214c553aee53b89014708fabe5c250`).
  A regression test (`tests/stage2.rs`) repeats this chain.
- **Coverage**: structs/enums/match/generics (erased to one slot
  layout)/closures/strings/Vec/Map/Option/Result/modules, path
  package dependencies, `std.file/json/time/random/sys/net/thread/
  async`, safety panics (overflow/division/index/depth/unwrap,
  exit 101). The examples suite matches Stage 0 stdout + exit code
  11/11 (`selfhost/stage2_test.py`); `http_server` + `http_client`,
  `async_server`, and `package_demo` also verified against Stage 0.
- **Honest Stage 2 limits**: Linux x86_64 only (no Windows/ARM64 in
  the Bone-written backend yet; Stage 0 still cross-compiles those);
  `https://` in Stage 2-compiled programs returns
  `Err("https not supported in Stage 2 backend (no TLS)")` — never a
  silent downgrade; `extern "C"` supports a small shim set only
  (strlen/strcmp/memcpy/memset/memcmp/puts/putchar/exit/abs/malloc/
  free), anything else is a clear compile error; no `run` mode in the
  Bone CLI (no process-exec API in stdlib yet); git package
  dependencies are not resolved by the Bone loader (path deps are);
  the Stage 2 runtime allocator is a never-freeing bump arena
  (16 GiB virtual, lazily committed), so long-running allocation-heavy
  programs use more memory than Stage 0 builds; Stage 2 map iteration
  is insertion order where Stage 0 is hash order (documented
  deviation; JSON document order is preserved).
- **Parity**: 180/180 comparisons across 60 files
  (`python3 selfhost/parity.py`, frontend binary = the self-compiled
  Stage 2 compiler). Checker remains a documented subset; a finite
  corpus is not proof of complete compiler equivalence.
- Stage 0 (Rust + Cranelift) remains the reference compiler and the
  bootstrap seed. Retiring it (Stage 3) is future work, as are the
  borrow checker, package registry, Windows TLS, and CI/hardware
  verification.

## v0.3.1-alpha

Audit fix pass after the external v0.3.0 audit (7.6/10, static) plus
our own audit in `docs/AUDIT-v0.3.0.md`. Still early alpha.

- **Tests 234 -> 281** (`cargo test --release`, all passing): async
  stress (511-task cap, panic propagation, timeout/select losers,
  ordering), TLS non-2xx + missing-openssl, LSP conformance
  (framing, unicode/UTF-16, escapes, ids, malformed input,
  lifecycle, 10k-line docs), fuzz targets for the manifest/lockfile
  parsers and LSP framing (54,450 inputs in the long run, no
  crashes). Runtime smoke (203 checks) and parity (168/168 across
  56 files) remain separate counts.
- **LSP**: multi-diagnostic publishing (up to 10 independent errors;
  collect-phase/parse errors still first-only) and package-aware
  analysis (path/git deps resolved for diagnostics, definition,
  hover, completion; never writes `bone.lock`).
- **Bugs fixed**: const annotation vs value type was never checked
  (`const X: Int = "s"` passed) — now E3001; duplicate `name` key
  in `bone.toml` silently last-won — now an error like other keys;
  git dependency URL/ref starting with `-` (option smuggling) is
  rejected; stale LICENSE/test-count/parity claims corrected
  (MIT LICENSE is in the repo root; v0.2.1 had 201 cargo tests).
- **Benchmarks rerun** at v0.3.0 (`benchmarks/RESULTS.md`, shared-VM
  caveats; essentially unchanged vs v0.2.1) plus Bone-only async/net
  measurements (no competitor claims). Hello-world binary now
  131,880 bytes.
- **Honest gaps unchanged**: no borrow checker (plan in
  `docs/production-roadmap.md`; shared Vec/Map/String mutation
  across threads/tasks is a data race — use channel/mutex/atomic),
  Windows https `Err`, no package registry, GitHub CI still not
  committed/run (workflows permission; owner web-UI step), no native
  Windows/ARM64 hardware verification, no independent audit.

## v0.3.0-alpha

TLS/https, async/await, and a language server. Still early alpha, not
production-ready; each feature ships with its honest limits stated.

- **TLS/https in `std.net`**: `http_get`/`http_post` now accept
  `https://` URLs on Linux. `https://` works on Linux via the system `openssl` command (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl` — the command, not libssl alone); certificate + hostname verification is always on (system CA store, or `BONE_CA_BUNDLE` / `SSL_CERT_FILE` override; no way to disable it), TLS >= 1.2, and each https request spawns an `openssl` process. On Windows https returns an honest `Err` (no TLS backend yet). No proxy, client certificates, or revocation checking.
  New example: `https_client`. (`http_client` still demonstrates plain
  `http://` on localhost.)
- **Async/await**: `async fn` returns `Future<T>` and starts its task
  immediately; `await` inside an `async fn`; `std.async` provides
  `spawn`/`sleep_ms`/`block_on`/`try_await`/`timeout`/`join_all`/
  `select`. Thread-per-task model: max 511 live tasks, no
  cancellation, a task panic exits the process, blocking IO blocks
  only that task's thread; `fn main`/`#[test]`/trait/`extern` cannot
  be `async`. New examples: `async`, `async_server`.
- **Language server**: `bone lsp` over stdio — diagnostics, hover,
  completion, go-to-definition, document symbols. VS Code extension in
  `editors/vscode/` (highlighting + LSP client), **not on the
  Marketplace** (`npm install` needed); package dependencies are not
  resolved in the editor and diagnostics show one error at a time; no
  formatting/rename/references/semantic tokens yet.
- Version bumped to 0.3.0 (`Cargo.toml`) / `bone 0.3.0-alpha` (CLI);
  README/FEATURES/LANGUAGE, docs, and the website updated.
- Test counts for this release, by layer (they are not one number):
  **234** compiler tests (`cargo test --release`), **203** C runtime
  smoke checks (`runtime/test_main.c`), and Stage 1 parity
  **168/168 comparisons across 56 files**
  (`python3 selfhost/parity.py`). See `docs/AUDIT-v0.3.0.md`.
- Platform verification unchanged (Linux x86_64 native; Windows
  Wine-only; ARM64 QEMU-only; GitHub CI not run). Note https itself
  is Linux-only this release, so a Windows build returns `Err` for
  `https://` rather than pretending TLS exists there.

## v0.2.1-alpha

Optimization pass + published benchmarks. No language or safety-semantics
changes: every overflow/bounds/division/cast/shift/call-depth panic still
fires exactly where it is not provably impossible.

- **Optimized by default**: `bone build` / `run` / `test` now use
  Cranelift `opt_level=speed` unless `--debug` is passed
  (`opt_level=none`); `--release` is still accepted (last of
  `--release`/`--debug` on the command line wins).
- **Cheaper safety checks, same guarantees**: overflow checks branch
  directly on the overflow flag and are elided only where interval
  analysis proves no overflow; Vec `get`/`set`/`push` have inline fast
  paths with bounds checks elided only for proven-in-range loop indices;
  the call-depth guard is elided for provably bounded recursion and its
  counter inlined otherwise (a stack-pointer limit check is not feasible
  in Cranelift today — documented, not faked). Small single-expression
  functions are inlined in optimized builds.
- **Capacity APIs**: `Vec.with_capacity(n)` / `list.with_capacity(n)`,
  `vec.reserve(n)`, `vec.capacity()`; runtime map reserve/with-capacity
  support added (not yet exposed as a Map method).
- **Runtime speedups**: introsort with inline comparison + insertion
  sort for small runs; single-allocation string join/replace/concat;
  wyhash-style map hashing with cached hashes (**fixed seed — fast, not
  hash-flooding/DoS resistant** like Rust's SipHash); word-at-a-time
  memory copy/set.
- **Published benchmarks** in `benchmarks/` (sources vs Rust/C/Go/Python,
  `run.py`, raw `results.json`, methodology + caveats in
  `benchmarks/RESULTS.md`). Idle-machine medians: Bone fastest at
  startup (hello 0.3 ms) and ahead of Rust/Go/Python on hashmap
  (319.6 ms), tied with Go on sort and Rust on string, still behind
  Rust/C on fib (142.9 ms) and matmul (68.9 ms). The pre-optimization
  run was measured under concurrent load, so absolute before/after
  times are not directly comparable — stated in RESULTS.md. Hello-world
  binary measured at 116,792 bytes (docs previously said ~50–60 KB from
  the pre-v0.2 runtime; corrected).
- Version bumped to 0.2.1 (`Cargo.toml`/`Cargo.lock`) /
  `bone 0.2.1-alpha` (CLI); README/FEATURES/LANGUAGE, docs, and the
  website updated (including a benchmark section). 201 compiler
  tests pass (`cargo test`; an earlier draft of this entry wrongly
  said 234 — that is the v0.3.0 count); Stage 1 parity comparisons
  are a separate layer from the cargo total. Platform verification unchanged (Linux x86_64
  native; Windows Wine-only; ARM64 QEMU-only; GitHub CI not run).

## v0.2.0-alpha

Package manager, networking, and threads — the three headline
additions since v0.1.0-alpha, each with its honest subset stated:

- **Package manager**: `bone.toml` ([package] name/version/edition,
  [dependencies] as path or git with rev/tag/branch), deterministic
  `bone.lock` with checksums, git dependency cache in `~/.cache/bone`.
  New commands `bone init` and
  `bone add <name> --path <dir>` / `--git <url> [--rev|--tag|--branch]`;
  `bone build`/`run`/`check`/`test` resolve dependencies and
  `import depname.module` works with `pub` visibility enforced.
  **No central registry yet** — path + git only, and a version-only
  dependency is an honest error. See `docs/package-manager.md`.
- **`std.net`**: TCP (`tcp_connect`, `tcp_listen` with port 0 =
  ephemeral, `listener_port`, `tcp_accept`, `tcp_read` where empty =
  EOF, `tcp_write`, `tcp_close`, `listener_close`, `tcp_set_timeout`),
  UDP (`udp_bind`, `udp_port`, `udp_send`, `udp_recv`, `udp_close`),
  `resolve` (IPv4 DNS), and `http_get`/`http_post`. Types
  `TcpStream`/`TcpListener`/`UdpSocket`; fallible calls return
  `Result<_, String>`. **Plain HTTP only — no TLS/https yet**; a
  non-2xx status is `Err`. New examples: `http_server`, `http_client`.
- **`std.thread`**: OS threads via `spawn(fn() -> Unit)`/`join`,
  `sleep_ms`/`yield`, typed `channel<T>` (`send`, blocking `recv`,
  `try_recv`, `channel_close`), `mutex_new`/`lock`/`unlock`, and
  atomics (`atomic_new`/`load`/`store`/`add`/`cas`). Channels,
  mutexes, and atomics are the safe paths; mutating a shared
  Vec/Map/String across threads is a documented data race (no borrow
  checker yet). No async. New example: `threads`.
- Version bumped to 0.2.0 (`Cargo.toml`) / `bone 0.2.0-alpha` (CLI);
  README/FEATURES/LANGUAGE and the website updated, including new
  tutorial steps (packages, networking, threads) and
  `docs/production-roadmap.md` (TLS, registry, async, LSP, AST
  formatter, Stage 2 codegen, CI/release/hardware verification).
- Platform verification is unchanged: Linux x86_64 natively verified,
  Windows x86_64 under Wine locally only, Linux ARM64 under QEMU
  locally only, GitHub CI implemented locally only (not committed,
  never executed). See the matrix in `README.md`.

Also included in this release, landed since v0.1.0-alpha:

Engineering review #2 fixes (7.5/10 static review):

- One precise platform-verification matrix in README (Linux native;
  Windows under Wine locally; ARM64 under QEMU locally; physical
  hardware not verified; GitHub CI implemented locally only, not
  committed, never executed on GitHub); all docs aligned to it.
- Installation/quick-start: prerequisites, build from source, exact
  binary path, PATH setup. README reordered; docs index added.
- Filipino identity phrases kept with English equivalents; security
  wording is now precisely "memory safety by default, with explicit
  unsafe escape hatches" (not a proven guarantee).
- Fuzz/robustness harnesses (`tests/fuzz_robustness.rs`,
  `selfhost/fuzz.py`) and formatter safety tests
  (`tests/formatter.rs`). Confirmed bugs fixed with regression tests:
  compiler stack-overflow abort on deep nesting (now clean E2007 depth
  limit, both frontends), selfhost cubic field-chain hang, NUL byte
  silently truncating source (now E1007), unbounded import chains
  (now capped), formatter damaging string tabs/block comments and a
  non-idempotent `,\t` case, and `fn main(x: Int)` passing check
  (now E5004 signature validation).
- Architecture docs: `docs/architecture/compiler-pipeline.md` and
  `docs/architecture/runtime-abi.md` (raw argv vs Bone main args,
  program-name handling, layouts, ABI versioning).
- `CONTRIBUTING.md` and `SECURITY.md` added.

Self-hosting Stage 1 (frontend in Bone):

- `selfhost/`: lexer, parser, arena AST, diagnostics, module loader, and
  a core type checker written in Bone (~6,600 lines), compiled by Stage 0
  to a native `bone-frontend` binary (`tokens` / `ast` / `check [--json]`).
  Parity harness `selfhost/parity.py` diffs Stage 0 vs Stage 1 tokens,
  AST, and check results across examples, selfhost sources (dogfood), and
  a valid/invalid corpus: 141/141 comparisons pass across that documented
  corpus (47 files) — a finite corpus, not proof of complete equivalence;
  the Stage 1 checker is a documented subset, not yet a replacement for
  Stage 0. Codegen remains
  Rust + Cranelift; Bone does not yet compile itself. See
  `selfhost/README.md` for checker coverage and honest limits.
- New Stage 0 parity commands: `bone dump-tokens`, `bone dump-ast`
  (not a stable public API).
- Stage 0 bugs found and fixed while writing Stage 1, each with a
  regression test: nested generics `Vec<Vec<Int>>` did not parse;
  `Vec<Char>.join` typechecked but crashed at runtime (now a compile
  error); `bone fmt` rewrote the char literal `','` to `', '`.

Review fixes from the external repository review:

- README honesty pass: early-alpha status note up top, inline caveats where
  `asm!` / `comptime` / macros are promoted (`asm!` is `asm!("nop")`-only,
  `comptime` is consts + in-function blocks, macros are expression-only),
  and current security limits stated plainly.
  Positioning softened from "like Rust" to "aiming to be a serious
  general-purpose language in the spirit of Rust".
- Expanded `.gitignore` (editor/OS files, compiled artifacts, `/out/`).
- Docs cleanup: `SPEC.md` and `SYNTAX.md` moved to `docs/`, superseded
  braces draft moved to `docs/archive/SYNTAX-braces-v1.md` with a
  superseded note, audit moved/retitled to `docs/AUDIT-v0.1.0.md`; stale
  "No compiler code yet" headers updated; internal references fixed.
- CI workflow implemented locally (`.github/workflows/ci.yml`, not yet
  committed to GitHub and never executed there — see
  `docs/github-setup.md`): `cargo test` on Ubuntu, then
  cross-build `examples/player.bone` for Windows and run it under Wine,
  and for Linux ARM64 and run it under QEMU, asserting the expected
  output. The same Wine/QEMU cross-runs were verified locally
  (2027-01-01, Wine 9.0 / QEMU 8.2.2, exit 0); GitHub CI itself is
  unverified until the workflow file is added on GitHub (see
  `docs/github-setup.md`).
- Linux static PIE/ASLR: PIC codegen + runtime, `-pie
  --no-dynamic-linker` link, self-relocating `_start` (auxv AT_PHDR bias,
  RELATIVE relocs) for x86_64 and ARM64. Linux x86_64 verified running
  natively; ARM64 verified under QEMU and Windows under Wine locally.
- Stack-overflow guard: call-depth counter in every function/closure
  prologue, limit 10000, clean panic with file:line and exit 101 instead
  of a segfault. Depth-based, not byte-based.
- Allocator: allocations ≥256 KiB use dedicated OS mappings returned to
  the OS on free (`munmap`/`VirtualFree`); small arena unchanged.
- Modules: duplicate function **and type** names (struct/enum/trait)
  across modules now work (per-module namespacing, qualified
  `module.Type` syntax, `pub` + circular-import checks intact).
  Duplicate const/macro names are an error instead of silent overwrite;
  cross-module const/macro namespacing deferred (see
  `docs/module-namespacing-plan.md`).
- `bone fmt` AST-based rewrite assessed and planned in
  `docs/fmt-ast-plan.md` (not implemented this pass).

## v0.1.0 — alpha

- Relabeled from the original "v1.0" claim to **v0.1.0 alpha** to match the
  project's actual maturity: an early alpha compiler, not a
  production-ready language. (Historical note: the first release was
  briefly called v1.0; that label oversold the current state.)
- Stage 0 compiler written in Rust: lexer (INDENT/DEDENT) → parser → type
  checker → Cranelift backend → native machine code → linker → standalone
  executable, with a freestanding C runtime (no libc).
- Targets: Linux x86_64 (built and run), Windows x86_64 (run under
  Wine) and Linux ARM64 (run under QEMU) verified locally; physical
  Windows/ARM64 hardware not verified.
- Pre-release audit moved/retitled to `docs/AUDIT-v0.1.0.md`.
