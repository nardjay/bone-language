# Bone runtime ABI

This document describes the binary contract between code emitted by the
Bone compiler, the freestanding C runtime in `runtime/bone_runtime.c`, and
any foreign (FFI) object code linked into a Bone executable. It is written
from the implementation (`src/codegen.rs`, `src/codegen_call.rs`,
`src/codegen_expr.rs`, `src/codegen_fn.rs`, `src/main.rs`,
`runtime/bone_runtime.c`); `runtime/README.md` remains the per-function
runtime reference.

**Status: unstable alpha.** Bone is at `0.3.0-alpha`
(`VERSION` in `src/main.rs`). There is **no ABI version marker** anywhere
in the code — no `BONE_ABI_VERSION` constant, no version symbol in emitted
objects, and no runtime check that the compiler object and the runtime
object came from the same Bone version. The only version strings are the
compiler's `bone 0.3.0-alpha` and a comment at the top of
`runtime/bone_runtime.c` (that comment still reads v0.2.0-alpha at
v0.3.0-alpha — cosmetic, not an ABI marker). See [ABI versioning](#abi-versioning) below.

The normal build path makes mismatch unlikely in practice: the runtime C
source is embedded in the compiler binary (`include_str!` in
`src/main.rs`), written to a temp directory, compiled with clang, and
linked with the Cranelift-emitted object on every `bone build`/`run`/
`test`. Compiler object and runtime therefore always come from the same
compiler build unless you link objects by hand.

## Value representation: one `int64_t` slot

Every Bone value travels in a single 64-bit slot. The compiler builds every
function signature — user functions, closures, runtime imports, and
`extern` imports — as *n* `i64` parameters returning one `i64`
(`Codegen::sig` in `src/codegen.rs`), using Cranelift's default calling
convention for the target. There is no separate Bone calling convention.

| Bone type | Slot contents |
|---|---|
| `Int` | the signed 64-bit value |
| `Float` | IEEE-754 double bit pattern (bitcast to/from `f64` at use sites) |
| `Bool` | 0 or 1 |
| `Char` | Unicode codepoint |
| `Byte`, exact ints (`I8`..`U64`) | integer value in the slot; width is a type-level property (casts, `size_of`, pointer deref) |
| `F32`/`F64` | carried in the slot like other exact types; `Float` arithmetic is `f64` |
| `String`, `Vec<T>`, `Map<K,V>`, struct, enum, tuple, array, `Option<T>`, `Result<T,E>`, closure, `Json` | pointer to a heap object (below), carried as `int64_t` |
| `*T`, `*mut T`, `&T`, `&mut T` | raw address |
| function type / closure | pointer to a closure environment object (below) |
| `Unit` | a slot whose value is not meaningful (codegen uses 0) |

Consequences that matter at the FFI boundary are listed under
[FFI](#ffi-extern-c).

## Heap object layouts

Offsets below are in bytes from the object pointer. All heap objects come
from `bone_rt_alloc` (16-byte aligned, zeroed) unless noted, so unused
slots read as 0.

### Runtime-owned layouts

Defined as C structs at the top of `runtime/bone_runtime.c`; the compiler
depends on these offsets (e.g. it constructs string literals in exactly
the String layout in `Codegen::string_data`, `src/codegen.rs`, and passes
Vec/Map/Json pointers to runtime functions that read the headers).

```text
String:  { int64_t len; char data[]; }        len @0, data @8, data[len] == '\0'
Vec:     { int64_t len; int64_t cap; int64_t *items; }
                                              len @0, cap @8, items @16
Map:     { int64_t len; int64_t cap; int64_t *keys; int64_t *vals;
           int64_t key_kind; /* runtime-private: state @40, used @48 */ }
                                              len @0, cap @8, keys @16,
                                              vals @24, key_kind @32
JSON:    { int64_t kind; int64_t i; double f; void *p; }
                                              kind @0, i @8, f @16, p @24
```

- `String.len` is a **byte** length. Strings are UTF-8 by convention but
  may contain arbitrary bytes including NUL; the extra NUL terminator at
  `data[len]` exists so `data` can be handed to C as a `char *`
  (`String.as_ptr()`, lowered to `bone_rt_str_data`). String literals are
  emitted as static data in exactly this layout (deduplicated per distinct
  literal, `bone_str_N` symbols, local linkage) — they are not heap
  allocations and must never be freed or mutated.
- `Vec` headers never move; growth reallocates `items` only, so a Vec slot
  stays valid for the life of the program. Elements are `int64_t` slots
  at `items[i]`, whatever the element type.
- `Map.key_kind`: 0 = Int/Bool/Char keys compared as `int64_t`,
  1 = String keys compared/hashed by content. Fields after `key_kind` are
  runtime-private; never copy a Map header by value, always pass the
  pointer.
- JSON kinds: 0 null, 1 bool (`i`), 2 int (`i`), 3 float (`f`),
  4 string (`p` = String*), 5 array (`p` = Vec* of node pointers),
  6 object (`p` = Map* String -> node).

### Compiler-owned layouts (slot arrays)

Structs, enums, tuples, arrays, `Option`, `Result`, and closures are plain
arrays of `int64_t` slots allocated by `FnGen::alloc_slots`
(`src/codegen.rs`); the runtime does not know their shape. Field/element
*i* is at byte offset `i * 8` (`load_slot`/`store_slot`), in declaration
order:

```text
struct:   [field0, field1, ...]              one slot per field, declaration order
tuple:    [elem0, elem1, ...]                one slot per element (empty tuple is just slot 0)
array:    a Vec object (above)               array literals lower to bone_rt_vec_new + pushes;
                                             the fixed length is type-level only
enum:     [tag, payload0, payload1, ...]     tag = variant index in declaration order;
                                             allocated max(2, 1 + widest payload) slots,
                                             unused payload slots are 0
Option:   [tag, payload]                     None = tag 0, Some = tag 1
Result:   [tag, payload]                     Err = tag 0, Ok = tag 1
closure:  [fn_ptr, capture0, capture1, ...]  captures by value, in checker-recorded order
```

- A closure call loads `fn_ptr` from slot 0 and calls it indirectly with
  the environment pointer itself as a hidden first argument, followed by
  the declared arguments (`call_closure_val` in `src/codegen_expr.rs`;
  `define_closure` in `src/codegen_fn.rs` reads captures from slots
  1..). A plain function used as a value gets a one-slot environment whose
  `fn_ptr` is a generated wrapper that discards the environment argument
  (`fn_value_gen`, `define_wrapper`).
- **Slot layout is not C layout.** `#[repr(C)]` and `#[packed]` affect the
  values reported by `size_of<T>()` / `align_of<T>()` and the scaling of
  pointer arithmetic/dereference (`layout_size`/`layout_align` in
  `src/codegen.rs`), but a Bone struct *value* is still the slot array
  above: a `U16` field still occupies a full 8-byte slot at
  `index * 8`. Do not pass a Bone struct pointer to C code expecting a
  `#[repr(C)]` memory image; build the C image manually through a raw
  pointer if you need one.

## Program entry and arguments

### The three entry symbols

The runtime calls into the program through three symbols
(`runtime/bone_runtime.c`, weak defaults; `define_entry` in
`src/codegen.rs`):

```c
int64_t bone_main(void);                 /* main without args      */
int64_t bone_main_args(int64_t args);    /* main with Vec<String>  */
int64_t bone_main_wants_args;            /* data symbol, 0 or 1    */
```

`bone_rt_main(argc, argv)` checks `bone_main_wants_args`: if non-zero it
builds the argument vector and calls `bone_main_args`, otherwise it calls
`bone_main`. The runtime provides weak defaults for all three symbols
(returning 0 / 0), so a hand-written object that defines only one entry
links fine — `runtime/test_main.c` relies on this.

Note a documentation/code mismatch: the header comment in
`runtime/bone_runtime.c` and `runtime/README.md` say the compiler emits
"exactly one" of the two functions. The current compiler actually emits
**both**: the real entry shim under the selected name, plus a stub under
the other name that returns 0, plus `bone_main_wants_args` set to match
(`define_entry` in `src/codegen.rs`). The runtime only ever calls the one
selected by `bone_main_wants_args`, so behavior is the same; the stub
exists so linking never misses a symbol. `bone test` mode emits
`bone_main` as a test runner and `bone_main_wants_args = 0`.

The entry shim is also where the user-level `main` signature is
interpreted: 0 parameters → `bone_main`, 1 parameter → `bone_main_args`.
The Stage 0 checker validates the signature (E5004): the single
parameter must be `Vec<String>` (or unannotated) and the return type
must be `Int` (the exit code), `Unit`, or absent. The selfhost
Stage 1 checker subset does not yet perform this validation.

### Raw argv vs Bone `main` args — program name

This is the part most likely to surprise, so it is spelled out in full.
There are two different argument vectors:

1. **Raw argv (runtime level).** `bone_rt_main` receives C-style
   `argc`/`argv` from the OS entry point (see per-target details below).
   When `bone_main_wants_args` is set, it builds a `Vec<String>` of the
   **full argv, program name at index 0**, converting each `argv[i]` with
   `bone_rt_str_from_cstr`, and passes that vector to `bone_main_args`.
   So at the `bone_main_args` ABI level, `args[0]` **is** the program
   name and `args.len() == argc`.

2. **Bone `main` args (language level).** The compiler-emitted
   `bone_main_args` shim strips the program name before calling the
   user's `main`: it calls `bone_rt_vec_len` and
   `bone_rt_vec_slice(vec, 1, len)` and passes the slice result
   (`define_entry` in `src/codegen.rs`, comment: "runtime passes full
   argv (program name at 0); Bone args exclude it"). So in Bone source,
   `args[0]` is the **first user argument** and `args.len() == argc - 1`,
   matching `LANGUAGE.md` ("args exclude the program name").

The slice is a new Vec header/items array sharing the same String objects
(shallow copy). The original full-argv vector is not exposed to Bone code:
there is no `std.sys.args` (std.sys is only `exit`, `getenv`, `platform`,
`arch` — `src/stdlib.rs`, `src/codegen_call.rs`), so the program name is
unreachable from ordinary Bone code. Only foreign code defining
`bone_main_args` itself, or `unsafe` pointer tricks, can see it.

Example (verified against the current compiler on Linux x86_64):

```bone
fn main(args: Vec<String>) -> Int:
    println(args.len())
    for a in args:
        println(a)
    return 7
```

```sh
$ bone run args.bone -- hello "two words"
2
hello
two words
# exit code 7
```

Under the hood for that run: raw `argc` is 3 (`argv[0]` is the temp
executable path `bone run` compiled to, then `hello`, `two words`); the
runtime vector is `["<temp path>", "hello", "two words"]`; Bone `main`
receives `["hello", "two words"]`. `bone run` passes everything after
`--` (plus any extra positional arguments) through as the child's
`argv[1..]` (`cmd_run`/`parse_build_opts` in `src/main.rs`). A
`fn main()` program ignores arguments entirely; they are not even
converted to Strings.

Edge case, current behavior: if raw `argc` is 0 (empty Windows command
line, or an `execve` with an empty argv on Linux) and the program wants
args, the shim slices `[1, 0)` from an empty vector and the runtime
panics with `panic: index out of bounds: index 1, length 0`, exit code
101 (`bone_rt_vec_slice` in `runtime/bone_runtime.c`). Normal shell
invocation always supplies `argv[0]`, so this needs a deliberately empty
argv to trigger.

Argument strings are byte strings: on Linux each `argv[i]` is copied
verbatim up to its NUL; on Windows they come from the ANSI
`GetCommandLineA` buffer (see below), so non-ANSI characters are subject
to the system code page.

### Entry points per target

`_start` is the OS entry point on every target; no libc and no CRT
startup runs. The linker flags that arrange this are in `link()` in
`src/main.rs`.

**Linux x86_64 and ARM64 — static PIE with self-relocation.**
The executable is linked `-pie --no-dynamic-linker -z noexecstack
-z relro -z now --strip-all` with `ld.lld`; both the Cranelift object
(`is_pic` in `codegen::compile`) and the runtime (`-fPIE` in `link()`)
are position-independent. There is no dynamic loader, so the asm `_start`
stub in `runtime/bone_runtime.c` first applies its own relocations:

1. Walk the initial stack: `argc` at `[sp]`, `argv` at `sp + 8`,
   `envp = &argv[argc + 1]`, then the auxiliary vector after the
   NULL-terminated envp.
2. Read `AT_PHDR`/`AT_PHNUM` from auxv; load bias =
   `AT_PHDR - PT_PHDR.p_vaddr`. If there is no `AT_PHDR` or the bias is
   0, relocation is skipped (no-op).
3. Find `DT_RELA`/`DT_RELASZ` in `_DYNAMIC` and apply every
   `R_X86_64_RELATIVE` (type 8) / `R_AARCH64_RELATIVE` (type 1027)
   entry: `*(bias + r_offset) = bias + r_addend`. **Other relocation
   types are silently skipped** — the link is expected to emit only
   RELATIVE relocations, which holds for the current static-PIE link of
   PIC objects with no external shared libraries. Linking in foreign
   objects that introduce other dynamic relocation types will produce a
   binary that starts with unrelocated slots.
4. Align the stack to 16 bytes, zero the frame pointer (and link
   register on ARM64), call
   `bone_rt_start_linux(argc, argv, envp)`, which captures `envp` for
   `getenv`, clamps a negative `argc` to 0, and calls `bone_rt_main`.
5. Exit via raw syscall (`exit`, 60 on x86_64, 93 on ARM64) with the
   returned code.

Initial stack layout the stub assumes (standard Linux):

```text
sp -> argc
      argv[0] ... argv[argc-1], NULL
      envp[0] ... , NULL
      auxv pairs (type, value) ..., AT_NULL
      (strings and platform data above)
```

**Windows x86_64.** Linked with `lld-link /entry:_start
/subsystem:console /nxcompat /dynamicbase /highentropyva /nodefaultlib`
against a generated `kernel32.lib` import library (the 15 imports listed
in `KERNEL32_DEF` in `src/main.rs`); ASLR relocations are handled by the
Windows loader, so there is no self-relocation code. `_start` is a C
function in `runtime/bone_runtime.c`: it calls `bone_rt_init()`, gets the
command line from `GetCommandLineA`, parses it into `argc`/`argv` with
`rt_parse_command_line`, calls `bone_rt_main`, and passes the result to
`ExitProcess`. (`bone_rt_main` calls `bone_rt_init()` again; init is
idempotent — on Windows it only caches std handles, and the allocator/RNG
initialize lazily.)

Windows command-line parsing is a documented subset of
`CommandLineToArgvW`, not identical to it:

- spaces and tabs separate tokens;
- double quotes toggle quoting and are removed (a quote can appear
  mid-token); `""` produces an empty-string argument;
- `\"` and `\\` collapse to the escaped character **anywhere**, not only
  inside quotes (a backslash before any other character is literal);
- an unterminated quote consumes the rest of the line as one token;
- an empty (or NULL) command line yields `argc == 0` — see the edge case
  above.

The runtime also provides `__chkstk` (stack probing) and `_fltused` on
Windows so Cranelift/MSVC-style objects link without the CRT.

## Allocator

`bone_rt_alloc(size) -> ptr` and `bone_rt_free(ptr) -> 0`
(`runtime/bone_runtime.c`):

- 16-byte aligned, zeroed, never returns NULL. Negative size, size above
  2^62, or OS allocation failure panics (`panic: out of memory` etc.) and
  exits 101. A 16-byte header precedes every payload; the header is
  allocator-private and foreign code must not rely on it beyond "the
  pointer you got back is the payload".
- **Small** allocations (header included, < 256 KiB): bump allocation
  over 16 MiB OS chunks (`mmap` / `VirtualAlloc`) plus a first-fit free
  list with splitting and no coalescing. Arena chunks are never returned
  to the OS; memory is reused until exit.
- **Large** allocations (>= 256 KiB including header): a dedicated
  page-rounded OS mapping per block, header at the mapping base (low bit
  of the size word flags it). `bone_rt_free` returns large blocks to the
  OS immediately (`munmap` / `VirtualFree` with `MEM_RELEASE`); small
  blocks go to the free list. Freeing NULL is a no-op; double-free or
  freeing a foreign pointer is undefined behavior.
- There is no realloc; growth paths allocate-copy-free.
- **No garbage collector and almost no freeing of Bone objects.** The
  compiler emits `bone_rt_alloc` for slot arrays but never emits
  `bone_rt_free` for user values (grep `src/` — the only allocation call
  site is `alloc_slots`); the runtime frees its own internal buffers
  (growth, temp buffers). A long-running Bone program's memory use is
  therefore monotonic for user data, apart from large blocks the runtime
  itself releases. This is an alpha trade-off, stated plainly so nobody
  designs around a GC that does not exist.
- Threads (v0.2.0-alpha): `std.thread` runs Bone code on real OS
  threads, so the v0.1.0 "single-threaded runtime" note no longer
  applies. Channels, mutexes, and atomics are the supported sharing
  paths; mutating a shared Vec/Map/String across threads is a data
  race (no borrow checker). The allocator, printing, stdin, and RNG
  are internally locked; the call-depth guard is per-thread via
  `bone_rt_depth_enter`/`bone_rt_depth_exit` (the old
  `bone_call_depth` global symbol is gone in v0.2.0-alpha). Since
  v0.2.1-alpha the guard is elided in bodies whose recursion is
  provably bounded, and remaining guarded bodies use an inline counter
  while single-threaded, handing over to the per-thread runtime counter
  when threads spawn; the 10,000-depth panic is unchanged. A
  stack-pointer limit check was evaluated and is not feasible in
  Cranelift today.
- Async (v0.3.0-alpha): `async fn` / `std.async` tasks are real OS
  threads (thread-per-task, max 511 live tasks, no cancellation, a
  task panic exits the process), so the threading notes above apply
  to tasks unchanged; there is no event loop or separate async ABI.
- TLS (v0.3.0-alpha): https in `std.net` on Linux spawns the system
  `openssl` command (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl`; not
  libssl alone) as a subprocess per request, with certificate +
  hostname verification always on (system CA, or `BONE_CA_BUNDLE` /
  `SSL_CERT_FILE` override). Windows https returns `Err` (no TLS
  backend yet). No proxy/client certificates/revocation.

## Panic and exit codes

- `bone_rt_panic(msg, file, line)` prints
  `panic: <msg> at <file>:<line>` to stderr and exits **101**. This is
  what compiler-generated checks call (integer overflow, division by
  zero, stack-depth guard, `panic(...)`/`assert` in Bone source), with
  the source file/line baked in as string literals.
- `bone_rt_panic_cstr(const char *)` prints `panic: <msg>` and exits
  **101**; runtime-internal failures use it (index out of bounds with the
  index/length filled in, out of memory, negative allocation, ...).
  Panic paths never allocate, so they work when the allocator failed.
  There is no unwinding, no `catch`, and no cleanup; output is
  unbuffered, so nothing is lost.
- Call-depth guard: every Bone function/closure prologue calls
  `bone_rt_depth_enter` (per-thread counter) and panics cleanly past
  10,000 nested calls
  (`MAX_CALL_DEPTH` in `src/codegen.rs`) instead of overflowing the
  native stack. It is depth-based, not byte-based, so very wide frames
  can still exhaust the real stack first.
- Normal exit: `main` returning `Int` gives that value, clamped to C
  `int` range [-2^31, 2^31-1] in `bone_rt_main`; no/non-`Int` return
  gives 0. The OS then applies its own truncation: Linux wait status
  keeps the low 8 bits, Windows `ExitProcess` takes a 32-bit code.
- `exit(code)` / `std.sys.exit(code)` lowers to `bone_rt_exit`, which
  exits immediately with **no clamping** (Linux: raw `exit` syscall,
  kernel truncates to 8-bit status; Windows: cast to `DWORD` for
  `ExitProcess`). Nothing is flushed because nothing is buffered.

## FFI (`extern "C"`)

```bone
extern "C":
    fn strlen(s: *Byte) -> Int

fn main():
    unsafe:
        println(strlen("hello bone".as_ptr()))
```

How it actually lowers (`src/parser.rs`, `src/checker_expr.rs`,
`src/codegen.rs` `declare_all`, `src/codegen_call.rs`):

- The string after `extern` (`"C"` above) is recorded in the AST and
  shown by `bone audit`, but it does **not** select a library. Every
  extern function is declared as an imported symbol with its exact Bone
  name, in one global namespace (duplicate declarations must have
  identical signatures). Calls require an enclosing `unsafe:` block.
- The symbol must be satisfied at link time by the runtime object,
  `kernel32.lib` (Windows), or object/library files you add with
  `bone build --link-lib <path>` (repeatable; passed to `ld.lld` /
  `lld-link` after the program and runtime objects, `link()` in
  `src/main.rs`). There is no dynamic loading (`dlopen`) support.
- **Signature rule: everything is `int64_t`.** The declared Bone types do
  not change the machine signature — it is always *n* `i64` params, one
  `i64` return, target default calling convention. A C function you call
  must therefore be prototyped as returning/taking `int64_t` (or
  pointer-sized integers) to match. In particular:
  - `Float` arguments arrive as the double **bit pattern in an integer
    register/stack slot**, not in an FP register; a C `double` parameter
    will not receive it correctly. Declare the C side as `int64_t` and
    bit-cast, or wrap.
  - `String` is a pointer to the `{len, data}` header, not a `char *`;
    pass `s.as_ptr()` for the NUL-terminated bytes (and remember the
    string may contain embedded NULs, which C string functions will
    truncate at).
  - `Vec`/`Map`/struct/enum/closure values are pointers to the layouts
    above; struct pointers are slot arrays, not C structs (see the
    `#[repr(C)]` note).
  - Narrow C return types (`int`, `char`) come back in the low bits of
    the slot; sign/zero extension beyond the C type's width is whatever
    the callee left there. Declare the Bone return as the exact type
    (`I32`, `U8`, ...) and cast, or wrap in C returning `int64_t`.
  - Variadic C functions (e.g. `printf`) have no special handling; the
    fixed `i64` signature is all you get. On Windows x64 / SysV this can
    appear to work for integer arguments and break for FP ones.
- The runtime exports `memcpy`, `memmove`, `memset`, `memcmp`, `strlen`
  under their exact names, so foreign objects expecting those libc
  symbols link without libc. Anything else from libc must come from your
  own `--link-lib` objects — and on Linux those objects must be PIC and
  must not introduce dynamic relocations other than RELATIVE (see entry
  points), which in practice means freestanding/static code, not a
  shared library.

## Runtime function surface

All `bone_rt_*` functions take and return `int64_t` unless noted in
`runtime/README.md` (exceptions: `bone_rt_init` returns void;
`bone_rt_panic_cstr` and `bone_rt_str_from_cstr` take a C `const char *`;
out-parameters are pointers carried in an `int64_t` slot, and passing 0
for a `found_ptr`/`out_ptr` discards the result). The full list with
semantics is the forward-declaration block at the top of
`runtime/bone_runtime.c` and `runtime/README.md`. Compiler-generated code
only calls these by name; there is no function-pointer table or dynamic
dispatch to version.

## ABI versioning

Current state, honestly: **alpha, unstable, unversioned.** No ABI version
constant, symbol, or runtime check exists in the code today. The
compatibility unit is a matched pair — a compiler-emitted object plus the
runtime from the same Bone version — which the embedded-runtime build
path guarantees unless you link by hand. Do not mix a `bone.o` from one
Bone version with `bone_runtime.o` from another and expect it to work;
nothing will detect the mismatch for you.

Rules that follow from the implementation, until a version marker exists:

- Any change to the following is an ABI break and must be treated as
  such in release notes, even in alpha:
  - slot representation of any type (e.g. `Float` bits, `Bool` 0/1);
  - offsets in the String/Vec/Map/JSON headers, or `key_kind`/JSON kind
    numbering;
  - compiler-owned slot layouts (struct field order, enum tag position
    or numbering, Option/Result tag values, closure environment shape
    and hidden-argument position);
  - entry symbols and semantics (`bone_main`, `bone_main_args`,
    `bone_main_wants_args`, raw argv including program name at index 0,
    exit-code clamping);
  - any `bone_rt_*` name, arity, or meaning; panic exit code 101;
  - allocator guarantees foreign code may rely on (16-byte alignment,
    zeroed, never NULL).
- Adding a new `bone_rt_*` function, a new stdlib lowering that only uses
  existing runtime calls, or a new target is not by itself an ABI break.
- Before any 1.0 / "stable" claim, this needs a real marker: e.g. a
  `bone_abi_version` data symbol emitted by the compiler and checked by
  `bone_rt_main` (fail with a clear message on mismatch), plus this
  document updated to name the version it describes. That marker does
  not exist yet; this paragraph is a recommendation, not a description.
