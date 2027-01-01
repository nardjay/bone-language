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

## Deferred: types, traits, methods, consts, macros, externs

These still share one global namespace. Duplicate type names across
modules are still an error (`type 'Point' is already defined`); duplicate
macro/extern/trait/const names silently overwrite (last wins) — that
silent overwrite should become an error or namespacing, not stay.

### Why types were not done in the same pass (blocker evidence)

Type identity is a plain string everywhere, and there is no qualified
type syntax to disambiguate with:

- `Type::Named(String, Vec<Type>)` (`src/ast.rs:18`); unification compares
  the strings (`src/checker.rs` `unify`, `Named` arm), so two modules'
  `Point` would be the *same* type, not just a table collision.
- The parser's `type_()` (`src/parser.rs:913`) accepts a single identifier
  only — `let p: greeter.Point` does not parse. Same for `impl` type
  names, trait names, and generic bounds (single `any_ident`).
- Checker tables are plain-name keyed: `structs`/`enums`/`traits`
  (`src/checker.rs:91-93`), `trait_impls: HashSet<(String, String)>`
  (line 94), `methods: HashMap<(String, String), FnDecl>` (line 95,
  keyed by `(type, method)`), `externs`/`macros` (lines 101-102).
  Duplicate struct/enum is rejected at collect (lines ~580/596);
  trait/macro/extern inserts overwrite silently.
- Method symbols encode only type+method: `bone_method_{ty}_{name}`
  (`src/checker.rs:692` trait defaults, `src/checker.rs:988` impls,
  `src/checker_expr.rs:889` call sites), and codegen distinguishes
  methods from module fns by that prefix (`src/codegen_call.rs`
  `method_gen`). Duplicate type names would collide symbols even if the
  checker tables were rekeyed.
- `Resolved::StructCtor(String)` / `VariantCtor(String, usize)` carry the
  plain type name into codegen, which looks layouts up by name:
  `src/codegen.rs:428/439/468` (layout size/align),
  `src/codegen_call.rs:55` (struct ctor), `src/codegen_expr.rs:781/792`
  (equality), `src/codegen_expr.rs:1075/1092` (to_string),
  `src/codegen_fn.rs:1017` (pattern variant tag). Field access,
  `variant_payload`, exhaustiveness, `self_type`, and `type_name_of` in
  the checker are likewise plain-name based, and pattern paths take
  `path[len-2]` as the enum name, ignoring any module prefix.
- Consts live in `Annotations.consts: HashMap<String, ConstVal>` keyed by
  plain name and are read by plain name in codegen
  (`src/codegen_expr.rs:47`, `src/codegen_fn.rs:529`); comptime `let`
  bindings share the same map. There is no `mod.CONST` syntax resolution
  (field access on a module only resolves fns and std constants).
- Generic parameters are also `Type::Named`, so canonicalizing type names
  must not rewrite generic params, builtin `Range`, or `Json`-style
  names; `subst_generics` matches by string.

Doing this safely is a cross-cutting change (parser syntax + type
canonicalization at every type occurrence + all codegen layout lookups +
display names in diagnostics/to_string), not a table rekey. Half-doing it
risks silently treating two different types as one, which is worse than
the current explicit duplicate-type error.

### Design for the follow-up

Canonicalize type identity internally while keeping source syntax
source-level, mirroring the fn approach:

1. Parser: accept dotted type paths (`mod.Point`, `game.player.Player`)
   in `type_()`, `impl` headers, trait bounds, `size_of<...>` (already
   goes through `type_()`), and struct-update/ctor positions. Store the
   path segments in `Type::Named` as a dotted string initially.
2. Checker: rekey `structs`/`enums`/`traits` by `(module, name)`;
   `methods` by `(canonical_type, method)`; `trait_impls` by
   `(canonical_trait, canonical_type)`. Add `resolve_type_name_in(module,
   segments)` analogous to `lookup_fn_in` (own module, main module,
   unique pub, ambiguous/private errors) and a canonicalization pass that
   rewrites every `Type::Named` in decls/signatures/lets/casts to a
   canonical `module::Name` form (main module: `::Name` or plain) in the
   context of the module where the type was written. Struct/enum field
   types canonicalize in their defining module; fn params/returns in the
   fn's module; defaults already switch module context.
3. Keep a display name on `StructInfo`/`EnumInfo` (source name +
   module) so diagnostics, `Type::display`, and `to_string` output do not
   leak canonical names (or deliberately show `module.Name` when
   ambiguous).
4. `Resolved::StructCtor`/`VariantCtor` carry the canonical name;
   codegen layout/equality/to_string/pattern lookups key by canonical
   name. Method symbols become
   `bone_method_q{len}_{escaped_canonical_type}_{name}` using the same
   injective escaping as fns; update the `bone_method_` prefix check in
   `method_gen` accordingly (or better, split `Resolved::Method` handling
   from `Resolved::Function` instead of sniffing the prefix).
5. Patterns: variant paths may be `Enum.Variant`, `mod.Enum.Variant`, or
   bare variant; resolve the enum part through the same type resolution,
   using the scrutinee type to disambiguate bare forms. Exhaustiveness
   keyed by canonical enum.
6. Consts/macros/externs: rekey by `(module, name)`; `mod.CONST` field
   resolution and qualified macro invocation syntax decision needed
   (`mod.macro!(...)` does not parse today); externs keep the C symbol as
   the link name, so duplicate extern declarations of the same C fn in
   two modules should be allowed if signatures match. Until then, at
   minimum make duplicate macro/trait/const definitions an error instead
   of silent overwrite.
7. Trait default methods: record trait module (done for fn resolution);
   canonical trait/type keys make duplicate trait names and impls for
   same-named types in different modules distinct. Generic bounds
   resolve trait names in the fn's module.

### Test plan for the follow-up

- Duplicate struct names in two modules with different fields, both
  constructed (qualified ctor), field access, passed to fns typed with
  qualified and unqualified (own-module) types; passing one module's
  `Point` where the other's is expected is a type error.
- Duplicate enum names with different variants/tags; qualified variant
  construction and match patterns; exhaustiveness per enum.
- Duplicate trait names + impls for same-named types; method calls
  dispatch to the right impl; trait default method bodies resolve in the
  trait's module.
- `pub` enforcement for types (private struct ctor/field/type annotation
  from another module), ambiguous unqualified type name error, unique
  pub type unqualified compat.
- Duplicate const/macro names; `mod.CONST` access; generic struct/enum
  duplicates (`Box<T>` in two modules); `size_of<mod.Header>()` layout
  for same-named repr(C) structs with different fields.
- Existing suite must stay green; circular import and privacy tests
  unchanged.
