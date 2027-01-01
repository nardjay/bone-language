> **Superseded — historical only.** This braces-based syntax draft was

> **Historical archive — superseded draft, kept unchanged.** Wording in
> this file (including design-goal slogans) is the original draft's, not
> current claims. Current precise wording: memory safety by default,
> with explicit unsafe escape hatches. Current platform/CI verification
> status is in the verification matrix in `../../README.md`.
> replaced by Style B indent syntax (colon + 4-space blocks, no braces)
> on 2027-01-01. The current syntax law is `../SYNTAX.md`; the Bone
> v0.1.0 alpha compiler implements Style B, not this draft. Kept for
> history — do not write new Bone code from this file.

# Bone Language — Syntax Plan v1

Status: superseded plan (2027-01-01); see the note above. A compiler
now exists (Bone v0.1.0 alpha) and implements Style B indent syntax.
Design goals: mabilis, madaya (low-level trick power), secured na nakakamatay, madali sa tao at AI.

## 0. Syntax rules (the feel of Bone)
1. **Braces `{ }` for blocks.** Indentation is style only (formatter: 4 spaces), never meaning.
2. **No required semicolons.** One statement per line; `;` allowed but formatter removes it.
   A line continues automatically after an operator, comma, or open bracket.
3. **One obvious way.** No 5 spellings for the same thing. No implicit conversions, no truthiness
   (`if 1` is an error, `if x != 0` is Bone), no silent integer/float mixing.
4. **Types after the name:** `let hp: Int = 100`, `fn heal(amount: Int) -> Int`.
   Inference fills the type when it is obvious; function signatures always write types.
5. **Names:** `snake_case` functions/variables, `PascalCase` types, `SCREAMING_CASE` constants.
   Compiler warns (not errors) on wrong case, formatter/`bone fix` can rename.
6. **Comments:** `//` line, `/* ... */` block (nestable), `///` doc comment above a declaration.
7. **Everything dangerous is visible:** `unsafe`, `asm!`, raw pointer `*T`, `extern` FFI.
   Safe code never needs them.

## 1. A full Bone program
```bone
import std.math
import std.file

struct Player {
    name: String,
    hp: Int,
    level: Int,
}

enum Event {
    Damage(amount: Int),
    Heal(amount: Int),
    LevelUp,
}

fn apply(player: Player, event: Event) -> Player {
    match event {
        Event.Damage(amount) => {
            let hp = math.max(0, player.hp - amount)
            return Player { name: player.name, hp: hp, level: player.level }
        }
        Event.Heal(amount) => {
            let hp = math.min(100, player.hp + amount)
            return Player { name: player.name, hp: hp, level: player.level }
        }
        Event.LevelUp => {
            return Player { name: player.name, hp: player.hp, level: player.level + 1 }
        }
    }
}

fn main() {
    let mut hero = Player { name: "Elon", hp: 100, level: 1 }
    hero = apply(hero, Event.Damage(35))
    hero = apply(hero, Event.Heal(10))

    if hero.hp > 50 {
        println("{hero.name} is strong: HP {hero.hp}")
    } else {
        println("{hero.name} needs rest: HP {hero.hp}")
    }
}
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
Redeclaring the same name in the same block is an error (no silent shadowing); inner blocks may shadow with a warning-free explicit `let`.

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
Casting with `as` is only for exact-size numeric types: `let b = x as U8` (checked in debug).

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
{"hp": 100, "mp": 50}                         // Map literal
(10, "ten")                                   // tuple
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
Integer division truncates toward zero; `%` keeps the sign of the left side. Division by zero is a
checked runtime error with file+line in safe code (never silent garbage), trap in release unless handled.

## 6. Functions
```bone
fn add(a: Int, b: Int) -> Int {
    return a + b
}

fn greet(name: String, title: String = "bro") {   // default argument, no -> means returns nothing
    println("Hello {title} {name}")
}

