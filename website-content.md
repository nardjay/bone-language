# Bone website — content brief (verified)

For the website builder. Everything in this file is sourced from
`README.md`, `LANGUAGE.md`, `FEATURES.md`, `docs/SYNTAX.md`,
`CHANGELOG.md`, `selfhost/README.md`, `SECURITY.md`, and
`examples/*.bone` in this repo (Bone **v0.1.0-alpha**), and every code
snippet below was actually compiled and run with `./bone`
(`bone --version` → `bone 0.1.0-alpha`) on 2027-01-01. Outputs shown
are the exact captured stdout. Do not add features, benchmarks, or
claims that are not in this brief.

**Tone:** honest early-alpha. Bone is experimental and not
production-ready; say so up front, proudly and plainly. No hype
superlatives, no invented benchmarks, no "blazingly fast" numbers —
benchmarks are published in benchmarks/RESULTS.md — quote only those
numbers, with their caveats. Filipino identity phrases stay,
always with the precise English meaning next to them.

## Do-not-claim list (builder must obey)

- Do NOT claim production-ready, stable, or 1.0. It is v0.1.0-alpha;
  syntax, stdlib, and behavior may still change.
- Do NOT claim a security guarantee. Precise wording only: "memory
  safety by default, with explicit unsafe escape hatches." No
  independent security audit or fuzzing campaign has happened yet.
- Do NOT claim Windows or ARM64 are verified on real hardware.
  Windows x86_64 ran locally under Wine only; Linux ARM64 ran locally
  under QEMU only. Linux x86_64 is the only natively verified target.
- Do NOT claim GitHub CI exists, runs, or passes. The workflow file
  is implemented locally only, not committed to GitHub, never executed
  there.
- Do NOT claim Bone compiles itself. Stage 1 frontend is written in
  Bone; codegen is still Rust + Cranelift. That is Stage 2, not done.
- Do NOT present `asm!`, `comptime`, or macros as full features:
  `asm!` is `asm!("nop")`-only, `comptime` is consts + in-function
  blocks, macros are declarative expression macros only.
- Do NOT claim: borrow checker/lifetimes, async, threads, networking
  stdlib, package manager, language server/IDE tooling, dynamic trait
  objects, Windows ARM64, Android/phone target. None exist in v0.1.0.
- Do NOT list `F32`/`F64` or safe references `&T`/`&mut T` as
  implemented types — they appear in the syntax plan
  (`docs/SYNTAX.md`) but not in the implemented list
  (`LANGUAGE.md`/`FEATURES.md`). `async`/`await` are reserved
  keywords only.
- Executable size: "~117 KB hello-world, measured (116,792 bytes) small static executables" is the only
  size claim allowed (from README/benchmarks). Speed benchmarks exist
  only as published in benchmarks/RESULTS.md, with caveats.
- License: MIT as declared in `Cargo.toml`; a standalone `LICENSE`
  file is not yet in the repository. Say exactly that if mentioned.
- Name note: an older "Bone Lisp" exists, so publishing/selling as
  just "Bone" may conflict; personal use is fine.

---

## 1. Hero

Badge: `v0.1.0-alpha — early alpha, experimental`

Headline options (pick one, do not embellish):

- A: "Bone — direct to machine code."
- B: "A serious language that compiles straight to native code."
- C: "No VM. No bytecode. Just Bone, compiled to machine code."

Sub-headline (accurate, use as-is or lightly trimmed):

> Bone is an experimental, serious general-purpose programming
> language in the spirit of Rust, built to compile directly to
> native machine code — no bytecode, no VM, no interpreter, no
> transpiling to another language. Indent blocks instead of braces,
> no null, no exceptions, and low-level power that is always visible
> in the code.

