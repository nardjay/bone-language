# Module namespacing: status and remaining plan

## Implemented: functions are namespaced by module

Duplicate `fn` names in different modules now work. Summary of the change:

- Checker function table is keyed by `(module, name)` (`src/checker.rs`,
  `Checker.functions`); the main module is `""`. A duplicate fn in the
  *same* module is still an error.
- The loader records which module each local import resolved to
  (`DeclKind::Import.resolved`, set in `src/loader.rs`), so the checker can
  map qualifiers and `as` aliases to modules without guessing which
  candidate file matched (`import game.player.Player` vs a real
  `game/player/Player.bone`).
- Unqualified resolution order (`Checker::lookup_fn_in`): caller's own
  module, then the main module (globals), then a unique `pub` fn in another
  module (preserves the old global-namespace call style). Several `pub`
  candidates is an ambiguity error with a qualify-it hint; only private
  candidates is a private error.
- Qualified resolution (`Checker::lookup_qualified_fn_in`): `mod.fn()`,
  nested `game.player.heal()`, import aliases, and fn-as-value
  (`let f = greeter.greet`). The qualifier must actually resolve to a
  module; a wrong qualifier no longer silently calls a same-named fn from
  another module. `pub` is enforced for qualified calls, fn-as-value, and
  comptime/const calls.
- Default argument expressions resolve unqualified names in the callee's
  module; provided arguments resolve in the caller's module
  (`check_args` callee-module parameter). Const/comptime evaluation
  threads the defining module through (`const_eval_in`), including
  qualified comptime calls like `const X: Int = a.with_default()`.
- Std aliases are keyed by importer module; an alias imported by another
  module still leaks as a fallback (old behavior) only when unambiguous
  and no local import claims the qualifier, so a local `math` module wins
  over a leaked `std.math`.
- Symbol mangling is now injective (`FnDecl::mangled` in `src/ast.rs`):
  `bone_fn_q{len}_{escaped_module}_{name}` with `_` escaped as `__` and
  `.` as `_p`. The old `bone_fn_{module}_{name}` collided (module
  `greeter` fn `greet` vs main fn `greeter_greet`; module `a.b` fn `c` vs
  module `a_b` fn `c`). Symbols are internal (`Linkage::Local`), so this
  breaks no ABI.
- Codegen fixes that qualified calls needed: entry point is `fn main` in
  the main module only (an imported module may define `fn main`);
  module-qualified calls in `method_gen` no longer drop the first
  parameter when the fn has 2+ parameters and never evaluate the module
  path as a value; qualified fn-as-value uses the same closure-wrapper
  path as unqualified.
- Generics need no monomorphization changes (single i64-slot body,
  type-level substitution only) and closures use counter symbols, so
  duplicate generic fns and closures inside duplicate fns are covered by
  the same symbol scheme. Tests: `duplicate_fn_names_across_modules`,
  `duplicate_fn_ambiguous_and_private`,
  `nested_modules_aliases_and_ambiguous_qualifier`,
  `module_main_does_not_replace_entry`, `duplicate_fn_defaults_and_comptime`,
  `local_module_shadows_leaked_std_alias` in `tests/integration.rs`.

Known residual limits of the fn implementation:

- Module identity is the dotted path string. Two different files that the
  loader assigns the same module name (e.g. sibling `util.bone` files
  imported relative to different importing files, both becoming module
  `util`) still merge into one namespace. Fixing that needs module
  identity based on canonical path, with per-importer qualifier mapping.
- Macro bodies resolve unqualified fns in the caller's module (no
  hygiene), matching previous behavior. Macros themselves are still
  global (below).
- `import game.player.heal` (item import) loads module `game.player` and
  registers qualifier `player`; it does not bring `heal` into unqualified
  scope beyond the unique-`pub` fallback.

## Implemented: types, traits, and methods are namespaced by module

Duplicate struct/enum/trait names in different modules now work,
including same-name types in the main module and a module. Summary of
the change (following the design below, which is kept as history):

- Canonical type identity is `module::Name` (main module: `::Name`) in
  `Type::Named`; source syntax is `module.Name` / `game.player.Player`
  in annotations, struct literals, impl headers (`impl a.Show for
  b.Point:`), trait bounds (`T: a.Show`), `size_of<a.Header>()`, and
  patterns (`a.Color.Red`). Diagnostics and `to_string` show the
  `module.Name` form, never the canonical form
  (`display_type_name` in `src/ast.rs`).
- Checker tables are keyed by canonical name: `structs`/`enums`/
  `traits`, `trait_impls` by (canonical trait, canonical type),
  `methods` by (canonical type, method). A duplicate type/trait in the
  *same* module is still an error. Impl headers are resolved after all
  decls are collected, so an impl may precede its type.
- Resolution (`resolve_type_in` / `resolve_trait_in`) mirrors fns:
  unqualified = own module, then main module, then a unique `pub`
  candidate; several `pub` candidates is an ambiguity error with a
  qualify hint; only private candidates (or a qualified private type)
  is a private error. Canonicalization (`canon_type_in`) rewrites every
  source type in struct/enum fields, fn/trait/impl/extern signatures,
  let annotations, casts, closure params, and `size_of`/`align_of`
  (the latter via `Annotations.sizeof_types` for codegen layout) in the
  module where it was written. Generic parameters are never rewritten.
