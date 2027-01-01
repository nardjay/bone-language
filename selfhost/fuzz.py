#!/usr/bin/env python3
"""Fuzz the Bone-written frontend (review finding 8).

Build the frontend first:
    ./bone build selfhost/main.bone -o selfhost/bone-frontend
Then:
    python3 selfhost/fuzz.py [--iterations N] [--seed S]

Deterministic seeded generation: random fragments, mutated/truncated
corpus+example seeds, structured deep nesting, and raw random bytes.
Every input must exit 0 (ok) or 1 (diagnostic) within the timeout —
never a signal, never a runtime panic (101), never a hang. Before
the parser depth guard, deep nesting panicked with the call-depth
limit and a 5000-long field chain effectively hung (cubic checker
path resolution); a literal NUL byte silently truncated the file.
"""
import argparse
import glob
import os
import random
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FRONTEND = os.path.join(ROOT, "selfhost", "bone-frontend")
TIMEOUT = 5

FRAGMENTS = [
    "fn main():\n    ", "let x = ", "println(", ")", "(", "[", "]", "{", "}",
    "if true:\n        ", "else:\n        ", '"str {x} ,"', "'c'", "','",
    'r"raw,"', "// comment,here\n    ", "/* block,comment */ ",
    "/* unterminated", '"unterminated', "1 + 2 * 3", "x.a.b",
    "Vec<Vec<Int>>", "-> Int", ":", ",", ".", "..", "?", "!", "-",
    "9223372036854775807", "1e999", "\t", "    ", "\n", "\x00",
    "import std.math\n", "struct P:\n    x: Int\n", "|x| x + 1",
    "unsafe:\n        ", 'asm!("nop")', "#[test]\n", ";", "@", "é",
]


def load_seeds():
    seeds = []
    for pattern in ("examples/*.bone", "selfhost/corpus/*.bone", "selfhost/*.bone"):
        for path in sorted(glob.glob(os.path.join(ROOT, pattern))):
            with open(path, encoding="utf-8") as f:
                seeds.append(f.read())
    return seeds


def gen_fragments(rng):
    return "".join(rng.choice(FRAGMENTS) for _ in range(rng.randint(1, 40)))


def gen_mutated(rng, seeds):
    chars = list(rng.choice(seeds)[:6000])
    for _ in range(rng.randint(1, 24)):
        if not chars:
            break
        pos = rng.randrange(len(chars))
        op = rng.randrange(4)
        if op == 0:
            chars[pos] = rng.choice('()[]{}"\':,.\n\t\x00x1/*<>')
        elif op == 1:
            chars.insert(pos, rng.choice('("\n x,:'))
        elif op == 2:
            del chars[pos]
        else:
            chars = chars[:pos]
    return "".join(chars)


def gen_deep(rng):
    n = rng.choice([10, 100, 200, 255, 256, 300, 1000, 5000])
    kind = rng.randrange(8)
    if kind == 0:
        return "fn main():\n    println(" + "(" * n + "1" + ")" * n + ")\n"
    if kind == 1:
        return "fn main():\n    println(" + "-" * n + "1)\n"
    if kind == 2:
        return "fn main():\n    println(" + "1+" * n + "1)\n"
    if kind == 3:
        return "fn main():\n    println(x" + ".a" * n + ")\n"
    if kind == 4:
        return "fn main():\n    let x = " + "[" * n + "1" + "]" * n + "\n    println(1)\n"
    if kind == 5:
        m = min(n, 600)
        src = "fn main():\n"
        for i in range(m):
            src += "    " * (i + 1) + "if true:\n"
        return src + "    " * (m + 1) + "println(1)\n"
    if kind == 6:
        return "fn f(x: " + "Vec<" * n + "Int" + ">" * n + "):\n    println(1)\n"
    return "fn main():\n    println(" + "f(" * n + "1" + ")" * n + ")\n"


def gen_bytes(rng):
    return bytes(rng.randrange(256) for _ in range(rng.randrange(512)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--iterations", type=int, default=500)
    ap.add_argument("--seed", type=int, default=20270101)
    args = ap.parse_args()
    if not os.path.exists(FRONTEND):
        print("build the frontend first: ./bone build selfhost/main.bone -o selfhost/bone-frontend")
        return 2
    rng = random.Random(args.seed)
    seeds = load_seeds()
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "fuzz.bone")
        for i in range(args.iterations):
            kind = i % 4
            if kind == 3:
                data = gen_bytes(rng)
            elif kind == 0:
                data = gen_fragments(rng).encode()
            elif kind == 1:
                data = gen_mutated(rng, seeds).encode()
            else:
                data = gen_deep(rng).encode()
            with open(path, "wb") as f:
                f.write(data)
            try:
                r = subprocess.run(
                    [FRONTEND, "check", path],
                    capture_output=True, timeout=TIMEOUT,
                )
            except subprocess.TimeoutExpired:
                failures.append((i, "TIMEOUT", data[:500]))
                continue
            if r.returncode not in (0, 1):
                failures.append((i, r.returncode, data[:500], r.stderr[:300]))
    print(f"{args.iterations} iterations, seed {args.seed}, {len(failures)} failure(s)")
    for failure in failures[:10]:
        print(failure)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
