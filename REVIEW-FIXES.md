# External Review — Fix Pass Report (v0.1.0 alpha)

Source review: `REPORT.md` / `FIX-CHECKLIST.md` / `REPO-INVENTORY.md`
(2027-01-01). Method: fix only confirmed items, verify each, no invented
issues. Labels: VERIFIED = evidence observed here; UNVERIFIED = not run
here.

## Checklist status

### 1. Storefront & honesty
- [x] **Relabel v1.0 → v0.1.0 alpha** — `Cargo.toml`/`Cargo.lock` 0.1.0,
  CLI `bone 0.1.0-alpha`, README/FEATURES/LANGUAGE/docs retitled,
  `AUDIT-v1.0.md` → `docs/AUDIT-v0.1.0.md`. Remaining `v1.0` grep hits are
  clearly historical (CHANGELOG relabel note, audit header note) plus the
  archived `SYNTAX-braces-v1.md` filename/title. VERIFIED by grep.
- [x] **README claims** — alpha status note up top, "in the spirit of
  Rust", inline caveats for `asm!` (nop-only), `comptime` (consts +
  in-function), macros (expression-only), security limits stated.
- [ ] **Repo description/topics** — exact text/topics ready in
  `docs/github-setup.md`; owner must paste in GitHub settings (connector
  cannot set them).
- [x] **`.gitignore` expanded** — editor/OS/compiled artifacts, `/out/`.
- [ ] **Distinct name decision** (Bone Lisp conflict) — user decision,
  still open.

### 2. Documentation cleanup
- [x] `SPEC.md`/`SYNTAX.md` → `docs/`, stale "No compiler code yet"
  headers updated, internal links fixed (grep: no stale refs).
- [x] `SYNTAX-braces-v1.md` → `docs/archive/` with superseded note.
- [x] README quick-start + alpha limits.

### 3. CI/CD & distribution
- [x] `.github/workflows/ci.yml` — `cargo test`, release build, Windows
  player.exe under Wine, ARM64 player under QEMU, output asserted.
  YAML validated locally; the Wine/QEMU cross-runs were **VERIFIED
  locally** 2027-01-01 (Wine 9.0, QEMU 8.2.2, both exit 0, exact output
  `Elon is strong: HP 75 level 2`). Fixed a real bug: Ubuntu's loader
  command is `wine`, not `wine64` (package `wine` added to install
  line). **GitHub CI itself UNVERIFIED** until the owner adds the
  workflow file via the web UI (connector 403 on workflows; steps in
  `docs/github-setup.md`).
- [ ] **Release/tag + prebuilt binaries** — owner step; exact title/
  notes ready in `docs/github-setup.md` (tag `v0.1.0`, zip
  `Bone-v0.1.0-alpha.zip`).
- [x] Smaller commits going forward — process note for parent push.

### 4. Core compiler, runtime & security
- [x] **Module namespace** — duplicate *function* and *type*
  (struct/enum/trait) names across modules now work: canonical
  `module::Name` identity, qualified `module.Type` syntax, own-module →
  main → unique-pub resolution, ambiguity/private errors, injective
  method symbols, `pub` + circular checks intact. Duplicate const/macro
  names are an error (was silent overwrite); cross-module const/macro
  namespacing deferred. Detail + residual limits in
  `docs/module-namespacing-plan.md`. VERIFIED by 8 new integration
  tests.
- [x] **PIE/ASLR Linux x86_64 + ARM64** — PIC codegen/runtime, static
  PIE link (`-pie --no-dynamic-linker`), self-relocating `_start`
  (auxv AT_PHDR − PT_PHDR bias, RELATIVE relocs). Linux x86_64 player:
  ET_DYN static-pie, 61,072 B, runs (`Elon is strong: HP 75 level 2`)
  VERIFIED. ARM64: ET_DYN static-pie, 52,816 B, **run under QEMU
  VERIFIED** (exit 0). Windows .exe 62,464 B PE32+, **run under Wine
  VERIFIED** (exit 0). Real Windows/ARM64 hardware still UNVERIFIED.
- [x] **Stack overflow protection** — call-depth counter in every
  function/closure prologue, limit 10000, clean panic + file:line, exit
  101 (unbounded recursion test VERIFIED, was segfault class). Depth-,
  not byte-based: very large frames have less headroom. fib(25) release
  = 75025 in ~3 ms (perf sanity).
- [x] **Allocator OS return** — allocations ≥256 KiB use dedicated OS
  mappings, freed via `munmap`/`VirtualFree` (RSS proof in runtime
  tests: 65,844 → 304 KiB after freeing 64 MiB). Small arena chunks
  still kept until exit (documented).