fn main(args: Vec<String>) -> Int {                // optional args + exit code
    greet("Elon")
    greet(name: "Elon", title: "boss")             // named arguments
    return 0
}
```
- Last expression without `return` also returns (only in one-expression bodies? No — `return` is
  required except the final expression of a block, which is the block's value. Formatter keeps both readable.)
- Recursion allowed. Closures capture by value (copy) unless `&mut` capture is written.
```bone
let double = |x: Int| -> Int { return x * 2 }
let add_hp = |amount| hero.hp + amount            // types inferred from use
let total = scores.map(|s| s * 2).filter(|s| s > 10).sum()
```
- Generics:
```bone
fn first<T>(list: Vec<T>) -> Option<T> {
    if list.len() == 0 { return None }
    return Some(list[0])
}
```

## 7. Control flow
```bone
if hp <= 0 {
    println("down")
} else if hp < 30 {
    println("low")
} else {
    println("ok")
}

let status = if hp > 50 { "strong" } else { "weak" }   // if is an expression

while hp < 100 {
    hp += 1
}

for i in 0..10 { println("{i}") }          // 0 to 9
for name in names { println(name) }        // over Vec/slice/Map keys/string chars
for (i, name) in names.enumerate() { println("{i}: {name}") }

loop {                                     // forever, until break
    let cmd = read_line()
    if cmd == "quit" { break }
    if cmd == "" { continue }
    run(cmd)
}
```
`break value` can return a value from `loop`/`while` used as an expression. Labels for nested loops:
`break outer` where the loop is written `outer: loop { ... }` (rare, explicit).

## 8. Structs, enums, methods, traits
```bone
struct Vec2 {
    x: Float,
    y: Float,
}

impl Vec2 {
    fn new(x: Float, y: Float) -> Vec2 {
        return Vec2 { x: x, y: y }
    }
    fn length(self) -> Float {                       // self = read-only receiver
        return sqrt(self.x * self.x + self.y * self.y)
    }
    fn scale(mut self, factor: Float) {              // mut self = can change fields
        self.x *= factor
        self.y *= factor
    }
}

enum Shape {
    Circle(radius: Float),
    Rect(w: Float, h: Float),
    Point,
}

trait Drawable {
    fn draw(self)
    fn name(self) -> String { return "shape" }       // default method
}

impl Drawable for Vec2 {
    fn draw(self) { println("point ({self.x}, {self.y})") }
}
```
No classes, no inheritance. Composition + traits only (easy for AI, no fragile hierarchies).
Struct update syntax: `let hero2 = Player { hp: 50, ..hero }` (copy rest from hero).

## 9. Match and patterns
```bone
match event {
    Event.Damage(amount) if amount > 50 => println("big hit {amount}"),   // guard
    Event.Damage(amount) => println("hit {amount}"),
    Event.Heal(_) => println("healed"),
    Event.LevelUp => println("level up"),
}   // compiler errors if a case is missing — exhaustive, secured

match score {
    0 => "zero",
    1..=9 => "small",
    10 | 20 | 30 => "round",
    _ => "other",
}

if let Some(name) = user.name { println(name) }      // pattern if
while let Some(item) = queue.pop() { process(item) }
let Some(first) = list.first() else { return }       // let-else: handle missing or exit
```

## 10. Errors: Result + `?` (no exceptions)
```bone
fn load_hp(path: String) -> Result<Int, String> {
    let text = file.read(path)?          // ? = if Err, return it now; if Ok, unwrap
    let hp = parse_int(text.trim())?
    return Ok(hp)
}

match load_hp("save.txt") {
    Ok(hp) => println("HP {hp}"),
    Err(msg) => println("cannot load: {msg}"),
}
```
`panic("message")` exists for impossible states; it prints file+line and exits non-zero. No try/catch.

## 11. Modules and visibility
```bone
import std.math
import std.file as fs          // alias
import game.player             // your file: game/player.bone
import game.player.Player      // import one name

pub fn heal() { }              // pub = visible outside this file; default is private
pub struct Player { pub name: String, hp: Int }
```
One file = one module. `main.bone` is the entry. Circular imports are a clear compile error.

## 12. Madaya syntax (low-level trick power, always visible)
```bone
unsafe {
    let p: *mut Int = ptr_mut_of(hero.hp)
    *p = 9999                          // raw pointer write
    let bytes = p as *Byte
    println("{bytes[0]}")              // pointer indexing
}

