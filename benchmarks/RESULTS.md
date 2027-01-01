# Bone benchmarks — results

Small, honest, reproducible benchmarks: the same task written idiomatically
in Bone, Rust, C, Go, and Python, outputs verified identical across all
languages per task. Sources are in `benchmarks/<task>/` (one `main.*` per
language), the runner is `run.py`, and the raw numbers are in
`results.json`. No benchmark-specific special-casing in the compiler or
runtime; these are general optimizations measured on general programs.

## How to reproduce

```sh
# from the repository root: build the compiler first (see ../README.md)
cargo build --release && cp target/release/bone ./bone
cd benchmarks
python3 run.py        # builds into bin/, verifies outputs, writes results.json
```

`run.py` finds the Bone compiler via the `BONE` environment variable if set,
otherwise `../bone` relative to this `benchmarks/` directory (i.e. the
repository root). It also needs `rustc`, `clang`, `go`, and `python3` on
PATH. Bone programs are built with `bone build --release` (since
v0.2.1-alpha optimized is the default for `bone build`/`run`/`test` anyway;
`--debug` opts into unoptimized codegen), Rust with
`rustc -O -C panic=abort`, C with `clang -O2`, Go with default `go build`.

Method: one warmup run, then the median of 10 timed runs per task/language
(hello: 50 runs; Python fib/loopsum/matmul: 3 runs, because it is orders of
magnitude slower there). Process startup is included in every timing.

## Current results (v0.2.1-alpha optimization pass)

Machine: AMD EPYC 9D25 126-Core Processor, 4 cores visible,
Linux-7.0.0-58-generic-x86_64-with-glibc2.39, idle during this run.
Versions: rustc 1.101.0 (4fe83d837 2026-12-22) | Ubuntu clang 23.1.8 |
go1.22.2 | Python 3.12.3. The benchmarked Bone build still reported
`bone 0.2.0-alpha` (see `results.json`): the run happened just before the
version string was bumped, on the same code that ships as v0.2.1-alpha.

Median milliseconds (lower is better; min and run counts in `results.json`):

| Task | Bone | Rust | C | Go | Python |
|---|---:|---:|---:|---:|---:|
| fib | 142.9 | 45.7 | 42.8 | 79.8 | 1603.2 |
| loopsum | 62.2 | 1.4 | 1.2 | 59.1 | 9723.1 |
| sort | 171.1 | 34.2 | 227.5 | 173.2 | 789.9 |
| string | 5.0 | 5.0 | 1.2 | 8.2 | 31.3 |
| hashmap | 319.6 | 460.7 | 201.1 | 447.8 | 527.0 |
| matmul | 68.9 | 15.6 | 13.6 | 24.6 | 3137.9 |
| hello | 0.3 | 1.2 | 0.9 | 1.7 | 25.6 |

### Binary size (hello, bytes)

| Bone | Rust | C | Go |
|---:|---:|---:|---:|
| 116792 | 4600512 | 16056 | 1893825 |

Bone's hello-world is ~117 KB: far smaller than Rust (~4.6 MB) and Go
(~1.9 MB) here, larger than C (~16 KB). (Earlier docs said ~50–60 KB; that
was the pre-v0.2 runtime. The measured v0.2.1-alpha number is 116,792
bytes, and the docs now say so.)

### Reading these honestly

Wins: fastest startup (hello); hashmap beats Rust, Go, and Python; sort
beats C's `qsort` and roughly ties Go; string ties Rust and beats Go and
Python; everything beats Python by a wide margin except hashmap, where the
margin is smaller.

Losses: fib is ~3.1x Rust/C and ~1.8x Go; matmul is ~4.4x Rust, ~5.1x C,
and ~2.8x Go; sort is ~5x Rust; C wins string and hashmap. Bone is a young
Cranelift-based compiler without LLVM's vectorizer/LICM/closed-form loop
optimizations, and it keeps runtime safety checks (overflow, bounds,
call-depth) that C and release Rust do not — that is the honest gap, and
closing it further is future work, not a claim made today.

## Before the optimization pass (for context, not directly comparable)