- [~] **`bone fmt` AST-based** — assessed only; plan + safety gates in
  `docs/fmt-ast-plan.md`. Line-based formatter unchanged.

### 5. Longer-term roadmap
- [ ] comptime/asm! expansion, dyn/capture-by-ref, networking/threads/
  package manager, LSP, self-hosting Stage 1 — unchanged roadmap items,
  not in this pass. Self-hosting gates: module types DONE, cross-target
  execution DONE locally (Wine/QEMU); GitHub CI run still pending the
  owner adding the workflow file.

## Verification evidence (this pass)
- `cargo test`: **102 passed, 0 failed** (15 unit + 87 integration;
  was 94 before type namespacing, 86 originally).
- `cargo build --release`: 0 warnings; `./bone --version` →
  `bone 0.1.0-alpha`; compiler binary 6,776,424 B.
- Runtime smoke (static-pie link): **144 checks, 0 failures, ALL PASS**.
- All examples run (hello, player, calculator usage, sorting, json_demo,
  file_tool, madaya, modules_main, text_game via stdin).
- Cross-builds: linux 61,072 B ET_DYN runs natively; windows 62,464 B
  PE32+ runs under Wine 9.0 (exit 0); arm64 52,816 B ET_DYN runs under
  QEMU 8.2.2 (exit 0). GitHub CI run UNVERIFIED (workflow file not yet
  added on GitHub).

## Push manifest for parent
Push (changed in type-namespace + CI pass): `README.md`, `FEATURES.md`,
`LANGUAGE.md`, `CHANGELOG.md`, `REVIEW-FIXES.md`,
`docs/module-namespacing-plan.md`, `docs/github-setup.md` (new),
`src/ast.rs`, `src/parser.rs`, `src/checker.rs`, `src/checker_expr.rs`,
`src/codegen_call.rs`, `src/codegen_expr.rs`, `src/codegen_fn.rs`,
`tests/integration.rs`.
Exclude: `.github/workflows/ci.yml` (connector 403 on workflows — owner
adds it via web UI, see `docs/github-setup.md`), `target/`, `bone`
binary, zips.
Remote deletes: none this pass.

## Engineering review #2 (2027-01-01, 7.5/10)

- [x] Platform-verification matrix single-sourced in README; Wine/QEMU
  local-only, physical hardware not verified, GitHub CI implemented
  locally / not committed / never executed on GitHub — wording aligned
  across all docs (grep-audited; historical audit/archive bannered).
- [x] Install/quick-start reproducible (prerequisites, build, binary
  path, PATH); commands verified locally.
- [x] Tone: Filipino identity + English equivalents; security slogan
  replaced with precise memory-safety wording.
- [x] Parity claims scoped to documented corpus; checker subset.
- [x] Fuzz harnesses + formatter safety tests; confirmed crashes/
  damage fixed with regression tests (see CHANGELOG). AST formatter
  still deferred per docs/fmt-ast-plan.md.
- [x] Runtime ABI + compiler pipeline architecture docs.
- [x] CONTRIBUTING.md + SECURITY.md.
- [ ] GitHub presentation (description/topics/release/CI file) —
  owner-side, kit in docs/github-setup.md.

## Addendum — v0.2.0-alpha

The report above is the historical v0.1.0-alpha fix pass. Since then:
package manager (path + git, no registry), `std.net` (plain HTTP, no
TLS), and `std.thread` (channels/mutexes/atomics, no async) shipped
in v0.2.0-alpha; see `CHANGELOG.md` and `docs/production-roadmap.md`
for what production still needs. Items above that listed
networking/threads/package manager as roadmap are superseded by that
release.

## Addendum — v0.3.0-alpha

Since the v0.2.0-alpha addendum: TLS/https shipped in `std.net`
`http_get`/`http_post` (Linux only, via the system `openssl` command,
verification always on; Windows https is an honest `Err`), async/await
shipped (`async fn` -> `Future<T>`, `std.async`, thread-per-task, max
511 live tasks, no cancellation), and `bone lsp` shipped (stdio
diagnostics/hover/completion/definition/document symbols; VS Code
extension in `editors/vscode/`, not on the Marketplace, package
dependencies not resolved in the editor, one diagnostic at a time).
Roadmap items above listing TLS/async/LSP as not-yet are superseded by
v0.3.0-alpha; the remaining limits are in `FEATURES.md` and
`docs/production-roadmap.md`.