- Passing module A's `Point` where module B's `Point` is expected is a
  type error naming both (`expected a.Point, found b.Point`).
  Exhaustiveness is per canonical enum; arms for another module's enum
  are an error, not coverage. Private-field construction from another
  module is now also an error (was a silent privacy hole).
- Method symbols are injective: `bone_method_q{len}_{escaped}_{name}`
  over the canonical type key (`method_symbol` in `src/ast.rs`, same
  escaping as fns plus `:` as `_c`); codegen distinguishes methods from
  qualified fn calls by the `Resolved` variant, not symbol prefix.
  Qualified struct literals (`a.Point(x=1)`) reach codegen as a Method
  expr with `Resolved::StructCtor`. Trait default methods are copied
  per canonical type and checked in the trait's module; generic impls
  (`impl<T> Box<T>`) substitute receiver type arguments at dispatch
  (this also fixed generic-impl methods, which previously failed with
  "unknown type 'T'").
- Tests: `duplicate_struct_names_across_modules`,
  `duplicate_enum_names_across_modules`,
  `duplicate_type_private_and_ambiguous`,
  `duplicate_type_main_module_and_nested`,
  `qualified_impl_and_alias_types`,
  `duplicate_generic_box_across_modules`,
  `duplicate_trait_names_across_modules`,
  `duplicate_macro_const_extern_definitions` in `tests/integration.rs`.

Known residual limits of the type implementation:

- Module identity is still the dotted path string (same residual as
  fns): two files the loader assigns the same module name merge into
  one namespace.
- A constructor path wins over a same-named qualified fn
  (`a.Point(...)` constructs the struct even if module `a` also has
  `fn Point`), mirroring unqualified struct-vs-fn precedence.
- Struct update (`a.Point(x=9, ..base)`) may copy private fields from
  an existing value; naming a private field in a literal is an error.
- Impl-header generic bounds (`impl<T: Show> Box<T>`) are still dropped
  by the parser (pre-existing); fn/method generic bounds are checked.
- Calling a trait method on a generic `T: Show` value is still
  unsupported (pre-existing); the bound itself is checked at call
  sites against the canonical trait.

## Deferred: consts, macros, externs (duplicate overwrite fixed)

Consts and macros still share one global namespace: there is no
`mod.CONST` access and no `mod.macro!(...)` syntax, and cross-module
namespacing for them is deferred. What changed: duplicate definitions
no longer silently overwrite. A duplicate const or macro name — in the
same module or across modules — is now an error
("const 'SHARED' is already defined in module a"). Externs keep the C
symbol as the link name: redeclaring the same symbol with the same
signature is allowed (two modules may both declare a libc fn); a
different signature is an error.

### Why types were not done in the fn pass (blocker evidence, historical)

Type identity was a plain string everywhere, and there was no qualified
type syntax to disambiguate with:

- `Type::Named(String, Vec<Type>)`; unification compared the strings,
  so two modules' `Point` would have been the *same* type, not just a
  table collision.
- The parser's `type_()` accepted a single identifier only —
  `let p: greeter.Point` did not parse. Same for `impl` type names,
  trait names, and generic bounds.
- Checker tables were plain-name keyed (`structs`/`enums`/`traits`,
  `trait_impls`, `methods` by `(type, method)`); duplicate struct/enum
  was rejected at collect; trait/macro/extern inserts overwrote
  silently.
- Method symbols encoded only type+method (`bone_method_{ty}_{name}`),
  and codegen distinguished methods from module fns by that prefix.
  Duplicate type names would have collided symbols even if the checker
  tables were rekeyed.
- `Resolved::StructCtor` / `VariantCtor` carried the plain type name
  into codegen layout/equality/to_string/pattern lookups, all keyed by
  plain name; pattern paths took `path[len-2]` as the enum name,
  ignoring any module prefix.
- Generic parameters are also `Type::Named`, so canonicalizing type
  names must not rewrite generic params or builtin `Range`.

### Design that was followed

Canonicalize type identity internally while keeping source syntax
source-level, mirroring the fn approach:

1. Parser: dotted type paths in `type_()`, `impl` headers, and trait
   bounds, stored as a dotted string.
2. Checker: tables rekeyed by canonical name; `resolve_type_in`
   analogous to `lookup_fn_in`; canonicalization of every source type
   in the module where it was written. Struct/enum field types
   canonicalize in their defining module; fn params/returns in the
   fn's module.
3. Display names via `display_type_name` so diagnostics and
   `to_string` show `module.Name`, not the canonical form.
4. `Resolved::StructCtor`/`VariantCtor` carry the canonical name;
   codegen lookups key by canonical name. Method symbols use the
   injective length-prefixed escaping; codegen splits
   `Resolved::Method` from `Resolved::Function` instead of sniffing
   the symbol prefix.
5. Patterns: `Enum.Variant`, `mod.Enum.Variant`, or bare variant;
   the enum part resolves through type resolution, bare forms use the
   scrutinee type. Exhaustiveness keyed by canonical enum.
6. Consts/macros/externs: duplicate definitions are errors (above);
   full `(module, name)` keying plus `mod.CONST` / qualified macro
   syntax remain deferred.
7. Trait default methods record the trait module; canonical trait/type
   keys make duplicate trait names and impls for same-named types
   distinct. Generic bounds resolve trait names in the fn's module.
