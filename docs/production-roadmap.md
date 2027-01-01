# Bone — production roadmap

What Bone still needs before anyone should call it production-ready.
Current state: **v0.3.0-alpha** — early alpha, experimental; syntax,
stdlib, and behavior may still change. This file is the honest gap
list, not a schedule. Nothing here is promised for a specific version.

## Language and compiler

- **Self-hosting Stage 2**: codegen written in Bone, then the Bone
  compiler compiles itself with a fixed-point check (Stage 1 frontend
  is done; codegen is still Rust + Cranelift, so Bone does not yet
  compile itself). Stage 3 retires Rust to a frozen seed.
- **Borrow checker / lifetimes** (or an equivalent ownership story):
  today heap values + arena allocator, closures capture by value, and
  mutating a shared Vec/Map/String across threads is a data race the
  compiler cannot catch.
- **Full `asm!`** per target (today `asm!("nop")` only), **full
  comptime** (today consts + in-function blocks), token-stream macros
  (today declarative expression macros), dynamic trait objects
  (today static dispatch only).
- **AST-based formatter**: today `bone fmt` is line-based (idempotent,
  preserves comments/strings, does not reprint the AST). Plan:
  `fmt-ast-plan.md`.
- Cross-module const/macro namespacing (duplicate const/macro names
  are an error today). Plan: `module-namespacing-plan.md`.

## Standard library

Done in v0.3.0-alpha, with limits that remain on this list:

- **TLS/https — done with limits.** `std.net` `http_get`/`http_post`
  accept `https://` on Linux via the system `openssl` command
  (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl`; libssl alone is not
  enough), certificate + hostname verification always on (system CA,
  or `BONE_CA_BUNDLE` / `SSL_CERT_FILE` override, no disable),
  TLS >= 1.2, one `openssl` process per request. Still needed: a
  Windows TLS backend (https returns `Err` there today), proxy /
  client-certificate / revocation support, HTTP/2, connection
  pooling, IPv6 DNS (`resolve` is IPv4 today).
- **Async — done with limits.** `async fn` -> `Future<T>` (starts
  immediately), `await`, and `std.async`
  spawn/sleep_ms/block_on/try_await/timeout/join_all/select.
  Still needed: cancellation and/or an event-loop executor — today it
  is thread-per-task (max 511 live tasks, no cancellation, a task
  panic exits the process, blocking IO blocks that task's thread).
- More stdlib surface generally (process spawning, dates/times beyond
  `std.time`, crypto primitives) — added only as real implementations,
  never stubs.

## Packages and tooling

- **Central package registry** with a version solver (today path + git
  dependencies only; version-only dependencies error). Needs hosting,
  publishing/auth, yank/advisory policy, and supply-chain checks
  beyond the current `bone.lock` checksums. See `package-manager.md`.
- **Language server (LSP) — done with limits.** `bone lsp` (stdio)
  provides diagnostics, hover, completion, go-to-definition, and
  document symbols; the VS Code extension lives in `editors/vscode/`.
  Still needed: Marketplace publishing (not published; `npm install`
  needed today), package-dependency resolution in the editor,
  multiple diagnostics at once (one error at a time today),
  formatting/rename/references/semantic tokens.
- Debugger support, profiler, coverage for `bone test`.

## Verification and release

- **GitHub CI actually running**: the workflow is implemented locally
  only, not committed to GitHub (connector 403 on workflow files), and
  has never executed there. Owner steps: `github-setup.md`.
- **Physical-hardware verification**: Windows x86_64 has run locally
  under Wine only and Linux ARM64 under QEMU only; neither is verified
  on real hardware/OS. The compiler itself is verified on Linux
  x86_64 only. See the matrix in `../README.md`.
- **Releases**: tagged releases with prebuilt compiler binaries,
  checksums/signatures, and a standalone `LICENSE` file (MIT is
  declared in `Cargo.toml` today). Currently users build from source.
- Independent security audit and a sustained fuzzing campaign (local
  fuzz/robustness harnesses exist; see `../SECURITY.md`).
- Benchmarks are now published with methodology and caveats
  (`../benchmarks/RESULTS.md`, measured at v0.2.1-alpha); keep them current and
  honest as the compiler changes, and rerun on idle hardware before
  quoting. Broader/real-world workloads and other targets are still
  unbenchmarked.

## Naming

An older "Bone Lisp" exists, so publishing/selling as just "Bone" may
conflict; a distinct brand decision is needed before commercial use.
Personal use is fine.
