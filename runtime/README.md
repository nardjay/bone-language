# Bone native runtime

`bone_runtime.c` is the freestanding C runtime linked into every Bone
executable. No libc: Linux uses raw syscalls (inline asm), Windows uses
kernel32 only (declared by hand, no `windows.h`). One file, three targets:

- Linux x86_64
- Linux ARM64 (aarch64)
- Windows x86_64

Verification status: Linux x86_64 native run verified; Windows x86_64
executed locally under Wine only; Linux ARM64 locally under QEMU only;
physical Windows/ARM64 hardware not verified; GitHub CI implemented
locally only, not committed to GitHub, never executed there. See the
verification matrix in `../README.md`.

`test_main.c` is a smoke test (203 checks at v0.3.0-alpha; this is a separate count from the 234 `cargo test` compiler tests) that exercises most of the ABI.

## Building

```sh
# Linux x86_64
clang --target=x86_64-unknown-linux-gnu -ffreestanding -nostdlib \
      -fno-stack-protector -O2 -c bone_runtime.c -o bone_runtime.o
ld.lld -pie --no-dynamic-linker bone_runtime.o your_program.o -o program

# Linux ARM64
clang --target=aarch64-unknown-linux-gnu -ffreestanding -nostdlib \
      -fno-stack-protector -O2 -c bone_runtime.c -o bone_runtime.o
ld.lld -pie --no-dynamic-linker bone_runtime.o your_program.o -o program

# Windows x86_64 (needs a kernel32 import library)
clang --target=x86_64-pc-windows-msvc -ffreestanding -nostdlib \
      -fno-stack-protector -O2 -c bone_runtime.c -o bone_runtime.o
lld-link /entry:_start /subsystem:console /out:program.exe \
         bone_runtime.o your_program.o kernel32.lib
```

If you do not have a `kernel32.lib`, generate one from a `.def` listing
exactly the imports the runtime uses:

```
LIBRARY kernel32.dll
EXPORTS
WriteFile
ReadFile
GetStdHandle
ExitProcess
VirtualAlloc
VirtualFree
CreateFileA
CloseHandle
DeleteFileA
GetFileAttributesA
GetCommandLineA
GetEnvironmentVariableA
Sleep
GetSystemTimeAsFileTime
GetCurrentProcessId
```

```sh
llvm-dlltool -m i386:x86-64 -d kernel32.def -l kernel32.lib
```

The runtime also defines `memcpy`, `memmove`, `memset`, `memcmp`, and
`strlen` under their exact names so compiler-generated calls resolve
without libc, plus `__chkstk` (Windows stack probing) and `_fltused`
(Windows/MSVC floating-point marker) so Cranelift/MSVC-style objects
link cleanly. The memory functions are word-at-a-time (8/16/32-byte
chunks, overlapping head/tail for small copies; `memmove` chunked in
the safe direction when ranges overlap, `strlen` SWAR over aligned
words) — all three targets are little-endian with unaligned access
to normal memory, which the implementations rely on via
`aligned(1), may_alias` word types.

## ABI

Every Bone value travels in an `int64_t` slot:

| Bone type | Slot contents |
|---|---|
| Int | the value |
| Float | IEEE-754 double bit pattern |
| Bool | 0 or 1 |
| Char | Unicode codepoint |
| String / Vec / Map / struct / enum / tuple / closure / JSON | pointer |

All runtime functions take and return `int64_t` unless noted below.
Out-parameters are pointers carried in an `int64_t` slot; passing 0
where a `found_ptr`/`out_ptr` is expected is allowed (result discarded).

### Heap layouts (offsets are part of the ABI)

```
String:  { int64_t len; char data[]; }        len @0, data @8, data[len]=='\0'
Vec:     { int64_t len; int64_t cap; int64_t *items; }
                                              len @0, cap @8, items @16
Map:     { int64_t len; int64_t cap; int64_t *keys; int64_t *vals;
           int64_t key_kind; /* runtime-private fields follow */ }
                                              len @0, cap @8, keys @16,
                                              vals @24, key_kind @32
JSON:    { int64_t kind; int64_t i; double f; void *p; }
                                              kind @0, i @8, f @16, p @24
```

