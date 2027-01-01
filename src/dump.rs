//! Parity dumps for the self-host Stage 1 frontend (selfhost/*.bone).
//! `bone dump-tokens <file>` and `bone dump-ast <file>` print the exact
//! formats the Bone-written lexer/parser produce (see selfhost/ast.bone),
//! so selfhost/parity.py can diff Stage 0 vs Stage 1 output.

use crate::ast::*;
use crate::diag::json_str;
use crate::lexer::{StrTokPart, Tok, Token};

pub fn dump_tokens(tokens: &[Token]) -> String {
    let mut out = String::new();
    for t in tokens {
        let (kind, text): (&str, String) = match &t.tok {
            Tok::Ident(n) => ("ident", n.clone()),
            Tok::Int(v) => ("int", v.to_string()),
            Tok::Float(v) => ("float", format!("{}", v)),
            Tok::Str(_) => ("str", String::new()),
            Tok::Char(c) => ("char", c.to_string()),
            Tok::Sym(s) => ("sym", s.clone()),
            Tok::Newline => ("newline", String::new()),
            Tok::Indent => ("indent", String::new()),
            Tok::Dedent => ("dedent", String::new()),
            Tok::Eof => ("eof", String::new()),
        };
        out.push_str(&format!("{} {} {}:{}", kind, json_str(&text), t.span.line, t.span.col));
        if let Tok::Str(parts) = &t.tok {
            for part in parts {
                match part {
                    StrTokPart::Text(s) => out.push_str(&format!(" text{}", json_str(s))),
                    StrTokPart::ExprSrc(src, line, col) => {
                        out.push_str(&format!(" expr{}@{}:{}", json_str(src), line, col))
                    }
                }
            }
        }
        out.push('\n');
    }
    out
}

struct Node {
    kind: String,
    name: String,
    text: String,
    module: String,
    is_pub: bool,
    names: Vec<String>,
    kids: Vec<Node>,
}

impl Node {
    fn new(kind: &str, name: &str, text: &str) -> Node {
        Node {
            kind: kind.to_string(),
            name: name.to_string(),
            text: text.to_string(),
            module: String::new(),
            is_pub: false,
            names: Vec::new(),
            kids: Vec::new(),
        }
    }
    fn kid(mut self, k: Node) -> Node {
        self.kids.push(k);
        self
    }
    fn kids(mut self, ks: Vec<Node>) -> Node {
        self.kids.extend(ks);
        self
    }
    fn render(&self, out: &mut String) {
        out.push('(');
        out.push_str(&self.kind);
        if self.is_pub {
            out.push('!');
        }
        if !self.module.is_empty() {
            out.push('@');
            out.push_str(&self.module);
        }
        out.push(' ');
        out.push_str(&json_str(&self.name));
        out.push(' ');
        out.push_str(&json_str(&self.text));
        for n in &self.names {
            out.push_str(" [");
            out.push_str(&json_str(n));
            out.push(']');
        }
        for k in &self.kids {
            out.push(' ');
            k.render(out);
        }
        out.push(')');
    }
}

fn none() -> Node {
    Node::new("none", "", "")
}
fn opt<T>(v: &Option<T>, f: impl Fn(&T) -> Node) -> Node {
    match v {
        Some(x) => f(x),
        None => none(),
    }
}

fn type_node(t: &Type) -> Node {
    match t {
        Type::Int => Node::new("type", "Int", ""),
        Type::Float => Node::new("type", "Float", ""),
        Type::Bool => Node::new("type", "Bool", ""),
        Type::StringT => Node::new("type", "String", ""),
        Type::Char => Node::new("type", "Char", ""),
        Type::Byte => Node::new("type", "Byte", ""),
        Type::Json => Node::new("type", "Json", ""),
        Type::Unit => Node::new("type", "Unit", ""),
        Type::Never => Node::new("type", "Never", ""),
        Type::Exact(n) => Node::new("type", n, ""),
        Type::Named(n, args) => Node::new("type", n, "").kids(args.iter().map(type_node).collect()),
        Type::VecT(e) => Node::new("type", "Vec", "").kid(type_node(e)),
        Type::MapT(k, v) => Node::new("type", "Map", "").kid(type_node(k)).kid(type_node(v)),
        Type::OptionT(e) => Node::new("type", "Option", "").kid(type_node(e)),
        Type::ResultT(a, b) => Node::new("type", "Result", "").kid(type_node(a)).kid(type_node(b)),
        Type::Array(e, n) => Node::new("type", "Array", &n.to_string()).kid(type_node(e)),
        Type::Slice(e) => Node::new("type", "Slice", "").kid(type_node(e)),
        Type::Tuple(ts) => Node::new("type", "Tuple", "").kids(ts.iter().map(type_node).collect()),
        Type::FnT(ps, r) => {
            let mut n = Node::new("type", "Fn", "").kids(ps.iter().map(type_node).collect());
            n.kids.push(type_node(r));
            n
        }
        Type::Ref(e, m) => Node::new("type", if *m { "RefMut" } else { "Ref" }, "").kid(type_node(e)),
        Type::Ptr(e, m) => Node::new("type", if *m { "PtrMut" } else { "Ptr" }, "").kid(type_node(e)),
        Type::Var(_) => Node::new("type", "_", ""),
    }
}

