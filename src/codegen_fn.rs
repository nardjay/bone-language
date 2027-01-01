use crate::ast::*;
use crate::codegen::{const_val_to_expr, len_of_ident, vec_len_stable, ClosureJob, Codegen, FnGen, LoopCtx, Val};
use crate::diag::{BResult, Diagnostic};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlags, UserFuncName};
use cranelift_module::Module as _;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use std::collections::HashSet;

impl Codegen {
    pub fn define_fn(&mut self, f: &FnDecl) -> BResult<()> {
        let body = match &f.body {
            Some(b) => b.clone(),
            None => return Ok(()),
        };
        let id = self.declare(&f.mangled(), f.params.len(), cranelift_module::Linkage::Local)?;
        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(f.params.len());
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        let address_taken = collect_address_taken_stmts(&body);
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            b.seal_block(entry);
            let params: Vec<Val> = b.block_params(entry).to_vec();
            let counted = self.guarded.contains(&f.mangled());
            let mut gen = FnGen {
                cg: self,
                vars: Default::default(),
                scopes: vec![Vec::new()],
                loops: Vec::new(),
                terminated: false,
                ret_ty: f.ret.clone().unwrap_or(Type::Unit),
                span: f.span.clone(),
                address_taken: address_taken.clone(),
                counted,
                facts: Vec::new(),
                vec_bounds: Vec::new(),
                inline_depth: 0,
                inline_counter: 0,
            };
            gen.depth_enter(&mut b, &f.span)?;
            for (p, val) in f.params.iter().zip(params.iter()) {
                let name = p.name.trim_start_matches("mut ").to_string();
                gen.declare_local(&mut b, &name, *val, address_taken.contains(&name));
            }
            gen.block(&mut b, &body)?;
            if !gen.terminated {
                let zero = gen.const_i64(&mut b, 0);
                gen.depth_exit(&mut b);
                b.ins().return_(&[zero]);
            }
            b.finalize();
        }
        self.module
            .define_function(id, &mut ctx)
            .map_err(|e| Diagnostic::new(f.span.clone(), "E5101", format!("codegen fn {}: {:?}", f.name, e)))?;
        Ok(())
    }

    pub fn define_closure(&mut self, job: &ClosureJob) -> BResult<()> {
        let nparams = job.params.len() + 1;
        let id = self.declare(&job.symbol, nparams, cranelift_module::Linkage::Local)?;
        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(nparams);
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            b.seal_block(entry);
            let params: Vec<Val> = b.block_params(entry).to_vec();
            let env = params[0];
            let mut gen = FnGen {
                cg: self,
                vars: Default::default(),
                scopes: vec![Vec::new()],
                loops: Vec::new(),
                terminated: false,
                ret_ty: Type::Int,
                span: job.span.clone(),
                address_taken: Default::default(),
                counted: true,
                facts: Vec::new(),
                vec_bounds: Vec::new(),
                inline_depth: 0,
                inline_counter: 0,
            };
            gen.depth_enter(&mut b, &job.span)?;
            for (i, cap) in job.captures.iter().enumerate() {
                let v = gen.load_slot(&mut b, env, (i + 1) as i64);
                gen.declare_local(&mut b, cap, v, false);
            }
            for (p, val) in job.params.iter().zip(params[1..].iter()) {
                gen.declare_local(&mut b, &p.name, *val, false);
            }
            let result = gen.expr(&mut b, &job.body)?;
            if !gen.terminated {
                gen.depth_exit(&mut b);
                b.ins().return_(&[result]);
            }
            b.finalize();
        }
        self.module
            .define_function(id, &mut ctx)
            .map_err(|e| Diagnostic::new(job.span.clone(), "E5102", format!("codegen closure: {:?}", e)))?;
        Ok(())
    }
}

