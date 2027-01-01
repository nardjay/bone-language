use crate::ast::*;
use crate::checker::{Checked, ConstVal};
use crate::diag::{BResult, Diagnostic, Span};
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlags, TrapCode, UserFuncName};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::isa;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::HashMap;
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    LinuxX64,
    WindowsX64,
    Arm64,
}
impl Target {
    pub fn parse(s: &str) -> Option<Target> {
        match s {
            "linux" | "linux-x64" | "x86_64-unknown-linux-gnu" => Some(Target::LinuxX64),
            "windows" | "win" | "x86_64-pc-windows-msvc" => Some(Target::WindowsX64),
            "arm64" | "aarch64" | "aarch64-unknown-linux-gnu" => Some(Target::Arm64),
            _ => None,
        }
    }
    pub fn triple(&self) -> &'static str {
        match self {
            Target::LinuxX64 => "x86_64-unknown-linux-gnu",
            Target::WindowsX64 => "x86_64-pc-windows-msvc",
            Target::Arm64 => "aarch64-unknown-linux-gnu",
        }
    }
    pub fn clang_target(&self) -> &'static str {
        self.triple()
    }
    pub fn platform_name(&self) -> &'static str {
        match self {
            Target::LinuxX64 | Target::Arm64 => "linux",
            Target::WindowsX64 => "windows",
        }
    }
    pub fn arch_name(&self) -> &'static str {
        match self {
            Target::Arm64 => "arm64",
            _ => "x86_64",
        }
    }
    pub fn exe_suffix(&self) -> &'static str {
        match self {
            Target::WindowsX64 => ".exe",
            _ => "",
        }
    }
}

pub enum Mode {
    Normal,
    Test,
}

pub struct ClosureJob {
    pub symbol: String,
    pub params: Vec<Param>,
    pub body: Expr,
    pub captures: Vec<String>,
    pub span: Span,
}

pub struct Codegen {
    pub module: ObjectModule,
    pub checked: Checked,
    pub target: Target,
    pub fn_ids: HashMap<String, FuncId>,
    pub string_ids: HashMap<String, cranelift_module::DataId>,
    pub closures: Vec<ClosureJob>,
    pub closure_counter: usize,
    pub wrappers: Vec<(String, String, usize)>, // wrapper symbol, target symbol, arity
    pub depth_id: Option<cranelift_module::DataId>,
}

/// Maximum Bone call depth before a clean stack-overflow panic.
/// Depth-based (not byte-based): frames with very many locals use more
/// stack per level, so this is a guard, not an exact stack measurement.
pub const MAX_CALL_DEPTH: i64 = 10_000;

pub fn compile(program: &Program, checked: Checked, target: Target, release: bool, mode: Mode) -> BResult<Vec<u8>> {
    let triple = target_lexicon::Triple::from_str(target.triple()).unwrap();
    let mut fb = settings::builder();
    fb.set("opt_level", if release { "speed" } else { "none" }).unwrap();
    // Linux targets are PIC so the linker can emit a static PIE (ASLR).
    fb.set("is_pic", if matches!(target, Target::WindowsX64) { "false" } else { "true" }).unwrap();
    let isa = isa::lookup(triple)
        .map_err(|e| Diagnostic::new(Span::dummy(), "E5001", format!("target not supported by backend: {}", e)))?
        .finish(settings::Flags::new(fb))
        .map_err(|e| Diagnostic::new(Span::dummy(), "E5001", format!("backend setup failed: {}", e)))?;
    let builder = ObjectBuilder::new(isa, "bone", default_libcall_names())
        .map_err(|e| Diagnostic::new(Span::dummy(), "E5001", format!("object builder failed: {}", e)))?;
    let module = ObjectModule::new(builder);
    let mut cg = Codegen {
        module,
        checked,
        target,
        fn_ids: HashMap::new(),
        string_ids: HashMap::new(),
        closures: Vec::new(),
        closure_counter: 0,
        wrappers: Vec::new(),
        depth_id: None,
    };
    cg.init_depth_counter()?;
    cg.declare_all(program)?;
    // define user functions
    let bodies = cg.checked.functions.clone();
    for f in &bodies {
        cg.define_fn(f)?;
    }
    // closures discovered while defining (may add more)
    let mut i = 0;
    while i < cg.closures.len() {
        let job = cg.closures[i].clone_job();
        cg.define_closure(&job)?;
        i += 1;
    }
    let wrappers = cg.wrappers.clone();
    for (sym, target_sym, arity) in wrappers {
        cg.define_wrapper(&sym, &target_sym, arity)?;
    }
    cg.define_entry(program, &mode)?;
    let obj = cg.module.finish();
    obj.emit()
        .map_err(|e| Diagnostic::new(Span::dummy(), "E5002", format!("object emission failed: {}", e)))
}

