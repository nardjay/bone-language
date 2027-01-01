# Bone self-hosting — Stage 1 (frontend in Bone)

The Bone compiler frontend, written in Bone itself. This is Stage 1 of
self-hosting: lexer, parser, AST, diagnostics, module loader, and a
core type checker — all in `selfhost/*.bone`, compiled to a native
binary by the Stage 0 Rust compiler. **Codegen is still Rust +
Cranelift**; this frontend cannot yet compile programs to executables,
and Bone does not yet compile itself (that is Stage 2).

## Build and run

```bash
./bone build selfhost/main.bone -o selfhost/bone-frontend

./selfhost/bone-frontend tokens examples/player.bone   # lexer tokens
./selfhost/bone-frontend ast    examples/player.bone   # AST S-expression
./selfhost/bone-frontend check  examples/player.bone   # type-check
./selfhost/bone-frontend check --json examples/player.bone
```

Output formats match Stage 0 exactly: `bone dump-tokens`,
`bone dump-ast`, and `bone check --json` (the dump commands exist for
this parity harness; they are not a stable public API).

## Layout

| File | Lines | What |
|---|---:|---|
| `lexer.bone` | 644 | INDENT/DEDENT lexer, mirrors `src/lexer.rs` |
| `parser.bone` | 1954 | Recursive-descent parser, mirrors `src/parser.rs` |
| `ast.bone` | 172 | Arena AST (`Vec<Node>` + Int indices), token types, dump |
| `diag.bone` | 55 | Diagnostics + JSON, mirrors `src/diag.rs` |
| `loader.bone` | 142 | Module loader, mirrors `src/loader.rs` |
| `checker.bone` | 3601 | Core type checker (subset, see below) |
| `main.bone` | 67 | CLI: `tokens` / `ast` / `check [--json]` |
| `parity.py` | — | Stage 0 vs Stage 1 diff harness |
| `corpus/` | 30 files | Valid + invalid programs for parity |

Design notes: the AST is an arena because Bone has no borrow checker
and closures capture by value; node kinds and kid layouts are
documented in `ast.bone` and are the parity contract with the Rust
`dump-ast`. Types in the checker are canonical strings
(`Vec<T>`, `module::Name<args>`, …) with an Unknown-permissive rule:
only known-vs-known mismatches error, so the checker does not produce
false positives on programs it only partially understands.

## Parity

```bash
python3 selfhost/parity.py
# parity: 168/168 comparisons passed across 56 files
```

Scope, precisely: the Stage 1 frontend passes 168/168 comparisons
against Stage 0 across this documented test corpus (56 files). A
finite comparison corpus does not establish complete compiler
equivalence. The checker remains a documented subset (see "Checker
coverage" below, including its exclusions) and is not yet a
replacement for the complete Stage 0 compiler.

For each file in `examples/`, `selfhost/` (dogfood: the frontend
checks its own source), and `selfhost/corpus/`, the harness diffs
tokens and AST exactly (stdout + exit code; on error, position and
code), and compares `check --json` ok/error plus first diagnostic
line and code. The frontend binary also cross-compiles and runs
locally: the Windows `.exe` under Wine and the Linux ARM64 binary
under QEMU both check `examples/player.bone` successfully. That is
local Wine/QEMU execution only — not physical Windows/ARM64 hardware
verification, and GitHub CI has not run (workflow implemented locally
only, not committed to GitHub, never executed there). See the
verification matrix in `../README.md`.

## Checker coverage — honest subset

Covered: `async fn` / `await` / `Future<T>` / `std.async` signatures
(await only inside an `async fn`; `fn main`/`#[test]`/trait/`extern`
cannot be async), decl collection per module with function/type namespacing,
duplicates, scopes/shadowing, let/assign mutability, unknown names,
call resolution incl. qualified/private/ambiguous, builtin + `std.*`
signatures, struct literals (fields, missing, private, `..base`),
enum variants, arity/named/defaults, binary/unary rules, Bool
conditions, return types, field/method tables (String/Vec/Map/Option/
Result/Json/Int/Float/Char/Bool), indexing, match exhaustiveness,
pattern bindings, for-loop element types, closure inference from
expected type, casts, `?`, generic substitution at call sites.

Not covered (permissive — accepts some programs Stage 0 rejects):
full inference/unification, trait method resolution on a generic `T`
(Stage 0 rejects that too today), trait-bound impl checks at call
sites, comptime const-evaluation, unsafe/pointer discipline, macro
expansion (existence + arity only), deprecated/unreachable warnings,
trait impl signature matching, duplicate struct field names.

Lexer deviation: char classification is ASCII + `code >= 128` as
alphabetic, so a non-ASCII symbol lexes as an identifier here where
Stage 0 reports E1007. Parser recursion costs ~15 frames per nesting
level, so extremely deep nesting (~600+ parens) can hit the runtime
depth guard where Stage 0 still parses.

## Stage 0 bugs found while writing this

- `Vec<Vec<Int>>` did not parse (closing `>>` lexed as shift) — parser
  now splits `>>` in generic context, with regression test.
- `Vec<Char>.join("-")` typechecked but crashed at runtime — `join`
  is now `Vec<String>`-only at compile time, with regression test.
- `bone fmt` rewrote the char literal `','` to `', '`, breaking the
  file — formatter now copies char literals verbatim, with test.

## Next steps

1. Codegen in Bone (the hard part): either a Bone-written native
   backend or FFI to Cranelift, replacing `src/codegen*.rs`.
2. Checker parity hardening: close the uncovered list above, widen
   the corpus (fuzz/generated programs).
3. Stage 2: the Bone-written compiler compiles itself; fixed-point
   check (Stage 1 binary built by Stage 0 vs by itself must agree).
4. Stage 3: retire the Rust compiler to a frozen bootstrap seed.
