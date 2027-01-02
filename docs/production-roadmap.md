# Bone — production roadmap

What Bone still needs before anyone should call it production-ready.
Current state: **v0.4.1-alpha** — early alpha, experimental; syntax,
stdlib, and behavior may still change. This file is the honest gap
list, not a schedule. Nothing here is promised for a specific version.

## Language and compiler

- **Self-hosting Stage 3**: Stage 2 is done (v0.4.0-alpha) — codegen,
  encoder/ELF writer, and runtime written in Bone; byte-identical
  fixed point on Linux x86_64. Remaining: retire Rust to a frozen
  seed, Windows/ARM64 encoders in the Bone backend, TLS there,
  allocator that frees, checker parity hardening.
- **Borrow checker / lifetimes — NOT implemented; this is the plan,
  not a feature.** Today: heap values + arena allocator, closures
  capture by value, and mutating a shared `Vec`/`Map`/`String`
  across `std.thread` threads or async tasks is a data race
  (undefined behavior) the compiler cannot catch. Channels,
  mutexes, and atomics are the safe sharing paths, and the docs warn
  beside every thread/async example — but a warning is not a proof.
  Design sketch (to be refined in its own spec before any code):
  (1) ownership + move semantics for heap values, with explicit
  `clone` where a copy is wanted; (2) shared vs mutable borrows
  checked in the type checker, lifetimes inferred where possible
  and written only where inference cannot decide; (3) `Send`/`Sync`-
  style marker traits so only thread-safe values (channels, mutexes,
  atomics, plain data) may cross a `thread.spawn`/`async` boundary,
  making shared mutable `Vec`/`Map`/`String` a compile error
  instead of a race; (4) an escape hatch only through the existing
  visible `unsafe:` blocks, listable via `bone audit`.
  Why deferred: it changes the type system, the checker, codegen
  (drop points), the Stage 1 checker, and every example at once, and
  a half-correct borrow checker that accepts racing programs would
  be worse than today's honest "no borrow checker yet". It is the
  largest single gap before any production or memory-safety claim,
  and it should land before — not after — a 1.0.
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
  **Windows TLS backend — gap:** https returns `Err` on Windows
  today (no SChannel/WinHTTP backend; plain http works, and there
  is deliberately no silent downgrade or unverified fallback).
  Also missing: proxy / client-certificate / revocation support,
  HTTP/2, connection pooling, IPv6 DNS (`resolve` is IPv4 today),
  and a portable in-process TLS backend so Linux https does not
  depend on an external `openssl` process per request.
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

- **Central package registry — gap, not implemented.** Today path +
  git dependencies only; a version-only dependency
  (`mylib = "1.0"`) is an honest error. A registry still needs
  hosting, publishing/auth, a version solver, yank/advisory policy,
  and supply-chain checks beyond the current `bone.lock` SHA-256
  checksums (which detect drift/tampering of an already-resolved
  dependency, but say nothing about whether a package should be
  trusted in the first place). See `package-manager.md`.
- **Language server (LSP) — done with limits.** `bone lsp` (stdio)
  provides diagnostics, hover, completion, go-to-definition, and
  document symbols; the VS Code extension lives in `editors/vscode/`.
  Still needed: Marketplace publishing (not published; `npm install`
  needed today), package-dependency resolution in the editor,
  multiple diagnostics at once (one error at a time today),
  formatting/rename/references/semantic tokens.
- Debugger support, profiler, coverage for `bone test`.

## Verification and release

- **GitHub CI actually running — owner-side step, still open.** The
  workflow (`.github/workflows/ci.yml`) is implemented locally only:
  it is **not committed to GitHub** because the automation connector
  gets **403 on workflow files**, and it has **never executed on
  GitHub**. Only the repository owner can add it (GitHub web UI,
  steps in `github-setup.md`) and only a green Actions run there
  counts as CI verification. Until then: no CI badge, no "CI
  passing" claim anywhere.
- **Physical-hardware verification — not done.** Windows x86_64 has
  run locally under Wine only and Linux ARM64 under QEMU only;
  neither is verified on real Windows/ARM64 hardware or a real
  Windows install. The compiler itself is verified on Linux x86_64
  only. See the matrix in `../README.md`.
- **Releases**: tagged releases with prebuilt compiler binaries,
  checksums, and signatures. The MIT license is already declared in
  `Cargo.toml` and included in the root `LICENSE` file in the GitHub
  repository (older local checkouts may lag and lack the file — sync
  from the repo). Currently users build from source.
- **Independent security audit — not done.** `AUDIT-v0.3.0.md` in
  this folder is our own audit, not an independent one, and there
  has been no sustained fuzzing campaign (local fuzz/robustness
  harnesses exist; see `../SECURITY.md`). Both are required before
  any security-critical positioning.
- Benchmarks are now published with methodology and caveats
  (`../benchmarks/RESULTS.md`, measured at v0.2.1-alpha); keep them current and
  honest as the compiler changes, and rerun on idle hardware before
  quoting. Broader/real-world workloads and other targets are still
  unbenchmarked.

## Naming

An older "Bone Lisp" exists, so publishing/selling as just "Bone" may
conflict; a distinct brand decision is needed before commercial use.
Personal use is fine.
