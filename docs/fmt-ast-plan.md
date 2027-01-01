# `bone fmt` — AST-based formatter plan (deferred)

Status: **AST rewrite still deferred; line-based formatter hardened
in the review-2 fix pass (finding 6).** Current formatter
(`src/fmt.rs`) is line-based: indent normalization to 4 spaces,
trailing-whitespace trim, comma spacing, sorted top imports,
blank-line collapse, final newline. It cannot fix spacing inside
expressions, wrap long lines, or normalize constructs it does not
parse.

Hardening done instead of the rewrite (fuzz + targeted tests found
real silent-damage bugs, now fixed with regressions):
- A tab inside a string literal was expanded to four spaces,
  changing program output; tabs/commas inside string, char, and
  raw-string literals and both comment kinds are now verbatim.
- Block-comment interiors were re-indented, comma-fixed, and
  blank-collapsed; lines inside a multi-line block comment are now
  left completely untouched.
- `,\t` was not idempotent; comma spacing now consumes tabs too.
- `tests/formatter.rs` gates: idempotence over examples + corpus +
  selfhost sources, literal/comment preservation cases,
  malformed-input idempotence, formatted examples still check, and
  a formatted program runs byte-identically. The fuzz harness
  (`tests/fuzz_robustness.rs`) also asserts fmt idempotence on
  every generated input.

## Why not in this pass

An AST reprint formatter is a rewrite, not a tweak. Doing it safely
needs comment attachment, which the current lexer/parser do not provide:
comments are not tokens in the AST, so a naive AST printer would delete
every comment in user code. That regression risk is worse than the
current documented limit.

## Plan

1. **Trivia capture in the lexer**: emit comment tokens (or attach
   leading/trailing trivia with spans) without changing parse behavior.
2. **Comment attachment in the parser**: attach trivia to the following
   declaration/statement; keep a fallback list for end-of-file comments.
3. **Pretty-printer**: walk the AST with a Wadler-style doc algebra
   (group/nest/line), one official style: 4-space indent, Style B blocks,
   max line width decided once (e.g. 100), deterministic operator
   spacing and parenthesization from AST structure (not source text).
4. **Safety gates before replacing line-based fmt** (idempotence,
   comment/literal preservation, and check/run preservation for the
   current formatter are now covered by `tests/formatter.rs`; an AST
   printer must pass the same gates plus AST equality):
   - Idempotence: `fmt(fmt(x)) == fmt(x)` on all examples + test corpus.
   - Semantic preservation: `bone check` + run output identical pre/post
     fmt for every example; AST equality ignoring spans/trivia.
   - Comment preservation: every comment in input appears in output.
   - Keep `--check` behavior and exit codes unchanged.
5. Ship behind the same CLI; keep the line-based formatter until the
   gates above pass on the full corpus, then remove it.

Estimated size: lexer trivia + parser attachment + printer is a
multi-hundred-line change with its own audit; schedule as its own pass,
ideally before self-hosting Stage 1 so Bone-in-Bone code is formatted
by the real formatter.
