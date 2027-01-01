# The Bone Language — v0.1.0 (alpha)

Every example in this file is runnable with `bone run file.bone` unless noted.
Honest limits are at the end; see also `FEATURES.md`.

## 1. Hello, variables, types

```bone
fn main():
    println("Hello from Bone!")
    let name = "Elon"          // immutable, type inferred
    let mut hp: Int = 100      // mutable, type after name
    hp = hp - 35
    println("{name} HP {hp}")  // string interpolation
```

- Blocks are colon + 4-space indent. Tabs are an error. No semicolons.
- `let` is immutable; assigning to it is a compile error with a hint.
- Types: `Int` (i64), `Float` (f64), `Bool`, `String`, `Char`, `Byte`,
  exact ints `I8 I16 I32 I64 U8 U16 U32 U64`, `Vec<T>`, `Map<K, V>`,
  `Option<T>`, `Result<T, E>`, tuples `(Int, String)`, fixed arrays `[Int; 3]`,
  function types `fn(Int) -> Int`, raw pointers `*T` / `*mut T`.
- No null. Absence is `Option<T>`: `Some(v)` or `None`.
- No silent conversion: `let x: Int = "hi"` is an error. Use `to_int`,
  `to_float`, `to_string`, or checked cast `44 as U8` (out-of-range panics).
- Constants: `const MAX_HP: Int = 100`, evaluated at compile time.
- Comments start with `//`. Raw strings: `r"C:\path"`. Escapes: `\n \t \" \\ \{ \}`.

## 2. Functions and closures

```bone
fn greet(name: String, punct: String = "!") -> String:
    return "Hello {name}{punct}"

fn identity<T>(x: T) -> T:
    return x

fn main():
    println(greet("Elon"))                 // default arg
    println(greet("Elon", punct="?"))      // named arg
    println(identity(42))
    let base = 100
    let add_base = |x| x + base            // closure, captures by value
    println(add_base(5))
    println([1, 2, 3].map(|n| n * 10))
```

`main` may be `fn main()`, `fn main(args: Vec<String>)` (args exclude the
program name), and may return `Int` as the exit code.

## 3. Control flow

```bone
fn main():
    let mut total = 0
    for i in 1..=100:          // inclusive range; 0..10 excludes 10
        total += i
    if total > 5000:
        println("big")
    elif total > 100:
        println("mid")
    else:
        println("small")
    let label = "big" if total > 50 else "small"   // ternary
    let mut stack = [1, 2, 3]
    while let Some(v) = stack.pop():
        println(v)
    for i in 0..10 outer:      // labeled loop
        for j in 0..10:
            if i * j == 12:
                break outer
```

Also: `while cond:`, `loop:` / `loop label:`, `continue`, one-line blocks
(`if hp <= 0: return`), `and`/`or`/`not` (or `&&`/`||`/`!`).
Comparisons cannot chain: `1 < 2 < 3` is an error.

## 4. Structs, enums, traits, match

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
    match event:                       // exhaustive: missing arm = error
        Event.Damage(amount):
            return hp - amount
        Event.Heal(amount):
            return hp + amount
        Event.LevelUp:
            return hp

trait Named:
    fn name(self) -> String
    fn shout(self) -> String:          // default method
        return self.name().upper() + "!"

fn main():
    let mut hero = Player(name="Elon", hp=65)
    hero.heal(10)
    let hurt = Player(..hero, hp=50)   // struct update
    println("{hero.name} {hero.hp} {hurt.hp}")
    println(apply(100, Event.Damage(35)))
```

Match also works as an expression, with guards (`n if n > 10:`), range
patterns (`50..100:`), or-patterns, and `_` wildcard. No classes, no
inheritance. Trait dispatch is static.

## 5. Option, Result, errors

```bone
fn maybe_div(a: Int, b: Int) -> Result<Int, String>:
    if b == 0:
        return Err("div by zero")
    return Ok(a / b)

fn compute() -> Result<Int, String>:
    let x = maybe_div(10, 2)?      // ? propagates Err
    return Ok(x + 1)

fn main():
    println(compute().unwrap())
    println(maybe_div(1, 0).unwrap_or(9))
    let o: Option<Int> = Some(5)
    if let Some(v) = o:
        println(v)
    let Some(w) = o else:          // let-else, else must diverge
        panic("missing")
    println(w)
```

No exceptions. Runtime safety failures (overflow, bounds, div-by-zero,
bad cast) panic with `panic: <msg> at <file>:<line>` and exit code 101.

## 6. Collections and strings

```bone
fn main():
    let mut scores = [42, 7, 99, 13]
    scores.push(56)
    scores.sort()
    println(scores)                          // [7, 13, 42, 56, 99]
    println(scores.filter(|s| s > 40))
    println(scores.fold(0, |acc, s| acc + s))
    println(scores[1..3])                    // slice
    let mut map: Map<String, Int> = {"elon": 100}
    map.set("bone", 90)
    println(map.get("elon").unwrap())
    println(map.get_or("missing", 7))
    let s = "  Bone Language  "
    println(s.trim().lower())
    println("a,b,c".split(","))
    println(["x", "y"].join("-"))
    println("héllo".char_count())            // 5 codepoints
    for ch in "bone":
        println(ch)
