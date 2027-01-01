# Bone Language — Serious Design (original spec)

Status: original design spec (2027-01-01), kept as design intent. The
compiler now exists — Bone v0.3.0-alpha, Stage 0 written in Rust — so
where this spec and the implementation differ, `../FEATURES.md` and
`../LANGUAGE.md` describe what actually works today. This is a language +
compiler toolchain, NOT an app.
Date: 2027-01-01

## Goal
A real general-purpose programming language named **Bone**, not a toy command list.
Form: a standalone compiler toolchain (CLI) like Rust/Python/Go. No APK, no editor app, no UI.
You write `.bone` files in any editor, then compile/run them with the `bone` command.

## Targets (all from the first alpha, cross-compile from one machine)
- Windows x86_64 (`.exe`)
- Linux x86_64
- ARM64 (Linux/Android; Windows ARM64 later)
`bone build main.bone --target windows|linux|arm64`
(Verification status today: Linux x86_64 native run verified; Windows
x86_64 executed locally under Wine only; Linux ARM64 locally under QEMU
only; physical Windows/ARM64 hardware not verified; GitHub CI workflow
implemented locally only, not committed to GitHub, never executed
there. See the verification matrix in `../README.md`.)

## Core goals (user, 2027-01-01)
1. **Mabilis (fast)** — AOT native machine code, Cranelift optimizations, zero-cost abstractions,
   no GC pauses, small static executables, fast compile times (parallel codegen).
2. **Secured na nakakamatay (literally "secured to a deadly degree"; precisely: memory safety by default, with explicit unsafe escape hatches)** — memory-safe by default: no null, no dangling
   pointers, bounds-checked indexing, integer-overflow checks in debug / defined wrap-or-trap in release,
   no undefined behavior in safe Bone, `unsafe` only in explicit marked blocks, capability-style stdlib
   (file/network access must be declared), hardened binaries (PIE/ASLR, stack canaries, NX, RELRO where the OS supports).
3. **Madali para sa tao at AI (easy for humans and AI)** — one obvious way to write things, no magic,
   explicit types where it matters, deterministic formatter, errors that say what + where + how to fix,
   machine-readable JSON diagnostics (`bone check --json`) so AI tools can fix code reliably,
   small core language + clear stdlib names, docs with runnable examples for every function.
4. **Madaya (trick / low-level power, confirmed by user 2027-01-01)** — safe by default, but when you
   explicitly ask, Bone lets you go low: `unsafe { }` blocks, raw pointers `*T`, pointer arithmetic,
   bit operations + bitfields, exact memory layout `#[repr(C)]` / `#[packed]`, inline assembly `asm!`,
   direct syscalls `std.sys`, FFI to C libraries, compile-time execution `comptime`, and macros.
   Trick power is always visible in the code (`unsafe`/`asm!`/`comptime`) so humans and AI can audit it —
   that is how madaya and memory-safety-by-default coexist: power on purpose, never by accident.

## Honest architecture
Source `.bone` -> Lexer -> Parser (AST) -> Type checker -> Bone IR -> Cranelift backend -> native machine code -> linker -> executable.
DIRECT TO MACHINE CODE (user order 2027-01-01): no bytecode, no VM, no interpreter, no transpiling to C/JS/Python.
Cranelift only emits CPU instructions (x86_64 / ARM64); it is not another programming language in between.
Note on words: the tool that turns source into machine code is called a compiler by definition — Bone's compiler
outputs machine code directly, which is exactly what was asked for.
Every shipped command works for real. Audit, fix, recheck before release.

## Language rules
- Statically typed, type inference where safe. Wrong types fail before Run, with file + line + plain explanation.
- Immutable by default: `let` cannot change, `let mut` can. `const` for compile-time constants.
- No null. Missing value is `Option<T>` (`Some(x)` / `None`). Failure is `Result<T, E>` (`Ok(x)` / `Err(e)`), `?` propagates errors.
- Functions: `fn name(a: Int) -> Int { ... }`, closures, recursion, default + named arguments.
- Data: `struct`, `enum` with payloads, exhaustive `match` (compiler checks every case).
- Generics: `Vec<T>`, `Map<K, V>`, user generic functions/structs.
- Modules: multi-file projects, `import std.math`, `pub` visibility, no circular-import crashes (clear error).
- Control: `if / else if / else`, `while`, `for x in list`, `for i in 0..10`, `break`, `continue`, ternary-free (if is an expression).
- Strings: interpolation `"HP: {hero.hp}"`, escapes, Unicode-safe length/slicing rules documented.
- Numbers: `Int` (64-bit), `Float` (64-bit), explicit conversion only (`to_float(x)`), no silent precision loss.
- Memory: automatic (reference counting in the native runtime, linked into the executable). No manual free, no dangling pointers in safe code.
- Comments: `//` line, `/* */` block. Formatter enforces one official style.