fn generics_node(gs: &[(String, Vec<String>)]) -> Node {
    let mut n = Node::new("generics", "", "");
    for (name, bounds) in gs {
        let mut g = Node::new("generic", name, "");
        g.names = bounds.clone();
        n.kids.push(g);
    }
    n
}
fn plain_generics_node(gs: &[String]) -> Node {
    generics_node(&gs.iter().map(|g| (g.clone(), Vec::new())).collect::<Vec<_>>())
}

fn param_node(p: &Param) -> Node {
    Node::new("param", &p.name, "")
        .kid(opt(&p.ty, type_node))
        .kid(opt(&p.default, expr_node))
}
fn params_node(ps: &[Param]) -> Node {
    Node::new("params", "", "").kids(ps.iter().map(param_node).collect())
}

fn attr_names(attrs: &[Attribute]) -> Vec<String> {
    attrs
        .iter()
        .map(|a| {
            if a.args.is_empty() {
                format!("attr:{}", a.name)
            } else {
                format!("attr:{}={}", a.name, a.args.join(","))
            }
        })
        .collect()
}

fn fn_node(f: &FnDecl) -> Node {
    // Canonical modifier text (source order may differ):
    // "" | "unsafe" | "async" | "unsafe async".
    let mods = match (f.is_unsafe, f.is_async) {
        (true, true) => "unsafe async",
        (true, false) => "unsafe",
        (false, true) => "async",
        (false, false) => "",
    };
    let mut n = Node::new("fn", &f.name, mods)
        .kid(generics_node(&f.generics))
        .kid(params_node(&f.params))
        .kid(opt(&f.ret, type_node))
        .kid(opt(&f.body, |b| block_node(b)));
    n.is_pub = f.is_pub;
    n.names = attr_names(&f.attrs);
    n
}

fn block_node(stmts: &[Stmt]) -> Node {
    Node::new("block", "", "").kids(stmts.iter().map(stmt_node).collect())
}

fn pattern_node(p: &Pattern) -> Node {
    match &p.kind {
        PatternKind::Wildcard => Node::new("pat_wild", "", ""),
        PatternKind::Binding(n) => Node::new("pat_bind", n, ""),
        PatternKind::IntLit(v) => Node::new("pat_int", "", &v.to_string()),
        PatternKind::FloatLit(v) => Node::new("pat_float", "", &format!("{}", v)),
        PatternKind::StrLit(s) => Node::new("pat_str", "", s),
        PatternKind::BoolLit(b) => Node::new("pat_bool", "", if *b { "true" } else { "false" }),
        PatternKind::CharLit(c) => Node::new("pat_char", "", &c.to_string()),
        PatternKind::Range(lo, hi, incl) => Node::new(
            "pat_range",
            "",
            &format!("{}{}{}", lo, if *incl { "..=" } else { ".." }, hi),
        ),
        PatternKind::Or(ps) => Node::new("pat_or", "", "").kids(ps.iter().map(pattern_node).collect()),
        PatternKind::Variant { path, bindings } => Node::new("pat_variant", &path.join("."), "")
            .kids(bindings.iter().map(pattern_node).collect()),
        PatternKind::Tuple(ps) => {
            Node::new("pat_tuple", "", "").kids(ps.iter().map(pattern_node).collect())
        }
    }
}

fn arm_node(a: &MatchArm) -> Node {
    Node::new("arm", "", "")
        .kid(pattern_node(&a.pattern))
        .kid(opt(&a.guard, expr_node))
        .kid(block_node(&a.body))
}

