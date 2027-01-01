#!/usr/bin/env python3
"""Parity harness: Stage 0 (Rust) vs Stage 1 (Bone-written) frontend.

For every corpus file, compares:
  tokens : `bone dump-tokens`        vs `bone-frontend tokens`
  ast    : `bone dump-ast`           vs `bone-frontend ast`
  check  : `bone check --json`        vs `bone-frontend check --json`
           (ok flag must match; on error the first diagnostic line must
           match, error code match is reported but not required)

Corpus: examples/*.bone, selfhost/*.bone (dogfood), selfhost/corpus/*.bone.
Exit code 0 only if every comparison passes.
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ERR_RE = re.compile(r":(\d+):(\d+): error\[(E\d+)\]")


def run(cmd):
    p = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT, timeout=120)
    return p.returncode, p.stdout, p.stderr


def err_signature(code, stdout, stderr):
    """(line, col, code) of first diagnostic, from JSON or text form."""
    text = stdout + stderr
    try:
        data = json.loads(stdout)
        if not data.get("ok", True) and data.get("diagnostics"):
            d = data["diagnostics"][0]
            return d.get("line"), d.get("column"), d.get("code")
    except (ValueError, AttributeError):
        pass
    m = ERR_RE.search(text)
    if m:
        return int(m.group(1)), int(m.group(2)), m.group(3)
    return None


def compare_exact(label, rust, bone):
    """Exact stdout + exit-code parity; error line/col/code on failure."""
    r_code, r_out, r_err = rust
    b_code, b_out, b_err = bone
    if (r_code == 0) != (b_code == 0):
        return f"{label}: exit rust={r_code} bone={b_code} bone_err={b_err.strip()[:200]}"
    if r_code == 0:
        if r_out != b_out:
            r_lines, b_lines = r_out.splitlines(), b_out.splitlines()
            for i, (a, b) in enumerate(zip(r_lines, b_lines)):
                if a != b:
                    return f"{label}: line {i + 1} differs\n  rust: {a[:300]}\n  bone: {b[:300]}"
            return f"{label}: line count rust={len(r_lines)} bone={len(b_lines)}"
        return None
    r_sig, b_sig = err_signature(*rust), err_signature(*bone)
    if r_sig is None or b_sig is None:
        return f"{label}: both failed but no diagnostic parsed rust={r_sig} bone={b_sig}"
    if r_sig[:2] != b_sig[:2]:
        return f"{label}: error position rust={r_sig} bone={b_sig}"
    if r_sig[2] != b_sig[2]:
        return f"{label}: error code rust={r_sig[2]} bone={b_sig[2]} (position matches)"
    return None


def compare_check(rust, bone):
    r_code, r_out, _ = rust
    b_code, b_out, _ = bone
    try:
        r_ok = json.loads(r_out)["ok"]
        b_ok = json.loads(b_out)["ok"]
    except (ValueError, KeyError):
        return f"check: unparseable json rust={r_out[:200]!r} bone={b_out[:200]!r}"
    if r_ok != b_ok or (r_code == 0) != (b_code == 0):
        return f"check: ok rust={r_ok} bone={b_ok} (exit {r_code}/{b_code}) bone={b_out.strip()[:300]}"
    if not r_ok:
        r_sig, b_sig = err_signature(*rust), err_signature(*bone)
        if r_sig and b_sig and r_sig[0] != b_sig[0]:
            return f"check: error line rust={r_sig} bone={b_sig}"
        if r_sig and b_sig and r_sig[2] != b_sig[2]:
            return f"check: error code differs rust={r_sig[2]} bone={b_sig[2]} (line matches)"
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bone", default=str(ROOT / "bone"))
    ap.add_argument("--frontend", default=str(ROOT / "selfhost" / "bone-frontend"))
    ap.add_argument("--only", default="", help="substring filter on file path")
    args = ap.parse_args()

    files = []
    files += sorted((ROOT / "examples").glob("*.bone"))
    files += [p for p in sorted((ROOT / "selfhost").glob("*.bone"))
              if "tmp" not in p.name and "probe" not in p.name]
    files += sorted((ROOT / "selfhost" / "corpus").glob("*.bone"))
    if args.only:
        files = [p for p in files if args.only in str(p)]

    total = passed = 0
    failures = []
    for path in files:
        rel = str(path.relative_to(ROOT))
        checks = [
            ("tokens", compare_exact("tokens",
                run([args.bone, "dump-tokens", rel]),
                run([args.frontend, "tokens", rel]))),
            ("ast", compare_exact("ast",
                run([args.bone, "dump-ast", rel]),
                run([args.frontend, "ast", rel]))),
            ("check", compare_check(
                run([args.bone, "check", "--json", rel]),
                run([args.frontend, "check", "--json", rel]))),
        ]
        for label, problem in checks:
            total += 1
            if problem is None:
                passed += 1
            else:
                failures.append(f"{rel} {problem}")
    for f in failures:
        print("FAIL", f)
    print(f"parity: {passed}/{total} comparisons passed across {len(files)} files")
    return 0 if passed == total else 1


if __name__ == "__main__":
    sys.exit(main())
