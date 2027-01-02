use crate::ast::*;
use crate::checker::{Checked, ConstVal, Resolved};
use crate::diag::{BResult, Diagnostic, Span};
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlags, TrapCode, UserFuncName};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::isa;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    LinuxX64,
    WindowsX64,
    Arm64,
}
impl Target {
    /// The target matching the machine this compiler runs on, so
    /// `bone run`/`bone build` default correctly on an ARM64 phone
    /// (Termux) as well as on x86_64 Linux.
    pub fn host() -> Target {
        if cfg!(target_arch = "aarch64") {
            Target::Arm64
        } else {
            Target::LinuxX64
        }
    }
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
    /// True unless --debug: Cranelift opt_level=speed + small-fn inlining.
    pub release: bool,
    /// Symbols whose bodies carry the call-depth guard (see
    /// compute_guarded). Closures are always guarded.
    pub guarded: HashSet<String>,
    /// Symbols in a direct-call cycle (never inlined).
    pub cyclic: HashSet<String>,
    /// (counter, multithreaded flag) data symbols for the inline
    /// single-threaded depth guard, declared on first use.
    pub depth_data: Option<(cranelift_module::DataId, cranelift_module::DataId)>,
    /// Set when any async fn / await / std.async call is emitted;
    /// the shared future helpers are then defined once at the end.
    pub needs_async: bool,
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
    let (guarded, cyclic) = compute_guarded(&checked);
    let mut cg = Codegen {
        module,
        checked,
        target,
        fn_ids: HashMap::new(),
        string_ids: HashMap::new(),
        closures: Vec::new(),
        closure_counter: 0,
        wrappers: Vec::new(),
        release,
        guarded,
        cyclic,
        depth_data: None,
        needs_async: false,
    };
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
    if cg.needs_async {
        cg.define_async_helpers()?;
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

    /// Writable data symbols for the inline depth guard, declared
    /// and zero-defined on first use.
    pub fn depth_globals(&mut self) -> BResult<(cranelift_module::DataId, cranelift_module::DataId)> {
        if let Some(ids) = self.depth_data {
            return Ok(ids);
        }
        let make = |cg: &mut Codegen, name: &str| -> BResult<cranelift_module::DataId> {
            let id = cg
                .module
                .declare_data(name, Linkage::Local, true, false)
                .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("data: {}", e)))?;
            let mut desc = DataDescription::new();
            desc.define(vec![0u8; 8].into_boxed_slice());
            desc.set_align(8);
            cg.module
                .define_data(id, &desc)
                .map_err(|e| Diagnostic::new(Span::dummy(), "E5003", format!("define data: {}", e)))?;
            Ok(id)
        };
        let counter = make(self, "bone_depth_counter")?;
        let flag = make(self, "bone_depth_multithreaded")?;
        self.depth_data = Some((counter, flag));
        Ok((counter, flag))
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
    /// Whether this body carries the call-depth guard.
    pub counted: bool,
    /// Proven integer intervals for locals (guard/let/loop facts).
    /// Used only to elide overflow/bounds checks that provably
    /// cannot fire; a missing fact always keeps the check.
    pub facts: Vec<Fact>,
    /// (index var, vec var) pairs proven `0 <= idx < vec.len()`
    /// for the enclosing range loop (vec length stable in body).
    pub vec_bounds: Vec<(String, String)>,
    /// Small-fn inlining nesting depth / fresh-name counter.
    pub inline_depth: usize,
    pub inline_counter: usize,
}

#[derive(Clone)]
pub struct Fact {
    pub name: String,
    pub lo: i128,
    pub hi: i128,
}

