# `bone fmt` — AST-based formatter plan (deferred)

Status: **assessed, not implemented in the v0.1.0-alpha review-fix pass.**
Current formatter (`src/fmt.rs`, 132 lines) is line-based: indent
normalization to 4 spaces, trailing-whitespace trim, comma spacing,
sorted top imports, blank-line collapse, final newline. It is
deterministic and idempotent (integration-tested) and preserves comments
and strings, but it cannot fix spacing inside expressions, wrap long
lines, or normalize constructs it does not parse.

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
4. **Safety gates before replacing line-based fmt**:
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
