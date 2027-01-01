# Bone v0.3.0-alpha — our own audit

This is the project auditing itself, in response to an external
static review of v0.3.0-alpha (7.6/10, "strong early-alpha compiler
repository, not production-ready") whose findings F-01…F-12 are
referenced below. **It is not an independent security audit**, and
it does not replace one (see `../SECURITY.md` and
`production-roadmap.md`). Every finding is labeled **confirmed**
(evidence in hand) or **unsure** (read from code, not reproduced);
nothing here is invented to pad the list.

- Scope: README/CHANGELOG/FEATURES/LANGUAGE/SECURITY/CONTRIBUTING,
  `docs/`, `runtime/README.md`, `selfhost/README.md`, and reading
  the TLS transport in `runtime/bone_runtime.c`, async/thread
  runtime limits, `src/lsp.rs`, and `src/package.rs`.
- Machine: Linux x86_64 only (the only natively verified target).
  Windows/ARM64 were **not** rerun for this audit; Wine/QEMU claims
  in the README matrix are earlier local results.
- The full `cargo test` suite was **not** rerun for this audit
  (other work was compiling concurrently); the test *count* was
  verified by listing, below. That is a real limitation of this
  audit, stated plainly.

## What was actually run (verified)

| Check | Command | Result |
|---|---|---|
| Compiler version | `./bone --version` | `bone 0.3.0-alpha` |
| Cargo test count | `cargo test --release -- --list \| grep -c ': test$'` | **234 tests** listed (not run) |
| Player example | `./bone run examples/player.bone` | `Elon is strong: HP 75 level 2`, exit 0 |
| Async example | `./bone run examples/async.bone` | sum of squares 55, `concurrent: true`, spawn/join_all/select/timeout lines as documented, exit 0 |
| Threads example | `./bone run examples/threads.bone` | parallel sum 79999800000, mutex counter 100000, atomic counter 100000, exit 0 |
| Package demo | `./bone run examples/package_demo/app/main.bone` | `Hello, Elon! WELCOME!` / `BONE PACKAGES WORK!`, exit 0 |
| Stage 1 parity | `python3 selfhost/parity.py` | **168/168 comparisons passed across 56 files**, exit 0 |
| C runtime smoke | build `runtime/test_main.c` + `bone_runtime.c`, run with documented env/args | **checks: 203, failures: 0 / ALL PASS**, exit 0 |

Test-count reconciliation (external finding F-03): the three
numbers measure different layers and must not be added together —
**234** cargo compiler tests at v0.3.0, **203** C runtime smoke
checks, **168/168** parity comparisons across 56 files. v0.2.1 had
**201** cargo tests; its changelog entry briefly said 234, which is
the v0.3.0 number, and has been corrected. The coincidence that the
runtime smoke test once also read "201 checks" is exactly how the
confusion started.

## Confirmed findings (fixed in docs in this pass)

1. **Stale LICENSE claim (F-01, low).** `production-roadmap.md` and
   the README said a standalone `LICENSE` file was still missing.
   The GitHub repository root `LICENSE` contains the MIT text and
   `Cargo.toml` declares `license = "MIT"`; the local checkout used
   for this audit simply had not synced the file. Both documents
   now say so accurately, including the local-checkout caveat.
2. **Parity corpus size stale (low).** README/FEATURES/LANGUAGE/
   `selfhost/README.md` said "168/168 … (47 files)" and
   `docs/architecture/compiler-pipeline.md` still said "150/150
   across 47 files". The harness actually reports 168/168 across
   **56 files** (run above). All updated to 56; the historical
   141/141-across-47-files line in the v0.2.0 changelog entry is
   history and was left alone.
3. **Runtime smoke count stale (low).** `runtime/README.md` said
   201 checks; the smoke test now runs **203 checks, 0 failures**
   (run above). Updated, and the Wine/QEMU smoke wording now says
   those runs predate the count growth and were not rerun here.
4. **Runtime README link command broken (medium, docs).** The
   documented `ld.lld -static bone_runtime.o …` fails with
   `undefined symbol: _DYNAMIC` — the runtime is a self-relocating
   static PIE now. The working form, matching `src/main.rs`'s own
   link line, is `ld.lld -pie --no-dynamic-linker …` (verified by
   building and running the smoke test that way). All three Linux
   occurrences in `runtime/README.md` fixed; the CI workflow's new
   smoke step uses the same flags.
5. **Async race warning missing beside async docs (F-06, medium,
   docs).** Thread sections warned that shared `Vec`/`Map`/`String`
   mutation races; the async sections did not, even though tasks
   are threads. Warnings added beside the async material in
   README, LANGUAGE, FEATURES, and SECURITY, and
   `production-roadmap.md` now carries an explicit borrow-checker
   plan (ownership/moves, shared-vs-mutable borrows, Send/Sync-style
   markers at spawn boundaries, `unsafe:` as the only escape) with
   why it is deferred. It remains **not implemented**.

## Confirmed limits (known, documented, not fixed here)

- **No borrow checker (F-06, high).** Shared mutable
  `Vec`/`Map`/`String` across threads/tasks is a data race the
  compiler cannot catch. This is the largest gap between the
  memory-safety goal and the concurrency model.
- **Async is thread-per-task (F-05, medium–high).** The 511 cap is
  real: `RT_MAX_THREADS 512` including main
  (`runtime/bone_runtime.c:732`). No cancellation, no event loop,
  task panic exits the process, `timeout`/`select` losers keep
  running. All documented; none of it is lightweight async.
- **TLS is Linux-only and subprocess-based (F-07, medium).** Read
  of the transport confirms the documented posture and no more:
  absolute-path `openssl` lookup only
  (`runtime/bone_runtime.c:5702`), `-verify_return_error` +
  `-verify_hostname`/`-verify_ip` + SNI + TLS ≥ 1.2
  (`runtime/bone_runtime.c:5934` ff.), child environment scrubbed
  of `LD_`/`OPENSSL_`/`SSL_` prefixes
  (`runtime/bone_runtime.c:5691`), unreadable CA bundle is an
  error rather than a fallback, and Windows https is an honest
  `Err` (`runtime/bone_runtime.c:6071`). No proxy, client
  certificates, revocation, HTTP/2, pooling, or IPv6. The system
  `openssl` binary and CA store are part of the trust base.
- **GitHub CI not operational (F-04, high).** `.github/workflows/
  ci.yml` is local-only; the connector gets 403 on workflow files,
  so only the owner can add it via the web UI
  (`github-setup.md`). This pass improved the local workflow
  (added Stage 0/Stage 1 parity — building the gitignored
  `selfhost/bone-frontend` first — and the native C runtime smoke
  test; YAML parsed and every `run:` block passed `bash -n`), but
  it has still **never executed on GitHub**. No CI claim is made.
- **Platform verification narrow (F-10, medium).** Linux x86_64
  native only; Windows Wine-only, ARM64 QEMU-only, physical
  hardware unverified. Nothing in this audit changes that.
- **No independent audit / fuzzing campaign (F-12, high for
  production).** Local robustness harnesses exist; that is not a
  sustained campaign, and this document is not independent.
- **Benchmarks are v0.2.1 measurements (F-11, low–medium).** They
  do not characterize v0.3 async/https/LSP. Not rerun here.
- **Fixed-seed map hashing.** wyhash-style, fast, not
  hash-flooding resistant (`FEATURES.md`); do not feed Bone maps
  attacker-controlled keys expecting DoS resistance.
- **LSP limits (F-08/F-09, medium).** Hand-written JSON with a
  64 MiB message cap (`src/lsp.rs:49`), nesting cap 200
  (`src/lsp.rs:52`), and `catch_unwind` around message handling
  (`src/lsp.rs:811`) — sensible defenses, read but not
  conformance-tested here. First-diagnostic-only, no package
  dependency resolution, no formatting/rename/references, not on
  the Marketplace: all documented, all still true.
- **No central registry.** Path + git dependencies only;
  `bone.lock` SHA-256 checksums (`src/package.rs:494`,
  `resolve_and_lock` at `src/package.rs:739`) detect drift of a
  resolved dependency, including git-cache tampering in default
  mode, but there is no publishing/auth/yank/advisory story.

## Unsure (read from code, not reproduced — not counted as bugs)

- **Git dependency argument handling (`src/package.rs:442`,
  clone at `src/package.rs:456`).** The manifest-supplied URL and
  rev/tag/branch are passed to `git` as separate argv entries (no
  shell), which is the right shape; but there is no `--` separator
  and no leading-dash validation visible, so a crafted manifest
  value beginning with `-` might be parsed by git as an option.
  Not reproduced in this audit. Recommended hardening for the code
  owners: reject URL/ref values starting with `-` (and non-URL
  schemes you do not intend to support), then add a regression
  test. Treat a `bone.toml` from an untrusted source as untrusted
  input until then.
- **HTTPS redirect downgrade.** `rt_http_redirect_url`
  (`runtime/bone_runtime.c:6443`) accepts an absolute `http://`
  Location from an https response, and 307/308 keep the POST body,
  so a server can redirect a request (and body) from https to
  plain http. Some clients allow this, browsers restrict it; Bone
  does not document the behavior either way. Not reproduced
  against a live server here. Recommended: decide the policy
  (refuse https→http downgrade, or document it loudly) and test it.
- **LSP workspace file access.** `uri_to_path` (`src/lsp.rs:1236`)
  accepts `file://` URIs and the server reads imported files from
  disk; that is normal for a language server run by the editor
  user, and no escape was demonstrated. Listed only so the trust
  boundary (editor-supplied URIs, local user) is explicit.

## Verdict

We agree with the external review's shape: v0.3.0-alpha is a real,
honestly documented early alpha — native pipeline, package
manager, networking with verified-but-limited TLS, thread-per-task
async, an LSP, and a Stage 1 frontend at 168/168 parity — and it is
**not production-ready**. The documentation inaccuracies found
above are fixed; the structural gaps (borrow checker, operational
CI, native Windows/ARM64 verification, independent audit/fuzzing,
Windows TLS, registry, fresh benchmarks) remain open and are
tracked in `production-roadmap.md`. Next milestone should be
verification and concurrency safety, not more headline features.
