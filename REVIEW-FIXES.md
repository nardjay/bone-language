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
- [ ] **Repo description/topics** — parent/GitHub-side, not done here.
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
  YAML validated locally. **CI itself UNVERIFIED until pushed/run.**
- [ ] **Release/tag + prebuilt binaries** — parent/user step after push
  (suggested tag `v0.1.0`, zip name `Bone-v0.1.0-alpha.zip`).
- [x] Smaller commits going forward — process note for parent push.

### 4. Core compiler, runtime & security
- [~] **Module namespace** — duplicate *function* names across modules
  now work (per-module function namespacing; `pub` + circular checks
  intact; integration tests + manual two-module check VERIFIED).
  Duplicate *type* names deferred: exact blocker/design in
  `docs/module-namespacing-plan.md`.
- [x] **PIE/ASLR Linux x86_64 + ARM64** — PIC codegen/runtime, static
  PIE link (`-pie --no-dynamic-linker`), self-relocating `_start`
  (auxv AT_PHDR − PT_PHDR bias, RELATIVE relocs). Linux x86_64 player:
  ET_DYN static-pie, 61,072 B, runs (`Elon is strong: HP 75 level 2`)
  VERIFIED. ARM64: ET_DYN static-pie, 52,816 B, format/relocs verified;
  execution UNVERIFIED here (CI QEMU pending). Windows .exe 62,464 B
  format-verified; execution UNVERIFIED here (CI Wine pending).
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
  not in this pass. Self-hosting still gated on module types + CI +
  cross-target execution proof.

## Verification evidence (this pass)
- `cargo test`: **94 passed, 0 failed** (15 unit + 79 integration; was 86).
- `cargo build --release`: 0 warnings; `./bone --version` →
  `bone 0.1.0-alpha`; compiler binary 6,670,648 B.
- Runtime smoke (static-pie link): **144 checks, 0 failures, ALL PASS**.
- All examples run (hello, player, calculator usage, sorting, json_demo,
  file_tool, madaya, modules_main, text_game via stdin).
- Cross-builds: linux 61,072 B ET_DYN runs; windows 62,464 B PE32+;
  arm64 52,816 B ET_DYN. Windows/ARM64 execution UNVERIFIED locally.

## Push manifest for parent
Push (changed/new; 43 files in tree incl. unchanged examples): `.github/workflows/ci.yml`, `.gitignore`,
`CHANGELOG.md`, `Cargo.lock`, `Cargo.toml`, `FEATURES.md`, `LANGUAGE.md`,
`README.md`, `REVIEW-FIXES.md`, `docs/AUDIT-v0.1.0.md`, `docs/SPEC.md`,
`docs/SYNTAX.md`, `docs/archive/SYNTAX-braces-v1.md`,
`docs/fmt-ast-plan.md`, `docs/module-namespacing-plan.md`,
`examples/*.bone` (10, unchanged content — include or skip),
`runtime/README.md`, `runtime/bone_runtime.c`, `runtime/test_main.c`,
`src/*.rs` (14), `tests/integration.rs`.
Exclude: `target/`, `bone` binary, zips.
Remote deletes: `SPEC.md`, `SYNTAX.md`, `SYNTAX-braces-v1.md`,
`AUDIT-v1.0.md` (root copies superseded by `docs/` versions).
