# Bone benchmarks — results

Small, honest, reproducible benchmarks: the same task written idiomatically
in Bone, Rust, C, Go, and Python, outputs verified identical across all
languages per task. Sources are in `benchmarks/<task>/` (one `main.*` per
language), the runner is `run.py`, and the raw numbers are in
`results.json`. No benchmark-specific special-casing in the compiler or
runtime; these are general optimizations measured on general programs.

There is also a Bone-only async/net micro-benchmark set
(`async_net.py` + `async_net/*.bone`, raw numbers in
`async_net_results.json`). Those numbers have **no competitor
comparison** — they exist so async/channel/TCP/HTTP costs are measured
and regressions are visible, not to claim Bone beats anyone there.

## How to reproduce

```sh
# from the repository root: build the compiler first (see ../README.md)
cargo build --release && cp target/release/bone ./bone
cd benchmarks
python3 run.py        # builds into bin/, verifies outputs, writes results.json
python3 async_net.py  # Bone-only async/net, writes async_net_results.json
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
`async_net.py` uses one warmup + median of 15 runs, startup included, and
each program verifies its own result before printing it.

## Current results (v0.3.0-alpha, 2027-01-01)

Machine: AMD EPYC 9D25 126-Core Processor, 4 cores visible,
Linux-7.0.0-58-generic-x86_64-with-glibc2.39. Versions: `bone 0.3.0-alpha` |
rustc 1.101.0 (4fe83d837 2026-12-22) | Ubuntu clang 23.1.8 | go1.22.2 |
Python 3.12.3. Run at 2027-01-01 22:40 UTC (see `results.json`).

Load honesty: this is a shared VM and other work was running in
parallel during the rerun session. Four full attempts were made; three
were discarded because load spikes (1-minute load average up to 6.45 on
4 visible cores) visibly inflated medians for every language, Python
included. The published run is the remaining attempt, taken as load was
declining (load average [2.50, 3.73, 2.76] before, [1.60, 2.97, 2.61]
after — those averages still include the earlier spikes). Its
median/min pairs are tight (e.g. Bone fib 141.8/139.6 ms, sort
168.0/165.3 ms) and the numbers line up with the idle v0.2.1-alpha run
below, but it was not a perfectly idle machine: rerun `run.py` on idle
hardware before quoting these as precise.

Median milliseconds (lower is better; min and run counts in `results.json`):

| Task | Bone | Rust | C | Go | Python |
|---|---:|---:|---:|---:|---:|
| fib | 141.8 | 44.6 | 42.1 | 79.0 | 1593.2 |
| loopsum | 62.3 | 1.4 | 0.9 | 60.0 | 10362.1 |
| sort | 168.0 | 34.6 | 226.5 | 171.2 | 785.9 |
| string | 5.7 | 4.7 | 0.9 | 7.5 | 30.9 |
| hashmap | 315.9 | 453.6 | 196.5 | 447.9 | 518.9 |
| matmul | 69.2 | 14.1 | 14.1 | 24.5 | 3261.6 |
| hello | 0.3 | 1.2 | 0.9 | 1.7 | 25.8 |

### Binary size (hello, bytes)

| Bone | Rust | C | Go |
|---:|---:|---:|---:|
| 131880 | 4600512 | 16056 | 1893841 |

Bone's hello-world is ~132 KB in v0.3.0-alpha (up from 116,792 bytes in
v0.2.1-alpha — the freestanding runtime grew with the async/net/TLS-era
stdlib): still far smaller than Rust (~4.6 MB) and Go (~1.9 MB) here,
larger than C (~16 KB).

### Reading these honestly

Essentially unchanged from v0.2.1-alpha, within run-to-run noise: no
performance claim is made for v0.3.0-alpha, and none is visible.

Wins: fastest startup (hello); hashmap beats Rust, Go, and Python; sort
beats C's `qsort` and roughly ties Go; loopsum roughly ties Go; string
beats Go and Python; everything beats Python by a wide margin except
hashmap, where the margin is smaller.

Losses: fib is ~3.2x Rust, ~3.4x C, and ~1.8x Go; matmul is ~4.9x
Rust/C and ~2.8x Go; sort is ~4.9x Rust; string is now slightly behind
Rust (5.7 vs 4.7 ms, was tied in v0.2.1 — within noise, but not a win);
C wins string and hashmap. Bone is a young Cranelift-based compiler
without LLVM's vectorizer/LICM/closed-form loop optimizations, and it
keeps runtime safety checks (overflow, bounds, call-depth) that C and
release Rust do not — that is the honest gap, and closing it further is
future work, not a claim made today.

## Async/net micro-benchmarks (Bone only, v0.3.0-alpha, 2027-01-01)

Same machine, run 2027-01-01 22:43 UTC, one warmup + median of 15 runs,
process startup included, outputs verified by the programs themselves
(`async_net.py`, sources in `async_net/`, raw data in
`async_net_results.json`). **No other language was measured**; do not
quote these as a comparison.

| Benchmark | Work | Median | Rate | Per unit |
|---|---|---:|---:|---:|
| async spawn+join | 1000 tasks, batches of 100 live | 29.3 ms | 34,177 tasks/s | 29.3 µs/task |
| channel ping-pong | 10,000 round trips main ↔ worker | 125.0 ms | 80,019 round trips/s | 12.5 µs/round trip |
| TCP loopback echo | 1000 round trips × 4096 B each way, 1 connection | 64.3 ms | 15,554 round trips/s, 60.8 MiB/s payload echoed | 64.3 µs/round trip |
| HTTP loopback | 200 sequential `net.http_get`, 1 connection each | 16.0 ms | 12,487 requests/s | 80.1 µs/request |

How to read them:

- Async tasks are thread-per-task (no event loop; at most 511 live at
  once), so spawn+join is measured in batches of 100 live tasks and
  the ~29 µs/task is dominated by OS thread creation/teardown, not by
  a lightweight-task scheduler. That is the honest model, stated in
  `examples/async.bone` too.
- Channel ping-pong is a blocking send/recv pair per round trip
  between two threads, verified value by value.
- TCP/HTTP servers run as async tasks in the same process on
  127.0.0.1 (ephemeral port); loopback only, no network, no TLS.
  TCP throughput counts payload bytes echoed back to the client (the
  same count was sent). HTTP is plain HTTP/1.1 with
  `Connection: close`, small `ok` body, verified per request.
- Load caveat from the main suite applies here too (shared VM,
  load average [1.10, 2.63, 2.51] before this run); median/min pairs
  were tight (e.g. async 29.3/27.5 ms, TCP 64.3/59.1 ms).

## Previous results (v0.2.1-alpha optimization pass)

Machine: AMD EPYC 9D25 126-Core Processor, 4 cores visible,
Linux-7.0.0-58-generic-x86_64-with-glibc2.39, idle during this run.
Versions: rustc 1.101.0 (4fe83d837 2026-12-22) | Ubuntu clang 23.1.8 |
go1.22.2 | Python 3.12.3. The benchmarked Bone build still reported
`bone 0.2.0-alpha`: the run happened just before the version string was
bumped, on the same code that ships as v0.2.1-alpha.

Median milliseconds (lower is better):

| Task | Bone | Rust | C | Go | Python |
|---|---:|---:|---:|---:|---:|
| fib | 142.9 | 45.7 | 42.8 | 79.8 | 1603.2 |
| loopsum | 62.2 | 1.4 | 1.2 | 59.1 | 9723.1 |
| sort | 171.1 | 34.2 | 227.5 | 173.2 | 789.9 |
| string | 5.0 | 5.0 | 1.2 | 8.2 | 31.3 |
| hashmap | 319.6 | 460.7 | 201.1 | 447.8 | 527.0 |
| matmul | 68.9 | 15.6 | 13.6 | 24.6 | 3137.9 |
| hello | 0.3 | 1.2 | 0.9 | 1.7 | 25.6 |

Hello binary size then: Bone 116,792 bytes, Rust 4,600,512, C 16,056,
Go 1,893,825.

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

- One shared VM (4 visible cores), one published run set per version
  (the v0.3.0-alpha session needed four attempts because of parallel
  load; see above). Absolute times will differ on your hardware; rerun
  `run.py` on an idle machine before quoting. Ratios are indicative,
  not precise.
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
- Async/net numbers are Bone-only, loopback/in-process, thread-per-task
  async; they measure Bone's own costs, not a comparison.
