#!/usr/bin/env python3
"""Bone-only async/net micro-benchmarks (no competitor comparison).

Programs live in async_net/*.bone; each verifies its own result and
prints one number, which this runner checks exactly. Method matches
run.py: build with `bone build --release`, one warmup run, then the
median of timed runs, process startup included in every timing.

  async_spawn_join  1000 async tasks spawned+joined (batches of 100
                    live tasks; Bone is thread-per-task, max 511 live)
  channel_pingpong  10000 channel round trips main <-> worker thread
  tcp_echo          1000 TCP loopback ping-pong round trips, 4096 B
                    payload each way, one connection, in-process server
  http_loopback     200 sequential net.http_get requests against an
                    in-process plain-HTTP server on 127.0.0.1

Writes async_net_results.json next to this file. The Bone compiler is
taken from $BONE, otherwise ../bone relative to this directory.
"""
import datetime, json, os, platform, statistics, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).parent
SRC = ROOT / "async_net"
BIN = ROOT / "bin"
BONE = Path(os.environ["BONE"]) if os.environ.get("BONE") else ROOT.parent / "bone"
if not BONE.exists():
    sys.exit(f"Bone compiler not found at {BONE}. Build it first "
             f"(cargo build --release && cp target/release/bone ./bone "
             f"from the repo root) or set BONE=/path/to/bone.")
BIN.mkdir(exist_ok=True)
RUNS = 15

# name -> (expected stdout, unit count, unit label)
BENCHES = {
    "async_spawn_join": ("50500", 1000, "tasks"),
    "channel_pingpong": ("10000", 10000, "round trips"),
    "tcp_echo": ("4096000", 1000, "round trips"),
    "http_loopback": ("200", 200, "requests"),
}

def version(cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True).stdout.splitlines()[0]
    except Exception:
        return "unavailable"

results = {
    "date_utc": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC"),
    "machine": {
        "cpu": subprocess.run(["grep", "-m1", "model name", "/proc/cpuinfo"],
                              capture_output=True, text=True).stdout.split(":")[-1].strip(),
        "cores_visible": os.cpu_count(), "os": platform.platform(),
        "bone": version([str(BONE), "--version"]),
        "loadavg_before": [round(x, 2) for x in os.getloadavg()],
    },
    "benches": {},
}
for name, (expected, units, unit_label) in BENCHES.items():
    out = BIN / name
    subprocess.run([str(BONE), "build", "--release", str(SRC / f"{name}.bone"), "-o", str(out)],
                   check=True, capture_output=True, text=True)
    times = []
    for i in range(RUNS + 1):  # first = warmup
        t0 = time.perf_counter()
        r = subprocess.run([str(out)], capture_output=True, text=True, timeout=120)
        dt = time.perf_counter() - t0
        assert r.returncode == 0, (name, r.stderr)
        assert r.stdout.strip() == expected, (name, r.stdout, expected)
        if i > 0:
            times.append(dt)
    median, mn = statistics.median(times), min(times)
    entry = {
        "median_s": round(median, 4), "min_s": round(mn, 4), "runs": RUNS,
        "output": expected, "units": units, "unit": unit_label,
        "units_per_s_median": round(units / median),
        "us_per_unit_median": round(median / units * 1e6, 1),
        "binary_bytes": out.stat().st_size,
    }
    if name == "tcp_echo":
        # Payload bytes echoed back to the client (same count was sent).
        entry["payload_mib_per_s_median"] = round(4096000 / median / 1048576, 1)
    results["benches"][name] = entry
    print(f"{name:18} median {median*1000:9.1f} ms  min {mn*1000:9.1f} ms  "
          f"{entry['units_per_s_median']:>9,} {unit_label}/s  "
          f"{entry['us_per_unit_median']:>8.1f} us/{unit_label[:-1]}  out={expected!r}", flush=True)

results["machine"]["loadavg_after"] = [round(x, 2) for x in os.getloadavg()]
(ROOT / "async_net_results.json").write_text(json.dumps(results, indent=2))
print("wrote async_net_results.json")
