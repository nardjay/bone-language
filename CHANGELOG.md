# Changelog

All notable changes to Bone are documented here.

## Unreleased

Self-hosting Stage 1 (frontend in Bone):

- `selfhost/`: lexer, parser, arena AST, diagnostics, module loader, and
  a core type checker written in Bone (~6,600 lines), compiled by Stage 0
  to a native `bone-frontend` binary (`tokens` / `ast` / `check [--json]`).
  Parity harness `selfhost/parity.py` diffs Stage 0 vs Stage 1 tokens,
  AST, and check results across examples, selfhost sources (dogfood), and
  a valid/invalid corpus: 141/141 comparisons pass. Codegen remains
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
- Added CI (`.github/workflows/ci.yml`): `cargo test` on Ubuntu, then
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
  Wine) and Linux ARM64 (run under QEMU) verified locally; real
  Windows/ARM64 hardware not yet tested.
- Pre-release audit moved/retitled to `docs/AUDIT-v0.1.0.md`.
