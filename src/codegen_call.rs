use crate::ast::*;
use crate::checker::Resolved;
use crate::codegen::{FnGen, Val};
use crate::codegen_expr::ordered_arg_exprs;
use crate::diag::{BResult, Diagnostic};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, InstBuilder, MemFlags};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::Module;

impl<'a> FnGen<'a> {
    pub fn call_gen(&mut self, b: &mut FunctionBuilder, e: &Expr, callee: &Expr, args: &[Arg]) -> BResult<Val> {
        let resolved = self.cg.checked.ann.calls.get(&e.id).cloned();
        match resolved {
            Some(Resolved::Function(sym)) | Some(Resolved::Method(sym)) => {
                let params = self
                    .cg
                    .checked
                    .functions
                    .iter()
                    .find(|f| f.mangled() == sym)
                    .map(|f| f.params.clone())
                    .unwrap_or_default();
                let ordered = ordered_arg_exprs(&params, args);
                if let Some(result) = self.try_inline(b, &sym, &ordered, None) {
                    return result;
                }
                let mut vals = Vec::new();
                for a in ordered.iter() {
                    match a {
                        Some(expr) => vals.push(self.expr(b, expr)?),
                        None => vals.push(self.const_i64(b, 0)),
                    }
                }
                // if params unknown (shouldn't happen), fall back to raw args
                if params.is_empty() && !args.is_empty() {
                    vals.clear();
                    for a in args {
                        vals.push(self.expr(b, &a.value)?);
                    }
                }
                let id = self.cg.declare(&sym, vals.len(), cranelift_module::Linkage::Local)?;
                let fref = self.cg.module.declare_func_in_func(id, b.func);
                let call = b.ins().call(fref, &vals);
                Ok(b.inst_results(call)[0])
            }
            Some(Resolved::Extern(sym)) => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.expr(b, &a.value)?);
                }
                // Foreign code could spawn a thread or call back
                // into Bone; switch the depth guard to the runtime
                // per-thread counter first.
                self.depth_sync_multithreaded(b)?;
                let id = self.cg.declare(&sym, vals.len(), cranelift_module::Linkage::Import)?;
                let fref = self.cg.module.declare_func_in_func(id, b.func);
                let call = b.ins().call(fref, &vals);
                Ok(b.inst_results(call)[0])
            }
            Some(Resolved::StructCtor(name)) => self.struct_ctor_gen(b, e, &name, args),
            Some(Resolved::VariantCtor(enum_name, tag)) => {
                let max_payload = self
                    .cg
                    .checked
                    .enums
                    .get(&enum_name)
                    .map(|info| info.variants.iter().map(|(_, p)| p.len()).max().unwrap_or(0))
                    .unwrap_or(args.len());
                let slots = (1 + max_payload).max(2);
                let obj = self.alloc_slots(b, slots)?;
                let t = self.const_i64(b, tag as i64);
                self.store_slot(b, obj, 0, t);
                for (i, a) in args.iter().enumerate() {
                    let v = self.expr(b, &a.value)?;
                    self.store_slot(b, obj, (i + 1) as i64, v);
                }
                Ok(obj)
            }
            Some(Resolved::Builtin(canon)) => {
                if let Some(macro_name) = canon.strip_prefix("macro:") {
                    let _ = macro_name;
                    if let Some(expanded) = self.cg.checked.ann.expansions.get(&e.id).cloned() {
                        return self.expr(b, &expanded);
                    }
                    return Err(Diagnostic::new(e.span.clone(), "E5402", "macro expansion missing"));
                }
                self.builtin_gen(b, e, &canon, None, args)
            }
            Some(Resolved::ClosureCall) => {
                let closure = self.expr(b, callee)?;
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.expr(b, &a.value)?);
                }
                self.call_closure_val(b, closure, &vals)
            }
            None => Err(Diagnostic::new(e.span.clone(), "E5403", "unresolved call in codegen")),
        }
    }

    /// Struct literal codegen. `name` is the canonical type name;
    /// reached from both Call (Point(...)) and Method (a.Point(...)).
    fn struct_ctor_gen(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        name: &str,
        args: &[Arg],
    ) -> BResult<Val> {
        let info = self.cg.checked.structs.get(name).cloned().ok_or_else(|| {
            Diagnostic::new(e.span.clone(), "E5401", format!("unknown struct {}", name))
        })?;
        let obj = self.alloc_slots(b, info.fields.len())?;
        // struct update base first
        for a in args {
            if a.name.as_deref() == Some("..") {
                let base = self.expr(b, &a.value)?;
                for i in 0..info.fields.len() {
                    let v = self.load_slot(b, base, i as i64);
                    self.store_slot(b, obj, i as i64, v);
                }
            }
        }
        for a in args {
            if let Some(fname) = &a.name {
                if fname == ".." {
                    continue;
                }
                if let Some(idx) = info.fields.iter().position(|(n, _, _)| n == fname) {
                    let v = self.expr(b, &a.value)?;
                    self.store_slot(b, obj, idx as i64, v);
                }
            }
        }
        Ok(obj)
    }

    pub fn method_gen(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        recv: &Expr,
        _name: &str,
        args: &[Arg],
    ) -> BResult<Val> {
        let resolved = self.cg.checked.ann.calls.get(&e.id).cloned();
        match resolved {
            // Qualified struct literal: a.Point(x=1) — recv is a module
            // path, not a value; never evaluate it.
            Some(Resolved::StructCtor(name)) => self.struct_ctor_gen(b, e, &name, args),
            Some(Resolved::VariantCtor(enum_name, tag)) => {
                let max_payload = self
                    .cg
                    .checked
                    .enums
                    .get(&enum_name)
                    .map(|info| info.variants.iter().map(|(_, p)| p.len()).max().unwrap_or(0))
                    .unwrap_or(args.len());
                let slots = (1 + max_payload).max(2);
                let obj = self.alloc_slots(b, slots)?;
                let t = self.const_i64(b, tag as i64);
                self.store_slot(b, obj, 0, t);
                for (i, a) in args.iter().enumerate() {
                    let v = self.expr(b, &a.value)?;
                    self.store_slot(b, obj, (i + 1) as i64, v);
                }
                Ok(obj)
            }
            Some(resolved_fn @ (Resolved::Method(_) | Resolved::Function(_))) => {
                // Resolved::Method is an impl method (recv is the self
                // value); Resolved::Function here is a module-qualified
                // call (recv is a module path, not a value — never
                // evaluate it, it may be nested like game.player).
                let (is_method, sym) = match resolved_fn {
                    Resolved::Method(sym) => (true, sym),
                    Resolved::Function(sym) => (false, sym),
                    _ => unreachable!(),
                };
                let recv_v = if is_method {
                    self.expr(b, recv)?
                } else {
                    self.const_i64(b, 0)
                };
                let params = self
                    .cg
                    .checked
                    .functions
                    .iter()
                    .find(|f| f.mangled() == sym)
                    .map(|f| f.params.clone())
                    .unwrap_or_default();
                // Only impl methods skip the first (self) parameter.
                // Module functions take all their parameters; the old
                // params.len() > 1 heuristic dropped the first argument
                // of qualified calls with 2+ parameters.
                let rest: Vec<Param> = if is_method {
                    params.iter().skip(1).cloned().collect()
                } else {
                    params.clone()
                };
                let ordered = ordered_arg_exprs(&rest, args);
                if is_method {
                    let mut full: Vec<Option<Expr>> = vec![None];
                    full.extend(ordered.iter().cloned());
                    if let Some(result) = self.try_inline(b, &sym, &full, Some(recv_v)) {
                        return result;
                    }
                } else if let Some(result) = self.try_inline(b, &sym, &ordered, None) {
                    return result;
                }
                let mut vals: Vec<Val> = Vec::new();
                if is_method {
                    vals.push(recv_v);
                }
                for a in ordered.iter() {
                    match a {
                        Some(expr) => vals.push(self.expr(b, expr)?),
                        None => vals.push(self.const_i64(b, 0)),
                    }
                }
                if !is_method && params.is_empty() && !args.is_empty() {
                    vals.clear();
                    for a in args {
                        vals.push(self.expr(b, &a.value)?);
                    }
                }
                let id = self.cg.declare(&sym, vals.len(), cranelift_module::Linkage::Local)?;
                let fref = self.cg.module.declare_func_in_func(id, b.func);
                let call = b.ins().call(fref, &vals);
                Ok(b.inst_results(call)[0])
            }
            Some(Resolved::Builtin(canon)) => {
                // std module call: recv is alias ident, not a value
                if canon.contains('.') && !canon.starts_with("method.") {
                    return self.builtin_gen(b, e, &canon, None, args);
                }
                let recv_v = self.expr(b, recv)?;
                let recv_ty = self.ty_of(recv);
                self.builtin_gen(b, e, &canon, Some((recv_v, recv_ty)), args)
            }
            _ => Err(Diagnostic::new(e.span.clone(), "E5404", "unresolved method call in codegen")),
        }
    }

    fn arg_vals(&mut self, b: &mut FunctionBuilder, args: &[Arg]) -> BResult<Vec<Val>> {
        let mut out = Vec::new();
        for a in args {
            out.push(self.expr(b, &a.value)?);
        }
        Ok(out)
    }

    pub fn builtin_gen(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        canon: &str,
        recv: Option<(Val, Type)>,
        args: &[Arg],
    ) -> BResult<Val> {
        let span = e.span.clone();
        // method.* handled separately
        if let Some(method) = canon.strip_prefix("method.") {
            let (recv_v, recv_ty) = recv.ok_or_else(|| {
                Diagnostic::new(span.clone(), "E5405", "method without receiver in codegen")
            })?;
            return self.method_builtin_gen(b, e, method, recv_v, &recv_ty, args);
        }
        match canon {
            "println" | "print" | "eprintln" => {
                let s = if args.is_empty() {
                    self.string_ptr(b, "")?
                } else {
                    let v = self.expr(b, &args[0].value)?;
                    let ty = self.ty_of(&args[0].value);
                    self.to_string_gen(b, v, &ty)?
                };
                let rt = match canon {
                    "println" => "bone_rt_println_str",
                    "print" => "bone_rt_print_str",
                    _ => "bone_rt_eprint_str",
                };
                // eprintln adds newline via concat
                if canon == "eprintln" {
                    let nl = self.string_ptr(b, "\n")?;
                    let joined = self.call_rt(b, "bone_rt_str_concat", &[s, nl])?;
                    self.call_rt(b, rt, &[joined])?;
                } else {
                    self.call_rt(b, rt, &[s])?;
                }
                Ok(self.const_i64(b, 0))
            }
            "panic" => {
                let msg = self.expr(b, &args[0].value)?;
                let file = self.string_ptr(b, &span.file)?;
                let line = self.const_i64(b, span.line as i64);
                let col = self.const_i64(b, span.col as i64);
                self.call_rt(b, "bone_rt_panic", &[msg, file, line, col])?;
                b.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap());
                self.terminated = true;
                // unreachable value: need a value in a new block? trap terminates block;
                // create continuation for caller expecting Val (never reached)
                let cont = b.create_block();
                b.switch_to_block(cont);
                b.seal_block(cont);
                self.terminated = false;
                Ok(self.const_i64(b, 0))
            }
            "assert" | "test.assert" => {
                let cond = self.expr(b, &args[0].value)?;
                let msg = if args.len() > 1 {
                    // message is a string literal usually; use its text if literal
                    match &args[1].value.kind {
                        ExprKind::StrLit(parts) => {
                            let mut s = String::new();
                            for p in parts {
                                if let StrPart::Text(t) = p {
                                    s.push_str(&t);
                                }
                            }
                            s
                        }
                        _ => "assertion failed".to_string(),
                    }
                } else {
                    "assertion failed".to_string()
                };
                if args.len() > 1 {
                    // still evaluate message expr for side effects if not literal
                    if !matches!(args[1].value.kind, ExprKind::StrLit(_)) {
                        self.expr(b, &args[1].value)?;
                    }
                }
                let zero = self.const_i64(b, 0);
                let failed = self.icmp(b, IntCC::Equal, cond, zero);
                self.panic_if(b, failed, &msg, &span)?;
                Ok(self.const_i64(b, 0))
            }
            "assert_eq" | "test.assert_eq" => {
                let ty = self.ty_of(&args[0].value);
                let lv = self.expr(b, &args[0].value)?;
                let rv = self.expr(b, &args[1].value)?;
                let eq = self.equals_gen(b, lv, rv, &ty)?;
                let zero = self.const_i64(b, 0);
                let failed = self.icmp(b, IntCC::Equal, eq, zero);
                // build message with values only on failure path is complex; panic with static msg
                // but include values by pre-building string (cheap enough in tests)
                let ls = self.to_string_gen(b, lv, &ty)?;
                let rs = self.to_string_gen(b, rv, &ty)?;
                let mid = self.string_ptr(b, " != ")?;
                let a1 = self.call_rt(b, "bone_rt_str_concat", &[ls, mid])?;
                let full = self.call_rt(b, "bone_rt_str_concat", &[a1, rs])?;
                let prefix = self.string_ptr(b, "assert_eq failed: ")?;
                let msg = self.call_rt(b, "bone_rt_str_concat", &[prefix, full])?;
                let panic_b = b.create_block();
                let cont = b.create_block();
                self.brif(b, failed, panic_b, cont);
                b.switch_to_block(panic_b);
                b.seal_block(panic_b);
                self.terminated = false;
                let file = self.string_ptr(b, &span.file)?;
                let line = self.const_i64(b, span.line as i64);
                let col = self.const_i64(b, span.col as i64);
                self.call_rt(b, "bone_rt_panic", &[msg, file, line, col])?;
                b.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap());
                b.switch_to_block(cont);
                b.seal_block(cont);
                self.terminated = false;
                Ok(self.const_i64(b, 0))
            }
            "read_line" | "input" => {
                if !args.is_empty() {
                    let prompt = self.expr(b, &args[0].value)?;
                    self.call_rt(b, "bone_rt_print_str", &[prompt])?;
                }
                self.call_rt(b, "bone_rt_read_line", &[])
            }
            "to_float" => {
                let ty = self.ty_of(&args[0].value);
                let v = self.expr(b, &args[0].value)?;
                if ty.is_float() {
                    Ok(v)
                } else {
                    let f = b.ins().fcvt_from_sint(types::F64, v);
                    Ok(b.ins().bitcast(types::I64, MemFlags::new(), f))
                }
            }
            "to_int" => {
                let ty = self.ty_of(&args[0].value);
                let v = self.expr(b, &args[0].value)?;
                if ty.is_float() {
                    let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
                    Ok(b.ins().fcvt_to_sint_sat(types::I64, f))
                } else {
                    Ok(v)
                }
            }
            "to_string" => {
                let ty = self.ty_of(&args[0].value);
                let v = self.expr(b, &args[0].value)?;
                self.to_string_gen(b, v, &ty)
            }
            "parse_int" | "string.parse_int" => {
                let s = self.expr(b, &args[0].value)?;
                let (val, found) = self.call_rt_found(b, "bone_rt_parse_int", &[s])?;
                // found here is err flag (0 ok / 1 err) per runtime ABI: parse returns err code,
                // out value written. call_rt_found returns (ret, out). Wait: ABI bone_rt_parse_int(s,out)->0 ok/1 err.
                // So val=err code, found=parsed value.
                let err_code = val;
                let parsed = found;
                self.make_result(b, err_code, parsed, "invalid integer")
            }
            "parse_float" | "string.parse_float" => {
                let s = self.expr(b, &args[0].value)?;
                let (err_code, parsed) = self.call_rt_found(b, "bone_rt_parse_float", &[s])?;
                self.make_result(b, err_code, parsed, "invalid float")
            }
            "len" => {
                let ty = self.ty_of(&args[0].value);
                let v = self.expr(b, &args[0].value)?;
                match ty {
                    Type::StringT => self.call_rt(b, "bone_rt_str_len", &[v]),
                    Type::MapT(_, _) => self.call_rt(b, "bone_rt_map_len", &[v]),
                    _ => Ok(self.vec_len_inline(b, v)),
                }
            }
            "sqrt" | "math.sqrt" => {
                let v = self.expr(b, &args[0].value)?;
                let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
                let r = b.ins().sqrt(f);
                Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
            }
            "sin" | "cos" | "tan" | "exp" | "log" | "floor" | "ceil" | "round"
            | "math.sin" | "math.cos" | "math.tan" | "math.exp" | "math.log"
            | "math.floor" | "math.ceil" | "math.round" => {
                let short = canon.rsplit('.').next().unwrap();
                let v = self.expr(b, &args[0].value)?;
                if matches!(short, "floor" | "ceil" | "round") {
                    let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
                    let r = match short {
                        "floor" => b.ins().floor(f),
                        "ceil" => b.ins().ceil(f),
                        _ => b.ins().nearest(f),
                    };
                    return Ok(b.ins().bitcast(types::I64, MemFlags::new(), r));
                }
                let rt = format!("bone_rt_math_{}", short);
                self.call_rt(b, &rt, &[v])
            }
            "pow" | "math.pow" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_math_pow", &vals)
            }
            "abs" | "math.abs" => {
                let ty = self.ty_of(&args[0].value);
                let v = self.expr(b, &args[0].value)?;
                if ty.is_float() {
                    let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
                    let r = b.ins().fabs(f);
                    Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
                } else {
                    let zero = self.const_i64(b, 0);
                    let neg = b.ins().isub(zero, v);
                    let is_neg = self.icmp(b, IntCC::SignedLessThan, v, zero);
                    Ok(self.select(b, is_neg, neg, v))
                }
            }
            "min" | "max" | "math.min" | "math.max" => {
                let ty = self.ty_of(&args[0].value);
                let vals = self.arg_vals(b, args)?;
                let is_min = canon.ends_with("min");
                if ty.is_float() {
                    let lf = b.ins().bitcast(types::F64, MemFlags::new(), vals[0]);
                    let rf = b.ins().bitcast(types::F64, MemFlags::new(), vals[1]);
                    let r = if is_min { b.ins().fmin(lf, rf) } else { b.ins().fmax(lf, rf) };
                    Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
                } else {
                    let cc = if is_min { IntCC::SignedLessThan } else { IntCC::SignedGreaterThan };
                    let cond = self.icmp(b, cc, vals[0], vals[1]);
                    Ok(self.select(b, cond, vals[0], vals[1]))
                }
            }
            "clamp" | "math.clamp" => {
                let ty = self.ty_of(&args[0].value);
                let vals = self.arg_vals(b, args)?;
                if ty.is_float() {
                    let x = b.ins().bitcast(types::F64, MemFlags::new(), vals[0]);
                    let lo = b.ins().bitcast(types::F64, MemFlags::new(), vals[1]);
                    let hi = b.ins().bitcast(types::F64, MemFlags::new(), vals[2]);
                    let inner = b.ins().fmax(x, lo);
                    let r = b.ins().fmin(inner, hi);
                    Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
                } else {
                    let ge_lo = self.icmp(b, IntCC::SignedGreaterThan, vals[0], vals[1]);
                    let a = self.select(b, ge_lo, vals[0], vals[1]);
                    let le_hi = self.icmp(b, IntCC::SignedLessThan, a, vals[2]);
                    Ok(self.select(b, le_hi, a, vals[2]))
                }
            }
            "ptr_of" | "ptr_mut_of" => self.address_of(b, &args[0].value),
            "exit" | "sys.exit" => {
                let v = self.expr(b, &args[0].value)?;
                self.call_rt(b, "bone_rt_exit", &[v])?;
                b.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap());
                let cont = b.create_block();
                b.switch_to_block(cont);
                b.seal_block(cont);
                self.terminated = false;
                Ok(self.const_i64(b, 0))
            }
            "range" | "list.range" => {
                let (lo, hi) = if args.len() == 1 {
                    (self.const_i64(b, 0), self.expr(b, &args[0].value)?)
                } else {
                    (self.expr(b, &args[0].value)?, self.expr(b, &args[1].value)?)
                };
                let cap = self.const_i64(b, 0);
                let vec = self.call_rt(b, "bone_rt_vec_new", &[cap])?;
                let idx_var = b.declare_var(types::I64);
                b.def_var(idx_var, lo);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, hi);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                self.vec_push_inline(b, vec, cur)?;
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(vec)
            }
            // ---- std.string ----
            "string.split" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_split", &vals)
            }
            "string.join" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_join", &vals)
            }
            "string.trim" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_trim", &vals)
            }
            "string.upper" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_upper", &vals)
            }
            "string.lower" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_lower", &vals)
            }
            "string.contains" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_contains", &vals)
            }
            "string.starts_with" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_starts_with", &vals)
            }
            "string.ends_with" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_ends_with", &vals)
            }
            "string.replace" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_replace", &vals)
            }
            "string.repeat" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_repeat", &vals)
            }
            "string.len" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_len", &vals)
            }
            "string.index_of" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_index_of", &vals)
            }
            "math.pi" => Ok(self.const_i64(b, std::f64::consts::PI.to_bits() as i64)),
            "math.e" => Ok(self.const_i64(b, std::f64::consts::E.to_bits() as i64)),
            // ---- std.list free functions delegate to method logic ----
            "list.map" | "list.filter" | "list.fold" | "list.find" | "list.any" | "list.all" => {
                let recv_v = self.expr(b, &args[0].value)?;
                let recv_ty = self.ty_of(&args[0].value);
                let method = canon.trim_start_matches("list.");
                self.method_builtin_gen(b, e, method, recv_v, &recv_ty, &args[1..])
            }
            "list.with_capacity" => {
                let cap = self.expr(b, &args[0].value)?;
                self.call_rt(b, "bone_rt_vec_with_capacity", &[cap])
            }
            "list.sort" | "list.reverse" => {
                let recv_v = self.expr(b, &args[0].value)?;
                let recv_ty = self.ty_of(&args[0].value);
                let method = canon.trim_start_matches("list.");
                // sort/reverse as free fn: mutate in place and return vec (documented)
                self.method_builtin_gen(b, e, method, recv_v, &recv_ty, &[])
            }
            "list.sum" | "list.min" | "list.max" => {
                let recv_v = self.expr(b, &args[0].value)?;
                let recv_ty = self.ty_of(&args[0].value);
                let method = canon.trim_start_matches("list.");
                self.method_builtin_gen(b, e, method, recv_v, &recv_ty, &[])
            }
            // ---- std.map ----
            "map.keys" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_keys", &vals)
            }
            "map.values" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_values", &vals)
            }
            "map.len" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_len", &vals)
            }
            "map.get" => {
                let vals = self.arg_vals(b, args)?;
                let (val, found) = self.call_rt_found(b, "bone_rt_map_get", &vals)?;
                self.make_option(b, val, found)
            }
            "map.has" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_has", &vals)
            }
            "map.remove" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_remove", &vals)
            }
            "map.set" | "map.insert" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_map_set", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "map.new" => {
                let ty = self.ty_of(e);
                let kind = match ty {
                    Type::MapT(k, _) if *k == Type::StringT => 1,
                    _ => 0,
                };
                let kv = self.const_i64(b, kind);
                self.call_rt(b, "bone_rt_map_new", &[kv])
            }
            // ---- std.file ----
            "file.read" => {
                let path = self.expr(b, &args[0].value)?;
                let (err_code, content) = self.call_rt_found(b, "bone_rt_file_read", &[path])?;
                self.make_result(b, err_code, content, "cannot read file")
            }
            "file.write" | "file.append" => {
                let vals = self.arg_vals(b, args)?;
                let rt = if canon == "file.write" { "bone_rt_file_write" } else { "bone_rt_file_append" };
                let err_code = self.call_rt(b, rt, &vals)?;
                let unit = self.const_i64(b, 0);
                self.make_result(b, err_code, unit, "cannot write file")
            }
            "file.exists" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_file_exists", &vals)
            }
            "file.delete" => {
                let vals = self.arg_vals(b, args)?;
                let err_code = self.call_rt(b, "bone_rt_file_delete", &vals)?;
                let unit = self.const_i64(b, 0);
                self.make_result(b, err_code, unit, "cannot delete file")
            }
            // ---- std.json ----
            "json.parse" => {
                let s = self.expr(b, &args[0].value)?;
                let (err_code, node) = self.call_rt_found(b, "bone_rt_json_parse", &[s])?;
                self.make_result(b, err_code, node, "invalid JSON")
            }
            "json.stringify" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_stringify", &vals)
            }
            "json.null" => self.call_rt(b, "bone_rt_json_null", &[]),
            "json.bool" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_bool", &vals)
            }
            "json.int" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_int", &vals)
            }
            "json.float" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_float", &vals)
            }
            "json.string" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_string", &vals)
            }
            "json.array" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_array", &vals)
            }
            "json.object" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_json_object", &vals)
            }
            // ---- std.time ----
            "time.now_ms" => self.call_rt(b, "bone_rt_time_now_ms", &[]),
            "time.sleep_ms" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_sleep_ms", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "time.format" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_time_format", &vals)
            }
            "time.now_string" => {
                let now = self.call_rt(b, "bone_rt_time_now_ms", &[])?;
                self.call_rt(b, "bone_rt_time_format", &[now])
            }
            // ---- std.random ----
            "random.seed" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_random_seed", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "random.next" => self.call_rt(b, "bone_rt_random_next", &[]),
            "random.range" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_random_range", &vals)
            }
            "random.float" => {
                let bits = self.call_rt(b, "bone_rt_random_next", &[])?;
                // top 53 bits -> [0,1)
                let shifted = b.ins().ushr_imm(bits, 11);
                let f = b.ins().fcvt_from_uint(types::F64, shifted);
                let denom = b.ins().f64const(9007199254740992.0);
                let r = b.ins().fdiv(f, denom);
                Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
            }
            "random.choice" => {
                let vec = self.expr(b, &args[0].value)?;
                let len = self.vec_len_inline(b, vec);
                let zero = self.const_i64(b, 0);
                let is_empty = self.icmp(b, IntCC::Equal, len, zero);
                let result = b.declare_var(types::I64);
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(result, none_obj);
                let pick_b = b.create_block();
                let end = b.create_block();
                self.brif(b, is_empty, end, pick_b);
                b.switch_to_block(pick_b);
                b.seal_block(pick_b);
                self.terminated = false;
                let idx = self.call_rt(b, "bone_rt_random_range", &[zero, len])?;
                let val = self.vec_get_inline(b, vec, idx, false)?;
                let some = self.make_tagged(b, 1, Some(val))?;
                b.def_var(result, some);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            "random.shuffle" => {
                let vec = self.expr(b, &args[0].value)?;
                let len = self.vec_len_inline(b, vec);
                // Fisher-Yates from the end
                let idx_var = b.declare_var(types::I64);
                let one = self.const_i64(b, 1);
                let start = b.ins().isub(len, one);
                b.def_var(idx_var, start);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let zero = self.const_i64(b, 0);
                let cond = self.icmp(b, IntCC::SignedGreaterThan, cur, zero);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let one = self.const_i64(b, 1);
                let hi = b.ins().iadd(cur, one);
                let j = self.call_rt(b, "bone_rt_random_range", &[zero, hi])?;
                let a = self.vec_get_inline(b, vec, cur, false)?;
                let bv = self.vec_get_inline(b, vec, j, false)?;
                self.vec_set_inline(b, vec, cur, bv, false)?;
                self.vec_set_inline(b, vec, j, a, false)?;
                let next = b.ins().isub(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(vec)
            }
            // ---- std.net ----
            // Runtime ABI: bone_rt_net_*(args..., out_ptr) -> 0 ok /
            // 1 err, with *out_ptr holding the Ok payload on success
            // and the error String on failure (dynamic message).
            "net.tcp_connect" | "net.tcp_listen" | "net.tcp_accept" | "net.tcp_read"
            | "net.tcp_write" | "net.tcp_set_timeout" | "net.udp_bind" | "net.udp_send"
            | "net.udp_recv" | "net.resolve" | "net.http_get" | "net.http_post" => {
                let rt = match canon {
                    "net.tcp_connect" => "bone_rt_net_tcp_connect",
                    "net.tcp_listen" => "bone_rt_net_tcp_listen",
                    "net.tcp_accept" => "bone_rt_net_tcp_accept",
                    "net.tcp_read" => "bone_rt_net_tcp_read",
                    "net.tcp_write" => "bone_rt_net_tcp_write",
                    "net.tcp_set_timeout" => "bone_rt_net_tcp_set_timeout",
                    "net.udp_bind" => "bone_rt_net_udp_bind",
                    "net.udp_send" => "bone_rt_net_udp_send",
                    "net.udp_recv" => "bone_rt_net_udp_recv",
                    "net.resolve" => "bone_rt_net_resolve",
                    "net.http_get" => "bone_rt_net_http_get",
                    _ => "bone_rt_net_http_post",
                };
                let mut vals = self.arg_vals(b, args)?;
                if canon == "net.http_post" && vals.len() == 2 {
                    // 2-argument form: default content type.
                    vals.push(self.string_ptr(b, "text/plain")?);
                }
                let (err_code, payload) = self.call_rt_found(b, rt, &vals)?;
                self.make_result_dyn(b, err_code, payload)
            }
            "net.listener_port" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_net_listener_port", &vals)
            }
            "net.udp_port" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_net_udp_port", &vals)
            }
            "net.tcp_close" | "net.listener_close" | "net.udp_close" => {
                let rt = match canon {
                    "net.tcp_close" => "bone_rt_net_tcp_close",
                    "net.listener_close" => "bone_rt_net_listener_close",
                    _ => "bone_rt_net_udp_close",
                };
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, rt, &vals)?;
                Ok(self.const_i64(b, 0))
            }
            // ---- std.thread ----
            "thread.spawn" => {
                let vals = self.arg_vals(b, args)?;
                // Hand the inline depth counter to the runtime
                // per-thread counter before another thread exists.
                self.depth_sync_multithreaded(b)?;
                self.call_rt(b, "bone_rt_thread_spawn", &vals)
            }
            "thread.join" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_thread_join", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.sleep_ms" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_sleep_ms", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.yield" => {
                self.call_rt(b, "bone_rt_thread_yield", &[])?;
                Ok(self.const_i64(b, 0))
            }
            "thread.channel" => self.call_rt(b, "bone_rt_channel_new", &[]),
            "thread.send" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_channel_send", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.recv" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_channel_recv", &vals)
            }
            "thread.try_recv" => {
                let vals = self.arg_vals(b, args)?;
                let (val, found) = self.call_rt_found(b, "bone_rt_channel_try_recv", &vals)?;
                self.make_option(b, val, found)
            }
            "thread.channel_close" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_channel_close", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.mutex_new" => self.call_rt(b, "bone_rt_mutex_new", &[]),
            "thread.mutex_lock" | "thread.lock" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_mutex_lock", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.mutex_unlock" | "thread.unlock" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_mutex_unlock", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.atomic_new" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_atomic_new", &vals)
            }
            "thread.atomic_load" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_atomic_load", &vals)
            }
            "thread.atomic_store" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_atomic_store", &vals)?;
                Ok(self.const_i64(b, 0))
            }
            "thread.atomic_add" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_atomic_add", &vals)
            }
            "thread.atomic_cas" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_atomic_cas", &vals)
            }
            // ---- std.async ----
            "async.spawn" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_spawn_closure", &vals)
            }
            "async.sleep_ms" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_sleep", &vals)
            }
            "async.block_on" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_await", &vals)
            }
            "async.try_await" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_try_await", &vals)
            }
            "async.timeout" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_timeout", &vals)
            }
            "async.join_all" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_join_all", &vals)
            }
            "async.select" => {
                let vals = self.arg_vals(b, args)?;
                self.async_helper_call(b, "bone_async_select", &vals)
            }
            // ---- std.sys ----
            "sys.getenv" => {
                let name = self.expr(b, &args[0].value)?;
                let (val, found) = self.call_rt_found(b, "bone_rt_getenv", &[name])?;
                self.make_option(b, val, found)
            }
            "sys.platform" => self.string_ptr(b, self.cg.target.platform_name()),
            "sys.arch" => self.string_ptr(b, self.cg.target.arch_name()),
            _ => Err(Diagnostic::new(span, "E5406", format!("builtin {} not implemented in codegen", canon))),
        }
    }

    pub fn make_result(&mut self, b: &mut FunctionBuilder, err_code: Val, ok_val: Val, err_msg: &str) -> BResult<Val> {
        let obj = self.alloc_slots(b, 2)?;
        let zero = self.const_i64(b, 0);
        let is_ok = self.icmp(b, IntCC::Equal, err_code, zero);
        self.store_slot(b, obj, 0, is_ok);
        let result = b.declare_var(types::I64);
        b.def_var(result, ok_val);
        let err_b = b.create_block();
        let end = b.create_block();
        self.brif(b, is_ok, end, err_b);
        b.switch_to_block(err_b);
        b.seal_block(err_b);
        self.terminated = false;
        let msg = self.string_ptr(b, err_msg)?;
        b.def_var(result, msg);
        b.ins().jump(end, &[]);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        let payload = b.use_var(result);
        self.store_slot(b, obj, 1, payload);
        Ok(obj)
    }

    /// Result where the runtime already wrote the correct payload
    /// (Ok value, or the dynamic error String) into the out slot:
    /// tag is 1 for Ok / 0 for Err, payload passes through unchanged.
    pub fn make_result_dyn(
        &mut self,
        b: &mut FunctionBuilder,
        err_code: Val,
        payload: Val,
    ) -> BResult<Val> {
        let obj = self.alloc_slots(b, 2)?;
        let zero = self.const_i64(b, 0);
        let is_ok = self.icmp(b, IntCC::Equal, err_code, zero);
        self.store_slot(b, obj, 0, is_ok);
        self.store_slot(b, obj, 1, payload);
        Ok(obj)
    }

    pub fn method_builtin_gen(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        method: &str,
        recv_v: Val,
        recv_ty: &Type,
        args: &[Arg],
    ) -> BResult<Val> {
        let span = e.span.clone();
        match (recv_ty, method) {
            (Type::StringT, "len") => self.call_rt(b, "bone_rt_str_len", &[recv_v]),
            (Type::StringT, "char_count") => {
                // count utf8 leading bytes via data pointer
                let data = self.call_rt(b, "bone_rt_str_data", &[recv_v])?;
                let len = self.call_rt(b, "bone_rt_str_len", &[recv_v])?;
                let idx_var = b.declare_var(types::I64);
                let count_var = b.declare_var(types::I64);
                let zero = self.const_i64(b, 0);
                b.def_var(idx_var, zero);
                b.def_var(count_var, zero);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, len);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let addr = b.ins().iadd(data, cur);
                let byte = b.ins().load(types::I8, MemFlags::trusted(), addr, 0);
                let byte64 = b.ins().uextend(types::I64, byte);
                let mask = self.const_i64(b, 0xC0);
                let masked = b.ins().band(byte64, mask);
                let cont = self.const_i64(b, 0x80);
                let is_cont = self.icmp(b, IntCC::Equal, masked, cont);
                let count = b.use_var(count_var);
                let one = self.const_i64(b, 1);
                let inc = b.ins().iadd(count, one);
                let new_count = self.select(b, is_cont, count, inc);
                b.def_var(count_var, new_count);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(count_var))
            }
            (Type::StringT, "upper") => self.call_rt(b, "bone_rt_str_upper", &[recv_v]),
            (Type::StringT, "lower") => self.call_rt(b, "bone_rt_str_lower", &[recv_v]),
            (Type::StringT, "trim") => self.call_rt(b, "bone_rt_str_trim", &[recv_v]),
            (Type::StringT, "contains") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_contains", &[recv_v, vals[0]])
            }
            (Type::StringT, "starts_with") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_starts_with", &[recv_v, vals[0]])
            }
            (Type::StringT, "ends_with") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_ends_with", &[recv_v, vals[0]])
            }
            (Type::StringT, "replace") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_replace", &[recv_v, vals[0], vals[1]])
            }
            (Type::StringT, "split") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_split", &[recv_v, vals[0]])
            }
            (Type::StringT, "repeat") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_repeat", &[recv_v, vals[0]])
            }
            (Type::StringT, "index_of") => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_index_of", &[recv_v, vals[0]])
            }
            (Type::StringT, "slice") => {
                let vals = self.arg_vals(b, args)?;
                let (file, line, col) = self.loc_vals(b, &span)?;
                self.call_rt(b, "bone_rt_str_slice_loc", &[recv_v, vals[0], vals[1], file, line, col])
            }
            (Type::StringT, "chars") => {
                let byte_len = self.call_rt(b, "bone_rt_str_len", &[recv_v])?;
                let zero0 = self.const_i64(b, 0);
                let is_empty = self.icmp(b, IntCC::Equal, byte_len, zero0);
                let parts_var = b.declare_var(types::I64);
                let cap0 = self.const_i64(b, 0);
                let empty_vec = self.call_rt(b, "bone_rt_vec_new", &[cap0])?;
                b.def_var(parts_var, empty_vec);
                let split_b = b.create_block();
                let after_split = b.create_block();
                self.brif(b, is_empty, after_split, split_b);
                b.switch_to_block(split_b);
                b.seal_block(split_b);
                self.terminated = false;
                let empty = self.string_ptr(b, "")?;
                let split_parts = self.call_rt(b, "bone_rt_str_split", &[recv_v, empty])?;
                b.def_var(parts_var, split_parts);
                b.ins().jump(after_split, &[]);
                b.switch_to_block(after_split);
                b.seal_block(after_split);
                self.terminated = false;
                let parts = b.use_var(parts_var);
                let len = self.vec_len_inline(b, parts);
                let cap = self.const_i64(b, 0);
                let vec = self.call_rt(b, "bone_rt_vec_new", &[cap])?;
                let idx_var = b.declare_var(types::I64);
                let zero = self.const_i64(b, 0);
                b.def_var(idx_var, zero);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, len);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let piece = self.vec_get_inline(b, parts, cur, false)?;
                let zero2 = self.const_i64(b, 0);
                let ch = self.call_rt(b, "bone_rt_str_char_at", &[piece, zero2])?;
                self.vec_push_inline(b, vec, ch)?;
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(vec)
            }
            (Type::StringT, "to_int") => {
                let (err_code, parsed) = self.call_rt_found(b, "bone_rt_parse_int", &[recv_v])?;
                self.make_result(b, err_code, parsed, "invalid integer")
            }
            (Type::StringT, "to_float") => {
                let (err_code, parsed) = self.call_rt_found(b, "bone_rt_parse_float", &[recv_v])?;
                self.make_result(b, err_code, parsed, "invalid float")
            }
            (Type::StringT, "as_ptr") => self.call_rt(b, "bone_rt_str_data", &[recv_v]),
            (Type::VecT(elem), _) => {
                let elem = (**elem).clone();
                self.vec_method_gen(b, e, method, recv_v, &elem, args)
            }
            (Type::Array(_, n), "len") => Ok(self.const_i64(b, *n as i64)),
            (Type::Array(_, n), "is_empty") => Ok(self.const_i64(b, if *n == 0 { 1 } else { 0 })),
            (Type::MapT(_, _), _) => match method {
                "len" => self.call_rt(b, "bone_rt_map_len", &[recv_v]),
                "is_empty" => {
                    let len = self.call_rt(b, "bone_rt_map_len", &[recv_v])?;
                    let zero = self.const_i64(b, 0);
                    Ok(self.icmp(b, IntCC::Equal, len, zero))
                }
                "get" => {
                    let vals = self.arg_vals(b, args)?;
                    let (val, found) = self.call_rt_found(b, "bone_rt_map_get", &[recv_v, vals[0]])?;
                    self.make_option(b, val, found)
                }
                "get_or" => {
                    let vals = self.arg_vals(b, args)?;
                    let (val, found) = self.call_rt_found(b, "bone_rt_map_get", &[recv_v, vals[0]])?;
                    Ok(self.select(b, found, val, vals[1]))
                }
                "has" => {
                    let vals = self.arg_vals(b, args)?;
                    self.call_rt(b, "bone_rt_map_has", &[recv_v, vals[0]])
                }
                "set" | "insert" => {
                    let vals = self.arg_vals(b, args)?;
                    self.call_rt(b, "bone_rt_map_set", &[recv_v, vals[0], vals[1]])?;
                    Ok(self.const_i64(b, 0))
                }
                "remove" => {
                    let vals = self.arg_vals(b, args)?;
                    self.call_rt(b, "bone_rt_map_remove", &[recv_v, vals[0]])
                }
                "keys" => self.call_rt(b, "bone_rt_map_keys", &[recv_v]),
                "values" => self.call_rt(b, "bone_rt_map_values", &[recv_v]),
                "clear" => {
                    self.call_rt(b, "bone_rt_map_clear", &[recv_v])?;
                    Ok(self.const_i64(b, 0))
                }
                _ => Err(Diagnostic::new(span, "E5407", format!("Map method {} not implemented", method))),
            },
            (Type::OptionT(inner), _) => {
                let inner = (**inner).clone();
                match method {
                    "is_some" => Ok(self.load_slot(b, recv_v, 0)),
                    "is_none" => {
                        let tag = self.load_slot(b, recv_v, 0);
                        let one = self.const_i64(b, 1);
                        Ok(b.ins().bxor(tag, one))
                    }
                    "unwrap" => {
                        let tag = self.load_slot(b, recv_v, 0);
                        let zero = self.const_i64(b, 0);
                        let is_none = self.icmp(b, IntCC::Equal, tag, zero);
                        self.panic_if(b, is_none, "unwrap on None", &span)?;
                        Ok(self.load_slot(b, recv_v, 1))
                    }
                    "unwrap_or" => {
                        let default = self.expr(b, &args[0].value)?;
                        let tag = self.load_slot(b, recv_v, 0);
                        let payload = self.load_slot(b, recv_v, 1);
                        Ok(self.select(b, tag, payload, default))
                    }
                    "map" => {
                        let closure = self.expr(b, &args[0].value)?;
                        let tag = self.load_slot(b, recv_v, 0);
                        let result = b.declare_var(types::I64);
                        let none_obj = self.make_tagged(b, 0, None)?;
                        b.def_var(result, none_obj);
                        let some_b = b.create_block();
                        let end = b.create_block();
                        self.brif(b, tag, some_b, end);
                        b.switch_to_block(some_b);
                        b.seal_block(some_b);
                        self.terminated = false;
                        let payload = self.load_slot(b, recv_v, 1);
                        let mapped = self.call_closure_val(b, closure, &[payload])?;
                        let some = self.make_tagged(b, 1, Some(mapped))?;
                        b.def_var(result, some);
                        b.ins().jump(end, &[]);
                        b.switch_to_block(end);
                        b.seal_block(end);
                        self.terminated = false;
                        let _ = inner;
                        Ok(b.use_var(result))
                    }
                    _ => Err(Diagnostic::new(span, "E5407", format!("Option method {} not implemented", method))),
                }
            }
            (Type::ResultT(ok_ty, _), _) => {
                let ok_ty = (**ok_ty).clone();
                match method {
                    "is_ok" => Ok(self.load_slot(b, recv_v, 0)),
                    "is_err" => {
                        let tag = self.load_slot(b, recv_v, 0);
                        let one = self.const_i64(b, 1);
                        Ok(b.ins().bxor(tag, one))
                    }
                    "unwrap" => {
                        let tag = self.load_slot(b, recv_v, 0);
                        let zero = self.const_i64(b, 0);
                        let is_err = self.icmp(b, IntCC::Equal, tag, zero);
                        self.panic_if(b, is_err, "unwrap on Err", &span)?;
                        Ok(self.load_slot(b, recv_v, 1))
                    }
                    "unwrap_or" => {
                        let default = self.expr(b, &args[0].value)?;
                        let tag = self.load_slot(b, recv_v, 0);
                        let payload = self.load_slot(b, recv_v, 1);
                        Ok(self.select(b, tag, payload, default))
                    }
                    "map" => {
                        let closure = self.expr(b, &args[0].value)?;
                        let tag = self.load_slot(b, recv_v, 0);
                        let result = b.declare_var(types::I64);
                        b.def_var(result, recv_v);
                        let ok_b = b.create_block();
                        let end = b.create_block();
                        self.brif(b, tag, ok_b, end);
                        b.switch_to_block(ok_b);
                        b.seal_block(ok_b);
                        self.terminated = false;
                        let payload = self.load_slot(b, recv_v, 1);
                        let mapped = self.call_closure_val(b, closure, &[payload])?;
                        let ok_obj = self.make_tagged(b, 1, Some(mapped))?;
                        b.def_var(result, ok_obj);
                        b.ins().jump(end, &[]);
                        b.switch_to_block(end);
                        b.seal_block(end);
                        self.terminated = false;
                        let _ = ok_ty;
                        Ok(b.use_var(result))
                    }
                    _ => Err(Diagnostic::new(span, "E5407", format!("Result method {} not implemented", method))),
                }
            }
            (Type::Json, _) => match method {
                "kind" => {
                    let kind = self.call_rt(b, "bone_rt_json_kind", &[recv_v])?;
                    // map kind code to name via branches
                    let result = b.declare_var(types::I64);
                    let null_s = self.string_ptr(b, "null")?;
                    b.def_var(result, null_s);
                    let names = ["null", "bool", "int", "float", "string", "array", "object"];
                    let end = b.create_block();
                    for (i, n) in names.iter().enumerate().skip(1) {
                        let lit = self.const_i64(b, i as i64);
                        let is = self.icmp(b, IntCC::Equal, kind, lit);
                        let arm_b = b.create_block();
                        let next_b = b.create_block();
                        self.brif(b, is, arm_b, next_b);
                        b.switch_to_block(arm_b);
                        b.seal_block(arm_b);
                        self.terminated = false;
                        let s = self.string_ptr(b, n)?;
                        b.def_var(result, s);
                        b.ins().jump(end, &[]);
                        b.switch_to_block(next_b);
                        b.seal_block(next_b);
                        self.terminated = false;
                    }
                    b.ins().jump(end, &[]);
                    b.switch_to_block(end);
                    b.seal_block(end);
                    self.terminated = false;
                    Ok(b.use_var(result))
                }
                "is_null" | "is_bool" | "is_int" | "is_float" | "is_string" | "is_array" | "is_object" => {
                    let kind = self.call_rt(b, "bone_rt_json_kind", &[recv_v])?;
                    let want = match method {
                        "is_null" => 0,
                        "is_bool" => 1,
                        "is_int" => 2,
                        "is_float" => 3,
                        "is_string" => 4,
                        "is_array" => 5,
                        _ => 6,
                    };
                    let lit = self.const_i64(b, want);
                    Ok(self.icmp(b, IntCC::Equal, kind, lit))
                }
                "as_int" => {
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_as_int", &[recv_v])?;
                    self.make_option(b, val, found)
                }
                "as_float" => {
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_as_float_bits", &[recv_v])?;
                    self.make_option(b, val, found)
                }
                "as_bool" => {
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_as_bool", &[recv_v])?;
                    self.make_option(b, val, found)
                }
                "as_string" => {
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_as_string", &[recv_v])?;
                    self.make_option(b, val, found)
                }
                "get" => {
                    let vals = self.arg_vals(b, args)?;
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_get", &[recv_v, vals[0]])?;
                    self.make_option(b, val, found)
                }
                "at" => {
                    let vals = self.arg_vals(b, args)?;
                    let (val, found) = self.call_rt_found(b, "bone_rt_json_at", &[recv_v, vals[0]])?;
                    self.make_option(b, val, found)
                }
                "len" => self.call_rt(b, "bone_rt_json_len", &[recv_v]),
                "stringify" => self.call_rt(b, "bone_rt_json_stringify", &[recv_v]),
                _ => Err(Diagnostic::new(span, "E5407", format!("Json method {} not implemented", method))),
            },
            (t, "to_string") => self.to_string_gen(b, recv_v, t),
            (t, "abs") if t.is_numeric() => {
                if t.is_float() {
                    let f = b.ins().bitcast(types::F64, MemFlags::new(), recv_v);
                    let r = b.ins().fabs(f);
                    Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
                } else {
                    let zero = self.const_i64(b, 0);
                    let neg = b.ins().isub(zero, recv_v);
                    let is_neg = self.icmp(b, IntCC::SignedLessThan, recv_v, zero);
                    Ok(self.select(b, is_neg, neg, recv_v))
                }
            }
            (Type::Int, "to_float") => {
                let f = b.ins().fcvt_from_sint(types::F64, recv_v);
                Ok(b.ins().bitcast(types::I64, MemFlags::new(), f))
            }
            (Type::Float, "to_int") => {
                let f = b.ins().bitcast(types::F64, MemFlags::new(), recv_v);
                Ok(b.ins().fcvt_to_sint_sat(types::I64, f))
            }
            (Type::Float, "floor" | "ceil" | "round" | "sqrt") => {
                let f = b.ins().bitcast(types::F64, MemFlags::new(), recv_v);
                let r = match method {
                    "floor" => b.ins().floor(f),
                    "ceil" => b.ins().ceil(f),
                    "round" => b.ins().nearest(f),
                    _ => b.ins().sqrt(f),
                };
                Ok(b.ins().bitcast(types::I64, MemFlags::new(), r))
            }
            (Type::Float, "is_nan") => {
                let f = b.ins().bitcast(types::F64, MemFlags::new(), recv_v);
                Ok(self.fcmp(b, FloatCC::Unordered, f, f))
            }
            (Type::Float, "is_inf") => {
                let f = b.ins().bitcast(types::F64, MemFlags::new(), recv_v);
                let r = b.ins().fabs(f);
                let inf = b.ins().f64const(f64::INFINITY);
                Ok(self.fcmp(b, FloatCC::Equal, r, inf))
            }
            (Type::Char, "code") => Ok(recv_v),
            _ => Err(Diagnostic::new(span, "E5407",
                format!("method {} on {} not implemented in codegen", method, recv_ty.display()))),
        }
    }

    fn vec_method_gen(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        method: &str,
        recv_v: Val,
        elem: &Type,
        args: &[Arg],
    ) -> BResult<Val> {
        let span = e.span.clone();
        match method {
            "len" => Ok(self.vec_len_inline(b, recv_v)),
            "is_empty" => {
                let len = self.vec_len_inline(b, recv_v);
                let zero = self.const_i64(b, 0);
                Ok(self.icmp(b, IntCC::Equal, len, zero))
            }
            "push" => {
                let vals = self.arg_vals(b, args)?;
                self.vec_push_inline(b, recv_v, vals[0])?;
                Ok(self.const_i64(b, 0))
            }
            "reserve" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_vec_reserve", &[recv_v, vals[0]])?;
                Ok(self.const_i64(b, 0))
            }
            "capacity" => self.call_rt(b, "bone_rt_vec_capacity", &[recv_v]),
            "pop" => {
                let len = self.vec_len_inline(b, recv_v);
                let zero = self.const_i64(b, 0);
                let is_empty = self.icmp(b, IntCC::Equal, len, zero);
                let result = b.declare_var(types::I64);
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(result, none_obj);
                let pop_b = b.create_block();
                let end = b.create_block();
                self.brif(b, is_empty, end, pop_b);
                b.switch_to_block(pop_b);
                b.seal_block(pop_b);
                self.terminated = false;
                let val = self.call_rt(b, "bone_rt_vec_pop", &[recv_v])?;
                let some = self.make_tagged(b, 1, Some(val))?;
                b.def_var(result, some);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            "first" | "last" => {
                let len = self.vec_len_inline(b, recv_v);
                let zero = self.const_i64(b, 0);
                let is_empty = self.icmp(b, IntCC::Equal, len, zero);
                let result = b.declare_var(types::I64);
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(result, none_obj);
                let get_b = b.create_block();
                let end = b.create_block();
                self.brif(b, is_empty, end, get_b);
                b.switch_to_block(get_b);
                b.seal_block(get_b);
                self.terminated = false;
                let idx = if method == "first" {
                    zero
                } else {
                    let one = self.const_i64(b, 1);
                    b.ins().isub(len, one)
                };
                let val = self.vec_get_inline(b, recv_v, idx, true)?;
                let some = self.make_tagged(b, 1, Some(val))?;
                b.def_var(result, some);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            "get" => {
                let vals = self.arg_vals(b, args)?;
                let len = self.vec_len_inline(b, recv_v);
                let zero = self.const_i64(b, 0);
                let below = self.icmp(b, IntCC::SignedLessThan, vals[0], zero);
                let above = self.icmp(b, IntCC::SignedGreaterThanOrEqual, vals[0], len);
                let oob = b.ins().bor(below, above);
                let result = b.declare_var(types::I64);
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(result, none_obj);
                let get_b = b.create_block();
                let end = b.create_block();
                self.brif(b, oob, end, get_b);
                b.switch_to_block(get_b);
                b.seal_block(get_b);
                self.terminated = false;
                let val = self.vec_get_inline(b, recv_v, vals[0], true)?;
                let some = self.make_tagged(b, 1, Some(val))?;
                b.def_var(result, some);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            "set" => {
                let vals = self.arg_vals(b, args)?;
                self.vec_set_inline_loc(b, recv_v, vals[0], vals[1], false, Some(&span))?;
                Ok(self.const_i64(b, 0))
            }
            "insert" => {
                let vals = self.arg_vals(b, args)?;
                let (file, line, col) = self.loc_vals(b, &span)?;
                self.call_rt(b, "bone_rt_vec_insert_loc", &[recv_v, vals[0], vals[1], file, line, col])?;
                Ok(self.const_i64(b, 0))
            }
            "remove" => {
                let vals = self.arg_vals(b, args)?;
                let (file, line, col) = self.loc_vals(b, &span)?;
                self.call_rt(b, "bone_rt_vec_remove_loc", &[recv_v, vals[0], file, line, col])
            }
            "contains" => {
                let vals = self.arg_vals(b, args)?;
                if *elem == Type::StringT {
                    self.call_rt(b, "bone_rt_vec_contains_str", &[recv_v, vals[0]])
                } else if matches!(elem, Type::Named(_, _) | Type::VecT(_) | Type::MapT(_, _)) {
                    // deep contains via loop
                    self.vec_contains_deep(b, recv_v, vals[0], elem)
                } else {
                    self.call_rt(b, "bone_rt_vec_contains_int", &[recv_v, vals[0]])
                }
            }
            "index_of" => {
                let vals = self.arg_vals(b, args)?;
                if *elem == Type::StringT {
                    // runtime has index_of_int only; do deep loop for strings
                    self.vec_index_of_deep(b, recv_v, vals[0], elem)
                } else {
                    self.call_rt(b, "bone_rt_vec_index_of_int", &[recv_v, vals[0]])
                }
            }
            "reverse" => {
                self.call_rt(b, "bone_rt_vec_reverse", &[recv_v])?;
                Ok(recv_v)
            }
            "sort" => {
                let rt = if elem.is_float() {
                    "bone_rt_vec_sort_float"
                } else if *elem == Type::StringT {
                    "bone_rt_vec_sort_str"
                } else {
                    "bone_rt_vec_sort_int"
                };
                self.call_rt(b, rt, &[recv_v])?;
                Ok(recv_v)
            }
            "clear" => {
                self.call_rt(b, "bone_rt_vec_clear", &[recv_v])?;
                Ok(self.const_i64(b, 0))
            }
            "slice" => {
                let vals = self.arg_vals(b, args)?;
                let (file, line, col) = self.loc_vals(b, &span)?;
                self.call_rt(b, "bone_rt_vec_slice_loc", &[recv_v, vals[0], vals[1], file, line, col])
            }
            "concat" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_vec_concat", &[recv_v, vals[0]])
            }
            "join" => {
                let vals = self.arg_vals(b, args)?;
                self.call_rt(b, "bone_rt_str_join", &[recv_v, vals[0]])
            }
            "sum" => {
                let len = self.vec_len_inline(b, recv_v);
                let acc_var = b.declare_var(types::I64);
                let zero = if elem.is_float() {
                    self.const_i64(b, 0f64.to_bits() as i64)
                } else {
                    self.const_i64(b, 0)
                };
                b.def_var(acc_var, zero);
                let idx_var = b.declare_var(types::I64);
                let zero_i = self.const_i64(b, 0);
                b.def_var(idx_var, zero_i);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, len);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let val = self.vec_get_inline(b, recv_v, cur, false)?;
                let acc = b.use_var(acc_var);
                let new_acc = self.binary_op_typed(b, "+", acc, val, elem, &span)?;
                b.def_var(acc_var, new_acc);
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(acc_var))
            }
            "min" | "max" => {
                let len = self.vec_len_inline(b, recv_v);
                let zero = self.const_i64(b, 0);
                let is_empty = self.icmp(b, IntCC::Equal, len, zero);
                let result = b.declare_var(types::I64);
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(result, none_obj);
                let go_b = b.create_block();
                let end = b.create_block();
                self.brif(b, is_empty, end, go_b);
                b.switch_to_block(go_b);
                b.seal_block(go_b);
                self.terminated = false;
                let first = self.vec_get_inline(b, recv_v, zero, false)?;
                let best_var = b.declare_var(types::I64);
                b.def_var(best_var, first);
                let idx_var = b.declare_var(types::I64);
                let one = self.const_i64(b, 1);
                b.def_var(idx_var, one);
                let head = b.create_block();
                let body_b = b.create_block();
                let done = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, len);
                self.brif(b, cond, body_b, done);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let val = self.vec_get_inline(b, recv_v, cur, false)?;
                let best = b.use_var(best_var);
                let op = if method == "min" { "<" } else { ">" };
                let better = self.binary_op_typed(b, op, val, best, elem, &span)?;
                let new_best = self.select(b, better, val, best);
                b.def_var(best_var, new_best);
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(done);
                b.seal_block(done);
                self.terminated = false;
                let best = b.use_var(best_var);
                let some = self.make_tagged(b, 1, Some(best))?;
                b.def_var(result, some);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            "map" | "filter" | "find" | "any" | "all" | "fold" => {
                self.vec_higher_order(b, e, method, recv_v, elem, args)
            }
            "enumerate" => {
                let len = self.vec_len_inline(b, recv_v);
                let cap = self.const_i64(b, 0);
                let out = self.call_rt(b, "bone_rt_vec_new", &[cap])?;
                let idx_var = b.declare_var(types::I64);
                let zero = self.const_i64(b, 0);
                b.def_var(idx_var, zero);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = self.icmp(b, IntCC::SignedLessThan, cur, len);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let val = self.vec_get_inline(b, recv_v, cur, false)?;
                let tuple = self.alloc_slots(b, 2)?;
                self.store_slot(b, tuple, 0, cur);
                self.store_slot(b, tuple, 1, val);
                self.vec_push_inline(b, out, tuple)?;
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(out)
            }
            _ => Err(Diagnostic::new(span, "E5407", format!("Vec method {} not implemented", method))),
        }
    }

    fn vec_contains_deep(&mut self, b: &mut FunctionBuilder, vec: Val, needle: Val, elem: &Type) -> BResult<Val> {
        let idx = self.vec_index_of_deep(b, vec, needle, elem)?;
        let neg_one = self.const_i64(b, -1);
        Ok(self.icmp(b, IntCC::NotEqual, idx, neg_one))
    }
    fn vec_index_of_deep(&mut self, b: &mut FunctionBuilder, vec: Val, needle: Val, elem: &Type) -> BResult<Val> {
        let len = self.vec_len_inline(b, vec);
        let result = b.declare_var(types::I64);
        let neg_one = self.const_i64(b, -1);
        b.def_var(result, neg_one);
        let idx_var = b.declare_var(types::I64);
        let zero = self.const_i64(b, 0);
        b.def_var(idx_var, zero);
        let head = b.create_block();
        let body_b = b.create_block();
        let end = b.create_block();
        b.ins().jump(head, &[]);
        b.switch_to_block(head);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let found = b.use_var(result);
        let not_found = self.icmp(b, IntCC::Equal, found, neg_one);
        let in_range = self.icmp(b, IntCC::SignedLessThan, cur, len);
        let cond = b.ins().band(not_found, in_range);
        self.brif(b, cond, body_b, end);
        b.switch_to_block(body_b);
        b.seal_block(body_b);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let val = self.vec_get_inline(b, vec, cur, false)?;
        let eq = self.equals_gen(b, val, needle, elem)?;
        let cur_result = b.use_var(result);
        let new_result = self.select(b, eq, cur, cur_result);
        b.def_var(result, new_result);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.def_var(idx_var, next);
        b.ins().jump(head, &[]);
        b.seal_block(head);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(b.use_var(result))
    }

    fn vec_higher_order(
        &mut self,
        b: &mut FunctionBuilder,
        e: &Expr,
        method: &str,
        recv_v: Val,
        _elem: &Type,
        args: &[Arg],
    ) -> BResult<Val> {
        let len = self.vec_len_inline(b, recv_v);
        let (closure, init_val) = if method == "fold" {
            let init = self.expr(b, &args[0].value)?;
            let closure = self.expr(b, &args[1].value)?;
            (closure, Some(init))
        } else {
            (self.expr(b, &args[0].value)?, None)
        };
        let out_vec = if matches!(method, "map" | "filter") {
            let cap = self.const_i64(b, 0);
            Some(self.call_rt(b, "bone_rt_vec_new", &[cap])?)
        } else {
            None
        };
        let acc_var = b.declare_var(types::I64);
        match method {
            "fold" => b.def_var(acc_var, init_val.unwrap()),
            "any" => {
                let z = self.const_i64(b, 0);
                b.def_var(acc_var, z);
            }
            "all" => {
                let o = self.const_i64(b, 1);
                b.def_var(acc_var, o);
            }
            "find" => {
                let none_obj = self.make_tagged(b, 0, None)?;
                b.def_var(acc_var, none_obj);
            }
            _ => {
                let z = self.const_i64(b, 0);
                b.def_var(acc_var, z);
            }
        }
        let idx_var = b.declare_var(types::I64);
        let zero = self.const_i64(b, 0);
        b.def_var(idx_var, zero);
        let head = b.create_block();
        let body_b = b.create_block();
        let end = b.create_block();
        b.ins().jump(head, &[]);
        b.switch_to_block(head);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let in_range = self.icmp(b, IntCC::SignedLessThan, cur, len);
        let cond = match method {
            "any" => {
                let acc = b.use_var(acc_var);
                let not_done = self.icmp(b, IntCC::Equal, acc, zero);
                b.ins().band(not_done, in_range)
            }
            "all" => {
                let acc = b.use_var(acc_var);
                b.ins().band(acc, in_range)
            }
            "find" => {
                let acc = b.use_var(acc_var);
                let tag = self.load_slot(b, acc, 0);
                let not_done = self.icmp(b, IntCC::Equal, tag, zero);
                b.ins().band(not_done, in_range)
            }
            _ => in_range,
        };
        self.brif(b, cond, body_b, end);
        b.switch_to_block(body_b);
        b.seal_block(body_b);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let val = self.vec_get_inline(b, recv_v, cur, false)?;
        match method {
            "map" => {
                let mapped = self.call_closure_val(b, closure, &[val])?;
                self.vec_push_inline(b, out_vec.unwrap(), mapped)?;
            }
            "filter" => {
                let keep = self.call_closure_val(b, closure, &[val])?;
                let push_b = b.create_block();
                let after = b.create_block();
                self.brif(b, keep, push_b, after);
                b.switch_to_block(push_b);
                b.seal_block(push_b);
                self.terminated = false;
                self.vec_push_inline(b, out_vec.unwrap(), val)?;
                b.ins().jump(after, &[]);
                b.switch_to_block(after);
                b.seal_block(after);
                self.terminated = false;
            }
            "find" => {
                let hit = self.call_closure_val(b, closure, &[val])?;
                let set_b = b.create_block();
                let after = b.create_block();
                self.brif(b, hit, set_b, after);
                b.switch_to_block(set_b);
                b.seal_block(set_b);
                self.terminated = false;
                let some = self.make_tagged(b, 1, Some(val))?;
                b.def_var(acc_var, some);
                b.ins().jump(after, &[]);
                b.switch_to_block(after);
                b.seal_block(after);
                self.terminated = false;
            }
            "any" | "all" => {
                let r = self.call_closure_val(b, closure, &[val])?;
                b.def_var(acc_var, r);
            }
            "fold" => {
                let acc = b.use_var(acc_var);
                let r = self.call_closure_val(b, closure, &[acc, val])?;
                b.def_var(acc_var, r);
            }
            _ => unreachable!(),
        }
        let cur = b.use_var(idx_var);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.def_var(idx_var, next);
        b.ins().jump(head, &[]);
        b.seal_block(head);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        let _ = e;
        match method {
            "map" | "filter" => Ok(out_vec.unwrap()),
            _ => Ok(b.use_var(acc_var)),
        }
    }
}

