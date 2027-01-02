# Bone self-hosting — Stage 2 (compiler in Bone)

The Bone compiler, written in Bone itself: lexer, parser, AST,
diagnostics, module loader, core type checker, **codegen**, x86_64
encoder + ELF writer, and runtime — all in `selfhost/*.bone`.

Stage 2 is done and verified: the Bone-written compiler compiles
itself to a **byte-identical fixed point** (see below). The
Bone-written path shells out to nothing — no Rust `bone`, no
Cranelift, no clang, no linker. Stage 0 (Rust + Cranelift) remains
the reference compiler and bootstrap seed; retiring it is Stage 3.

## Build and run

```bash
./bone build selfhost/main.bone -o selfhost/bone-frontend

./selfhost/bone-frontend tokens examples/player.bone   # lexer tokens
./selfhost/bone-frontend ast    examples/player.bone   # AST S-expression
./selfhost/bone-frontend check  examples/player.bone   # type-check
./selfhost/bone-frontend check --json examples/player.bone
./selfhost/bone-frontend build  examples/player.bone -o /tmp/player
chmod +x /tmp/player && /tmp/player                    # native ELF
./selfhost/bone-frontend test   examples/player.bone -o /tmp/player-test
```

`build`/`test` write a static Linux x86_64 ELF directly. The output
needs `chmod +x` before running (Bone `std.file` has no permission
API yet). There is no `run` mode in the Bone CLI yet (no process-exec
API in the stdlib).

## Fixed point (Stage 2 proof)

```bash
./bone build selfhost/main.bone -o /tmp/bone2            # Stage 0 seed
/tmp/bone2 build selfhost/main.bone -o /tmp/bone-frontend2
chmod +x /tmp/bone-frontend2
/tmp/bone-frontend2 build selfhost/main.bone -o /tmp/bone-stage3
cmp /tmp/bone-frontend2 /tmp/bone-stage3                 # identical
```

Verified 2027-01-02: `bone-frontend2` and `bone-stage3` are
byte-identical, 1,053,285 bytes, SHA-256
`f880a2de2f9d756b22ae80d1cdc833d57bf066868176e78d505b144136b0959c`.
`tests/stage2.rs` repeats this chain in `cargo test --release`.


Output formats match Stage 0 exactly: `bone dump-tokens`,
`bone dump-ast`, and `bone check --json` (the dump commands exist for
this parity harness; they are not a stable public API).

## Layout

| File | Lines | What |
|---|---:|---|
| `lexer.bone` | 651 | INDENT/DEDENT lexer, mirrors `src/lexer.rs` |
| `parser.bone` | 2,054 | Recursive-descent parser, mirrors `src/parser.rs` |
| `ast.bone` | 174 | Arena AST (`Vec<Node>` + Int indices), token types, dump |
| `diag.bone` | 55 | Diagnostics + JSON, mirrors `src/diag.rs` |
| `loader.bone` | 194 | Module loader + path package deps |
| `checker.bone` | 3,805 | Core type checker (subset, see below) |
| `codegen.bone` | 7,690 | Stack-machine codegen to x86_64 |
| `emit.bone` | 278 | x86_64 encoder + ELF writer |
| `runtime_src.bone` | 3,974 | Runtime written in Bone (embedded) |
| `runtime_embed.bone` | 40 | Generated embedded runtime source |
| `main.bone` | 125 | CLI: `tokens` / `ast` / `check` / `build` / `test` |
| `parity.py` | — | Stage 0 vs self-hosted diff harness |
| `stage2_test.py` | — | Examples: Stage 2 output vs Stage 0 |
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
# parity: 180/180 comparisons passed across 60 files
```

Scope, precisely: the self-hosted frontend passes 180/180 comparisons
against Stage 0 across this documented test corpus (60 files). A
finite comparison corpus does not establish complete compiler
equivalence. The checker remains a documented subset (see "Checker
coverage" below, including its exclusions).

Examples through the Bone-written codegen:

```bash
python3 selfhost/stage2_test.py
# 11/11 examples match Stage 0
```

(stdout + exit code diffed against Stage 0; `http_server` +
`http_client`, `async_server`, and `package_demo` verified
separately. `https_client` is the documented exception: Stage 2
returns an honest `Err`, no TLS yet.)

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

## Stage 2 limits (honest)

- Linux x86_64 only in the Bone-written backend. Windows/ARM64 are
  Stage 0 targets today.
- `https://` returns `Err("https not supported in Stage 2 backend
  (no TLS)")` in Stage 2-compiled programs. No silent downgrade.
- `extern "C"` shim set only: strlen/strcmp/memcpy/memset/memcmp/
  puts/putchar/exit/abs/malloc/free. Anything else is a clear
  compile error.
- Git package dependencies are not resolved by the Bone loader yet
  (path dependencies are).
- Runtime allocator is a never-freeing bump arena (16 GiB virtual,
  lazily committed). Allocation-heavy long-running programs use more
  memory than Stage 0 builds.
- Map iteration is insertion order (Stage 0: hash order). JSON
  document order is preserved.
- Stack-machine codegen: correct first, not yet optimized like the
  Cranelift backend. No Stage 2 benchmarks published yet.

## Next steps

1. Checker parity hardening: close the uncovered list above, widen
   the corpus (fuzz/generated programs).
2. Stage 2 backend growth: Windows PE + ARM64 encoders, TLS,
   allocator free-list/GC, codegen optimization.
3. Stage 3: retire the Rust compiler to a frozen bootstrap seed.