pub fn collect_address_taken_stmts(stmts: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    for s in stmts {
        collect_at_stmt(s, &mut out);
    }
    out
}
fn collect_at_stmt(s: &Stmt, out: &mut HashSet<String>) {
    match &s.kind {
        StmtKind::Let { value, .. } => collect_at_expr(value, out),
        StmtKind::LetElse { value, else_block, .. } => {
            collect_at_expr(value, out);
            for s in else_block {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::Assign { target, value, .. } => {
            collect_at_expr(target, out);
            collect_at_expr(value, out);
        }
        StmtKind::If { cond, then, elifs, else_ } => {
            collect_at_expr(cond, out);
            for s in then {
                collect_at_stmt(s, out);
            }
            for (c, b) in elifs {
                collect_at_expr(c, out);
                for s in b {
                    collect_at_stmt(s, out);
                }
            }
            if let Some(b) = else_ {
                for s in b {
                    collect_at_stmt(s, out);
                }
            }
        }
        StmtKind::IfLet { value, then, else_, .. } => {
            collect_at_expr(value, out);
            for s in then {
                collect_at_stmt(s, out);
            }
            if let Some(b) = else_ {
                for s in b {
                    collect_at_stmt(s, out);
                }
            }
        }
        StmtKind::While { cond, body, .. } => {
            collect_at_expr(cond, out);
            for s in body {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::WhileLet { value, body, .. } => {
            collect_at_expr(value, out);
            for s in body {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::For { iter, body, .. } => {
            collect_at_expr(iter, out);
            for s in body {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::Loop { body, .. } => {
            for s in body {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::Match { scrut, arms } => {
            collect_at_expr(scrut, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_at_expr(g, out);
                }
                for s in &arm.body {
                    collect_at_stmt(s, out);
                }
            }
        }
        StmtKind::Return(Some(e)) => collect_at_expr(e, out),
        StmtKind::Unsafe(body) | StmtKind::Comptime(body) => {
            for s in body {
                collect_at_stmt(s, out);
            }
        }
        StmtKind::Expr(e) => collect_at_expr(e, out),
        _ => {}
    }
}
fn collect_at_expr(e: &Expr, out: &mut HashSet<String>) {
    match &e.kind {
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(name) = &callee.kind {
                if (name == "ptr_of" || name == "ptr_mut_of") && args.len() == 1 {
                    if let ExprKind::Ident(v) = &args[0].value.kind {
                        out.insert(v.clone());
                    }
                }
            }
            collect_at_expr(callee, out);
            for a in args {
                collect_at_expr(&a.value, out);
            }
        }
        ExprKind::Binary(a, _, b) => {
            collect_at_expr(a, out);
            collect_at_expr(b, out);
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Try(a) | ExprKind::Ref(a, _)
        | ExprKind::Deref(a) | ExprKind::Cast(a, _) => collect_at_expr(a, out),
        ExprKind::Method { recv, args, .. } => {
            collect_at_expr(recv, out);
            for a in args {
                collect_at_expr(&a.value, out);
            }
        }
        ExprKind::Index(a, b) => {
            collect_at_expr(a, out);
            collect_at_expr(b, out);
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for i in items {
                collect_at_expr(i, out);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                collect_at_expr(k, out);
                collect_at_expr(v, out);
            }
        }
        ExprKind::StrLit(parts) => {
            for p in parts {
                if let StrPart::Expr(inner) = p {
                    collect_at_expr(inner, out);
                }
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            collect_at_expr(value, out);
            collect_at_expr(cond, out);
            collect_at_expr(else_, out);
        }
        ExprKind::Range { lo, hi, .. } => {
            collect_at_expr(lo, out);
            collect_at_expr(hi, out);
        }
        _ => {}
    }
}

impl<'a> FnGen<'a> {
    pub fn block(&mut self, b: &mut FunctionBuilder, stmts: &[Stmt]) -> BResult<()> {
        self.push_scope();
        let saved_facts = self.facts.len();
        let saved_bounds = self.vec_bounds.len();
        for s in stmts {
            if self.terminated {
                break;
            }
            self.stmt(b, s)?;
        }
        self.pop_scope();
        // Facts proven inside the block (lets, guard fallthrough)
        // do not leak past it. Facts removed inside stay removed
        // (conservative: checks come back, never wrongly elided).
        self.facts.truncate(saved_facts);
        self.vec_bounds.truncate(saved_bounds);
        Ok(())
    }

    fn jump_if_open(&mut self, b: &mut FunctionBuilder, target: cranelift_codegen::ir::Block) {
        if !self.terminated {
            b.ins().jump(target, &[]);
        }
    }

    pub fn stmt(&mut self, b: &mut FunctionBuilder, s: &Stmt) -> BResult<()> {
        match &s.kind {
            StmtKind::Let { pattern, value, .. } => {
                let iv = self.interval(value);
                let v = self.expr(b, value)?;
                let ty = self.ty_of(value);
                self.bind_pattern(b, pattern, v, &ty);
                if let (PatternKind::Binding(name), Some(iv)) = (&pattern.kind, iv) {
                    self.push_fact(name, iv.lo, iv.hi);
                }
                Ok(())
            }
            StmtKind::LetElse { pattern, value, else_block } => {
                let v = self.expr(b, value)?;
                let ty = self.ty_of(value);
                let test = self.pattern_test(b, pattern, v, &ty)?;
                let ok_block = b.create_block();
                let else_b = b.create_block();
                self.brif(b, test, ok_block, else_b);
                b.switch_to_block(else_b);
                b.seal_block(else_b);
                self.terminated = false;
                self.block(b, else_block)?;
                if !self.terminated {
                    b.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap());
                    self.terminated = true;
                }
                b.switch_to_block(ok_block);
                b.seal_block(ok_block);
                self.terminated = false;
                self.bind_pattern(b, pattern, v, &ty);
                Ok(())
            }
            StmtKind::Assign { target, op, value } => {
                let new_val = match op {
                    Some(op) => {
                        let cur = self.expr(b, target)?;
                        let rhs = self.expr(b, value)?;
                        let ty = self.ty_of(value);
                        self.binary_op_ast(b, op, cur, rhs, &ty, &s.span, Some((target, value)))?
                    }
                    None => self.expr(b, value)?,
                };
                // The assignment invalidates proven facts about the
                // target; a write through a pointer can alias
                // anything, so it clears all facts.
                match &target.kind {
                    ExprKind::Ident(name) => self.remove_facts(name),
                    ExprKind::Deref(_) => self.clear_facts(),
                    _ => {}
                }
                self.assign(b, target, new_val)
            }
            StmtKind::If { cond, then, elifs, else_ } => {
                let end = b.create_block();
                let mut branches: Vec<(&Expr, &[Stmt])> = vec![(cond, then)];
                for (c, body) in elifs {
                    branches.push((c, body));
                }
                // Guard facts: branch bodies see their condition (and
                // the negation of earlier conditions); the else /
                // fallthrough path sees every negation. Negations
                // survive past the if only when every branch
                // terminated (e.g. `if n < 2: return n` proves
                // n >= 2 afterwards, eliding the n-1/n-2 checks).
                let saved_facts = self.facts.len();
                let mut all_terminated = true;
                for (c, body) in &branches {
                    let cv = self.expr(b, c)?;
                    let then_b = b.create_block();
                    let next_b = b.create_block();
                    self.brif(b, cv, then_b, next_b);
                    b.switch_to_block(then_b);
                    b.seal_block(then_b);
                    self.terminated = false;
                    let neg_len = self.facts.len();
                    for f in self.cond_facts(c, true) {
                        self.push_fact(&f.name, f.lo, f.hi);
                    }
                    self.block(b, body)?;
                    let branch_terminated = self.terminated;
                    all_terminated &= branch_terminated;
                    self.facts.truncate(neg_len);
                    self.jump_if_open(b, end);
                    b.switch_to_block(next_b);
                    b.seal_block(next_b);
                    self.terminated = false;
                    for f in self.cond_facts(c, false) {
                        self.push_fact(&f.name, f.lo, f.hi);
                    }
                }
                if let Some(body) = else_ {
                    self.block(b, body)?;
                    self.jump_if_open(b, end);
                    self.facts.truncate(saved_facts);
                } else {
                    b.ins().jump(end, &[]);
                    if !all_terminated {
                        self.facts.truncate(saved_facts);
                    }
                    // else: keep the negation facts for the rest of
                    // the enclosing block (block() truncates them).
                }
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::IfLet { pattern, value, then, else_ } => {
                let v = self.expr(b, value)?;
                let ty = self.ty_of(value);
                let test = self.pattern_test(b, pattern, v, &ty)?;
                let then_b = b.create_block();
                let else_b = b.create_block();
                let end = b.create_block();
                self.brif(b, test, then_b, else_b);
                b.switch_to_block(then_b);
                b.seal_block(then_b);
                self.terminated = false;
                self.push_scope();
                self.bind_pattern(b, pattern, v, &ty);
                for st in then {
                    if self.terminated {
                        break;
                    }
                    self.stmt(b, st)?;
                }
                self.pop_scope();
                self.jump_if_open(b, end);
                b.switch_to_block(else_b);
                b.seal_block(else_b);
                self.terminated = false;
                if let Some(body) = else_ {
                    self.block(b, body)?;
                }
                self.jump_if_open(b, end);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::While { cond, label, body } => {
                self.invalidate_loop_facts(body);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let cv = self.expr(b, cond)?;
                self.brif(b, cv, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                self.loops.push(LoopCtx { label: label.clone(), continue_block: head, break_block: end });
                // The condition is re-checked every iteration, so its
                // facts hold at the top of the body (assignments in
                // the body invalidate them as usual).
                let saved_facts = self.facts.len();
                for f in self.cond_facts(cond, true) {
                    self.push_fact(&f.name, f.lo, f.hi);
                }
                self.block(b, body)?;
                self.facts.truncate(saved_facts);
                self.loops.pop();
                self.jump_if_open(b, head);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::WhileLet { pattern, value, label, body } => {
                self.invalidate_loop_facts(body);
                let head = b.create_block();
                let body_b = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                let v = self.expr(b, value)?;
                let ty = self.ty_of(value);
                let test = self.pattern_test(b, pattern, v, &ty)?;
                self.brif(b, test, body_b, end);
                b.switch_to_block(body_b);
                b.seal_block(body_b);
                self.terminated = false;
                self.loops.push(LoopCtx { label: label.clone(), continue_block: head, break_block: end });
                self.push_scope();
                self.bind_pattern(b, pattern, v, &ty);
                for st in body {
                    if self.terminated {
                        break;
                    }
                    self.stmt(b, st)?;
                }
                self.pop_scope();
                self.loops.pop();
                self.jump_if_open(b, head);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::For { pattern, iter, label, body } => self.for_stmt(b, pattern, iter, label, body, &s.span),
            StmtKind::Loop { label, body } => {
                self.invalidate_loop_facts(body);
                let head = b.create_block();
                let end = b.create_block();
                b.ins().jump(head, &[]);
                b.switch_to_block(head);
                self.terminated = false;
                self.loops.push(LoopCtx { label: label.clone(), continue_block: head, break_block: end });
                self.block(b, body)?;
                self.loops.pop();
                self.jump_if_open(b, head);
                b.seal_block(head);
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::Match { scrut, arms } => {
                let v = self.expr(b, scrut)?;
                let ty = self.ty_of(scrut);
                let end = b.create_block();
                for arm in arms {
                    let test = self.pattern_test(b, &arm.pattern, v, &ty)?;
                    let arm_b = b.create_block();
                    let next_b = b.create_block();
                    // guard evaluated inside arm block after binding; test only pattern here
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
                    for st in &arm.body {
                        if self.terminated {
                            break;
                        }
                        self.stmt(b, st)?;
                    }
                    self.pop_scope();
                    self.jump_if_open(b, end);
                    b.switch_to_block(next_b);
                    b.seal_block(next_b);
                    self.terminated = false;
                }
                // fallthrough: should be unreachable if exhaustive; panic for safety
                self.panic(b, "match fell through (no arm matched)", &s.span)?;
                b.switch_to_block(end);
                b.seal_block(end);
                self.terminated = false;
                Ok(())
            }
            StmtKind::Return(value) => {
                let v = match value {
                    Some(e) => self.expr(b, e)?,
                    None => self.const_i64(b, 0),
                };
                if !self.terminated {
                    self.depth_exit(b);
                    b.ins().return_(&[v]);
                    self.terminated = true;
                }
                Ok(())
            }
            StmtKind::Break(label) => {
                let target = self.find_loop(label).map(|l| l.break_block);
                if let Some(t) = target {
                    b.ins().jump(t, &[]);
                    self.terminated = true;
                }
                Ok(())
            }
            StmtKind::Continue(label) => {
                let target = self.find_loop(label).map(|l| l.continue_block);
                if let Some(t) = target {
                    b.ins().jump(t, &[]);
                    self.terminated = true;
                }
                Ok(())
            }
            StmtKind::Unsafe(body) => self.block(b, body),
            StmtKind::Comptime(body) => {
                for st in body {
                    if let StmtKind::Let { pattern, value, .. } = &st.kind {
                        if let PatternKind::Binding(name) = &pattern.kind {
                            if let Some(cv) = self.cg.checked.ann.consts.get(name).cloned() {
                                let e = const_val_to_expr(&cv, &st.span);
                                let v = self.expr(b, &e)?;
                                self.declare_local(b, name, v, false);
                                continue;
                            }
                        }
                        let v = self.expr(b, value)?;
                        let ty = self.ty_of(value);
                        self.bind_pattern(b, pattern, v, &ty);
                    }
                }
                Ok(())
            }
            StmtKind::Expr(e) => {
                self.expr(b, e)?;
                Ok(())
            }
        }
    }

    fn find_loop(&self, label: &Option<String>) -> Option<&LoopCtx> {
        match label {
            None => self.loops.last(),
            Some(l) => self.loops.iter().rev().find(|x| x.label.as_deref() == Some(l.as_str())),
        }
    }

    fn for_stmt(
        &mut self,
        b: &mut FunctionBuilder,
        pattern: &Pattern,
        iter: &Expr,
        label: &Option<String>,
        body: &[Stmt],
        span: &crate::diag::Span,
    ) -> BResult<()> {
        let iter_ty = self.ty_of(iter);
        // range
        if let ExprKind::Range { lo, hi, inclusive } = &iter.kind {
            let lo_v = self.expr(b, lo)?;
            let hi_v = self.expr(b, hi)?;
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
            self.loops.push(LoopCtx { label: label.clone(), continue_block: head, break_block: end });
            // increment before body? continue must advance: use a step block
            // Instead: increment at end of body and continue jumps to step block.
            let step = b.create_block();
            self.loops.last_mut().unwrap().continue_block = step;
            self.push_scope();
            self.bind_pattern(b, pattern, cur, &Type::Int);
            self.invalidate_loop_facts(body);
            // Induction facts: the index stays inside the range, so
            // index arithmetic like i*n+j and (for 0..v.len() with a
            // length-stable v) v[i] need no overflow/bounds checks.
            let saved_facts = self.facts.len();
            let saved_bounds = self.vec_bounds.len();
            if let PatternKind::Binding(name) = &pattern.kind {
                if let (Some(lo_iv), Some(hi_iv)) = (self.interval(lo), self.interval(hi)) {
                    let top = if *inclusive { hi_iv.hi } else { hi_iv.hi - 1 };
                    self.push_fact(name, lo_iv.lo, top);
                }
                if !*inclusive {
                    if let (Some(vec_name), Some(lo_iv)) =
                        (len_of_ident(hi, &self.cg.checked), self.interval(lo))
                    {
                        if lo_iv.lo >= 0 && vec_len_stable(body, &vec_name) {
                            self.vec_bounds.push((name.clone(), vec_name));
                        }
                    }
                }
            }
            for st in body {
                if self.terminated {
                    break;
                }
                self.stmt(b, st)?;
            }
            self.facts.truncate(saved_facts);
            self.vec_bounds.truncate(saved_bounds);
            self.pop_scope();
            self.loops.pop();
            self.jump_if_open(b, step);
            b.switch_to_block(step);
            b.seal_block(step);
            self.terminated = false;
            let cur = b.use_var(idx_var);
            let one = self.const_i64(b, 1);
            let next = b.ins().iadd(cur, one);
            b.def_var(idx_var, next);
            b.ins().jump(head, &[]);
            b.seal_block(head);
            b.switch_to_block(end);
            b.seal_block(end);
            self.terminated = false;
            return Ok(());
        }
        // collection iteration via index
        let coll = self.expr(b, iter)?;
        let (len_val, elem_ty) = match &iter_ty {
            Type::VecT(e) | Type::Slice(e) => {
                let l = self.vec_len_inline(b, coll);
                (l, (**e).clone())
            }
            Type::Array(e, n) => (self.const_i64(b, *n as i64), (**e).clone()),
            Type::MapT(k, _) => {
                let keys = self.call_rt(b, "bone_rt_map_keys", &[coll])?;
                // replace coll with keys vec: store in a var
                let kv = b.declare_var(types::I64);
                b.def_var(kv, keys);
                let l = self.vec_len_inline(b, keys);
                return self.for_indexed(b, pattern, kv, l, (**k).clone(), label, body, true);
            }
            Type::StringT => {
                let l = self.call_rt(b, "bone_rt_str_len", &[coll])?;
                return self.for_string(b, pattern, coll, l, label, body);
            }
            other => {
                return Err(Diagnostic::new(span.clone(), "E5201",
                    format!("cannot iterate over {} in codegen", other.display())));
            }
        };
        let coll_var = b.declare_var(types::I64);
        b.def_var(coll_var, coll);
        self.for_indexed(b, pattern, coll_var, len_val, elem_ty, label, body, false)
    }

    fn for_indexed(
        &mut self,
        b: &mut FunctionBuilder,
        pattern: &Pattern,
        coll_var: cranelift_frontend::Variable,
        len_val: Val,
        elem_ty: Type,
        label: &Option<String>,
        body: &[Stmt],
        _is_keys: bool,
    ) -> BResult<()> {
        let idx_var = b.declare_var(types::I64);
        let zero = self.const_i64(b, 0);
        b.def_var(idx_var, zero);
        let head = b.create_block();
        let body_b = b.create_block();
        let step = b.create_block();
        let end = b.create_block();
        b.ins().jump(head, &[]);
        b.switch_to_block(head);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let cond = self.icmp(b, IntCC::SignedLessThan, cur, len_val);
        self.brif(b, cond, body_b, end);
        b.switch_to_block(body_b);
        b.seal_block(body_b);
        self.terminated = false;
        let coll = b.use_var(coll_var);
        let cur = b.use_var(idx_var);
        let elem = self.vec_get_inline(b, coll, cur, false)?;
        self.loops.push(LoopCtx { label: label.clone(), continue_block: step, break_block: end });
        self.push_scope();
        self.bind_pattern(b, pattern, elem, &elem_ty);
        self.invalidate_loop_facts(body);
        for st in body {
            if self.terminated {
                break;
            }
            self.stmt(b, st)?;
        }
        self.pop_scope();
        self.loops.pop();
        self.jump_if_open(b, step);
        b.switch_to_block(step);
        b.seal_block(step);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.def_var(idx_var, next);
        b.ins().jump(head, &[]);
        b.seal_block(head);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(())
    }

    fn for_string(
        &mut self,
        b: &mut FunctionBuilder,
        pattern: &Pattern,
        coll: Val,
        _len_val: Val,
        label: &Option<String>,
        body: &[Stmt],
    ) -> BResult<()> {
        // runtime split with empty separator splits per codepoint
        let byte_len = self.call_rt(b, "bone_rt_str_len", &[coll])?;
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
        let split_parts = self.call_rt(b, "bone_rt_str_split", &[coll, empty])?;
        b.def_var(parts_var, split_parts);
        b.ins().jump(after_split, &[]);
        b.switch_to_block(after_split);
        b.seal_block(after_split);
        self.terminated = false;
        let parts = b.use_var(parts_var);
        let len = self.vec_len_inline(b, parts);
        let coll_var = b.declare_var(types::I64);
        b.def_var(coll_var, parts);
        let idx_var = b.declare_var(types::I64);
        let zero = self.const_i64(b, 0);
        b.def_var(idx_var, zero);
        let head = b.create_block();
        let body_b = b.create_block();
        let step = b.create_block();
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
        let parts = b.use_var(coll_var);
        let cur = b.use_var(idx_var);
        let piece = self.vec_get_inline(b, parts, cur, false)?;
        let zero2 = self.const_i64(b, 0);
        let ch = self.call_rt(b, "bone_rt_str_char_at", &[piece, zero2])?;
        self.loops.push(LoopCtx { label: label.clone(), continue_block: step, break_block: end });
        self.push_scope();
        self.bind_pattern(b, pattern, ch, &Type::Char);
        self.invalidate_loop_facts(body);
        for st in body {
            if self.terminated {
                break;
            }
            self.stmt(b, st)?;
        }
        self.pop_scope();
        self.loops.pop();
        self.jump_if_open(b, step);
        b.switch_to_block(step);
        b.seal_block(step);
        self.terminated = false;
        let cur = b.use_var(idx_var);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.def_var(idx_var, next);
        b.ins().jump(head, &[]);
        b.seal_block(head);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(())
    }

    pub fn assign(&mut self, b: &mut FunctionBuilder, target: &Expr, val: Val) -> BResult<()> {
        match &target.kind {
            ExprKind::Ident(name) => {
                self.set_var(b, name, val);
                Ok(())
            }
            ExprKind::Field(recv, _field) => {
                let ptr = self.expr(b, recv)?;
                let idx = self.cg.checked.ann.fields.get(&target.id).cloned().unwrap_or(0);
                self.store_slot(b, ptr, idx as i64, val);
                Ok(())
            }
            ExprKind::Index(recv, idx) => {
                let rt = self.ty_of(recv);
                let proven = self.index_proven(recv, idx);
                let coll = self.expr(b, recv)?;
                let i = self.expr(b, idx)?;
                match rt {
                    Type::VecT(_) | Type::Slice(_) | Type::Array(_, _) => {
                        self.vec_set_inline(b, coll, i, val, proven)?;
                    }
                    Type::MapT(_, _) => {
                        self.call_rt(b, "bone_rt_map_set", &[coll, i, val])?;
                    }
                    Type::Ptr(elem, _) => {
                        let addr = self.ptr_offset(b, coll, i, &elem);
                        self.store_typed(b, addr, val, &elem);
                    }
                    _ => {}
                }
                Ok(())
            }
            ExprKind::Deref(inner) => {
                let ptr = self.expr(b, inner)?;
                let ty = self.ty_of(inner);
                let elem = match ty {
                    Type::Ptr(e, _) | Type::Ref(e, _) => *e,
                    _ => Type::Int,
                };
                self.store_typed(b, ptr, val, &elem);
                Ok(())
            }
            _ => Err(Diagnostic::new(target.span.clone(), "E5202", "invalid assignment target in codegen")),
        }
    }

    pub fn ptr_offset(&mut self, b: &mut FunctionBuilder, ptr: Val, idx: Val, elem: &Type) -> Val {
        let size = self.cg.layout_size(elem).max(1);
        if size == 1 {
            b.ins().iadd(ptr, idx)
        } else {
            let sz = self.const_i64(b, size);
            let off = b.ins().imul(idx, sz);
            b.ins().iadd(ptr, off)
        }
    }
    pub fn load_typed(&mut self, b: &mut FunctionBuilder, addr: Val, elem: &Type) -> Val {
        match self.cg.layout_size(elem) {
            1 => {
                let v = b.ins().load(types::I8, MemFlags::trusted(), addr, 0);
                b.ins().uextend(types::I64, v)
            }
            2 => {
                let v = b.ins().load(types::I16, MemFlags::trusted(), addr, 0);
                b.ins().uextend(types::I64, v)
            }
            4 => {
                let v = b.ins().load(types::I32, MemFlags::trusted(), addr, 0);
                if elem.is_float() {
                    let f = b.ins().bitcast(types::F32, MemFlags::new(), v);
                    let d = b.ins().fpromote(types::F64, f);
                    b.ins().bitcast(types::I64, MemFlags::new(), d)
                } else {
                    b.ins().sextend(types::I64, v)
                }
            }
            _ => b.ins().load(types::I64, MemFlags::trusted(), addr, 0),
        }
    }
    pub fn store_typed(&mut self, b: &mut FunctionBuilder, addr: Val, val: Val, elem: &Type) {
        match self.cg.layout_size(elem) {
            1 => {
                let v = b.ins().ireduce(types::I8, val);
                b.ins().store(MemFlags::trusted(), v, addr, 0);
            }
            2 => {
                let v = b.ins().ireduce(types::I16, val);
                b.ins().store(MemFlags::trusted(), v, addr, 0);
            }
            4 => {
                if elem.is_float() {
                    let d = b.ins().bitcast(types::F64, MemFlags::new(), val);
                    let f = b.ins().fdemote(types::F32, d);
                    let v = b.ins().bitcast(types::I32, MemFlags::new(), f);
                    b.ins().store(MemFlags::trusted(), v, addr, 0);
                } else {
                    let v = b.ins().ireduce(types::I32, val);
                    b.ins().store(MemFlags::trusted(), v, addr, 0);
                }
            }
            _ => {
                b.ins().store(MemFlags::trusted(), val, addr, 0);
            }
        }
    }

    pub fn bind_pattern(&mut self, b: &mut FunctionBuilder, p: &Pattern, val: Val, ty: &Type) {
        match &p.kind {
            PatternKind::Binding(name) => {
                self.declare_local(b, name, val, false);
            }
            PatternKind::Tuple(pats) => {
                let elem_tys: Vec<Type> = match ty {
                    Type::Tuple(ts) => ts.clone(),
                    _ => pats.iter().map(|_| Type::Int).collect(),
                };
                for (i, pat) in pats.iter().enumerate() {
                    let v = self.load_slot(b, val, i as i64);
                    let t = elem_tys.get(i).cloned().unwrap_or(Type::Int);
                    self.bind_pattern(b, pat, v, &t);
                }
            }
            PatternKind::Variant { bindings, .. } => {
                for (i, pat) in bindings.iter().enumerate() {
                    let v = self.load_slot(b, val, (i + 1) as i64);
                    self.bind_pattern(b, pat, v, &Type::Int);
                }
            }
            PatternKind::Or(pats) => {
                if let Some(first) = pats.first() {
                    self.bind_pattern(b, first, val, ty);
                }
            }
            _ => {}
        }
    }

    pub fn pattern_test(&mut self, b: &mut FunctionBuilder, p: &Pattern, val: Val, ty: &Type) -> BResult<Val> {
        let one = self.const_i64(b, 1);
        match &p.kind {
            PatternKind::Wildcard | PatternKind::Binding(_) => Ok(one),
            PatternKind::IntLit(v) => {
                let lit = self.const_i64(b, *v);
                Ok(self.icmp(b, IntCC::Equal, val, lit))
            }
            PatternKind::BoolLit(v) => {
                let lit = self.const_i64(b, *v as i64);
                Ok(self.icmp(b, IntCC::Equal, val, lit))
            }
            PatternKind::CharLit(c) => {
                let lit = self.const_i64(b, *c as i64);
                Ok(self.icmp(b, IntCC::Equal, val, lit))
            }
            PatternKind::FloatLit(v) => {
                let lit = self.const_i64(b, v.to_bits() as i64);
                Ok(self.icmp(b, IntCC::Equal, val, lit))
            }
            PatternKind::StrLit(s) => {
                let lit = self.string_ptr(b, s)?;
                self.call_rt(b, "bone_rt_str_eq", &[val, lit])
            }
            PatternKind::Range(lo, hi, inclusive) => {
                let lo_v = self.const_i64(b, *lo);
                let hi_v = self.const_i64(b, *hi);
                let ge = self.icmp(b, IntCC::SignedGreaterThanOrEqual, val, lo_v);
                let le = if *inclusive {
                    self.icmp(b, IntCC::SignedLessThanOrEqual, val, hi_v)
                } else {
                    self.icmp(b, IntCC::SignedLessThan, val, hi_v)
                };
                Ok(b.ins().band(ge, le))
            }
            PatternKind::Or(pats) => {
                let mut acc = self.const_i64(b, 0);
                for pat in pats {
                    let t = self.pattern_test(b, pat, val, ty)?;
                    acc = b.ins().bor(acc, t);
                }
                Ok(acc)
            }
            PatternKind::Tuple(pats) => {
                let elem_tys: Vec<Type> = match ty {
                    Type::Tuple(ts) => ts.clone(),
                    _ => pats.iter().map(|_| Type::Int).collect(),
                };
                let mut acc = one;
                for (i, pat) in pats.iter().enumerate() {
                    let v = self.load_slot(b, val, i as i64);
                    let t = elem_tys.get(i).cloned().unwrap_or(Type::Int);
                    let test = self.pattern_test(b, pat, v, &t)?;
                    acc = b.ins().band(acc, test);
                }
                Ok(acc)
            }
            PatternKind::Variant { path, bindings } => {
                let tag = self.variant_tag(path, ty);
                let actual = self.load_slot(b, val, 0);
                let expected = self.const_i64(b, tag);
                let mut acc = self.icmp(b, IntCC::Equal, actual, expected);
                // sub-pattern tests need tag match first for safety with literals:
                // payload slots always exist in our allocation, so testing is safe.
                for (i, pat) in bindings.iter().enumerate() {
                    if matches!(pat.kind, PatternKind::Binding(_) | PatternKind::Wildcard) {
                        continue;
                    }
                    let v = self.load_slot(b, val, (i + 1) as i64);
                    let test = self.pattern_test(b, pat, v, &Type::Int)?;
                    acc = b.ins().band(acc, test);
                }
                Ok(acc)
            }
        }
    }

    pub fn variant_tag(&self, path: &[String], ty: &Type) -> i64 {
        let last = path.last().cloned().unwrap_or_default();
        match last.as_str() {
            "None" | "Err" => return 0,
            "Some" | "Ok" => return 1,
            _ => {}
        }
        // The scrutinee type carries the canonical enum name; the pattern
        // path is source form (Color.Red, a.Color.Red) and its enum
        // segment alone cannot distinguish same-named enums. The checker
        // already verified the pattern enum matches the scrutinee.
        let enum_name = match ty {
            Type::Named(n, _) if self.cg.checked.enums.contains_key(n) => n.clone(),
            _ if path.len() >= 2 => path[path.len() - 2].clone(),
            _ => return 0,
        };
        if let Some(info) = self.cg.checked.enums.get(&enum_name) {
            for (i, (v, _)) in info.variants.iter().enumerate() {
                if v == &last {
                    return i as i64;
                }
            }
        }
        0
    }
}