// ---------------------------------------------------------------------
// Small-function inlining (release builds only).
//
// Eligible: a non-generic, non-recursive function whose body is a
// single return/expression statement with a small expression tree
// and no closures, `?`, match expressions, references, asm or
// comptime. Arguments are evaluated exactly once into fresh locals
// and parameters renamed to them, so side effects, evaluation
// order and name resolution are preserved; the cloned expression
// keeps its checker annotation ids, so types/call resolution/field
// indices stay valid. Anything else is a normal call. Recursive
// functions are never inlined (their depth guard must count every
// frame), and nesting is capped so expansion stays bounded.
// ---------------------------------------------------------------------

const INLINE_MAX_NODES: usize = 32;
const INLINE_MAX_DEPTH: usize = 4;
const INLINE_MAX_PARAMS: usize = 6;

fn inline_expr_ok(e: &Expr, checked: &crate::checker::Checked, budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    if let Some(Resolved::Builtin(canon)) = checked.ann.calls.get(&e.id) {
        if canon == "ptr_of" || canon == "ptr_mut_of" {
            return false;
        }
    }
    match &e.kind {
        ExprKind::Closure { .. }
        | ExprKind::Await(_)
        | ExprKind::Try(_)
        | ExprKind::MatchExpr { .. }
        | ExprKind::Ref(_, _)
        | ExprKind::Asm(_)
        | ExprKind::Comptime(_)
        | ExprKind::StructUpdate { .. } => false,
        ExprKind::Binary(a, _, b) | ExprKind::Index(a, b) => {
            inline_expr_ok(a, checked, budget) && inline_expr_ok(b, checked, budget)
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::Deref(a)
        | ExprKind::Cast(a, _) => inline_expr_ok(a, checked, budget),
        ExprKind::Call { callee, args } => {
            inline_expr_ok(callee, checked, budget)
                && args.iter().all(|a| inline_expr_ok(&a.value, checked, budget))
        }
        ExprKind::Method { recv, args, .. } => {
            inline_expr_ok(recv, checked, budget)
                && args.iter().all(|a| inline_expr_ok(&a.value, checked, budget))
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            items.iter().all(|i| inline_expr_ok(i, checked, budget))
        }
        ExprKind::MapLit(pairs) => pairs
            .iter()
            .all(|(k, v)| inline_expr_ok(k, checked, budget) && inline_expr_ok(v, checked, budget)),
        ExprKind::StrLit(parts) => parts.iter().all(|p| match p {
            StrPart::Text(_) => true,
            StrPart::Expr(inner) => inline_expr_ok(inner, checked, budget),
        }),
        ExprKind::Ternary { value, cond, else_ } => {
            inline_expr_ok(value, checked, budget)
                && inline_expr_ok(cond, checked, budget)
                && inline_expr_ok(else_, checked, budget)
        }
        ExprKind::Range { lo, hi, .. } => {
            inline_expr_ok(lo, checked, budget) && inline_expr_ok(hi, checked, budget)
        }
        _ => true,
    }
}

fn rename_idents(e: &mut Expr, map: &std::collections::HashMap<String, String>) {
    match &mut e.kind {
        ExprKind::Ident(name) => {
            if let Some(fresh) = map.get(name) {
                *name = fresh.clone();
            }
        }
        ExprKind::Binary(a, _, b) | ExprKind::Index(a, b) => {
            rename_idents(a, map);
            rename_idents(b, map);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::Try(a)
        | ExprKind::Ref(a, _)
        | ExprKind::Deref(a)
        | ExprKind::Cast(a, _) => rename_idents(a, map),
        ExprKind::Call { callee, args } => {
            rename_idents(callee, map);
            for a in args {
                rename_idents(&mut a.value, map);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            rename_idents(recv, map);
            for a in args {
                rename_idents(&mut a.value, map);
            }
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for i in items {
                rename_idents(i, map);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                rename_idents(k, map);
                rename_idents(v, map);
            }
        }
        ExprKind::StrLit(parts) => {
            for p in parts {
                if let StrPart::Expr(inner) = p {
                    rename_idents(inner, map);
                }
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            rename_idents(value, map);
            rename_idents(cond, map);
            rename_idents(else_, map);
        }
        ExprKind::Range { lo, hi, .. } => {
            rename_idents(lo, map);
            rename_idents(hi, map);
        }
        _ => {}
    }
}

impl<'a> FnGen<'a> {
    /// Try to inline `sym`. Returns None (having evaluated nothing)
    /// when the callee is not eligible; the caller then emits a
    /// normal call. `pre_evaluated_first` supplies an already
    /// evaluated receiver for method calls.
    pub fn try_inline(
        &mut self,
        b: &mut FunctionBuilder,
        sym: &str,
        arg_exprs: &[Option<Expr>],
        pre_evaluated_first: Option<Val>,
    ) -> Option<BResult<Val>> {
        if !self.cg.release || self.inline_depth >= INLINE_MAX_DEPTH {
            return None;
        }
        if self.cg.cyclic.contains(sym) {
            return None;
        }
        let f = self
            .cg
            .checked
            .functions
            .iter()
            .find(|f| f.mangled() == sym)?
            .clone();
        // An async fn call must start a task, never run the body
        // inline in the caller.
        if f.is_async
            || !f.generics.is_empty()
            || f.params.len() != arg_exprs.len()
            || f.params.len() > INLINE_MAX_PARAMS
        {
            return None;
        }
        let body = f.body.as_ref()?;
        if body.len() != 1 {
            return None;
        }
        let result_expr: Option<Expr> = match &body[0].kind {
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => Some(e.clone()),
            StmtKind::Return(None) => None,
            _ => return None,
        };
        if let Some(e) = &result_expr {
            let mut budget = INLINE_MAX_NODES;
            if !inline_expr_ok(e, &self.cg.checked, &mut budget) {
                return None;
            }
        }
        // Eligible: evaluate arguments once into fresh locals.
        Some((|| {
            self.inline_counter += 1;
            let tag = self.inline_counter;
            let saved_facts = self.facts.len();
            let saved_bounds = self.vec_bounds.len();
            self.push_scope();
            let mut rename = std::collections::HashMap::new();
            for (i, (param, arg)) in f.params.iter().zip(arg_exprs.iter()).enumerate() {
                let pname = param.name.trim_start_matches("mut ").to_string();
                let fresh = format!("__inline{}_{}", tag, pname);
                let iv = arg.as_ref().and_then(|e| self.interval(e));
                let val = if i == 0 {
                    if let Some(v) = pre_evaluated_first {
                        v
                    } else {
                        match arg {
                            Some(e) => self.expr(b, e)?,
                            None => self.const_i64(b, 0),
                        }
                    }
                } else {
                    match arg {
                        Some(e) => self.expr(b, e)?,
                        None => self.const_i64(b, 0),
                    }
                };
                self.declare_local(b, &fresh, val, false);
                if let Some(iv) = iv {
                    self.push_fact(&fresh, iv.lo, iv.hi);
                }
                rename.insert(pname, fresh);
            }
            let result = match result_expr {
                Some(mut e) => {
                    rename_idents(&mut e, &rename);
                    self.inline_depth += 1;
                    let r = self.expr(b, &e);
                    self.inline_depth -= 1;
                    r?
                }
                None => self.const_i64(b, 0),
            };
            self.pop_scope();
            self.facts.truncate(saved_facts);
            self.vec_bounds.truncate(saved_bounds);
            Ok(result)
        })())
    }
}