impl ClosureJob {
    fn clone_job(&self) -> ClosureJob {
        ClosureJob {
            symbol: self.symbol.clone(),
            params: self.params.clone(),
            body: self.body.clone(),
            captures: self.captures.clone(),
            span: self.span.clone(),
        }
    }
}

impl Codegen {
    pub fn sig(&mut self, nparams: usize) -> cranelift_codegen::ir::Signature {
        let mut sig = self.module.make_signature();
        for _ in 0..nparams {
            sig.params.push(AbiParam::new(types::I64));
        }
        sig.returns.push(AbiParam::new(types::I64));
        sig
    }
    pub fn declare(&mut self, name: &str, nparams: usize, linkage: Linkage) -> BResult<FuncId> {
        if let Some(id) = self.fn_ids.get(name) {
            return Ok(*id);
        }
        let sig = self.sig(nparams);
        let id = self
            .module
            .declare_function(name, linkage, &sig)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("declare {}: {}", name, e)))?;
        self.fn_ids.insert(name.to_string(), id);
        Ok(id)
    }
    pub fn rt(&mut self, name: &str, nparams: usize) -> BResult<FuncId> {
        self.declare(name, nparams, Linkage::Import)
    }

    fn init_depth_counter(&mut self) -> BResult<()> {
        let id = self
            .module
            .declare_data("bone_call_depth", Linkage::Local, true, false)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("data: {}", e)))?;
        let mut desc = DataDescription::new();
        desc.define(0i64.to_le_bytes().to_vec().into_boxed_slice());
        desc.set_align(8);
        self.module
            .define_data(id, &desc)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("define data: {}", e)))?;
        self.depth_id = Some(id);
        Ok(())
    }

    fn declare_all(&mut self, program: &Program) -> BResult<()> {
        let bodies = self.checked.functions.clone();
        for f in &bodies {
            self.declare(&f.mangled(), f.params.len(), Linkage::Local)?;
        }
        for decl in &program.decls {
            if let DeclKind::Extern { fns, .. } = &decl.kind {
                for f in fns {
                    self.declare(&f.name, f.params.len(), Linkage::Import)?;
                }
            }
        }
        Ok(())
    }

    pub fn string_data(&mut self, s: &str) -> BResult<cranelift_module::DataId> {
        if let Some(id) = self.string_ids.get(s) {
            return Ok(*id);
        }
        let name = format!("bone_str_{}", self.string_ids.len());
        let id = self
            .module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("data: {}", e)))?;
        let mut desc = DataDescription::new();
        // layout: i64 len, bytes, NUL
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(s.len() as i64).to_le_bytes());
        bytes.extend_from_slice(s.as_bytes());
        bytes.push(0);
        desc.define(bytes.into_boxed_slice());
        desc.set_align(8);
        self.module
            .define_data(id, &desc)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("define data: {}", e)))?;
        self.string_ids.insert(s.to_string(), id);
        Ok(id)
    }

    fn define_entry(&mut self, program: &Program, mode: &Mode) -> BResult<()> {
        // find user main
        // Entry point is fn main in the main module only; an imported
        // module may also define fn main (imported bodies come first).
        let main_fn = self
            .checked
            .functions
            .iter()
            .find(|f| f.name == "main" && f.symbol.is_empty() && f.module.is_empty())
            .cloned();
        let (wants_args, main_symbol, main_ret_int) = match mode {
            Mode::Test => (false, None, true),
            Mode::Normal => match &main_fn {
                Some(f) => {
                    let wants = f.params.len() == 1;
                    if f.params.len() > 1 {
                        return Err(Diagnostic::new(f.span.clone(), "E5004",
                            "fn main takes no arguments or one Vec<String> argument"));
                    }
                    (wants, Some(f.mangled()), f.ret.as_ref().map(|t| *t == Type::Int).unwrap_or(false))
                }
                None => {
                    return Err(Diagnostic::new(Span::dummy(), "E5004",
                        "no fn main found")
                        .hint("add:  fn main():  with an indented body"));
                }
            },
        };
        let _ = program;
        // data symbol bone_main_wants_args
        let data_id = self
            .module
            .declare_data("bone_main_wants_args", Linkage::Export, false, false)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", e.to_string()))?;
        let mut desc = DataDescription::new();
        desc.define((wants_args as i64).to_le_bytes().to_vec().into_boxed_slice());
        desc.set_align(8);
        self.module.define_data(data_id, &desc)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", e.to_string()))?;

        if let Mode::Test = mode {
            return self.define_test_main();
        }
        let entry_name = if wants_args { "bone_main_args" } else { "bone_main" };
        let nparams = if wants_args { 1 } else { 0 };
        let entry_id = self.declare(entry_name, nparams, Linkage::Export)?;
        // also declare the other symbol as a stub so runtime linking never misses
        let other = if wants_args { "bone_main" } else { "bone_main_args" };
        let other_id = self.declare(other, 1 - nparams, Linkage::Export)?;
        let main_id = self.declare(&main_symbol.clone().unwrap(), nparams, Linkage::Local)?;

        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(nparams);
        ctx.func.name = UserFuncName::user(0, entry_id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let block = b.create_block();
            b.append_block_params_for_function_params(block);
            b.switch_to_block(block);
            b.seal_block(block);
            let mut args: Vec<_> = b.block_params(block).to_vec();
            if wants_args {
                // runtime passes full argv (program name at 0); Bone args exclude it
                let len_id = self.rt("bone_rt_vec_len", 1)?;
                let lf = self.module.declare_func_in_func(len_id, b.func);
                let lc = b.ins().call(lf, &[args[0]]);
                let len = b.inst_results(lc)[0];
                let slice_id = self.rt("bone_rt_vec_slice", 3)?;
                let sf = self.module.declare_func_in_func(slice_id, b.func);
                let one = b.ins().iconst(types::I64, 1);
                let sc = b.ins().call(sf, &[args[0], one, len]);
                args[0] = b.inst_results(sc)[0];
            }
            let fref = self.module.declare_func_in_func(main_id, b.func);
            let call = b.ins().call(fref, &args);
            let result = b.inst_results(call)[0];
            let code = if main_ret_int { result } else { b.ins().iconst(types::I64, 0) };
            b.ins().return_(&[code]);
            b.finalize();
        }
        self.module.define_function(entry_id, &mut ctx)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5005", format!("entry: {}", e)))?;

        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(1 - nparams);
        ctx.func.name = UserFuncName::user(0, other_id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let block = b.create_block();
            b.append_block_params_for_function_params(block);
            b.switch_to_block(block);
            b.seal_block(block);
            let zero = b.ins().iconst(types::I64, 0);
            b.ins().return_(&[zero]);
            b.finalize();
        }
        self.module.define_function(other_id, &mut ctx)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5005", format!("entry stub: {}", e)))?;
        Ok(())
    }

    fn define_test_main(&mut self) -> BResult<()> {
        let entry_id = self.declare("bone_main", 0, Linkage::Export)?;
        let other_id = self.declare("bone_main_args", 1, Linkage::Export)?;
        let tests = self.checked.tests.clone();
        let mut test_ids = Vec::new();
        for (_, sym) in &tests {
            test_ids.push(self.declare(sym, 0, Linkage::Local)?);
        }
        let println_id = self.rt("bone_rt_println_str", 1)?;
        let mut string_ptrs = Vec::new();
        for (name, _) in &tests {
            string_ptrs.push(self.string_data(&format!("ok {}", name))?);
        }
        let summary = self.string_data(&format!("{} test(s) passed", tests.len()))?;
        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(0);
        ctx.func.name = UserFuncName::user(0, entry_id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let block = b.create_block();
            b.switch_to_block(block);
            b.seal_block(block);
            for (tid, sdata) in test_ids.iter().zip(string_ptrs.iter()) {
                let fref = self.module.declare_func_in_func(*tid, b.func);
                b.ins().call(fref, &[]);
                let gv = self.module.declare_data_in_func(*sdata, b.func);
                let ptr = b.ins().global_value(types::I64, gv);
                let pref = self.module.declare_func_in_func(println_id, b.func);
                b.ins().call(pref, &[ptr]);
            }
            let gv = self.module.declare_data_in_func(summary, b.func);
            let ptr = b.ins().global_value(types::I64, gv);
            let pref = self.module.declare_func_in_func(println_id, b.func);
            b.ins().call(pref, &[ptr]);
            let zero = b.ins().iconst(types::I64, 0);
            b.ins().return_(&[zero]);
            b.finalize();
        }
        self.module.define_function(entry_id, &mut ctx)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5005", format!("test entry: {}", e)))?;
        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(1);
        ctx.func.name = UserFuncName::user(0, other_id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let block = b.create_block();
            b.append_block_params_for_function_params(block);
            b.switch_to_block(block);
            b.seal_block(block);
            let zero = b.ins().iconst(types::I64, 0);
            b.ins().return_(&[zero]);
            b.finalize();
        }
        self.module.define_function(other_id, &mut ctx)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5005", e.to_string()))?;
        Ok(())
    }

    fn define_wrapper(&mut self, sym: &str, target_sym: &str, arity: usize) -> BResult<()> {
        let wid = self.declare(sym, arity + 1, Linkage::Local)?;
        let tid = self.declare(target_sym, arity, Linkage::Local)?;
        let mut ctx = self.module.make_context();
        ctx.func.signature = self.sig(arity + 1);
        ctx.func.name = UserFuncName::user(0, wid.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            let block = b.create_block();
            b.append_block_params_for_function_params(block);
            b.switch_to_block(block);
            b.seal_block(block);
            let args: Vec<_> = b.block_params(block)[1..].to_vec();
            let fref = self.module.declare_func_in_func(tid, b.func);
            let call = b.ins().call(fref, &args);
            let r = b.inst_results(call)[0];
            b.ins().return_(&[r]);
            b.finalize();
        }
        self.module.define_function(wid, &mut ctx)
            .map_err(|e| Diagnostic::new(Span::dummy(), "E5005", e.to_string()))?;
        Ok(())
    }

    pub fn layout_size(&self, ty: &Type) -> i64 {
        match ty {
            Type::Bool | Type::Byte => 1,
            Type::Char => 4,
            Type::Exact(n) => match n.as_str() {
                "I8" | "U8" => 1,
                "I16" | "U16" => 2,
                "I32" | "U32" | "F32" => 4,
                _ => 8,
            },
            Type::Array(elem, n) => self.layout_size(elem) * (*n as i64),
            Type::Tuple(ts) => ts.iter().map(|t| align_up(self.layout_size(t), 8)).sum(),
            Type::Named(name, _) => {
                if let Some(info) = self.checked.structs.get(name) {
                    let packed = info.attrs.iter().any(|a| a.name == "packed");
                    let mut offset = 0i64;
                    let mut max_align = 1i64;
                    for (_, fty, _) in &info.fields {
                        let sz = self.layout_size(fty);
                        let al = if packed { 1 } else { self.layout_align(fty) };
                        max_align = max_align.max(al);
                        offset = align_up(offset, al) + sz;
                    }
                    align_up(offset, max_align)
                } else if let Some(info) = self.checked.enums.get(name) {
                    let max_payload = info
                        .variants
                        .iter()
                        .map(|(_, p)| p.iter().map(|(_, t)| align_up(self.layout_size(t), 8)).sum::<i64>())
                        .max()
                        .unwrap_or(0);
                    8 + max_payload
                } else {
                    8
                }
            }
            Type::OptionT(inner) => 8 + align_up(self.layout_size(inner), 8),
            Type::ResultT(a, b) => 8 + align_up(self.layout_size(a).max(self.layout_size(b)), 8),
            _ => 8,
        }
    }
    pub fn layout_align(&self, ty: &Type) -> i64 {
        match ty {
            Type::Bool | Type::Byte => 1,
            Type::Char => 4,
            Type::Exact(n) => match n.as_str() {
                "I8" | "U8" => 1,
                "I16" | "U16" => 2,
                "I32" | "U32" | "F32" => 4,
                _ => 8,
            },
            Type::Array(elem, _) => self.layout_align(elem),
            Type::Named(name, _) => {
                if let Some(info) = self.checked.structs.get(name) {
                    if info.attrs.iter().any(|a| a.name == "packed") {
                        1
                    } else {
                        info.fields.iter().map(|(_, t, _)| self.layout_align(t)).max().unwrap_or(1)
                    }
                } else {
                    8
                }
            }
            _ => 8,
        }
    }
}