## Example
```bone
import std.math

struct Player {
    name: String,
    hp: Int,
}

fn damage(player: Player, amount: Int) -> Player {
    let next_hp = math.max(0, player.hp - amount)
    return Player { name: player.name, hp: next_hp }
}

fn main() {
    let mut hero = Player { name: "Elon", hp: 100 }
    hero = damage(hero, 35)

    match hero.hp {
        0 => println("{hero.name} is down"),
        _ => println("{hero.name} HP: {hero.hp}"),
    }
}
```

## Standard library (initial alpha scope)
- `std.math` — abs, min/max, sqrt, pow, floor/ceil/round, sin/cos/tan, pi
- `std.string` — split, join, trim, upper/lower, contains, replace, parse Int/Float as Result
- `std.list` — map, filter, fold, sort, find, any/all (closures)
- `std.map` — keys, values, get as Option, insert, remove
- `std.file` — read/write text inside the project sandbox, Result errors
- `std.json` — parse/stringify with Result errors
- `std.time` — now, sleep, format
- `std.random` — seeded + system random, range, choice, shuffle
- `std.test` — `assert_eq`, run project tests with `bone test`

## Toolchain (CLI, not an app)
- `bone run main.bone` — compile to a native executable, then run it
- `bone check main.bone` — type-check only, errors with file + line
- `bone build main.bone` — compile DIRECT to a native machine-code executable (no bytecode file)
- `bone fmt main.bone` — official formatter
- `bone test` — run project tests
- `bone new myproject` — create project folder (main.bone + bone.toml)
- Implementation language for the compiler itself: Rust (fast, single binary, no runtime needed)
- Examples folder: real programs (calculator, sorting, JSON, file tools, mini text game) — all runnable
- Docs: `../LANGUAGE.md` reference, every feature + stdlib function with examples

## Not in the initial alpha (honest limits, later phases)
- Package registry, async/await, GUI/game engine libraries. (Native machine code IS in the alpha, not roadmap.)
  These are roadmap items, not fake commands in the alpha.
  (Update, v0.2.0-alpha: threads shipped as `std.thread` and a
  path+git package manager shipped — still no central registry.
  Update, v0.3.0-alpha: async/await shipped (`async fn` ->
  `Future<T>`, `std.async`, thread-per-task), TLS/https shipped in
  `std.net` on Linux (system `openssl` command, verification always
  on; Windows https returns `Err`), and `bone lsp` shipped. Still no
  central registry. See `production-roadmap.md`.)

## Quality gate
- Hundreds of automated tests: lexer, parser, type checker, native codegen (compiled programs actually run and checked), stdlib, error messages, formatter.
- Audit before release, fix confirmed issues only (never invented), recheck, then ship the toolchain source + binary.

Syntax plan: see `SYNTAX.md` (same `docs/` folder).

## General-purpose + self-hosting (user, 2027-01-01)
Bone is a general-purpose language like Rust — for any program: tools, games, servers, systems, apps via libraries.
Not a domain-specific or toy language.

Self-hosting roadmap (rewrite Bone in Bone when the language is ready):
- Stage 0: first Bone compiler written in Rust (bootstrap compiler). This is what the v0.3.0-alpha builds.
- Stage 1: rewrite the Bone compiler in Bone itself (lexer, parser, type checker, IR, codegen, CLI, formatter).
  Backend: FFI to Cranelift first; later a Bone-written native codegen emitting machine code directly.
  Stage 0 compiles Stage 1.
- Stage 2: Stage 1 compiles itself. Output must pass the full test suite and produce a working compiler
  that compiles the same source again (fixed-point check).
- Stage 3: Rust bootstrap is retired to a frozen seed binary for rebuilding from scratch; all new
  development happens in Bone. Rust is no longer needed day-to-day.
Self-hosting starts only when Bone has: modules, enums/match, generics, Vec/Map/String, file I/O,
Result errors, FFI — i.e. when writing a compiler in Bone is honest work, not a stunt.