fn stmt_node(s: &Stmt) -> Node {
    match &s.kind {
        StmtKind::Let { pattern, ty, value, mutable } => {
            Node::new("let", "", if *mutable { "mut" } else { "" })
                .kid(pattern_node(pattern))
                .kid(opt(ty, type_node))
                .kid(expr_node(value))
        }
        StmtKind::LetElse { pattern, value, else_block } => Node::new("letelse", "", "")
            .kid(pattern_node(pattern))
            .kid(expr_node(value))
            .kid(block_node(else_block)),
        StmtKind::Assign { target, op, value } => {
            Node::new("assign", "", op.as_deref().unwrap_or(""))
                .kid(expr_node(target))
                .kid(expr_node(value))
        }
        StmtKind::If { cond, then, elifs, else_ } => {
            let mut n = Node::new("if", "", "").kid(expr_node(cond)).kid(block_node(then));
            for (c, b) in elifs {
                n.kids.push(Node::new("elif", "", "").kid(expr_node(c)).kid(block_node(b)));
            }
            n.kids.push(opt(else_, |b| block_node(b)));
            n
        }
        StmtKind::IfLet { pattern, value, then, else_ } => Node::new("iflet", "", "")
            .kid(pattern_node(pattern))
            .kid(expr_node(value))
            .kid(block_node(then))
            .kid(opt(else_, |b| block_node(b))),
        StmtKind::While { cond, label, body } => {
            Node::new("while", label.as_deref().unwrap_or(""), "")
                .kid(expr_node(cond))
                .kid(block_node(body))
        }
        StmtKind::WhileLet { pattern, value, label, body } => {
            Node::new("whilelet", label.as_deref().unwrap_or(""), "")
                .kid(pattern_node(pattern))
                .kid(expr_node(value))
                .kid(block_node(body))
        }
        StmtKind::For { pattern, iter, label, body } => {
            Node::new("for", label.as_deref().unwrap_or(""), "")
                .kid(pattern_node(pattern))
                .kid(expr_node(iter))
                .kid(block_node(body))
        }
        StmtKind::Loop { label, body } => {
            Node::new("loop", label.as_deref().unwrap_or(""), "").kid(block_node(body))
        }
        StmtKind::Match { scrut, arms } => Node::new("match", "", "")
            .kid(expr_node(scrut))
            .kids(arms.iter().map(arm_node).collect()),
        StmtKind::Return(e) => Node::new("return", "", "").kid(opt(e, expr_node)),
        StmtKind::Break(l) => Node::new("break", l.as_deref().unwrap_or(""), ""),
        StmtKind::Continue(l) => Node::new("continue", l.as_deref().unwrap_or(""), ""),
        StmtKind::Unsafe(b) => Node::new("unsafe", "", "").kid(block_node(b)),
        StmtKind::Comptime(b) => Node::new("comptime", "", "").kid(block_node(b)),
        StmtKind::Expr(e) => Node::new("exprstmt", "", "").kid(expr_node(e)),
    }
}

fn arg_node(a: &Arg) -> Node {
    Node::new("arg", a.name.as_deref().unwrap_or(""), "").kid(expr_node(&a.value))
}

fn expr_node(e: &Expr) -> Node {
    match &e.kind {
        ExprKind::IntLit(v) => Node::new("int", "", &v.to_string()),
        ExprKind::FloatLit(v) => Node::new("float", "", &format!("{}", v)),
        ExprKind::BoolLit(b) => Node::new("bool", "", if *b { "true" } else { "false" }),
        ExprKind::CharLit(c) => Node::new("char", "", &c.to_string()),
        ExprKind::StrLit(parts) => {
            let mut n = Node::new("str", "", "");
            for p in parts {
                match p {
                    StrPart::Text(t) => n.kids.push(Node::new("strpart", "", t)),
                    StrPart::Expr(e) => {
                        n.kids.push(Node::new("strpart", "", "").kid(expr_node(e)))
                    }
                }
            }
            n
        }
        ExprKind::Ident(n) => Node::new("ident", n, ""),
        ExprKind::Path(p) => Node::new("ident", &p.join("."), ""),
        ExprKind::Binary(a, op, b) => {
            Node::new("binary", op, "").kid(expr_node(a)).kid(expr_node(b))
        }
        ExprKind::Unary(op, a) => Node::new("unary", op, "").kid(expr_node(a)),
        ExprKind::Call { callee, args } => Node::new("call", "", "")
            .kid(expr_node(callee))
            .kids(args.iter().map(arg_node).collect()),
        ExprKind::Method { recv, name, args } => Node::new("method", name, "")
            .kid(expr_node(recv))
            .kids(args.iter().map(arg_node).collect()),
        ExprKind::Field(a, name) => Node::new("field", name, "").kid(expr_node(a)),
        ExprKind::Index(a, b) => Node::new("index", "", "").kid(expr_node(a)).kid(expr_node(b)),
        ExprKind::VecLit(items) => {
            Node::new("vec", "", "").kids(items.iter().map(expr_node).collect())
        }
        ExprKind::MapLit(pairs) => {
            let mut n = Node::new("map", "", "");
            for (k, v) in pairs {
                n.kids.push(Node::new("pair", "", "").kid(expr_node(k)).kid(expr_node(v)));
            }
            n
        }
        ExprKind::TupleLit(items) => {
            Node::new("tuple", "", "").kids(items.iter().map(expr_node).collect())
        }
        ExprKind::Closure { params, body } => Node::new("closure", "", "")
            .kid(params_node(params))
            .kid(expr_node(body)),
        ExprKind::Ternary { value, cond, else_ } => Node::new("ternary", "", "")
            .kid(expr_node(value))
            .kid(expr_node(cond))
            .kid(expr_node(else_)),
        ExprKind::Range { lo, hi, inclusive } => {
            Node::new("range", "", if *inclusive { "..=" } else { ".." })
                .kid(expr_node(lo))
                .kid(expr_node(hi))
        }
        ExprKind::MatchExpr { scrut, arms } => Node::new("matchexpr", "", "")
            .kid(expr_node(scrut))
            .kids(arms.iter().map(arm_node).collect()),
        ExprKind::Cast(a, t) => Node::new("cast", "", "").kid(expr_node(a)).kid(type_node(t)),
        ExprKind::Try(a) => Node::new("try", "", "").kid(expr_node(a)),
        ExprKind::Await(a) => Node::new("await", "", "").kid(expr_node(a)),
        ExprKind::Ref(a, m) => {
            Node::new("ref", "", if *m { "mut" } else { "" }).kid(expr_node(a))
        }
        ExprKind::Deref(a) => Node::new("deref", "", "").kid(expr_node(a)),
        ExprKind::StructUpdate { name, fields, base } => {
            let mut n = Node::new("call", "", "").kid(Node::new("ident", name, ""));
            n.kids.push(Node::new("arg", "..", "").kid(expr_node(base)));
            for (fname, v) in fields {
                n.kids.push(Node::new("arg", fname, "").kid(expr_node(v)));
            }
            n
        }
        ExprKind::Asm(s) => Node::new("asm", "", s),
        ExprKind::Comptime(b) => Node::new("comptime_expr", "", "").kid(block_node(b)),
        ExprKind::SizeOf(t) => Node::new("sizeof", "", "").kid(type_node(t)),
        ExprKind::AlignOf(t) => Node::new("alignof", "", "").kid(type_node(t)),
    }
}