```

String `len()` is bytes; `char_count()`, `s[i]`, and iteration are
codepoints. Vec methods include push/pop/first/last/get/set/insert/remove/
contains/index_of/reverse/sort/slice/concat/clear/map/filter/find/any/all/
fold/enumerate/join/sum/min/max/is_empty. Map methods: get/get_or/set/
insert/has/remove/keys/values/clear/len/is_empty.

## 7. Modules

```bone
// greeter.bone
pub fn greet(name: String) -> String:
    return "Hello, {name}!"
```

```bone
// main.bone
import greeter

fn main():
    println(greeter.greet("Elon"))
```

`import game.player` loads `game/player.bone`. Non-`pub` items are private
to their module (enforced). Circular imports are an error. Duplicate function **and type** names in
different modules are fine (per-module namespacing): use `module.Type`
(e.g. `let p: a.Point = a.Point(x=1)`) to pick one; unqualified names
resolve to your own module first, then main, then a unique imported
`pub` item — ambiguity and private access are clear errors. Duplicate
const/macro names are still an error (cross-module const/macro
namespacing is deferred; see `docs/module-namespacing-plan.md`).

## 8. Madaya: unsafe, pointers, FFI, comptime, macros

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
    println(size_of<Header>())       // 8
    let mut hp = 100
    unsafe:                          // danger is always visible
        let p: *mut Int = ptr_mut_of(hp)
        *p = 9999
        asm!("nop")                  // only nop in this alpha
        println(strlen("hello bone".as_ptr()))
    println(hp)                      // 9999
    println(double_it!(21))
    let answer = comptime:
        6 * 7
    println(answer)
```

`bone audit file.bone` lists every unsafe/asm/extern/pointer site.
`#[packed]` removes struct padding. Pointer arithmetic works inside
`unsafe:`; cast to `Int` for pointer difference in this alpha.

## 9. Standard library

Import only what you use: `import std.math`, then call `math.max(3, 9)`.

- **Global** (no import): `println print eprintln panic assert assert_eq
  read_line input len range exit to_int to_float to_string parse_int
  parse_float abs min max clamp sqrt sin cos tan exp log floor ceil round pow`
- **std.math**: `abs min max clamp sqrt sin cos tan exp log floor ceil round
  pow pi e`
- **std.string**: `split join trim upper lower contains starts_with
  ends_with replace repeat len index_of parse_int parse_float`
- **std.list**: `map filter fold find any all sort reverse sum min max range`
- **std.map**: `new get set insert has remove keys values len`
- **std.file**: `read write append exists delete` — read/write/append/delete
  return `Result<_, String>`
- **std.json**: `parse stringify null bool int float string array object`;
  Json methods: `get at len kind as_int as_float as_bool as_string
  is_null/is_bool/is_int/is_float/is_string/is_array/is_object stringify`
- **std.time**: `now_ms sleep_ms format now_string`
- **std.random**: `seed next range float choice shuffle` (seeded =
  deterministic)
- **std.test**: `assert assert_eq`
- **std.sys**: `exit getenv platform arch` — `platform()` is
  `"linux"`/`"windows"`, `arch()` is `"x86_64"`/`"arm64"` per build target

```bone
import std.file
import std.json

fn main():
    file.write("demo.txt", "native bone\n").unwrap()
    print(file.read("demo.txt").unwrap())
    let doc = json.parse("\{\"hp\": 75\}").unwrap()
    println(doc.get("hp").unwrap().as_int().unwrap())
```

## 10. Tests in Bone

```bone
fn add(a: Int, b: Int) -> Int:
    return a + b

#[test]
fn test_add():
    assert_eq(add(2, 3), 5)
```

Run with `bone test file.bone`.

## 11. Honest limits (v0.1.0 alpha)

- `asm!` supports only `asm!("nop")`; other asm is a compile error.
- `comptime` is a subset: consts + in-function blocks (lets + final value),
  const evaluator covers literals/consts/arithmetic/Vec consts/pure calls.
  Top-level `comptime:` blocks are rejected with guidance.
- Macros are declarative expression macros only.
- No dynamic trait objects, async, threads, networking, package manager,
  language server, or borrow checker/lifetimes in this alpha.
- Closures capture by value. Map iteration order is hash order.
- Memory: bump + free-list arena for small allocations (chunks kept until
  exit), dedicated OS mappings returned on free for allocations ≥256 KiB,
  no GC. Recursion is depth-guarded (limit 10000, clean panic exit 101).
- Linux binaries are static PIEs with ASLR (NX/RELRO/BIND_NOW/stripped,
  self-relocating, no dynamic linker/libc); Windows
  binaries use NXCompat + ASLR flags. ARM64 target is Linux ARM64.
- Platform verification: Linux x86_64 executables are built and run
  natively in tests. Windows x86_64 has been executed locally under Wine only and
  Linux ARM64 locally under QEMU only; neither is verified on physical
  hardware, and GitHub CI is implemented locally only — not committed
  to GitHub and never executed there. See the verification matrix in
  `README.md` ("Platform support and verification").
- Self-hosting: Stage 0 compiler is Rust; Stage 1 frontend (lexer,
  parser, checker) is written in Bone under `selfhost/` and passes
  141/141 comparisons against Stage 0 across the documented test
  corpus (47 files) — a finite corpus, not proof of complete compiler
  equivalence; the checker is a documented subset, not yet a
  replacement for the complete Stage 0 compiler (see
  `selfhost/README.md`). Codegen is still Rust + Cranelift. Stage 2
  self-compiles with fixed-point check, Stage 3 retires Rust to a
  frozen seed.
