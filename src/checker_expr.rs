use crate::ast::*;
use crate::checker::{
    flatten_path, future_type, subst_generics, Checker, ConstVal, FnLookup, QualifierLookup,
    Resolved, TypeLookup,
};
use crate::diag::{BResult, Diagnostic};
use std::collections::HashSet;

impl Checker {
    pub(crate) fn expr(&mut self, e: &Expr, expected: Option<&Type>) -> BResult<Type> {
        let ty = self.expr_inner(e, expected)?;
        let resolved = self.resolve(&ty);
        self.ann.types.insert(e.id, resolved.clone());
        Ok(resolved)
    }

    fn expr_inner(&mut self, e: &Expr, expected: Option<&Type>) -> BResult<Type> {
        match &e.kind {
            ExprKind::IntLit(_) => Ok(expected
                .filter(|t| t.is_int_like())
                .cloned()
                .unwrap_or(Type::Int)),
            ExprKind::FloatLit(_) => Ok(Type::Float),
            ExprKind::BoolLit(_) => Ok(Type::Bool),
            ExprKind::CharLit(_) => Ok(Type::Char),
            ExprKind::StrLit(parts) => {
                for p in parts {
                    if let StrPart::Expr(inner) = p {
                        self.expr(inner, None)?;
                    }
                }
                Ok(Type::StringT)
            }
            ExprKind::Ident(name) => {
                if let Some(info) = self.lookup(name) {
                    return Ok(info.ty);
                }
                if let Some(cv) = self.ann.consts.get(name).cloned() {
                    return Ok(match cv {
                        ConstVal::Int(_) => Type::Int,
                        ConstVal::Float(_) => Type::Float,
                        ConstVal::Bool(_) => Type::Bool,
                        ConstVal::Str(_) => Type::StringT,
                        ConstVal::Vec(items) => {
                            let elem = items.first().map(|v| match v {
                                ConstVal::Int(_) => Type::Int,
                                ConstVal::Float(_) => Type::Float,
                                ConstVal::Bool(_) => Type::Bool,
                                ConstVal::Str(_) => Type::StringT,
                                ConstVal::Vec(_) => Type::VecT(Box::new(Type::Int)),
                            }).unwrap_or(Type::Int);
                            Type::VecT(Box::new(elem))
                        }
                    });
                }
                if name == "None" {
                    let inner = self.fresh();
                    self.ann.calls.insert(e.id, Resolved::VariantCtor("Option".into(), 0));
                    return Ok(Type::OptionT(Box::new(inner)));
                }
                match self.lookup_fn(name) {
                    FnLookup::Found(f) => {
                        // function as value
                        return Ok(self.fn_value_type(e, &f));
                    }
                    FnLookup::Ambiguous(modules) => {
                        return Err(self.ambiguous_fn_err(&e.span, name, &modules));
                    }
                    FnLookup::Private(f) => {
                        return Err(Diagnostic::new(e.span.clone(), "E3115",
                            format!("fn {} is private to module {}", name, f.module))
                            .hint("mark it pub fn in its file"));
                    }
                    FnLookup::NotFound => {}
                }
                Err(Diagnostic::new(e.span.clone(), "E3101", format!("unknown name '{}'", name))
                    .with_suggestion(self.suggest_visible(name), "check the spelling, or declare it with let first"))
            }
            ExprKind::Path(_) => Err(Diagnostic::new(e.span.clone(), "E3101", "unexpected path")),
            ExprKind::Binary(a, op, b) => {
                // short-circuit still type-checks both sides
                let lt = self.expr(a, None)?;
                let rt = self.expr(b, Some(&lt))?;
                self.binary_type(op, &lt, &rt, &e.span)
            }
            ExprKind::Unary(op, inner) => {
                let t = self.expr(inner, None)?;
                match op.as_str() {
                    "!" => {
                        self.unify(&Type::Bool, &t, &e.span, "after !")?;
                        Ok(Type::Bool)
                    }
                    "-" => {
                        if t.is_numeric() || matches!(t, Type::Var(_)) {
                            if matches!(t, Type::Var(_)) {
                                self.unify(&t, &Type::Int, &e.span, "after -")?;
                                return Ok(Type::Int);
                            }
                            Ok(t)
                        } else {
                            Err(Diagnostic::new(e.span.clone(), "E3102",
                                format!("cannot negate {}", t.display())))
                        }
                    }
                    "~" => {
                        if t.is_int_like() {
                            Ok(t)
                        } else {
                            Err(Diagnostic::new(e.span.clone(), "E3102",
                                format!("~ needs an integer, found {}", t.display())))
                        }
                    }
                    _ => Err(Diagnostic::new(e.span.clone(), "E3102", format!("unknown unary {}", op))),
                }
            }
            ExprKind::Deref(inner) => {
                self.require_unsafe(&e.span, "dereferencing a raw pointer")?;
                let t = self.expr(inner, None)?;
                match self.resolve(&t) {
                    Type::Ptr(elem, _) | Type::Ref(elem, _) => Ok(*elem),
                    other => Err(Diagnostic::new(e.span.clone(), "E3103",
                        format!("cannot dereference {}", other.display()))
                        .hint("only *T raw pointers and &T references can be dereferenced")),
                }
            }
            ExprKind::Ref(inner, mutable) => {
                let t = self.expr(inner, None)?;
                Ok(Type::Ref(Box::new(t), *mutable))
            }
            ExprKind::Cast(inner, target) => {
                let target = self.canon_type(target, &e.span)?;
                let t = self.expr(inner, None)?;
                let t = self.resolve(&t);
                if matches!(target, Type::Ptr(_, _)) {
                    self.require_unsafe(&e.span, "casting to a raw pointer")?;
                }
                let ok = (t.is_numeric() && target.is_numeric())
                    || (matches!(t, Type::Ptr(_, _)) && (matches!(target, Type::Ptr(_, _)) || target == Type::Int))
                    || (t == Type::Int && matches!(target, Type::Ptr(_, _)))
                    || t == target
                    || matches!(t, Type::Var(_));
                if !ok {
                    return Err(Diagnostic::new(e.span.clone(), "E3104",
                        format!("cannot cast {} as {}", t.display(), target.display()))
                        .hint("as casts are for numeric sizes and pointers; use to_string/to_float/to_int otherwise"));
                }
                Ok(target)
            }
            ExprKind::Await(inner) => {
                if !self.current_async {
                    return Err(Diagnostic::new(e.span.clone(), "E3123",
                        "await is only allowed inside an async fn")
                        .hint("mark the enclosing function async fn, or wait synchronously with async.block_on(future)"));
                }
                let inner_expected = expected.map(|t| future_type(t.clone()));
                let t = self.expr(inner, inner_expected.as_ref())?;
                match self.resolve(&t) {
                    Type::Named(name, args) if name == "Future" && args.len() == 1 => {
                        Ok(args.into_iter().next().unwrap())
                    }
                    Type::Var(_) => {
                        // Unconstrained variable (e.g. from an empty
                        // collection): pin it to Future<fresh>.
                        let out = self.fresh();
                        self.unify(&t, &future_type(out.clone()), &e.span, "in await")?;
                        Ok(out)
                    }
                    other => Err(Diagnostic::new(e.span.clone(), "E3124",
                        format!("await needs a Future, found {}", other.display()))
                        .hint("await works on the Future<T> an async fn call, async.spawn, or async.sleep_ms returns")),
                }
            }
            ExprKind::Try(inner) => {
                let t = self.expr(inner, None)?;
                match self.resolve(&t) {
                    Type::ResultT(ok, err) => {
                        // current fn must return Result with same error type (or String)
                        match self.resolve(&self.current_ret.clone()) {
                            Type::ResultT(_, rerr) => {
                                self.unify(&rerr, &err, &e.span, "in ? error type")?;
                            }
                            other => {
                                return Err(Diagnostic::new(e.span.clone(), "E3105",
                                    format!("? needs the function to return Result, but it returns {}", other.display()))
                                    .hint("change the return type to Result<T, E>, or match on the Result"));
                            }
                        }
                        Ok(*ok)
                    }
                    Type::OptionT(inner_t) => {
                        match self.resolve(&self.current_ret.clone()) {
                            Type::OptionT(_) => Ok(*inner_t),
                            other => Err(Diagnostic::new(e.span.clone(), "E3105",
                                format!("? on Option needs the function to return Option, but it returns {}", other.display()))),
                        }
                    }
                    other => Err(Diagnostic::new(e.span.clone(), "E3105",
                        format!("? only works on Result and Option, found {}", other.display()))),
                }
            }
            ExprKind::VecLit(items) => {
                let elem_expected = match expected {
                    Some(Type::VecT(e)) | Some(Type::Slice(e)) | Some(Type::Array(e, _)) => Some((**e).clone()),
                    _ => None,
                };
                let mut elem_ty = elem_expected.clone().unwrap_or_else(|| self.fresh());
                for item in items {
                    let t = self.expr(item, Some(&elem_ty))?;
                    self.unify(&elem_ty, &t, &item.span, "in list literal")?;
                    elem_ty = self.resolve(&elem_ty);
                }
                if let Some(Type::Array(_, n)) = expected {
                    if *n != items.len() {
                        return Err(Diagnostic::new(e.span.clone(), "E3106",
                            format!("array needs {} elements, found {}", n, items.len())));
                    }
                    return Ok(Type::Array(Box::new(elem_ty), *n));
                }
                Ok(Type::VecT(Box::new(elem_ty)))
            }
            ExprKind::MapLit(pairs) => {
                let (mut kt, mut vt) = match expected {
                    Some(Type::MapT(k, v)) => ((**k).clone(), (**v).clone()),
                    _ => (self.fresh(), self.fresh()),
                };
                for (k, v) in pairs {
                    let t = self.expr(k, Some(&kt))?;
                    self.unify(&kt, &t, &k.span, "in map key")?;
                    kt = self.resolve(&kt);
                    let t = self.expr(v, Some(&vt))?;
                    self.unify(&vt, &t, &v.span, "in map value")?;
                    vt = self.resolve(&vt);
                }
                if pairs.is_empty() && matches!(kt, Type::Var(_)) {
                    // default empty map key to String so codegen has a kind; annotation fixes it
                    if expected.is_none() {
                        kt = Type::StringT;
                    }
                }
                Ok(Type::MapT(Box::new(kt), Box::new(vt)))
            }
            ExprKind::TupleLit(items) => {
                let mut ts = Vec::new();
                for item in items {
                    ts.push(self.expr(item, None)?);
                }
                if ts.is_empty() {
                    Ok(Type::Unit)
                } else {
                    Ok(Type::Tuple(ts))
                }
            }
            ExprKind::Field(recv, field) => {
                // std module constant: math.PI (imported by this module)
                if let ExprKind::Ident(name) = &recv.kind {
                    if let Some(module) = self.std_alias_current(name) {
                        let canon = format!("{}.{}", module, field);
                        if let Some(ty) = std_constant_type(&canon) {
                            self.ann.calls.insert(e.id, Resolved::Builtin(canon));
                            return Ok(ty);
                        }
                        return Err(Diagnostic::new(e.span.clone(), "E3107",
                            format!("std.{} has no constant '{}'", module, field)));
                    }
                }
                // Enum.Variant / mod.Enum.Variant unit value, and
                // qualified function as value (greeter.greet,
                // game.player.heal). A variant that actually exists wins;
                // otherwise a qualified fn wins over type errors so
                // module paths are not mistaken for enum paths.
                if let Some(segments) = flatten_path(e) {
                    if self.lookup(&segments[0]).is_none() {
                        let type_path = &segments[..segments.len() - 1];
                        let fn_segments = type_path;
                        let fn_exists = match self.resolve_qualifier(fn_segments) {
                            QualifierLookup::Module(target) => {
                                self.functions.contains_key(&(target, field.clone()))
                            }
                            QualifierLookup::Ambiguous(modules) => modules
                                .iter()
                                .any(|m| self.functions.contains_key(&(m.clone(), field.clone()))),
                            QualifierLookup::NotModule => false,
                        };
                        let type_lookup = self.resolve_type(type_path);
                        let variant_exists = match &type_lookup {
                            TypeLookup::Found(canon, false) => self
                                .enums
                                .get(canon)
                                .map(|info| info.variants.iter().any(|(v, _)| v == field))
                                .unwrap_or(false),
                            _ => false,
                        };
                        if variant_exists {
                            let canon = match &type_lookup {
                                TypeLookup::Found(canon, _) => canon.clone(),
                                _ => unreachable!(),
                            };
                            let ty = match expected {
                                Some(t) => t.clone(),
                                None => {
                                    let n = self
                                        .enums
                                        .get(&canon)
                                        .map(|i| i.generics.len())
                                        .unwrap_or(0);
                                    Type::Named(canon, (0..n).map(|_| self.fresh()).collect())
                                }
                            };
                            let (payload, enum_name, tag) =
                                self.variant_payload(&segments, &ty, &e.span)?;
                            if !payload.is_empty() {
                                return Err(Diagnostic::new(e.span.clone(), "E3108",
                                    format!("variant {}.{} needs {} value(s): {}.{}(...)",
                                        segments[..segments.len() - 1].join("."),
                                        field,
                                        payload.len(),
                                        segments[..segments.len() - 1].join("."),
                                        field)));
                            }
                            self.ann.calls.insert(e.id, Resolved::VariantCtor(enum_name, tag));
                            return Ok(ty);
                        }
                        if fn_exists {
                            let from = self.current_module.clone();
                            if let Some(f) =
                                self.lookup_qualified_fn_in(&from, fn_segments, field, &e.span)?
                            {
                                return Ok(self.fn_value_type(e, &f));
                            }
                        }
                        // No fn either: surface the type error (missing
                        // variant, private, ambiguous) when the path
                        // really names an enum type.
                        match &type_lookup {
                            TypeLookup::Found(_, false)
                            | TypeLookup::Private(_)
                            | TypeLookup::Ambiguous(_) => {
                                let ty = self.fresh();
                                self.variant_payload(&segments, &ty, &e.span)?;
                            }
                            _ => {}
                        }
                    }
                }
                // std constant via an alias imported by another module
                // (legacy leak), only if no local module claimed the name
                if let ExprKind::Ident(name) = &recv.kind {
                    if self.lookup(name).is_none() {
                        if let Some(module) = self.std_alias_fallback(name) {
                            let canon = format!("{}.{}", module, field);
                            if let Some(ty) = std_constant_type(&canon) {
                                self.ann.calls.insert(e.id, Resolved::Builtin(canon));
                                return Ok(ty);
                            }
                        }
                    }
                }
                let rt = self.expr(recv, None)?;
                let rt = self.resolve(&rt);
                self.field_type(&rt, field, e)
            }
            ExprKind::Index(recv, idx) => {
                let rt = self.expr(recv, None)?;
                let rt = self.resolve(&rt);
                match &rt {
                    Type::VecT(elem) | Type::Slice(elem) | Type::Array(elem, _) => {
                        if let ExprKind::Range { lo, hi, .. } = &idx.kind {
                            let lt = self.expr(lo, Some(&Type::Int))?;
                            self.unify(&Type::Int, &lt, &lo.span, "in slice range")?;
                            let ht = self.expr(hi, Some(&Type::Int))?;
                            self.unify(&Type::Int, &ht, &hi.span, "in slice range")?;
                            self.ann.types.insert(idx.id, Type::Named("Range".into(), vec![]));
                            return Ok(Type::VecT(elem.clone()));
                        }
                        let it = self.expr(idx, Some(&Type::Int))?;
                        self.unify(&Type::Int, &it, &idx.span, "in index")?;
                        Ok((**elem).clone())
                    }
                    Type::StringT => {
                        if let ExprKind::Range { lo, hi, .. } = &idx.kind {
                            self.expr(lo, Some(&Type::Int))?;
                            self.expr(hi, Some(&Type::Int))?;
                            self.ann.types.insert(idx.id, Type::Named("Range".into(), vec![]));
                            return Ok(Type::StringT);
                        }
                        let it = self.expr(idx, Some(&Type::Int))?;
                        self.unify(&Type::Int, &it, &idx.span, "in string index")?;
                        Ok(Type::Char)
                    }
                    Type::MapT(k, v) => {
                        let it = self.expr(idx, Some(k))?;
                        self.unify(k, &it, &idx.span, "in map key")?;
                        Ok(Type::OptionT(v.clone()))
                    }
                    Type::Ptr(elem, _) => {
                        self.require_unsafe(&e.span, "indexing a raw pointer")?;
                        let it = self.expr(idx, Some(&Type::Int))?;
                        self.unify(&Type::Int, &it, &idx.span, "in pointer index")?;
                        Ok((**elem).clone())
                    }
                    Type::Var(_) => {
                        let elem = self.fresh();
                        self.unify(&rt, &Type::VecT(Box::new(elem.clone())), &e.span, "in index")?;
                        let it = self.expr(idx, Some(&Type::Int))?;
                        self.unify(&Type::Int, &it, &idx.span, "in index")?;
                        Ok(elem)
                    }
                    other => Err(Diagnostic::new(e.span.clone(), "E3109",
                        format!("cannot index {}", other.display()))),
                }
            }
            ExprKind::Range { lo, hi, .. } => {
                let lt = self.expr(lo, Some(&Type::Int))?;
                self.unify(&Type::Int, &lt, &lo.span, "in range")?;
                let ht = self.expr(hi, Some(&Type::Int))?;
                self.unify(&Type::Int, &ht, &hi.span, "in range")?;
                Ok(Type::Named("Range".into(), vec![]))
            }
            ExprKind::Ternary { value, cond, else_ } => {
                let ct = self.expr(cond, Some(&Type::Bool))?;
                self.unify(&Type::Bool, &ct, &cond.span, "in conditional expression")?;
                let vt = self.expr(value, expected)?;
                let et = self.expr(else_, Some(&vt))?;
                self.unify(&vt, &et, &e.span, "in conditional expression branches")?;
                Ok(self.resolve(&vt))
            }
            ExprKind::Closure { params, body } => {
                let (exp_params, exp_ret) = match expected {
                    Some(Type::FnT(ps, r)) => (ps.clone(), Some((**r).clone())),
                    _ => (Vec::new(), None),
                };
                self.push_scope();
                let mut param_types = Vec::new();
                for (i, p) in params.iter().enumerate() {
                    let ty = match &p.ty {
                        Some(t) => self.canon_type(t, &p.span)?,
                        None => exp_params
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| self.fresh()),
                    };
                    self.declare(&p.name, ty.clone(), false, &p.span)?;
                    param_types.push(ty);
                }
                // captures: idents in body that resolve to outer scopes
                let mut used = HashSet::new();
                collect_idents(body, &mut used);
                let param_names: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
                let mut captures: Vec<String> = used
                    .into_iter()
                    .filter(|n| !param_names.contains(n) && self.lookup_outer(n))
                    .collect();
                captures.sort();
                self.ann.closures.insert(e.id, captures);
                // A closure is not an async fn: await inside it is an
                // error even when the closure sits in an async fn.
                // (async.spawn(|| ...) runs the closure as a task, but
                // the closure body itself still cannot await.)
                let saved_async = std::mem::replace(&mut self.current_async, false);
                let bt = self.expr(body, exp_ret.as_ref());
                self.current_async = saved_async;
                let bt = bt?;
                self.pop_scope();
                Ok(Type::FnT(param_types, Box::new(bt)))
            }
            ExprKind::MatchExpr { scrut, arms } => {
                let st = self.expr(scrut, None)?;
                let st = self.resolve(&st);
                self.check_exhaustive(&st, arms, &e.span)?;
                let mut result_ty = expected.cloned().unwrap_or_else(|| self.fresh());
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern, &st, false, true)?;
                    if let Some(g) = &arm.guard {
                        let gt = self.expr(g, Some(&Type::Bool))?;
                        self.unify(&Type::Bool, &gt, &g.span, "in match guard")?;
                    }
                    // arm body: statements; last expr statement is the value
                    let n = arm.body.len();
                    for (i, st2) in arm.body.iter().enumerate() {
                        if i == n - 1 {
                            if let StmtKind::Expr(inner) = &st2.kind {
                                let t = self.expr(inner, Some(&result_ty))?;
                                self.unify(&result_ty, &t, &inner.span, "in match arm")?;
                                result_ty = self.resolve(&result_ty);
                                continue;
                            }
                        }
                        self.stmt(st2)?;
                    }
                    self.pop_scope();
                }
                Ok(result_ty)
            }
            ExprKind::StructUpdate { .. } => Err(Diagnostic::new(e.span.clone(), "E3110",
                "struct update must be used as StructName(field=value, ..base)")),
            ExprKind::Comptime(body) => {
                // subset: optional let lines, final expression line; all const-evaluated
                let mut result: Option<(ConstVal, Type)> = None;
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
                        StmtKind::Expr(value) => {
                            let v = self.const_eval(value, 0)?;
                            let vt = self.expr(value, expected)?;
                            result = Some((v, vt));
                        }
                        _ => {
                            return Err(Diagnostic::new(st.span.clone(), "E3016",
                                "comptime expression blocks may only contain let lines and a final value in v0.1.0-alpha"));
                        }
                    }
                }
                match result {
                    Some((v, vt)) => {
                        self.ann.consts.insert(format!("__comptime_expr_{}", e.id), v);
                        Ok(vt)
                    }
                    None => Err(Diagnostic::new(e.span.clone(), "E3016",
                        "comptime expression needs a final value line")),
                }
            }
            ExprKind::Asm(text) => {
                self.require_unsafe(&e.span, "inline assembly")?;
                if text.trim() != "nop" {
                    return Err(Diagnostic::new(e.span.clone(), "E3111",
                        format!("asm!(\"{}\") is not supported in Bone v0.1.0-alpha", text))
                        .hint("v0.1.0-alpha supports asm!(\"nop\") on all targets; other instructions are a documented limit, not faked"));
                }
                self.unsafe_sites.push((e.span.clone(), "asm!".to_string()));
                Ok(Type::Unit)
            }
            ExprKind::SizeOf(ty) | ExprKind::AlignOf(ty) => {
                let canon = self.canon_type(ty, &e.span)?;
                self.ann.sizeof_types.insert(e.id, canon);
                Ok(Type::Int)
            }
            ExprKind::Call { callee, args } => self.call(e, callee, args, expected),
            ExprKind::Method { recv, name, args } => self.method_call(e, recv, name, args, expected),
        }
    }

    fn lookup_outer(&self, name: &str) -> bool {
        // any scope except the innermost (closure params)
        let n = self.scopes.len();
        if n <= 1 {
            return false;
        }
        self.scopes[..n - 1].iter().rev().any(|s| s.contains_key(name))
    }

    fn fn_value_type(&mut self, e: &Expr, f: &FnDecl) -> Type {
        let ps: Vec<Type> = f.params.iter().filter_map(|p| p.ty.clone()).collect();
        self.ann.calls.insert(e.id, Resolved::Function(f.mangled()));
        let ret = f.ret.clone().unwrap_or(Type::Unit);
        // An async fn value, when called, starts a task: its type
        // returns Future<T>, exactly like a direct call.
        let ret = if f.is_async { future_type(ret) } else { ret };
        Type::FnT(ps, Box::new(ret))
    }

    /// Check a call to a resolved user function (qualified or unqualified).
    fn user_fn_call(&mut self, e: &Expr, f: &FnDecl, args: &[Arg]) -> BResult<Type> {
        if f.attrs.iter().any(|a| a.name == "deprecated") {
            let msg = f.attrs.iter().find(|a| a.name == "deprecated")
                .and_then(|a| a.args.first()).cloned().unwrap_or_default();
            self.warnings.push(format!("{}:{}: {} is deprecated {}", e.span.file, e.span.line, f.name, msg));
        }
        let generic_map: Vec<(String, Type)> = f
            .generics
            .iter()
            .map(|(g, _)| (g.clone(), self.fresh()))
            .collect();
        self.check_args(&f.params.clone(), args, &e.span, &f.name, &generic_map, &f.module)?;
        // trait bounds
        for ((g, bounds), (_, gt)) in f.generics.iter().zip(generic_map.iter()) {
            let gt = self.resolve(gt);
            for b in bounds {
                if let Some(tn) = type_name_of(&gt) {
                    if !self.trait_impls.contains_key(&(b.clone(), tn.clone()))
                        && !self.generic_params.contains(&tn)
                    {
                        return Err(Diagnostic::new(e.span.clone(), "E3116",
                            format!(
                                "{} does not implement trait {} (required by {}: {})",
                                display_type_name(&tn),
                                display_type_name(b),
                                g,
                                display_type_name(b)
                            )));
                    }
                }
            }
        }
        let ret = subst_generics(
            &f.ret.clone().unwrap_or(Type::Unit),
            &generic_map.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
            &generic_map.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
        );
        self.ann.calls.insert(e.id, Resolved::Function(f.mangled()));
        let ret = self.resolve(&ret);
        // Calling an async fn starts the task now and hands back a
        // Future<T>; the T itself only arrives via await/block_on.
        Ok(if f.is_async { future_type(ret) } else { ret })
    }

    fn check_args(
        &mut self,
        params: &[Param],
        args: &[Arg],
        span: &crate::diag::Span,
        fname: &str,
        generic_map: &[(String, Type)],
        callee_module: &str,
    ) -> BResult<Vec<Type>> {
        // returns param types in order; validates count/named/defaults
        let required = params.iter().filter(|p| p.default.is_none()).count();
        if args.len() < required || args.len() > params.len() {
            return Err(Diagnostic::new(span.clone(), "E3112",
                format!("{} takes {} argument(s), found {}", fname, params.len(), args.len()))
                .hint(format!("signature: {}({})", fname,
                    params.iter().map(|p| format!("{}: {}", p.name.trim_start_matches("mut "),
                        p.ty.as_ref().map(|t| t.display()).unwrap_or_else(|| "_".into())))
                        .collect::<Vec<_>>().join(", "))));
        }
        let mut types = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let pty = p.ty.clone().unwrap_or(Type::Unit);
            let pty = subst_generics(&pty, &generic_map.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                &generic_map.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>());
            types.push(pty.clone());
            // find arg: positional i or named
            let arg = args.get(i).filter(|a| a.name.is_none())
                .or_else(|| args.iter().find(|a| a.name.as_deref() == Some(p.name.trim_start_matches("mut "))));
            match arg {
                Some(a) => {
                    if let Some(n) = &a.name {
                        if n != p.name.trim_start_matches("mut ") && args.get(i).map(|x| x.name.as_deref()) != Some(Some(n.as_str())) {
                            // named arg in wrong position is fine if name matches some param
                            if !params.iter().any(|pp| pp.name.trim_start_matches("mut ") == n) {
                                let sugg = crate::diag::did_you_mean(n,
                                    params.iter().map(|pp| pp.name.trim_start_matches("mut ")));
                                return Err(Diagnostic::new(a.value.span.clone(), "E3113",
                                    format!("{} has no parameter named '{}'", fname, n))
                                    .with_suggestion(sugg, "check the parameter name in the signature"));
                            }
                        }
                    }
                    let at = self.expr(&a.value, Some(&pty))?;
                    self.unify(&pty, &at, &a.value.span, &format!("in argument '{}' of {}", p.name, fname))?;
                }
                None => {
                    if let Some(d) = &p.default {
                        // Default expressions are written in the callee's
                        // module, so unqualified names resolve there, not in
                        // the caller's module.
                        let saved = std::mem::replace(
                            &mut self.current_module,
                            callee_module.to_string(),
                        );
                        let saved_async = std::mem::replace(&mut self.current_async, false);
                        let dt = self.expr(d, Some(&pty));
                        self.current_module = saved;
                        self.current_async = saved_async;
                        let dt = dt?;
                        self.unify(&pty, &dt, &d.span, "in default argument")?;
                    } else if i < args.len() {
                        // positional arg exists but named mismatch already handled
                        let a = &args[i];
                        let at = self.expr(&a.value, Some(&pty))?;
                        self.unify(&pty, &at, &a.value.span, "in argument")?;
                    }
                }
            }
        }
        Ok(types)
    }

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Arg], expected: Option<&Type>) -> BResult<Type> {
        match &callee.kind {
            ExprKind::Ident(name) => {
                // macro expansion
                if let Some(macro_name) = name.strip_suffix('!') {
                    if let Some((params, body, _module)) = self.macros.get(macro_name).cloned() {
                        if args.len() != params.len() {
                            return Err(Diagnostic::new(e.span.clone(), "E3114",
                                format!("macro {}! takes {} argument(s), found {}", macro_name, params.len(), args.len())));
                        }
                        let mut expanded = body.clone();
                        for (p, a) in params.iter().zip(args.iter()) {
                            expanded = substitute_ident(expanded, p, &a.value);
                        }
                        // re-id expanded expr tree so annotations don't collide
                        reid(&mut expanded);
                        // store expansion for codegen via a side channel: encode in calls map is not enough;
                        // we check it here and stash in ann via types; codegen re-expands using same macro table
                        let t = self.expr(&expanded, expected)?;
                        self.ann.expansions.insert(e.id, expanded);
                        self.ann.calls.insert(e.id, Resolved::Builtin(format!("macro:{}", macro_name)));
                        // stash expanded tree in a global-ish map keyed by expr id through types is hacky;
                        // codegen receives macros from program and re-expands identically (deterministic ids differ,
                        // but codegen walks its own expansion and uses type annotations by structure for primitives).
                        // To keep annotations valid, also record expanded root type under original id.
                        self.ann.types.insert(e.id, self.resolve(&t));
                        return Ok(t);
                    }
                    return Err(Diagnostic::new(e.span.clone(), "E3114",
                        format!("unknown macro {}!", macro_name)));
                }
                // struct constructor (own module, then main, then unique
                // pub; ambiguous/private are errors unless a fn of the
                // same name is what was meant)
                match self.resolve_type(std::slice::from_ref(name)) {
                    TypeLookup::Found(canon, true) => {
                        return self.struct_ctor(e, &canon, args, expected);
                    }
                    TypeLookup::Ambiguous(modules) => {
                        if matches!(self.lookup_fn(name), FnLookup::NotFound) {
                            return Err(self.ambiguous_type_err(&e.span, "type", name, &modules));
                        }
                    }
                    TypeLookup::Private(canon) => {
                        if matches!(self.lookup_fn(name), FnLookup::NotFound) {
                            let kind = if self.structs.contains_key(&canon) {
                                "struct"
                            } else {
                                "enum"
                            };
                            return Err(self.private_type_err(&e.span, kind, &canon));
                        }
                    }
                    _ => {}
                }
                // Some/Ok/Err
                if matches!(name.as_str(), "Some" | "Ok" | "Err") {
                    if args.len() != 1 {
                        return Err(Diagnostic::new(e.span.clone(), "E3112",
                            format!("{} takes 1 argument", name)));
                    }
                    let inner = self.expr(&args[0].value, None)?;
                    let (ty, tag, enum_name) = match name.as_str() {
                        "Some" => (Type::OptionT(Box::new(inner)), 1, "Option"),
                        "Ok" => {
                            let err = match expected {
                                Some(Type::ResultT(_, er)) => (**er).clone(),
                                _ => self.fresh(),
                            };
                            (Type::ResultT(Box::new(inner), Box::new(err)), 1, "Result")
                        }
                        _ => {
                            let ok = match expected {
                                Some(Type::ResultT(o, _)) => (**o).clone(),
                                _ => self.fresh(),
                            };
                            (Type::ResultT(Box::new(ok), Box::new(inner)), 0, "Result")
                        }
                    };
                    self.ann.calls.insert(e.id, Resolved::VariantCtor(enum_name.into(), tag));
                    return Ok(ty);
                }
                // user function (module-namespaced resolution)
                match self.lookup_fn(name) {
                    FnLookup::Found(f) => return self.user_fn_call(e, &f, args),
                    FnLookup::Ambiguous(modules) => {
                        return Err(self.ambiguous_fn_err(&e.span, name, &modules));
                    }
                    FnLookup::Private(f) => {
                        return Err(Diagnostic::new(e.span.clone(), "E3115",
                            format!("fn {} is private to module {}", name, f.module))
                            .hint("mark it pub fn in its file"));
                    }
                    FnLookup::NotFound => {}
                }
                // extern
                if let Some(f) = self.externs.get(name).cloned() {
                    self.require_unsafe(&e.span, &format!("calling extern fn {}", name))?;
                    let params = f.params.clone();
                    self.check_args(&params, args, &e.span, name, &[], "")?;
                    self.ann.calls.insert(e.id, Resolved::Extern(name.clone()));
                    return Ok(f.ret.clone().unwrap_or(Type::Unit));
                }
                // builtin
                if let Some(ty) = self.builtin_call(e, name, args, expected)? {
                    return Ok(ty);
                }
                // closure variable
                if let Some(info) = self.lookup(name) {
                    let ft = self.resolve(&info.ty);
                    return self.closure_call(e, &ft, args);
                }
                Err(Diagnostic::new(e.span.clone(), "E3117", format!("unknown function '{}'", name))
                    .with_suggestion(self.suggest_visible(name), "check the spelling, or define it with fn"))
            }
            ExprKind::Field(_, _) => {
                // (Enum.Variant)(...), (mod.Enum.Variant)(...),
                // (mod.Point)(...) — parenthesized path constructors.
                // Unparenthesized forms parse as Method and are handled
                // in method_call.
                if let Some(segments) = flatten_path(callee) {
                    if self.lookup(&segments[0]).is_none() {
                        if let Some(result) = self.try_path_ctor(e, &segments, args, expected) {
                            return result;
                        }
                    }
                }
                // generic call through field value (closure in struct field etc.)
                let ct = self.expr(callee, None)?;
                self.closure_call(e, &ct, args)
            }
            _ => {
                let ct = self.expr(callee, None)?;
                self.closure_call(e, &ct, args)
            }
        }
    }

    fn closure_call(&mut self, e: &Expr, ft: &Type, args: &[Arg]) -> BResult<Type> {
        match self.resolve(ft) {
            Type::FnT(params, ret) => {
                if args.len() != params.len() {
                    return Err(Diagnostic::new(e.span.clone(), "E3112",
                        format!("closure takes {} argument(s), found {}", params.len(), args.len())));
                }
                for (a, pt) in args.iter().zip(params.iter()) {
                    let at = self.expr(&a.value, Some(pt))?;
                    self.unify(pt, &at, &a.value.span, "in closure argument")?;
                }
                self.ann.calls.insert(e.id, Resolved::ClosureCall);
                Ok(*ret)
            }
            other => Err(Diagnostic::new(e.span.clone(), "E3118",
                format!("{} is not callable", other.display()))),
        }
    }

    /// Try to interpret a callee path as a constructor: `mod.Point(...)`
    /// (struct), `Enum.Variant(...)` / `mod.Enum.Variant(...)` (variant).
    /// Returns None when the path is not a constructor, so the caller can
    /// fall through to qualified-fn / method handling. Private and
    /// ambiguous type names that clearly name a constructor are errors,
    /// not fallthroughs.
    fn try_path_ctor(
        &mut self,
        e: &Expr,
        segments: &[String],
        args: &[Arg],
        expected: Option<&Type>,
    ) -> Option<BResult<Type>> {
        // Struct constructor: the whole path is the type.
        match self.resolve_type(segments) {
            TypeLookup::Found(canon, true) => {
                return Some(self.struct_ctor(e, &canon, args, expected));
            }
            TypeLookup::Private(canon) if self.structs.contains_key(&canon) => {
                return Some(Err(self.private_type_err(&e.span, "struct", &canon)));
            }
            _ => {}
        }
        if segments.len() < 2 {
            return None;
        }
        // Variant constructor: all but the last segment is the enum.
        let type_path = &segments[..segments.len() - 1];
        let variant = segments.last().unwrap();
        let fn_exists = match self.resolve_qualifier(type_path) {
            QualifierLookup::Module(target) => {
                self.functions.contains_key(&(target, variant.clone()))
            }
            QualifierLookup::Ambiguous(modules) => modules
                .iter()
                .any(|m| self.functions.contains_key(&(m.clone(), variant.clone()))),
            QualifierLookup::NotModule => false,
        };
        match self.resolve_type(type_path) {
            TypeLookup::Found(canon, false) => {
                let variant_exists = self
                    .enums
                    .get(&canon)
                    .map(|info| info.variants.iter().any(|(v, _)| v == variant))
                    .unwrap_or(false);
                if variant_exists {
                    Some(self.variant_ctor(e, segments, &canon, args, expected))
                } else if fn_exists {
                    None
                } else {
                    // Clearly an enum path with a bad variant name.
                    let ty = self.fresh();
                    Some(self.variant_payload(segments, &ty, &e.span).map(|_| Type::Unit))
                }
            }
            TypeLookup::Private(canon) => {
                let variant_exists = self
                    .enums
                    .get(&canon)
                    .map(|info| info.variants.iter().any(|(v, _)| v == variant))
                    .unwrap_or(false);
                if variant_exists {
                    Some(Err(self.private_type_err(&e.span, "enum", &canon)))
                } else {
                    None
                }
            }
            TypeLookup::Ambiguous(modules) => {
                // Unqualified enum name defined pub in several modules:
                // ambiguous unless a qualified fn reading exists.
                if type_path.len() == 1 && !fn_exists {
                    Some(Err(self.ambiguous_type_err(
                        &e.span,
                        "type",
                        type_path.last().unwrap(),
                        &modules,
                    )))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn variant_ctor(
        &mut self,
        e: &Expr,
        segments: &[String],
        canon: &str,
        args: &[Arg],
        expected: Option<&Type>,
    ) -> BResult<Type> {
        let ty = match expected {
            Some(t) => t.clone(),
            None => {
                let n = self.enums.get(canon).map(|i| i.generics.len()).unwrap_or(0);
                Type::Named(canon.to_string(), (0..n).map(|_| self.fresh()).collect())
            }
        };
        let (payload, en, tag) = self.variant_payload(segments, &ty, &e.span)?;
        if args.len() != payload.len() {
            return Err(Diagnostic::new(e.span.clone(), "E3112",
                format!("{} takes {} value(s), found {}", segments.join("."), payload.len(), args.len())));
        }
        for (a, pt) in args.iter().zip(payload.iter()) {
            let at = self.expr(&a.value, Some(pt))?;
            self.unify(pt, &at, &a.value.span, "in variant value")?;
        }
        self.ann.calls.insert(e.id, Resolved::VariantCtor(en, tag));
        Ok(ty)
    }

    fn struct_ctor(&mut self, e: &Expr, name: &str, args: &[Arg], expected: Option<&Type>) -> BResult<Type> {
        let info = self.structs.get(name).cloned().unwrap();
        if info.module != self.current_module && !info.module.is_empty() && !info.pub_ {
            return Err(Diagnostic::new(e.span.clone(), "E3115",
                format!("struct {} is private to its module", display_type_name(name)))
                .hint("mark it pub struct in its file"));
        }
        let generic_args: Vec<Type> = match expected {
            Some(Type::Named(n, a)) if n == name && a.len() == info.generics.len() => a.clone(),
            _ => info.generics.iter().map(|_| self.fresh()).collect(),
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut has_update = false;
        for a in args {
            match &a.name {
                Some(n) if n == ".." => {
                    has_update = true;
                    let bt = self.expr(&a.value, None)?;
                    self.unify(
                        &Type::Named(name.to_string(), generic_args.clone()),
                        &bt,
                        &a.value.span,
                        "in struct update base",
                    )?;
                }
                Some(n) => {
                    let field = info.fields.iter().find(|(fname, _, _)| fname == n).ok_or_else(|| {
                        Diagnostic::new(a.value.span.clone(), "E3119",
                            format!("struct {} has no field '{}'", display_type_name(name), n))
                            .with_suggestion(
                                crate::diag::did_you_mean(n, info.fields.iter().map(|f| f.0.as_str())),
                                &format!("fields are: {}", info.fields.iter().map(|f| f.0.clone()).collect::<Vec<_>>().join(", ")))
                    })?;
                    if info.module != self.current_module && !info.module.is_empty() && !field.2 {
                        return Err(Diagnostic::new(a.value.span.clone(), "E3022",
                            format!("field {}.{} is private", display_type_name(name), n))
                            .hint("mark the field pub in its struct, or use a constructor fn from its module"));
                    }
                    let fty = subst_generics(&field.1, &info.generics, &generic_args);
                    let at = self.expr(&a.value, Some(&fty))?;
                    self.unify(&fty, &at, &a.value.span, &format!("in field {}", n))?;
                    seen.insert(n.clone());
                }
                None => {
                    return Err(Diagnostic::new(a.value.span.clone(), "E3120",
                        format!("struct {} fields must be named: {}(field=value)", display_type_name(name), display_type_name(name))));
                }
            }
        }
        if !has_update {
            for (fname, _, _) in &info.fields {
                if !seen.contains(fname) {
                    return Err(Diagnostic::new(e.span.clone(), "E3121",
                        format!("missing field '{}' in {}(...)", fname, display_type_name(name)))
                        .hint("give every field, or use ..base to copy the rest"));
                }
            }
        }
        self.ann.calls.insert(e.id, Resolved::StructCtor(name.to_string()));
        Ok(Type::Named(name.to_string(), generic_args))
    }

    fn method_call(
        &mut self,
        e: &Expr,
        recv: &Expr,
        name: &str,
        args: &[Arg],
        expected: Option<&Type>,
    ) -> BResult<Type> {
        // std module imported by this module: math.max(...)
        if let ExprKind::Ident(alias) = &recv.kind {
            if self.lookup(alias).is_none() {
                if let Some(module) = self.std_alias_current(alias) {
                    let canon = format!("{}.{}", module, name);
                    return self.std_call(e, &canon, args, expected);
                }
            }
        }
        // Vec.with_capacity(n): associated constructor, no import
        // needed (same canon as list.with_capacity).
        if name == "with_capacity" {
            if let ExprKind::Ident(alias) = &recv.kind {
                if alias == "Vec" && self.lookup(alias).is_none() {
                    return self.std_call(e, "list.with_capacity", args, expected);
                }
            }
        }
        // Constructors parsed as method calls: Enum.Variant(...),
        // mod.Enum.Variant(...), mod.Point(...) struct literal.
        if let Some(mut segments) = flatten_path(recv) {
            if self.lookup(&segments[0]).is_none() {
                segments.push(name.to_string());
                if let Some(result) = self.try_path_ctor(e, &segments, args, expected) {
                    return result;
                }
            }
        }
        // local module function: greeter.greet(...), game.player.heal(...),
        // or an import alias. The qualifier must actually resolve to a
        // module; a wrong qualifier no longer silently calls a same-named
        // function from some other module.
        if let Some(segments) = flatten_path(recv) {
            if self.lookup(&segments[0]).is_none() {
                let from = self.current_module.clone();
                if let Some(f) = self.lookup_qualified_fn_in(&from, &segments, name, &e.span)? {
                    return self.user_fn_call(e, &f, args);
                }
            }
        }
        // std alias imported by another module (legacy leak), only when no
        // local module claimed the qualifier above
        if let ExprKind::Ident(alias) = &recv.kind {
            if self.lookup(alias).is_none() {
                if let Some(module) = self.std_alias_fallback(alias) {
                    let canon = format!("{}.{}", module, name);
                    return self.std_call(e, &canon, args, expected);
                }
            }
        }
        let rt = self.expr(recv, None)?;
        let rt = self.resolve(&rt);
        // impl method, keyed by the receiver's canonical type so
        // same-named types in different modules dispatch distinctly
        let tname = type_name_of(&rt);
        if let Some(tn) = &tname {
            if let Some((m, impl_generics, _)) =
                self.methods.get(&(tn.clone(), name.to_string())).cloned()
            {
                // mut self check
                let needs_mut = m.params.first().map(|p| p.name == "mut self").unwrap_or(false);
                if needs_mut {
                    self.check_mutable_root(recv, &e.span)?;
                }
                // Method generics are fresh; impl generics substitute
                // from the receiver's type arguments (impl<T> Box<T>).
                let mut generic_map: Vec<(String, Type)> = m
                    .generics
                    .iter()
                    .map(|(g, _)| (g.clone(), self.fresh()))
                    .collect();
                if let Type::Named(_, recv_args) = &rt {
                    for (g, arg) in impl_generics.iter().zip(recv_args.iter()) {
                        generic_map.push((g.clone(), arg.clone()));
                    }
                }
                let rest_params: Vec<Param> = m.params.iter().skip(1).cloned().collect();
                self.check_args(&rest_params, args, &e.span, name, &generic_map, &m.module.clone())?;
                let symbol = method_symbol(tn, name);
                self.ann.calls.insert(e.id, Resolved::Method(symbol));
                let ret = subst_generics(
                    &m.ret.clone().unwrap_or(Type::Unit),
                    &generic_map.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                    &generic_map.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
                );
                let ret = self.resolve(&ret);
                return Ok(if m.is_async { future_type(ret) } else { ret });
            }
        }
        // builtin method by receiver type
        if let Some(ty) = self.builtin_method(e, &rt, recv, name, args, expected)? {
            return Ok(ty);
        }
        let mut cands: Vec<&str> = crate::stdlib::builtin_method_names(&rt).to_vec();
        if let Some(tn) = &tname {
            cands.extend(self.methods.keys().filter(|(t, _)| t == tn).map(|(_, m)| m.as_str()));
        }
        Err(Diagnostic::new(e.span.clone(), "E3122",
            format!("{} has no method '{}'", rt.display(), name))
            .with_suggestion(crate::diag::did_you_mean(name, cands),
                "check the spelling, or define it in an impl block"))
    }
}

pub fn type_name_of(t: &Type) -> Option<String> {
    match t {
        Type::Named(n, _) => Some(n.clone()),
        Type::StringT => Some("String".into()),
        Type::Int => Some("Int".into()),
        Type::Float => Some("Float".into()),
        Type::Bool => Some("Bool".into()),
        Type::Char => Some("Char".into()),
        Type::VecT(_) => Some("Vec".into()),
        Type::MapT(_, _) => Some("Map".into()),
        Type::OptionT(_) => Some("Option".into()),
        Type::ResultT(_, _) => Some("Result".into()),
        Type::Json => Some("Json".into()),
        Type::Ref(inner, _) => type_name_of(inner),
        _ => None,
    }
}

pub fn collect_idents(e: &Expr, out: &mut HashSet<String>) {
    match &e.kind {
        ExprKind::Ident(n) => {
            out.insert(n.clone());
        }
        ExprKind::Binary(a, _, b) => {
            collect_idents(a, out);
            collect_idents(b, out);
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Try(a) | ExprKind::Ref(a, _)
        | ExprKind::Deref(a) | ExprKind::Cast(a, _) | ExprKind::Await(a) => {
            collect_idents(a, out)
        }
        ExprKind::Call { callee, args } => {
            collect_idents(callee, out);
            for a in args {
                collect_idents(&a.value, out);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            collect_idents(recv, out);
            for a in args {
                collect_idents(&a.value, out);
            }
        }
        ExprKind::Index(a, b) => {
            collect_idents(a, out);
            collect_idents(b, out);
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for i in items {
                collect_idents(i, out);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                collect_idents(k, out);
                collect_idents(v, out);
            }
        }
        ExprKind::StrLit(parts) => {
            for p in parts {
                if let StrPart::Expr(inner) = p {
                    collect_idents(inner, out);
                }
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            collect_idents(value, out);
            collect_idents(cond, out);
            collect_idents(else_, out);
        }
        ExprKind::Range { lo, hi, .. } => {
            collect_idents(lo, out);
            collect_idents(hi, out);
        }
        _ => {}
    }
}

pub fn substitute_ident(e: Expr, name: &str, replacement: &Expr) -> Expr {
    let kind = match e.kind {
        ExprKind::Ident(n) if n == name => return replacement.clone(),
        ExprKind::Binary(a, op, b) => ExprKind::Binary(
            Box::new(substitute_ident(*a, name, replacement)),
            op,
            Box::new(substitute_ident(*b, name, replacement)),
        ),
        ExprKind::Unary(op, a) => ExprKind::Unary(op, Box::new(substitute_ident(*a, name, replacement))),
        ExprKind::Await(a) => ExprKind::Await(Box::new(substitute_ident(*a, name, replacement))),
        ExprKind::Call { callee, args } => ExprKind::Call {
            callee: Box::new(substitute_ident(*callee, name, replacement)),
            args: args
                .into_iter()
                .map(|a| Arg { name: a.name, value: substitute_ident(a.value, name, replacement) })
                .collect(),
        },
        ExprKind::Method { recv, name: m, args } => ExprKind::Method {
            recv: Box::new(substitute_ident(*recv, name, replacement)),
            name: m,
            args: args
                .into_iter()
                .map(|a| Arg { name: a.name, value: substitute_ident(a.value, name, replacement) })
                .collect(),
        },
        ExprKind::Field(a, f) => ExprKind::Field(Box::new(substitute_ident(*a, name, replacement)), f),
        ExprKind::Index(a, b) => ExprKind::Index(
            Box::new(substitute_ident(*a, name, replacement)),
            Box::new(substitute_ident(*b, name, replacement)),
        ),
        other => other,
    };
    Expr { id: e.id, kind, span: e.span }
}

pub fn reid(e: &mut Expr) {
    e.id = crate::ast::next_id();
    match &mut e.kind {
        ExprKind::Binary(a, _, b) => {
            reid(a);
            reid(b);
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Try(a) | ExprKind::Ref(a, _)
        | ExprKind::Deref(a) | ExprKind::Cast(a, _) | ExprKind::Await(a) => reid(a),
        ExprKind::Call { callee, args } => {
            reid(callee);
            for a in args {
                reid(&mut a.value);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            reid(recv);
            for a in args {
                reid(&mut a.value);
            }
        }
        ExprKind::Index(a, b) => {
            reid(a);
            reid(b);
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for i in items {
                reid(i);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                reid(k);
                reid(v);
            }
        }
        ExprKind::StrLit(parts) => {
            for p in parts {
                if let StrPart::Expr(inner) = p {
                    reid(inner);
                }
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            reid(value);
            reid(cond);
            reid(else_);
        }
        ExprKind::Range { lo, hi, .. } => {
            reid(lo);
            reid(hi);
        }
        ExprKind::Closure { body, .. } => reid(body),
        _ => {}
    }
}

pub fn std_constant_type(canon: &str) -> Option<Type> {
    match canon {
        "math.PI" | "math.E" | "math.TAU" => Some(Type::Float),
        _ => None,
    }
}