- `String.len` is a **byte** length. Strings are UTF-8 by convention
  but may contain arbitrary bytes, including NUL.
- `Vec` headers never move: push/insert may reallocate `items`, so a
  Vec slot stays valid for the life of the program.
- `Map.key_kind`: 0 = Int/Bool/Char keys (compared as int64),
  1 = String keys (compared and hashed by content). The map header has
  runtime-private trailing fields after `key_kind`; never copy a Map
  header by value, always pass the pointer.
- JSON kinds: 0 null, 1 bool (`i`), 2 int (`i`), 3 float (`f`),
  4 string (`p` = String*), 5 array (`p` = Vec* of node pointers),
  6 object (`p` = Map* String -> node).
- Struct/enum/tuple/closure objects are plain `int64_t` slot arrays
  from `bone_rt_alloc`; the compiler owns their layout.

### Program entry

The compiler emits **both** entry symbols (the real shim plus a
return-0 stub for the other); the runtime calls only the selected one:

```c
int64_t bone_main(void);
int64_t bone_main_args(int64_t args_vec);   /* Vec<String> */
```

plus the data symbol `int64_t bone_main_wants_args` (0 or 1). The
runtime provides weak defaults for all three symbols, so linking works
with either main on ELF and COFF. The vector passed to
`bone_main_args` contains the full argv, **program name at index 0**;
the compiler shim slices it off, so Bone `main(args)` sees only user
arguments (`args[0]` = first user argument). See
`docs/architecture/runtime-abi.md`. Main's return value is the exit
code, clamped to C `int` range.

`_start` is the OS entry point on every target (Linux: asm stub reading
argc/argv/envp from the initial stack; Windows: parses
`GetCommandLineA`, minimal quoting rules — whitespace separates, double
quotes group, `\"` and `\\` escape). `bone_rt_init()` runs before main;
the allocator and RNG also initialise lazily, so init is idempotent.

## Functions

### Allocator

