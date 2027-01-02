use crate::ast::*;
use crate::checker::Resolved;
use crate::codegen::{ClosureJob, FnGen, Val};
use crate::diag::{BResult, Diagnostic};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, InstBuilder, MemFlags};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::Module;

impl<'a> FnGen<'a> {
    pub fn expr(&mut self, b: &mut FunctionBuilder, e: &Expr) -> BResult<Val> {
        match &e.kind {
            ExprKind::IntLit(v) => Ok(self.const_i64(b, *v)),
            ExprKind::FloatLit(v) => Ok(self.const_i64(b, v.to_bits() as i64)),
            ExprKind::BoolLit(v) => Ok(self.const_i64(b, *v as i64)),
            ExprKind::CharLit(c) => Ok(self.const_i64(b, *c as i64)),
            ExprKind::StrLit(parts) => {
                let mut acc: Option<Val> = None;
                for p in parts {
                    let piece = match p {
                        StrPart::Text(t) => {
                            if t.is_empty() {
                                continue;
                            }
                            self.string_ptr(b, t)?
                        }
                        StrPart::Expr(inner) => {
                            let v = self.expr(b, inner)?;
                            let ty = self.ty_of(inner);
                            self.to_string_gen(b, v, &ty)?
                        }
                    };
                    acc = Some(match acc {
                        None => piece,
                        Some(a) => self.call_rt(b, "bone_rt_str_concat", &[a, piece])?,
                    });
                }
                match acc {
                    Some(v) => Ok(v),
                    None => self.string_ptr(b, ""),
                }
            }
            ExprKind::Ident(name) => {
                if let Some(v) = self.get_var(b, name) {
                    return Ok(v);
                }
                if let Some(cv) = self.cg.checked.ann.consts.get(name).cloned() {
                    let e2 = crate::codegen::const_val_to_expr(&cv, &e.span);
                    return self.expr(b, &e2);
                }
                if name == "None" {
                    return self.make_tagged(b, 0, None);
                }
                // function as value -> closure wrapper
                if let Some(Resolved::Function(sym)) = self.cg.checked.ann.calls.get(&e.id).cloned() {
                    return self.fn_value_gen(b, &sym);
                }
                Err(Diagnostic::new(e.span.clone(), "E5301", format!("unknown variable '{}' in codegen", name)))
            }
            ExprKind::Path(_) => Err(Diagnostic::new(e.span.clone(), "E5301", "unexpected path in codegen")),
            ExprKind::Binary(a, op, rhs) => {
                if op == "&&" || op == "||" {
                    let lv = self.expr(b, a)?;
                    let result = b.declare_var(types::I64);
                    b.def_var(result, lv);
                    let rhs_b = b.create_block();
                    let end = b.create_block();
                    if op == "&&" {
                        self.brif(b, lv, rhs_b, end);
                    } else {
                        self.brif(b, lv, end, rhs_b);
                    }
                    b.switch_to_block(rhs_b);
                    b.seal_block(rhs_b);
                    self.terminated = false;
                    let rv = self.expr(b, rhs)?;
                    b.def_var(result, rv);
                    if !self.terminated {
                        b.ins().jump(end, &[]);
                    }
                    b.switch_to_block(end);
                    b.seal_block(end);
                    self.terminated = false;
                    return Ok(b.use_var(result));
                }
                let lt = self.ty_of(a);
                let lv = self.expr(b, a)?;
                let rv = self.expr(b, rhs)?;
                self.binary_op_ast(b, op, lv, rv, &lt, &e.span, Some((a, rhs)))
            }
            ExprKind::Unary(op, inner) => {
                let ty = self.ty_of(inner);
                let v = self.expr(b, inner)?;
                match op.as_str() {
                    "!" => {
                        let one = self.const_i64(b, 1);
                        Ok(b.ins().bxor(v, one))
                    }
                    "~" => Ok(b.ins().bnot(v)),
                    "-" => {
                        if ty.is_float() {
                            let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
                            let neg = b.ins().fneg(f);
                            Ok(b.ins().bitcast(types::I64, MemFlags::new(), neg))
                        } else if self.interval(inner).map(|iv| iv.lo > i64::MIN as i128).unwrap_or(false) {
                            let zero = self.const_i64(b, 0);
                            Ok(b.ins().isub(zero, v))
                        } else {
                            let zero = self.const_i64(b, 0);
                            let (r, ov) = b.ins().ssub_overflow(zero, v);
                            self.panic_if(b, ov, "integer overflow in negation", &e.span)?;
                            Ok(r)
                        }
                    }
                    _ => Err(Diagnostic::new(e.span.clone(), "E5302", format!("unknown unary {}", op))),
                }
            }
            ExprKind::Deref(inner) => {
                let ptr = self.expr(b, inner)?;
                let ty = self.ty_of(inner);
                let elem = match ty {
                    Type::Ptr(e2, _) | Type::Ref(e2, _) => *e2,
                    _ => Type::Int,
                };
                Ok(self.load_typed(b, ptr, &elem))
            }
            ExprKind::Ref(inner, _) => self.address_of(b, inner),
            ExprKind::Cast(inner, target) => {
                let from = self.ty_of(inner);
                let v = self.expr(b, inner)?;
                self.cast_gen(b, v, &from, target, &e.span)
            }
            ExprKind::Try(inner) => {
                let v = self.expr(b, inner)?;
                let tag = self.load_slot(b, v, 0);
                let zero = self.const_i64(b, 0);
                let is_err = self.icmp(b, IntCC::Equal, tag, zero);
                let err_b = b.create_block();
                let ok_b = b.create_block();
                self.brif(b, is_err, err_b, ok_b);
                b.switch_to_block(err_b);
                b.seal_block(err_b);
                self.depth_exit(b);
                b.ins().return_(&[v]);
                b.switch_to_block(ok_b);
                b.seal_block(ok_b);
                self.terminated = false;
                Ok(self.load_slot(b, v, 1))
            }
            ExprKind::VecLit(items) => {
                let cap = self.const_i64(b, items.len() as i64);
                let vec = self.call_rt(b, "bone_rt_vec_new", &[cap])?;
                for item in items {
                    let v = self.expr(b, item)?;
                    self.vec_push_inline(b, vec, v)?;
                }
                Ok(vec)
            }
            ExprKind::MapLit(pairs) => {
                let ty = self.ty_of(e);
                let key_kind = match &ty {
                    Type::MapT(k, _) if **k == Type::StringT => 1,
                    _ => 0,
                };
                let kind = self.const_i64(b, key_kind);
                let map = self.call_rt(b, "bone_rt_map_new", &[kind])?;
                for (k, v) in pairs {
                    let kv = self.expr(b, k)?;
                    let vv = self.expr(b, v)?;
                    self.call_rt(b, "bone_rt_map_set", &[map, kv, vv])?;
                }
                Ok(map)
            }
            ExprKind::TupleLit(items) => {
                if items.is_empty() {
                    return Ok(self.const_i64(b, 0));
                }
                let obj = self.alloc_slots(b, items.len())?;
                for (i, item) in items.iter().enumerate() {
                    let v = self.expr(b, item)?;
                    self.store_slot(b, obj, i as i64, v);
                }
                Ok(obj)
            }
            ExprKind::Field(recv, _field) => {
                if let Some(res) = self.cg.checked.ann.calls.get(&e.id).cloned() {
                    match res {
                        Resolved::Builtin(canon) => {
                            return Ok(match canon.as_str() {
                                "math.PI" => self.const_i64(b, std::f64::consts::PI.to_bits() as i64),
                                "math.E" => self.const_i64(b, std::f64::consts::E.to_bits() as i64),
                                "math.TAU" => self.const_i64(b, std::f64::consts::TAU.to_bits() as i64),
                                _ => self.const_i64(b, 0),
                            });
                        }
                        Resolved::VariantCtor(_, tag) => {
                            return self.make_tagged(b, tag as i64, None);
                        }
                        // qualified function as value: greeter.greet
                        Resolved::Function(sym) => {
                            return self.fn_value_gen(b, &sym);
                        }
                        _ => {}
                    }
                }
                let ptr = self.expr(b, recv)?;
                let idx = self.cg.checked.ann.fields.get(&e.id).cloned().unwrap_or(0);
                Ok(self.load_slot(b, ptr, idx as i64))
            }
            ExprKind::Index(recv, idx) => {
                let rt = self.ty_of(recv);
                let coll = self.expr(b, recv)?;
                match &rt {
                    Type::VecT(_) | Type::Slice(_) | Type::Array(_, _) => {
                        if let ExprKind::Range { lo, hi, inclusive } = &idx.kind {
                            let lo_v = self.expr(b, lo)?;
                            let mut hi_v = self.expr(b, hi)?;
                            if *inclusive {
                                let one = self.const_i64(b, 1);
                                hi_v = b.ins().iadd(hi_v, one);
                            }
                            let (file, line, col) = self.loc_vals(b, &e.span)?;
                            return self.call_rt(b, "bone_rt_vec_slice_loc", &[coll, lo_v, hi_v, file, line, col]);
                        }
                        let proven = self.index_proven(recv, idx);
                        let i = self.expr(b, idx)?;
                        self.vec_get_inline_loc(b, coll, i, proven, Some(&e.span))
                    }
                    Type::StringT => {
                        if let ExprKind::Range { lo, hi, inclusive } = &idx.kind {
                            let lo_v = self.expr(b, lo)?;
                            let mut hi_v = self.expr(b, hi)?;
                            if *inclusive {
                                let one = self.const_i64(b, 1);
                                hi_v = b.ins().iadd(hi_v, one);
                            }
                            let (file, line, col) = self.loc_vals(b, &e.span)?;
                            return self.call_rt(b, "bone_rt_str_slice_loc", &[coll, lo_v, hi_v, file, line, col]);
                        }
                        let i = self.expr(b, idx)?;
                        let (file, line, col) = self.loc_vals(b, &e.span)?;
                        self.call_rt(b, "bone_rt_str_char_at_loc", &[coll, i, file, line, col])
                    }
                    Type::MapT(_, _) => {
                        let k = self.expr(b, idx)?;
                        let (val, found) = self.call_rt_found(b, "bone_rt_map_get", &[coll, k])?;
                        self.make_option(b, val, found)
                    }
                    Type::Ptr(elem, _) => {
                        let i = self.expr(b, idx)?;
                        let addr = self.ptr_offset(b, coll, i, elem);
                        Ok(self.load_typed(b, addr, elem))
                    }
                    other => Err(Diagnostic::new(e.span.clone(), "E5303",
                        format!("cannot index {} in codegen", other.display()))),
                }
            }
            ExprKind::Range { lo, hi, inclusive } => {
                // range as a value: build Vec<Int>
                let lo_v = self.expr(b, lo)?;
                let hi_v = self.expr(b, hi)?;
                let cap = self.const_i64(b, 0);
                let vec = self.call_rt(b, "bone_rt_vec_new", &[cap])?;
                let idx_var = b.declare_var(types::I64);
                b.def_var(idx_var, lo_v);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let cond = if *inclusive {
                    self.icmp(b, IntCC::SignedLessThanOrEqual, cur, hi_v)
                } else {
                    self.icmp(b, IntCC::SignedLessThan, cur, hi_v)
                };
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
            ExprKind::Ternary { value, cond, else_ } => {
                let cv = self.expr(b, cond)?;
                let result = b.declare_var(types::I64);
                let then_b = b.create_block();
                let else_b = b.create_block();
                let end = b.create_block();
                self.brif(b, cv, then_b, else_b);
                b.switch_to_block(then_b);
                b.seal_block(then_b);
                self.terminated = false;
                let v = self.expr(b, value)?;
                b.def_var(result, v);
                if !self.terminated {
                    b.ins().jump(end, &[]);
                }
                b.switch_to_block(else_b);
                b.seal_block(else_b);
                self.terminated = false;
                let v = self.expr(b, else_)?;
                b.def_var(result, v);
                if !self.terminated {
                    b.ins().jump(end, &[]);
                }
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            ExprKind::Closure { params, body } => {
                let captures = self.cg.checked.ann.closures.get(&e.id).cloned().unwrap_or_default();
                let symbol = format!("bone_closure_{}", self.cg.closure_counter);
                self.cg.closure_counter += 1;
                self.cg.declare(&symbol, params.len() + 1, cranelift_module::Linkage::Local)?;
                self.cg.closures.push(ClosureJob {
                    symbol: symbol.clone(),
                    params: params.clone(),
                    body: (**body).clone(),
                    captures: captures.clone(),
                    span: e.span.clone(),
                });
                let env = self.alloc_slots(b, captures.len() + 1)?;
                let cid = self.cg.declare(&symbol, params.len() + 1, cranelift_module::Linkage::Local)?;
                let fref = self.cg.module.declare_func_in_func(cid, b.func);
                let addr = b.ins().func_addr(types::I64, fref);
                self.store_slot(b, env, 0, addr);
                for (i, cap) in captures.iter().enumerate() {
                    let v = self.get_var(b, cap).unwrap_or_else(|| self.const_i64(b, 0));
                    self.store_slot(b, env, (i + 1) as i64, v);
                }
                Ok(env)
            }
            ExprKind::MatchExpr { scrut, arms } => {
                let v = self.expr(b, scrut)?;
                let ty = self.ty_of(scrut);
                let result = b.declare_var(types::I64);
                let zero = self.const_i64(b, 0);
                b.def_var(result, zero);
                let end = b.create_block();
                for arm in arms {
                    let test = self.pattern_test(b, &arm.pattern, v, &ty)?;
                    let arm_b = b.create_block();
                    let next_b = b.create_block();
                    self.brif(b, test, arm_b, next_b);
                    b.switch_to_block(arm_b);
                    b.seal_block(arm_b);
                    self.terminated = false;
                    self.push_scope();
                    self.bind_pattern(b, &arm.pattern, v, &ty);
                    if let Some(g) = &arm.guard {
                        let gv = self.expr(b, g)?;
                        let body_b = b.create_block();
                        self.brif(b, gv, body_b, next_b);
                        b.switch_to_block(body_b);
                        b.seal_block(body_b);
                        self.terminated = false;
                    }
                    let n = arm.body.len();
                    for (i, st) in arm.body.iter().enumerate() {
                        if self.terminated {
                            break;
                        }
                        if i == n - 1 {
                            if let StmtKind::Expr(inner) = &st.kind {
                                let val = self.expr(b, inner)?;
                                b.def_var(result, val);
                                continue;
                            }
                        }
                        self.stmt(b, st)?;
                    }
                    self.pop_scope();
                    if !self.terminated {
                        b.ins().jump(end, &[]);
                    }
                    b.switch_to_block(next_b);
                    b.seal_block(next_b);
                    self.terminated = false;
                }
                self.panic(b, "match fell through (no arm matched)", &e.span)?;
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            ExprKind::StructUpdate { .. } => Err(Diagnostic::new(e.span.clone(), "E5304", "struct update in codegen")),
            ExprKind::Comptime(_) => {
                let key = format!("__comptime_expr_{}", e.id);
                match self.cg.checked.ann.consts.get(&key).cloned() {
                    Some(cv) => {
                        let ce = crate::codegen::const_val_to_expr(&cv, &e.span);
                        self.expr(b, &ce)
                    }
                    None => Err(Diagnostic::new(e.span.clone(), "E5103", "comptime value missing in codegen")),
                }
            }
            ExprKind::Asm(_) => {
                b.ins().nop();
                Ok(self.const_i64(b, 0))
            }
            // The AST type is source form (a.Point); the checker recorded
            // the canonical type for layout lookup.
            ExprKind::SizeOf(ty) => {
                let ty = self.cg.checked.ann.sizeof_types.get(&e.id).unwrap_or(ty);
                Ok(self.const_i64(b, self.cg.layout_size(ty)))
            }
            ExprKind::AlignOf(ty) => {
                let ty = self.cg.checked.ann.sizeof_types.get(&e.id).unwrap_or(ty);
                Ok(self.const_i64(b, self.cg.layout_align(ty)))
            }
            ExprKind::Await(inner) => {
                let fut = self.expr(b, inner)?;
                self.async_helper_call(b, "bone_async_await", &[fut])
            }
            ExprKind::Call { callee, args } => self.call_gen(b, e, callee, args),
            ExprKind::Method { recv, name, args } => self.method_gen(b, e, recv, name, args),
        }
    }

    /// Function as a closure value: wrapper symbol + env slot.
    pub fn fn_value_gen(&mut self, b: &mut FunctionBuilder, sym: &str) -> BResult<Val> {
        let arity = self
            .cg
            .checked
            .functions
            .iter()
            .find(|f| f.mangled() == sym)
            .map(|f| f.params.len())
            .unwrap_or(0);
        let wrapper = format!("bone_wrapper_{}", sym);
        if !self.cg.wrappers.iter().any(|(w, _, _)| w == &wrapper) {
            self.cg.wrappers.push((wrapper.clone(), sym.to_string(), arity));
        }
        let wid = self.cg.declare(&wrapper, arity + 1, cranelift_module::Linkage::Local)?;
        let env = self.alloc_slots(b, 1)?;
        let fref = self.cg.module.declare_func_in_func(wid, b.func);
        let addr = b.ins().func_addr(types::I64, fref);
        self.store_slot(b, env, 0, addr);
        Ok(env)
    }

    pub fn make_tagged(&mut self, b: &mut FunctionBuilder, tag: i64, payload: Option<Val>) -> BResult<Val> {
        let obj = self.alloc_slots(b, 2)?;
        let t = self.const_i64(b, tag);
        self.store_slot(b, obj, 0, t);
        if let Some(p) = payload {
            self.store_slot(b, obj, 1, p);
        }
        Ok(obj)
    }
    pub fn make_option(&mut self, b: &mut FunctionBuilder, val: Val, found: Val) -> BResult<Val> {
        let obj = self.alloc_slots(b, 2)?;
        self.store_slot(b, obj, 0, found);
        self.store_slot(b, obj, 1, val);
        Ok(obj)
    }
    pub fn call_rt_found(&mut self, b: &mut FunctionBuilder, name: &str, args: &[Val]) -> BResult<(Val, Val)> {
        let slot = b.func.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
            8,
            3,
        ));
        let addr = b.ins().stack_addr(types::I64, slot, 0);
        let mut full: Vec<Val> = args.to_vec();
        full.push(addr);
        let val = self.call_rt(b, name, &full)?;
        let found = b.ins().load(types::I64, MemFlags::trusted(), addr, 0);
        Ok((val, found))
    }

    pub fn address_of(&mut self, b: &mut FunctionBuilder, e: &Expr) -> BResult<Val> {
        match &e.kind {
            ExprKind::Ident(name) => {
                match self.vars.get(name).cloned() {
                    Some(crate::codegen::VarSlot::Stack(slot)) => {
                        Ok(b.ins().stack_addr(types::I64, slot, 0))
                    }
                    _ => {
                        // spill to a fresh slot (address of a copy; ptr_of on locals is
                        // pre-scanned so this is only for &expr temporaries)
                        let v = self.expr(b, e)?;
                        let slot = b.func.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ));
                        let addr = b.ins().stack_addr(types::I64, slot, 0);
                        b.ins().store(MemFlags::trusted(), v, addr, 0);
                        Ok(addr)
                    }
                }
            }
            ExprKind::Field(recv, _) => {
                let ptr = self.expr(b, recv)?;
                let idx = self.cg.checked.ann.fields.get(&e.id).cloned().unwrap_or(0);
                let off = self.const_i64(b, (idx * 8) as i64);
                Ok(b.ins().iadd(ptr, off))
            }
            ExprKind::Index(recv, idx) => {
                let coll = self.expr(b, recv)?;
                let i = self.expr(b, idx)?;
                // vec items pointer is at slot 2 of vec header; compute via runtime get addr not available:
                // load items ptr (offset 16), add i*8
                let items = b.ins().load(types::I64, MemFlags::trusted(), coll, 16);
                let eight = self.const_i64(b, 8);
                let off = b.ins().imul(i, eight);
                Ok(b.ins().iadd(items, off))
            }
            ExprKind::Deref(inner) => self.expr(b, inner),
            _ => {
                let v = self.expr(b, e)?;
                let slot = b.func.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                    cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let addr = b.ins().stack_addr(types::I64, slot, 0);
                b.ins().store(MemFlags::trusted(), v, addr, 0);
                Ok(addr)
            }
        }
    }

    pub fn cast_gen(
        &mut self,
        b: &mut FunctionBuilder,
        v: Val,
        from: &Type,
        target: &Type,
        span: &crate::diag::Span,
    ) -> BResult<Val> {
        if from == target {
            return Ok(v);
        }
        if target.is_float() && from.is_int_like() {
            let f = b.ins().fcvt_from_sint(types::F64, v);
            return Ok(b.ins().bitcast(types::I64, MemFlags::new(), f));
        }
        if target.is_int_like() && from.is_float() {
            let f = b.ins().bitcast(types::F64, MemFlags::new(), v);
            return Ok(b.ins().fcvt_to_sint_sat(types::I64, f));
        }
        if let Type::Exact(name) = target {
            // range check
            let (lo, hi): (i64, i64) = match name.as_str() {
                "I8" => (-128, 127),
                "I16" => (-32768, 32767),
                "I32" => (i32::MIN as i64, i32::MAX as i64),
                "U8" => (0, 255),
                "U16" => (0, 65535),
                "U32" => (0, u32::MAX as i64),
                "U64" => (0, i64::MAX),
                _ => (i64::MIN, i64::MAX),
            };
            if !target.is_float() {
                let lo_v = self.const_i64(b, lo);
                let hi_v = self.const_i64(b, hi);
                let below = self.icmp(b, IntCC::SignedLessThan, v, lo_v);
                let above = self.icmp(b, IntCC::SignedGreaterThan, v, hi_v);
                let bad = b.ins().bor(below, above);
                self.panic_if(b, bad, &format!("cast to {} out of range", name), span)?;
            }
            return Ok(v);
        }
        if target == &Type::Byte {
            let zero = self.const_i64(b, 0);
            let max = self.const_i64(b, 255);
            let below = self.icmp(b, IntCC::SignedLessThan, v, zero);
            let above = self.icmp(b, IntCC::SignedGreaterThan, v, max);
            let bad = b.ins().bor(below, above);
            self.panic_if(b, bad, "cast to Byte out of range", span)?;
            return Ok(v);
        }
        Ok(v)
    }

    pub fn binary_op_typed(
        &mut self,
        b: &mut FunctionBuilder,
        op: &str,
        lv: Val,
        rv: Val,
        lt: &Type,
        span: &crate::diag::Span,
    ) -> BResult<Val> {
        self.binary_op_ast(b, op, lv, rv, lt, span, None)
    }

    /// Binary operation with optional operand ASTs. When interval
    /// analysis proves an overflow/division/shift check cannot
    /// fire, the check is elided; otherwise the checked form (with
    /// its panic message, file:line, exit 101) is emitted exactly
    /// as before. A trap_if would be shorter but loses all three.
    #[allow(clippy::too_many_arguments)]
    pub fn binary_op_ast(
        &mut self,
        b: &mut FunctionBuilder,
        op: &str,
        lv: Val,
        rv: Val,
        lt: &Type,
        span: &crate::diag::Span,
        ast: Option<(&Expr, &Expr)>,
    ) -> BResult<Val> {
        let intervals = ast.and_then(|(a, c)| match (self.interval(a), self.interval(c)) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        });
        match op {
            "==" | "!=" => {
                let eq = self.equals_gen(b, lv, rv, lt)?;
                if op == "==" {
                    Ok(eq)
                } else {
                    let one = self.const_i64(b, 1);
                    Ok(b.ins().bxor(eq, one))
                }
            }
            "<" | "<=" | ">" | ">=" => {
                if *lt == Type::StringT {
                    let cmp = self.call_rt(b, "bone_rt_str_cmp", &[lv, rv])?;
                    let zero = self.const_i64(b, 0);
                    let cc = match op {
                        "<" => IntCC::SignedLessThan,
                        "<=" => IntCC::SignedLessThanOrEqual,
                        ">" => IntCC::SignedGreaterThan,
                        _ => IntCC::SignedGreaterThanOrEqual,
                    };
                    return Ok(self.icmp(b, cc, cmp, zero));
                }
                if lt.is_float() {
                    let lf = b.ins().bitcast(types::F64, MemFlags::new(), lv);
                    let rf = b.ins().bitcast(types::F64, MemFlags::new(), rv);
                    let cc = match op {
                        "<" => FloatCC::LessThan,
                        "<=" => FloatCC::LessThanOrEqual,
                        ">" => FloatCC::GreaterThan,
                        _ => FloatCC::GreaterThanOrEqual,
                    };
                    return Ok(self.fcmp(b, cc, lf, rf));
                }
                let cc = match op {
                    "<" => IntCC::SignedLessThan,
                    "<=" => IntCC::SignedLessThanOrEqual,
                    ">" => IntCC::SignedGreaterThan,
                    _ => IntCC::SignedGreaterThanOrEqual,
                };
                Ok(self.icmp(b, cc, lv, rv))
            }
            "+" if *lt == Type::StringT => self.call_rt(b, "bone_rt_str_concat", &[lv, rv]),
            "+" | "-" if matches!(lt, Type::Ptr(_, _)) => {
                let elem = match lt {
                    Type::Ptr(e, _) => (**e).clone(),
                    _ => Type::Int,
                };
                // ptr - ptr handled by checker type Int but lt is ptr; detect via rv? both ptr: subtract then divide
                // We cannot know rv type here from lt alone; caller passes lt of lhs. For ptr-ptr the
                // checker result is Int; codegen divides by elem size when op=='-' and result type Int
                // is ambiguous with ptr-int. Use a heuristic: if elem size > 1 and op=='-', still ptr-int.
                // ptr-ptr is rare; document: use ptr_diff via cast to Int. Here do ptr +/- int scaled.
                let size = self.cg.layout_size(&elem).max(1);
                let scaled = if size == 1 {
                    rv
                } else {
                    let sz = self.const_i64(b, size);
                    b.ins().imul(rv, sz)
                };
                if op == "+" {
                    Ok(b.ins().iadd(lv, scaled))
                } else {
                    Ok(b.ins().isub(lv, scaled))
                }
            }
            "+" | "-" | "*" | "/" | "%" => {
                if lt.is_float() {
                    let lf = b.ins().bitcast(types::F64, MemFlags::new(), lv);
                    let rf = b.ins().bitcast(types::F64, MemFlags::new(), rv);
                    let r = match op {
                        "+" => b.ins().fadd(lf, rf),
                        "-" => b.ins().fsub(lf, rf),
                        "*" => b.ins().fmul(lf, rf),
                        "/" => b.ins().fdiv(lf, rf),
                        _ => {
                            // fmod via runtime math: a - trunc(a/b)*b
                            let q = b.ins().fdiv(lf, rf);
                            let t = b.ins().trunc(q);
                            let prod = b.ins().fmul(t, rf);
                            b.ins().fsub(lf, prod)
                        }
                    };
                    return Ok(b.ins().bitcast(types::I64, MemFlags::new(), r));
                }
                // Result interval, when both operands are proven.
                let result_iv = intervals.and_then(|(x, y)| match op {
                    "+" => crate::codegen::Interval::new(x.lo + y.lo, x.hi + y.hi),
                    "-" => crate::codegen::Interval::new(x.lo - y.hi, x.hi - y.lo),
                    "*" => {
                        const LIM: i128 = 1 << 62;
                        if x.lo < -LIM || x.hi > LIM || y.lo < -LIM || y.hi > LIM {
                            None
                        } else {
                            let ps = [x.lo * y.lo, x.lo * y.hi, x.hi * y.lo, x.hi * y.hi];
                            crate::codegen::Interval::new(
                                *ps.iter().min().unwrap(),
                                *ps.iter().max().unwrap(),
                            )
                        }
                    }
                    _ => None,
                });
                let proven_safe = result_iv.map(|iv| iv.fits_i64()).unwrap_or(false);
                match op {
                    "+" if proven_safe => Ok(b.ins().iadd(lv, rv)),
                    "-" if proven_safe => Ok(b.ins().isub(lv, rv)),
                    "*" if proven_safe => Ok(b.ins().imul(lv, rv)),
                    "+" => {
                        let (r, ov) = b.ins().sadd_overflow(lv, rv);
                        self.panic_if(b, ov, "integer overflow in +", span)?;
                        Ok(r)
                    }
                    "-" => {
                        let (r, ov) = b.ins().ssub_overflow(lv, rv);
                        self.panic_if(b, ov, "integer overflow in -", span)?;
                        Ok(r)
                    }
                    "*" => {
                        let (r, ov) = b.ins().smul_overflow(lv, rv);
                        self.panic_if(b, ov, "integer overflow in *", span)?;
                        Ok(r)
                    }
                    "/" | "%" => {
                        let divisor_nonzero =
                            intervals.map(|(_, y)| y.lo > 0 || y.hi < 0).unwrap_or(false);
                        if !divisor_nonzero {
                            let zero = self.const_i64(b, 0);
                            let is_zero = self.icmp(b, IntCC::Equal, rv, zero);
                            self.panic_if(b, is_zero, "division by zero", span)?;
                        }
                        // INT_MIN / -1 overflow, unless proven away.
                        let no_min_div = intervals
                            .map(|(x, y)| x.lo > i64::MIN as i128 || y.lo > -1 || y.hi < -1)
                            .unwrap_or(false);
                        if !no_min_div {
                            let min = self.const_i64(b, i64::MIN);
                            let neg_one = self.const_i64(b, -1);
                            let a_min = self.icmp(b, IntCC::Equal, lv, min);
                            let b_neg = self.icmp(b, IntCC::Equal, rv, neg_one);
                            let bad = b.ins().band(a_min, b_neg);
                            self.panic_if(b, bad, "integer overflow in division", span)?;
                        }
                        if op == "/" {
                            Ok(b.ins().sdiv(lv, rv))
                        } else {
                            Ok(b.ins().srem(lv, rv))
                        }
                    }
                    _ => unreachable!(),
                }
            }
            "<<" | ">>" => {
                let shift_proven = intervals
                    .map(|(_, y)| y.lo >= 0 && y.hi <= 63)
                    .unwrap_or(false);
                if !shift_proven {
                    let zero = self.const_i64(b, 0);
                    let max = self.const_i64(b, 63);
                    let below = self.icmp(b, IntCC::SignedLessThan, rv, zero);
                    let above = self.icmp(b, IntCC::SignedGreaterThan, rv, max);
                    let bad = b.ins().bor(below, above);
                    self.panic_if(b, bad, "shift amount out of range 0..63", span)?;
                }
                if op == "<<" {
                    Ok(b.ins().ishl(lv, rv))
                } else {
                    Ok(b.ins().sshr(lv, rv))
                }
            }
            "&" => Ok(b.ins().band(lv, rv)),
            "|" => Ok(b.ins().bor(lv, rv)),
            "^" => Ok(b.ins().bxor(lv, rv)),
            _ => Err(Diagnostic::new(span.clone(), "E5305", format!("unknown operator {} in codegen", op))),
        }
    }

    pub fn equals_gen(&mut self, b: &mut FunctionBuilder, lv: Val, rv: Val, ty: &Type) -> BResult<Val> {
        match ty {
            Type::StringT => self.call_rt(b, "bone_rt_str_eq", &[lv, rv]),
            Type::Float => {
                let lf = b.ins().bitcast(types::F64, MemFlags::new(), lv);
                let rf = b.ins().bitcast(types::F64, MemFlags::new(), rv);
                Ok(self.fcmp(b, FloatCC::Equal, lf, rf))
            }
            Type::VecT(elem) | Type::Slice(elem) | Type::Array(elem, _) => {
                let elem = (**elem).clone();
                let result = b.declare_var(types::I64);
                let one = self.const_i64(b, 1);
                b.def_var(result, one);
                let llen = self.vec_len_inline(b, lv);
                let rlen = self.vec_len_inline(b, rv);
                let same_len = self.icmp(b, IntCC::Equal, llen, rlen);
                b.def_var(result, same_len);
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
                let cur_result = b.use_var(result);
                let in_range = self.icmp(b, IntCC::SignedLessThan, cur, llen);
                let cond = b.ins().band(cur_result, in_range);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let le = self.vec_get_inline(b, lv, cur, false)?;
                let re = self.vec_get_inline(b, rv, cur, false)?;
                let eq = self.equals_gen(b, le, re, &elem)?;
                b.def_var(result, eq);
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
            Type::Named(name, args) => {
                if let Some(info) = self.cg.checked.structs.get(name).cloned() {
                    let mut acc = self.const_i64(b, 1);
                    for (i, (_, fty, _)) in info.fields.iter().enumerate() {
                        let fty = crate::checker::subst_generics(fty, &info.generics, args);
                        let lf = self.load_slot(b, lv, i as i64);
                        let rf = self.load_slot(b, rv, i as i64);
                        let eq = self.equals_gen(b, lf, rf, &fty)?;
                        acc = b.ins().band(acc, eq);
                    }
                    return Ok(acc);
                }
                if let Some(info) = self.cg.checked.enums.get(name).cloned() {
                    let lt = self.load_slot(b, lv, 0);
                    let rt = self.load_slot(b, rv, 0);
                    let mut acc = self.icmp(b, IntCC::Equal, lt, rt);
                    let max_payload = info.variants.iter().map(|(_, p)| p.len()).max().unwrap_or(0);
                    // payload compare only valid when tags equal; slots always allocated (2 min, but
                    // variant ctor allocates 1+payload; ensure ctor allocates max slots — see call_gen)
                    for i in 0..max_payload {
                        let lf = self.load_slot(b, lv, (i + 1) as i64);
                        let rf = self.load_slot(b, rv, (i + 1) as i64);
                        // compare as raw slots; string payloads need str_eq — handle first payload type guess:
                        // use slot equality plus, if any variant payload is String, str_eq guarded by tag.
                        let eq = self.icmp(b, IntCC::Equal, lf, rf);
                        let _ = eq;
                        // To keep correctness for string payloads, compare via to_string of payload when
                        // the variant at this tag has a String payload is complex; instead compare raw
                        // for non-string and rely on interned? Strings are not interned.
                        // Fallback: if any payload type is String, do str_eq and OR with raw eq when
                        // tags differ (acc already false then). str_eq on non-string payload is unsafe.
                        // So: only raw compare here; string-payload enum equality is documented limit
                        // unless payloads are the same object. Improve: check payload types.
                        let has_string = info.variants.iter().any(|(_, p)| {
                            p.get(i).map(|(_, t)| *t == Type::StringT).unwrap_or(false)
                        });
                        let slot_eq = if has_string {
                            // Only call str_eq when both tags equal AND that variant's payload is String.
                            // Approximate with a runtime-safe check: if tags differ acc is 0 anyway,
                            // but str_eq would deref an int payload. Guard with branch.
                            let result = b.declare_var(types::I64);
                            b.def_var(result, acc);
                            let do_cmp = b.create_block();
                            let after = b.create_block();
                            self.brif(b, acc, do_cmp, after);
                            b.switch_to_block(do_cmp);
                            b.seal_block(do_cmp);
                            self.terminated = false;
                            let seq = self.call_rt(b, "bone_rt_str_eq", &[lf, rf])?;
                            b.def_var(result, seq);
                            b.ins().jump(after, &[]);
                            b.switch_to_block(after);
                            b.seal_block(after);
                            self.terminated = false;
                            b.use_var(result)
                        } else {
                            eq
                        };
                        acc = b.ins().band(acc, slot_eq);
                    }
                    return Ok(acc);
                }
                Ok(self.icmp(b, IntCC::Equal, lv, rv))
            }
            Type::OptionT(inner) | Type::ResultT(inner, _) => {
                let lt = self.load_slot(b, lv, 0);
                let rt = self.load_slot(b, rv, 0);
                let tag_eq = self.icmp(b, IntCC::Equal, lt, rt);
                let result = b.declare_var(types::I64);
                b.def_var(result, tag_eq);
                let cmp_b = b.create_block();
                let end = b.create_block();
                // compare payload only if tag==1 (Some/Ok); Err payload compare skipped (documented:
                // Err equality compares tag only when error type is String — improve below)
                let one = self.const_i64(b, 1);
                let is_one = self.icmp(b, IntCC::Equal, lt, one);
                let do_cmp = b.ins().band(tag_eq, is_one);
                self.brif(b, do_cmp, cmp_b, end);
                b.switch_to_block(cmp_b);
                b.seal_block(cmp_b);
                self.terminated = false;
                let lp = self.load_slot(b, lv, 1);
                let rp = self.load_slot(b, rv, 1);
                let eq = self.equals_gen(b, lp, rp, inner)?;
                b.def_var(result, eq);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            Type::Tuple(ts) => {
                let mut acc = self.const_i64(b, 1);
                for (i, t) in ts.iter().enumerate() {
                    let lf = self.load_slot(b, lv, i as i64);
                    let rf = self.load_slot(b, rv, i as i64);
                    let eq = self.equals_gen(b, lf, rf, t)?;
                    acc = b.ins().band(acc, eq);
                }
                Ok(acc)
            }
            Type::MapT(_, _) => {
                // map equality: same len and every key in left maps to equal value in right.
                // Implemented via keys vec loop with raw value compare (string values: str_eq if needed
                // is handled by equals on value type).
                let vty = match ty {
                    Type::MapT(_, v) => (**v).clone(),
                    _ => Type::Int,
                };
                let llen = self.call_rt(b, "bone_rt_map_len", &[lv])?;
                let rlen = self.call_rt(b, "bone_rt_map_len", &[rv])?;
                let result = b.declare_var(types::I64);
                let same = self.icmp(b, IntCC::Equal, llen, rlen);
                b.def_var(result, same);
                let keys = self.call_rt(b, "bone_rt_map_keys", &[lv])?;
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
                let cur_result = b.use_var(result);
                let in_range = self.icmp(b, IntCC::SignedLessThan, cur, llen);
                let cond = b.ins().band(cur_result, in_range);
                self.brif(b, cond, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let key = self.vec_get_inline(b, keys, cur, false)?;
                let (lval, _) = self.call_rt_found(b, "bone_rt_map_get", &[lv, key])?;
                let (rval, found) = self.call_rt_found(b, "bone_rt_map_get", &[rv, key])?;
                let eq = self.equals_gen(b, lval, rval, &vty)?;
                let both = b.ins().band(found, eq);
                b.def_var(result, both);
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
            _ => Ok(self.icmp(b, IntCC::Equal, lv, rv)),
        }
    }

    pub fn to_string_gen(&mut self, b: &mut FunctionBuilder, v: Val, ty: &Type) -> BResult<Val> {
        match ty {
            Type::StringT => Ok(v),
            Type::Int | Type::Byte | Type::Exact(_) if !ty.is_float() => {
                self.call_rt(b, "bone_rt_int_to_string", &[v])
            }
            Type::Float => self.call_rt(b, "bone_rt_float_to_string", &[v]),
            Type::Bool => self.call_rt(b, "bone_rt_bool_to_string", &[v]),
            Type::Char => self.call_rt(b, "bone_rt_char_to_string", &[v]),
            Type::Json => self.call_rt(b, "bone_rt_json_stringify", &[v]),
            Type::VecT(elem) | Type::Slice(elem) | Type::Array(elem, _) => {
                let elem = (**elem).clone();
                let mut acc = self.string_ptr(b, "[")?;
                let len = self.vec_len_inline(b, v);
                let idx_var = b.declare_var(types::I64);
                let zero = self.const_i64(b, 0);
                b.def_var(idx_var, zero);
                let acc_var = b.declare_var(types::I64);
                b.def_var(acc_var, acc);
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
                // separator
                let sep_b = b.create_block();
                let after_sep = b.create_block();
                let is_first = self.icmp(b, IntCC::Equal, cur, zero);
                self.brif(b, is_first, after_sep, sep_b);
                b.switch_to_block(sep_b);
                b.seal_block(sep_b);
                self.terminated = false;
                let cur_acc = b.use_var(acc_var);
                let sep = self.string_ptr(b, ", ")?;
                let joined = self.call_rt(b, "bone_rt_str_concat", &[cur_acc, sep])?;
                b.def_var(acc_var, joined);
                b.ins().jump(after_sep, &[]);
                b.switch_to_block(after_sep);
                b.seal_block(after_sep);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let elem_v = self.vec_get_inline(b, v, cur, false)?;
                let elem_s = self.to_string_gen(b, elem_v, &elem)?;
                let cur_acc = b.use_var(acc_var);
                let joined = self.call_rt(b, "bone_rt_str_concat", &[cur_acc, elem_s])?;
                b.def_var(acc_var, joined);
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                acc = b.use_var(acc_var);
                let close = self.string_ptr(b, "]")?;
                self.call_rt(b, "bone_rt_str_concat", &[acc, close])
            }
            Type::MapT(k, val) => {
                let (k, val) = ((**k).clone(), (**val).clone());
                let keys = self.call_rt(b, "bone_rt_map_keys", &[v])?;
                let len = self.vec_len_inline(b, keys);
                let acc_var = b.declare_var(types::I64);
                let open = self.string_ptr(b, "{")?;
                b.def_var(acc_var, open);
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
                let sep_b = b.create_block();
                let after_sep = b.create_block();
                let is_first = self.icmp(b, IntCC::Equal, cur, zero);
                self.brif(b, is_first, after_sep, sep_b);
                b.switch_to_block(sep_b);
                b.seal_block(sep_b);
                self.terminated = false;
                let cur_acc = b.use_var(acc_var);
                let sep = self.string_ptr(b, ", ")?;
                let joined = self.call_rt(b, "bone_rt_str_concat", &[cur_acc, sep])?;
                b.def_var(acc_var, joined);
                b.ins().jump(after_sep, &[]);
                b.switch_to_block(after_sep);
                b.seal_block(after_sep);
                self.terminated = false;
                let cur = b.use_var(idx_var);
                let key = self.vec_get_inline(b, keys, cur, false)?;
                let key_s = self.to_string_gen(b, key, &k)?;
                let (val_v, _) = self.call_rt_found(b, "bone_rt_map_get", &[v, key])?;
                let val_s = self.to_string_gen(b, val_v, &val)?;
                let colon = self.string_ptr(b, ": ")?;
                let cur_acc = b.use_var(acc_var);
                let a1 = self.call_rt(b, "bone_rt_str_concat", &[cur_acc, key_s])?;
                let a2 = self.call_rt(b, "bone_rt_str_concat", &[a1, colon])?;
                let a3 = self.call_rt(b, "bone_rt_str_concat", &[a2, val_s])?;
                b.def_var(acc_var, a3);
                let one = self.const_i64(b, 1);
                let next = b.ins().iadd(cur, one);
                b.def_var(idx_var, next);
                b.ins().jump(head, &[]);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                let acc = b.use_var(acc_var);
                let close = self.string_ptr(b, "}")?;
                self.call_rt(b, "bone_rt_str_concat", &[acc, close])
            }
            Type::Tuple(ts) => {
                let mut acc = self.string_ptr(b, "(")?;
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        let sep = self.string_ptr(b, ", ")?;
                        acc = self.call_rt(b, "bone_rt_str_concat", &[acc, sep])?;
                    }
                    let fv = self.load_slot(b, v, i as i64);
                    let fs = self.to_string_gen(b, fv, t)?;
                    acc = self.call_rt(b, "bone_rt_str_concat", &[acc, fs])?;
                }
                let close = self.string_ptr(b, ")")?;
                self.call_rt(b, "bone_rt_str_concat", &[acc, close])
            }
            Type::Named(name, args) => {
                if name == "Future" {
                    return self.string_ptr(b, "<Future>");
                }
                if let Some(info) = self.cg.checked.structs.get(name).cloned() {
                    let mut acc = self.string_ptr(b, &format!("{}(", display_type_name(name)))?;
                    for (i, (fname, fty, _)) in info.fields.iter().enumerate() {
                        if i > 0 {
                            let sep = self.string_ptr(b, ", ")?;
                            acc = self.call_rt(b, "bone_rt_str_concat", &[acc, sep])?;
                        }
                        let label = self.string_ptr(b, &format!("{}=", fname))?;
                        acc = self.call_rt(b, "bone_rt_str_concat", &[acc, label])?;
                        let fty = crate::checker::subst_generics(fty, &info.generics, args);
                        let fv = self.load_slot(b, v, i as i64);
                        let fs = self.to_string_gen(b, fv, &fty)?;
                        acc = self.call_rt(b, "bone_rt_str_concat", &[acc, fs])?;
                    }
                    let close = self.string_ptr(b, ")")?;
                    return self.call_rt(b, "bone_rt_str_concat", &[acc, close]);
                }
                if let Some(info) = self.cg.checked.enums.get(name).cloned() {
                    // switch on tag
                    let tag = self.load_slot(b, v, 0);
                    let result = b.declare_var(types::I64);
                    let empty = self.string_ptr(b, "")?;
                    b.def_var(result, empty);
                    let end = b.create_block();
                    for (ti, (vname, payload)) in info.variants.iter().enumerate() {
                        let lit = self.const_i64(b, ti as i64);
                        let is = self.icmp(b, IntCC::Equal, tag, lit);
                        let arm_b = b.create_block();
                        let next_b = b.create_block();
                        self.brif(b, is, arm_b, next_b);
                        b.switch_to_block(arm_b);
                        b.seal_block(arm_b);
                        self.terminated = false;
                        let mut acc = self.string_ptr(b, &format!("{}.{}", display_type_name(name), vname))?;
                        if !payload.is_empty() {
                            let open = self.string_ptr(b, "(")?;
                            acc = self.call_rt(b, "bone_rt_str_concat", &[acc, open])?;
                            for (i, (_, pty)) in payload.iter().enumerate() {
                                if i > 0 {
                                    let sep = self.string_ptr(b, ", ")?;
                                    acc = self.call_rt(b, "bone_rt_str_concat", &[acc, sep])?;
                                }
                                let pty = crate::checker::subst_generics(pty, &info.generics, args);
                                let pv = self.load_slot(b, v, (i + 1) as i64);
                                let ps = self.to_string_gen(b, pv, &pty)?;
                                acc = self.call_rt(b, "bone_rt_str_concat", &[acc, ps])?;
                            }
                            let close = self.string_ptr(b, ")")?;
                            acc = self.call_rt(b, "bone_rt_str_concat", &[acc, close])?;
                        }
                        b.def_var(result, acc);
                        b.ins().jump(end, &[]);
                        b.switch_to_block(next_b);
                        b.seal_block(next_b);
                        self.terminated = false;
                    }
                    b.ins().jump(end, &[]);
                    b.switch_to_block(end);
                    b.seal_block(end);
                    self.terminated = false;
                    return Ok(b.use_var(result));
                }
                self.call_rt(b, "bone_rt_int_to_string", &[v])
            }
            Type::OptionT(inner) => {
                let tag = self.load_slot(b, v, 0);
                let result = b.declare_var(types::I64);
                let none_s = self.string_ptr(b, "None")?;
                b.def_var(result, none_s);
                let some_b = b.create_block();
                let end = b.create_block();
                self.brif(b, tag, some_b, end);
                b.switch_to_block(some_b);
                b.seal_block(some_b);
                self.terminated = false;
                let payload = self.load_slot(b, v, 1);
                let ps = self.to_string_gen(b, payload, inner)?;
                let open = self.string_ptr(b, "Some(")?;
                let a1 = self.call_rt(b, "bone_rt_str_concat", &[open, ps])?;
                let close = self.string_ptr(b, ")")?;
                let a2 = self.call_rt(b, "bone_rt_str_concat", &[a1, close])?;
                b.def_var(result, a2);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            Type::ResultT(ok, err) => {
                let tag = self.load_slot(b, v, 0);
                let result = b.declare_var(types::I64);
                let ok_b = b.create_block();
                let err_b = b.create_block();
                let end = b.create_block();
                self.brif(b, tag, ok_b, err_b);
                b.switch_to_block(ok_b);
                b.seal_block(ok_b);
                self.terminated = false;
                let payload = self.load_slot(b, v, 1);
                let ps = self.to_string_gen(b, payload, ok)?;
                let open = self.string_ptr(b, "Ok(")?;
                let a1 = self.call_rt(b, "bone_rt_str_concat", &[open, ps])?;
                let close = self.string_ptr(b, ")")?;
                let a2 = self.call_rt(b, "bone_rt_str_concat", &[a1, close])?;
                b.def_var(result, a2);
                b.ins().jump(end, &[]);
                b.switch_to_block(err_b);
                b.seal_block(err_b);
                self.terminated = false;
                let payload = self.load_slot(b, v, 1);
                let ps = self.to_string_gen(b, payload, err)?;
                let open = self.string_ptr(b, "Err(")?;
                let a1 = self.call_rt(b, "bone_rt_str_concat", &[open, ps])?;
                let close = self.string_ptr(b, ")")?;
                let a2 = self.call_rt(b, "bone_rt_str_concat", &[a1, close])?;
                b.def_var(result, a2);
                b.ins().jump(end, &[]);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(b.use_var(result))
            }
            Type::Unit => self.string_ptr(b, "()"),
            _ => self.call_rt(b, "bone_rt_int_to_string", &[v]),
        }
    }

    pub fn call_closure_val(&mut self, b: &mut FunctionBuilder, closure: Val, args: &[Val]) -> BResult<Val> {
        let fn_ptr = self.load_slot(b, closure, 0);
        let mut sig = self.cg.module.make_signature();
        for _ in 0..args.len() + 1 {
            sig.params.push(cranelift_codegen::ir::AbiParam::new(types::I64));
        }
        sig.returns.push(cranelift_codegen::ir::AbiParam::new(types::I64));
        let sig_ref = b.import_signature(sig);
        let mut full: Vec<Val> = vec![closure];
        full.extend_from_slice(args);
        let call = b.ins().call_indirect(sig_ref, fn_ptr, &full);
        Ok(b.inst_results(call)[0])
    }
}

pub fn ordered_arg_exprs(params: &[Param], args: &[Arg]) -> Vec<Option<Expr>> {
    let mut out: Vec<Option<Expr>> = Vec::new();
    for (i, p) in params.iter().enumerate() {
        let name = p.name.trim_start_matches("mut ");
        let found = args
            .iter()
            .find(|a| a.name.as_deref() == Some(name))
            .or_else(|| args.get(i).filter(|a| a.name.is_none()));
        match found {
            Some(a) => out.push(Some(a.value.clone())),
            None => out.push(p.default.clone()),
        }
    }
    out
}
