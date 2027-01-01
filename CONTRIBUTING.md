# Contributing to Bone

Bone is **v0.3.0-alpha**: an early-alpha, experimental compiler. Expect
syntax, stdlib, and behavior to change. Contributions are welcome, but
please keep changes small, tested, and honestly documented — this
project's rule is *audit, fix, recheck*, and never claim more than the
evidence shows.

## Build and test

Prerequisites (same as the README): Rust toolchain (`cargo` + `rustc`,
stable), plus `clang` + `ld.lld` on PATH to link executables, and
additionally `lld-link` + `llvm-dlltool` for `--target windows`.

```sh
cargo build --release        # produces target/release/bone
cp target/release/bone ./bone
./bone --version             # bone 0.3.0-alpha

cargo test                   # full compiler test suite
./bone run examples/player.bone
python3 selfhost/parity.py   # Stage 0 vs Stage 1 frontend parity harness
```

Counts at v0.3.0-alpha, by layer (keep them separate in PRs and
release notes — never add them together): 281 compiler tests
(`cargo test --release -- --list | grep -c ': test$'`), 203 C
runtime smoke checks (`runtime/test_main.c`, see `runtime/README.md`),
168/168 Stage 0/Stage 1 parity comparisons across 56 files.
(v0.2.1-alpha had 201 cargo tests.)

Note on verification scope: Linux x86_64 is the only natively verified
target; Windows x86_64 has been executed locally under Wine only and
Linux ARM64 locally under QEMU only, neither on physical hardware, and
GitHub CI is implemented locally only — not committed to GitHub and
never executed there. See the verification matrix in `README.md`
("Platform support and verification") before writing any platform or CI
claim in code, docs, or a pull request.

## Ground rules

1. **Confirmed issues only.** Every bug report, audit finding, and fix
   needs evidence: a failing `.bone` program, a failing test, or
   observed output. Do not invent issues to pad a list, and label
   anything unproven as unproven, not as a bug.
2. **Audit before update, then recheck.** Before changing behavior,
   check what else the change could affect; after the fix, re-run the
   relevant tests (and `cargo test` in full) and confirm the original
   failing case now passes. Add a regression test for every confirmed
   compiler bug you fix.
3. **No faked features.** A feature is implemented and tested, a real
   documented subset, or listed as not-yet in `FEATURES.md`. Never ship
   a stub that pretends to work, and never silently accept input the
   compiler doesn't actually handle — a clear compile error beats a
   wrong executable.
4. **Danger stays visible.** Low-level power ("madaya") only through
   explicit `unsafe:` / `asm!` / `extern "C"` sites that `bone audit`
   can list. Safe code must not gain hidden undefined behavior.
5. **Honest docs.** If you change behavior, update `LANGUAGE.md` /
   `FEATURES.md` in the same change. Keep claims precise: "memory
   safety by default, with explicit unsafe escape hatches", not
   security slogans; parity numbers always with their corpus scope;
   platform/CI wording always matching the README verification matrix.
6. **Formatter safety.** `bone fmt` must never silently damage valid
   source. Formatter changes need idempotence checks (formatting
   formatted code changes nothing) and comment/literal preservation
   tests.

## Making a change

1. Open an issue first for anything larger than a small fix, describing
   the confirmed problem (with a repro program) or the proposed feature
   and which documented subset/not-yet item it touches.
2. Keep the change scoped: one fix or feature per pull request.
3. Include tests. Integration tests compile real `.bone` programs to
   native code and assert stdout/exit codes; follow the existing tests
   in `tests/` as the pattern.
4. Run `cargo test` and, if you touched the frontend or checker,
   `python3 selfhost/parity.py`. State in the PR exactly what you ran
   and on what platform — do not claim Windows/ARM64/CI verification
   you did not actually perform (Wine/QEMU locally is fine to report,
   labeled as such).
5. Update `CHANGELOG.md` for user-visible changes.

## Where things live

- `src/` — Stage 0 compiler (Rust): lexer, parser, checker, Cranelift
  codegen, CLI.
- `runtime/` — freestanding C runtime linked into every executable
  (see `runtime/README.md` and `docs/architecture/runtime-abi.md`).
- `selfhost/` — Stage 1 frontend written in Bone (see
  `selfhost/README.md`); codegen is not self-hosted yet.
- `examples/` — runnable example programs (incl. `https_client`,
  `async`, `async_server`).
- `editors/vscode/` — VS Code extension (not on the Marketplace;
  `npm install` needed) talking to `bone lsp` over stdio.
- `tests/` — compiler test suite.
- `docs/` — design spec, syntax law, architecture docs, audits.

Security issues: do not open a public issue with exploit details — see
`SECURITY.md`.
