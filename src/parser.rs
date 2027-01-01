use crate::ast::*;
use crate::diag::{BResult, Diagnostic, Span};
use crate::lexer::{lex, StrTokPart, Tok, Token};

/// Maximum nesting depth (expressions, blocks, patterns, types) and
/// maximum length of an operator/postfix chain. Without a limit,
/// adversarial input like 5000 nested parentheses overflowed the
/// compiler's own stack and aborted the process (SIGABRT) instead of
/// producing a diagnostic. 256 is far beyond hand-written code.
pub const MAX_DEPTH: usize = 256;

pub fn parse(src: &str, file: &str) -> BResult<Program> {
    let tokens = lex(src, file)?;
    let mut p = Parser { tokens, pos: 0, file: file.to_string(), depth: 0 };
    p.program()
}

/// Parse a single expression (for string interpolation).
#[allow(dead_code)] // kept as the depth-0 entry point
pub fn parse_expr_src(src: &str, file: &str, line: u32) -> BResult<Expr> {
    parse_expr_src_depth(src, file, line, 0)
}

fn parse_expr_src_depth(src: &str, file: &str, line: u32, depth: usize) -> BResult<Expr> {
    let tokens = lex(src, file)?;
    let mut p = Parser { tokens, pos: 0, file: file.to_string(), depth };
    let mut e = p.expr()?;
    fix_lines(&mut e, line);
    Ok(e)
}

