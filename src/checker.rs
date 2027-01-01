use crate::ast::*;
use crate::diag::{BResult, Diagnostic, Span};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub enum Resolved {
    Function(String),          // mangled symbol
    Extern(String),            // C symbol
    Builtin(String),           // canonical builtin name
    Method(String),            // mangled impl method symbol
    ClosureCall,               // call through closure value
    StructCtor(String),        // struct name
    VariantCtor(String, usize), // enum name, tag
}

#[derive(Default)]
pub struct Annotations {
    pub types: HashMap<u32, Type>,
    pub calls: HashMap<u32, Resolved>,
    pub fields: HashMap<u32, usize>,
    pub closures: HashMap<u32, Vec<String>>, // expr id -> capture names
    pub consts: HashMap<String, ConstVal>,
    pub expansions: HashMap<u32, Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConstVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Vec(Vec<ConstVal>),
}

#[allow(dead_code)]
pub struct Checked {
    pub ann: Annotations,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub functions: Vec<FnDecl>, // all callable bodies incl methods (mangled names in .name via symbol map)
    pub fn_symbols: HashMap<String, String>, // qualified display name (module.name) -> symbol
    pub tests: Vec<(String, String)>,        // test name, symbol
    pub warnings: Vec<String>,
    pub unsafe_sites: Vec<(Span, String)>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct StructInfo {
    pub generics: Vec<String>,
    pub fields: Vec<(String, Type, bool)>,
    pub attrs: Vec<Attribute>,
    pub module: String,
    pub pub_: bool,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct EnumInfo {
    pub generics: Vec<String>,
    pub variants: Vec<(String, Vec<(Option<String>, Type)>)>,
    pub module: String,
    pub pub_: bool,
}

#[derive(Clone)]
pub(crate) struct VarInfo {
    pub(crate) ty: Type,
    pub(crate) mutable: bool,
}

/// Result of resolving an unqualified function name from a module.
pub(crate) enum FnLookup {
    Found(FnDecl),
    NotFound,
    /// More than one pub candidate in other modules; payload is the sorted
    /// candidate module paths. The caller must qualify (module.name).
    Ambiguous(Vec<String>),
    /// Only private candidate(s) in other modules exist.
    Private(FnDecl),
}

/// Result of resolving a module qualifier (the part before `.name`).
pub(crate) enum QualifierLookup {
    Module(String),
    Ambiguous(Vec<String>),
    NotModule,
}

pub struct Checker {
    pub(crate) structs: HashMap<String, StructInfo>,
    pub(crate) enums: HashMap<String, EnumInfo>,
    pub(crate) traits: HashMap<String, Vec<FnDecl>>,
    pub(crate) trait_impls: HashSet<(String, String)>, // (trait, type)
    pub(crate) methods: HashMap<(String, String), FnDecl>,
    // Functions are namespaced by module: key is (module, name), with ""
    // for the main module. Duplicate fn names in different modules are
    // allowed; types/traits/methods/consts/macros/externs still share one
    // global namespace (see docs/module-namespacing-plan.md).
    pub(crate) functions: HashMap<(String, String), FnDecl>,
    pub(crate) externs: HashMap<String, FnDecl>,
    pub(crate) macros: HashMap<String, (Vec<String>, Expr)>,
    pub(crate) const_decls: Vec<(String, Option<Type>, Expr, Span, String)>, // name, ty, value, span, module
    pub(crate) known_modules: HashSet<String>, // non-empty module paths present in the program
    // (importer module, qualifier) -> distinct target modules; >1 means the
    // qualifier is ambiguous at use sites (import x.util + import y.util).
    pub(crate) local_imports: HashMap<(String, String), Vec<String>>,
    pub(crate) ann: Annotations,
    pub(crate) subst: HashMap<u32, Type>,
    pub(crate) next_var: u32,
    pub(crate) scopes: Vec<HashMap<String, VarInfo>>,
    pub(crate) current_ret: Type,
    pub(crate) current_fn: String,
    pub(crate) current_module: String,
    pub(crate) generic_params: HashSet<String>,
    pub(crate) unsafe_depth: usize,
    pub(crate) std_aliases: HashMap<(String, String), String>, // (importer module, alias) -> std module name
    pub(crate) warnings: Vec<String>,
    pub(crate) unsafe_sites: Vec<(Span, String)>,
    pub(crate) tests: Vec<(String, String)>,
    pub(crate) all_bodies: Vec<FnDecl>,
    pub(crate) loop_depth: usize,
    pub(crate) loop_labels: Vec<Option<String>>,
}

pub fn check(program: &Program) -> BResult<Checked> {
    let mut c = Checker {
        structs: HashMap::new(),
        enums: HashMap::new(),
        traits: HashMap::new(),
        trait_impls: HashSet::new(),
        methods: HashMap::new(),
        functions: HashMap::new(),
        externs: HashMap::new(),
        macros: HashMap::new(),
        const_decls: Vec::new(),
        known_modules: HashSet::new(),
        local_imports: HashMap::new(),
        ann: Annotations::default(),
        subst: HashMap::new(),
        next_var: 1,
        scopes: Vec::new(),
        current_ret: Type::Unit,
        current_fn: String::new(),
        current_module: String::new(),
        generic_params: HashSet::new(),
        unsafe_depth: 0,
        std_aliases: HashMap::new(),
        warnings: Vec::new(),
        unsafe_sites: Vec::new(),
        tests: Vec::new(),
        all_bodies: Vec::new(),
        loop_depth: 0,
        loop_labels: Vec::new(),
    };
    c.collect(program)?;
    c.eval_consts()?;
    c.check_bodies(program)?;
    let fn_symbols = c
        .functions
        .iter()
        .map(|((module, n), f)| {
            let display = if module.is_empty() {
                n.clone()
            } else {
                format!("{}.{}", module, n)
            };
            (display, f.mangled())
        })
        .collect();
    Ok(Checked {
        ann: c.ann,
        structs: c.structs,
        enums: c.enums,
        functions: c.all_bodies,
        fn_symbols,
        tests: c.tests,
        warnings: c.warnings,
        unsafe_sites: c.unsafe_sites,
    })
}

const STD_MODULES: &[&str] = &["math", "string", "list", "map", "file", "json", "time", "random", "test", "sys"];

/// Flatten an ident/field chain into path segments: `game.player` ->
/// ["game", "player"]. None for anything else (calls, indexes, ...).
pub(crate) fn flatten_path(e: &Expr) -> Option<Vec<String>> {
    match &e.kind {
        ExprKind::Ident(name) => Some(vec![name.clone()]),
        ExprKind::Field(recv, field) => {
            let mut segments = flatten_path(recv)?;
            segments.push(field.clone());
            Some(segments)
        }
        _ => None,
    }
}

impl Checker {
    pub(crate) fn fresh(&mut self) -> Type {
        let v = self.next_var;
        self.next_var += 1;
        Type::Var(v)
    }
    pub(crate) fn resolve(&self, t: &Type) -> Type {
        match t {
            Type::Var(v) => match self.subst.get(v) {
                Some(bound) => {
                    let b = bound.clone();
                    self.resolve(&b)
                }
                None => t.clone(),
            },
            Type::VecT(a) => Type::VecT(Box::new(self.resolve(a))),
            Type::MapT(k, v) => Type::MapT(Box::new(self.resolve(k)), Box::new(self.resolve(v))),
            Type::OptionT(a) => Type::OptionT(Box::new(self.resolve(a))),
            Type::ResultT(a, b) => Type::ResultT(Box::new(self.resolve(a)), Box::new(self.resolve(b))),
            Type::Array(a, n) => Type::Array(Box::new(self.resolve(a)), *n),
            Type::Slice(a) => Type::Slice(Box::new(self.resolve(a))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| self.resolve(t)).collect()),
            Type::Named(n, args) => Type::Named(n.clone(), args.iter().map(|t| self.resolve(t)).collect()),
            Type::FnT(ps, r) => Type::FnT(
                ps.iter().map(|t| self.resolve(t)).collect(),
                Box::new(self.resolve(r)),
            ),
            Type::Ref(a, m) => Type::Ref(Box::new(self.resolve(a)), *m),
            Type::Ptr(a, m) => Type::Ptr(Box::new(self.resolve(a)), *m),
            other => other.clone(),
        }
    }
    fn occurs(&self, v: u32, t: &Type) -> bool {
        match self.resolve(t) {
            Type::Var(w) => v == w,
            Type::VecT(a) | Type::OptionT(a) | Type::Array(a, _) | Type::Slice(a) | Type::Ref(a, _)
            | Type::Ptr(a, _) => self.occurs(v, &a),
            Type::MapT(k, val) | Type::ResultT(k, val) => self.occurs(v, &k) || self.occurs(v, &val),
            Type::Tuple(ts) => ts.iter().any(|t| self.occurs(v, t)),
            Type::Named(_, args) => args.iter().any(|t| self.occurs(v, t)),
            Type::FnT(ps, r) => ps.iter().any(|t| self.occurs(v, t)) || self.occurs(v, &r),
            _ => false,
        }
    }
    pub(crate) fn unify(&mut self, a: &Type, b: &Type, span: &Span, ctx: &str) -> BResult<()> {
        let a = self.resolve(a);
        let b = self.resolve(b);
        if a == b {
            return Ok(());
        }
        // Never unifies with anything; Unit only with Unit
        if a == Type::Never || b == Type::Never {
            return Ok(());
        }
        match (&a, &b) {
            (Type::Var(v), _) => {
                if self.occurs(*v, &b) {
                    return Err(self.type_err(span, &a, &b, ctx));
                }
                self.subst.insert(*v, b);
                Ok(())
            }
            (_, Type::Var(v)) => {
                if self.occurs(*v, &a) {
                    return Err(self.type_err(span, &a, &b, ctx));
                }
                self.subst.insert(*v, a);
                Ok(())
            }
            // exact int types accept Int literals / Int values of matching family via cast rules:
            // Int unifies with exact ints and Byte/Char only when other side is a literal-typed var path.
            // We keep it strict except Int<->exact and Float<->F32/F64 (values are i64 slots).
            (Type::Int, Type::Exact(n)) | (Type::Exact(n), Type::Int) if !n.starts_with('F') => Ok(()),
            (Type::Float, Type::Exact(n)) | (Type::Exact(n), Type::Float) if n.starts_with('F') => Ok(()),
            (Type::VecT(x), Type::VecT(y)) => self.unify(x, y, span, ctx),
            (Type::VecT(x), Type::Array(y, _)) | (Type::Array(y, _), Type::VecT(x)) => self.unify(x, y, span, ctx),
            (Type::VecT(x), Type::Slice(y)) | (Type::Slice(y), Type::VecT(x)) => self.unify(x, y, span, ctx),
            (Type::Array(x, n), Type::Array(y, m)) if n == m => self.unify(x, y, span, ctx),
            (Type::Slice(x), Type::Slice(y)) => self.unify(x, y, span, ctx),
            (Type::MapT(k1, v1), Type::MapT(k2, v2)) => {
                self.unify(k1, k2, span, ctx)?;
                self.unify(v1, v2, span, ctx)
            }
            (Type::OptionT(x), Type::OptionT(y)) => self.unify(x, y, span, ctx),
            (Type::ResultT(x1, y1), Type::ResultT(x2, y2)) => {
                self.unify(x1, x2, span, ctx)?;
                self.unify(y1, y2, span, ctx)
            }
            (Type::Tuple(xs), Type::Tuple(ys)) if xs.len() == ys.len() => {
                for (x, y) in xs.iter().zip(ys.iter()) {
                    self.unify(x, y, span, ctx)?;
                }
                Ok(())
            }
            (Type::Named(n1, a1), Type::Named(n2, a2)) if n1 == n2 && a1.len() == a2.len() => {
                for (x, y) in a1.iter().zip(a2.iter()) {
                    self.unify(x, y, span, ctx)?;
                }
                Ok(())
            }
            (Type::FnT(p1, r1), Type::FnT(p2, r2)) if p1.len() == p2.len() => {
                for (x, y) in p1.iter().zip(p2.iter()) {
                    self.unify(x, y, span, ctx)?;
                }
                self.unify(r1, r2, span, ctx)
            }
            (Type::Ref(x, _), Type::Ref(y, _)) => self.unify(x, y, span, ctx),
            (Type::Ptr(x, _), Type::Ptr(y, _)) => self.unify(x, y, span, ctx),
            // reference auto-deref value semantics: &T usable where T expected and vice versa
            (Type::Ref(x, _), other) => {
                let x = (**x).clone();
                self.unify(&x, other, span, ctx)
            }
            (other, Type::Ref(y, _)) => {
                let y = (**y).clone();
                self.unify(other, &y, span, ctx)
            }
            _ => Err(self.type_err(span, &a, &b, ctx)),
        }
    }
    pub(crate) fn type_err(&self, span: &Span, a: &Type, b: &Type, ctx: &str) -> Diagnostic {
        Diagnostic::new(
            span.clone(),
            "E3001",
            format!("type mismatch {}: expected {}, found {}", ctx, a.display(), b.display()),
        )
        .hint("Bone never converts types silently — use to_float/to_int/to_string or fix the value")
    }

    /// Unqualified fn resolution from `from_module`, in order:
    /// 1. the caller's own module (private is fine),
    /// 2. the main module "" (globals; main-module fns are visible to all,
    ///    preserving pre-namespacing behavior),
    /// 3. a unique pub fn of that name in other modules (preserves the old
    ///    global-namespace call style for imported pub fns),
    /// 4. ambiguous if several pub candidates, private if only private
    ///    candidates exist in other modules.
    pub(crate) fn lookup_fn_in(&self, from_module: &str, name: &str) -> FnLookup {
        if let Some(f) = self.functions.get(&(from_module.to_string(), name.to_string())) {
            return FnLookup::Found(f.clone());
        }
        if !from_module.is_empty() {
            if let Some(f) = self.functions.get(&(String::new(), name.to_string())) {
                return FnLookup::Found(f.clone());
            }
        }
        let mut pub_candidates: Vec<FnDecl> = Vec::new();
        let mut private_candidates: Vec<FnDecl> = Vec::new();
        for ((module, fname), f) in &self.functions {
            if fname == name && module != from_module && !module.is_empty() {
                if f.is_pub {
                    pub_candidates.push(f.clone());
                } else {
                    private_candidates.push(f.clone());
                }
            }
        }
        pub_candidates.sort_by(|a, b| a.module.cmp(&b.module));
        private_candidates.sort_by(|a, b| a.module.cmp(&b.module));
        match pub_candidates.len() {
            1 => FnLookup::Found(pub_candidates.into_iter().next().unwrap()),
            0 => match private_candidates.into_iter().next() {
                Some(f) => FnLookup::Private(f),
                None => FnLookup::NotFound,
            },
            _ => FnLookup::Ambiguous(pub_candidates.iter().map(|f| f.module.clone()).collect()),
        }
    }

    pub(crate) fn lookup_fn(&self, name: &str) -> FnLookup {
        self.lookup_fn_in(&self.current_module.clone(), name)
    }

    pub(crate) fn ambiguous_fn_err(&self, span: &Span, name: &str, modules: &[String]) -> Diagnostic {
        Diagnostic::new(
            span.clone(),
            "E3115",
            format!(
                "fn '{}' is ambiguous: it is defined in {}",
                name,
                modules.join(", ")
            ),
        )
        .hint(format!(
            "qualify it with its module, like {}.{}(...)",
            modules.first().cloned().unwrap_or_default(),
            name
        ))
    }

    /// Resolve qualifier segments (e.g. ["greeter"], ["game", "player"], or
    /// an import alias) written in `from_module` to a module path.
    pub(crate) fn resolve_qualifier_in(&self, from_module: &str, segments: &[String]) -> QualifierLookup {
        if segments.is_empty() {
            return QualifierLookup::NotModule;
        }
        // 1. explicit import in the caller's module (alias or last segment)
        if segments.len() == 1 {
            if let Some(targets) = self.local_imports.get(&(from_module.to_string(), segments[0].clone())) {
                return match targets.len() {
                    1 => QualifierLookup::Module(targets[0].clone()),
                    _ => QualifierLookup::Ambiguous(targets.clone()),
                };
            }
        }
        let joined = segments.join(".");
        // 2. the caller's own module, by full path or last segment
        if !from_module.is_empty()
            && (joined == from_module
                || (segments.len() == 1 && from_module.rsplit('.').next() == Some(segments[0].as_str())))
        {
            return QualifierLookup::Module(from_module.to_string());
        }
        // 3. full module path
        if self.known_modules.contains(&joined) {
            return QualifierLookup::Module(joined);
        }
        // 4. unique last-segment or suffix match among loaded modules
        //    (preserves calling a transitively loaded module by short name)
        let suffix = format!(".{}", joined);
        let mut matches: Vec<String> = self
            .known_modules
            .iter()
            .filter(|m| m.ends_with(&suffix))
            .cloned()
            .collect();
        matches.sort();
        match matches.len() {
            1 => QualifierLookup::Module(matches.into_iter().next().unwrap()),
            0 => QualifierLookup::NotModule,
            _ => QualifierLookup::Ambiguous(matches),
        }
    }

    pub(crate) fn resolve_qualifier(&self, segments: &[String]) -> QualifierLookup {
        self.resolve_qualifier_in(&self.current_module.clone(), segments)
    }

    /// Qualified fn lookup: qualifier segments + fn name, from `from_module`.
    /// Returns Ok(Some(fn)) when the qualifier is a module and the fn
    /// exists and is visible, Ok(None) when the qualifier is not a module
    /// at all (caller falls through to normal expression handling), and
    /// Err for ambiguous qualifier / missing fn / private fn.
    pub(crate) fn lookup_qualified_fn_in(
        &self,
        from_module: &str,
        segments: &[String],
        name: &str,
        span: &Span,
    ) -> BResult<Option<FnDecl>> {
        match self.resolve_qualifier_in(from_module, segments) {
            QualifierLookup::NotModule => Ok(None),
            QualifierLookup::Ambiguous(modules) => {
                // Only an error if a candidate module actually has this fn;
                // otherwise the path is probably a value field chain.
                if modules
                    .iter()
                    .any(|m| self.functions.contains_key(&(m.clone(), name.to_string())))
                {
                    Err(Diagnostic::new(
                        span.clone(),
                        "E3115",
                        format!(
                            "module qualifier '{}' is ambiguous: it could be {}",
                            segments.join("."),
                            modules.join(", ")
                        ),
                    )
                    .hint("import one with an alias, like import x.util as xu, or write the full module path"))
                } else {
                    Ok(None)
                }
            }
            QualifierLookup::Module(target) => {
                match self.functions.get(&(target.clone(), name.to_string())) {
                    Some(f) => {
                        if target != from_module && !target.is_empty() && !f.is_pub {
                            return Err(Diagnostic::new(
                                span.clone(),
                                "E3115",
                                format!("fn {} is private to module {}", name, target),
                            )
                            .hint("mark it pub fn in its file"));
                        }
                        Ok(Some(f.clone()))
                    }
                    None => Err(Diagnostic::new(
                        span.clone(),
                        "E3117",
                        format!("module {} has no function '{}'", target, name),
                    )
                    .hint("check the spelling, or define it with pub fn in that module")),
                }
            }
        }
    }

    /// std alias imported by the current module, if any.
    pub(crate) fn std_alias_current(&self, alias: &str) -> Option<String> {
        self.std_aliases
            .get(&(self.current_module.clone(), alias.to_string()))
            .cloned()
    }

    /// std alias imported by some other module. Std imports used to leak
    /// across modules (one global alias table); keep that working only when
    /// it is unambiguous and no local import claims the qualifier.
    pub(crate) fn std_alias_fallback(&self, alias: &str) -> Option<String> {
        let mut found: Option<String> = None;
        for ((_, a), module) in &self.std_aliases {
            if a == alias {
                match &found {
                    None => found = Some(module.clone()),
                    Some(prev) if prev != module => return None,
                    _ => {}
                }
            }
        }
        found
    }

    fn collect(&mut self, program: &Program) -> BResult<()> {
        // Pre-pass: known modules + import qualifier maps, so resolution
        // does not depend on decl order (imported decls come first).
        for decl in &program.decls {
            if !decl.module.is_empty() {
                self.known_modules.insert(decl.module.clone());
            }
        }
        for decl in &program.decls {
            if let DeclKind::Import { path, alias, resolved } = &decl.kind {
                if path.len() >= 2 && path[0] == "std" {
                    let module = path[1].clone();
                    if !STD_MODULES.contains(&module.as_str()) {
                        return Err(Diagnostic::new(decl.span.clone(), "E3002",
                            format!("unknown standard library module std.{}", module))
                            .hint(format!("available: {}", STD_MODULES.iter().map(|m| format!("std.{}", m)).collect::<Vec<_>>().join(", "))));
                    }
                    let alias = alias.clone().unwrap_or_else(|| module.clone());
                    self.std_aliases.insert((decl.module.clone(), alias), module);
                } else {
                    // Local import: the loader records the resolved target
                    // module. Fall back to a heuristic for programs that did
                    // not come through the loader: full path if it is a known
                    // module, else drop the last segment (item import).
                    let target = match resolved {
                        Some(t) => t.clone(),
                        None => {
                            let full = path.join(".");
                            if self.known_modules.contains(&full) || path.len() < 2 {
                                full
                            } else {
                                path[..path.len() - 1].join(".")
                            }
                        }
                    };
                    if !target.is_empty() {
                        self.known_modules.insert(target.clone());
                        let qualifier = alias
                            .clone()
                            .unwrap_or_else(|| target.rsplit('.').next().unwrap_or(&target).to_string());
                        let entry = self
                            .local_imports
                            .entry((decl.module.clone(), qualifier))
                            .or_default();
                        if !entry.contains(&target) {
                            entry.push(target);
                            entry.sort();
                        }
                    }
                }
            }
        }
        for decl in &program.decls {
            match &decl.kind {
                DeclKind::Import { .. } => {
                    // handled in the pre-pass above
                }
                DeclKind::Struct { name, generics, fields } => {
                    if self.structs.contains_key(name) || self.enums.contains_key(name) {
                        return Err(Diagnostic::new(decl.span.clone(), "E3003",
                            format!("type '{}' is already defined", name)));
                    }
                    self.structs.insert(
                        name.clone(),
                        StructInfo {
                            generics: generics.clone(),
                            fields: fields.iter().map(|(n, t, p, _)| (n.clone(), t.clone(), *p)).collect(),
                            attrs: decl.attrs.clone(),
                            module: decl.module.clone(),
                            pub_: decl.pub_,
                        },
                    );
                }
                DeclKind::Enum { name, generics, variants } => {
                    if self.structs.contains_key(name) || self.enums.contains_key(name) {
                        return Err(Diagnostic::new(decl.span.clone(), "E3003",
                            format!("type '{}' is already defined", name)));
                    }
                    self.enums.insert(
                        name.clone(),
                        EnumInfo {
                            generics: generics.clone(),
                            variants: variants.iter().map(|(n, p, _)| (n.clone(), p.clone())).collect(),
                            module: decl.module.clone(),
                            pub_: decl.pub_,
                        },
                    );
                }
                DeclKind::Trait { name, methods, .. } => {
                    // Trait names still share the global namespace; record the
                    // defining module on methods so default-method bodies
                    // resolve unqualified fns in the trait's module.
                    let mut methods = methods.clone();
                    for m in &mut methods {
                        m.module = decl.module.clone();
                    }
                    self.traits.insert(name.clone(), methods);
                }
                DeclKind::Fn(f) => {
                    let key = (decl.module.clone(), f.name.clone());
                    if self.functions.contains_key(&key) {
                        let where_ = if decl.module.is_empty() {
                            "in the main module".to_string()
                        } else {
                            format!("in module {}", decl.module)
                        };
                        return Err(Diagnostic::new(decl.span.clone(), "E3004",
                            format!("function '{}' is already defined {}", f.name, where_))
                            .hint("rename one of them; the same fn name in a different module is fine"));
                    }
                    let mut f = f.clone();
                    f.module = decl.module.clone();
                    if f.attrs.iter().any(|a| a.name == "test") {
                        let display = if decl.module.is_empty() {
                            f.name.clone()
                        } else {
                            format!("{}.{}", decl.module, f.name)
                        };
                        self.tests.push((display, f.mangled()));
                    }
                    self.functions.insert(key, f);
                }
                DeclKind::Impl { trait_name, type_name, methods, .. } => {
                    if let Some(tr) = trait_name {
                        self.trait_impls.insert((tr.clone(), type_name.clone()));
                    }
                    for m in methods {
                        let mut m = m.clone();
                        m.module = decl.module.clone();
                        // symbol name encodes type
                        let key = (type_name.clone(), m.name.clone());
                        if self.methods.contains_key(&key) {
                            return Err(Diagnostic::new(m.span.clone(), "E3004",
                                format!("method {}.{} is already defined", type_name, m.name)));
                        }
                        self.methods.insert(key, m);
                    }
                }
                DeclKind::Const { name, ty, value } => {
                    self.const_decls.push((
                        name.clone(),
                        ty.clone(),
                        value.clone(),
                        decl.span.clone(),
                        decl.module.clone(),
                    ));
                }
                DeclKind::Extern { fns, .. } => {
                    for f in fns {
                        self.externs.insert(f.name.clone(), f.clone());
                    }
                }
                DeclKind::Macro { name, params, body } => {
                    self.macros.insert(name.clone(), (params.clone(), body.clone()));
                }
            }
        }
        // trait impl completeness + default methods
        let impls: Vec<(String, String)> = self.trait_impls.iter().cloned().collect();
        for (tr, ty) in impls {
            let trait_methods = match self.traits.get(&tr) {
                Some(m) => m.clone(),
                None => {
                    return Err(Diagnostic::new(Span::dummy(), "E3005",
                        format!("impl of unknown trait '{}'", tr)));
                }
            };
            for tm in trait_methods {
                let key = (ty.clone(), tm.name.clone());
                if !self.methods.contains_key(&key) {
                    if tm.body.is_some() {
                        let mut tm = tm;
                        tm.symbol = format!("bone_method_{}_{}", ty, tm.name);
                        self.methods.insert(key, tm);
                    } else {
                        return Err(Diagnostic::new(tm.span.clone(), "E3006",
                            format!("impl {} for {} is missing method '{}'", tr, ty, tm.name))
                            .hint(format!("add fn {}(...) inside the impl block", tm.name)));
                    }
                }
            }
        }
        Ok(())
    }

    fn eval_consts(&mut self) -> BResult<()> {
        let decls = self.const_decls.clone();
        for (name, _ty, value, span, module) in decls {
            let v = self.const_eval_in(&value, 0, &module).map_err(|mut d| {
                d.span = span.clone();
                d
            })?;
            self.ann.consts.insert(name, v);
        }
        Ok(())
    }

    pub fn const_eval(&self, e: &Expr, depth: usize) -> BResult<ConstVal> {
        // comptime inside a function resolves names in that function's module
        self.const_eval_in(e, depth, &self.current_module.clone())
    }

    fn const_eval_in(&self, e: &Expr, depth: usize, module: &str) -> BResult<ConstVal> {
        if depth > 200 {
            return Err(Diagnostic::new(e.span.clone(), "E3007", "compile-time evaluation is too deep (recursion limit)"));
        }
        match &e.kind {
            ExprKind::IntLit(v) => Ok(ConstVal::Int(*v)),
            ExprKind::FloatLit(v) => Ok(ConstVal::Float(*v)),
            ExprKind::BoolLit(v) => Ok(ConstVal::Bool(*v)),
            ExprKind::CharLit(c) => Ok(ConstVal::Int(*c as i64)),
            ExprKind::StrLit(parts) => {
                let mut s = String::new();
                for p in parts {
                    match p {
                        StrPart::Text(t) => s.push_str(t),
                        StrPart::Expr(inner) => match self.const_eval_in(inner, depth + 1, module)? {
                            ConstVal::Str(t) => s.push_str(&t),
                            ConstVal::Int(v) => s.push_str(&v.to_string()),
                            ConstVal::Float(v) => s.push_str(&format_float(v)),
                            ConstVal::Bool(v) => s.push_str(if v { "true" } else { "false" }),
                            ConstVal::Vec(_) => {
                                return Err(Diagnostic::new(e.span.clone(), "E3007",
                                    "cannot interpolate a list in a const string"));
                            }
                        },
                    }
                }
                Ok(ConstVal::Str(s))
            }
            ExprKind::Ident(name) => self
                .ann
                .consts
                .get(name)
                .cloned()
                .ok_or_else(|| Diagnostic::new(e.span.clone(), "E3007",
                    format!("'{}' is not a compile-time constant", name))
                    .hint("const values may only use literals, other consts, arithmetic, and pure fn calls")),
            ExprKind::VecLit(items) => {
                let mut out = Vec::new();
                for i in items {
                    out.push(self.const_eval_in(i, depth + 1, module)?);
                }
                Ok(ConstVal::Vec(out))
            }
            ExprKind::Unary(op, inner) => {
                let v = self.const_eval_in(inner, depth + 1, module)?;
                match (op.as_str(), v) {
                    ("-", ConstVal::Int(v)) => Ok(ConstVal::Int(v.checked_neg().ok_or_else(|| {
                        Diagnostic::new(e.span.clone(), "E3007", "const integer overflow")
                    })?)),
                    ("-", ConstVal::Float(v)) => Ok(ConstVal::Float(-v)),
                    ("!", ConstVal::Bool(v)) => Ok(ConstVal::Bool(!v)),
                    ("~", ConstVal::Int(v)) => Ok(ConstVal::Int(!v)),
                    _ => Err(Diagnostic::new(e.span.clone(), "E3007", "invalid const unary operation")),
                }
            }
            ExprKind::Binary(a, op, b) => {
                let va = self.const_eval_in(a, depth + 1, module)?;
                let vb = self.const_eval_in(b, depth + 1, module)?;
                const_binary(va, op, vb, &e.span)
            }
            ExprKind::Ternary { value, cond, else_ } => match self.const_eval_in(cond, depth + 1, module)? {
                ConstVal::Bool(true) => self.const_eval_in(value, depth + 1, module),
                ConstVal::Bool(false) => self.const_eval_in(else_, depth + 1, module),
                _ => Err(Diagnostic::new(e.span.clone(), "E3007", "const condition must be Bool")),
            },
            ExprKind::Call { callee, args } => {
                if let ExprKind::Ident(name) = &callee.kind {
                    let f = match self.lookup_fn_in(module, name) {
                        FnLookup::Found(f) => Some(f),
                        FnLookup::Ambiguous(modules) => {
                            return Err(self.ambiguous_fn_err(&e.span, name, &modules));
                        }
                        FnLookup::Private(f) => {
                            return Err(Diagnostic::new(e.span.clone(), "E3115",
                                format!("fn {} is private to module {}", name, f.module))
                                .hint("mark it pub fn in its file"));
                        }
                        FnLookup::NotFound => None,
                    };
                    if let Some(f) = f {
                        return self.const_call(&f, args, depth, module, &e.span);
                    }
                }
                Err(Diagnostic::new(e.span.clone(), "E3007",
                    "this call cannot run at compile time")
                    .hint("comptime/const may call pure Bone functions only"))
            }
            ExprKind::Method { recv, name, args } => {
                // qualified module call in comptime: util.helper(...)
                if let Some(segments) = flatten_path(recv) {
                    if let Some(f) = self.lookup_qualified_fn_in(module, &segments, name, &e.span)? {
                        return self.const_call(&f, args, depth, module, &e.span);
                    }
                }
                Err(Diagnostic::new(e.span.clone(), "E3007",
                    "this call cannot run at compile time")
                    .hint("comptime/const may call pure Bone functions only"))
            }
            _ => Err(Diagnostic::new(e.span.clone(), "E3007",
                "this expression is not a compile-time constant")),
        }
    }

    fn const_call(
        &self,
        f: &FnDecl,
        args: &[Arg],
        depth: usize,
        caller_module: &str,
        span: &Span,
    ) -> BResult<ConstVal> {
        let mut env: HashMap<String, ConstVal> = HashMap::new();
        for (i, p) in f.params.iter().enumerate() {
            let v = if i < args.len() {
                // provided arguments resolve in the caller's module
                self.const_eval_in(&args[i].value, depth + 1, caller_module)?
            } else if let Some(d) = &p.default {
                // defaults resolve in the callee's module
                self.const_eval_in(d, depth + 1, &f.module)?
            } else {
                return Err(Diagnostic::new(span.clone(), "E3007", "missing const argument"));
            };
            env.insert(p.name.clone(), v);
        }
        match &f.body {
            // the body resolves unqualified names in its own module
            Some(body) => self.const_exec(body, &mut env, depth + 1, span, &f.module),
            None => Err(Diagnostic::new(span.clone(), "E3007",
                "this call cannot run at compile time")
                .hint("comptime/const may call pure Bone functions only")),
        }
    }

    fn const_exec(
        &self,
        stmts: &[Stmt],
        env: &mut HashMap<String, ConstVal>,
        depth: usize,
        span: &Span,
        module: &str,
    ) -> BResult<ConstVal> {
        // tiny compile-time evaluator for pure functions (comptime only, never runs user programs)
        for s in stmts {
            match &s.kind {
                StmtKind::Return(Some(e)) => {
                    return self.const_eval_env(e, env, depth, module);
                }
                StmtKind::Return(None) => return Ok(ConstVal::Int(0)),
                StmtKind::Let { pattern, value, .. } => {
                    let v = self.const_eval_env(value, env, depth, module)?;
                    if let PatternKind::Binding(name) = &pattern.kind {
                        env.insert(name.clone(), v);
                    } else {
                        return Err(Diagnostic::new(span.clone(), "E3007", "comptime pattern not supported here"));
                    }
                }
                StmtKind::Assign { target, op, value } => {
                    if let ExprKind::Ident(name) = &target.kind {
                        let v = self.const_eval_env(value, env, depth, module)?;
                        let v = match op {
                            Some(op) => {
                                let cur = env.get(name).cloned().ok_or_else(|| {
                                    Diagnostic::new(span.clone(), "E3007", "unknown comptime variable")
                                })?;
                                const_binary(cur, op, v, span)?
                            }
                            None => v,
                        };
                        env.insert(name.clone(), v);
                    } else {
                        return Err(Diagnostic::new(span.clone(), "E3007", "comptime assignment target not supported"));
                    }
                }
                StmtKind::If { cond, then, elifs, else_ } => {
                    let mut done = false;
                    if matches!(self.const_eval_env(cond, env, depth, module)?, ConstVal::Bool(true)) {
                        return self.const_exec(then, env, depth + 1, span, module);
                    }
                    for (c, b) in elifs {
                        if matches!(self.const_eval_env(c, env, depth, module)?, ConstVal::Bool(true)) {
                            return self.const_exec(b, env, depth + 1, span, module);
                        }
                    }
                    if !done {
                        if let Some(b) = else_ {
                            return self.const_exec(b, env, depth + 1, span, module);
                        }
                    }
                    done = true;
                    let _ = done;
                }
                _ => {
                    return Err(Diagnostic::new(s.span.clone(), "E3007",
                        "this statement cannot run at compile time"));
                }
            }
        }
        Ok(ConstVal::Int(0))
    }

    fn const_eval_env(&self, e: &Expr, env: &HashMap<String, ConstVal>, depth: usize, module: &str) -> BResult<ConstVal> {
        if let ExprKind::Ident(name) = &e.kind {
            if let Some(v) = env.get(name) {
                return Ok(v.clone());
            }
        }
        // substitute env idents by wrapping: evaluate with a cloned checker view is overkill;
        // handle binary/unary recursively here
        match &e.kind {
            ExprKind::Binary(a, op, b) => {
                let va = self.const_eval_env(a, env, depth + 1, module)?;
                let vb = self.const_eval_env(b, env, depth + 1, module)?;
                const_binary(va, op, vb, &e.span)
            }
            ExprKind::Unary(op, inner) => {
                let v = self.const_eval_env(inner, env, depth + 1, module)?;
                match (op.as_str(), v) {
                    ("-", ConstVal::Int(v)) => Ok(ConstVal::Int(-v)),
                    ("-", ConstVal::Float(v)) => Ok(ConstVal::Float(-v)),
                    ("!", ConstVal::Bool(v)) => Ok(ConstVal::Bool(!v)),
                    ("~", ConstVal::Int(v)) => Ok(ConstVal::Int(!v)),
                    _ => Err(Diagnostic::new(e.span.clone(), "E3007", "invalid comptime operation")),
                }
            }
            _ => self.const_eval_in(e, depth + 1, module),
        }
    }

    fn check_bodies(&mut self, program: &Program) -> BResult<()> {
        // validate type names in struct/enum fields
        let structs: Vec<(String, StructInfo)> = self.structs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (name, info) in structs {
            self.generic_params = info.generics.iter().cloned().collect();
            for (fname, fty, _) in &info.fields {
                self.validate_type(fty, &Span::dummy()).map_err(|mut d| {
                    d.message = format!("in struct {}.{}: {}", name, fname, d.message);
                    d
                })?;
            }
        }
        let enums: Vec<(String, EnumInfo)> = self.enums.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (name, info) in enums {
            self.generic_params = info.generics.iter().cloned().collect();
            for (vname, payload) in &info.variants {
                for (_, ty) in payload {
                    self.validate_type(ty, &Span::dummy()).map_err(|mut d| {
                        d.message = format!("in enum {}.{}: {}", name, vname, d.message);
                        d
                    })?;
                }
            }
        }
        self.generic_params.clear();

        let mut bodies: Vec<(FnDecl, Option<String>)> = Vec::new(); // fn, self type
        for decl in &program.decls {
            match &decl.kind {
                DeclKind::Fn(f) => {
                    let mut f = f.clone();
                    f.module = decl.module.clone();
                    bodies.push((f, None));
                }
                DeclKind::Impl { type_name, methods, .. } => {
                    for m in methods {
                        let mut m = m.clone();
                        m.module = decl.module.clone();
                        m.symbol = format!("bone_method_{}_{}", type_name, m.name);
                        bodies.push((m, Some(type_name.clone())));
                    }
                }
                _ => {}
            }
        }
        // trait default methods not in impls: check with Self as generic named type
        let trait_defaults: Vec<FnDecl> = self
            .traits
            .values()
            .flat_map(|ms| ms.iter().filter(|m| m.body.is_some()).cloned().collect::<Vec<_>>())
            .collect();
        for m in trait_defaults {
            // only check once if it was copied into an impl; bodies already include impl copies
            let _ = m;
        }

        let mut seen_symbols: HashSet<String> = HashSet::new();
        for (f, self_type) in bodies {
            seen_symbols.insert(f.mangled());
            self.check_fn(&f, self_type.as_deref())?;
            self.all_bodies.push(f);
        }
        // trait default methods copied into impls
        let defaults: Vec<((String, String), FnDecl)> = self
            .methods
            .iter()
            .filter(|(_, m)| m.body.is_some() && !seen_symbols.contains(&m.mangled()))
            .map(|(k, m)| (k.clone(), m.clone()))
            .collect();
        for ((ty, _), m) in defaults {
            self.check_fn(&m, Some(&ty))?;
            self.all_bodies.push(m);
        }
        Ok(())
    }

    pub(crate) fn validate_type(&self, t: &Type, span: &Span) -> BResult<()> {
        match t {
            Type::Named(name, args) => {
                if self.generic_params.contains(name) {
                    return Ok(());
                }
                if let Some(info) = self.structs.get(name) {
                    if args.len() != info.generics.len() {
                        return Err(Diagnostic::new(span.clone(), "E3008",
                            format!("struct {} takes {} type argument(s), found {}", name, info.generics.len(), args.len())));
                    }
                } else if let Some(info) = self.enums.get(name) {
                    if args.len() != info.generics.len() {
                        return Err(Diagnostic::new(span.clone(), "E3008",
                            format!("enum {} takes {} type argument(s), found {}", name, info.generics.len(), args.len())));
                    }
                } else {
                    return Err(Diagnostic::new(span.clone(), "E3008",
                        format!("unknown type '{}'", name))
                        .hint("check the spelling, or define the struct/enum first"));
                }
                for a in args {
                    self.validate_type(a, span)?;
                }
                Ok(())
            }
            Type::VecT(a) | Type::OptionT(a) | Type::Array(a, _) | Type::Slice(a) | Type::Ref(a, _)
            | Type::Ptr(a, _) => self.validate_type(a, span),
            Type::MapT(k, v) | Type::ResultT(k, v) => {
                self.validate_type(k, span)?;
                self.validate_type(v, span)
            }
            Type::Tuple(ts) => {
                for t in ts {
                    self.validate_type(t, span)?;
                }
                Ok(())
            }
            Type::FnT(ps, r) => {
                for t in ps {
                    self.validate_type(t, span)?;
                }
                self.validate_type(r, span)
            }
            _ => Ok(()),
        }
    }

    fn check_fn(&mut self, f: &FnDecl, self_type: Option<&str>) -> BResult<()> {
        self.current_fn = f.name.clone();
        self.current_module = f.module.clone();
        self.generic_params = f.generics.iter().map(|(n, _)| n.clone()).collect();
        let ret = f.ret.clone().unwrap_or(Type::Unit);
        self.validate_type(&ret, &f.span)?;
        self.current_ret = ret.clone();
        self.scopes = vec![HashMap::new()];
        self.unsafe_depth = if f.is_unsafe { 1 } else { 0 };
        for p in &f.params {
            if p.name == "self" {
                let ty = match self_type {
                    Some(t) => self.self_type(t),
                    None => {
                        return Err(Diagnostic::new(p.span.clone(), "E3009",
                            "self is only allowed in impl methods"));
                    }
                };
                self.declare("self", ty, false, &p.span)?;
            } else if let Some(stripped) = p.name.strip_prefix("mut ") {
                let ty = match (&p.ty, self_type) {
                    (Some(t), _) => t.clone(),
                    (None, Some(t)) if stripped == "self" => self.self_type(t),
                    _ => {
                        return Err(Diagnostic::new(p.span.clone(), "E3010",
                            format!("parameter '{}' needs a type, like {}: Int", stripped, stripped)));
                    }
                };
                self.validate_type(&ty, &p.span)?;
                self.declare(stripped, ty, true, &p.span)?;
            } else {
                let ty = match &p.ty {
                    Some(t) => t.clone(),
                    None => {
                        return Err(Diagnostic::new(p.span.clone(), "E3010",
                            format!("parameter '{}' needs a type, like {}: Int", p.name, p.name))
                            .hint("Bone function signatures always write types (easy for humans and AI)"));
                    }
                };
                self.validate_type(&ty, &p.span)?;
                if let Some(d) = &p.default {
                    let dt = self.expr(d, Some(&ty))?;
                    self.unify(&ty, &dt, &d.span, "in default argument")?;
                }
                self.declare(&p.name, ty, false, &p.span)?;
            }
        }
        if let Some(body) = &f.body {
            let returns = self.block(body)?;
            if ret != Type::Unit && !returns {
                return Err(Diagnostic::new(f.span.clone(), "E3011",
                    format!("fn {} must return {} on every path", f.name, ret.display()))
                    .hint("add a return at the end, or check a missing match/if branch"));
            }
        }
        self.scopes.clear();
        self.generic_params.clear();
        Ok(())
    }

    pub(crate) fn self_type(&self, t: &str) -> Type {
        if let Some(info) = self.structs.get(t) {
            Type::Named(t.to_string(), info.generics.iter().map(|g| Type::Named(g.clone(), vec![])).collect())
        } else if let Some(info) = self.enums.get(t) {
            Type::Named(t.to_string(), info.generics.iter().map(|g| Type::Named(g.clone(), vec![])).collect())
        } else {
            match t {
                "String" => Type::StringT,
                "Int" => Type::Int,
                "Float" => Type::Float,
                "Bool" => Type::Bool,
                _ => Type::Named(t.to_string(), vec![]),
            }
        }
    }

    pub(crate) fn declare(&mut self, name: &str, ty: Type, mutable: bool, span: &Span) -> BResult<()> {
        let scope = self.scopes.last_mut().unwrap();
        if scope.contains_key(name) {
            return Err(Diagnostic::new(span.clone(), "E3012",
                format!("'{}' is already declared in this block", name))
                .hint("rename the new variable, or assign to the existing one (let mut)"));
        }
        scope.insert(name.to_string(), VarInfo { ty, mutable });
        Ok(())
    }
    pub(crate) fn lookup(&self, name: &str) -> Option<VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        None
    }
    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }
    pub(crate) fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    /// Returns true if block definitely returns/breaks/continues.
    pub(crate) fn block(&mut self, stmts: &[Stmt]) -> BResult<bool> {
        self.push_scope();
        let mut diverges = false;
        for s in stmts {
            if diverges {
                self.warnings.push(format!("{}:{}: unreachable code after return/break", s.span.file, s.span.line));
            }
            if self.stmt(s)? {
                diverges = true;
            }
        }
        self.pop_scope();
        Ok(diverges)
    }

    pub(crate) fn stmt(&mut self, s: &Stmt) -> BResult<bool> {
        match &s.kind {
            StmtKind::Let { pattern, ty, value, mutable } => {
                let vt = self.expr(value, ty.as_ref())?;
                if let Some(t) = ty {
                    self.validate_type(t, &s.span)?;
                    self.unify(t, &vt, &s.span, "in let binding")?;
                }
                let final_ty = self.resolve(&vt);
                self.bind_pattern(pattern, &final_ty, *mutable, true)?;
                Ok(false)
            }
            StmtKind::LetElse { pattern, value, else_block } => {
                let vt = self.expr(value, None)?;
                let vt = self.resolve(&vt);
                self.push_scope();
                let inner_ty = self.pattern_type(pattern, &vt)?;
                let _ = inner_ty;
                let else_returns = self.block(else_block)?;
                self.pop_scope();
                if !else_returns {
                    return Err(Diagnostic::new(s.span.clone(), "E3013",
                        "let-else block must return, break, or continue")
                        .hint("the else block runs when the pattern does not match, so it must leave this path"));
                }
                self.bind_pattern(pattern, &vt, false, true)?;
                Ok(false)
            }
            StmtKind::Assign { target, op, value } => {
                let tt = self.assign_target_type(target)?;
                let vt = self.expr(value, Some(&tt))?;
                if let Some(op) = op {
                    // compound: check binary op result
                    let result = self.binary_type(op, &tt, &vt, &s.span)?;
                    self.unify(&tt, &result, &s.span, "in compound assignment")?;
                } else {
                    self.unify(&tt, &vt, &s.span, "in assignment")?;
                }
                Ok(false)
            }
            StmtKind::If { cond, then, elifs, else_ } => {
                let ct = self.expr(cond, Some(&Type::Bool))?;
                self.unify(&Type::Bool, &ct, &cond.span, "in if condition")?;
                let mut all = self.block(then)?;
                for (c, b) in elifs {
                    let ct = self.expr(c, Some(&Type::Bool))?;
                    self.unify(&Type::Bool, &ct, &c.span, "in elif condition")?;
                    all = self.block(b)? && all;
                }
                match else_ {
                    Some(b) => Ok(self.block(b)? && all),
                    None => Ok(false),
                }
            }
            StmtKind::IfLet { pattern, value, then, else_ } => {
                let vt = self.expr(value, None)?;
                let vt = self.resolve(&vt);
                self.push_scope();
                self.bind_pattern(pattern, &vt, false, true)?;
                let mut diverges = false;
                for st in then {
                    if self.stmt(st)? {
                        diverges = true;
                    }
                }
                self.pop_scope();
                match else_ {
                    Some(b) => Ok(self.block(b)? && diverges),
                    None => Ok(false),
                }
            }
            StmtKind::While { cond, label, body } => {
                let ct = self.expr(cond, Some(&Type::Bool))?;
                self.unify(&Type::Bool, &ct, &cond.span, "in while condition")?;
                self.loop_depth += 1;
                self.loop_labels.push(label.clone());
                self.block(body)?;
                self.loop_labels.pop();
                self.loop_depth -= 1;
                Ok(false)
            }
            StmtKind::WhileLet { pattern, value, label, body } => {
                let vt = self.expr(value, None)?;
                let vt = self.resolve(&vt);
                self.loop_depth += 1;
                self.loop_labels.push(label.clone());
                self.push_scope();
                self.bind_pattern(pattern, &vt, false, true)?;
                for st in body {
                    self.stmt(st)?;
                }
                self.pop_scope();
                self.loop_labels.pop();
                self.loop_depth -= 1;
                Ok(false)
            }
            StmtKind::For { pattern, iter, label, body } => {
                let it = self.expr(iter, None)?;
                let it = self.resolve(&it);
                let elem = self.iter_elem_type(&it, &iter.span)?;
                self.loop_depth += 1;
                self.loop_labels.push(label.clone());
                self.push_scope();
                self.bind_pattern(pattern, &elem, false, true)?;
                for st in body {
                    self.stmt(st)?;
                }
                self.pop_scope();
                self.loop_labels.pop();
                self.loop_depth -= 1;
                Ok(false)
            }
            StmtKind::Loop { label, body } => {
                self.loop_depth += 1;
                self.loop_labels.push(label.clone());
                self.block(body)?;
                self.loop_labels.pop();
                self.loop_depth -= 1;
                Ok(false)
            }
            StmtKind::Match { scrut, arms } => {
                let st = self.expr(scrut, None)?;
                let st = self.resolve(&st);
                self.check_exhaustive(&st, arms, &s.span)?;
                let mut all = true;
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern, &st, false, true)?;
                    if let Some(g) = &arm.guard {
                        let gt = self.expr(g, Some(&Type::Bool))?;
                        self.unify(&Type::Bool, &gt, &g.span, "in match guard")?;
                    }
                    let mut diverges = false;
                    for st2 in &arm.body {
                        if self.stmt(st2)? {
                            diverges = true;
                        }
                    }
                    self.pop_scope();
                    all = all && diverges;
                }
                Ok(all)
            }
            StmtKind::Return(value) => {
                match value {
                    Some(e) => {
                        if self.current_ret == Type::Unit {
                            return Err(Diagnostic::new(s.span.clone(), "E3014",
                                format!("fn {} returns nothing, but this return has a value", self.current_fn))
                                .hint("remove the value, or add -> Type to the function"));
                        }
                        let ret = self.current_ret.clone();
                        let vt = self.expr(e, Some(&ret))?;
                        self.unify(&ret, &vt, &e.span, "in return")?;
                    }
                    None => {
                        if self.current_ret != Type::Unit {
                            return Err(Diagnostic::new(s.span.clone(), "E3014",
                                format!("fn {} must return {}", self.current_fn, self.current_ret.display())));
                        }
                    }
                }
                Ok(true)
            }
            StmtKind::Break(label) | StmtKind::Continue(label) => {
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(s.span.clone(), "E3015",
                        "break/continue outside a loop"));
                }
                if let Some(l) = label {
                    if !self.loop_labels.iter().any(|x| x.as_deref() == Some(l.as_str())) {
                        return Err(Diagnostic::new(s.span.clone(), "E3015",
                            format!("no loop labeled '{}' here", l))
                            .hint(format!("write the loop as: loop {}:", l)));
                    }
                }
                Ok(true)
            }
            StmtKind::Unsafe(body) => {
                self.unsafe_sites.push((s.span.clone(), "unsafe block".to_string()));
                self.unsafe_depth += 1;
                let r = self.block(body);
                self.unsafe_depth -= 1;
                r
            }
            StmtKind::Comptime(body) => {
                // comptime statements must be const-evaluable lets/assigns; checked by evaluating
                for st in body {
                    match &st.kind {
                        StmtKind::Let { pattern, value, .. } => {
                            let v = self.const_eval(value, 0)?;
                            let vt = self.expr(value, None)?;
                            if let PatternKind::Binding(name) = &pattern.kind {
                                self.ann.consts.insert(name.clone(), v);
                                self.declare(name, self.resolve(&vt), false, &st.span)?;
                            } else {
                                return Err(Diagnostic::new(st.span.clone(), "E3016",
                                    "comptime only supports simple let name = value"));
                            }
                        }
                        _ => {
                            return Err(Diagnostic::new(st.span.clone(), "E3016",
                                "comptime blocks may only contain let name = const-value lines in v0.1.0-alpha"));
                        }
                    }
                }
                Ok(false)
            }
            StmtKind::Expr(e) => {
                self.expr(e, None)?;
                let diverging = matches!(&e.kind, ExprKind::Call { callee, .. }
                    if matches!(&callee.kind, ExprKind::Ident(n) if n == "panic" || n == "exit"));
                Ok(diverging)
            }
        }
    }

    fn iter_elem_type(&mut self, it: &Type, span: &Span) -> BResult<Type> {
        match it {
            Type::VecT(e) | Type::Slice(e) | Type::Array(e, _) => Ok((**e).clone()),
            Type::MapT(k, _) => Ok((**k).clone()),
            Type::StringT => Ok(Type::Char),
            Type::Named(n, _) if n == "Range" => Ok(Type::Int),
            Type::Var(_) => {
                let elem = self.fresh();
                self.unify(it, &Type::VecT(Box::new(elem.clone())), span, "in for loop")?;
                Ok(elem)
            }
            other => Err(Diagnostic::new(span.clone(), "E3017",
                format!("cannot loop over {}", other.display()))
                .hint("for works over Vec, Map keys, String chars, arrays, and ranges like 0..10")),
        }
    }

    fn assign_target_type(&mut self, target: &Expr) -> BResult<Type> {
        match &target.kind {
            ExprKind::Ident(name) => {
                let info = self.lookup(name).ok_or_else(|| {
                    Diagnostic::new(target.span.clone(), "E3018", format!("unknown variable '{}'", name))
                        .hint("declare it first with let or let mut")
                })?;
                if !info.mutable {
                    return Err(Diagnostic::new(target.span.clone(), "E3019",
                        format!("'{}' is immutable and cannot be assigned", name))
                        .hint(format!("declare it as let mut {} = ... if it must change", name)));
                }
                self.ann.types.insert(target.id, info.ty.clone());
                Ok(info.ty)
            }
            ExprKind::Field(recv, field) => {
                self.check_mutable_root(recv, &target.span)?;
                let rt = self.expr(recv, None)?;
                let rt = self.resolve(&rt);
                self.field_type(&rt, field, target)
            }
            ExprKind::Index(recv, idx) => {
                self.check_mutable_root(recv, &target.span)?;
                let rt = self.expr(recv, None)?;
                let rt = self.resolve(&rt);
                let it = self.expr(idx, None)?;
                match &rt {
                    Type::VecT(e) | Type::Slice(e) | Type::Array(e, _) => {
                        self.unify(&Type::Int, &it, &idx.span, "in index")?;
                        Ok((**e).clone())
                    }
                    Type::MapT(k, v) => {
                        self.unify(k, &it, &idx.span, "in map key")?;
                        Ok((**v).clone())
                    }
                    Type::Ptr(e, _) => {
                        self.require_unsafe(&target.span, "writing through a raw pointer")?;
                        self.unify(&Type::Int, &it, &idx.span, "in pointer index")?;
                        Ok((**e).clone())
                    }
                    other => Err(Diagnostic::new(target.span.clone(), "E3020",
                        format!("cannot assign into {}", other.display()))),
                }
            }
            ExprKind::Deref(inner) => {
                self.require_unsafe(&target.span, "writing through a raw pointer")?;
                let t = self.expr(inner, None)?;
                match self.resolve(&t) {
                    Type::Ptr(e, _) | Type::Ref(e, _) => Ok(*e),
                    other => Err(Diagnostic::new(target.span.clone(), "E3020",
                        format!("cannot dereference {}", other.display()))),
                }
            }
            _ => Err(Diagnostic::new(target.span.clone(), "E3020", "this cannot be assigned to")),
        }
    }

    pub(crate) fn check_mutable_root(&self, e: &Expr, span: &Span) -> BResult<()> {
        match &e.kind {
            ExprKind::Ident(name) => {
                if let Some(info) = self.lookup(name) {
                    if !info.mutable && name != "self" {
                        return Err(Diagnostic::new(span.clone(), "E3019",
                            format!("'{}' is immutable, so its fields/elements cannot change", name))
                            .hint(format!("declare it as let mut {} = ...", name)));
                    }
                }
                Ok(())
            }
            ExprKind::Field(recv, _) | ExprKind::Index(recv, _) => self.check_mutable_root(recv, span),
            _ => Ok(()),
        }
    }

    pub(crate) fn require_unsafe(&mut self, span: &Span, what: &str) -> BResult<()> {
        if self.unsafe_depth == 0 {
            return Err(Diagnostic::new(span.clone(), "E3021",
                format!("{} is only allowed inside unsafe:", what))
                .hint("wrap it in an unsafe: block so the danger is visible"));
        }
        self.unsafe_sites.push((span.clone(), what.to_string()));
        Ok(())
    }

    pub(crate) fn field_type(&mut self, rt: &Type, field: &str, expr: &Expr) -> BResult<Type> {
        let rt = match rt {
            Type::Ref(inner, _) => (**inner).clone(),
            other => other.clone(),
        };
        match &rt {
            Type::Named(name, args) => {
                if let Some(info) = self.structs.get(name).cloned() {
                    if info.module != self.current_module && !info.module.is_empty() && !info.pub_ {
                        return Err(Diagnostic::new(expr.span.clone(), "E3022",
                            format!("struct {} is private to its module", name))
                            .hint("mark it pub struct in its file"));
                    }
                    for (i, (fname, fty, fpub)) in info.fields.iter().enumerate() {
                        if fname == field {
                            if info.module != self.current_module && !info.module.is_empty() && !fpub {
                                return Err(Diagnostic::new(expr.span.clone(), "E3022",
                                    format!("field {}.{} is private", name, field))
                                    .hint("mark the field pub in its struct"));
                            }
                            self.ann.fields.insert(expr.id, i);
                            return Ok(subst_generics(fty, &info.generics, args));
                        }
                    }
                    Err(Diagnostic::new(expr.span.clone(), "E3023",
                        format!("struct {} has no field '{}'", name, field))
                        .hint(format!("fields are: {}", info.fields.iter().map(|f| f.0.clone()).collect::<Vec<_>>().join(", "))))
                } else if self.enums.contains_key(name) {
                    Err(Diagnostic::new(expr.span.clone(), "E3023",
                        format!("enum {} has no field '{}' — use match to read variants", name, field)))
                } else if self.generic_params.contains(name) {
                    Err(Diagnostic::new(expr.span.clone(), "E3023",
                        format!("cannot read field '{}' of generic {}", field, name)))
                } else {
                    Err(Diagnostic::new(expr.span.clone(), "E3023",
                        format!("unknown type {}", name)))
                }
            }
            Type::Tuple(ts) => {
                let idx: usize = field.parse().map_err(|_| {
                    Diagnostic::new(expr.span.clone(), "E3023",
                        format!("tuple has no field '{}', use .0 .1 ...", field))
                })?;
                if idx >= ts.len() {
                    return Err(Diagnostic::new(expr.span.clone(), "E3023",
                        format!("tuple index {} out of range ({} elements)", idx, ts.len())));
                }
                self.ann.fields.insert(expr.id, idx);
                Ok(ts[idx].clone())
            }
            other => Err(Diagnostic::new(expr.span.clone(), "E3023",
                format!("{} has no field '{}'", other.display(), field))),
        }
    }

    fn pattern_type(&mut self, _p: &Pattern, _t: &Type) -> BResult<()> {
        Ok(())
    }

    pub(crate) fn bind_pattern(&mut self, p: &Pattern, ty: &Type, mutable: bool, declare: bool) -> BResult<()> {
        let ty = self.resolve(ty);
        match &p.kind {
            PatternKind::Wildcard => Ok(()),
            PatternKind::Binding(name) => {
                if declare {
                    self.declare(name, ty, mutable, &p.span)
                } else {
                    Ok(())
                }
            }
            PatternKind::IntLit(_) => self.unify(&Type::Int, &ty, &p.span, "in pattern"),
            PatternKind::FloatLit(_) => self.unify(&Type::Float, &ty, &p.span, "in pattern"),
            PatternKind::StrLit(_) => self.unify(&Type::StringT, &ty, &p.span, "in pattern"),
            PatternKind::BoolLit(_) => self.unify(&Type::Bool, &ty, &p.span, "in pattern"),
            PatternKind::CharLit(_) => self.unify(&Type::Char, &ty, &p.span, "in pattern"),
            PatternKind::Range(..) => self.unify(&Type::Int, &ty, &p.span, "in pattern"),
            PatternKind::Or(pats) => {
                for pat in pats {
                    // bindings in or-patterns: check types, declare from first
                    self.bind_pattern(pat, &ty, mutable, declare && pat as *const _ == &pats[0] as *const _)?;
                }
                Ok(())
            }
            PatternKind::Tuple(pats) => match &ty {
                Type::Tuple(ts) if ts.len() == pats.len() => {
                    for (pat, t) in pats.iter().zip(ts.iter()) {
                        self.bind_pattern(pat, t, mutable, declare)?;
                    }
                    Ok(())
                }
                Type::Var(_) => {
                    let ts: Vec<Type> = pats.iter().map(|_| self.fresh()).collect();
                    self.unify(&ty, &Type::Tuple(ts.clone()), &p.span, "in pattern")?;
                    for (pat, t) in pats.iter().zip(ts.iter()) {
                        self.bind_pattern(pat, t, mutable, declare)?;
                    }
                    Ok(())
                }
                other => Err(Diagnostic::new(p.span.clone(), "E3024",
                    format!("pattern does not match type {}", other.display()))),
            },
            PatternKind::Variant { path, bindings } => {
                let (payload_types, _enum_name, _tag) = self.variant_payload(path, &ty, &p.span)?;
                if bindings.len() != payload_types.len() {
                    return Err(Diagnostic::new(p.span.clone(), "E3024",
                        format!("variant {} takes {} value(s), pattern has {}",
                            path.join("."), payload_types.len(), bindings.len())));
                }
                for (pat, t) in bindings.iter().zip(payload_types.iter()) {
                    self.bind_pattern(pat, t, mutable, declare)?;
                }
                Ok(())
            }
        }
    }

    /// Returns payload types for a variant pattern/constructor given scrutinee type.
    pub(crate) fn variant_payload(&mut self, path: &[String], ty: &Type, span: &Span) -> BResult<(Vec<Type>, String, usize)> {
        let last = path.last().cloned().unwrap_or_default();
        // Option / Result
        if path.len() == 1 {
            match last.as_str() {
                "Some" => {
                    if let Type::OptionT(inner) = ty {
                        return Ok((vec![(**inner).clone()], "Option".into(), 1));
                    }
                    let inner = self.fresh();
                    self.unify(ty, &Type::OptionT(Box::new(inner.clone())), span, "in pattern")?;
                    return Ok((vec![inner], "Option".into(), 1));
                }
                "None" => {
                    if let Type::OptionT(_) = ty {
                        return Ok((vec![], "Option".into(), 0));
                    }
                    let inner = self.fresh();
                    self.unify(ty, &Type::OptionT(Box::new(inner)), span, "in pattern")?;
                    return Ok((vec![], "Option".into(), 0));
                }
                "Ok" => {
                    if let Type::ResultT(ok, _) = ty {
                        return Ok((vec![(**ok).clone()], "Result".into(), 1));
                    }
                    let ok = self.fresh();
                    let err = self.fresh();
                    self.unify(ty, &Type::ResultT(Box::new(ok.clone()), Box::new(err)), span, "in pattern")?;
                    return Ok((vec![ok], "Result".into(), 1));
                }
                "Err" => {
                    if let Type::ResultT(_, err) = ty {
                        return Ok((vec![(**err).clone()], "Result".into(), 0));
                    }
                    let ok = self.fresh();
                    let err = self.fresh();
                    self.unify(ty, &Type::ResultT(Box::new(ok), Box::new(err.clone())), span, "in pattern")?;
                    return Ok((vec![err], "Result".into(), 0));
                }
                _ => {}
            }
        }
        // Enum.Variant
        let enum_name = if path.len() >= 2 {
            path[path.len() - 2].clone()
        } else {
            match ty {
                Type::Named(n, _) => n.clone(),
                _ => {
                    return Err(Diagnostic::new(span.clone(), "E3024",
                        format!("cannot tell which enum '{}' belongs to", last))
                        .hint("write it as EnumName.Variant"));
                }
            }
        };
        let info = self.enums.get(&enum_name).cloned().ok_or_else(|| {
            Diagnostic::new(span.clone(), "E3024", format!("unknown enum '{}'", enum_name))
        })?;
        // unify scrutinee with enum type
        let args: Vec<Type> = match ty {
            Type::Named(n, a) if n == &enum_name => a.clone(),
            _ => {
                let args: Vec<Type> = info.generics.iter().map(|_| self.fresh()).collect();
                self.unify(ty, &Type::Named(enum_name.clone(), args.clone()), span, "in pattern")?;
                args
            }
        };
        for (tag, (vname, payload)) in info.variants.iter().enumerate() {
            if vname == &last {
                let types = payload
                    .iter()
                    .map(|(_, t)| subst_generics(t, &info.generics, &args))
                    .collect();
                return Ok((types, enum_name, tag));
            }
        }
        Err(Diagnostic::new(span.clone(), "E3024",
            format!("enum {} has no variant '{}'", enum_name, last))
            .hint(format!("variants are: {}", info.variants.iter().map(|v| v.0.clone()).collect::<Vec<_>>().join(", "))))
    }

    pub(crate) fn check_exhaustive(&self, ty: &Type, arms: &[MatchArm], span: &Span) -> BResult<()> {
        let has_wildcard = arms.iter().any(|a| {
            a.guard.is_none()
                && matches!(&a.pattern.kind, PatternKind::Wildcard | PatternKind::Binding(_))
        });
        if has_wildcard {
            return Ok(());
        }
        let covered: HashSet<String> = arms
            .iter()
            .filter(|a| a.guard.is_none())
            .flat_map(|a| pattern_variant_names(&a.pattern))
            .collect();
        let missing: Vec<String> = match ty {
            Type::Named(name, _) => {
                if let Some(info) = self.enums.get(name) {
                    info.variants
                        .iter()
                        .map(|(v, _)| v.clone())
                        .filter(|v| !covered.contains(v))
                        .collect()
                } else {
                    vec![]
                }
            }
            Type::OptionT(_) => ["Some", "None"]
                .iter()
                .filter(|v| !covered.contains(**v))
                .map(|s| s.to_string())
                .collect(),
            Type::ResultT(_, _) => ["Ok", "Err"]
                .iter()
                .filter(|v| !covered.contains(**v))
                .map(|s| s.to_string())
                .collect(),
            Type::Bool => {
                let has_true = arms.iter().any(|a| matches!(a.pattern.kind, PatternKind::BoolLit(true)));
                let has_false = arms.iter().any(|a| matches!(a.pattern.kind, PatternKind::BoolLit(false)));
                let mut m = vec![];
                if !has_true {
                    m.push("true".to_string());
                }
                if !has_false {
                    m.push("false".to_string());
                }
                m
            }
            _ => vec!["_ (wildcard)".to_string()],
        };
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Diagnostic::new(span.clone(), "E3025",
                format!("match is not exhaustive: missing {}", missing.join(", ")))
                .hint("add the missing arms, or a _ arm to catch the rest"))
        }
    }

    pub(crate) fn binary_type(&mut self, op: &str, lt: &Type, rt: &Type, span: &Span) -> BResult<Type> {
        let lt = self.resolve(lt);
        let rt = self.resolve(rt);
        match op {
            "&&" | "||" => {
                self.unify(&Type::Bool, &lt, span, "in logical operation")?;
                self.unify(&Type::Bool, &rt, span, "in logical operation")?;
                Ok(Type::Bool)
            }
            "==" | "!=" => {
                self.unify(&lt, &rt, span, "in comparison")?;
                Ok(Type::Bool)
            }
            "<" | "<=" | ">" | ">=" => {
                if lt == Type::StringT || rt == Type::StringT {
                    self.unify(&Type::StringT, &lt, span, "in comparison")?;
                    self.unify(&Type::StringT, &rt, span, "in comparison")?;
                } else if lt.is_numeric() || matches!(lt, Type::Var(_)) {
                    self.unify(&lt, &rt, span, "in comparison")?;
                } else {
                    return Err(Diagnostic::new(span.clone(), "E3026",
                        format!("cannot compare {} with <", lt.display())));
                }
                Ok(Type::Bool)
            }
            "+" => {
                if lt == Type::StringT || rt == Type::StringT {
                    self.unify(&Type::StringT, &lt, span, "in string concatenation")?;
                    self.unify(&Type::StringT, &rt, span, "in string concatenation")?;
                    return Ok(Type::StringT);
                }
                if let Type::Ptr(inner, m) = &lt {
                    self.require_unsafe(span, "pointer arithmetic")?;
                    self.unify(&Type::Int, &rt, span, "in pointer arithmetic")?;
                    return Ok(Type::Ptr(inner.clone(), *m));
                }
                self.numeric_binop(&lt, &rt, span)
            }
            "-" => {
                if let Type::Ptr(inner, m) = &lt {
                    self.require_unsafe(span, "pointer arithmetic")?;
                    if matches!(rt, Type::Ptr(_, _)) {
                        return Ok(Type::Int);
                    }
                    self.unify(&Type::Int, &rt, span, "in pointer arithmetic")?;
                    return Ok(Type::Ptr(inner.clone(), *m));
                }
                self.numeric_binop(&lt, &rt, span)
            }
            "*" | "/" | "%" => self.numeric_binop(&lt, &rt, span),
            "<<" | ">>" | "&" | "|" | "^" => {
                if !lt.is_int_like() && !matches!(lt, Type::Var(_)) {
                    return Err(Diagnostic::new(span.clone(), "E3026",
                        format!("bit operations need integers, found {}", lt.display())));
                }
                self.unify(&Type::Int, &rt, span, "in bit operation")?;
                Ok(if lt == Type::Var(0) { Type::Int } else { lt })
            }
            _ => Err(Diagnostic::new(span.clone(), "E3026", format!("unknown operator {}", op))),
        }
    }

    fn numeric_binop(&mut self, lt: &Type, rt: &Type, span: &Span) -> BResult<Type> {
        if lt.is_float() || rt.is_float() {
            if lt.is_int_like() || rt.is_int_like() {
                return Err(Diagnostic::new(span.clone(), "E3027",
                    "cannot mix Int and Float in arithmetic")
                    .hint("convert first: to_float(x) or to_int(x) — Bone never converts silently"));
            }
            self.unify(&Type::Float, lt, span, "in arithmetic")?;
            self.unify(&Type::Float, rt, span, "in arithmetic")?;
            return Ok(Type::Float);
        }
        if matches!(lt, Type::Var(_)) && matches!(rt, Type::Var(_)) {
            self.unify(lt, &Type::Int, span, "in arithmetic")?;
            self.unify(rt, &Type::Int, span, "in arithmetic")?;
            return Ok(Type::Int);
        }
        if matches!(lt, Type::Var(_)) {
            self.unify(lt, rt, span, "in arithmetic")?;
            return Ok(self.resolve(rt));
        }
        if matches!(rt, Type::Var(_)) {
            self.unify(rt, lt, span, "in arithmetic")?;
            return Ok(self.resolve(lt));
        }
        if !lt.is_int_like() {
            return Err(Diagnostic::new(span.clone(), "E3026",
                format!("arithmetic needs numbers, found {}", lt.display())));
        }
        self.unify(lt, rt, span, "in arithmetic")?;
        Ok(lt.clone())
    }
}

