# Changelog

All notable changes to Bone are documented here.

## Unreleased

Review fixes from the external repository review:

- README honesty pass: early-alpha status note up top, inline caveats where
  `asm!` / `comptime` / macros are promoted (`asm!` is `asm!("nop")`-only,
  `comptime` is consts + in-function blocks, macros are expression-only),
  and current security limits stated plainly (Windows/ARM64 not yet
  runtime-tested locally; CI cross-runs pending).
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
  output. CI is unverified until it runs on GitHub.
- Linux static PIE/ASLR: PIC codegen + runtime, `-pie
  --no-dynamic-linker` link, self-relocating `_start` (auxv AT_PHDR bias,
  RELATIVE relocs) for x86_64 and ARM64. Linux x86_64 verified running;
  ARM64 format-verified, execution via CI QEMU pending.
- Stack-overflow guard: call-depth counter in every function/closure
  prologue, limit 10000, clean panic with file:line and exit 101 instead
  of a segfault. Depth-based, not byte-based.
- Allocator: allocations ≥256 KiB use dedicated OS mappings returned to
  the OS on free (`munmap`/`VirtualFree`); small arena unchanged.
- Modules: duplicate function names across modules now work (per-module
  function namespacing, `pub` + circular-import checks intact); duplicate
  type names deferred with a plan in `docs/module-namespacing-plan.md`.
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
- Targets: Linux x86_64 (built and run), Windows x86_64 and Linux ARM64
  (format/disassembly-verified; runtime verification pending).
- Pre-release audit moved/retitled to `docs/AUDIT-v0.1.0.md`.