fn fix_lines(e: &mut Expr, line: u32) {
    e.span.line = line;
    match &mut e.kind {
        ExprKind::Binary(a, _, b) => {
            fix_lines(a, line);
            fix_lines(b, line);
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Try(a) | ExprKind::Ref(a, _)
        | ExprKind::Deref(a) | ExprKind::Cast(a, _) | ExprKind::Await(a) => fix_lines(a, line),
        ExprKind::Call { callee, args } => {
            fix_lines(callee, line);
            for a in args {
                fix_lines(&mut a.value, line);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            fix_lines(recv, line);
            for a in args {
                fix_lines(&mut a.value, line);
            }
        }
        ExprKind::Index(a, b) => {
            fix_lines(a, line);
            fix_lines(b, line);
        }
        _ => {}
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    file: String,
    depth: usize,
}

impl Parser {
    fn cur(&self) -> &Tok {
        &self.tokens[self.pos.min(self.tokens.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.tokens[self.pos.min(self.tokens.len() - 1)].span.clone()
    }
    fn bump(&mut self) -> Token {
        let t = self.tokens[self.pos.min(self.tokens.len() - 1)].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn at_sym(&self, s: &str) -> bool {
        matches!(self.cur(), Tok::Sym(x) if x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        if self.at_sym(s) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, s: &str) -> BResult<()> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(self.err_here(&format!("expected '{}', found {}", s, self.describe())))
        }
    }
    fn at_kw(&self, kw: &str) -> bool {
        matches!(self.cur(), Tok::Ident(x) if x == kw)
    }
    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.at_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn describe(&self) -> String {
        match self.cur() {
            Tok::Ident(n) => format!("'{}'", n),
            Tok::Int(v) => format!("'{}'", v),
            Tok::Float(v) => format!("'{}'", v),
            Tok::Str(_) => "a string".into(),
            Tok::Char(c) => format!("'{}'", c),
            Tok::Sym(s) => format!("'{}'", s),
            Tok::Newline => "end of line".into(),
            Tok::Indent => "an indented block".into(),
            Tok::Dedent => "end of block".into(),
            Tok::Eof => "end of file".into(),
        }
    }
    fn err_here(&self, msg: &str) -> Diagnostic {
        Diagnostic::new(self.span(), "E2001", msg.to_string())
    }
    fn depth_err(&self) -> Diagnostic {
        Diagnostic::new(
            self.span(),
            "E2007",
            format!("source is nested too deeply (limit {} levels)", MAX_DEPTH),
        )
        .hint("split the expression or block into smaller pieces")
    }
    fn enter(&mut self) -> BResult<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(self.depth_err());
        }
        Ok(())
    }
    fn ident(&mut self) -> BResult<(String, Span)> {
        let span = self.span();
        match self.cur().clone() {
            Tok::Ident(n) => {
                if crate::lexer::KEYWORDS.contains(&n.as_str()) && n != "self" && n != "Self" {
                    return Err(Diagnostic::new(span, "E2002", format!("'{}' is a keyword and cannot be a name", n))
                        .hint("pick a different name"));
                }
                self.bump();
                Ok((n, span))
            }
            _ => Err(self.err_here(&format!("expected a name, found {}", self.describe()))),
        }
    }
    fn any_ident(&mut self) -> BResult<(String, Span)> {
        let span = self.span();
        match self.cur().clone() {
            Tok::Ident(n) => {
                self.bump();
                Ok((n, span))
            }
            _ => Err(self.err_here(&format!("expected a name, found {}", self.describe()))),
        }
    }
    fn skip_newlines(&mut self) {
        while matches!(self.cur(), Tok::Newline) {
            self.bump();
        }
    }
    fn expect_newline(&mut self) -> BResult<()> {
        if self.pos > 0 && matches!(self.tokens[self.pos - 1].tok, Tok::Dedent) {
            return Ok(());
        }
        if matches!(self.cur(), Tok::Newline) {
            self.bump();
            Ok(())
        } else if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
            Ok(())
        } else {
            Err(self.err_here(&format!("expected end of line, found {}", self.describe()))
                .hint("one statement per line in Bone"))
        }
    }

    fn program(&mut self) -> BResult<Program> {
        let mut decls = Vec::new();
        loop {
            self.skip_newlines();
            if matches!(self.cur(), Tok::Eof) {
                break;
            }
            decls.push(self.decl()?);
        }
        Ok(Program { decls })
    }

    fn attributes(&mut self) -> BResult<Vec<Attribute>> {
        let mut attrs = Vec::new();
        while self.at_sym("#") {
            let span = self.span();
            self.bump();
            self.expect_sym("[")?;
            let (name, _) = self.any_ident()?;
            let mut args = Vec::new();
            if self.eat_sym("(") {
                loop {
                    match self.cur().clone() {
                        Tok::Str(parts) => {
                            self.bump();
                            let mut s = String::new();
                            for p in parts {
                                if let StrTokPart::Text(t) = p {
                                    s.push_str(&t);
                                }
                            }
                            args.push(s);
                        }
                        Tok::Ident(n) => {
                            self.bump();
                            args.push(n);
                        }
                        Tok::Int(v) => {
                            self.bump();
                            args.push(v.to_string());
                        }
                        _ => break,
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                self.expect_sym(")")?;
            }
            self.expect_sym("]")?;
            self.expect_newline()?;
            attrs.push(Attribute { name, args, span });
        }
        Ok(attrs)
    }


    /// Consume a closing '>' of a generic argument list. The lexer emits
    /// '>>' as one shift token, so nested generics like Vec<Vec<Int>>
    /// arrive as a single '>>': split it, consuming one '>' and leaving
    /// the other for the outer list.
    fn eat_gt(&mut self) -> bool {
        if self.at_sym(">") {
            self.bump();
            true
        } else if self.at_sym(">>") {
            let span = self.span();
            self.tokens[self.pos] = Token { tok: Tok::Sym(">".to_string()), span };
            true
        } else {
            false
        }
    }
    fn expect_gt(&mut self) -> BResult<()> {
        if self.eat_gt() {
            Ok(())
        } else {
            Err(self.err_here(&format!("expected '>', found {}", self.describe())))
        }
    }
    fn generics(&mut self) -> BResult<Vec<(String, Vec<String>)>> {
        let mut out = Vec::new();
        if self.eat_sym("<") {
            loop {
                let (name, _) = self.ident()?;
                let mut bounds = Vec::new();
                if self.eat_sym(":") {
                    loop {
                        // trait bound may be qualified: T: a.Show
                        let mut b = self.any_ident()?.0;
                        while self.eat_sym(".") {
                            b.push('.');
                            b.push_str(&self.any_ident()?.0);
                        }
                        bounds.push(b);
                        if !self.eat_sym("+") {
                            break;
                        }
                    }
                }
                out.push((name, bounds));
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.expect_gt()?;
        }
        Ok(out)
    }

    /// A possibly module-qualified name: `Point`, `a.Point`,
    /// `game.player.Player`. Stored dotted; the checker resolves the
    /// qualifier to a module.
    fn dotted_name(&mut self) -> BResult<String> {
        let mut name = self.any_ident()?.0;
        while self.eat_sym(".") {
            name.push('.');
            name.push_str(&self.any_ident()?.0);
        }
        Ok(name)
    }

    fn decl(&mut self) -> BResult<Decl> {
        let attrs = self.attributes()?;
        let span = self.span();
        let pub_ = self.eat_kw("pub");
        let kind = if self.at_kw("import") {
            self.bump();
            let mut path = vec![self.any_ident()?.0];
            while self.eat_sym(".") {
                path.push(self.any_ident()?.0);
            }
            let alias = if self.eat_kw("as") { Some(self.ident()?.0) } else { None };
            self.expect_newline()?;
            DeclKind::Import { path, alias, resolved: None }
        } else if self.at_kw("fn")
            || ((self.at_kw("unsafe") || self.at_kw("async")) && self.peek_is_fn())
        {
            DeclKind::Fn(self.fn_decl(attrs.clone(), pub_, true)?)
        } else if self.at_kw("struct") {
            self.bump();
            let (name, _) = self.ident()?;
            let generics: Vec<String> = self.generics()?.into_iter().map(|(n, _)| n).collect();
            self.expect_sym(":")?;
            let fields = self.field_block()?;
            DeclKind::Struct { name, generics, fields }
        } else if self.at_kw("enum") {
            self.bump();
            let (name, _) = self.ident()?;
            let generics: Vec<String> = self.generics()?.into_iter().map(|(n, _)| n).collect();
            self.expect_sym(":")?;
            let variants = self.variant_block()?;
            DeclKind::Enum { name, generics, variants }
        } else if self.at_kw("trait") {
            self.bump();
            let (name, _) = self.ident()?;
            let generics: Vec<String> = self.generics()?.into_iter().map(|(n, _)| n).collect();
            self.expect_sym(":")?;
            self.expect_newline()?;
            self.expect_indent()?;
            let mut methods = Vec::new();
            while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                self.skip_newlines();
                if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                    break;
                }
                let mattrs = self.attributes()?;
                methods.push(self.fn_decl(mattrs, false, false)?);
            }
            self.eat_dedent();
            DeclKind::Trait { name, generics, methods }
        } else if self.at_kw("impl") {
            self.bump();
            let generics: Vec<String> = self.generics()?.into_iter().map(|(n, _)| n).collect();
            // impl headers accept qualified names: impl a.Show for b.Point:
            let first = self.dotted_name()?;
            // optional generic args on type: impl<T> Box<T>:
            if self.at_sym("<") {
                let _ = self.generics()?;
            }
            let (trait_name, type_name) = if self.eat_kw("for") {
                let t = self.dotted_name()?;
                if self.at_sym("<") {
                    let _ = self.generics()?;
                }
                (Some(first), t)
            } else {
                (None, first)
            };
            self.expect_sym(":")?;
            self.expect_newline()?;
            self.expect_indent()?;
            let mut methods = Vec::new();
            while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                self.skip_newlines();
                if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                    break;
                }
                let mattrs = self.attributes()?;
                let mpub = self.eat_kw("pub");
                methods.push(self.fn_decl(mattrs, mpub, true)?);
            }
            self.eat_dedent();
            DeclKind::Impl { trait_name, type_name, generics, methods }
        } else if self.at_kw("const") {
            self.bump();
            let (name, _) = self.ident()?;
            let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
            self.expect_sym("=")?;
            let value = self.expr()?;
            self.expect_newline()?;
            DeclKind::Const { name, ty, value }
        } else if self.at_kw("extern") {
            self.bump();
            let lib = match self.cur().clone() {
                Tok::Str(parts) => {
                    self.bump();
                    let mut s = String::new();
                    for p in parts {
                        if let StrTokPart::Text(t) = p {
                            s.push_str(&t);
                        }
                    }
                    s
                }
                _ => return Err(self.err_here("expected a library name string after extern, like extern \"C\":")),
            };
            self.expect_sym(":")?;
            self.expect_newline()?;
            self.expect_indent()?;
            let mut fns = Vec::new();
            while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                self.skip_newlines();
                if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                    break;
                }
                fns.push(self.fn_decl(Vec::new(), false, false)?);
            }
            self.eat_dedent();
            DeclKind::Extern { lib, fns }
        } else if self.at_kw("macro") {
            self.bump();
            let (name, _) = self.ident()?;
            self.expect_sym("(")?;
            let mut params = Vec::new();
            if !self.at_sym(")") {
                loop {
                    params.push(self.ident()?.0);
                    if !self.eat_sym(",") {
                        break;
                    }
                }
            }
            self.expect_sym(")")?;
            self.expect_sym(":")?;
            self.expect_newline()?;
            self.expect_indent()?;
            let body = self.expr()?;
            self.expect_newline()?;
            self.eat_dedent();
            DeclKind::Macro { name, params, body }
        } else if self.at_kw("comptime") {
            // comptime block at top level: consts inside become declarations
            self.bump();
            self.expect_sym(":")?;
            let stmts = self.block()?;
            // wrap as a synthetic const holder via Macro-less path: store as Const with comptime marker
            // We instead return first const and stash rest by converting: simplest is a Const decl
            // named __comptime_N is wrong; handle in loader by expanding. Here: only support consts.
            let consts: Vec<()> = Vec::new();
            for s in stmts {
                if let StmtKind::Expr(e) = s.kind {
                    let _ = e;
                }
            }
            let _ = consts;
            return Err(Diagnostic::new(span, "E2003",
                "top-level comptime: blocks are not supported; use comptime inside a function or const values")
                .hint("write const NAME = value at top level; it is evaluated at compile time"));
        } else {
            return Err(self.err_here(&format!(
                "expected a declaration (fn, struct, enum, trait, impl, const, import, extern, macro), found {}",
                self.describe()
            )));
        };
        Ok(Decl { kind, pub_, attrs, span, module: String::new() })
    }

    /// True when the tokens ahead are fn modifiers (`unsafe`, `async`,
    /// in either order) followed by `fn`.
    fn peek_is_fn(&self) -> bool {
        let mut i = self.pos + 1;
        loop {
            match self.tokens.get(i).map(|t| &t.tok) {
                Some(Tok::Ident(n)) if n == "unsafe" || n == "async" => i += 1,
                Some(Tok::Ident(n)) => return n == "fn",
                _ => return false,
            }
        }
    }

    fn expect_indent(&mut self) -> BResult<()> {
        if matches!(self.cur(), Tok::Indent) {
            self.bump();
            Ok(())
        } else {
            Err(self.err_here("expected an indented block (4 spaces) after ':'")
                .hint("indent the lines that belong to this block by 4 spaces"))
        }
    }
    fn eat_dedent(&mut self) {
        if matches!(self.cur(), Tok::Dedent) {
            self.bump();
        }
    }

    fn field_block(&mut self) -> BResult<Vec<(String, Type, bool, Span)>> {
        self.expect_newline()?;
        self.expect_indent()?;
        let mut fields = Vec::new();
        while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
            self.skip_newlines();
            if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                break;
            }
            let fpub = self.eat_kw("pub");
            let (name, span) = self.ident()?;
            self.expect_sym(":")?;
            let ty = self.type_()?;
            self.expect_newline()?;
            fields.push((name, ty, fpub, span));
        }
        self.eat_dedent();
        Ok(fields)
    }

    fn variant_block(&mut self) -> BResult<Vec<(String, Vec<(Option<String>, Type)>, Span)>> {
        self.expect_newline()?;
        self.expect_indent()?;
        let mut variants = Vec::new();
        while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
            self.skip_newlines();
            if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                break;
            }
            let (name, span) = self.ident()?;
            let mut payload = Vec::new();
            if self.eat_sym("(") {
                if !self.at_sym(")") {
                    loop {
                        // named payload: amount: Int  OR positional type
                        let save = self.pos;
                        let named = if let Tok::Ident(n) = self.cur().clone() {
                            if matches!(self.tokens.get(self.pos + 1).map(|t| &t.tok), Some(Tok::Sym(s)) if s == ":")
                                && !is_type_name(&n)
                            {
                                self.bump();
                                self.bump();
                                Some(n)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        let _ = save;
                        let ty = self.type_()?;
                        payload.push((named, ty));
                        if !self.eat_sym(",") {
                            break;
                        }
                    }
                }
                self.expect_sym(")")?;
            }
            self.expect_newline()?;
            variants.push((name, payload, span));
        }
        self.eat_dedent();
        Ok(variants)
    }

    fn fn_decl(&mut self, attrs: Vec<Attribute>, is_pub: bool, body_required: bool) -> BResult<FnDecl> {
        let span = self.span();
        // Modifiers in either order: `async fn`, `unsafe fn`,
        // `async unsafe fn`, `unsafe async fn`. Each at most once.
        let mut is_unsafe = false;
        let mut is_async = false;
        loop {
            if self.at_kw("unsafe") {
                if is_unsafe {
                    return Err(self.err_here("'unsafe' is written twice on this fn"));
                }
                is_unsafe = true;
                self.bump();
            } else if self.at_kw("async") {
                if is_async {
                    return Err(self.err_here("'async' is written twice on this fn"));
                }
                is_async = true;
                self.bump();
            } else {
                break;
            }
        }
        if !self.eat_kw("fn") {
            return Err(self.err_here(&format!("expected 'fn', found {}", self.describe())));
        }
        let (name, _) = self.ident()?;
        let generics = self.generics()?;
        self.expect_sym("(")?;
        let mut params = Vec::new();
        if !self.at_sym(")") {
            loop {
                let pspan = self.span();
                if self.at_kw("self") {
                    self.bump();
                    params.push(Param { name: "self".into(), ty: None, default: None, span: pspan });
                } else if self.at_kw("mut") {
                    self.bump();
                    let (n, _) = self.ident()?;
                    let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
                    params.push(Param { name: format!("mut {}", n), ty, default: None, span: pspan });
                } else {
                    let (n, _) = self.ident()?;
                    let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
                    let default = if self.eat_sym("=") { Some(self.expr()?) } else { None };
                    params.push(Param { name: n, ty, default, span: pspan });
                }
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        let ret = if self.eat_sym("->") { Some(self.type_()?) } else { None };
        let body = if self.at_sym(":") {
            self.bump();
            Some(self.block()?)
        } else if body_required {
            return Err(self.err_here(&format!("expected ':' and an indented body for fn {}", name))
                .hint("Bone functions look like:  fn name(x: Int) -> Int:  then indented lines"));
        } else {
            self.expect_newline()?;
            None
        };
        Ok(FnDecl {
            name,
            generics,
            params,
            ret,
            body,
            is_unsafe,
            is_async,
            is_pub,
            attrs,
            span,
            module: String::new(),
            symbol: String::new(),
        })
    }

    /// Block after ':' already consumed. Either one-line statement or newline+indent.
    fn block(&mut self) -> BResult<Vec<Stmt>> {
        self.enter()?;
        let r = self.block_inner();
        self.depth -= 1;
        r
    }

    fn block_inner(&mut self) -> BResult<Vec<Stmt>> {
        if matches!(self.cur(), Tok::Newline) {
            self.bump();
            self.expect_indent()?;
            let mut stmts = Vec::new();
            while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                self.skip_newlines();
                if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                    break;
                }
                stmts.push(self.stmt()?);
            }
            self.eat_dedent();
            Ok(stmts)
        } else {
            // one-line block: single statement
            let s = self.stmt()?;
            Ok(vec![s])
        }
    }

    fn stmt(&mut self) -> BResult<Stmt> {
        let span = self.span();
        let kind = if self.at_kw("let") {
            self.bump();
            let mutable = self.eat_kw("mut");
            let pattern = self.pattern()?;
            let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
            self.expect_sym("=")?;
            let value = self.expr()?;
            if self.eat_kw("else") {
                self.expect_sym(":")?;
                let else_block = self.block()?;
                StmtKind::LetElse { pattern, value, else_block }
            } else {
                self.expect_newline()?;
                StmtKind::Let { pattern, ty, value, mutable }
            }
        } else if self.at_kw("const") {
            // local const = immutable let with const-eval requirement checked later
            self.bump();
            let (name, nspan) = self.ident()?;
            let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
            self.expect_sym("=")?;
            let value = self.expr()?;
            self.expect_newline()?;
            StmtKind::Let {
                pattern: Pattern { kind: PatternKind::Binding(name), span: nspan },
                ty,
                value,
                mutable: false,
            }
        } else if self.at_kw("if") {
            self.bump();
            if self.eat_kw("let") {
                let pattern = self.pattern()?;
                self.expect_sym("=")?;
                let value = self.expr()?;
                self.expect_sym(":")?;
                let then = self.block()?;
                let else_ = if self.at_kw("else") {
                    self.bump();
                    self.expect_sym(":")?;
                    Some(self.block()?)
                } else {
                    None
                };
                StmtKind::IfLet { pattern, value, then, else_ }
            } else {
                let cond = self.expr()?;
                self.expect_sym(":")?;
                let then = self.block()?;
                let mut elifs = Vec::new();
                while self.at_kw("elif") {
                    self.bump();
                    let c = self.expr()?;
                    self.expect_sym(":")?;
                    let b = self.block()?;
                    elifs.push((c, b));
                }
                let else_ = if self.at_kw("else") {
                    self.bump();
                    self.expect_sym(":")?;
                    Some(self.block()?)
                } else {
                    None
                };
                StmtKind::If { cond, then, elifs, else_ }
            }
        } else if self.at_kw("while") {
            self.bump();
            if self.eat_kw("let") {
                let pattern = self.pattern()?;
                self.expect_sym("=")?;
                let value = self.expr()?;
                let label = if matches!(self.cur(), Tok::Ident(_)) { Some(self.ident()?.0) } else { None };
                self.expect_sym(":")?;
                let body = self.block()?;
                StmtKind::WhileLet { pattern, value, label, body }
            } else {
                let cond = self.expr()?;
                let label = if matches!(self.cur(), Tok::Ident(_)) { Some(self.ident()?.0) } else { None };
                self.expect_sym(":")?;
                let body = self.block()?;
                StmtKind::While { cond, label, body }
            }
        } else if self.at_kw("for") {
            self.bump();
            let pattern = self.pattern()?;
            if !self.eat_kw("in") {
                return Err(self.err_here("expected 'in' after the for variable, like: for x in items:"));
            }
            let iter = self.expr()?;
            let label = if matches!(self.cur(), Tok::Ident(_)) { Some(self.ident()?.0) } else { None };
            self.expect_sym(":")?;
            let body = self.block()?;
            StmtKind::For { pattern, iter, label, body }
        } else if self.at_kw("loop") {
            self.bump();
            let label = if matches!(self.cur(), Tok::Ident(_)) && !self.at_sym(":") {
                Some(self.ident()?.0)
            } else {
                None
            };
            self.expect_sym(":")?;
            let body = self.block()?;
            StmtKind::Loop { label, body }
        } else if self.at_kw("match") {
            self.bump();
            let scrut = self.expr()?;
            self.expect_sym(":")?;
            let arms = self.match_arms()?;
            StmtKind::Match { scrut, arms }
        } else if self.at_kw("return") {
            self.bump();
            if matches!(self.cur(), Tok::Newline | Tok::Dedent | Tok::Eof) {
                self.expect_newline()?;
                StmtKind::Return(None)
            } else {
                let e = self.expr()?;
                self.expect_newline()?;
                StmtKind::Return(Some(e))
            }
        } else if self.at_kw("break") {
            self.bump();
            let label = if matches!(self.cur(), Tok::Ident(_)) {
                Some(self.ident()?.0)
            } else {
                None
            };
            self.expect_newline()?;
            StmtKind::Break(label)
        } else if self.at_kw("continue") {
            self.bump();
            let label = if matches!(self.cur(), Tok::Ident(_)) {
                Some(self.ident()?.0)
            } else {
                None
            };
            self.expect_newline()?;
            StmtKind::Continue(label)
        } else if self.at_kw("unsafe") {
            self.bump();
            self.expect_sym(":")?;
            let body = self.block()?;
            StmtKind::Unsafe(body)
        } else if self.at_kw("comptime") {
            self.bump();
            self.expect_sym(":")?;
            let body = self.block()?;
            StmtKind::Comptime(body)
        } else {
            // expression or assignment
            let e = self.expr()?;
            let assign_op = ["=", "+=", "-=", "*=", "/=", "%="]
                .iter()
                .find(|op| self.at_sym(op))
                .map(|s| s.to_string());
            if let Some(op) = assign_op {
                self.bump();
                let value = self.expr()?;
                self.expect_newline()?;
                StmtKind::Assign {
                    target: e,
                    op: if op == "=" { None } else { Some(op.trim_end_matches('=').to_string()) },
                    value,
                }
            } else {
                self.expect_newline()?;
                StmtKind::Expr(e)
            }
        };
        Ok(Stmt { kind, span })
    }

    fn match_arms(&mut self) -> BResult<Vec<MatchArm>> {
        self.expect_newline()?;
        self.expect_indent()?;
        let mut arms = Vec::new();
        while !matches!(self.cur(), Tok::Dedent | Tok::Eof) {
            self.skip_newlines();
            if matches!(self.cur(), Tok::Dedent | Tok::Eof) {
                break;
            }
            let span = self.span();
            let pattern = self.pattern()?;
            let guard = if self.eat_kw("if") { Some(self.expr()?) } else { None };
            self.expect_sym(":")?;
            let body = self.block()?;
            arms.push(MatchArm { pattern, guard, body, span });
        }
        self.eat_dedent();
        if arms.is_empty() {
            return Err(self.err_here("match needs at least one arm"));
        }
        Ok(arms)
    }

    fn pattern(&mut self) -> BResult<Pattern> {
        self.enter()?;
        let r = self.pattern_inner();
        self.depth -= 1;
        r
    }

    fn pattern_inner(&mut self) -> BResult<Pattern> {
        let span = self.span();
        let first = self.pattern_atom()?;
        if self.at_sym("|") {
            let mut pats = vec![first];
            while self.eat_sym("|") {
                pats.push(self.pattern_atom()?);
            }
            return Ok(Pattern { kind: PatternKind::Or(pats), span });
        }
        Ok(first)
    }

    fn pattern_atom(&mut self) -> BResult<Pattern> {
        let span = self.span();
        match self.cur().clone() {
            Tok::Int(v) => {
                self.bump();
                if self.eat_sym("..=") {
                    let hi = self.int_lit()?;
                    Ok(Pattern { kind: PatternKind::Range(v, hi, true), span })
                } else if self.eat_sym("..") {
                    let hi = self.int_lit()?;
                    Ok(Pattern { kind: PatternKind::Range(v, hi, false), span })
                } else {
                    Ok(Pattern { kind: PatternKind::IntLit(v), span })
                }
            }
            Tok::Sym(s) if s == "-" => {
                self.bump();
                let v = self.int_lit()?;
                Ok(Pattern { kind: PatternKind::IntLit(-v), span })
            }
            Tok::Float(v) => {
                self.bump();
                Ok(Pattern { kind: PatternKind::FloatLit(v), span })
            }
            Tok::Str(parts) => {
                self.bump();
                let mut text = String::new();
                for p in parts {
                    match p {
                        StrTokPart::Text(t) => text.push_str(&t),
                        StrTokPart::ExprSrc(..) => {
                            return Err(Diagnostic::new(span, "E2004",
                                "string patterns cannot contain interpolation"));
                        }
                    }
                }
                Ok(Pattern { kind: PatternKind::StrLit(text), span })
            }
            Tok::Char(c) => {
                self.bump();
                Ok(Pattern { kind: PatternKind::CharLit(c), span })
            }
            Tok::Sym(s) if s == "(" => {
                self.bump();
                let mut pats = Vec::new();
                if !self.at_sym(")") {
                    loop {
                        pats.push(self.pattern()?);
                        if !self.eat_sym(",") {
                            break;
                        }
                    }
                }
                self.expect_sym(")")?;
                if pats.len() == 1 {
                    Ok(pats.into_iter().next().unwrap())
                } else {
                    Ok(Pattern { kind: PatternKind::Tuple(pats), span })
                }
            }
            Tok::Ident(name) => {
                if name == "_" {
                    self.bump();
                    return Ok(Pattern { kind: PatternKind::Wildcard, span });
                }
                if name == "true" || name == "false" {
                    self.bump();
                    return Ok(Pattern { kind: PatternKind::BoolLit(name == "true"), span });
                }
                // variant path: Enum.Variant(bindings) or Some(x) / Ok(x) / Err(x)
                let mut path = vec![name];
                self.bump();
                while self.at_sym(".") {
                    // only consume .Ident if it looks like a variant path (capitalized or followed by '(')
                    let save = self.pos;
                    self.bump();
                    match self.cur().clone() {
                        Tok::Ident(n2) => {
                            path.push(n2);
                            self.bump();
                        }
                        _ => {
                            self.pos = save;
                            break;
                        }
                    }
                }
                if self.at_sym("(") {
                    self.bump();
                    let mut bindings = Vec::new();
                    if !self.at_sym(")") {
                        loop {
                            bindings.push(self.pattern()?);
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                    }
                    self.expect_sym(")")?;
                    return Ok(Pattern { kind: PatternKind::Variant { path, bindings }, span });
                }
                if path.len() > 1 {
                    // unit variant pattern like Event.LevelUp
                    return Ok(Pattern { kind: PatternKind::Variant { path, bindings: Vec::new() }, span });
                }
                let name = path.into_iter().next().unwrap();
                if name.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
                    // capitalized bare name = unit variant (e.g. None)
                    return Ok(Pattern {
                        kind: PatternKind::Variant { path: vec![name], bindings: Vec::new() },
                        span,
                    });
                }
                Ok(Pattern { kind: PatternKind::Binding(name), span })
            }
            _ => Err(self.err_here(&format!("expected a pattern, found {}", self.describe()))),
        }
    }

    fn int_lit(&mut self) -> BResult<i64> {
        // Iterative: a long run of '-' must not recurse.
        let mut neg = false;
        let mut signs = 0usize;
        while self.at_sym("-") {
            self.bump();
            neg = !neg;
            signs += 1;
            if signs > MAX_DEPTH {
                return Err(self.depth_err());
            }
        }
        match self.cur().clone() {
            Tok::Int(v) => {
                self.bump();
                Ok(if neg { -v } else { v })
            }
            _ => Err(self.err_here("expected an integer")),
        }
    }

    // ---- types ----
    fn type_(&mut self) -> BResult<Type> {
        self.enter()?;
        let r = self.type_inner();
        self.depth -= 1;
        r
    }

    fn type_inner(&mut self) -> BResult<Type> {
        let span = self.span();
        if self.eat_sym("&") {
            let m = self.eat_kw("mut");
            let inner = self.type_()?;
            return Ok(Type::Ref(Box::new(inner), m));
        }
        if self.eat_sym("*") {
            let m = self.eat_kw("mut");
            let inner = self.type_()?;
            return Ok(Type::Ptr(Box::new(inner), m));
        }
        if self.eat_sym("[") {
            let inner = self.type_()?;
            if self.eat_sym(";") {
                let n = self.int_lit()?;
                if n < 0 {
                    return Err(Diagnostic::new(span, "E2005", "array length cannot be negative"));
                }
                self.expect_sym("]")?;
                return Ok(Type::Array(Box::new(inner), n as usize));
            }
            self.expect_sym("]")?;
            return Ok(Type::Slice(Box::new(inner)));
        }
        if self.eat_sym("(") {
            if self.eat_sym(")") {
                return Ok(Type::Unit);
            }
            let mut ts = vec![self.type_()?];
            while self.eat_sym(",") {
                ts.push(self.type_()?);
            }
            self.expect_sym(")")?;
            if ts.len() == 1 {
                return Ok(ts.into_iter().next().unwrap());
            }
            return Ok(Type::Tuple(ts));
        }
        if self.at_kw("fn") {
            self.bump();
            self.expect_sym("(")?;
            let mut ps = Vec::new();
            if !self.at_sym(")") {
                loop {
                    ps.push(self.type_()?);
                    if !self.eat_sym(",") {
                        break;
                    }
                }
            }
            self.expect_sym(")")?;
            let ret = if self.eat_sym("->") { self.type_()? } else { Type::Unit };
            return Ok(Type::FnT(ps, Box::new(ret)));
        }
        // qualified type: a.Point, game.player.Player<T> (stored dotted;
        // the checker canonicalizes it in the module where it was written)
        let name = self.dotted_name()?;
        let mut args = Vec::new();
        if self.eat_sym("<") {
            loop {
                args.push(self.type_()?);
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.expect_gt()?;
        }
        Ok(match (name.as_str(), args.len()) {
            ("Int", 0) => Type::Int,
            ("Float", 0) => Type::Float,
            ("Bool", 0) => Type::Bool,
            ("String", 0) => Type::StringT,
            ("Char", 0) => Type::Char,
            ("Byte", 0) => Type::Byte,
            ("Json", 0) => Type::Json,
            ("Unit", 0) => Type::Unit,
            ("Vec", 1) => Type::VecT(Box::new(args.into_iter().next().unwrap())),
            ("Map", 2) => {
                let mut it = args.into_iter();
                Type::MapT(Box::new(it.next().unwrap()), Box::new(it.next().unwrap()))
            }
            ("Option", 1) => Type::OptionT(Box::new(args.into_iter().next().unwrap())),
            ("Result", 2) => {
                let mut it = args.into_iter();
                Type::ResultT(Box::new(it.next().unwrap()), Box::new(it.next().unwrap()))
            }
            ("I8" | "I16" | "I32" | "I64" | "U8" | "U16" | "U32" | "U64" | "F32" | "F64", 0) => {
                Type::Exact(name)
            }
            _ => Type::Named(name, args),
        })
    }

    // ---- expressions ----
    pub fn expr(&mut self) -> BResult<Expr> {
        self.enter()?;
        let r = self.ternary();
        self.depth -= 1;
        r
    }

    fn ternary(&mut self) -> BResult<Expr> {
        let span = self.span();
        let value = self.range_expr()?;
        if self.at_kw("if") {
            self.bump();
            let cond = self.range_expr()?;
            if !self.eat_kw("else") {
                return Err(self.err_here("expected 'else' in conditional expression: value if cond else other"));
            }
            let else_ = self.expr()?;
            return Ok(Expr::new(
                ExprKind::Ternary { value: Box::new(value), cond: Box::new(cond), else_: Box::new(else_) },
                span,
            ));
        }
        Ok(value)
    }

    fn range_expr(&mut self) -> BResult<Expr> {
        let span = self.span();
        let lo = self.logic_or()?;
        if self.at_sym("..=") || self.at_sym("..") {
            let inclusive = self.at_sym("..=");
            self.bump();
            let hi = self.logic_or()?;
            return Ok(Expr::new(ExprKind::Range { lo: Box::new(lo), hi: Box::new(hi), inclusive }, span));
        }
        Ok(lo)
    }

    fn binary_level<F>(&mut self, ops: &[&str], mut next: F) -> BResult<Expr>
    where
        F: FnMut(&mut Self) -> BResult<Expr>,
    {
        let mut lhs = next(self)?;
        let mut chain = 0usize;
        loop {
            chain += 1;
            if chain > MAX_DEPTH {
                return Err(self.depth_err());
            }
            let op = ops
                .iter()
                .find(|op| self.at_sym(op) || self.at_kw(op))
                .map(|s| match *s {
                    "and" => "&&".to_string(),
                    "or" => "||".to_string(),
                    other => other.to_string(),
                });
            match op {
                Some(op) => {
                    let span = self.span();
                    self.bump();
                    let rhs = next(self)?;
                    lhs = Expr::new(ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)), span);
                }
                None => break,
            }
        }
        Ok(lhs)
    }

    fn logic_or(&mut self) -> BResult<Expr> {
        self.binary_level(&["||", "or"], |p| p.logic_and())
    }
    fn logic_and(&mut self) -> BResult<Expr> {
        self.binary_level(&["&&", "and"], |p| p.comparison())
    }
    fn comparison(&mut self) -> BResult<Expr> {
        let lhs = self.bit_or()?;
        let ops = ["==", "!=", "<=", ">=", "<", ">"];
        if let Some(op) = ops.iter().find(|op| self.at_sym(op)).map(|s| s.to_string()) {
            let span = self.span();
            self.bump();
            let rhs = self.bit_or()?;
            if ops.iter().any(|o| self.at_sym(o)) {
                return Err(Diagnostic::new(span, "E2006", "comparisons cannot be chained in Bone")
                    .hint("write a < b && b < c instead of a < b < c"));
            }
            return Ok(Expr::new(ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)), span));
        }
        Ok(lhs)
    }
    fn bit_or(&mut self) -> BResult<Expr> {
        // '|' alone; careful not to eat closure bars — closures only start in primary position
        self.binary_level(&["|"], |p| p.bit_xor())
    }
    fn bit_xor(&mut self) -> BResult<Expr> {
        self.binary_level(&["^"], |p| p.bit_and())
    }
    fn bit_and(&mut self) -> BResult<Expr> {
        self.binary_level(&["&"], |p| p.shift())
    }
    fn shift(&mut self) -> BResult<Expr> {
        self.binary_level(&["<<", ">>"], |p| p.additive())
    }
    fn additive(&mut self) -> BResult<Expr> {
        self.binary_level(&["+", "-"], |p| p.multiplicative())
    }
    fn multiplicative(&mut self) -> BResult<Expr> {
        self.binary_level(&["*", "/", "%"], |p| p.unary())
    }

    fn unary(&mut self) -> BResult<Expr> {
        self.enter()?;
        let r = self.unary_inner();
        self.depth -= 1;
        r
    }

    fn unary_inner(&mut self) -> BResult<Expr> {
        let span = self.span();
        if self.at_kw("await") {
            self.bump();
            let e = self.unary()?;
            // Note: `await load()?` parses as await (load()?) and is a
            // type error; write `(await load())?` for Result futures.
            return Ok(Expr::new(ExprKind::Await(Box::new(e)), span));
        }
        if self.at_kw("not") {
            self.bump();
            let e = self.unary()?;
            return Ok(Expr::new(ExprKind::Unary("!".to_string(), Box::new(e)), span));
        }
        if self.at_sym("!") || self.at_sym("-") || self.at_sym("~") {
            let op = match self.bump().tok {
                Tok::Sym(s) => s,
                _ => unreachable!(),
            };
            let e = self.unary()?;
            return Ok(Expr::new(ExprKind::Unary(op, Box::new(e)), span));
        }
        if self.at_sym("*") {
            self.bump();
            let e = self.unary()?;
            return Ok(Expr::new(ExprKind::Deref(Box::new(e)), span));
        }
        if self.at_sym("&") {
            self.bump();
            let m = self.eat_kw("mut");
            let e = self.unary()?;
            return Ok(Expr::new(ExprKind::Ref(Box::new(e), m), span));
        }
        let mut e = self.postfix()?;
        if self.at_kw("as") {
            self.bump();
            let ty = self.type_()?;
            e = Expr::new(ExprKind::Cast(Box::new(e), ty), span);
        }
        Ok(e)
    }

    fn postfix(&mut self) -> BResult<Expr> {
        let mut e = self.primary()?;
        let mut chain = 0usize;
        loop {
            chain += 1;
            if chain > MAX_DEPTH {
                return Err(self.depth_err());
            }
            let span = self.span();
            if self.at_sym("(") {
                // call — but not if this is a new statement starting with '(' on next line:
                // lexer keeps brackets across lines only inside brackets, so '(' here is same logical line
                let args = self.call_args()?;
                e = Expr::new(ExprKind::Call { callee: Box::new(e), args }, span);
            } else if self.at_sym("[") {
                self.bump();
                let idx = self.expr()?;
                self.expect_sym("]")?;
                e = Expr::new(ExprKind::Index(Box::new(e), Box::new(idx)), span);
            } else if self.at_sym(".") {
                // field or method; '..' is a different token so safe
                self.bump();
                // tuple index .0
                if let Tok::Int(v) = self.cur().clone() {
                    self.bump();
                    e = Expr::new(ExprKind::Field(Box::new(e), v.to_string()), span);
                    continue;
                }
                let (name, _) = self.any_ident()?;
                if self.at_sym("(") {
                    let args = self.call_args()?;
                    e = Expr::new(ExprKind::Method { recv: Box::new(e), name, args }, span);
                } else {
                    e = Expr::new(ExprKind::Field(Box::new(e), name), span);
                }
            } else if self.at_sym("?") {
                self.bump();
                e = Expr::new(ExprKind::Try(Box::new(e)), span);
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn call_args(&mut self) -> BResult<Vec<Arg>> {
        self.expect_sym("(")?;
        let mut args = Vec::new();
        if !self.at_sym(")") {
            loop {
                // named arg: ident = expr  (but not ==)
                let named = if let Tok::Ident(n) = self.cur().clone() {
                    if matches!(self.tokens.get(self.pos + 1).map(|t| &t.tok), Some(Tok::Sym(s)) if s == "=") {
                        self.bump();
                        self.bump();
                        Some(n)
                    } else {
                        None
                    }
                } else {
                    None
                };
                // struct update ..base
                if self.at_sym("..") && named.is_none() {
                    let span = self.span();
                    self.bump();
                    let base = self.expr()?;
                    args.push(Arg {
                        name: Some("..".to_string()),
                        value: base,
                    });
                    let _ = span;
                } else {
                    let value = self.expr()?;
                    args.push(Arg { name: named, value });
                }
                if !self.eat_sym(",") {
                    break;
                }
                if self.at_sym(")") {
                    break; // trailing comma
                }
            }
        }
        self.expect_sym(")")?;
        Ok(args)
    }

    fn primary(&mut self) -> BResult<Expr> {
        let span = self.span();
        if self.at_kw("comptime") {
            self.bump();
            self.expect_sym(":")?;
            let body = self.block()?;
            return Ok(Expr::new(ExprKind::Comptime(body), span));
        }
        match self.cur().clone() {
            Tok::Int(v) => {
                self.bump();
                Ok(Expr::new(ExprKind::IntLit(v), span))
            }
            Tok::Float(v) => {
                self.bump();
                Ok(Expr::new(ExprKind::FloatLit(v), span))
            }
            Tok::Char(c) => {
                self.bump();
                Ok(Expr::new(ExprKind::CharLit(c), span))
            }
            Tok::Str(parts) => {
                self.bump();
                let mut out = Vec::new();
                for p in parts {
                    match p {
                        StrTokPart::Text(t) => out.push(StrPart::Text(t)),
                        StrTokPart::ExprSrc(src, line, _col) => {
                            let e = parse_expr_src_depth(&src, &self.file, line, self.depth)?;
                            out.push(StrPart::Expr(Box::new(e)));
                        }
                    }
                }
                Ok(Expr::new(ExprKind::StrLit(out), span))
            }
            Tok::Sym(s) if s == "(" => {
                self.bump();
                if self.eat_sym(")") {
                    return Ok(Expr::new(ExprKind::TupleLit(Vec::new()), span));
                }
                let first = self.expr()?;
                if self.eat_sym(",") {
                    let mut items = vec![first];
                    if !self.at_sym(")") {
                        loop {
                            items.push(self.expr()?);
                            if !self.eat_sym(",") {
                                break;
                            }
                            if self.at_sym(")") {
                                break;
                            }
                        }
                    }
                    self.expect_sym(")")?;
                    return Ok(Expr::new(ExprKind::TupleLit(items), span));
                }
                self.expect_sym(")")?;
                Ok(first)
            }
            Tok::Sym(s) if s == "[" => {
                self.bump();
                let mut items = Vec::new();
                if !self.at_sym("]") {
                    loop {
                        items.push(self.expr()?);
                        if !self.eat_sym(",") {
                            break;
                        }
                        if self.at_sym("]") {
                            break;
                        }
                    }
                }
                self.expect_sym("]")?;
                Ok(Expr::new(ExprKind::VecLit(items), span))
            }
            Tok::Sym(s) if s == "{" => {
                self.bump();
                let mut pairs = Vec::new();
                if !self.at_sym("}") {
                    loop {
                        let k = self.expr()?;
                        self.expect_sym(":")?;
                        let v = self.expr()?;
                        pairs.push((k, v));
                        if !self.eat_sym(",") {
                            break;
                        }
                        if self.at_sym("}") {
                            break;
                        }
                    }
                }
                self.expect_sym("}")?;
                Ok(Expr::new(ExprKind::MapLit(pairs), span))
            }
            Tok::Sym(s) if s == "|" => {
                // closure |x: Int, y| expr
                self.bump();
                let mut params = Vec::new();
                if !self.at_sym("|") {
                    loop {
                        let pspan = self.span();
                        let (n, _) = self.ident()?;
                        let ty = if self.eat_sym(":") { Some(self.type_()?) } else { None };
                        params.push(Param { name: n, ty, default: None, span: pspan });
                        if !self.eat_sym(",") {
                            break;
                        }
                    }
                }
                self.expect_sym("|")?;
                let body = self.expr()?;
                Ok(Expr::new(ExprKind::Closure { params, body: Box::new(body) }, span))
            }
            Tok::Sym(s) if s == "||" => {
                self.bump();
                let body = self.expr()?;
                Ok(Expr::new(ExprKind::Closure { params: Vec::new(), body: Box::new(body) }, span))
            }
            Tok::Ident(name) => {
                if name == "true" || name == "false" {
                    self.bump();
                    return Ok(Expr::new(ExprKind::BoolLit(name == "true"), span));
                }
                if name == "match" {
                    self.bump();
                    let scrut = self.expr()?;
                    self.expect_sym(":")?;
                    let arms = self.match_arms()?;
                    return Ok(Expr::new(ExprKind::MatchExpr { scrut: Box::new(scrut), arms }, span));
                }
                if name == "asm!" {
                    self.bump();
                    self.expect_sym("(")?;
                    let text = match self.cur().clone() {
                        Tok::Str(parts) => {
                            self.bump();
                            let mut s = String::new();
                            for p in parts {
                                if let StrTokPart::Text(t) = p {
                                    s.push_str(&t);
                                }
                            }
                            s
                        }
                        _ => return Err(self.err_here("asm! takes a string, like asm!(\"nop\")")),
                    };
                    self.expect_sym(")")?;
                    return Ok(Expr::new(ExprKind::Asm(text), span));
                }
                if name == "size_of" || name == "align_of" {
                    self.bump();
                    self.expect_sym("<")?;
                    let ty = self.type_()?;
                    self.expect_gt()?;
                    self.expect_sym("(")?;
                    self.expect_sym(")")?;
                    return Ok(Expr::new(
                        if name == "size_of" { ExprKind::SizeOf(ty) } else { ExprKind::AlignOf(ty) },
                        span,
                    ));
                }
                self.bump();
                Ok(Expr::new(ExprKind::Ident(name), span))
            }
            _ => Err(self.err_here(&format!("expected an expression, found {}", self.describe()))),
        }
    }
}

fn is_type_name(n: &str) -> bool {
    matches!(
        n,
        "Int" | "Float" | "Bool" | "String" | "Char" | "Byte" | "Vec" | "Map" | "Option" | "Result"
            | "Json" | "I8" | "I16" | "I32" | "I64" | "U8" | "U16" | "U32" | "U64" | "F32" | "F64"
    ) || n.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_player() {
        let src = "struct Player:\n    name: String\n    hp: Int\n\nfn main():\n    let mut hero = Player(name=\"Elon\", hp=100)\n    println(\"{hero.name} {hero.hp}\")\n";
        let p = parse(src, "t.bone").unwrap();
        assert_eq!(p.decls.len(), 2);
    }
    #[test]
    fn parse_match_enum() {
        let src = "enum E:\n    A(x: Int)\n    B\n\nfn f(e: E) -> Int:\n    match e:\n        E.A(x):\n            return x\n        E.B:\n            return 0\n";
        parse(src, "t.bone").unwrap();
    }
    #[test]
    fn one_line_if() {
        parse("fn f(x: Int) -> Int:\n    if x > 0: return x\n    return 0\n", "t.bone").unwrap();
    }
    #[test]
    fn closure_and_ternary() {
        parse("fn main():\n    let d = |x: Int| x * 2\n    let s = \"a\" if true else \"b\"\n    println(d(2))\n", "t.bone").unwrap();
    }
    #[test]
    fn chained_compare_error() {
        assert!(parse("fn main():\n    let x = 1 < 2 < 3\n", "t.bone").is_err());
    }
}
