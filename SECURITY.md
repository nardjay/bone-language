# Security Policy

Bone is **v0.3.0-alpha**, an early-alpha experimental compiler. It has
had **no independent security audit and no fuzzing campaign** yet. Its
design goal is stated precisely as **memory safety by default, with
explicit unsafe escape hatches** (`unsafe:` blocks, raw pointers,
`asm!`, `extern "C"` FFI — all visible in code and listable via
`bone audit`). That is a goal backed by runtime checks (bounds,
integer overflow, division by zero, cast range, recursion-depth guard),
not a proven guarantee. Do not rely on Bone for security-critical
software at this stage.

## Supported versions

| Version | Supported |
|---|---|
| v0.3.0-alpha (current) | Yes — fixes land on the main branch |
| Anything older / pre-alpha | No |

Only the current alpha is supported. There are no backported security
fixes for older snapshots; update to the latest main-branch build.

## Reporting a vulnerability

Please report suspected security issues — for example, safe Bone code
(no `unsafe:`) that can read/write out of bounds, crash the compiler
with a crafted source file, or produce an executable that violates the
documented safety checks — through one of these routes, in order:

1. **GitHub private vulnerability reporting / security advisory**, if
   enabled on the repository (repo page → **Security** tab →
   **Report a vulnerability**). This is the preferred route because the
   details stay private until a fix exists.
2. If that is not enabled, **open a GitHub issue** at
   <https://github.com/nardjay/bone-language/issues> saying only that
   you have a security report and how to contact you — **without
   exploit details, proof-of-concept code, or crash inputs** in the
   public issue. Details are exchanged privately from there.

Please include, in the private report: the Bone version/commit, your
platform and build target, a minimal `.bone` repro (or compiler input),
what you expected, and what actually happened. Confirmed, reproducible
reports get fixed first; a regression test is added for every confirmed
issue.

## Scope notes

- Bugs reachable only through explicit `unsafe:` code doing what unsafe
  code is documented to allow (raw pointer dereference, FFI) are
  generally not vulnerabilities — unsafe means the programmer takes
  responsibility. Unsafe code breaking *safe* code's guarantees, or
  safe code reaching unsafe behavior without an `unsafe:` block, is in
  scope.
- TLS/https (`std.net` `http_get`/`http_post` with `https://`) is
  Linux-only and delegates to the system `openssl` command
  (OpenSSL >= 1.1.1, e.g. `/usr/bin/openssl`; libssl alone is not
  enough), spawning one process per request. Certificate + hostname
  verification is always on — system CA store by default, or the PEM
  bundle in `BONE_CA_BUNDLE` (else `SSL_CERT_FILE`) — and cannot be
  disabled; TLS >= 1.2. There is no proxy, client-certificate, or
  revocation support, and Windows https returns an `Err` (no TLS
  backend yet) rather than falling back to plain HTTP. Treat the
  system `openssl` binary and CA store as part of your trust base.
- **Concurrency:** there is no borrow checker yet, so safe-looking
  Bone code can still race: mutating a shared `Vec`/`Map`/`String`
  from two `std.thread` threads or two async tasks is a data race
  (undefined behavior) the compiler cannot catch. Channels,
  mutexes, and atomics are the safe sharing paths. This is the
  largest known gap in the memory-safety story; see the
  borrow-checker plan in `docs/production-roadmap.md`.
- `std.random` is a fast deterministic PRNG and is **not**
  cryptographically secure; do not use it for keys, tokens, or secrets.
- Platform verification is limited (Windows under Wine locally only,
  ARM64 under QEMU locally only, no physical-hardware verification, no
  GitHub CI run yet — see the verification matrix in `README.md`), so
  target-specific security behavior on real Windows/ARM64 hardware is
  unverified.
