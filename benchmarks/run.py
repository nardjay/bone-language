#!/usr/bin/env python3
"""Bone benchmark runner: build all, verify identical output, time median/min.

Layout: this file lives in benchmarks/ inside the Bone repository; task
sources are in benchmarks/benchmarks/<task>/ (main.bone/.rs/.c/.go/.py).
The Bone compiler is taken from the BONE environment variable if set,
otherwise ../bone relative to this directory (the repository root, where
`cargo build --release && cp target/release/bone ./bone` puts it).
Also requires rustc, clang, go, and python3 on PATH.
Writes results.json next to this file; see RESULTS.md for methodology.
"""
import datetime, json, os, platform, statistics, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).parent
BENCH = ROOT / "benchmarks"
BIN = ROOT / "bin"
BONE = Path(os.environ["BONE"]) if os.environ.get("BONE") else ROOT.parent / "bone"
if not BONE.exists():
    sys.exit(f"Bone compiler not found at {BONE}. Build it first "
             f"(cargo build --release && cp target/release/bone ./bone "
             f"from the repo root) or set BONE=/path/to/bone.")
BIN.mkdir(exist_ok=True)
ENV = dict(os.environ, PATH=str(Path.home() / ".cargo/bin") + ":" + os.environ["PATH"])
TASKS = ["fib", "loopsum", "sort", "string", "hashmap", "matmul", "hello"]
LANGS = ["bone", "rust", "c", "go", "python"]
# Python is orders of magnitude slower on compute tasks; fewer runs, stated in results.
RUNS = {("python", t): 3 for t in ["fib", "loopsum", "matmul"]}
RUNS.update({(lang, "hello"): 50 for lang in LANGS})

def build(task, lang):
    src = BENCH / task
    out = BIN / f"{task}-{lang}"
    if lang == "bone":
        # Optimized is the default since v0.2.1-alpha; --release is passed
        # explicitly so older compilers benchmark the same way.
        cmd = [str(BONE), "build", "--release", str(src / "main.bone"), "-o", str(out)]
    elif lang == "rust":
        cmd = ["rustc", "-O", "-C", "panic=abort", str(src / "main.rs"), "-o", str(out)]
    elif lang == "c":
        cmd = ["clang", "-O2", str(src / "main.c"), "-o", str(out)]
    elif lang == "go":
        cmd = ["go", "build", "-o", str(out), str(src / "main.go")]
    else:
        return ["python3", str(src / "main.py")]
    subprocess.run(cmd, check=True, env=ENV, capture_output=True, text=True)
    return [str(out)]

def timed(cmd, runs):
    times, output = [], None
    for i in range(runs + 1):  # first = warmup
        t0 = time.perf_counter()
        r = subprocess.run(cmd, capture_output=True, text=True)
        dt = time.perf_counter() - t0
        assert r.returncode == 0, (cmd, r.stderr)
        output = r.stdout.strip()
        if i > 0:
            times.append(dt)
    return output, statistics.median(times), min(times)

def version(cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, env=ENV).stdout.splitlines()[0]
    except Exception:
        return "unavailable"

results = {"machine": {}, "tasks": {}}
results["date_utc"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
results["machine"] = {
    "loadavg_before": [round(x, 2) for x in os.getloadavg()],
    "cpu": subprocess.run(["grep", "-m1", "model name", "/proc/cpuinfo"],
                          capture_output=True, text=True).stdout.split(":")[-1].strip(),
    "cores_visible": os.cpu_count(), "os": platform.platform(),
    "bone": version([str(BONE), "--version"]),
    "rustc": version(["rustc", "--version"]), "clang": version(["clang", "--version"]),
    "go": version(["go", "version"]), "python": version(["python3", "--version"]),
}
for task in TASKS:
    results["tasks"][task] = {}
    outputs = {}
    for lang in LANGS:
        cmd = build(task, lang)
        runs = RUNS.get((lang, task), 10)
        output, median, mn = timed(cmd, runs)
        outputs[lang] = output
        size = Path(cmd[0]).stat().st_size if lang != "python" else None
        results["tasks"][task][lang] = {
            "median_s": round(median, 4), "min_s": round(mn, 4),
            "runs": runs, "output": output, "binary_bytes": size}
        print(f"{task:8} {lang:7} median {median*1000:9.1f} ms  min {mn*1000:9.1f} ms  out={output!r}", flush=True)
    assert len(set(outputs.values())) == 1, f"OUTPUT MISMATCH {task}: {outputs}"
    print(f"  outputs identical: {outputs['bone']!r}")

results["machine"]["loadavg_after"] = [round(x, 2) for x in os.getloadavg()]
(ROOT / "results.json").write_text(json.dumps(results, indent=2))
print("wrote results.json")
