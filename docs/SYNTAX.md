# Bone Language — Syntax Plan v2 (Indent Style)

Status: Style B chosen by user 2027-01-01 — indent, walang braces. This is
the syntax the Bone v0.3.0-alpha compiler implements (see `../LANGUAGE.md`
for what works today). The superseded braces draft is archived at
`archive/SYNTAX-braces-v1.md`.
Design goals: mabilis (fast), madaya (low-level trick power), secured na nakakamatay (literally "secured to a deadly degree"; precisely: memory safety by default, with explicit unsafe escape hatches), madali sa tao at AI (easy for humans and AI).

## 0. Syntax rules (the feel of Bone)
1. **Indent = block.** A line ending in `:` opens a block; the next lines indented 4 spaces are inside it.
   Dedent closes it. **No braces for blocks, ever.** Tabs are a compile error (formatter fixes to 4 spaces).
2. **No semicolons.** One statement per line. A line continues after an operator, comma, or open bracket.
3. **Braces only for data:** map literals `{"hp": 100}` and string interpolation `"{hp}"`. Nothing else.
4. **One obvious way.** No implicit conversions, no truthiness (`if 1` is an error), no silent Int/Float mixing.
5. **Types after the name:** `let hp: Int = 100`, `fn heal(amount: Int) -> Int`.
   Inference fills obvious types; function signatures always write types.
6. **Names:** `snake_case` functions/variables, `PascalCase` types, `SCREAMING_CASE` constants.
7. **Comments:** `//` line, `/* ... */` block (nestable), `///` doc comment above a declaration.
8. **Everything dangerous is visible:** `unsafe:`, `asm!`, raw pointer `*T`, `extern` FFI.
9. **Short one-line blocks allowed** for simple cases: `if hp <= 0: return`
   Formatter expands them if they get long. `elif` instead of `else if`.

## 1. A full Bone program
```bone
import std.math
import std.file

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

    if hero.hp > 50:
        println("{hero.name} is strong: HP {hero.hp}")
    else:
        println("{hero.name} needs rest: HP {hero.hp}")
```
Output: `Elon is strong: HP 75`

## 2. Variables and constants
```bone
let name = "Elon"              // immutable, type inferred: String
let hp: Int = 100              // immutable, type written
let mut score = 0              // mutable
score = score + 10
score += 5                     // += -= *= /= %=
const MAX_HP: Int = 100        // compile-time constant
let (x, y) = (10, 20)          // tuple destructuring
let _ = compute()              // ignore a value on purpose
```
Redeclaring the same name in the same block is an error (no silent shadowing).

## 3. Types
```bone
Int        // 64-bit signed        Float     // 64-bit
Bool       // true / false         String    // UTF-8, owned
Char       // one Unicode scalar   Byte      // 0..255
I8 I16 I32 I64   U8 U16 U32 U64   F32 F64   // exact sizes for madaya/layout work
Vec<Int>               // growable list
Map<String, Int>       // hash map
Option<Int>            // Some(5) or None — replaces null
Result<Int, String>    // Ok(5) or Err("bad") — replaces exceptions
[Int; 4]               // fixed array, length in type
[Int]                  // slice (view into a Vec/array)
(Int, String)          // tuple
fn(Int) -> Int         // function type
&T  &mut T             // safe references (checked, cannot dangle)
*T  *mut T             // raw pointers — madaya, unsafe only
```
Conversion is explicit: `to_float(5)`, `to_int(3.9)`, `to_string(42)`, `parse_int("42") -> Result`.
`as` casts only exact-size numeric types: `let b = x as U8` (checked in debug).

## 4. Literals
```bone
42   1_000_000   0xFF   0b1010   0o17        // Int, underscores + bases
3.14   1.0e9   0.5                            // Float (must have . or e)
true   false
'A'   '\n'   '\u{1F9B4}'                     // Char
"hello {name}, HP {hp + 1}"                   // String interpolation, any expression
"line\n\t\"quoted\""                          // escapes
r"raw \n not an escape"                       // raw string
[1, 2, 3]                                     // Vec literal (or array if type says so)
{"hp": 100, "mp": 50}                         // Map literal — braces for data only
(10, "ten")                                   // tuple
Player(name="Elon", hp=100)                   // struct literal — parentheses, named fields
```

## 5. Operators (high to low precedence)
```text
()  []  .  ?            call, index, field/method, error-propagate
!  -  ~  *  &           not, negate, bit-not, deref (unsafe), reference
*  /  %                 multiply, divide, remainder
+  -                    add, subtract (String + String concatenates)
<<  >>                  bit shift
&  ^  |                 bit and/xor/or
==  !=  <  <=  >  >=    comparison (no chaining: a < b < c is an error)
&&                      logical and (short-circuit)
||                      logical or (short-circuit)
..  ..=                 range (0..10 excludes 10, 0..=10 includes)
=  +=  -=  *=  /=  %=   assignment (statement, not expression)
```
Division by zero is a checked runtime error with file+line in safe code, never silent garbage.

