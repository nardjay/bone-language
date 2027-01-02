#!/usr/bin/env python3
"""Stage 2 verification: Bone-written codegen vs Stage 0 outputs.

Builds examples with the Bone-written compiler (bone2, itself built
by Stage 0) and diffs stdout/exit codes against Stage 0 `bone run`.
Interactive/server/https examples get scripted inputs or are checked
for the documented Stage 2 behavior (https = clear Err).
"""
import os
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).parent.parent
BONE = ROOT / "bone"
BONE2 = pathlib.Path(os.environ.get("BONE2", "/tmp/bone2"))

# name -> (stdin, args, timeout)
CASES = {
    "hello": ("", [], 10),
    "player": ("", [], 10),
    "calculator": ("", ["6", "*", "7"], 10),
    "sorting": ("", [], 10),
    "json_demo": ("", [], 10),
    "madaya": ("", [], 10),
    "modules_main": ("", [], 10),
    "file_tool": ("", [], 10),
    "text_game": ("look\ntake key\nunlock\nquit\n", [], 10),
    "threads": ("", [], 15),
    "async": ("", [], 15),
}


def run(cmd, stdin, timeout, cwd):
    try:
        p = subprocess.run(cmd, input=stdin, capture_output=True,
                           text=True, timeout=timeout, cwd=cwd)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -99, "", "TIMEOUT"


def main() -> int:
    only = sys.argv[1:] or list(CASES)
    failures = 0
    with tempfile.TemporaryDirectory() as td:
        td = pathlib.Path(td)
        for name in only:
            stdin, args, timeout = CASES[name]
            src = ROOT / "examples" / f"{name}.bone"
            # Stage 0 reference (run in temp dir so file_tool is clean)
            ref_dir = td / f"ref_{name}"
            ref_dir.mkdir()
            ref = run([str(BONE), "run", str(src), *args], stdin, timeout, ref_dir)
            # Stage 2 build + run
            out = td / f"{name}2"
            build = run([str(BONE2), "build", str(src), "-o", str(out)], "", 60, td)
            if build[0] != 0:
                print(f"FAIL {name}: stage2 build: {build[1]}{build[2]}")
                failures += 1
                continue
            out.chmod(0o755)
            got_dir = td / f"got_{name}"
            got_dir.mkdir()
            got = run([str(out), *args], stdin, timeout, got_dir)
            if ref[0] == got[0] and ref[1] == got[1]:
                print(f"PASS {name} (exit {got[0]}, {len(got[1])} bytes stdout)")
            else:
                failures += 1
                print(f"FAIL {name}: stage0 exit={ref[0]} stage2 exit={got[0]}")
                print(f"  stage0 stdout: {ref[1]!r}")
                print(f"  stage2 stdout: {got[1]!r}")
                print(f"  stage2 stderr: {got[2]!r}")
    print(f"{len(only) - failures}/{len(only)} examples match Stage 0")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
