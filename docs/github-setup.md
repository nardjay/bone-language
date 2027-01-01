# GitHub setup kit — owner steps

The automation connector cannot set repo metadata, create releases, or
push workflow files (403). These are the exact values to paste in the
GitHub web UI. Repo: https://github.com/nardjay/bone-language

## 1. Repository description + topics

Repo page → gear icon next to **About** (right sidebar).

Description (paste exactly):

```text
Bone — a serious general-purpose programming language (early alpha). Indent syntax, direct to native machine code via Cranelift. Fast (mabilis), madaya (low-level trick power), memory safety by default with explicit unsafe escape hatches, easy for humans and AI.
```

Website: leave blank.

Topics (add one by one, press Enter after each):

```text
compiler
cranelift
rust
programming-language
aot
native-code
```

Then **Save changes**.

## 2. Add the CI workflow file

**Current CI status: not operational.** The workflow is implemented
locally only (`.github/workflows/ci.yml` in the local repo); it is
**not committed to GitHub** (the automation connector gets 403 on
workflow files) and has **never been executed on GitHub**. Do not
describe CI as added, running, or passing until the steps below are
done and a run has passed in the Actions tab.

Once added through the web UI, it makes GitHub run `cargo test` + the
Windows (Wine) and ARM64 (QEMU) runtime checks on every push. The file
already exists in the local repo; it just has to be created once
through the web UI.

1. Open https://github.com/nardjay/bone-language
2. Click **Add file** → **Create new file**.
3. In the filename box, type exactly:

   ```text
   .github/workflows/ci.yml
   ```

   (Typing the slashes creates the folders automatically.)
4. Paste the full contents of the local `.github/workflows/ci.yml`
   into the editor.
5. Click **Commit changes…** → **Commit changes**.
6. Open the **Actions** tab. A run named **CI** should start.
   Green check = tests + Wine + QEMU checks passed on GitHub.

Note: the loader command in the workflow is `wine`, not `wine64`
(Ubuntu's `wine64` package ships no `wine64` command). The local file
already has this fix — paste it as-is, do not "correct" it back.

## 3. Release v0.3.0 (alpha)

Repo page → **Releases** (right sidebar) → **Draft a new release**.
(If earlier alpha releases were never published, publish v0.3.0
directly — v0.1.0-alpha, v0.2.0-alpha, and v0.2.1-alpha remain
documented in `CHANGELOG.md`.)

- Tag: `v0.3.0` (choose **Create new tag: v0.3.0 on publish**)
- Target: `main`
- Title:

  ```text
  Bone v0.3.0 — alpha
  ```

- Check **Set as a pre-release**.
- Description (paste exactly):

  ```markdown
  Bone v0.3.0-alpha: an early-alpha, experimental general-purpose
  programming language aiming to be fast ("mabilis"), "madaya"
  (explicit low-level trick power), memory-safe by default with
  explicit unsafe escape hatches, and easy for humans and AI
  ("madali sa tao at AI"). Not production-ready.

  - Style B indent syntax (no braces, no semicolons), `.bone` files
  - Direct to native machine code: lexer → parser → type checker →
    Cranelift → linker → standalone executable. No VM, no interpreter,
    no transpiling.
  - New in v0.3.0-alpha: TLS/https in `std.net` http_get/http_post
    (Linux via the system `openssl` command, verification always on;
    Windows https returns Err), async/await (`async fn` ->
    `Future<T>`, `std.async`, thread-per-task), and `bone lsp`
    language server with a VS Code extension in `editors/vscode/`
    (not on the Marketplace). Earlier: v0.2.1-alpha optimization pass
    (optimized builds by default) and published benchmarks.
  - Package manager (`bone.toml` + deterministic `bone.lock`,
    path + git dependencies, `bone init`/`bone add`) — no central
    registry yet.
  - `std.net` — TCP/UDP, IPv4 DNS, HTTP/HTTPS get/post (https on
    Linux via system openssl >= 1.1.1, cert+hostname verification
    always on, BONE_CA_BUNDLE/SSL_CERT_FILE override; Windows https
    is Err; no proxy/client certs/revocation); non-2xx is Err.
  - `std.thread` — OS threads, channels, mutexes, atomics.
    Shared Vec/Map/String mutation across threads is a data race
    (no borrow checker yet).
  - `std.async` — async fn/await, spawn/sleep_ms/block_on/
    try_await/timeout/join_all/select; thread-per-task (max 511
    live tasks, no cancellation).
  - `bone lsp` — stdio language server (diagnostics/hover/
    completion/definition/document symbols); VS Code extension not
    on the Marketplace, npm install needed, package deps not
    resolved in the editor, one diagnostic at a time.
  - Targets: Linux x86_64 (static PIE, ASLR), Windows x86_64 `.exe`,
    Linux ARM64 (static PIE). Linux x86_64 verified running natively;
    Windows x86_64 executed locally under Wine only and Linux ARM64
    locally under QEMU only — neither verified on physical hardware,
    and GitHub CI not yet run (workflow not yet committed to GitHub).
  - Structs/enums/traits/generics/closures, Option/Result + `?`,
    modules with per-module namespacing, macros, comptime subset,
    unsafe/raw pointers/FFI, stdlib (math, string, list, map, file,
    JSON, time, random, test, sys, net, thread, async).
  - Runtime safety checks (overflow, bounds, division, cast) panic
    with file:line, exit 101. Stack-depth guard instead of segfault.

  Honest alpha limits: `asm!` is `asm!("nop")`-only, comptime is a
  subset, macros are expression-only, static trait dispatch only, no
  borrow checker/registry yet, Windows TLS backend, real
  physical Windows/ARM64 hardware not yet verified (Wine/QEMU locally
  only), GitHub CI not yet committed or executed.

  Requires a computer with `clang` + `lld` on PATH to link executables.
  The compiler binary is Linux x86_64.
  ```

- Attach `Bone-v0.3.0-alpha.zip` if you have it (drag into the
  **Attach binaries** box), then **Publish release**.

## After these steps

- Only after step 2 above: CI runs appear under the **Actions** tab
  (no badge until a run has actually passed — do not add one before
  that); a red run then means a real failure to look at, not a setup
  problem.
- Remaining known naming risk: an older "Bone Lisp" exists, so
  publishing/selling simply as "Bone" may conflict later. Personal
  use is fine; distinct branding is a future decision.