## 6. Functions
```bone
fn add(a: Int, b: Int) -> Int:
    return a + b

fn greet(name: String, title: String = "bro"):
    println("Hello {title} {name}")

fn main(args: Vec<String>) -> Int:
    greet("Elon")
    greet(name="Elon", title="boss")
    return 0
```
- No `->` means returns nothing. `return` required for values (no hidden last-expression return —
  explicit is easier for humans and AI to audit).
- Recursion allowed. Closures are one expression; use a named `fn` for multi-line logic:
```bone
let double = |x: Int| x * 2
let total = scores.map(|s| s * 2).filter(|s| s > 10).sum()
```
- Generics:
```bone
fn first<T>(list: Vec<T>) -> Option<T>:
    if list.len() == 0: return None
    return Some(list[0])
```

### 6.1 Async functions and `await` (v0.3.0-alpha)

```bone
import std.async

async fn square(n: Int) -> Int:
    await async.sleep_ms(50)
    return n * n

fn main():
    let a = square(3)              // Future<Int>; task starts immediately
    println(async.block_on(a))     // 9
```

- `async fn name(...) -> T:` declares an async function. Calling it
  starts the task right away and returns `Future<T>` (no `-> T` means
  `Future<Unit>`).
- `await expr` is a prefix expression, only inside an `async fn`, and
  `expr` must be a `Future<T>`; the `await` expression has type `T`.
  Awaiting outside an `async fn` is a compile error (use
  `async.block_on(future)` in synchronous code).
- `fn main`, `#[test]`, trait, and `extern` functions cannot be
  `async`.
- `Future<T>` is a builtin generic type, like `Vec<T>` / `Channel<T>`.
- Model (honest): thread-per-task, max 511 live tasks, no
  cancellation, a task panic exits the process, blocking IO blocks
  that task's thread. API: `std.async`
  spawn/sleep_ms/block_on/try_await/timeout/join_all/select — see
  `../LANGUAGE.md` §9.

## 7. Control flow
```bone
if hp <= 0:
    println("down")
elif hp < 30:
    println("low")
else:
    println("ok")

let status = "strong" if hp > 50 else "weak"

while hp < 100:
    hp += 1

for i in 0..10:
    println("{i}")

for name in names:
    println(name)

for (i, name) in names.enumerate():
    println("{i}: {name}")

loop:
    let cmd = read_line()
    if cmd == "quit": break
    if cmd == "": continue
    run(cmd)

loop outer:
    for row in grid:
        if row.has(0): break outer
```

## 8. Structs, enums, methods, traits
```bone
struct Vec2:
    x: Float
    y: Float

impl Vec2:
    fn new(x: Float, y: Float) -> Vec2:
        return Vec2(x=x, y=y)

    fn length(self) -> Float:
        return sqrt(self.x * self.x + self.y * self.y)

    fn scale(mut self, factor: Float):
        self.x *= factor
        self.y *= factor

enum Shape:
    Circle(radius: Float)
    Rect(w: Float, h: Float)
    Point

trait Drawable:
    fn draw(self)
    fn name(self) -> String:
        return "shape"

impl Drawable for Vec2:
    fn draw(self):
        println("point ({self.x}, {self.y})")
```
No classes, no inheritance. Composition + traits only.
Struct update: `let hero2 = Player(hp=50, ..hero)` (copy the rest from hero).

## 9. Match and patterns
```bone
match event:
    Event.Damage(amount) if amount > 50:
        println("big hit {amount}")
    Event.Damage(amount):
        println("hit {amount}")
    Event.Heal(_):
        println("healed")
    Event.LevelUp:
        println("level up")
// compiler errors if a case is missing — exhaustive match

let label = match score:
    0: "zero"
    1..=9: "small"
    10 | 20 | 30: "round"
    _: "other"

if let Some(name) = user.name:
    println(name)

while let Some(item) = queue.pop():
    process(item)

let Some(first) = list.first() else:
    return
```

## 10. Errors: Result + `?` (no exceptions)
```bone
fn load_hp(path: String) -> Result<Int, String>:
    let text = file.read(path)?
    let hp = parse_int(text.trim())?
    return Ok(hp)

match load_hp("save.txt"):
    Ok(hp):
        println("HP {hp}")
    Err(msg):
        println("cannot load: {msg}")
```
`panic("message")` for impossible states: prints file+line, exits non-zero. No try/catch.

