use crate::diag::Span;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
pub fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Int,
    Float,
    Bool,
    StringT,
    Char,
    Byte,
    Exact(String), // I8..U64 F32 F64
    Named(String, Vec<Type>),
    VecT(Box<Type>),
    MapT(Box<Type>, Box<Type>),
    OptionT(Box<Type>),
    ResultT(Box<Type>, Box<Type>),
    Array(Box<Type>, usize),
    Slice(Box<Type>),
    Tuple(Vec<Type>),
    FnT(Vec<Type>, Box<Type>),
    Ref(Box<Type>, bool), // &T / &mut T
    Ptr(Box<Type>, bool), // *T / *mut T
    Json,
    Unit,
    Never,
    Var(u32),
}

impl Type {
    pub fn display(&self) -> String {
        match self {
            Type::Int => "Int".into(),
            Type::Float => "Float".into(),
            Type::Bool => "Bool".into(),
            Type::StringT => "String".into(),
            Type::Char => "Char".into(),
            Type::Byte => "Byte".into(),
            Type::Exact(n) => n.clone(),
            Type::Named(n, args) => {
                if args.is_empty() {
                    display_type_name(n)
                } else {
                    format!(
                        "{}<{}>",
                        display_type_name(n),
                        args.iter().map(|a| a.display()).collect::<Vec<_>>().join(", ")
                    )
                }
            }
            Type::VecT(t) => format!("Vec<{}>", t.display()),
            Type::MapT(k, v) => format!("Map<{}, {}>", k.display(), v.display()),
            Type::OptionT(t) => format!("Option<{}>", t.display()),
            Type::ResultT(t, e) => format!("Result<{}, {}>", t.display(), e.display()),
            Type::Array(t, n) => format!("[{}; {}]", t.display(), n),
            Type::Slice(t) => format!("[{}]", t.display()),
            Type::Tuple(ts) => format!("({})", ts.iter().map(|t| t.display()).collect::<Vec<_>>().join(", ")),
            Type::FnT(ps, r) => format!(
                "fn({}) -> {}",
                ps.iter().map(|t| t.display()).collect::<Vec<_>>().join(", "),
                r.display()
            ),
            Type::Ref(t, m) => format!("&{}{}", if *m { "mut " } else { "" }, t.display()),
            Type::Ptr(t, m) => format!("*{}{}", if *m { "mut " } else { "" }, t.display()),
            Type::Json => "Json".into(),
            Type::Unit => "()".into(),
            Type::Never => "!".into(),
            Type::Var(_) => "_".into(),
        }
    }
    pub fn is_float(&self) -> bool {
        matches!(self, Type::Float) || matches!(self, Type::Exact(n) if n == "F32" || n == "F64")
    }
    pub fn is_int_like(&self) -> bool {
        matches!(self, Type::Int | Type::Byte | Type::Char)
            || matches!(self, Type::Exact(n) if !n.starts_with('F'))
    }
    pub fn is_numeric(&self) -> bool {
        self.is_int_like() || self.is_float()
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub decls: Vec<Decl>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Attribute {
    pub name: String,
    pub args: Vec<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Param {
    pub name: String,
    pub ty: Option<Type>,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum DeclKind {
    Fn(FnDecl),
    Struct { name: String, generics: Vec<String>, fields: Vec<(String, Type, bool, Span)> },
    Enum { name: String, generics: Vec<String>, variants: Vec<(String, Vec<(Option<String>, Type)>, Span)> },
    Trait { name: String, generics: Vec<String>, methods: Vec<FnDecl> },
    Impl { trait_name: Option<String>, type_name: String, generics: Vec<String>, methods: Vec<FnDecl> },
    Const { name: String, ty: Option<Type>, value: Expr },
    Extern { lib: String, fns: Vec<FnDecl> },
    Macro { name: String, params: Vec<String>, body: Expr },
    Import { path: Vec<String>, alias: Option<String>, resolved: Option<String> },
}

#[derive(Clone, Debug)]
pub struct Decl {
    pub kind: DeclKind,
    pub pub_: bool,
    pub attrs: Vec<Attribute>,
    pub span: Span,
    pub module: String, // mangling prefix, "" for main module
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub generics: Vec<(String, Vec<String>)>, // name, trait bounds
    pub params: Vec<Param>,
    pub ret: Option<Type>,
    pub body: Option<Vec<Stmt>>, // None = signature only (trait/extern)
    pub is_unsafe: bool,
    /// `async fn`: calling it starts a task and returns Future<ret>;
    /// the body runs on that task and may use `await`. `ret` is the
    /// awaited value type, not the call-site type.
    pub is_async: bool,
    pub is_pub: bool,
    pub attrs: Vec<Attribute>,
    pub span: Span,
    pub module: String,
    pub symbol: String,
}

/// Canonical type identity is `module::Name` (main module: `::Name`), so
/// two modules may each define a `Point` and they stay distinct types.
/// Source syntax writes `module.Name`; diagnostics and `to_string` show
/// that form, never the canonical `::` form. Plain names (generic
/// parameters, builtin `Range`, impl keys for builtin types like
/// `String`) pass through unchanged.
pub fn canonical_type_name(module: &str, name: &str) -> String {
    format!("{}::{}", module, name)
}

pub fn display_type_name(canonical: &str) -> String {
    match canonical.split_once("::") {
        Some(("", name)) => name.to_string(),
        Some((module, name)) => format!("{}.{}", module, name),
        None => canonical.to_string(),
    }
}

/// Injective symbol escaping: '_' as "__", '.' as "_p", ':' as "_c".
/// Decoding is unambiguous because '_' is always followed by '_', 'p',
/// or 'c'.
fn escape_symbol_part(s: &str) -> String {
    let mut encoded = String::new();
    for ch in s.chars() {
        match ch {
            '_' => encoded.push_str("__"),
            '.' => encoded.push_str("_p"),
            ':' => encoded.push_str("_c"),
            other => encoded.push(other),
        }
    }
    encoded
}

/// Method symbol for a canonical type key (`module::Name`, `::Name`, or a
/// builtin name like `String`): length-prefixed escaped type, then the
/// method name. The old `bone_method_{type}_{name}` collided once two
/// modules could define same-named types (and already collided for e.g.
/// type `A_B` method `c` vs type `A` method `B_c`). Symbols are internal
/// (Linkage::Local), so changing the scheme breaks no ABI.
pub fn method_symbol(type_key: &str, method: &str) -> String {
    let encoded = escape_symbol_part(type_key);
    format!("bone_method_q{}_{}_{}", encoded.len(), encoded, method)
}

impl FnDecl {
    pub fn mangled(&self) -> String {
        if !self.symbol.is_empty() {
            return self.symbol.clone();
        }
        // Injective (module, name) encoding: escape '_' as "__" and '.' as
        // "_p", then length-prefix the encoded module so the module/name
        // boundary is unambiguous. The old bone_fn_{module}_{name} form
        // collided, e.g. module greeter fn greet vs main fn greeter_greet,
        // and module a.b fn c vs module a_b fn c. Symbols are internal
        // (Linkage::Local), so changing the scheme breaks no ABI.
        let encoded = escape_symbol_part(&self.module);
        format!("bone_fn_q{}_{}_{}", encoded.len(), encoded, self.name)
    }
}

#[derive(Clone, Debug)]
pub enum PatternKind {
    Wildcard,
    Binding(String),
    IntLit(i64),
    FloatLit(f64),
    StrLit(String),
    BoolLit(bool),
    CharLit(char),
    Range(i64, i64, bool), // lo, hi, inclusive
    Or(Vec<Pattern>),
    Variant { path: Vec<String>, bindings: Vec<Pattern> },
    Tuple(Vec<Pattern>),
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let { pattern: Pattern, ty: Option<Type>, value: Expr, mutable: bool },
    LetElse { pattern: Pattern, value: Expr, else_block: Vec<Stmt> },
    Assign { target: Expr, op: Option<String>, value: Expr },
    If { cond: Expr, then: Vec<Stmt>, elifs: Vec<(Expr, Vec<Stmt>)>, else_: Option<Vec<Stmt>> },
    IfLet { pattern: Pattern, value: Expr, then: Vec<Stmt>, else_: Option<Vec<Stmt>> },
    While { cond: Expr, label: Option<String>, body: Vec<Stmt> },
    WhileLet { pattern: Pattern, value: Expr, label: Option<String>, body: Vec<Stmt> },
    For { pattern: Pattern, iter: Expr, label: Option<String>, body: Vec<Stmt> },
    Loop { label: Option<String>, body: Vec<Stmt> },
    Match { scrut: Expr, arms: Vec<MatchArm> },
    Return(Option<Expr>),
    Break(Option<String>),
    Continue(Option<String>),
    Unsafe(Vec<Stmt>),
    Comptime(Vec<Stmt>),
    Expr(Expr),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StrPart {
    Text(String),
    Expr(Box<Expr>),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum ExprKind {
    IntLit(i64),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(char),
    StrLit(Vec<StrPart>),
    Ident(String),
    Path(Vec<String>), // std.math style / Enum.Variant without call
    Binary(Box<Expr>, String, Box<Expr>),
    Unary(String, Box<Expr>),
    Call { callee: Box<Expr>, args: Vec<Arg> },
    Method { recv: Box<Expr>, name: String, args: Vec<Arg> },
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    VecLit(Vec<Expr>),
    MapLit(Vec<(Expr, Expr)>),
    TupleLit(Vec<Expr>),
    Closure { params: Vec<Param>, body: Box<Expr> },
    Ternary { value: Box<Expr>, cond: Box<Expr>, else_: Box<Expr> },
    Range { lo: Box<Expr>, hi: Box<Expr>, inclusive: bool },
    MatchExpr { scrut: Box<Expr>, arms: Vec<MatchArm> },
    Cast(Box<Expr>, Type),
    Try(Box<Expr>), // expr?
    Await(Box<Expr>), // await expr (only inside async fn)
    Ref(Box<Expr>, bool),
    Deref(Box<Expr>),
    StructUpdate { name: String, fields: Vec<(String, Expr)>, base: Box<Expr> },
    Asm(String),
    Comptime(Vec<Stmt>),
    SizeOf(Type),
    AlignOf(Type),
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub id: u32,
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Expr { id: next_id(), kind, span }
    }
}