The pre-optimization run below was measured **under concurrent load** on the
same shared VM, so its absolute times are inflated for every language (note
Rust fib at 109.1 ms there vs 45.7 ms idle). **Absolute before/after times
are therefore NOT directly comparable** and no speedup factor should be
computed from them, and cross-run ratio comparisons are tainted for the
same reason (load does not slow every language evenly). The signal is the
ratios *within* each run — above all within the idle current run: Bone is
competitive with Go on loopsum/sort, ahead of Go/Rust/Python on hashmap,
fastest at startup, and still clearly behind Rust/C on fib/matmul/sort.

Median milliseconds, pre-optimization, under concurrent load:

| Task | Bone | Rust | C | Go | Python |
|---|---:|---:|---:|---:|---:|
| fib | 194.9 | 109.1 | 140.6 | 408.6 | 5421.0 |
| loopsum | 304.0 | 4.3 | 4.5 | 192.7 | 37012.9 |
| sort | 329.3 | 81.6 | 396.4 | 266.2 | 1622.0 |
| string | 10.2 | 5.0 | 0.9 | 8.6 | 35.0 |
| hashmap | 633.9 | 690.7 | 338.3 | 707.1 | 507.1 |
| matmul | 135.5 | 15.1 | 16.6 | 24.9 | 2986.6 |
| hello | 0.4 | 1.2 | 1.1 | 2.1 | 30.2 |

Hello binary size then: Bone 59,576 bytes (pre-v0.2 runtime), Rust
4,600,512, C 16,056, Go 1,893,825.

## What changed in v0.2.1-alpha (general optimizations, safety unchanged)

- `bone build` / `run` / `test` are optimized by default (Cranelift
  `opt_level=speed`); `--debug` selects unoptimized codegen
  (`opt_level=none`), `--release` is still accepted.
- Call-depth guard: elided where recursion is provably bounded, and the
  remaining counter is inlined; the 10,000-depth clean panic still fires.
  (A stack-pointer limit check was evaluated and is not feasible in
  Cranelift today — documented, not faked.)
- Integer overflow checks branch directly on the overflow flag, and are
  elided only where interval analysis proves the operation cannot
  overflow. Unproven overflow still panics with file:line, exit 101.
- Vec `get`/`set`/`push` have inline fast paths, with bounds checks
  elided only in loops where the index is proven in range; out-of-bounds
  access still panics. New `Vec.with_capacity(n)` (also
  `list.with_capacity`), `vec.reserve(n)`, and `vec.capacity()`; the
  runtime also gained map reserve/with-capacity support.
- Small single-expression functions are inlined in optimized builds.
- Runtime: introsort with inline comparison and insertion sort for small
  runs; single-allocation string join/replace/concat; wyhash-style map
  hashing with cached hashes; word-at-a-time memory copy/set.
  Note: the map hash uses a **fixed seed**, so it is fast but **not**
  hash-flooding (DoS) resistant the way Rust's SipHash is — do not expose
  Bone maps to attacker-controlled keys expecting DoS resistance.

Safety semantics are unchanged: overflow, bounds, division-by-zero, cast,
shift, and call-depth panics all still fire (covered by tests).

## Caveats

- One shared VM (4 visible cores), one run set. Absolute times will differ
  on your hardware; rerun `run.py` on an idle machine before quoting.
  Ratios are indicative, not precise.
- loopsum: Rust/C (LLVM) optimize the loop to a closed-form/vectorized
  result (~1 ms); Bone and Go execute the iterations (Bone with overflow
  checks) — not like-for-like work, shown because it is the honest result
  of the same source-level program.
- Bone does overflow + bounds + call-depth checks that C and release Rust
  do not (Go does some); that safety costs time.
- C hashmap is a hand-written open-addressing table (C has no standard
  hash map); C string is manual `memcpy` into a preallocated buffer.
- Rust `HashMap` uses SipHash (DoS-resistant, slower); Bone's map hash is
  wyhash-style with a fixed seed (faster, not DoS-resistant); Python's
  dict is highly optimized.
- Sort includes data generation (LCG + push/append) for every language.
- Python timings include interpreter startup; hello shows that cost
  directly.