fn pattern_variant_names(p: &Pattern) -> Vec<String> {
    match &p.kind {
        PatternKind::Variant { path, .. } => vec![path.last().cloned().unwrap_or_default()],
        PatternKind::Or(pats) => pats.iter().flat_map(pattern_variant_names).collect(),
        _ => vec![],
    }
}

pub fn subst_generics(t: &Type, params: &[String], args: &[Type]) -> Type {
    match t {
        Type::Named(name, inner) => {
            if let Some(i) = params.iter().position(|p| p == name) {
                if let Some(a) = args.get(i) {
                    return a.clone();
                }
            }
            Type::Named(name.clone(), inner.iter().map(|x| subst_generics(x, params, args)).collect())
        }
        Type::VecT(a) => Type::VecT(Box::new(subst_generics(a, params, args))),
        Type::MapT(k, v) => Type::MapT(
            Box::new(subst_generics(k, params, args)),
            Box::new(subst_generics(v, params, args)),
        ),
        Type::OptionT(a) => Type::OptionT(Box::new(subst_generics(a, params, args))),
        Type::ResultT(a, b) => Type::ResultT(
            Box::new(subst_generics(a, params, args)),
            Box::new(subst_generics(b, params, args)),
        ),
        Type::Array(a, n) => Type::Array(Box::new(subst_generics(a, params, args)), *n),
        Type::Slice(a) => Type::Slice(Box::new(subst_generics(a, params, args))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| subst_generics(x, params, args)).collect()),
        Type::FnT(ps, r) => Type::FnT(
            ps.iter().map(|x| subst_generics(x, params, args)).collect(),
            Box::new(subst_generics(r, params, args)),
        ),
        Type::Ref(a, m) => Type::Ref(Box::new(subst_generics(a, params, args)), *m),
        Type::Ptr(a, m) => Type::Ptr(Box::new(subst_generics(a, params, args)), *m),
        other => other.clone(),
    }
}