/// A proven inclusive integer interval.
#[derive(Clone, Copy, Debug)]
pub struct Interval {
    pub lo: i128,
    pub hi: i128,
}
impl Interval {
    pub fn new(lo: i128, hi: i128) -> Option<Interval> {
        if lo <= hi { Some(Interval { lo, hi }) } else { None }
    }
    pub fn fits_i64(&self) -> bool {
        self.lo >= i64::MIN as i128 && self.hi <= i64::MAX as i128
    }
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
    /// Call one of the shared async future helpers (defined once by
    /// define_async_helpers when needs_async is set).
    pub fn async_helper_call(&mut self, b: &mut FunctionBuilder, name: &str, args: &[Val]) -> BResult<Val> {
        self.cg.needs_async = true;
        let id = self.cg.declare(name, args.len(), Linkage::Local)?;
        let fref = self.cg.module.declare_func_in_func(id, b.func);
        let call = b.ins().call(fref, args);
        Ok(b.inst_results(call)[0])
    }
    pub fn string_ptr(&mut self, b: &mut FunctionBuilder, s: &str) -> BResult<Val> {
        let id = self.cg.string_data(s)?;
        let gv = self.cg.module.declare_data_in_func(id, b.func);
        Ok(b.ins().global_value(types::I64, gv))
    }
    /// Call-depth guard. Only guarded bodies pay for it (recursive
    /// cycles, closure/extern callers, very long static call chains;
    /// see compute_guarded): any unbounded call chain must repeat a
    /// guarded frame, so the limit still fires before the native
    /// stack runs out, while ordinary non-recursive calls are free.
    ///
    /// Fast path (single-threaded): an inline counter in a data
    /// symbol -- load/inc/store/cmp, no call, no atomics. Cranelift
    /// 0.128 has no stack-pointer intrinsic (no ArgumentPurpose or IR
    /// instruction exposes SP; `stack_addr` gives a frame address
    /// but there is no per-thread limit to compare it against
    /// without runtime help), and the freestanding runtime sets up
    /// no TLS (clone is called with tls=NULL), so an SP/TLS check is
    /// not available from codegen alone. The inline counter is the
    /// cheapest correct alternative: before the first thread.spawn
    /// (or extern call, which could spawn/call back) the counter is
    /// synced into the runtime's per-thread counter and a flag
    /// flips every later enter/exit to the runtime path, preserving
    /// exact per-thread semantics and the exit-101 panic.
    pub fn depth_enter(&mut self, b: &mut FunctionBuilder, span: &Span) -> BResult<()> {
        if !self.counted {
            return Ok(());
        }
        let (counter_id, flag_id) = self.cg.depth_globals()?;
        let flag_ptr = self.data_ptr(b, flag_id);
        let flag = b.ins().load(types::I64, MemFlags::trusted(), flag_ptr, 0);
        let rt_b = b.create_block();
        let inline_b = b.create_block();
        let merge = b.create_block();
        self.brif(b, flag, rt_b, inline_b);
        // inline single-threaded path
        b.switch_to_block(inline_b);
        b.seal_block(inline_b);
        self.terminated = false;
        let counter_ptr = self.data_ptr(b, counter_id);
        let cur = b.ins().load(types::I64, MemFlags::trusted(), counter_ptr, 0);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.ins().store(MemFlags::trusted(), next, counter_ptr, 0);
        let limit = self.const_i64(b, MAX_CALL_DEPTH);
        let over = self.icmp(b, cranelift_codegen::ir::condcodes::IntCC::SignedGreaterThan, next, limit);
        self.panic_if(b, over, "stack overflow: recursion too deep (call depth limit 10000)", span)?;
        b.ins().jump(merge, &[]);
        // runtime per-thread path (after first spawn/extern)
        b.switch_to_block(rt_b);
        b.seal_block(rt_b);
        self.terminated = false;
        let next = self.call_rt(b, "bone_rt_depth_enter", &[])?;
        let limit = self.const_i64(b, MAX_CALL_DEPTH);
        let over = self.icmp(b, cranelift_codegen::ir::condcodes::IntCC::SignedGreaterThan, next, limit);
        self.panic_if(b, over, "stack overflow: recursion too deep (call depth limit 10000)", span)?;
        b.ins().jump(merge, &[]);
        b.switch_to_block(merge);
        b.seal_block(merge);
        self.terminated = false;
        Ok(())
    }
    /// Must run before every return from a counted function/closure.
    pub fn depth_exit(&mut self, b: &mut FunctionBuilder) {
        if !self.counted {
            return;
        }
        let (counter_id, flag_id) = match self.cg.depth_globals() {
            Ok(ids) => ids,
            Err(_) => return,
        };
        let flag_ptr = self.data_ptr(b, flag_id);
        let flag = b.ins().load(types::I64, MemFlags::trusted(), flag_ptr, 0);
        let rt_b = b.create_block();
        let inline_b = b.create_block();
        let merge = b.create_block();
        self.brif(b, flag, rt_b, inline_b);
        b.switch_to_block(inline_b);
        b.seal_block(inline_b);
        self.terminated = false;
        let counter_ptr = self.data_ptr(b, counter_id);
        let cur = b.ins().load(types::I64, MemFlags::trusted(), counter_ptr, 0);
        let one = self.const_i64(b, 1);
        let next = b.ins().isub(cur, one);
        b.ins().store(MemFlags::trusted(), next, counter_ptr, 0);
        b.ins().jump(merge, &[]);
        b.switch_to_block(rt_b);
        b.seal_block(rt_b);
        self.terminated = false;
        let _ = self.call_rt(b, "bone_rt_depth_exit", &[]);
        b.ins().jump(merge, &[]);
        b.switch_to_block(merge);
        b.seal_block(merge);
        self.terminated = false;
    }
    /// Before the first thread.spawn / extern call: hand the inline
    /// counter over to the runtime per-thread counter (call
    /// depth_enter once per currently counted frame) and flip the
    /// flag so all later enter/exit pairs -- including the exits of
    /// frames entered inline -- use the runtime path. No-op once
    /// the flag is set (only the first spawn can race-free sync,
    /// because before it only one thread exists).
    pub fn depth_sync_multithreaded(&mut self, b: &mut FunctionBuilder) -> BResult<()> {
        let (counter_id, flag_id) = self.cg.depth_globals()?;
        let flag_ptr = self.data_ptr(b, flag_id);
        let flag = b.ins().load(types::I64, MemFlags::trusted(), flag_ptr, 0);
        let sync_b = b.create_block();
        let merge = b.create_block();
        self.brif(b, flag, merge, sync_b);
        b.switch_to_block(sync_b);
        b.seal_block(sync_b);
        self.terminated = false;
        let counter_ptr = self.data_ptr(b, counter_id);
        let depth = b.ins().load(types::I64, MemFlags::trusted(), counter_ptr, 0);
        let idx = b.declare_var(types::I64);
        let zero = self.const_i64(b, 0);
        b.def_var(idx, zero);
        let head = b.create_block();
        let body_b = b.create_block();
        let done = b.create_block();
        b.ins().jump(head, &[]);
        b.switch_to_block(head);
        self.terminated = false;
        let cur = b.use_var(idx);
        let cond = self.icmp(b, cranelift_codegen::ir::condcodes::IntCC::SignedLessThan, cur, depth);
        self.brif(b, cond, body_b, done);
        b.switch_to_block(body_b);
        b.seal_block(body_b);
        self.terminated = false;
        self.call_rt(b, "bone_rt_depth_enter", &[])?;
        let cur = b.use_var(idx);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(cur, one);
        b.def_var(idx, next);
        b.ins().jump(head, &[]);
        b.seal_block(head);
        b.switch_to_block(done);
        b.seal_block(done);
        self.terminated = false;
        let flag_ptr = self.data_ptr(b, flag_id);
        let one = self.const_i64(b, 1);
        b.ins().store(MemFlags::trusted(), one, flag_ptr, 0);
        b.ins().jump(merge, &[]);
        b.switch_to_block(merge);
        b.seal_block(merge);
        self.terminated = false;
        Ok(())
    }
    pub fn data_ptr(&mut self, b: &mut FunctionBuilder, id: cranelift_module::DataId) -> Val {
        let gv = self.cg.module.declare_data_in_func(id, b.func);
        b.ins().global_value(types::I64, gv)
    }
    pub fn panic(&mut self, b: &mut FunctionBuilder, msg: &str, span: &Span) -> BResult<()> {
        let m = self.string_ptr(b, msg)?;
        let f = self.string_ptr(b, &span.file)?;
        let line = self.const_i64(b, span.line as i64);
        let col = self.const_i64(b, span.col as i64);
        self.call_rt(b, "bone_rt_panic", &[m, f, line, col])?;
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
        // cond may be i8 (overflow flag: branch on it directly, which
        // is the add+jo shape) or i64 (icmp result widened): normalize
        // only the latter. trap_if is not used: it would lose the
        // panic message, file:line and exit code 101.
        let ty = b.func.dfg.value_type(cond);
        let cond8 = if ty == types::I8 {
            cond
        } else {
            let zero = b.ins().iconst(ty, 0);
            b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::NotEqual, cond, zero)
        };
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
        // A fresh binding shadows any proven facts about the old one.
        self.facts.retain(|f| f.name != name);
        self.vec_bounds.retain(|(i, v)| i != name && v != name);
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

// ---------------------------------------------------------------------
// Optimization analysis: which functions need the call-depth guard,
// proven integer intervals, and inline Vec access.
//
// Safety invariant: every elision below is proof-based. When the
// analysis cannot prove a check cannot fire, the check stays, with
// the same panic message and exit code 101 as before.
// ---------------------------------------------------------------------

/// Longest unguarded static call chain allowed before a function is
/// guarded anyway, so generated deep-but-acyclic call chains still
/// panic cleanly instead of overflowing the native stack.
const MAX_UNGUARDED_CHAIN: usize = 256;

/// Decide which function bodies carry the call-depth guard.
///
/// A body is guarded when it is part of a direct-call cycle
/// (recursion, direct or mutual), when it calls through a closure
/// value or an extern function (either can call back into Bone code
/// the static graph cannot see; closure bodies themselves are always
/// guarded, and a callback cycle must pass through one), or when
/// its longest static call chain is very long. Every unbounded call
/// chain repeats some function, and that function is in a cycle or
/// reaches one only through a guarded closure/extern caller, so
/// counted depth grows without bound exactly when real depth does.
pub fn compute_guarded(checked: &Checked) -> (HashSet<String>, HashSet<String>) {
    let bodies: Vec<&FnDecl> = checked.functions.iter().filter(|f| f.body.is_some()).collect();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (i, f) in bodies.iter().enumerate() {
        index.entry(f.mangled()).or_insert(i);
    }
    let n = bodies.len();
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut self_edge = vec![false; n];
    let mut indirect = vec![false; n]; // closure-value or extern call
    for (i, f) in bodies.iter().enumerate() {
        let mut targets: Vec<String> = Vec::new();
        let mut ind = false;
        for p in &f.params {
            if let Some(d) = &p.default {
                scan_expr_calls(d, checked, &mut targets, &mut ind);
            }
        }
        if let Some(body) = &f.body {
            scan_stmts_calls(body, checked, &mut targets, &mut ind);
        }
        indirect[i] = ind;
        for t in targets {
            if let Some(&j) = index.get(&t) {
                if j == i {
                    self_edge[i] = true;
                }
                if !edges[i].contains(&j) {
                    edges[i].push(j);
                }
            }
        }
    }
    // Kosaraju, iterative (call chains can be thousands deep).
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, es) in edges.iter().enumerate() {
        for &j in es {
            rev[j].push(i);
        }
    }
    let mut seen = vec![false; n];
    let mut order: Vec<usize> = Vec::with_capacity(n);
    for start in 0..n {
        if seen[start] {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        seen[start] = true;
        while let Some(&(v, ci)) = stack.last() {
            if ci < edges[v].len() {
                let w = edges[v][ci];
                stack.last_mut().unwrap().1 += 1;
                if !seen[w] {
                    seen[w] = true;
                    stack.push((w, 0));
                }
            } else {
                order.push(v);
                stack.pop();
            }
        }
    }
    let mut comp = vec![usize::MAX; n];
    let mut comp_size: Vec<usize> = Vec::new();
    for &start in order.iter().rev() {
        if comp[start] != usize::MAX {
            continue;
        }
        let cid = comp_size.len();
        let mut size = 0usize;
        let mut stack = vec![start];
        comp[start] = cid;
        while let Some(v) = stack.pop() {
            size += 1;
            for &w in &rev[v] {
                if comp[w] == usize::MAX {
                    comp[w] = cid;
                    stack.push(w);
                }
            }
        }
        comp_size.push(size);
    }
    // Longest chain (in edges) from each component to a leaf of the
    // condensed DAG, via Kahn topological order from the sinks.
    let nc = comp_size.len();
    let mut comp_edges: Vec<Vec<usize>> = vec![Vec::new(); nc];
    let mut indeg = vec![0usize; nc];
    for (i, es) in edges.iter().enumerate() {
        for &j in es {
            let (a, b) = (comp[i], comp[j]);
            if a != b && !comp_edges[a].contains(&b) {
                comp_edges[a].push(b);
                indeg[b] += 1;
            }
        }
    }
    let mut topo: Vec<usize> = Vec::with_capacity(nc);
    let mut queue: Vec<usize> = (0..nc).filter(|&c| indeg[c] == 0).collect();
    while let Some(c) = queue.pop() {
        topo.push(c);
        for &d in &comp_edges[c] {
            indeg[d] -= 1;
            if indeg[d] == 0 {
                queue.push(d);
            }
        }
    }
    let mut longest = vec![0usize; nc];
    for &c in topo.iter().rev() {
        for &d in &comp_edges[c] {
            longest[c] = longest[c].max(longest[d] + 1);
        }
    }
    let mut guarded = HashSet::new();
    let mut cyclic_set = HashSet::new();
    for (i, f) in bodies.iter().enumerate() {
        let cyclic = comp_size[comp[i]] > 1 || self_edge[i];
        if cyclic {
            cyclic_set.insert(f.mangled());
        }
        if cyclic || indirect[i] || longest[comp[i]] >= MAX_UNGUARDED_CHAIN {
            guarded.insert(f.mangled());
        }
    }
    (guarded, cyclic_set)
}

fn scan_stmts_calls(stmts: &[Stmt], checked: &Checked, targets: &mut Vec<String>, indirect: &mut bool) {
    for s in stmts {
        match &s.kind {
            StmtKind::Let { value, .. } => scan_expr_calls(value, checked, targets, indirect),
            StmtKind::LetElse { value, else_block, .. } => {
                scan_expr_calls(value, checked, targets, indirect);
                scan_stmts_calls(else_block, checked, targets, indirect);
            }
            StmtKind::Assign { target, value, .. } => {
                scan_expr_calls(target, checked, targets, indirect);
                scan_expr_calls(value, checked, targets, indirect);
            }
            StmtKind::If { cond, then, elifs, else_ } => {
                scan_expr_calls(cond, checked, targets, indirect);
                scan_stmts_calls(then, checked, targets, indirect);
                for (c, body) in elifs {
                    scan_expr_calls(c, checked, targets, indirect);
                    scan_stmts_calls(body, checked, targets, indirect);
                }
                if let Some(body) = else_ {
                    scan_stmts_calls(body, checked, targets, indirect);
                }
            }
            StmtKind::IfLet { value, then, else_, .. } => {
                scan_expr_calls(value, checked, targets, indirect);
                scan_stmts_calls(then, checked, targets, indirect);
                if let Some(body) = else_ {
                    scan_stmts_calls(body, checked, targets, indirect);
                }
            }
            StmtKind::While { cond, body, .. } => {
                scan_expr_calls(cond, checked, targets, indirect);
                scan_stmts_calls(body, checked, targets, indirect);
            }
            StmtKind::WhileLet { value, body, .. } => {
                scan_expr_calls(value, checked, targets, indirect);
                scan_stmts_calls(body, checked, targets, indirect);
            }
            StmtKind::For { iter, body, .. } => {
                scan_expr_calls(iter, checked, targets, indirect);
                scan_stmts_calls(body, checked, targets, indirect);
            }
            StmtKind::Loop { body, .. } | StmtKind::Unsafe(body) | StmtKind::Comptime(body) => {
                scan_stmts_calls(body, checked, targets, indirect)
            }
            StmtKind::Match { scrut, arms } => {
                scan_expr_calls(scrut, checked, targets, indirect);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        scan_expr_calls(g, checked, targets, indirect);
                    }
                    scan_stmts_calls(&arm.body, checked, targets, indirect);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => {
                scan_expr_calls(e, checked, targets, indirect)
            }
            _ => {}
        }
    }
}

fn scan_expr_calls(e: &Expr, checked: &Checked, targets: &mut Vec<String>, indirect: &mut bool) {
    match checked.ann.calls.get(&e.id) {
        Some(Resolved::Function(sym)) | Some(Resolved::Method(sym)) => targets.push(sym.clone()),
        Some(Resolved::ClosureCall) | Some(Resolved::Extern(_)) => *indirect = true,
        Some(Resolved::Builtin(canon)) if canon.starts_with("macro:") => {
            if let Some(expanded) = checked.ann.expansions.get(&e.id) {
                scan_expr_calls(expanded, checked, targets, indirect);
            }
        }
        _ => {}
    }
    match &e.kind {
        ExprKind::Binary(a, _, b) | ExprKind::Index(a, b) => {
            scan_expr_calls(a, checked, targets, indirect);
            scan_expr_calls(b, checked, targets, indirect);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::Try(a)
        | ExprKind::Ref(a, _)
        | ExprKind::Deref(a)
        | ExprKind::Cast(a, _)
        | ExprKind::Await(a) => scan_expr_calls(a, checked, targets, indirect),
        ExprKind::Call { callee, args } => {
            scan_expr_calls(callee, checked, targets, indirect);
            for a in args {
                scan_expr_calls(&a.value, checked, targets, indirect);
            }
        }
        ExprKind::Method { recv, args, .. } => {
            scan_expr_calls(recv, checked, targets, indirect);
            for a in args {
                scan_expr_calls(&a.value, checked, targets, indirect);
            }
        }
        ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
            for i in items {
                scan_expr_calls(i, checked, targets, indirect);
            }
        }
        ExprKind::MapLit(pairs) => {
            for (k, v) in pairs {
                scan_expr_calls(k, checked, targets, indirect);
                scan_expr_calls(v, checked, targets, indirect);
            }
        }
        ExprKind::StrLit(parts) => {
            for p in parts {
                if let StrPart::Expr(inner) = p {
                    scan_expr_calls(inner, checked, targets, indirect);
                }
            }
        }
        ExprKind::Ternary { value, cond, else_ } => {
            scan_expr_calls(value, checked, targets, indirect);
            scan_expr_calls(cond, checked, targets, indirect);
            scan_expr_calls(else_, checked, targets, indirect);
        }
        ExprKind::Range { lo, hi, .. } => {
            scan_expr_calls(lo, checked, targets, indirect);
            scan_expr_calls(hi, checked, targets, indirect);
        }
        ExprKind::MatchExpr { scrut, arms } => {
            scan_expr_calls(scrut, checked, targets, indirect);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    scan_expr_calls(g, checked, targets, indirect);
                }
                scan_stmts_calls(&arm.body, checked, targets, indirect);
            }
        }
        ExprKind::StructUpdate { fields, base, .. } => {
            for (_, v) in fields {
                scan_expr_calls(v, checked, targets, indirect);
            }
            scan_expr_calls(base, checked, targets, indirect);
        }
        // Closure bodies are guarded separately; calls inside them do
        // not make the enclosing function recursive.
        _ => {}
    }
}

