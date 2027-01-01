# Bone for VS Code

Editor support for the [Bone](../../README.md) programming language:
syntax highlighting for Style B (indent blocks, no braces), plus a
language server client that runs `bone lsp` over stdio.

**Status: not published on the VS Code Marketplace.** Install it from
source (below). The `publisher` field in `package.json` is a
placeholder and must be changed to a real publisher id before any
Marketplace release.

## What works

With just the extension (no server): syntax highlighting — keywords,
builtin and user types, strings with `{interpolation}`, raw strings
`r"..."`, char literals, `//` and nested `/* */` comments, numbers,
`#[attributes]`, macro calls `name!(...)` — plus bracket matching,
comment toggling and indent rules.

With `bone lsp` running (needs a bone build that includes the
language server, v0.3+; older builds answer `unknown command 'lsp'`):

- **Diagnostics** from the real Bone lexer/parser/checker as you type,
  including errors in locally imported files.
- **Hover**: signatures for functions/structs/enums/traits/consts/
  macros, field and variant types, local variable types (inferred by
  the checker where it ran cleanly), builtins and `std.*` members.
- **Completion**: keywords, builtins, builtin types, `std` modules and
  their members (`math.` offers only math members), your declarations,
  imported declarations, and locals in scope.
- **Go to definition**: same file, local imports (`greeter.greet`
  jumps into `greeter.bone`), locals and parameters.
- **Outline / breadcrumbs**: functions, structs (with fields), enums
  (with variants), traits, impls, consts, macros, imports.

Honest limits: no formatting, rename, references, or semantic tokens
yet; the checker reports its first error only, so diagnostics show one
error at a time; `bone.toml` package dependencies are not resolved by
the server, so importing a dependency package shows a "cannot find
module" diagnostic in the editor even though `bone check` accepts it.

## Install from source

You need Node.js/npm and VS Code. The extension's one dependency,
[`vscode-languageclient`](https://www.npmjs.com/package/vscode-languageclient),
is declared in `package.json` but not vendored in this repo, so
`npm install` (network access) is required once.

```sh
cd editors/vscode
npm install
```

Then either:

**Option A — development host (quickest):** open this folder in VS
Code and press `F5`. A second VS Code window opens with the extension
loaded; open any `.bone` file there.

**Option B — package a .vsix and install it:**

```sh
npm install -g @vscode/vsce
vsce package            # produces bone-0.1.0.vsix
code --install-extension bone-0.1.0.vsix
```

## Settings

- `bone.serverPath` (default `"bone"`): path to the bone binary. The
  extension runs `<serverPath> lsp`. Point this at your built binary,
  e.g. `/path/to/bone-language/bone`, if `bone` is not on your PATH.
- `bone.trace.server` (`off` | `messages` | `verbose`): LSP traffic
  tracing for debugging the server.

## Files

- `package.json` — language/grammar/configuration contributions.
- `syntaxes/bone.tmLanguage.json` — TextMate grammar (`source.bone`).
- `language-configuration.json` — comments, brackets, indentation.
- `extension.js` — starts/stops the language client.
- Server source: `../../src/lsp.rs` (run it with `bone lsp`).