## 11. Modules and visibility
```bone
import std.math
import std.file as fs
import game.player
import game.player.Player

pub fn heal():
    println("healed")

pub struct Player:
    pub name: String
    hp: Int
```
One file = one module. `main.bone` is the entry. Circular imports are a clear compile error.

## 12. Madaya syntax (low-level trick power, always visible)
```bone
unsafe:
    let p: *mut Int = ptr_mut_of(hero.hp)
    *p = 9999
    let bytes = p as *Byte
    println("{bytes[0]}")

#[repr(C)]
struct Header:
    magic: U32
    version: U16
    flags: U16

#[packed]
struct Packet:
    kind: Byte
    value: U32

extern "C":
    fn puts(text: *Byte) -> Int

comptime:
    const TABLE = build_table()

asm!("nop")
let bits = (flags << 4) | 0b1010
let size = size_of<Header>()
let align = align_of<Header>()
```
Raw pointers, deref, `asm!`, FFI calls only inside `unsafe:` or `unsafe fn`.
`bone audit` lists every unsafe block. Safe code is never infected without a visible boundary.

## 13. Macros and attributes
```bone
println("HP {hp}")
assert(hp > 0, "hp must be positive")

#[test]
fn test_damage():
    assert_eq(damage(100, 35), 65)

#[inline]
fn fast_add(a: Int, b: Int) -> Int:
    return a + b

#[deprecated("use heal2")]
fn heal():
    println("old heal")
```
User macros in the current alpha: declarative only, hygienic, `macro name(...)`. No preprocessor text-paste.

## 14. Keywords (reserved, cannot be names)
```text
fn let mut const struct enum trait impl match if elif else while for loop in
return break continue import pub as unsafe extern comptime macro
true false self Self type where async await   // async/await: see §6.1
```
Built-in names: `println print panic assert assert_eq Some None Ok Err
Vec Map Option Result String Int Float Bool Char Byte`

## 15. Grammar sketch (EBNF, abbreviated)
```ebnf
program     = { import | declaration } ;
import      = "import" path [ "as" ident ] NEWLINE ;
declaration = [ "pub" ] ( fn_decl | struct_decl | enum_decl | trait_decl
                        | impl_decl | const_decl | extern_block | macro_decl ) ;
fn_decl     = [ "async" ] "fn" ident [ generics ] "(" [ params ] ")"
              [ "->" type ] block ;   // async fn call -> Future<T>, starts now
struct_decl = "struct" ident [ generics ] block_of_fields ;
enum_decl   = "enum" ident [ generics ] block_of_variants ;
block       = ":" NEWLINE INDENT { statement } DEDENT
            | ":" statement NEWLINE ;              // one-line block
statement   = let_stmt | assign_stmt | if_stmt | while_stmt | for_stmt
            | loop_stmt | match_stmt | return_stmt | break_stmt
            | continue_stmt | unsafe_block | expression NEWLINE ;
expression  = ternary ;
ternary     = logic_or [ "if" logic_or "else" ternary ] ;
logic_or    = logic_and { "||" logic_and } ;
logic_and   = comparison { "&&" comparison } ;
comparison  = bit_or [ comp_op bit_or ] ;
bit_or      = bit_xor { "|" bit_xor } ;
bit_xor     = bit_and { "^" bit_and } ;
bit_and     = shift { "&" shift } ;
shift       = additive { ("<<" | ">>") additive } ;
additive    = multiplicative { ("+" | "-") multiplicative } ;
multiplicative = unary { ("*" | "/" | "%") unary } ;
unary       = ("!" | "-" | "~" | "*" | "&" [ "mut" ]) unary
            | "await" unary | postfix ;
              // await: prefix, only inside async fn, operand Future<T>
postfix     = primary { call | index | "." ident | "?" } ;
primary     = literal | ident | "(" expression ")" | match_expr
            | closure | vec_literal | map_literal | struct_literal ;
type        = ident [ "<" type { "," type } ">" ] | "[" type [ ";" int ] "]"
            | "(" type { "," type } ")" | "&" [ "mut" ] type | "*" [ "mut" ] type
            | "fn" "(" [ type { "," type } ] ")" [ "->" type ] ;
```
Lexer emits INDENT/DEDENT tokens (like Python); inconsistent indent is an error naming the exact line
and the expected indent, with a `--json` form for AI fixes.

## 16. Formatter law (`bone fmt`, one official style)
4-space indent, no tabs, no semicolons, one statement per line, trailing commas in multi-line
lists, max 100 columns then wrap at operators/commas, sorted imports, blank line between declarations.
`bone fmt --check` for use in CI/AI tooling. Already-formatted code never changes (idempotent, tested).