fn decl_node(d: &Decl) -> Node {
    let mut n = match &d.kind {
        DeclKind::Fn(f) => fn_node(f),
        DeclKind::Struct { name, generics, fields } => {
            let mut n = Node::new("struct", name, "").kid(plain_generics_node(generics));
            for (fname, ty, fpub, _) in fields {
                let mut f = Node::new("field", fname, "").kid(type_node(ty));
                f.is_pub = *fpub;
                n.kids.push(f);
            }
            n
        }
        DeclKind::Enum { name, generics, variants } => {
            let mut n = Node::new("enum", name, "").kid(plain_generics_node(generics));
            for (vname, payload, _) in variants {
                let mut v = Node::new("variant", vname, "");
                for (pname, ty) in payload {
                    v.kids.push(
                        Node::new("field", pname.as_deref().unwrap_or(""), "").kid(type_node(ty)),
                    );
                }
                n.kids.push(v);
            }
            n
        }
        DeclKind::Trait { name, generics, methods } => Node::new("trait", name, "")
            .kid(plain_generics_node(generics))
            .kids(methods.iter().map(fn_node).collect()),
        DeclKind::Impl { trait_name, type_name, generics, methods } => {
            Node::new("impl", type_name, trait_name.as_deref().unwrap_or(""))
                .kid(plain_generics_node(generics))
                .kids(methods.iter().map(fn_node).collect())
        }
        DeclKind::Const { name, ty, value } => Node::new("const", name, "")
            .kid(opt(ty, type_node))
            .kid(expr_node(value)),
        DeclKind::Extern { lib, fns } => {
            Node::new("extern", lib, "").kids(fns.iter().map(fn_node).collect())
        }
        DeclKind::Macro { name, params, body } => {
            let mut n = Node::new("macro", name, "").kid(expr_node(body));
            n.names = params.clone();
            n
        }
        DeclKind::Import { path, alias, .. } => {
            Node::new("import", &path.join("."), alias.as_deref().unwrap_or(""))
        }
    };
    n.module = d.module.clone();
    // fn nodes already carry is_pub from FnDecl; decl pub_ is the same flag
    n.is_pub = d.pub_;
    if !matches!(d.kind, DeclKind::Fn(_)) {
        let mut names = attr_names(&d.attrs);
        names.extend(n.names.iter().cloned());
        n.names = names;
    }
    n
}

pub fn dump_ast(program: &Program) -> String {
    let root = Node::new("program", "", "").kids(program.decls.iter().map(decl_node).collect());
    let mut out = String::new();
    root.render(&mut out);
    out.push('\n');
    out
}
