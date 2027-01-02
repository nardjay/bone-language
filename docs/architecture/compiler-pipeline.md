# Bone compiler pipeline

How a `.bone` file becomes a native executable, which source file owns
each stage, and where the self-hosted Stage 2 compiler, diagnostics,
formatter, and audit command fit. Written from the implementation in
`src/`, `runtime/`, and `selfhost/` at version `0.4.1-alpha`
(`VERSION` in `src/main.rs`). The binary contract between emitted code
and the runtime is in [runtime-abi.md](runtime-abi.md).

There are two compilers:

- **Stage 0** — the reference compiler, written in Rust (`src/*.rs`,
  Cranelift 0.128 per `Cargo.toml`). It does everything: lex, parse,
  check, codegen, link, for Linux x86_64 / Windows x86_64 / Linux
  ARM64. It is also the bootstrap seed for Stage 2.
- **Stage 2** — the compiler written in Bone itself
  (`selfhost/*.bone`): lexer, parser, AST, diagnostics, module
  loader, core type checker, stack-machine codegen
  (`codegen.bone`), x86_64 encoder + ELF writer (`emit.bone`), and a
  Bone-written runtime (`runtime_src.bone`, embedded). It compiles
  itself to a byte-identical fixed point on Linux x86_64 and shells
  out to nothing. See [Self-hosting](#self-hosting-stage-2-compiler-in-bone).

## Pipeline at a glance

```text
                         Stage 0 (Rust, src/)
  main.bone ─┐
  imported   │  loader::load          lexer::lex        parser::parse
  modules ───┴─► (src/loader.rs) ───► (src/lexer.rs) ─► (src/parser.rs)
                     │ per file            tokens            AST (src/ast.rs)
                     └──────────── one merged Program, imports first ───────┐
                                                                             ▼
                                              checker::check (src/checker.rs,
                                              src/checker_expr.rs, src/stdlib.rs)
                                              Checked { annotations, structs, enums,
                                                        functions, tests, warnings,
                                                        unsafe_sites }
                                                                             │
                                                                             ▼
                                              codegen::compile (src/codegen.rs,
                                              src/codegen_fn.rs, src/codegen_expr.rs,
                                              src/codegen_call.rs)
                                              Cranelift ObjectModule -> object bytes
                                                                             │
  runtime/bone_runtime.c ── embedded in compiler (include_str!, src/main.rs)
                     │ written to temp dir, compiled by clang per target
                     ▼
              link (src/main.rs): ld.lld (Linux x86_64 / ARM64, static PIE)
                                  lld-link + generated kernel32.lib (Windows)
                                                                             │
                                                                             ▼
                                                              native executable
```

```mermaid
flowchart TD
    A[".bone files<br/>(main + imported modules)"] --> B["loader::load<br/>src/loader.rs"]
    B --> C["lexer::lex<br/>src/lexer.rs"]
    C --> D["parser::parse<br/>src/parser.rs"]
    D --> E["AST Program<br/>src/ast.rs"]
    E --> F["checker::check<br/>src/checker.rs + checker_expr.rs + stdlib.rs"]
    F --> G["Checked: annotations,<br/>type tables, function bodies"]
    G --> H["codegen::compile<br/>src/codegen*.rs via Cranelift"]
    H --> I["object bytes<br/>(ELF / COFF)"]
    J["runtime/bone_runtime.c<br/>embedded via include_str!"] --> K["clang -ffreestanding<br/>per target"]
    K --> L["bone_runtime.o"]
    I --> M["link: ld.lld / lld-link<br/>src/main.rs"]
    L --> M
    M --> N["native executable<br/>(static PIE / PE console)"]
    E -.-> O["bone dump-ast<br/>src/dump.rs"]
    C -.-> P["bone dump-tokens<br/>src/dump.rs"]
    F -.-> Q["bone check [--json]<br/>bone audit"]
```

There is **no separate Bone IR**. The checker annotates the AST in place
(by expression id), and codegen walks the annotated AST directly,
emitting Cranelift IR function by function. If you are looking for an
optimization or lowering pass between checker and Cranelift, there isn't
one; lowering decisions live in the codegen files themselves.

## Stage by stage

### 1. Module loading — `src/loader.rs`

`loader::load(main_path) -> Loaded { program, files }` reads the main
file and, recursively, every local module it imports
(`import game.player` → `game/player.bone`, resolved relative to the main
file's directory, then the importing file's directory; a trailing segment
may be an item name, `import game.player.Player`). Imported files'
declarations are placed **before** the importer's in one merged
`Program`, each declaration tagged with its module path; the resolved
target module is recorded on the import declaration so the checker never
has to guess. `std.*` imports are not files — they are recognized by the
checker/stdlib. Circular imports are an error (E4002), missing modules
E4003, unreadable files E4001. Each file is lexed and parsed as it is
loaded, so a syntax error in any module aborts the whole load.

### 2. Lexer — `src/lexer.rs`

`lexer::lex(src, file) -> Vec<Token>`. Indentation-based syntax: the lexer
synthesizes `Indent`/`Dedent` tokens from leading spaces (tabs are an
error), and produces string tokens as parts (text vs `{...}`
interpolation) so the parser can build interpolated expressions.
Keywords, operators, char/string/number literals are all tokenized here;
every token carries a `Span` (file, line, column — `src/diag.rs`).

### 3. Parser — `src/parser.rs`, AST in `src/ast.rs`

`parser::parse(src, file) -> Program` is a hand-written recursive-descent
parser. `Program` is a flat list of `Decl`s (fn, struct, enum, trait,
impl, const, import, extern, macro), each with its module tag and span.
Expressions carry unique ids (`next_id()` in `src/ast.rs`) — those ids are
the keys the checker uses to attach annotations, and codegen uses to look
them up. `parse_expr_src` re-parses small expression strings (used for
string interpolation parts and macro/comptime handling).

### 4. Checker — `src/checker.rs`, `src/checker_expr.rs`, `src/stdlib.rs`

`checker::check(&Program) -> Checked` is the largest stage. It collects
declarations per module (functions and types are namespaced by module —
canonical names look like `module::Name`, main module `::Name`;
consts/macros/externs still share one global namespace with
duplicate-definition errors), resolves imports/visibility, checks bodies,
and produces everything codegen needs so codegen never re-resolves names:

```text
Checked {
  ann: Annotations {
    types:        expr id -> Type,
    calls:        expr id -> Resolved (Function/Method/Extern/Builtin/
                                      ClosureCall/StructCtor/VariantCtor),
    fields:       expr id -> struct field index,
    closures:     expr id -> capture names,
    consts:       name -> ConstVal (const + comptime evaluation),
    expansions:   expr id -> macro-expanded Expr,
    sizeof_types: expr id -> canonical Type for size_of/align_of,
  },
  structs, enums: canonical name -> StructInfo / EnumInfo,
  functions:      every callable body (incl. impl methods, mangled symbols),
  tests:          (name, symbol) for #[test] functions,
  warnings:       Vec<String> (printed to stderr by build/run),
  unsafe_sites:   (Span, description) for `bone audit`,
}
```

`src/stdlib.rs` is part of the checker, not a library of Bone code: it
holds the type signatures of global builtins and `std.*` modules
(`std.math`, `std.string`, `std.list`, `std.map`, `std.file`, `std.json`,
`std.time`, `std.random`, `std.test`, `std.sys`). There are no `.bone`
stdlib files; a stdlib call is checked against these signatures, recorded
as `Resolved::Builtin(canonical_name)`, and lowered directly in codegen
(mostly to `bone_rt_*` runtime calls). Macros are expanded and `comptime`
blocks are evaluated during checking, stored in `ann.expansions` /
`ann.consts`. `asm!` is validated here too — only `asm!("nop")` is
accepted in this alpha; anything else is a checker error, not silently
ignored.

### 5. Codegen — `src/codegen.rs`, `src/codegen_fn.rs`, `src/codegen_expr.rs`, `src/codegen_call.rs`

`codegen::compile(program, checked, target, release, mode) -> Vec<u8>`
(object bytes). It builds a Cranelift `ObjectModule` for the target
triple, then:

1. emits the `bone_call_depth` counter data symbol (stack-depth guard);
2. declares all user functions (local linkage, mangled names) and all
   `extern` functions (import linkage, exact C symbol names);
3. defines each function body (`define_fn`, `src/codegen_fn.rs` —
   statements, control flow, patterns/match, assignments);
4. defines closures discovered while defining bodies (each closure gets a
   generated `bone_closure_N` function taking a hidden environment
   argument; defining one can discover more, so this loops) and
   function-as-value wrappers;
5. defines the entry shim (`define_entry`): `bone_main` /
   `bone_main_args` plus the `bone_main_wants_args` data symbol — or, in
   test mode, a `bone_main` that calls each `#[test]` function and prints
   `ok <name>` lines. The shim is where the program name is stripped from
   the raw argv before user `main` sees it (see
   [runtime-abi.md](runtime-abi.md));
6. finishes the module and emits object bytes (ELF for Linux targets,
   COFF for Windows).

Expression lowering is in `src/codegen_expr.rs` (operators, literals,
field/index access, closures, equality, `to_string`, layout queries) and
call lowering in `src/codegen_call.rs` (resolved calls, struct/variant
constructors, and the big builtin/stdlib lowering table that maps
canonical builtin names to instruction sequences and `bone_rt_*` calls).
Every signature is *n* `i64` params → one `i64` return
(`Codegen::sig`); value representation and heap layouts are specified in
[runtime-abi.md](runtime-abi.md).

Targets (`Target` in `src/codegen.rs`):

| `--target` | Triple | Cranelift PIC | Linker | Output |
|---|---|---|---|---|
| `linux` (default) | `x86_64-unknown-linux-gnu` | yes | `ld.lld -pie --no-dynamic-linker` | static PIE ELF |
| `arm64` | `aarch64-unknown-linux-gnu` | yes | `ld.lld -pie --no-dynamic-linker` | static PIE ELF |
| `windows` | `x86_64-pc-windows-msvc` | no | `lld-link /entry:_start /subsystem:console` | PE `.exe` |

Optimized is the default since v0.2.1-alpha: `bone build`/`run`/`test`
use Cranelift `opt_level=speed` unless `--debug` is passed
(`opt_level=none`); `--release` is still accepted, and the last of
`--release`/`--debug` wins. Optimized mode also enables small
single-expression function inlining. Overflow/bounds/call-depth checks
are elided only where proven unnecessary (interval analysis,
proven-in-range loop indices, provably bounded recursion) and otherwise
still panic. (The runtime C is always compiled `-O2`.) There is no
separate debug-info emission in either mode; the Linux link strips all
symbols (`--strip-all`).

### 6. Runtime embedding and linking — `src/main.rs`

The runtime is not a prebuilt library shipped next to the compiler. Its
source is embedded in the compiler binary at compile time:

```rust
const RUNTIME_C: &str = include_str!("../runtime/bone_runtime.c");
```

`link()` in `src/main.rs` then, per build: creates a temp directory
(`bone-build-<pid>`), writes the Cranelift object and the embedded
runtime source into it, compiles the runtime with clang
(`--target=<triple> -ffreestanding -nostdlib -fno-stack-protector
-fno-builtin -O2`, plus `-fPIE` on Linux targets), and links:

- **Linux x86_64 / ARM64:** `ld.lld -pie --no-dynamic-linker
  -z noexecstack -z relro -z now --strip-all` — a static PIE with ASLR
  and no dynamic loader; the runtime's `_start` applies its own
  RELATIVE relocations (see runtime-abi.md).
- **Windows:** generates `kernel32.def` (the 15 kernel32 imports the
  runtime uses, `KERNEL32_DEF` in `src/main.rs`), turns it into
  `kernel32.lib` with `llvm-dlltool`, and links with `lld-link
  /entry:_start /subsystem:console /nxcompat /dynamicbase
  /highentropyva /nodefaultlib`.

Any `--link-lib <path>` files are appended after the program and runtime
objects (this is how FFI symbols get satisfied). External tools required
at build time: `clang` (or `clang-23`), `ld.lld`/`ld.lld-23` for Linux
targets, `lld-link`/`lld-link-23` and `llvm-dlltool`/`llvm-dlltool-23`
for Windows; `find_tool` probes `--version` and errors clearly if one is
missing. The temp directory is removed after linking. `compile_and_link`
is the shared driver: load → check (warnings to stderr) → codegen → link.

## Module map of `src/`

| File | Lines* | Owns |
|---|---:|---|
| `main.rs` | 413 | CLI dispatch, build/run/check/fmt/test/audit/dump commands, runtime embedding, clang/linker invocation |
| `loader.rs` | 118 | module file resolution, import graph, merged `Program` |
| `lexer.rs` | 635 | tokens, INDENT/DEDENT, string parts |
| `parser.rs` | 1475 | recursive-descent parser → AST |
| `ast.rs` | 322 | `Type`, `Program`, `Decl`, `Expr`, name canonicalization/mangling helpers |
| `checker.rs` | 2658 | declaration collection, name/type resolution, `Checked` + annotations, const evaluation |
| `checker_expr.rs` | 1245 | expression/statement checking, call resolution, unsafe discipline |
| `stdlib.rs` | 875 | builtin + `std.*` signatures for the checker (no Bone-source stdlib) |
| `codegen.rs` | 686 | targets, Cranelift setup, entry shim, layout sizes, per-function state (`FnGen`), depth guard, panic emission |
| `codegen_fn.rs` | 1027 | function/closure definition, statements, match/patterns, assignment |
| `codegen_expr.rs` | 1239 | expression lowering, operators, closures, equality, `to_string` |
| `codegen_call.rs` | 1726 | call lowering, constructors, builtin/stdlib lowering to runtime calls |
| `diag.rs` | 76 | `Span`, `Diagnostic` (code/message/hint), text + JSON rendering |
| `dump.rs` | 431 | token/AST dump formats for self-host parity |
| `fmt.rs` | 163 | line-based formatter |

\* Line counts at the time of writing; treat as a size guide, not a spec.

## Diagnostics and `--json`

Every stage returns `BResult<T> = Result<T, Diagnostic>`
(`src/diag.rs`). A `Diagnostic` is a single error: `Span`
(file/line/column), a stable code (`E1007`, `E4002`, `E5004`, ...), a
message, and an optional hint. Errors are **first-error only** — the
pipeline stops at the first failure rather than accumulating a list
(warnings are the exception: the checker collects them as strings and
build/run print them to stderr). Text rendering:

```text
main.bone:3:5: error[E2001]: <message>
  hint: <hint>
```

`bone check --json` is the only JSON diagnostic surface. On success it
prints exactly `{"ok":true,"diagnostics":[]}` (warnings are not included
in JSON mode); on failure it prints
`{"ok":false,"diagnostics":[ <one diagnostic> ]}` where the diagnostic
object has `file`, `line`, `column`, `code`, `message`, `hint`
(string or `null`) — see `Diagnostic::to_json` in `src/diag.rs` and
`cmd_check` in `src/main.rs` — and exits 1. Other commands print the text
form to stderr and exit 1 on error. This JSON shape is also the parity
contract with the Stage 1 frontend's `check --json`.

## Where the other commands fit

All commands are dispatched in `run()` in `src/main.rs`; none of them
bypass the stages above except where noted.

| Command | Pipeline used |
|---|---|
| `bone new <name>` | none — writes `main.bone` + `bone.toml` scaffold |
| `bone run <file> [-- args]` | full pipeline, Linux x86_64 host target only (other `--target` is an error), links to a temp executable, runs it with the args after `--`, propagates its exit code |
| `bone build <file> [--target ...] [-o out] [--release\|--debug] [--link-lib path]` | full pipeline to a named output (default: file stem, `.exe` on Windows) |
| `bone check <file> [--json]` | loader + lexer/parser + checker only; no codegen, no linking |
| `bone test [file]` | full pipeline in test mode: entry shim calls each `#[test]` fn, prints `ok <name>` per test and a summary; a failing assert panics (exit 101) |
| `bone audit <file>` | loader + checker, then lists `checked.unsafe_sites` plus every `extern` declaration, sorted by file:line. It reports sites; it does not judge them |
| `bone fmt <file> [--check]` | **outside the pipeline**: `fmt::format_source` (`src/fmt.rs`) is a line-based text transform (indentation to 4 spaces, comma spacing outside strings/char literals/comments, sorted top import block, blank-line collapsing, final newline). It does not lex or parse, so it will happily format a file that does not compile; `--check` exits 1 if formatting would change the file |
| `bone dump-tokens <file>` | lexer only, single file (no module loading), parity format from `src/dump.rs` |
| `bone dump-ast <file>` | loader (so imports are included) + AST S-expression dump from `src/dump.rs` |
| `bone --version` | prints `bone 0.3.0-alpha` |
| `bone lsp` | language server over stdio (`src/lsp.rs`): diagnostics, hover, completion, go-to-definition, document symbols; reuses loader + lexer/parser + checker per open document. Limits: package dependencies not resolved, one diagnostic at a time, no formatting/rename/references. VS Code client in `editors/vscode/` (not on the Marketplace, `npm install` needed) |

`dump-tokens`/`dump-ast` exist for the self-host parity harness; they are
not a stable public API.

## Self-hosting: Stage 2 compiler in Bone

`selfhost/` contains the compiler rewritten in Bone. Stage 0 builds
the seed (`./bone build selfhost/main.bone -o /tmp/bone2`); after that
the Bone-written compiler builds itself:

| File | Mirrors | Notes |
|---|---|---|
| `selfhost/lexer.bone` | `src/lexer.rs` | INDENT/DEDENT lexer |
| `selfhost/parser.bone` | `src/parser.rs` | recursive-descent parser |
| `selfhost/ast.bone` | `src/ast.rs` + `src/dump.rs` | arena AST (`Vec<Node>` + Int indices); node kinds/kid layouts are the parity contract with `dump-ast` |
| `selfhost/diag.bone` | `src/diag.rs` | diagnostics + JSON, same shape as above |
| `selfhost/loader.bone` | `src/loader.rs` | module loader + path package deps |
| `selfhost/checker.bone` | `src/checker*.rs` + `src/stdlib.rs` | core checker, documented subset (below) |
| `selfhost/codegen.bone` | `src/codegen*.rs` | stack-machine lowering to x86_64 (7,690 lines) |
| `selfhost/emit.bone` | Cranelift + linker | x86_64 encoder + static ELF writer |
| `selfhost/runtime_src.bone` | `runtime/bone_runtime.c` | runtime written in Bone, embedded via `runtime_embed.bone` |
| `selfhost/main.bone` | part of `src/main.rs` | CLI: `tokens` / `ast` / `check [--json]` / `build` / `test` |

**Parity.** `selfhost/parity.py` runs both frontends over every file in
`examples/`, `selfhost/*.bone` (the frontend checking its own source),
and `selfhost/corpus/` (valid + invalid programs), comparing three ways
per file: tokens (exact stdout + exit code; on error, diagnostic
line/column and code), AST (same), and `check --json` (ok flag, exit
code, and first diagnostic's line/column/code). The documented result is
**180/180 comparisons passed across 60 files** (`selfhost/README.md`).
That is a finite-corpus result, not proof of equivalence: the checker
is a deliberate subset — types are canonical strings with an
Unknown-permissive rule (only known-vs-known mismatches error), and
`selfhost/README.md` lists what is not covered (full inference, trait
bounds at call sites, comptime evaluation, unsafe/pointer discipline,
macro expansion beyond existence/arity, and more). Stage 1 therefore
accepts some programs Stage 0 rejects, by design.

**Fixed point.** `bone2` (built by Stage 0) builds
`selfhost/main.bone` -> `bone-frontend2`; `bone-frontend2` builds
`selfhost/main.bone` -> `bone-stage3`; the last two are byte-identical
(993,797 bytes, SHA-256
`09cafbd18d1a88f4908ca18163fbc41755214c553aee53b89014708fabe5c250`).
`tests/stage2.rs` repeats the chain; `selfhost/stage2_test.py` diffs
11/11 examples against Stage 0 stdout + exit code.

**Stage 2 limits:** Linux x86_64 only; https `Err` (no TLS); small
`extern "C"` shim set; path package deps only; never-freeing bump
allocator; insertion-order maps; no `fmt`/`audit`/`lsp`/`run` in the
Bone CLI yet. Stage 3 retires Rust to a frozen bootstrap seed.