/// If `e` is `v.len()` or `len(v)` for a plain local `v`, return v.
pub fn len_of_ident(e: &Expr, checked: &Checked) -> Option<String> {
    match &e.kind {
        ExprKind::Method { recv, name, args } if name == "len" && args.is_empty() => {
            if let ExprKind::Ident(v) = &recv.kind {
                return Some(v.clone());
            }
            None
        }
        ExprKind::Call { args, .. } if args.len() == 1 => {
            if let Some(Resolved::Builtin(canon)) = checked.ann.calls.get(&e.id) {
                if canon == "len" {
                    if let ExprKind::Ident(v) = &args[0].value.kind {
                        return Some(v.clone());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// True when nothing in `body` can change `name`'s Vec length or
/// rebind `name`: no push/pop/insert/remove/clear on it, no
/// assignment to it, no shadowing binding, and it is never passed
/// anywhere (a callee could mutate through the handle). Index reads
/// and writes, len/get and other read-only methods are fine. Used to
/// prove `v[i]` in bounds inside `for i in 0..v.len()`.
pub fn vec_len_stable(body: &[Stmt], name: &str) -> bool {
    fn pattern_binds(p: &Pattern, name: &str) -> bool {
        match &p.kind {
            PatternKind::Binding(n) => n == name,
            PatternKind::Tuple(ps) | PatternKind::Or(ps) => ps.iter().any(|p| pattern_binds(p, name)),
            PatternKind::Variant { bindings, .. } => bindings.iter().any(|p| pattern_binds(p, name)),
            _ => false,
        }
    }
    fn expr_ok(e: &Expr, name: &str) -> bool {
        match &e.kind {
            ExprKind::Ident(n) => n != name,
            ExprKind::Index(recv, idx) => {
                (matches!(&recv.kind, ExprKind::Ident(n) if n == name) || expr_ok(recv, name))
                    && expr_ok(idx, name)
            }
            ExprKind::Method { recv, name: method, args } => {
                if matches!(&recv.kind, ExprKind::Ident(n) if n == name) {
                    // length-changing methods are out; set/sort/reverse
                    // keep the length, the rest are read-only here.
                    if matches!(method.as_str(), "push" | "pop" | "insert" | "remove" | "clear") {
                        return false;
                    }
                    return args.iter().all(|a| expr_ok(&a.value, name));
                }
                expr_ok(recv, name) && args.iter().all(|a| expr_ok(&a.value, name))
            }
            ExprKind::Call { callee, args } => {
                // len(v) is a read; any other call receiving v could mutate it
                // (the Ident check in args catches that).
                expr_ok(callee, name) && args.iter().all(|a| expr_ok(&a.value, name))
            }
            ExprKind::Binary(a, _, b) => expr_ok(a, name) && expr_ok(b, name),
            ExprKind::Unary(_, a)
            | ExprKind::Field(a, _)
            | ExprKind::Try(a)
            | ExprKind::Ref(a, _)
            | ExprKind::Deref(a)
            | ExprKind::Cast(a, _)
            | ExprKind::Await(a) => expr_ok(a, name),
            ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
                items.iter().all(|i| expr_ok(i, name))
            }
            ExprKind::MapLit(pairs) => pairs.iter().all(|(k, v)| expr_ok(k, name) && expr_ok(v, name)),
            ExprKind::StrLit(parts) => parts.iter().all(|p| match p {
                StrPart::Text(_) => true,
                StrPart::Expr(inner) => expr_ok(inner, name),
            }),
            ExprKind::Ternary { value, cond, else_ } => {
                expr_ok(value, name) && expr_ok(cond, name) && expr_ok(else_, name)
            }
            ExprKind::Range { lo, hi, .. } => expr_ok(lo, name) && expr_ok(hi, name),
            ExprKind::MatchExpr { scrut, arms } => {
                expr_ok(scrut, name)
                    && arms.iter().all(|arm| {
                        !pattern_binds(&arm.pattern, name)
                            && arm.guard.as_ref().map(|g| expr_ok(g, name)).unwrap_or(true)
                            && stmts_ok(&arm.body, name)
                    })
            }
            ExprKind::Closure { params, body } => {
                // Capturing v could mutate it when called; a param
                // shadowing v makes the body unrelated but we stay
                // conservative unless v is shadowed and unused outside.
                if params.iter().any(|p| p.name.trim_start_matches("mut ") == name) {
                    true
                } else {
                    expr_ok(body, name)
                }
            }
            ExprKind::StructUpdate { fields, base, .. } => {
                expr_ok(base, name) && fields.iter().all(|(_, v)| expr_ok(v, name))
            }
            ExprKind::Comptime(stmts) => stmts_ok(stmts, name),
            _ => true,
        }
    }
    fn stmts_ok(stmts: &[Stmt], name: &str) -> bool {
        stmts.iter().all(|s| match &s.kind {
            StmtKind::Let { pattern, value, .. } => {
                !pattern_binds(pattern, name) && expr_ok(value, name)
            }
            StmtKind::LetElse { pattern, value, else_block } => {
                !pattern_binds(pattern, name) && expr_ok(value, name) && stmts_ok(else_block, name)
            }
            StmtKind::Assign { target, value, .. } => {
                if matches!(&target.kind, ExprKind::Ident(n) if n == name) {
                    return false;
                }
                expr_ok(target, name) && expr_ok(value, name)
            }
            StmtKind::If { cond, then, elifs, else_ } => {
                expr_ok(cond, name)
                    && stmts_ok(then, name)
                    && elifs.iter().all(|(c, b)| expr_ok(c, name) && stmts_ok(b, name))
                    && else_.as_ref().map(|b| stmts_ok(b, name)).unwrap_or(true)
            }
            StmtKind::IfLet { pattern, value, then, else_ } => {
                !pattern_binds(pattern, name)
                    && expr_ok(value, name)
                    && stmts_ok(then, name)
                    && else_.as_ref().map(|b| stmts_ok(b, name)).unwrap_or(true)
            }
            StmtKind::While { cond, body, .. } => expr_ok(cond, name) && stmts_ok(body, name),
            StmtKind::WhileLet { pattern, value, body, .. } => {
                !pattern_binds(pattern, name) && expr_ok(value, name) && stmts_ok(body, name)
            }
            StmtKind::For { pattern, iter, body, .. } => {
                !pattern_binds(pattern, name) && expr_ok(iter, name) && stmts_ok(body, name)
            }
            StmtKind::Loop { body, .. } | StmtKind::Unsafe(body) | StmtKind::Comptime(body) => {
                stmts_ok(body, name)
            }
            StmtKind::Match { scrut, arms } => {
                expr_ok(scrut, name)
                    && arms.iter().all(|arm| {
                        !pattern_binds(&arm.pattern, name)
                            && arm.guard.as_ref().map(|g| expr_ok(g, name)).unwrap_or(true)
                            && stmts_ok(&arm.body, name)
                    })
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => expr_ok(e, name),
            _ => true,
        })
    }
    stmts_ok(body, name)
}

impl<'a> FnGen<'a> {
    pub fn push_fact(&mut self, name: &str, lo: i128, hi: i128) {
        if lo <= hi && !self.address_taken.contains(name) {
            self.facts.push(Fact { name: name.to_string(), lo, hi });
        }
    }
    pub fn remove_facts(&mut self, name: &str) {
        self.facts.retain(|f| f.name != name);
        self.vec_bounds.retain(|(i, v)| i != name && v != name);
    }
    pub fn clear_facts(&mut self) {
        self.facts.clear();
        self.vec_bounds.clear();
    }

    /// Facts implied by `cond` being true (polarity=true) or false.
    pub fn cond_facts(&self, cond: &Expr, polarity: bool) -> Vec<Fact> {
        let mut out = Vec::new();
        self.cond_facts_into(cond, polarity, &mut out);
        out
    }
    fn cond_facts_into(&self, cond: &Expr, polarity: bool, out: &mut Vec<Fact>) {
        match &cond.kind {
            ExprKind::Unary(op, inner) if op == "!" => {
                self.cond_facts_into(inner, !polarity, out)
            }
            ExprKind::Binary(a, op, b) if op == "&&" && polarity => {
                self.cond_facts_into(a, true, out);
                self.cond_facts_into(b, true, out);
            }
            ExprKind::Binary(a, op, b) if op == "||" && !polarity => {
                self.cond_facts_into(a, false, out);
                self.cond_facts_into(b, false, out);
            }
            ExprKind::Binary(a, op, b)
                if matches!(op.as_str(), "<" | "<=" | ">" | ">=" | "==" | "!=") =>
            {
                // Normalize to `ident OP other` with the effective op
                // after applying polarity.
                fn neg(op: &str) -> &str { match op {
                    "<" => ">=",
                    "<=" => ">",
                    ">" => "<=",
                    ">=" => "<",
                    "==" => "!=",
                    _ => "==",
                } }
                fn flip(op: &str) -> &str { match op {
                    "<" => ">",
                    "<=" => ">=",
                    ">" => "<",
                    ">=" => "<=",
                    other => other,
                } }
                let (name, eff_op, other) = if let ExprKind::Ident(n) = &a.kind {
                    (n.clone(), if polarity { op.as_str() } else { neg(op) }, b.as_ref())
                } else if let ExprKind::Ident(n) = &b.kind {
                    let flipped = flip(op);
                    (n.clone(), if polarity { flipped } else { neg(flipped) }, a.as_ref())
                } else {
                    return;
                };
                if self.address_taken.contains(&name) {
                    return;
                }
                if let Some(iv) = self.interval(other) {
                    let (lo, hi) = match eff_op {
                        "<" => (i64::MIN as i128, iv.hi - 1),
                        "<=" => (i64::MIN as i128, iv.hi),
                        ">" => (iv.lo + 1, i64::MAX as i128),
                        ">=" => (iv.lo, i64::MAX as i128),
                        "==" if iv.lo == iv.hi => (iv.lo, iv.hi),
                        _ => return,
                    };
                    if lo <= hi {
                        out.push(Fact { name, lo, hi });
                    }
                }
            }
            _ => {}
        }
    }

    /// Proven interval for an integer expression, if any. Sound by
    /// construction: every case either is a literal/type bound, a
    /// recorded fact, or interval arithmetic over proven operands.
    pub fn interval(&self, e: &Expr) -> Option<Interval> {
        let iv = self.interval_inner(e);
        // Intersect with the static type bound when that is tighter
        // (Byte/Char/Bool/exact ints), and use it alone otherwise.
        let ty_bound = type_interval(&self.ty_of(e));
        match (iv, ty_bound) {
            (Some(a), Some(b)) => Interval::new(a.lo.max(b.lo), a.hi.min(b.hi)),
            (Some(a), None) => Some(a),
            (None, b) => b,
        }
    }

    fn interval_inner(&self, e: &Expr) -> Option<Interval> {
        match &e.kind {
            ExprKind::IntLit(v) => Interval::new(*v as i128, *v as i128),
            ExprKind::CharLit(c) => Interval::new(*c as i128, *c as i128),
            ExprKind::BoolLit(v) => Interval::new(*v as i128, *v as i128),
            ExprKind::Ident(name) => {
                if self.address_taken.contains(name) {
                    return None;
                }
                if let Some(ConstVal::Int(v)) = self.cg.checked.ann.consts.get(name) {
                    return Interval::new(*v as i128, *v as i128);
                }
                let mut lo = i64::MIN as i128;
                let mut hi = i64::MAX as i128;
                let mut any = false;
                for f in &self.facts {
                    if f.name == *name {
                        any = true;
                        lo = lo.max(f.lo);
                        hi = hi.min(f.hi);
                    }
                }
                if any {
                    Interval::new(lo, hi)
                } else {
                    None
                }
            }
            ExprKind::Unary(op, inner) if op == "-" => {
                let iv = self.interval(inner)?;
                Interval::new(-iv.hi, -iv.lo)
            }
            ExprKind::Binary(a, op, b) => {
                let (x, y) = (self.interval(a)?, self.interval(b)?);
                // Keep i128 products safe.
                const LIM: i128 = 1 << 62;
                if x.lo < -LIM || x.hi > LIM || y.lo < -LIM || y.hi > LIM {
                    return None;
                }
                match op.as_str() {
                    "+" => Interval::new(x.lo + y.lo, x.hi + y.hi),
                    "-" => Interval::new(x.lo - y.hi, x.hi - y.lo),
                    "*" => {
                        let ps = [x.lo * y.lo, x.lo * y.hi, x.hi * y.lo, x.hi * y.hi];
                        Interval::new(*ps.iter().min().unwrap(), *ps.iter().max().unwrap())
                    }
                    "%" if y.lo >= 1 => {
                        let m = y.hi - 1;
                        if x.lo >= 0 {
                            Interval::new(0, m)
                        } else {
                            Interval::new(-m, m)
                        }
                    }
                    "/" if y.lo >= 1 => {
                        // Truncating division; widen by 1 to stay sound
                        // for negative dividends.
                        Interval::new(x.lo / y.hi - 1, x.hi / y.lo + 1)
                    }
                    _ => None,
                }
            }
            ExprKind::Method { recv, name, args } if name == "len" && args.is_empty() => {
                match self.ty_of(recv) {
                    // Vec length is bounded by the allocator cap
                    // (allocations over 2^62 bytes panic, items are
                    // 8 bytes), so 2^59 is a safe ceiling.
                    Type::VecT(_) | Type::Slice(_) => Interval::new(0, 1 << 59),
                    Type::Array(_, n) => Interval::new(n as i128, n as i128),
                    _ => None,
                }
            }
            ExprKind::Call { args, .. } if args.len() == 1 => {
                match self.cg.checked.ann.calls.get(&e.id) {
                    Some(Resolved::Builtin(canon)) if canon == "len" => {
                        match self.ty_of(&args[0].value) {
                            Type::VecT(_) | Type::Slice(_) => Interval::new(0, 1 << 59),
                            Type::Array(_, n) => Interval::new(n as i128, n as i128),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            ExprKind::Cast(inner, target) => {
                // A successful cast lands in the target range (it
                // panics otherwise); intersect with the source proof.
                let bound = type_interval(target)?;
                match self.interval(inner) {
                    Some(iv) => Interval::new(iv.lo.max(bound.lo), iv.hi.min(bound.hi)),
                    None => Some(bound),
                }
            }
            ExprKind::Ternary { value, else_, .. } => {
                let (x, y) = (self.interval(value)?, self.interval(else_)?);
                Interval::new(x.lo.min(y.lo), x.hi.max(y.hi))
            }
            _ => None,
        }
    }

    /// True when `recv[idx]` is provably in bounds, so the bounds
    /// check (but not the load) can be skipped.
    pub fn index_proven(&self, recv: &Expr, idx: &Expr) -> bool {
        if let (ExprKind::Ident(v), ExprKind::Ident(i)) = (&recv.kind, &idx.kind) {
            if self.vec_bounds.iter().any(|(iv, vv)| iv == i && vv == v) {
                return true;
            }
        }
        if let Some(iv) = self.interval(idx) {
            let len = match (&recv.kind, self.ty_of(recv)) {
                (ExprKind::VecLit(items), _) => Some(items.len() as i128),
                (_, Type::Array(_, n)) => Some(n as i128),
                _ => None,
            };
            if let Some(len) = len {
                return iv.lo >= 0 && iv.hi < len;
            }
        }
        false
    }

    // ---- Inline Vec access -------------------------------------------
    // BoneVec header layout (runtime/bone_runtime.c): len@0, cap@8,
    // items@16, elements are i64 slots. The fast paths below are the
    // same operations the runtime performs; the slow paths call the
    // runtime so panic messages (index/length, exit 101) and growth
    // behavior are unchanged.

    pub fn vec_len_inline(&mut self, b: &mut FunctionBuilder, vec: Val) -> Val {
        // bone_rt_vec_len treats a null vec as empty; keep that.
        let zero = self.const_i64(b, 0);
        let is_null = self.icmp(b, cranelift_codegen::ir::condcodes::IntCC::Equal, vec, zero);
        let result = b.declare_var(types::I64);
        b.def_var(result, zero);
        let load_b = b.create_block();
        let end = b.create_block();
        self.brif(b, is_null, end, load_b);
        b.switch_to_block(load_b);
        b.seal_block(load_b);
        self.terminated = false;
        let len = b.ins().load(types::I64, MemFlags::trusted(), vec, 0);
        b.def_var(result, len);
        b.ins().jump(end, &[]);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        b.use_var(result)
    }

    fn vec_elem_addr(&mut self, b: &mut FunctionBuilder, vec: Val, idx: Val) -> Val {
        let items = b.ins().load(types::I64, MemFlags::trusted(), vec, 16);
        let three = self.const_i64(b, 3);
        let off = b.ins().ishl(idx, three);
        b.ins().iadd(items, off)
    }

    /// (file, line, col) values for *_loc runtime calls, so index
    /// panics carry the source location.
    pub fn loc_vals(&mut self, b: &mut FunctionBuilder, span: &Span) -> BResult<(Val, Val, Val)> {
        let file = self.string_ptr(b, &span.file)?;
        let line = self.const_i64(b, span.line as i64);
        let col = self.const_i64(b, span.col as i64);
        Ok((file, line, col))
    }

    pub fn vec_get_inline(&mut self, b: &mut FunctionBuilder, vec: Val, idx: Val, proven: bool) -> BResult<Val> {
        self.vec_get_inline_loc(b, vec, idx, proven, None)
    }

    pub fn vec_get_inline_loc(&mut self, b: &mut FunctionBuilder, vec: Val, idx: Val, proven: bool, span: Option<&Span>) -> BResult<Val> {
        if proven {
            let addr = self.vec_elem_addr(b, vec, idx);
            return Ok(b.ins().load(types::I64, MemFlags::trusted(), addr, 0));
        }
        let len = b.ins().load(types::I64, MemFlags::trusted(), vec, 0);
        // Unsigned compare covers negative indices too.
        let oob = b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::UnsignedGreaterThanOrEqual, idx, len);
        let result = b.declare_var(types::I64);
        let slow_b = b.create_block();
        let fast_b = b.create_block();
        let end = b.create_block();
        b.ins().brif(oob, slow_b, &[], fast_b, &[]);
        b.switch_to_block(fast_b);
        b.seal_block(fast_b);
        self.terminated = false;
        let addr = self.vec_elem_addr(b, vec, idx);
        let val = b.ins().load(types::I64, MemFlags::trusted(), addr, 0);
        b.def_var(result, val);
        b.ins().jump(end, &[]);
        b.switch_to_block(slow_b);
        b.seal_block(slow_b);
        self.terminated = false;
        // Panics in the runtime with the exact index/length message
        // (plus source location when the caller knows it).
        let val = match span {
            Some(span) => {
                let (file, line, col) = self.loc_vals(b, span)?;
                self.call_rt(b, "bone_rt_vec_get_loc", &[vec, idx, file, line, col])?
            }
            None => self.call_rt(b, "bone_rt_vec_get", &[vec, idx])?,
        };
        b.def_var(result, val);
        b.ins().jump(end, &[]);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(b.use_var(result))
    }

    pub fn vec_set_inline(&mut self, b: &mut FunctionBuilder, vec: Val, idx: Val, val: Val, proven: bool) -> BResult<()> {
        self.vec_set_inline_loc(b, vec, idx, val, proven, None)
    }

    pub fn vec_set_inline_loc(&mut self, b: &mut FunctionBuilder, vec: Val, idx: Val, val: Val, proven: bool, span: Option<&Span>) -> BResult<()> {
        if proven {
            let addr = self.vec_elem_addr(b, vec, idx);
            b.ins().store(MemFlags::trusted(), val, addr, 0);
            return Ok(());
        }
        let len = b.ins().load(types::I64, MemFlags::trusted(), vec, 0);
        let oob = b.ins().icmp(cranelift_codegen::ir::condcodes::IntCC::UnsignedGreaterThanOrEqual, idx, len);
        let slow_b = b.create_block();
        let fast_b = b.create_block();
        let end = b.create_block();
        b.ins().brif(oob, slow_b, &[], fast_b, &[]);
        b.switch_to_block(fast_b);
        b.seal_block(fast_b);
        self.terminated = false;
        let addr = self.vec_elem_addr(b, vec, idx);
        b.ins().store(MemFlags::trusted(), val, addr, 0);
        b.ins().jump(end, &[]);
        b.switch_to_block(slow_b);
        b.seal_block(slow_b);
        self.terminated = false;
        match span {
            Some(span) => {
                let (file, line, col) = self.loc_vals(b, span)?;
                self.call_rt(b, "bone_rt_vec_set_loc", &[vec, idx, val, file, line, col])?;
            }
            None => {
                self.call_rt(b, "bone_rt_vec_set", &[vec, idx, val])?;
            }
        }
        b.ins().jump(end, &[]);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(())
    }

    /// Inline push fast path: store into spare capacity, call the
    /// runtime only to grow.
    pub fn vec_push_inline(&mut self, b: &mut FunctionBuilder, vec: Val, val: Val) -> BResult<()> {
        let len = b.ins().load(types::I64, MemFlags::trusted(), vec, 0);
        let cap = b.ins().load(types::I64, MemFlags::trusted(), vec, 8);
        let full = b.ins().icmp(
            cranelift_codegen::ir::condcodes::IntCC::SignedGreaterThanOrEqual,
            len,
            cap,
        );
        let slow_b = b.create_block();
        let fast_b = b.create_block();
        let end = b.create_block();
        b.ins().brif(full, slow_b, &[], fast_b, &[]);
        b.switch_to_block(fast_b);
        b.seal_block(fast_b);
        self.terminated = false;
        let addr = self.vec_elem_addr(b, vec, len);
        b.ins().store(MemFlags::trusted(), val, addr, 0);
        let one = self.const_i64(b, 1);
        let next = b.ins().iadd(len, one);
        b.ins().store(MemFlags::trusted(), next, vec, 0);
        b.ins().jump(end, &[]);
        b.switch_to_block(slow_b);
        b.seal_block(slow_b);
        self.terminated = false;
        self.call_rt(b, "bone_rt_vec_push", &[vec, val])?;
        b.ins().jump(end, &[]);
        b.switch_to_block(end);
        b.seal_block(end);
        self.terminated = false;
        Ok(())
    }
}

/// Static interval for small integer types, if any.
pub fn type_interval(ty: &Type) -> Option<Interval> {
    match ty {
        Type::Bool => Interval::new(0, 1),
        Type::Byte => Interval::new(0, 255),
        Type::Char => Interval::new(0, 0x10FFFF),
        Type::Exact(name) => match name.as_str() {
            "I8" => Interval::new(-128, 127),
            "I16" => Interval::new(-32768, 32767),
            "I32" => Interval::new(i32::MIN as i128, i32::MAX as i128),
            "U8" => Interval::new(0, 255),
            "U16" => Interval::new(0, 65535),
            "U32" => Interval::new(0, u32::MAX as i128),
            _ => None,
        },
        _ => None,
    }
}

/// Locals assigned anywhere in a statement list (not descending
/// into closure bodies: captures are by value, so assignments
/// there touch the closure's copies). Also reports whether the
/// body writes through a pointer or uses asm, which can alias
/// anything.
pub fn assigned_in_body(body: &[Stmt]) -> (HashSet<String>, bool) {
    fn expr_scan(e: &Expr, out: &mut HashSet<String>, aliasing: &mut bool) {
        match &e.kind {
            ExprKind::Asm(_) => *aliasing = true,
            ExprKind::Binary(a, _, b) | ExprKind::Index(a, b) => {
                expr_scan(a, out, aliasing);
                expr_scan(b, out, aliasing);
            }
            ExprKind::Unary(_, a)
            | ExprKind::Field(a, _)
            | ExprKind::Try(a)
            | ExprKind::Ref(a, _)
            | ExprKind::Deref(a)
            | ExprKind::Cast(a, _) => expr_scan(a, out, aliasing),
            ExprKind::Call { callee, args } => {
                expr_scan(callee, out, aliasing);
                for a in args {
                    expr_scan(&a.value, out, aliasing);
                }
            }
            ExprKind::Method { recv, args, .. } => {
                expr_scan(recv, out, aliasing);
                for a in args {
                    expr_scan(&a.value, out, aliasing);
                }
            }
            ExprKind::VecLit(items) | ExprKind::TupleLit(items) => {
                for i in items {
                    expr_scan(i, out, aliasing);
                }
            }
            ExprKind::MapLit(pairs) => {
                for (k, v) in pairs {
                    expr_scan(k, out, aliasing);
                    expr_scan(v, out, aliasing);
                }
            }
            ExprKind::StrLit(parts) => {
                for p in parts {
                    if let StrPart::Expr(inner) = p {
                        expr_scan(inner, out, aliasing);
                    }
                }
            }
            ExprKind::Ternary { value, cond, else_ } => {
                expr_scan(value, out, aliasing);
                expr_scan(cond, out, aliasing);
                expr_scan(else_, out, aliasing);
            }
            ExprKind::Range { lo, hi, .. } => {
                expr_scan(lo, out, aliasing);
                expr_scan(hi, out, aliasing);
            }
            ExprKind::MatchExpr { scrut, arms } => {
                expr_scan(scrut, out, aliasing);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        expr_scan(g, out, aliasing);
                    }
                    stmt_scan(&arm.body, out, aliasing);
                }
            }
            ExprKind::StructUpdate { fields, base, .. } => {
                for (_, v) in fields {
                    expr_scan(v, out, aliasing);
                }
                expr_scan(base, out, aliasing);
            }
            ExprKind::Comptime(stmts) => stmt_scan(stmts, out, aliasing),
            _ => {}
        }
    }
    fn stmt_scan(stmts: &[Stmt], out: &mut HashSet<String>, aliasing: &mut bool) {
        for s in stmts {
            match &s.kind {
                StmtKind::Let { value, .. } => expr_scan(value, out, aliasing),
                StmtKind::LetElse { value, else_block, .. } => {
                    expr_scan(value, out, aliasing);
                    stmt_scan(else_block, out, aliasing);
                }
                StmtKind::Assign { target, value, .. } => {
                    match &target.kind {
                        ExprKind::Ident(name) => {
                            out.insert(name.clone());
                        }
                        ExprKind::Deref(_) => *aliasing = true,
                        _ => {}
                    }
                    expr_scan(target, out, aliasing);
                    expr_scan(value, out, aliasing);
                }
                StmtKind::If { cond, then, elifs, else_ } => {
                    expr_scan(cond, out, aliasing);
                    stmt_scan(then, out, aliasing);
                    for (c, body) in elifs {
                        expr_scan(c, out, aliasing);
                        stmt_scan(body, out, aliasing);
                    }
                    if let Some(body) = else_ {
                        stmt_scan(body, out, aliasing);
                    }
                }
                StmtKind::IfLet { value, then, else_, .. } => {
                    expr_scan(value, out, aliasing);
                    stmt_scan(then, out, aliasing);
                    if let Some(body) = else_ {
                        stmt_scan(body, out, aliasing);
                    }
                }
                StmtKind::While { cond, body, .. } => {
                    expr_scan(cond, out, aliasing);
                    stmt_scan(body, out, aliasing);
                }
                StmtKind::WhileLet { value, body, .. } => {
                    expr_scan(value, out, aliasing);
                    stmt_scan(body, out, aliasing);
                }
                StmtKind::For { iter, body, .. } => {
                    expr_scan(iter, out, aliasing);
                    stmt_scan(body, out, aliasing);
                }
                StmtKind::Loop { body, .. } | StmtKind::Unsafe(body) | StmtKind::Comptime(body) => {
                    stmt_scan(body, out, aliasing)
                }
                StmtKind::Match { scrut, arms } => {
                    expr_scan(scrut, out, aliasing);
                    for arm in arms {
                        if let Some(g) = &arm.guard {
                            expr_scan(g, out, aliasing);
                        }
                        stmt_scan(&arm.body, out, aliasing);
                    }
                }
                StmtKind::Return(Some(e)) | StmtKind::Expr(e) => expr_scan(e, out, aliasing),
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    let mut aliasing = false;
    stmt_scan(body, &mut out, &mut aliasing);
    (out, aliasing)
}

impl<'a> FnGen<'a> {
    /// Entering a loop body: facts about locals assigned in the
    /// body are invalid from the second iteration on, even for
    /// uses textually before the assignment, so drop them now.
    /// Vec-bound facts survive only if the body cannot change that
    /// vec's length or the index. Facts established by the loop
    /// itself (condition/induction) are pushed after this call.
    pub fn invalidate_loop_facts(&mut self, body: &[Stmt]) {
        let (assigned, aliasing) = assigned_in_body(body);
        if aliasing {
            self.clear_facts();
            return;
        }
        self.facts.retain(|f| !assigned.contains(&f.name));
        let bounds = std::mem::take(&mut self.vec_bounds);
        self.vec_bounds = bounds
            .into_iter()
            .filter(|(idx, vec)| !assigned.contains(idx) && vec_len_stable(body, vec))
            .collect();
    }
}
