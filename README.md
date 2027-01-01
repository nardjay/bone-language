# Bone

> **Status: Bone v0.1.0, early alpha.** Bone is a young, experimental
> compiler project — not production-ready. Syntax, stdlib, and behavior
> may still change, and
> some headline features are documented subsets (see the caveats below and
> `FEATURES.md` for the honest implemented-vs-subset-vs-not-yet list).

**Bone** is aiming to be a serious general-purpose programming language in
the spirit of Rust, built to compile **directly to native machine code** —
no bytecode, no VM, no interpreter, no transpiling to another language.

```bone
fn main():
    let mut hp = 100
    hp = hp - 35
    println("HP {hp}")
```

Pipeline: lexer (INDENT/DEDENT) → parser → type checker → Cranelift backend →
native machine code → linker → standalone executable.

## Goals

- **Mabilis** — fast AOT native code, small static executables (~50–60 KB),
  no garbage-collector pauses.
- **Madaya** — low-level trick power when you ask for it: `unsafe:` blocks,
  raw pointers, pointer arithmetic, bit operations, `#[repr(C)]` /
  `#[packed]` layout, `extern "C"` FFI, plus current subsets of `comptime`
  (consts + in-function blocks only), macros (declarative expression macros
  only), and `asm!` (currently `asm!("nop")` only — anything else is a clear
  compile error). Always visible, never hidden — `bone audit` lists every
  unsafe site.
- **Secured na nakakamatay** — the goal, not a finished claim. Memory-safe
  by default so far: no null (`Option` instead), `Result` + `?` instead of
  exceptions, bounds checks, integer overflow checks, checked casts, no
  undefined behavior in safe code, hardened binaries where the OS supports
  it (NX stack, RELRO, Windows NXCompat + ASLR flags). Current limits,
  honestly:
  - Linux binaries are static PIEs (ASLR, self-relocating, no dynamic
    linker or libc needed); Windows uses NXCompat + ASLR flags.
  - Large allocations (≥256 KiB) return to the OS on free; the small-object
    arena chunks are kept until exit, so small-allocation spikes are not
    returned.
  - Recursion is depth-guarded (call depth limit 10000, clean panic exit
    101 instead of a segfault); the guard counts calls, not stack bytes,
    so functions with very large frames have less headroom.
  - Windows x86_64 and Linux ARM64 outputs are format/disassembly-verified
    only — not yet runtime-tested (CI cross-run checks via Wine/qemu are
    being added; until they pass on GitHub, treat those targets as
    unverified).
- **Madali sa tao at AI** — one obvious way to do things, clear errors with
  file + line + hint, `bone check --json` machine-readable diagnostics for AI
  tools, one deterministic formatter style.

## Quick start

```sh
bone new myproj            # create a project (main.bone + bone.toml)
bone run myproj/main.bone  # compile to native code and run
bone build main.bone --target windows   # cross-compile a .exe
bone build main.bone --target linux     # Linux x86_64
bone build main.bone --target arm64     # Linux ARM64
bone check main.bone       # type-check only
bone check --json main.bone
bone fmt main.bone         # official formatting
bone test main.bone        # run #[test] functions
bone audit main.bone       # list unsafe / asm / extern sites
```

Building the compiler itself (Stage 0, written in Rust):

```sh
cargo build --release      # produces target/release/bone
```

The compiler embeds its freestanding native runtime
(`runtime/bone_runtime.c`, no libc) and needs `clang` + `ld.lld` /
`lld-link` on PATH to link executables.

## Targets

| Target flag | Output | Verified |
|---|---|---|
| `--target linux` | Linux x86_64 ELF, static, stripped | built **and run** |
| `--target windows` | Windows x86_64 PE32+ `.exe`, kernel32 only | built **and run under Wine** locally (exit 0); real Windows + GitHub CI pending |
| `--target arm64` | Linux ARM64 ELF, static PIE, stripped | built **and run under QEMU** locally (exit 0); real ARM64 hardware + GitHub CI pending |

## Examples

In `examples/`: `hello`, `player` (struct/enum/match), `calculator` (args),
`sorting` (closures), `json_demo`, `file_tool`, `text_game` (interactive),
`madaya` (unsafe/pointers/repr), `modules_main` + `greeter` (modules).

## Docs

- `LANGUAGE.md` — every implemented feature + stdlib, with runnable examples
  and an honest limits section.
- `FEATURES.md` — feature/status list: implemented vs subset vs not-yet.
- `docs/SPEC.md` / `docs/SYNTAX.md` — the original design spec and Style B
  indent syntax law (the superseded braces draft is archived at
  `docs/archive/SYNTAX-braces-v1.md`).
- `docs/AUDIT-v0.1.0.md` — pre-release audit with evidence.
- `CHANGELOG.md` — release notes, starting with the v0.1.0 alpha relabel.
- `runtime/README.md` — native runtime ABI contract.

## Self-hosting roadmap

Stage 0 (this release): compiler written in Rust. Stage 1 (done, frontend):
lexer, parser, AST, diagnostics, module loader, and a core type checker
written in Bone under `selfhost/`, verified against Stage 0 by a parity
harness (141/141 comparisons; see `selfhost/README.md`). Codegen is still
Rust + Cranelift. Stage 2: Bone-written codegen, then the Bone compiler
compiles itself with a fixed-point check. Stage 3: Rust retired to a
frozen seed.

## Name note

An older "Bone Lisp" exists, so publishing/selling as just "Bone" may
conflict. Personal use is fine.
