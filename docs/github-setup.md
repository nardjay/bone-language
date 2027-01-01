# GitHub setup kit — owner steps

The automation connector cannot set repo metadata, create releases, or
push workflow files (403). These are the exact values to paste in the
GitHub web UI. Repo: https://github.com/nardjay/bone-language

## 1. Repository description + topics

Repo page → gear icon next to **About** (right sidebar).

Description (paste exactly):

```text
Bone — a serious general-purpose programming language (early alpha). Indent syntax, direct to native machine code via Cranelift. Fast, madaya (low-level trick power), killer security, easy for humans and AI.
```

Website: leave blank.

Topics (add one by one, press Enter after each):

```text
compiler
cranelift
rust
programming-language
aot
native-code
```

Then **Save changes**.

## 2. Add the CI workflow file

This makes GitHub run `cargo test` + the Windows (Wine) and ARM64
(QEMU) runtime checks on every push. The file already exists in the
local repo at `.github/workflows/ci.yml`; it just has to be created
once through the web UI.

1. Open https://github.com/nardjay/bone-language
2. Click **Add file** → **Create new file**.
3. In the filename box, type exactly:

   ```text
   .github/workflows/ci.yml
   ```

   (Typing the slashes creates the folders automatically.)
4. Paste the full contents of the local `.github/workflows/ci.yml`
   into the editor.
5. Click **Commit changes…** → **Commit changes**.
6. Open the **Actions** tab. A run named **CI** should start.
   Green check = tests + Wine + QEMU checks passed on GitHub.

Note: the loader command in the workflow is `wine`, not `wine64`
(Ubuntu's `wine64` package ships no `wine64` command). The local file
already has this fix — paste it as-is, do not "correct" it back.

## 3. Release v0.1.0 (alpha)

Repo page → **Releases** (right sidebar) → **Draft a new release**.

- Tag: `v0.1.0` (choose **Create new tag: v0.1.0 on publish**)
- Target: `main`
- Title:

  ```text
  Bone v0.1.0 — alpha
  ```

- Check **Set as a pre-release**.
- Description (paste exactly):

  ```markdown
  First public alpha of Bone, a serious general-purpose programming
  language aiming to be fast, "madaya" (explicit low-level trick power),
  killer-secure by default, and easy for humans and AI.

  - Style B indent syntax (no braces, no semicolons), `.bone` files
  - Direct to native machine code: lexer → parser → type checker →
    Cranelift → linker → standalone executable. No VM, no interpreter,
    no transpiling.
  - Targets: Linux x86_64 (static PIE, ASLR), Windows x86_64 `.exe`,
    Linux ARM64 (static PIE). Player example verified running natively
    on Linux, under Wine for Windows, and under QEMU for ARM64.
  - Structs/enums/traits/generics/closures, Option/Result + `?`,
    modules with per-module function + type namespacing, macros,
    comptime subset, unsafe/raw pointers/FFI, stdlib (math, string,
    list, map, file, JSON, time, random, test, sys).
  - Runtime safety checks (overflow, bounds, division, cast) panic with
    file:line, exit 101. Stack-depth guard instead of segfault.

  Honest alpha limits: `asm!` is `asm!("nop")`-only, comptime is a
  subset, macros are expression-only, static trait dispatch only, no
  borrow checker/async/threads/networking/package manager yet, real
  Windows/ARM64 hardware not yet tested.

  Requires a computer with `clang` + `lld` on PATH to link executables.
  The compiler binary is Linux x86_64.
  ```

- Attach `Bone-v0.1.0-alpha.zip` if you have it (drag into the
  **Attach binaries** box), then **Publish release**.

## After these steps

- CI badge/runs appear under the **Actions** tab; a red run means a
  real failure to look at, not a setup problem.
- Remaining known naming risk: an older "Bone Lisp" exists, so
  publishing/selling simply as "Bone" may conflict later. Personal
  use is fine; distinct branding is a future decision.