pub fn align_up(v: i64, a: i64) -> i64 {
    if a <= 1 {
        v
    } else {
        (v + a - 1) / a * a
    }
}

/// Per-function generation state.
#[allow(dead_code)]
pub struct FnGen<'a> {
    pub cg: &'a mut Codegen,
    pub vars: HashMap<String, VarSlot>,
    pub scopes: Vec<Vec<String>>,
    pub loops: Vec<LoopCtx>,
    pub terminated: bool,
    pub ret_ty: Type,
    pub span: Span,
    pub address_taken: std::collections::HashSet<String>,
}

#[derive(Clone)]
pub enum VarSlot {
    Var(Variable),
    Stack(cranelift_codegen::ir::StackSlot),
}

pub struct LoopCtx {
    pub label: Option<String>,
    pub continue_block: cranelift_codegen::ir::Block,
    pub break_block: cranelift_codegen::ir::Block,
}

pub type Val = cranelift_codegen::ir::Value;

impl<'a> FnGen<'a> {
    pub fn ty_of(&self, e: &Expr) -> Type {
        self.cg
            .checked
            .ann
            .types
            .get(&e.id)
            .cloned()
            .unwrap_or(Type::Int)
    }
    pub fn const_i64(&self, b: &mut FunctionBuilder, v: i64) -> Val {
        b.ins().iconst(types::I64, v)
    }
    pub fn load_slot(&self, b: &mut FunctionBuilder, ptr: Val, index: i64) -> Val {
        b.ins().load(types::I64, MemFlags::trusted(), ptr, (index * 8) as i32)
    }
    pub fn store_slot(&self, b: &mut FunctionBuilder, ptr: Val, index: i64, val: Val) {
        b.ins().store(MemFlags::trusted(), val, ptr, (index * 8) as i32);
    }
    pub fn call_rt(&mut self, b: &mut FunctionBuilder, name: &str, args: &[Val]) -> BResult<Val> {
        let id = self.cg.rt(name, args.len())?;
        let fref = self.cg.module.declare_func_in_func(id, b.func);
        let call = b.ins().call(fref, args);
        Ok(b.inst_results(call)[0])
    }
    pub fn string_ptr(&mut self, b: &mut FunctionBuilder, s: &str) -> BResult<Val> {
        let id = self.cg.string_data(s)?;
        let gv = self.cg.module.declare_data_in_func(id, b.func);
        Ok(b.ins().global_value(types::I64, gv))
    }
    fn depth_ptr(&mut self, b: &mut FunctionBuilder) -> Val {
        let id = self.cg.depth_id.expect("depth counter initialized");
        let gv = self.cg.module.declare_data_in_func(id, b.func);
        b.ins().global_value(types::I64, gv)
    }
    /// Prologue guard: count this call, panic cleanly past the limit
    /// instead of segfaulting on native stack overflow.
    pub fn depth_enter(&mut self, b: &mut FunctionBuilder, span: &Span) -> BResult<()> {
        let ptr = self.depth_ptr(b);
        let cur = b.ins().load(types::I64, MemFlags::trusted(), ptr, 0);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.ins().store(MemFlags::trusted(), next, ptr, 0);
        let limit = self.const_i64(b, MAX_CALL_DEPTH);
        let over = self.icmp(b, cranelift_codegen::ir::condcodes::IntCC::SignedGreaterThan, next, limit);
        self.panic_if(b, over, "stack overflow: recursion too deep (call depth limit 10000)", span)
    }
    /// Must run before every return from a counted function/closure.
    pub fn depth_exit(&mut self, b: &mut FunctionBuilder) {
        let ptr = self.depth_ptr(b);
        let cur = b.ins().load(types::I64, MemFlags::trusted(), ptr, 0);
        let one = self.const_i64(b, 1);
        let next = b.ins().isub(cur, one);
        b.ins().store(MemFlags::trusted(), next, ptr, 0);
    }
    pub fn panic(&mut self, b: &mut FunctionBuilder, msg: &str, span: &Span) -> BResult<()> {
        let m = self.string_ptr(b, msg)?;
        let f = self.string_ptr(b, &span.file)?;
        let line = self.const_i64(b, span.line as i64);
        self.call_rt(b, "bone_rt_panic", &[m, f, line])?;
        b.ins().trap(TrapCode::user(1).unwrap());
        self.terminated = true;
        Ok(())
    }
    /// if cond != 0 panic with msg, else continue
    pub fn icmp(&self, b: &mut FunctionBuilder, cc: cranelift_codegen::ir::condcodes::IntCC, a: Val, c: Val) -> Val {
        let r = b.ins().icmp(cc, a, c);
        b.ins().uextend(types::I64, r)
    }
    pub fn fcmp(&self, b: &mut FunctionBuilder, cc: cranelift_codegen::ir::condcodes::FloatCC, a: Val, c: Val) -> Val {
        let r = b.ins().fcmp(cc, a, c);
        b.ins().uextend(types::I64, r)
    }
    pub fn brif(&self, b: &mut FunctionBuilder, cond: Val, then_b: cranelift_codegen::ir::Block, else_b: cranelift_codegen::ir::Block) {
        let zero = b.ins().iconst(types::I64, 0);
        let cond8 = b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::NotEqual, cond, zero);
        b.ins().brif(cond8, then_b, &[], else_b, &[]);
    }
    pub fn select(&self, b: &mut FunctionBuilder, cond: Val, a: Val, c: Val) -> Val {
        let zero = b.ins().iconst(types::I64, 0);
        let cond8 = b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::NotEqual, cond, zero);
        b.ins().select(cond8, a, c)
    }
    pub fn panic_if(&mut self, b: &mut FunctionBuilder, cond: Val, msg: &str, span: &Span) -> BResult<()> {
        let panic_block = b.create_block();
        let cont_block = b.create_block();
        // cond may be i8 (overflow flag) or i64 (icmp result): normalize via icmp against 0 of same type
        let ty = b.func.dfg.value_type(cond);
        let zero = b.ins().iconst(ty, 0);
        let cond8 = b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::NotEqual, cond, zero);
        b.ins().brif(cond8, panic_block, &[], cont_block, &[]);
        b.switch_to_block(panic_block);
        b.seal_block(panic_block);
        self.panic(b, msg, span)?;
        b.switch_to_block(cont_block);
        b.seal_block(cont_block);
        self.terminated = false;
        Ok(())
    }
    pub fn alloc_slots(&mut self, b: &mut FunctionBuilder, n: usize) -> BResult<Val> {
        let size = self.const_i64(b, (n.max(1) * 8) as i64);
        self.call_rt(b, "bone_rt_alloc", &[size])
    }
    pub fn get_var(&mut self, b: &mut FunctionBuilder, name: &str) -> Option<Val> {
        match self.vars.get(name).cloned() {
            Some(VarSlot::Var(v)) => Some(b.use_var(v)),
            Some(VarSlot::Stack(slot)) => {
                let addr = b.ins().stack_addr(types::I64, slot, 0);
                Some(b.ins().load(types::I64, MemFlags::trusted(), addr, 0))
            }
            None => None,
        }
    }
    pub fn set_var(&mut self, b: &mut FunctionBuilder, name: &str, val: Val) {
        match self.vars.get(name).cloned() {
            Some(VarSlot::Var(v)) => b.def_var(v, val),
            Some(VarSlot::Stack(slot)) => {
                let addr = b.ins().stack_addr(types::I64, slot, 0);
                b.ins().store(MemFlags::trusted(), val, addr, 0);
            }
            None => {}
        }
    }
    pub fn declare_local(&mut self, b: &mut FunctionBuilder, name: &str, val: Val, address_taken: bool) {
        if address_taken || self.address_taken.contains(name) {
            let slot = b.func.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                8,
                3,
            ));
            let addr = b.ins().stack_addr(types::I64, slot, 0);
            b.ins().store(MemFlags::trusted(), val, addr, 0);
            if let Some(scope) = self.scopes.last_mut() {
                scope.push(name.to_string());
            }
            self.vars.insert(name.to_string(), VarSlot::Stack(slot));
        } else {
            let var = b.declare_var(types::I64);
            b.def_var(var, val);
            if let Some(scope) = self.scopes.last_mut() {
                scope.push(name.to_string());
            }
            self.vars.insert(name.to_string(), VarSlot::Var(var));
        }
    }
    pub fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }
    pub fn pop_scope(&mut self) {
        if let Some(names) = self.scopes.pop() {
            for n in names {
                self.vars.remove(&n);
            }
        }
    }
}

pub fn const_val_to_expr(v: &ConstVal, span: &Span) -> Expr {
    let kind = match v {
        ConstVal::Int(i) => ExprKind::IntLit(*i),
        ConstVal::Float(f) => ExprKind::FloatLit(*f),
        ConstVal::Bool(b) => ExprKind::BoolLit(*b),
        ConstVal::Str(s) => ExprKind::StrLit(vec![StrPart::Text(s.clone())]),
        ConstVal::Vec(items) => {
            ExprKind::VecLit(items.iter().map(|i| const_val_to_expr(i, span)).collect())
        }
    };
    Expr::new(kind, span.clone())
}