CTAs: "Get started" (→ install section), "Take the tour"
(→ tutorial snippets), "GitHub" (→
https://github.com/nardjay/bone-language).

Hero code (verified, output below it):

```bone
import std.math

struct Player:
    name: String
    hp: Int
    level: Int

enum Event:
    Damage(amount: Int)
    Heal(amount: Int)
    LevelUp

fn apply(player: Player, event: Event) -> Player:
    match event:
        Event.Damage(amount):
            let hp = math.max(0, player.hp - amount)
            return Player(name=player.name, hp=hp, level=player.level)
        Event.Heal(amount):
            let hp = math.min(100, player.hp + amount)
            return Player(name=player.name, hp=hp, level=player.level)
        Event.LevelUp:
            return Player(name=player.name, hp=player.hp, level=player.level + 1)

fn main():
    let mut hero = Player(name="Elon", hp=100, level=1)
    hero = apply(hero, Event.Damage(35))
    hero = apply(hero, Event.Heal(10))
    hero = apply(hero, Event.LevelUp)
    if hero.hp > 50:
        println("{hero.name} is strong: HP {hero.hp} level {hero.level}")
    else:
        println("{hero.name} needs rest: HP {hero.hp}")
```

Output:

```text
Elon is strong: HP 75 level 2
```

Small print under hero: "Early alpha — not production-ready. Syntax,
stdlib, and behavior may still change."

## 2. The four goals (feature pillars)

Bone's goals keep their Filipino names, with the precise English
meaning next to each:

### Mabilis (fast)
AOT native code via a Cranelift backend, small static executables
(~117 KB hello-world, measured (116,792 bytes)), no garbage-collector pauses. Freestanding runtime, no
libc. (Benchmarks published in benchmarks/RESULTS.md, with caveats.)

### Madaya (low-level trick power)
Power when you ask for it, always visible in the code: `unsafe:`
blocks, raw pointers `*T` / `*mut T`, pointer arithmetic, bit
operations, `#[repr(C)]` / `#[packed]` layout, `extern "C"` FFI —
plus current subsets of `comptime` (consts + in-function blocks
only), macros (declarative expression macros only), and `asm!`
(currently `asm!("nop")` only — anything else is a clear compile
error). `bone audit` lists every unsafe site with file:line.

### Secured na nakakamatay (literally "secured to a deadly degree")
The aspiration, stated precisely: **memory safety by default, with
explicit unsafe escape hatches.** So far that means no null
(`Option` instead), `Result` + `?` instead of exceptions, bounds
checks, integer overflow checks, checked casts, division-by-zero
and shift-range checks (all panic with message + file:line, exit
code 101), a recursion depth guard (call depth limit 10000, clean
panic instead of a segfault), and hardened binaries where the OS
supports it (Linux: static PIE with ASLR, NX stack, RELRO, BIND_NOW,
stripped, no dynamic linker/libc; Windows: NXCompat + ASLR flags).
This is a design goal backed by those checks, not a proven security
guarantee — no independent security audit or fuzzing campaign yet.

### Madali sa tao at AI (easy for humans and AI)
One obvious way to do things, clear errors with file + line + hint,
`bone check --json` machine-readable diagnostics for AI tools, one
deterministic formatter style (`bone fmt`, idempotent). Indent
blocks, no braces, no semicolons.

## 3. More implemented features (grid / list copy)

All implemented and tested in v0.1.0-alpha (from `FEATURES.md`):

- Style B indent syntax: colon + 4-space blocks, tabs are an error,
  `elif`, no semicolons (except inside `[T; N]` array types),
  one-line blocks (`if hp <= 0: return`)
- Types after the name, type inference, `let` immutable /
  `let mut` / `const`
- String interpolation `"{hp}"`, escapes, raw strings `r"..."`,
  `\{` / `\}` for literal braces
- Functions: default args, named args, recursion, generics with
  trait bounds
- Closures `|x| expr` with by-value captures, function values
  `fn(Int) -> Int`
- Structs + `impl` methods (`self`, `mut self`), struct update
  `Player(..p, hp=50)`; no classes, no inheritance
- Enums with payloads, exhaustive `match` (missing arm = compile
  error), patterns, guards, or-patterns, range patterns, match
  expressions
- Traits with default methods, static dispatch
- `Option` / `Result` + `?`, `if let`, `while let`, `let ... else:`
- Vec / Map / tuple / fixed array `[T; N]` literals and methods
- Modules: `import greeter`, `import game.player` loads
  `game/player.bone`, `pub` visibility enforced, circular import
  detection, per-module namespacing for duplicate function and type
  names (qualified `module.Type`)
- Control flow: if/elif/else, while, loop, for (range/vec/map/
  string/array), labeled `break outer` / `continue`, ternary
  `a if cond else b`
- Operators: arithmetic, comparison (no chaining — `1 < 2 < 3` is an
  error), `and`/`or`/`not` + `&&`/`||`/`!`, bit ops, shifts, ranges
  `0..10` / `0..=10`
- No silent conversion, no truthiness (`if 1` is an error), no silent
  Int/Float mixing; explicit `to_int` / `to_float` / `to_string`,
  checked cast `44 as U8` (out-of-range panics)
- Errors: file:line:column, error code, message, fix-it hint;
  `bone check --json` for tools/AI
- `#[test]` functions run natively with `bone test`;
  `#[deprecated("...")]` warnings
- `size_of<T>()`, `align_of<T>()`, `ptr_of` / `ptr_mut_of`,
  `string.as_ptr()`

## 4. How it compiles (architecture)

```text
.bone source
  -> lexer (INDENT/DEDENT)
  -> parser
  -> type checker
  -> Cranelift backend (native machine code)
  -> linker (ld.lld / lld-link, freestanding runtime, no libc)
  -> standalone executable
```

Stage 0 compiler is written in Rust. The native runtime is
freestanding C (`runtime/bone_runtime.c`, no libc), embedded in the
compiler and linked into every executable.

## 5. Targets and verification matrix (use verbatim)

This matrix is the single source of truth for verification claims.
Do not soften or upgrade any cell.

| Target | Output | Built | Executed | Physical hardware | GitHub CI |
|---|---|---|---|---|---|
| `--target linux` (Linux x86_64) | ELF, static PIE, stripped | Yes | **Yes — native run verified** locally | Yes (the build machine) | Not run |
| `--target windows` (Windows x86_64) | PE32+ `.exe`, kernel32 only | Yes | **Locally under Wine only** | **Not verified** on real Windows hardware | Not run |
| `--target arm64` (Linux ARM64) | ELF, static PIE, stripped | Yes | **Locally under QEMU only** | **Not verified** on real ARM64 hardware | Not run |

Precisely: Linux x86_64 is the only natively verified target.
Windows executables ran locally under Wine (a compatibility layer,
not Windows) and ARM64 executables locally under QEMU (an emulator,
not ARM64 hardware); neither is verified on physical hardware or its
real OS yet. GitHub CI is not operational: the workflow is
implemented locally only, not committed to GitHub (the automation
connector gets 403 on workflow files), and has never been executed
on GitHub. The compiler itself is only verified on Linux x86_64.

## 6. Self-hosting status

- **Stage 0 (this release):** compiler written in Rust.
- **Stage 1 (done, frontend):** lexer, parser, AST, diagnostics,
  module loader, and a core type checker written in Bone under
  `selfhost/` (~6,600 lines of Bone), compiled by Stage 0 to a native
  `bone-frontend` binary (`tokens` / `ast` / `check [--json]`).
  It passes **150/150 comparisons against Stage 0 across the
  documented test corpus (47 files)** — examples, the selfhost
  sources themselves (dogfood), and a valid/invalid corpus. A finite
  corpus does not establish complete compiler equivalence; the
  Stage 1 checker is a documented subset (permissive where it does
  not cover a rule — e.g. full inference, comptime evaluation,
  unsafe/pointer discipline, macro expansion beyond existence/arity)
  and is **not yet a replacement for the complete Stage 0 compiler**.
- **Stage 2 (next):** codegen written in Bone, then the Bone
  compiler compiles itself with a fixed-point check.
- **Stage 3:** Rust retired to a frozen bootstrap seed.

Codegen is still Rust + Cranelift, so **Bone does not yet compile
itself.**

## 7. Alpha limits (honest list — publish it, don't hide it)

- `asm!` supports only `asm!("nop")` on all targets; other asm is a
  clear compile error, never faked.
- `comptime` is a subset: const values and in-function
  `let x = comptime:` blocks (let-lines + final value). Const
  evaluator covers literals, consts, arithmetic, Vec consts, and
  pure function calls with limited statements. Top-level `comptime:`
  blocks are rejected with guidance.
- Macros are declarative expression macros with parameter
  substitution only. No preprocessor, no token-stream macros.
- Traits: static dispatch only, no dynamic trait objects (`dyn`).
- Modules: duplicate const/macro names across modules are an error;
  cross-module const/macro namespacing is deferred.
- Formatter is line-based (indent normalization, spacing, sorted top
  imports, blank-line collapse); preserves comments/strings, does
  not reprint the AST.
- Closures capture by value (snapshot at creation), not by reference.
- String `len()`/`slice`/`index_of` use byte indices; `s[i]` and
  iteration use codepoint indices; `char_count()` counts codepoints.
- Map/Json object iteration order is hash order (unspecified) — key
  order in printed JSON can vary; don't promise an order.
- Memory: bump + free-list arena for small allocations (16 MiB
  chunks kept until exit, so small-allocation spikes are not
  returned to the OS); allocations ≥256 KiB use a dedicated OS
  mapping and return to the OS on free. Single-threaded, no GC.
- No borrow checker/lifetimes (this alpha uses heap values +
  allocator instead), no async, threads, networking stdlib, package
  manager, or language server yet.
- Recursion depth guard is depth-based (limit 10000), not
  byte-based — very large frames have less headroom.
- Pointer-pointer subtraction: cast to `Int` for pointer difference
  in this alpha.
- Capability-style stdlib is represented by explicit
  `import std.file` etc.; no separate capability declaration system
  yet.
- Windows/ARM64/CI verification: see the matrix in §5.

Roadmap (not in v0.1.0): self-hosting Stage 2–3, full inline
assembly per target, full comptime, dynamic trait objects, async,
threads, networking stdlib, package manager, language server,
Windows ARM64 target, borrow checker/lifetimes.

## 8. Install / build from source (exact steps)

There is no package-manager release yet: you build the compiler
(Stage 0, written in Rust) from source.

### Prerequisites

- **Rust toolchain** (`cargo` + `rustc`, stable) — to build the
  compiler. Install via https://rustup.rs if you don't have it.
- **`clang` + `ld.lld`** on PATH — the compiler embeds its
  freestanding native runtime (`runtime/bone_runtime.c`, no libc)
  and uses these to assemble/link Linux x86_64 and Linux ARM64
  executables.
- **Additionally `lld-link` + `llvm-dlltool`** on PATH — only needed
  for `--target windows` (linking the `.exe` and generating the
  kernel32 import library).

On Debian/Ubuntu, the `clang` and `lld` packages provide all four
tools (versioned names like `lld-link-18` also work if the
unversioned name is missing — Bone tries both).

### Build

```sh
git clone https://github.com/nardjay/bone-language
cd bone-language
cargo build --release      # produces target/release/bone
cp target/release/bone ./bone
./bone --version           # bone 0.1.0-alpha
```

Invoke it as `./bone` from the repo root, or use the full path
`target/release/bone`. Nothing is installed system-wide by the build.

### Optional: put `bone` on your PATH

Linux/macOS shell:

```sh
mkdir -p ~/.local/bin
cp target/release/bone ~/.local/bin/bone   # ensure ~/.local/bin is on PATH
bone --version
```

Windows (PowerShell, after building with a Windows Rust toolchain —
note the built compiler itself is only verified on Linux x86_64 so
far, see §5):

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE\bin"
Copy-Item target\release\bone.exe "$env:USERPROFILE\bin\bone.exe"
# add $env:USERPROFILE\bin to your user PATH, then open a new terminal
bone --version
```

### Quick start

```sh
bone new myproj            # create a project (main.bone + bone.toml)
bone run myproj/main.bone  # compile to native code and run
# Hello from Bone!

bone build main.bone --target linux     # Linux x86_64 executable
bone build main.bone --target windows   # cross-compile a Windows .exe
bone build main.bone --target arm64     # Linux ARM64 executable
bone check main.bone       # type-check only
bone check --json main.bone
bone fmt main.bone         # official formatting
bone test main.bone        # run #[test] functions
bone audit main.bone       # list unsafe / asm / extern sites
```

(Verified: `bone new myproj` creates `myproj/main.bone` containing
`fn main():` + `println("Hello from Bone!")` and `myproj/bone.toml`
with `[package]`, `name = "myproj"`, `version = "0.1.0"`.)

## 9. CLI commands (complete, from `bone --help`)

```text
bone 0.1.0-alpha
Bone — a serious general-purpose programming language, direct to machine code.

USAGE:
  bone new <name>                 create a new project
  bone run <file.bone> [-- args]  compile to native code and run
  bone build <file.bone> [--target windows|linux|arm64] [-o out] [--release]
  bone check <file.bone> [--json] type-check only
  bone fmt <file.bone> [--check]  format (official style)
  bone test [file.bone]           run #[test] functions
  bone audit <file.bone>          list unsafe/asm/extern sites
  bone dump-tokens <file.bone>    print lexer tokens (self-host parity)
  bone dump-ast <file.bone>       print AST S-expression (self-host parity)
  bone --version
```

Notes for copy: `bone run` passes program arguments after `--`;
`bone fmt --check` suits CI/AI tooling; `dump-tokens`/`dump-ast`
exist for the self-host parity harness and are **not a stable public
API** — don't feature them as user commands. `main` may be
`fn main()`, `fn main(args: Vec<String>)` (args exclude the program
name), and may return `Int` as the exit code. Runtime safety
failures panic with `panic: <msg> at <file>:<line>` and exit 101.
Verified example: `bone check --json` on a valid file prints
`{"ok":true,"diagnostics":[]}`.

## 10. Types

| Type | Meaning |
|---|---|
| `Int` | 64-bit signed integer (i64) |
| `Float` | 64-bit float (f64) |
| `Bool` | `true` / `false` |
| `String` | UTF-8, owned |
| `Char` | one Unicode scalar |
| `Byte` | 0..255 |
| `I8 I16 I32 I64 U8 U16 U32 U64` | exact-size ints for layout/low-level work |
| `Vec<T>` | growable list, literal `[1, 2, 3]` |
| `Map<K, V>` | hash map, literal `{"hp": 100}` |
| `Option<T>` | `Some(v)` or `None` — replaces null |
| `Result<T, E>` | `Ok(v)` or `Err(e)` — replaces exceptions |
| `(Int, String)` | tuple |
| `[Int; 3]` | fixed array, length in type |
| `fn(Int) -> Int` | function type |
| `*T` / `*mut T` | raw pointers — madaya, `unsafe:` only |

Syntax rules worth a "feel of Bone" box: indent = block (colon +
4 spaces, tabs are an error), no braces for blocks ever (braces only
for map literals and string interpolation), no semicolons, types
after the name (`let hp: Int = 100`), `snake_case` functions/
variables, `PascalCase` types, `SCREAMING_CASE` constants, `//`
comments, raw strings `r"C:\path"`, escapes `\n \t \" \\ \{ \}`,
integer literals with underscores/bases (`1_000_000`, `0xFF`,
`0b1010`), explicit `return` for values (no hidden last-expression
return). Reserved keywords: `fn let mut const struct enum trait impl
match if elif else while for loop in return break continue import
pub as unsafe extern comptime macro true false self Self type where
async await` (async/await reserved for later).

Vec methods: push/pop/first/last/get/set/insert/remove/contains/
index_of/reverse/sort/slice/concat/clear/map/filter/find/any/all/
fold/enumerate/join/sum/min/max/is_empty. Map methods: get/get_or/
set/insert/has/remove/keys/values/clear/len/is_empty. Methods also
exist on String/Option/Result/Json/Int/Float/Bool/Char/array.

## 11. Standard library

Import only what you use: `import std.math`, then call
`math.max(3, 9)`.

- **Global** (no import): `println print eprintln panic assert
  assert_eq read_line input len range exit to_int to_float
  to_string parse_int parse_float abs min max clamp sqrt sin cos
  tan exp log floor ceil round pow`
- **std.math**: `abs min max clamp sqrt sin cos tan exp log floor
  ceil round pow pi e`
- **std.string**: `split join trim upper lower contains starts_with
  ends_with replace repeat len index_of parse_int parse_float`
- **std.list**: `map filter fold find any all sort reverse sum min
  max range`
- **std.map**: `new get set insert has remove keys values len`
- **std.file**: `read write append exists delete` — read/write/
  append/delete return `Result<_, String>`
- **std.json**: `parse stringify null bool int float string array
  object`; Json methods: `get at len kind as_int as_float as_bool
  as_string is_null/is_bool/is_int/is_float/is_string/is_array/
  is_object stringify`
- **std.time**: `now_ms sleep_ms format now_string`
- **std.random**: `seed next range float choice shuffle` (seeded =
  deterministic; fast PRNG, **not** cryptographically secure)
- **std.test**: `assert assert_eq`
- **std.sys**: `exit getenv platform arch` — `platform()` is
  `"linux"`/`"windows"`, `arch()` is `"x86_64"`/`"arm64"` per build
  target

No networking module exists yet — don't imply one.

## 12. Tutorial snippets (every one verified by running it)

13 snippet units verified in total: the hero snippet in §1 plus the
12 below (modules is one unit with two files; the test snippet was
verified with both `bone run` and `bone test`). Run any of them with
`bone run file.bone`.

### 12.1 Hello

```bone
fn main():
    let mut hp = 100
    hp = hp - 35
    println("Hello from Bone!")
    println("HP {hp}")
```

```text
Hello from Bone!
HP 65
```

### 12.2 Variables, constants, types

`let` is immutable (assigning to it is a compile error with a hint);
`let mut` is mutable; types go after the name; `const` is evaluated
at compile time; casts with `as` are checked.

```bone
const MAX_HP: Int = 100

fn main():
    let name = "Elon"
    let mut hp: Int = MAX_HP
    hp -= 35
    let alive: Bool = hp > 0
    let ratio: Float = 0.75
    let small = 44 as U8
    let (x, y) = (10, 20)
    println("{name} HP {hp} alive {alive}")
    println("ratio {ratio} small {small} point {x},{y}")
```

```text
Elon HP 65 alive true
ratio 0.75 small 44 point 10,20
```

### 12.3 Functions, closures, generics

Default args, named args, generics, closures capturing by value.

```bone
fn greet(name: String, punct: String = "!") -> String:
    return "Hello {name}{punct}"

fn identity<T>(x: T) -> T:
    return x

fn main():
    println(greet("Elon"))
    println(greet("Elon", punct="?"))
    println(identity(42))
    let base = 100
    let add_base = |x| x + base
    println(add_base(5))
    println([1, 2, 3].map(|n| n * 10))
```

```text
Hello Elon!
Hello Elon?
42
105
[10, 20, 30]
```

### 12.4 Control flow

Inclusive/exclusive ranges, `elif`, ternary, `while let`, labeled
break. Also available: `while cond:`, `loop:` / `loop label:`,
`continue`, one-line blocks, `and`/`or`/`not` (or `&&`/`||`/`!`).

```bone
fn main():
    let mut total = 0
    for i in 1..=100:
        total += i
    if total > 5000:
        println("big")
    elif total > 100:
        println("mid")
    else:
        println("small")
    let label = "big" if total > 50 else "small"
    println("total {total} label {label}")
    let mut stack = [1, 2, 3]
    while let Some(v) = stack.pop():
        println(v)
    for i in 0..10 outer:
        for j in 0..10:
            if i * j == 12:
                println("found {i} x {j}")
                break outer
```

```text
big
total 5050 label big
3
2
1
found 2 x 6
```

### 12.5 Structs, enums, match

No classes, no inheritance — structs + `impl` + traits (default
methods, static dispatch). `match` is exhaustive: a missing arm is a
compile error. Match also works as an expression, with guards
(`n if n > 10:`), range patterns (`50..100:`), or-patterns, and `_`.

```bone
struct Player:
    name: String
    hp: Int

impl Player:
    fn heal(mut self, amount: Int):
        self.hp += amount

enum Event:
    Damage(amount: Int)
    Heal(amount: Int)
    LevelUp

fn apply(hp: Int, event: Event) -> Int:
    match event:
        Event.Damage(amount):
            return hp - amount
        Event.Heal(amount):
            return hp + amount
        Event.LevelUp:
            return hp

fn main():
    let mut hero = Player(name="Elon", hp=65)
    hero.heal(10)
    let hurt = Player(..hero, hp=50)
    println("{hero.name} {hero.hp} {hurt.hp}")
    println(apply(100, Event.Damage(35)))
    println(apply(65, Event.Heal(10)))
    println(apply(75, Event.LevelUp))
```

```text
Elon 75 50
65
75
75
```

### 12.6 Option and Result (no null, no exceptions)

`?` propagates `Err`; `let ... else:` requires the else block to
diverge.

```bone
fn maybe_div(a: Int, b: Int) -> Result<Int, String>:
    if b == 0:
        return Err("div by zero")
    return Ok(a / b)

fn compute() -> Result<Int, String>:
    let x = maybe_div(10, 2)?
    return Ok(x + 1)

fn main():
    println(compute().unwrap())
    println(maybe_div(1, 0).unwrap_or(9))
    let o: Option<Int> = Some(5)
    if let Some(v) = o:
        println(v)
    let Some(w) = o else:
        panic("missing")
    println(w)
```

```text
6
9
5
5
```

### 12.7 Vec and Map

```bone
fn main():
    let mut scores = [42, 7, 99, 13]
    scores.push(56)
    scores.sort()
    println(scores)
    println(scores.filter(|s| s > 40))
    println(scores.fold(0, |acc, s| acc + s))
    println(scores[1..3])
    let mut map: Map<String, Int> = {"elon": 100}
    map.set("bone", 90)
    println(map.get("elon").unwrap())
    println(map.get_or("missing", 7))
    println(map.has("bone"))
```

```text
[7, 13, 42, 56, 99]
[42, 56, 99]
217
[13, 42]
100
7
true
```

### 12.8 Modules

One file = one module. `pub` items are visible to importers;
non-`pub` items are private (enforced). Circular imports are an
error. `import game.player` loads `game/player.bone`. (These are
`examples/greeter.bone` + `examples/modules_main.bone` verbatim.)

`greeter.bone`:

```bone
pub fn greet(name: String) -> String:
    return "Hello, {name}!"

pub fn double(x: Int) -> Int:
    return x * 2
```

`main.bone`:

```bone
import greeter

fn main():
    println(greeter.greet("Elon"))
    println("double 21 = {greeter.double(21)}")
```

```text
Hello, Elon!
double 21 = 42
```

### 12.9 Unsafe / madaya

Danger is always visible: `unsafe:`, raw pointers, `asm!`, FFI.
`bone audit` lists every site. Remember the subset limits: `asm!`
is `asm!("nop")`-only, macros are expression macros, `comptime` is
consts + in-function blocks.

```bone
#[repr(C)]
struct Header:
    magic: U32
    version: U16
    flags: U16

extern "C":
    fn strlen(s: *Byte) -> Int

macro double_it(x):
    x + x

fn main():
    println(size_of<Header>())
    let mut hp = 100
    unsafe:
        let p: *mut Int = ptr_mut_of(hp)
        *p = 9999
        asm!("nop")
        println(strlen("hello bone".as_ptr()))
    println(hp)
    println(double_it!(21))
    let answer = comptime:
        6 * 7
    println(answer)
```

```text
8
10
9999
42
42
```

Verified `bone audit` output for this file (8 sites):

```text
audit snippets/09_unsafe.bone: 8 unsafe site(s):
  snippets/09_unsafe.bone:8: extern "C" fn strlen
  snippets/09_unsafe.bone:16: unsafe block
  snippets/09_unsafe.bone:17: ptr_mut_of
  snippets/09_unsafe.bone:18: writing through a raw pointer
  snippets/09_unsafe.bone:19: inline assembly
  snippets/09_unsafe.bone:19: asm!
  snippets/09_unsafe.bone:20: calling extern fn strlen
  snippets/09_unsafe.bone:20: string.as_ptr()
```

(Path prefix depends on where the file lives; line numbers match the
snippet above.)

### 12.10 Strings

String `len()` is bytes; `char_count()`, `s[i]`, and iteration are
codepoints.

```bone
fn main():
    let s = "  Bone Language  "
    println(s.trim().lower())
    println("a,b,c".split(","))
    println(["x", "y"].join("-"))
    println("héllo".char_count())
    for ch in "bone":
        println(ch)
```

```text
bone language
[a, b, c]
x-y
5
b
o
n
e
```

### 12.11 Standard library

Seeded random is deterministic. `sys.platform()` / `sys.arch()`
reflect the build target, so the last two lines vary by target —
shown here for Linux x86_64.

```bone
import std.math
import std.random
import std.sys

fn main():
    println(math.max(3, 9))
    println(math.clamp(150, 0, 100))
    random.seed(42)
    println(random.range(1, 101))
    println(sys.platform())
    println(sys.arch())
```

```text
9
100
1
linux
x86_64
```

### 12.12 Tests in Bone

```bone
fn add(a: Int, b: Int) -> Int:
    return a + b

#[test]
fn test_add():
    assert_eq(add(2, 3), 5)

fn main():
    println(add(2, 3))
```

`bone run` prints `5`. `bone test file.bone` prints:

```text
ok test_add
1 test(s) passed
```

## 13. Examples in the repo (all run, exact outputs)

In `examples/`. Run one with `bone run examples/player.bone`.
Verified 2027-01-01 with `./bone` (v0.1.0-alpha). No example failed
unexpectedly; `greeter.bone` is a library module with no `main`, so
running it directly is an expected compile error (see below), and
`text_game.bone` is interactive.

| File | What it shows | Command | Exact output |
|---|---|---|---|
| `hello.bone` | hello world | `bone run examples/hello.bone` | `Hello from Bone!` |
| `player.bone` | struct/enum/match, `std.math` | `bone run examples/player.bone` | `Elon is strong: HP 75 level 2` |
| `calculator.bone` | CLI args, match expression | `bone run examples/calculator.bone -- 6 * 7` | `6 * 7 = 42` (no args: `usage: calculator <a> <op> <b>`, exit 1) |
| `sorting.bone` | closures, Vec methods | `bone run examples/sorting.bone` | see below |
| `json_demo.bone` | `std.json` parse/build | `bone run examples/json_demo.bone` | see below |
| `file_tool.bone` | `std.file` write/read/delete | `bone run examples/file_tool.bone` | see below |
| `madaya.bone` | unsafe/pointers/`#[repr(C)]` | `bone run examples/madaya.bone` | see below |
| `modules_main.bone` + `greeter.bone` | modules, `pub` | `bone run examples/modules_main.bone` | `Hello, Elon!` / `double 21 = 42` |
| `text_game.bone` | interactive guess-the-number, `std.random`, `read_line` | `bone run examples/text_game.bone` | interactive; with immediate EOF it prints `Guess a number 1..100` then `guess: bye` |
| `greeter.bone` | library module (no `main`) | — (imported by `modules_main.bone`) | running it directly: `error[E5004]: no fn main found` with hint, exit 1 — expected, it is not a program |

`sorting.bone` output:

```text
sorted: [7, 7, 13, 42, 56, 99]
doubled: [14, 14, 26, 84, 112, 198]
big: [42, 56, 99]
sum: 224
names: [bone, go, rust, zig]
```

`json_demo.bone` output (note: Json object key order is hash order,
unspecified — the `built:` line's key order may vary between builds;
don't hard-code an order promise):

```text
name: Elon
hp: 75
tag0: bone
built: {"fast":true,"version":1,"lang":"Bone"}
```

`file_tool.bone` output (writes `bone_demo.txt`, reads it back, then
deletes it):

```text
Bone writes files natively.
Second line.
exists: true
deleted, exists: false
```

`madaya.bone` output:

```text
Header size: 8 align: 4
hp after unsafe: 9999
flags: 163
```

## 14. FAQ

**Is Bone production-ready?**
No. Bone v0.1.0-alpha is an early alpha, experimental compiler
project. Syntax, stdlib, and behavior may still change, and some
headline features are documented subsets. Build things, break
things, report what you find — don't ship critical software on it
yet.

**Why "direct to machine code"?**
Bone compiles `.bone` source through a Cranelift backend to native
machine code and links a standalone executable with a freestanding
runtime (no libc). There is no bytecode, no VM, no interpreter, and
no transpiling to another language.

**Is it like Rust?**
Bone aims to be a serious general-purpose language in the spirit of
Rust — memory safety by default, explicit unsafe escape hatches,
`Option`/`Result`, traits, exhaustive match — but with indent
blocks instead of braces and no borrow checker/lifetimes in this
alpha (heap values + allocator instead). The Stage 0 compiler is
written in Rust; the Stage 1 frontend is written in Bone.

**Why no braces or semicolons?**
Style B indent syntax: a colon opens a block, 4-space indent is the
block, dedent closes it. Braces are only for data — map literals
`{"hp": 100}` and string interpolation `"{hp}"`. Tabs are a compile
error. One official formatter style (`bone fmt`).

**Null? Exceptions? Garbage collector?**
None of the three. Absence is `Option<T>` (`Some`/`None`), errors
are `Result<T, E>` with `?` propagation, and memory is a bump +
free-list arena (large allocations ≥256 KiB return to the OS on
free) — no GC pauses.

**How fast is it?**
It compiles ahead-of-time to native code with small static
executables (~117 KB hello-world, measured) and no GC. Benchmarks are
published in benchmarks/RESULTS.md; the website must not invent any
numbers beyond that run and must keep its caveats.

**How secure is it?**
The goal is stated precisely: memory safety by default, with
explicit unsafe escape hatches. Bounds, overflow, division-by-zero,
cast-range, and shift checks panic with file:line (exit 101);
recursion is depth-guarded; binaries are hardened where the OS
supports it (NX, RELRO/ASLR on Linux, NXCompat + ASLR on Windows).
It is not a proven guarantee: no independent security audit or
fuzzing campaign yet. `bone audit` lists every unsafe/asm/extern
site so danger stays visible. Don't rely on Bone for
security-critical software at this stage.

**Which platforms can I target?**
Linux x86_64 (`--target linux`, natively verified), Windows x86_64
(`--target windows`, executed locally under Wine only, not verified
on real Windows hardware), and Linux ARM64 (`--target arm64`,
executed locally under QEMU only, not verified on real ARM64
hardware). GitHub CI has not run yet. The compiler itself is only
verified on Linux x86_64. There is no Android/phone target.

**Does Bone compile itself?**
Not yet. Stage 1 (lexer, parser, AST, diagnostics, module loader,
core type checker) is written in Bone and passes 150/150 parity
comparisons against Stage 0 across a documented 47-file corpus —
a finite corpus, not proof of complete equivalence, and the checker
is a documented subset. Codegen is still Rust + Cranelift. Stage 2
is Bone-written codegen + self-compile fixed-point check; Stage 3
retires Rust to a frozen seed.

**What about async, threads, networking, packages, IDE support?**
Not in v0.1.0: no async (the keywords are reserved), no threads, no
networking stdlib, no package manager/dependency system, no
language server. They are on the roadmap list, not shipped.

**How complete are `asm!`, `comptime`, and macros?**
Documented subsets: `asm!` is `asm!("nop")`-only (anything else is
a clear compile error), `comptime` covers consts + in-function
blocks, and macros are declarative expression macros only. Nothing
is faked — unsupported forms error clearly.

**How do I install it?**
Build from source: Rust toolchain + `clang`/`ld.lld` on PATH (plus
`lld-link`/`llvm-dlltool` for Windows targets), then
`cargo build --release`. Full steps in §8. There is no
package-manager release yet.

**What license?**
MIT, as declared in `Cargo.toml`. (A standalone `LICENSE` file is
not yet in the repository.)

**Is the name free to use commercially?**
An older "Bone Lisp" exists, so publishing/selling as just "Bone"
may conflict. Personal use is fine.

**How do I report a bug or security issue?**
Bugs: GitHub issues at
https://github.com/nardjay/bone-language/issues — confirmed,
reproducible reports with a minimal `.bone` repro get fixed first.
Security: prefer GitHub private vulnerability reporting if enabled;
otherwise open an issue saying only that you have a security report,
without exploit details in public (see `SECURITY.md`). Only
v0.1.0-alpha is supported; fixes land on the main branch.

**Where is the full reference?**
`LANGUAGE.md` (every implemented feature + stdlib, runnable
examples, honest limits), `FEATURES.md` (implemented vs subset vs
not-yet), `docs/SYNTAX.md` (Style B syntax law), `CHANGELOG.md`,
`selfhost/README.md`, `CONTRIBUTING.md`, `SECURITY.md`.

## 15. Changelog summary (for a "what's new" strip, optional)

- v0.1.0-alpha: relabeled from an original "v1.0" claim to match
  actual maturity. Stage 0 Rust compiler (lexer → parser → checker
  → Cranelift → native executable, freestanding runtime, no libc);
  Linux x86_64 built+run, Windows under Wine, ARM64 under QEMU,
  physical hardware unverified.
- Since then (Unreleased): Stage 1 self-host frontend in Bone
  (150/150 parity across 47 files), static PIE/ASLR Linux binaries,
  recursion depth guard, allocator returns ≥256 KiB mappings,
  per-module function+type namespacing, fuzz/robustness and
  formatter-safety harnesses with confirmed bugs fixed, architecture
  docs, `CONTRIBUTING.md`/`SECURITY.md`, precise verification matrix
  and install docs. GitHub CI workflow implemented locally only —
  not committed, never executed on GitHub.

## 16. Suggested page structure for the builder

1. Hero (§1) with badge, headline, sub, CTAs, hero code + output,
   alpha small print.
2. Four goals (§2) — Filipino name + English meaning, equal weight.
3. "Feel of Bone" / feature grid (§3) + types table (§10).
4. Tour: tutorial snippets (§12) in order, code + output side by
   side; examples table (§13) as "in the repo".
5. How it compiles (§4) + targets/verification matrix (§5) —
   publish the matrix honestly, don't bury it.
6. Self-hosting (§6) with stage diagram; alpha limits (§7) as an
   honest "what's not there yet" section.
7. Install (§8) + CLI reference (§9) + stdlib (§11).
8. FAQ (§14), footer with GitHub link, MIT note, Bone Lisp name
   note, alpha status.

Verification note: all 13 snippet units and all 10 example files
were run with `./bone` v0.1.0-alpha on 2027-01-01 for this brief;
outputs above are exact captures. The only non-standalone example
is `greeter.bone` (library module, no `main` — expected E5004 when
run directly), and `text_game.bone` is interactive (EOF behavior
captured). No example failed unexpectedly.