#[repr(C)]                             // exact C memory layout
struct Header {
    magic: U32,
    version: U16,
    flags: U16,
}

#[packed]                              // no padding bytes
struct Packet { kind: Byte, value: U32 }

extern "C" {                           // FFI: call C libraries
    fn puts(text: *Byte) -> Int
}

comptime {                             // runs at compile time, result baked into machine code
    const TABLE = build_table()
}

asm!("nop")                            // inline assembly (target-checked)
let bits = (flags << 4) | 0b1010       // bit tricks, normal safe syntax
let size = size_of<Header>()           // layout queries
let align = align_of<Header>()
```
Rules: raw pointers, deref, `asm!`, and FFI calls only inside `unsafe { }` or `unsafe fn`.
The compiler lists every unsafe block in `bone audit` output. Safe code cannot be infected by unsafe code
without crossing a visible boundary.

## 13. Macros and attributes
```bone
println("HP {hp}")                     // built-in macros end with !
assert(hp > 0, "hp must be positive")  // normal function, not macro — preferred
#[test]
fn test_damage() {
    assert_eq(damage(100, 35), 65)
}
#[inline] fn fast_add(a: Int, b: Int) -> Int { return a + b }
#[deprecated("use heal2")] fn heal() { }
```
User macros (as planned in this superseded draft): declarative only, hygienic (no accidental variable capture), defined with `macro name(...)`.
No text-paste preprocessor. If a function can do it, a macro is the wrong tool (formatter/docs say so).

## 14. Keywords (reserved, cannot be names)
```text
fn let mut const struct enum trait impl match if else while for loop in
return break continue import pub as unsafe extern comptime macro
true false self Self type where async await   // async/await reserved for later
```
Built-in names (not keywords, can be shadowed only with warning): `println print panic assert assert_eq
Some None Ok Err Vec Map Option Result String Int Float Bool Char Byte`

## 15. Grammar sketch (EBNF, abbreviated)
```ebnf
program     = { import | declaration } ;
import      = "import" path [ "as" ident ] ;
declaration = [ "pub" ] ( fn_decl | struct_decl | enum_decl | trait_decl
                        | impl_decl | const_decl | extern_block | macro_decl ) ;
fn_decl     = "fn" ident [ generics ] "(" [ params ] ")" [ "->" type ] block ;
struct_decl = "struct" ident [ generics ] "{" { field "," } "}" ;
enum_decl   = "enum" ident [ generics ] "{" { variant "," } "}" ;
block       = "{" { statement } [ expression ] "}" ;
statement   = let_stmt | assign_stmt | if_stmt | while_stmt | for_stmt
            | loop_stmt | match_stmt | return_stmt | break_stmt
            | continue_stmt | unsafe_block | expression ;
expression  = logic_or [ "?" ] ;
logic_or    = logic_and { "||" logic_and } ;
logic_and   = comparison { "&&" comparison } ;
comparison  = bit_or [ comp_op bit_or ] ;
bit_or      = bit_xor { "|" bit_xor } ;
bit_xor     = bit_and { "^" bit_and } ;
bit_and     = shift { "&" shift } ;
shift       = additive { ("<<" | ">>") additive } ;
additive    = multiplicative { ("+" | "-") multiplicative } ;
multiplicative = unary { ("*" | "/" | "%") unary } ;
unary       = ("!" | "-" | "~" | "*" | "&" [ "mut" ]) unary | postfix ;
postfix     = primary { call | index | "." ident | "?" } ;
primary     = literal | ident | "(" expression ")" | if_expr | match_expr
            | closure | vec_literal | map_literal | struct_literal ;
type        = ident [ "<" type { "," type } ">" ] | "[" type [ ";" int ] "]"
            | "(" type { "," type } ")" | "&" [ "mut" ] type | "*" [ "mut" ] type
            | "fn" "(" [ type { "," type } ] ")" [ "->" type ] ;
```

## 16. Formatter law (`bone fmt`, one official style)
4-space indent, braces on the same line, one statement per line, trailing commas in multi-line
lists/structs, max 100 columns then wrap at operators/commas, sorted imports, no semicolons.
`bone fmt --check` for CI/AI. Code that is already formatted never changes (idempotent, tested).
