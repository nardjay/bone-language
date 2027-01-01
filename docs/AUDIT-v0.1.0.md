# Bone v0.1.0 (alpha) — Audit Before Release

Historical note: this audit was originally prepared for a release briefly
labeled "v1.0"; the project was relabeled v0.1.0 alpha to match its actual
maturity, and this file was renamed/retitled to match. Findings below are
unchanged.

Update note (later than this audit): the "UNVERIFIED execution (no
qemu/Wine)" statements below describe this audit's build environment at
the time. Since then, Windows x86_64 has been executed locally under
Wine only and Linux ARM64 locally under QEMU only; neither is verified
on physical hardware, and GitHub CI is implemented locally only — not
committed to GitHub and never executed there. Current status lives in
the verification matrix in `../README.md`; the findings below are kept
unchanged as the historical record. (Later still, v0.3.0-alpha added
TLS/https on Linux, async/await, and `bone lsp` — see `../CHANGELOG.md`;
statements below that those do not exist describe v0.1.0.)

Method: every finding below was confirmed with a failing program/test first,
fixed, then rechecked. No invented issues. Verification labels:
VERIFIED = evidence observed in this build; UNVERIFIED = not run here.

## Confirmed bugs found and fixed during the build

1. **Indent/newline token order** — lexer emitted `Indent` before the pending
   `Newline`, so every indented block failed to parse
   (`expected an expression, found an indented block`). Fixed in lexer;
   hello world then ran natively. VERIFIED.
2. **Bool i8 vs i64 slot** — Cranelift `icmp`/`fcmp` return i8; Bone values
   are i64 slots. Closure returning `s > 40` and match on strings failed
   verifier. Fixed with central icmp/fcmp/brif/select conversion helpers.
   VERIFIED (sorting + calculator examples run).
3. **Enum variant call parsed as method** — `Event.Damage(35)` reported
   `unknown name 'Event'`. Checker now resolves enum variants in method-call
   position; codegen emits the variant constructor. VERIFIED (player example).
4. **Module call evaluated receiver** — `greeter.greet(...)` tried to load
   variable `greeter` in codegen. Fixed: module receivers are not evaluated.
   VERIFIED (modules_main example).
5. **Address-taken locals** — `ptr_mut_of(hp)` wrote to a stack copy, `hp`
   stayed 100. Locals whose address is taken now live in stack slots.
   VERIFIED (madaya example prints 9999).
6. **Match expression newline** — `let x = match ...:` followed by a statement
   demanded a newline after `Dedent`. Parser accepts dedent as line end.
   VERIFIED (calculator example).
7. **Escaped quotes in interpolation** — `"{doc.get(\"name\")}"` failed with
   unterminated interpolation. Lexer now treats `\"` inside interpolation as
   an inner string delimiter. VERIFIED (json_demo example).
8. **ARM64 backend disabled, then relocation panic** — Cranelift `arm64`
   feature was off; after enabling, `cranelift-object` panicked on
   `Aarch64AdrPrelPgHi21` in non-PIC mode. ARM64 now compiles as PIC.
   VERIFIED (aarch64 ELF built, disassembly sane; not executed — no qemu).
9. **`and`/`or`/`not` not parsed** — checker/codegen supported them, parser
   did not. Added to parser mapping to `&&`/`||`/`!`. VERIFIED.
10. **Comptime expression missing** — `let x = comptime:` was a parse error;
    only statement form existed. Added `ExprKind::Comptime` through parser,
    checker (const-evaluated), and codegen. VERIFIED (features program).
11. **Array type semicolon** — `[Int; 3]` hit the no-semicolons lexer rule.
    Semicolon now allowed only inside square brackets. VERIFIED.
12. **Labeled for/while loops** — only `loop label:` worked; `for ... outer:`
    failed. Labels added to for/while/while-let in AST, parser, checker, and
    codegen. VERIFIED (edges program, found=206).
13. **Private module function callable** — `greeter.secret()` passed check
    despite missing `pub`. Visibility now enforced on module-qualified calls.
    VERIFIED (error E3115; integration test).
14. **let-else with panic** — `let Some(v) = o else: panic(...)` was rejected
    as non-diverging. `panic`/`exit` now count as diverging. VERIFIED.
15. **Missing Map.get_or / array len** — documented-style methods were absent;
    added to checker signatures + codegen. VERIFIED.
16. **String iteration codepoints** — runtime `str_char_at` is codepoint
    indexed while `str_len` is bytes; iteration/chars now split per codepoint
    with an empty-string guard. VERIFIED (`"héllo"` counts 5).
17. **Args included program name** — runtime passes full argv; compiler entry
    wrapper now slices it off so Bone `args` excludes the program name.
    VERIFIED (integration test).
18. **Compiler warnings** — 11 warnings cleaned to 0 (dead code marked,
    unused code removed). VERIFIED (`cargo build` warning count 0).

## Runtime audit (child build, integrated)

- Freestanding C runtime, no libc: `../runtime/bone_runtime.c` (3,502 lines).
- 129-check smoke test: ALL PASS on Linux x86_64 (run), including exact
  float round-trip (199,902 random doubles, 0 mismatches), sort stress
  (50k ints), map churn (20k cycles), panic paths exit 101.
- Windows object imports exactly 14 kernel32 functions; Linux objects have
  zero undefined symbols. VERIFIED by symbol audit.
- ARM64/Windows runtime binaries link-verified only. UNVERIFIED execution
  (no qemu/Wine on this machine).

## Safety checks verified by running programs

- Integer overflow → `panic: integer overflow in + at overflow.bone:3`, exit 101
- Index out of bounds → panic with index/length, exit 101
- Division by zero → panic with file:line, exit 101
- Out-of-range cast `300 as U8` → panic, exit 101
- Compile errors: immutable assign, unknown name, type mismatch,
  non-exhaustive match (names missing variant), tab, semicolon,
  unsafe-required, null, wrong arg count, chained comparison, unsupported
  asm — all with file:line:column, code, and hint. VERIFIED.

## Recheck after fixes

- `cargo test`: **86 passed, 0 failed** (15 unit + 71 integration).
  Integration tests compile real .bone programs to native code and assert
  stdout/exit codes, error messages, fmt idempotence, CLI commands, module
  privacy, circular imports, and cross-target artifact magic/architecture.
- All 9 examples run (text_game interactive via stdin).
- All `../LANGUAGE.md` code blocks extracted and run: pass (module pair and
  #[test] block verified via their documented routes).
- Release binary smoke: player, features (ALL FEATURES PASS), edges
  (EDGES PASS) run with the release `bone` binary.
- Cross-target (release): player.bone → Linux ELF x86-64 57,624 B (runs,
  `Elon is strong: HP 75 level 2`), Windows PE32+ x86-64 60,928 B
  (kernel32.dll only), ARM64 ELF aarch64 49,032 B (disassembly sane).
  Windows/ARM64 execution UNVERIFIED here.

## Known limits (not bugs; documented in `../FEATURES.md` / `../LANGUAGE.md`)

asm! nop-only subset; comptime subset; expression macros only; static trait
dispatch; shared module namespace; line-based formatter; closure capture by
value; hash-order map iteration; allocator never returns chunks to OS;
deep recursion can overflow stack; Linux non-PIE; no borrow checker,
async, threads, networking, package manager, or language server in this alpha.