- `bone_rt_alloc(size)` — 16-byte aligned, zeroed, never returns null
  (runtime-internal buffers that are fully written before any read —
  string data, Vec items past `len`, Map slots guarded by the state
  array, string-builder storage — use an unzeroed internal path, so
  construction does not pay a memset plus a copy; the public
  contract is unchanged)
  (out of memory prints `panic: out of memory` and exits 101).
  Two paths, split at 256 KiB (header included):
  - **Small** (< 256 KiB): bump allocation over 16 MiB OS chunks
    (`mmap` / `VirtualAlloc`) plus a first-fit free list with
    splitting, no coalescing. Arena chunks are never returned to the
    OS; that memory is reused until exit.
  - **Large** (>= 256 KiB): a dedicated OS mapping per block
    (`mmap` / `VirtualAlloc`, page-rounded, header at the mapping
    base, flagged in the header's low size bit). This covers the
    blocks that dominate memory use — big Vec items arrays, string
    buffers, file contents — including growth paths, which allocate
    a new block, copy, and free the old one (there is no realloc).
- `bone_rt_free(ptr)` — small blocks return to the free list; large
  blocks are returned to the OS immediately (`munmap` /
  `VirtualFree` with `MEM_RELEASE`). Returns 0. Freeing null is a
  no-op. Double-free / foreign pointer is undefined.
- Threading (v0.2.0-alpha): allocator, printing, stdin, and RNG are
  internally locked; `std.thread` provides spawn/join, channels,
  mutexes, and atomics; `std.net` provides TCP/UDP/HTTP/HTTPS.
  Mutating a shared Vec/Map/String across threads is a data
  race — channel/mutex/atomic are the safe paths.
- Async (v0.3.0-alpha): `async fn` / `std.async` tasks run
  thread-per-task on the same OS-thread spawn as `std.thread`
  (max 511 live tasks, no cancellation, a task panic exits the
  process, blocking IO blocks only that task's thread).
- TLS (v0.3.0-alpha): `https://` in `http_get`/`http_post` on Linux
  spawns the system `openssl` command (OpenSSL >= 1.1.1, looked up at
  absolute paths such as `/usr/bin/openssl` — the command, not libssl
  alone) once per request. Certificate + hostname verification is
  always on (system CA store, or `BONE_CA_BUNDLE` else
  `SSL_CERT_FILE` PEM bundle; no way to disable), TLS >= 1.2. On
  Windows https returns an honest `Err` (no TLS backend yet). No
  proxy, client certificates, or revocation checking.

### Strings

`bone_rt_str_from_cstr(const char*)`, `bone_rt_str_from_bytes(ptr, len)`,
`bone_rt_str_len` (bytes), `bone_rt_str_concat`,
`bone_rt_str_concat3(a, b, c)` (three parts, one allocation — for
`"text{expr}text"` interpolation lowering), `bone_rt_str_eq` (0/1),
`bone_rt_str_cmp` (-1/0/1, byte order), `bone_rt_str_data` (pointer to
the NUL-terminated bytes), `bone_rt_str_upper` / `bone_rt_str_lower`
(ASCII only; other bytes unchanged), `bone_rt_str_trim` (ASCII
whitespace), `bone_rt_str_contains`, `bone_rt_str_starts_with`,
`bone_rt_str_ends_with` (empty needle matches), `bone_rt_str_index_of`
(byte index or -1; empty needle = 0), `bone_rt_str_repeat(s, n)`
(n < 0 panics), `bone_rt_str_join(vec, sep)`.

Decisions worth knowing:

- `bone_rt_str_char_at(s, idx)` — idx is a **codepoint** index, not a
  byte offset. Returns the codepoint; invalid UTF-8 bytes count as one
  U+FFFD each. Out of range panics.
- `bone_rt_str_slice(s, start, end)` — **byte** indices, `[start, end)`.
  Bounds-checked: out of range or `start > end` panics (no clamping).
  May split a UTF-8 sequence.
- `bone_rt_str_replace(s, from, to)` — non-overlapping, left to right.
  Empty `from` returns a copy unchanged.
- `bone_rt_str_split(s, sep)` — `"a,,b"` → `["a","","b"]`, `"a,"` →
  `["a",""]`, `""` → `[""]`. Empty `sep` splits into one string per
  codepoint (`""` → `[]`).
- Allocation behaviour: `concat`/`concat3`/`join`/`replace`/`repeat`
  each produce the result in a single exact-size allocation (join
  and replace precompute the total length; repeat copies by
  exponential doubling). Results are always fresh heap strings,
  freeable with `bone_rt_free` — no aliasing of inputs and no
  interned/static results, so ownership rules are unchanged.
  (String literals are already static data emitted by codegen, so
  there is nothing to intern runtime-side.) The internal string
  builder (`RtStrBuf`, used by JSON stringify, file/stdin reads,
  error messages) reserves room for the length header up front and
  adopts its buffer as the result string instead of copying.

### Conversions

- `bone_rt_int_to_string`, `bone_rt_bool_to_string` (`"true"`/`"false"`),
  `bone_rt_char_to_string` (invalid codepoint → U+FFFD).
- `bone_rt_float_to_string(bits)` — **shortest round-trip** decimal:
  exact big-integer digit expansion, smallest precision 1..17 whose
  text parses back to the identical bits. Integer-valued floats print
  without a decimal point (`"3"`, `"100000"`). Fixed notation for
  decimal exponent -4..15, scientific outside (`"1e+16"`, `"1e-05"`,
  always signed, at least two exponent digits). Specials: `"0"`,
  `"-0"`, `"inf"`, `"-inf"`, `"NaN"`.
- `bone_rt_parse_int(s, out_ptr)` — 0 ok / 1 err. Strict: optional
  sign, digits only, no whitespace/junk. Overflow is an error.
- `bone_rt_parse_float(s, out_bits_ptr)` — 0 ok / 1 err. Strict
  grammar `[+-]?(digits[.digits?]|.digits)([eE][+-]?digits)?` plus
  `inf`/`infinity`/`nan` (case-insensitive). No hex, no underscores.
  Conversion is **correctly rounded** (nearest, ties to even) via
  exact big-integer arithmetic, including subnormals. Overflow of a
  finite literal is an error; underflow rounds to zero/subnormal.

### IO

- `bone_rt_print_str` / `bone_rt_println_str` (adds `\n`) /
  `bone_rt_eprint_str` — unbuffered writes straight to the OS.
  Write errors (closed pipe, full disk) are **ignored**, never panic.
  Return 0.
- `bone_rt_read_line()` — one line without the trailing newline
  (`\r\n` stripped too). At EOF returns `""`; EOF and an empty line
  are indistinguishable through this function.
- `bone_rt_read_all_stdin()` — everything remaining, including bytes
  already buffered by `read_line` (they share one input buffer).

### Panic / exit

- `bone_rt_panic(msg, file, line)` — prints
  `panic: <msg> at <file>:<line>` to stderr, exits 101.
- `bone_rt_panic_cstr(const char*)` — prints `panic: <msg>`, exits 101.
  Internal bounds failures use this form, e.g.
  `panic: index out of bounds: index 5, length 0`.
- `bone_rt_exit(code)` — noreturn. Nothing to flush (output is
  unbuffered).

### Vec

`bone_rt_vec_new(cap_hint)`,
`bone_rt_vec_with_capacity(capacity)` (len 0, room for at least
`capacity` elements before reallocating; rounded up to the
8/16/32/... growth sequence; `capacity <= 0` = empty vec, no items
allocation), `bone_rt_vec_reserve(vec, capacity)` (ensure room for
`capacity` elements **total**, not additional; no-op if already
enough, never shrinks, returns vec), `bone_rt_vec_capacity(vec)`,
`bone_rt_vec_push` (returns vec; inline fast path when
`len < cap`, out-of-line doubling growth otherwise),
`bone_rt_vec_pop` (assumes non-empty; empty panics),
`bone_rt_vec_len`, `bone_rt_vec_get` / `bone_rt_vec_set` (bounds panic;
set returns vec), `bone_rt_vec_contains_int`,
`bone_rt_vec_contains_str`, `bone_rt_vec_index_of_int` (-1 if absent),
`bone_rt_vec_reverse` (in place, returns vec),
`bone_rt_vec_sort_int` / `bone_rt_vec_sort_float` /
`bone_rt_vec_sort_str` (in place, returns vec; introsort —
insertion sort for runs ≤ 24, 3-way partition so duplicates
collapse, median-of-three/ninther pivot, pattern-breaking swaps
after badly unbalanced partitions, heapsort fallback past a
2·log2(n) depth budget, comparison inlined per element kind;
not stable; float NaN sorts last, -0/+0 compare equal),
`bone_rt_vec_slice(vec, start, end)` (new vec, bounds panic),
`bone_rt_vec_concat`, `bone_rt_vec_clear` (returns vec),
`bone_rt_vec_remove(vec, idx)` (returns removed value),
`bone_rt_vec_insert(vec, idx, val)` (idx may equal len; returns vec).

### Map

Open addressing with linear probing, grows at 70% slot pressure.
`bone_rt_map_new(key_kind)`,
`bone_rt_map_with_capacity(key_kind, capacity)` (pre-sized to hold
at least `capacity` entries without rehashing; `capacity <= 0` =
ordinary empty map), `bone_rt_map_reserve(map, capacity)` (ensure
room for `capacity` entries **total**, not additional; never
shrinks, drops tombstones when they alone would force a rehash,
returns map), `bone_rt_map_capacity(map)` (entries the current
table can hold before rehashing — the number `with_capacity` /
`reserve` guarantee), `bone_rt_map_set` (returns map),
`bone_rt_map_get(map, key, found_ptr)`, `bone_rt_map_has`,
`bone_rt_map_remove` (0/1), `bone_rt_map_len`, `bone_rt_map_keys`,
`bone_rt_map_values`, `bone_rt_map_clear` (returns map).
Iteration order is hash order: **unspecified**, do not rely on it
(JSON object stringification inherits this).

String keys are hashed wyhash-style, word-at-a-time (short keys take
one or two unaligned reads; 128-bit multiply-xor mixing), int keys
with a splitmix64 finaliser. Per-slot hashes for string keys are cached in a
runtime-private trailing array, so probing compares the hash before
touching key bytes and rehashing never re-hashes (int keys skip the
cache: comparing and re-hashing them is already cheap). **DoS note:** the
hash seed is a fixed constant, so an attacker who knows the
algorithm can craft colliding keys (hash flooding) and degrade a
map toward linear scans — the previous FNV-1a had the same property.
Do not key Bone maps with adversarial input until a per-process
random seed lands.

### Files

All return 0 ok / 1 err. Paths are Bone strings used as C strings: an
empty path or one containing an embedded NUL is an error. Content may
contain any bytes.

- `bone_rt_file_read(path, out_string_ptr)` — whole file; on error
  `*out` is set to `""`.
- `bone_rt_file_write(path, content)` — create/truncate.
- `bone_rt_file_append(path, content)` — create if missing, append
  (Windows uses `FILE_APPEND_DATA`).
- `bone_rt_file_exists(path)` — 0/1 (directories count as existing).
- `bone_rt_file_delete(path)`.

### JSON

Strict RFC 8259 parse: no trailing commas/comments, control
characters in strings must be escaped, `\u` escapes must form valid
scalar values (surrogate pairs supported). Nesting deeper than 256 is
an error, not a crash. Numbers without fraction/exponent that fit in
int64 become Int nodes, other numbers Float. Duplicate object keys:
last wins.

- `bone_rt_json_parse(s, out_node_ptr)` — 0 ok / 1 err.
- `bone_rt_json_stringify(node)` — compact. Non-finite floats
  stringify as `null` (like `JSON.stringify`). Object key order is
  hash order. Cyclic structures panic past depth 256.
- `bone_rt_json_kind(node)`, `bone_rt_json_len(node)` (array/object
  count, string byte length, else -1).
- `bone_rt_json_as_int(node, found_ptr)` — Int node, or Float node
  with an integral in-range value. `bone_rt_json_as_float_bits` —
  Float node, or Int node converted. `bone_rt_json_as_bool`,
  `bone_rt_json_as_string` — strict kind match. On mismatch
  `*found_ptr = 0` and the return is 0 (or `""` for as_string).
- `bone_rt_json_get(node, key, found_ptr)` — object member.
  `bone_rt_json_at(node, idx, found_ptr)` — array element. Missing /
  wrong kind / out of range: found = 0, return 0.
- Constructors: `bone_rt_json_null`, `bone_rt_json_bool(b)`,
  `bone_rt_json_int(i)`, `bone_rt_json_float(bits)`,
  `bone_rt_json_string(s)`, `bone_rt_json_array(vec_of_nodes)`,
  `bone_rt_json_object(map)`.

### Time / random

- `bone_rt_time_now_ms()` — epoch milliseconds (UTC clock).
- `bone_rt_sleep_ms(ms)` — ms <= 0 is a no-op.
- `bone_rt_time_format(ms)` — `"YYYY-MM-DD HH:MM:SS"` in UTC
  (civil-date algorithm; negative ms works, years outside 0000..9999
  print signed/wider).
- `bone_rt_random_seed(seed)` — seed 0 re-arms system seeding
  (`getrandom` on Linux; time+pid on Windows). Non-zero seeds are
  deterministic across platforms.
- `bone_rt_random_next()` — xorshift64*:
  `x ^= x>>12; x ^= x<<25; x ^= x>>27; return x * 2685821657736338717`.
  Fast PRNG, **not** cryptographically secure.
- `bone_rt_random_range(lo, hi)` — uniform in `[lo, hi)` via rejection
  sampling; empty range panics.

### Math

`bone_rt_math_sqrt`, `bone_rt_math_pow`, `bone_rt_math_sin`,
`bone_rt_math_cos`, `bone_rt_math_tan`, `bone_rt_math_floor`,
`bone_rt_math_ceil`, `bone_rt_math_round` (half away from zero),
`bone_rt_math_exp`, `bone_rt_math_log` (natural). All take/return
Float bit patterns. No libm: polynomial/range-reduction
implementations. sqrt/floor/ceil/round are exact; the rest are about
1e-12 relative or better for ordinary arguments (measured worst
8.3e-14 over a mixed test set including x=1e10). sin/cos/tan reduction
loses accuracy for huge arguments (|x| >> 1e6). `pow` uses exact
binary exponentiation for integer exponents (correct sign for negative
bases), `pow(x, 0) == 1` and `pow(1, y) == 1` even with NaN, matching
C. fabs is a bit mask in the compiler, not a runtime call.

### Environment

`bone_rt_getenv(name, found_ptr)` — value string, or `""` with
found = 0. Linux reads the envp captured by `_start`; Windows uses
`GetEnvironmentVariableA`. Windows limitation: without `GetLastError`
(not in the allowed import list) an existing-but-empty variable looks
the same as a missing one (found = 0).

## Verification

```sh
clang --target=x86_64-unknown-linux-gnu -ffreestanding -nostdlib \
      -fno-stack-protector -O2 -c bone_runtime.c -o bone_runtime.o
clang --target=x86_64-unknown-linux-gnu -ffreestanding -nostdlib \
      -fno-stack-protector -O2 -c test_main.c -o test_main.o
ld.lld -pie --no-dynamic-linker bone_runtime.o test_main.o -o bone_rt_test
printf 'hello line\nrest\n' | BONE_RT_TEST_ENV=hello \
    BONE_RT_TEST_STDIN=1 ./bone_rt_test arg1 "arg 2"
# checks: 203, failures: 0 / ALL PASS, exit 0
# (includes an RSS-drop check proving a freed 64 MiB block returns
# to the OS; that one check is skipped where /proc is unavailable)
```

`test_main.c` defines only `bone_main_args` (no `bone_main`), which
also proves the weak-default linking. The 203 checks include
word-at-a-time memory functions at every size 0..200 and overlapping
`memmove` shifts, sort patterns (random/duplicates/sorted/reverse/
all-equal/organ-pipe/sawtooth) × sizes 0..50000 verified sorted and
a permutation of the input, float NaN/inf placement, vec/map
capacity+reserve semantics, and 20k long-prefix string-key churn.
The runtime was additionally stress-checked outside the repo: 200k
random double bit patterns round-trip through `float_to_string` +
`parse_float` with zero mismatches, parse results match a reference
implementation bit-for-bit on boundary cases (max double, min
subnormal, halfway values), sort fuzzed against a reference sort
(3000 arrays) and map fuzzed against a linear model (400k ops,
int + string keys) with zero failures, and panic paths print the
documented format with exit code 101. Under Wine the RSS-drop check
fails on both old and new runtimes (Wine does not return the pages
the way `/proc` reports them); the other checks passed there at the
time of that run, and the full set passed natively and under QEMU
aarch64. (Counts have since grown to 203; the native Linux x86_64
203/203 run was re-verified for `docs/AUDIT-v0.3.0.md`, the Wine/QEMU
smoke runs were not rerun in that audit.)