pub fn const_binary(va: ConstVal, op: &str, vb: ConstVal, span: &Span) -> BResult<ConstVal> {
    let err = |msg: &str| Diagnostic::new(span.clone(), "E3007", msg.to_string());
    match (va, vb) {
        (ConstVal::Int(a), ConstVal::Int(b)) => Ok(match op {
            "+" => ConstVal::Int(a.checked_add(b).ok_or_else(|| err("const integer overflow"))?),
            "-" => ConstVal::Int(a.checked_sub(b).ok_or_else(|| err("const integer overflow"))?),
            "*" => ConstVal::Int(a.checked_mul(b).ok_or_else(|| err("const integer overflow"))?),
            "/" => {
                if b == 0 {
                    return Err(err("const division by zero"));
                }
                ConstVal::Int(a / b)
            }
            "%" => {
                if b == 0 {
                    return Err(err("const division by zero"));
                }
                ConstVal::Int(a % b)
            }
            "<<" => ConstVal::Int(a << (b & 63)),
            ">>" => ConstVal::Int(a >> (b & 63)),
            "&" => ConstVal::Int(a & b),
            "|" => ConstVal::Int(a | b),
            "^" => ConstVal::Int(a ^ b),
            "==" => ConstVal::Bool(a == b),
            "!=" => ConstVal::Bool(a != b),
            "<" => ConstVal::Bool(a < b),
            "<=" => ConstVal::Bool(a <= b),
            ">" => ConstVal::Bool(a > b),
            ">=" => ConstVal::Bool(a >= b),
            _ => return Err(err("invalid const operation")),
        }),
        (ConstVal::Float(a), ConstVal::Float(b)) => Ok(match op {
            "+" => ConstVal::Float(a + b),
            "-" => ConstVal::Float(a - b),
            "*" => ConstVal::Float(a * b),
            "/" => ConstVal::Float(a / b),
            "%" => ConstVal::Float(a % b),
            "==" => ConstVal::Bool(a == b),
            "!=" => ConstVal::Bool(a != b),
            "<" => ConstVal::Bool(a < b),
            "<=" => ConstVal::Bool(a <= b),
            ">" => ConstVal::Bool(a > b),
            ">=" => ConstVal::Bool(a >= b),
            _ => return Err(err("invalid const operation")),
        }),
        (ConstVal::Str(a), ConstVal::Str(b)) => Ok(match op {
            "+" => ConstVal::Str(format!("{}{}", a, b)),
            "==" => ConstVal::Bool(a == b),
            "!=" => ConstVal::Bool(a != b),
            _ => return Err(err("invalid const string operation")),
        }),
        (ConstVal::Bool(a), ConstVal::Bool(b)) => Ok(match op {
            "&&" => ConstVal::Bool(a && b),
            "||" => ConstVal::Bool(a || b),
            "==" => ConstVal::Bool(a == b),
            "!=" => ConstVal::Bool(a != b),
            _ => return Err(err("invalid const bool operation")),
        }),
        _ => Err(err("const operation on mismatched types")),
    }
}

pub fn format_float(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.15}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    s
}
