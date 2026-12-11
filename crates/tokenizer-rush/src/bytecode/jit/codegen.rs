//! Cranelift IR code generator for analyzed Rush JIT programs.

use super::analyze::{
    JitFuncPlan, JitProgramPlan, JitStructInfo, JitType, PipelineStageKind, ResolvedCall,
    is_safe_int_f64,
};
use super::{
    ERR_CANCELLED, ERR_CLAMP_BOUNDS, ERR_DIV_ZERO, ERR_FUEL, ERR_INT_OVERFLOW, ERR_INT_RANGE,
    ERR_MATH_NON_FINITE, ERR_NON_FINITE, ERR_RANGE_ADVANCE, ERR_REGION_BUDGET, ERR_SHIFT,
    ERR_STACK_OVERFLOW, ERR_VEC_NON_FINITE, JitCtx, JitProgram, JitReturnType,
};
use crate::bytecode::opcode::Opcode;
use crate::{Builtin, Value};
use cranelift_codegen::Context;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    AbiParam, Block, BlockArg, FuncRef, InstBuilder, MemFlagsData, Signature, Type,
    Value as IrValue, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};
use std::collections::{HashMap, HashSet};
use themoretheless_tokenizer_core::Span;

struct RuntimeImports {
    fmod: FuncId,
    sin: FuncId,
    cos: FuncId,
    powf: FuncId,
    powi: FuncId,
    range_bounds: FuncId,
    coerce_f64_to_i64: FuncId,
    int_f64_eq: FuncId,
    int_f64_cmp: FuncId,
    alloc_cells: FuncId,
}

#[derive(Clone)]
struct RuntimeFuncRefs {
    fmod: FuncRef,
    sin: FuncRef,
    cos: FuncRef,
    powf: FuncRef,
    powi: FuncRef,
    range_bounds: FuncRef,
    coerce_f64_to_i64: FuncRef,
    int_f64_eq: FuncRef,
    int_f64_cmp: FuncRef,
    alloc_cells: FuncRef,
}

pub(crate) fn compile_plan(plan: &JitProgramPlan) -> Option<JitProgram> {
    let mut jit_builder = JITBuilder::with_flags(
        &[("opt_level", "speed")],
        cranelift_module::default_libcall_names(),
    )
    .ok()?;
    jit_builder.symbol("rush_jit_fmod", super::rush_jit_fmod as *const u8);
    jit_builder.symbol("rush_jit_sin", super::rush_jit_sin as *const u8);
    jit_builder.symbol("rush_jit_cos", super::rush_jit_cos as *const u8);
    jit_builder.symbol("rush_jit_powf", super::rush_jit_powf as *const u8);
    jit_builder.symbol("rush_jit_powi", super::rush_jit_powi as *const u8);
    jit_builder.symbol(
        "rush_jit_range_bounds",
        super::rush_jit_range_bounds as *const u8,
    );
    jit_builder.symbol(
        "rush_jit_coerce_f64_to_i64",
        super::rush_jit_coerce_f64_to_i64 as *const u8,
    );
    jit_builder.symbol(
        "rush_jit_int_f64_eq",
        super::rush_jit_int_f64_eq as *const u8,
    );
    jit_builder.symbol(
        "rush_jit_int_f64_cmp",
        super::rush_jit_int_f64_cmp as *const u8,
    );
    jit_builder.symbol(
        "rush_jit_alloc_cells",
        super::rush_jit_alloc_cells as *const u8,
    );

    let mut module = JITModule::new(jit_builder);
    let ptr_ty = module.target_config().pointer_type();
    let call_conv = module.isa().default_call_conv();

    let imports = declare_runtime_imports(&mut module, ptr_ty)?;

    let mut func_ids = Vec::with_capacity(plan.functions.len());
    for (idx, fplan) in plan.functions.iter().enumerate() {
        let sig = build_fn_signature(fplan, ptr_ty, call_conv);
        let name = format!("rush_jit_fn_{idx}");
        let id = module.declare_function(&name, Linkage::Local, &sig).ok()?;
        func_ids.push(id);
    }

    let mut entry_sig = Signature::new(call_conv);
    entry_sig.params.push(AbiParam::new(ptr_ty));
    entry_sig.returns.push(AbiParam::new(types::I64));
    let entry_wrapper_id = module
        .declare_function("rush_jit_entry_wrapper", Linkage::Export, &entry_sig)
        .ok()?;

    let mut ctx = module.make_context();
    let mut fb_ctx = FunctionBuilderContext::new();

    for (idx, fplan) in plan.functions.iter().enumerate() {
        ctx.clear();
        ctx.func.signature = build_fn_signature(fplan, ptr_ty, call_conv);
        compile_function(
            &mut module,
            &mut ctx,
            &mut fb_ctx,
            fplan,
            plan,
            &func_ids,
            &imports,
            ptr_ty,
        )?;
        module.define_function(func_ids[idx], &mut ctx).ok()?;
    }

    // Compile top-level C-ABI wrapper `(ctx: *mut JitCtx) -> u64`.
    let entry_plan = &plan.functions[plan.entry_id];
    let return_type = match entry_plan.return_type {
        JitType::Int => JitReturnType::Int,
        JitType::Float => JitReturnType::Float,
        JitType::Bool => JitReturnType::Bool,
        JitType::Null => JitReturnType::Null,
        JitType::Vec(d) => JitReturnType::Vec(d),
        _ => return None,
    };
    let entry_config = module.target_config();
    ctx.clear();
    ctx.func.signature = entry_sig;
    compile_entry_wrapper(
        &mut module,
        &mut ctx,
        &mut fb_ctx,
        func_ids[plan.entry_id],
        return_type,
        ptr_ty,
        entry_config,
    )?;
    module.define_function(entry_wrapper_id, &mut ctx).ok()?;

    module.finalize_definitions().ok()?;
    let entry_ptr = module.get_finalized_function(entry_wrapper_id);

    Some(JitProgram {
        _module: module,
        entry_ptr,
        return_type,
    })
}

fn declare_runtime_imports(module: &mut JITModule, ptr_ty: Type) -> Option<RuntimeImports> {
    let call_conv = module.isa().default_call_conv();

    let mut sig_f64_f64_f64 = Signature::new(call_conv);
    sig_f64_f64_f64.params.push(AbiParam::new(types::F64));
    sig_f64_f64_f64.params.push(AbiParam::new(types::F64));
    sig_f64_f64_f64.returns.push(AbiParam::new(types::F64));
    let fmod = module
        .declare_function("rush_jit_fmod", Linkage::Import, &sig_f64_f64_f64)
        .ok()?;
    let powf = module
        .declare_function("rush_jit_powf", Linkage::Import, &sig_f64_f64_f64)
        .ok()?;

    let mut sig_f64_f64 = Signature::new(call_conv);
    sig_f64_f64.params.push(AbiParam::new(types::F64));
    sig_f64_f64.returns.push(AbiParam::new(types::F64));
    let sin = module
        .declare_function("rush_jit_sin", Linkage::Import, &sig_f64_f64)
        .ok()?;
    let cos = module
        .declare_function("rush_jit_cos", Linkage::Import, &sig_f64_f64)
        .ok()?;

    let mut sig_powi = Signature::new(call_conv);
    sig_powi.params.push(AbiParam::new(ptr_ty));
    sig_powi.params.push(AbiParam::new(types::I64));
    sig_powi.params.push(AbiParam::new(types::I64));
    sig_powi.params.push(AbiParam::new(types::I32));
    sig_powi.params.push(AbiParam::new(types::I32));
    sig_powi.returns.push(AbiParam::new(types::I64));
    let powi = module
        .declare_function("rush_jit_powi", Linkage::Import, &sig_powi)
        .ok()?;

    let mut sig_range = Signature::new(call_conv);
    sig_range.params.push(AbiParam::new(ptr_ty));
    sig_range.params.push(AbiParam::new(types::F64));
    sig_range.params.push(AbiParam::new(types::F64));
    sig_range.params.push(AbiParam::new(types::F64));
    sig_range.params.push(AbiParam::new(types::I8));
    sig_range.params.push(AbiParam::new(ptr_ty));
    sig_range.params.push(AbiParam::new(types::I32));
    sig_range.params.push(AbiParam::new(types::I32));
    sig_range.returns.push(AbiParam::new(types::I8));
    let range_bounds = module
        .declare_function("rush_jit_range_bounds", Linkage::Import, &sig_range)
        .ok()?;

    let mut sig_coerce = Signature::new(call_conv);
    sig_coerce.params.push(AbiParam::new(ptr_ty));
    sig_coerce.params.push(AbiParam::new(types::F64));
    sig_coerce.params.push(AbiParam::new(types::I32));
    sig_coerce.params.push(AbiParam::new(types::I32));
    sig_coerce.returns.push(AbiParam::new(types::I64));
    let coerce_f64_to_i64 = module
        .declare_function("rush_jit_coerce_f64_to_i64", Linkage::Import, &sig_coerce)
        .ok()?;

    let mut sig_ieq = Signature::new(call_conv);
    sig_ieq.params.push(AbiParam::new(types::I64));
    sig_ieq.params.push(AbiParam::new(types::F64));
    sig_ieq.returns.push(AbiParam::new(types::I8));
    let int_f64_eq = module
        .declare_function("rush_jit_int_f64_eq", Linkage::Import, &sig_ieq)
        .ok()?;
    let int_f64_cmp = module
        .declare_function("rush_jit_int_f64_cmp", Linkage::Import, &sig_ieq)
        .ok()?;

    let mut sig_alloc = Signature::new(call_conv);
    sig_alloc.params.push(AbiParam::new(ptr_ty));
    sig_alloc.params.push(AbiParam::new(ptr_ty));
    sig_alloc.returns.push(AbiParam::new(ptr_ty));
    let alloc_cells = module
        .declare_function("rush_jit_alloc_cells", Linkage::Import, &sig_alloc)
        .ok()?;

    Some(RuntimeImports {
        fmod,
        sin,
        cos,
        powf,
        powi,
        range_bounds,
        coerce_f64_to_i64,
        int_f64_eq,
        int_f64_cmp,
        alloc_cells,
    })
}

fn flatten_ir_types(ty: &JitType, structs: &[JitStructInfo], ptr_ty: Type) -> Vec<Type> {
    match ty {
        JitType::Int | JitType::Null => vec![types::I64],
        JitType::Float => vec![types::F64],
        JitType::Bool => vec![types::I8],
        JitType::Closure { .. } => vec![ptr_ty],
        JitType::Vec(dim) => vec![types::F64; *dim as usize],
        JitType::Struct(idx) => {
            let sinfo = &structs[*idx as usize];
            let mut out = Vec::with_capacity(sinfo.total_slots);
            for fty in &sinfo.field_types {
                out.extend(flatten_ir_types(fty, structs, ptr_ty));
            }
            out
        }
        JitType::Range => vec![types::F64; 3],
        JitType::Pipeline(stages) => {
            let mut out = vec![types::F64; 3];
            out.extend(std::iter::repeat_n(ptr_ty, stages.len()));
            out
        }
        JitType::Arena { .. }
        | JitType::ConstStr(_)
        | JitType::Builtin(_)
        | JitType::PendingLocal(_) => Vec::new(),
    }
}

fn build_fn_signature(
    plan: &JitFuncPlan,
    ptr_ty: Type,
    call_conv: cranelift_codegen::isa::CallConv,
) -> Signature {
    let mut sig = Signature::new(call_conv);
    sig.params.push(AbiParam::new(ptr_ty)); // ctx: *mut JitCtx
    sig.params.push(AbiParam::new(ptr_ty)); // env: *mut u64
    for arg_ty in &plan.arg_types {
        for ir_ty in flatten_ir_types(arg_ty, &plan.structs, ptr_ty) {
            sig.params.push(AbiParam::new(ir_ty));
        }
    }
    for ir_ty in flatten_ir_types(&plan.return_type, &plan.structs, ptr_ty) {
        sig.returns.push(AbiParam::new(ir_ty));
    }
    sig
}

fn compile_entry_wrapper(
    module: &mut JITModule,
    ctx: &mut Context,
    fb_ctx: &mut FunctionBuilderContext,
    entry_func_id: FuncId,
    return_type: JitReturnType,
    ptr_ty: Type,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Option<()> {
    let mut builder = FunctionBuilder::new(&mut ctx.func, fb_ctx);
    let block = builder.create_block();
    builder.append_block_params_for_function_params(block);
    builder.switch_to_block(block);
    builder.seal_block(block);

    let ctx_ptr = builder.block_params(block)[0];
    let null_env = builder.ins().iconst(ptr_ty, 0);
    let callee = module.declare_func_in_func(entry_func_id, builder.func);
    let call = builder.ins().call(callee, &[ctx_ptr, null_env]);
    let results = builder.inst_results(call).to_vec();

    let ret_val = match return_type {
        JitReturnType::Int => results[0],
        JitReturnType::Float => builder
            .ins()
            .bitcast(types::I64, MemFlagsData::new(), results[0]),
        JitReturnType::Bool => builder.ins().uextend(types::I64, results[0]),
        JitReturnType::Null => builder.ins().iconst(types::I64, 0),
        JitReturnType::Vec(dim) => {
            let err_code = builder.ins().load(
                types::I32,
                MemFlagsData::trusted(),
                ctx_ptr,
                std::mem::offset_of!(JitCtx, error_code) as i32,
            );
            let ok_blk = builder.create_block();
            let err_blk = builder.create_block();
            builder.ins().brif(err_code, err_blk, &[], ok_blk, &[]);
            builder.switch_to_block(ok_blk);
            let base = std::mem::offset_of!(JitCtx, out_vec) as i32;
            for (lane, &v) in results.iter().take(dim as usize).enumerate() {
                builder.ins().store(
                    MemFlagsData::trusted(),
                    v,
                    ctx_ptr,
                    base + (lane as i32) * 8,
                );
            }
            let zero = builder.ins().iconst(types::I64, 0);
            builder.ins().return_(&[zero]);
            builder.switch_to_block(err_blk);
            let zero2 = builder.ins().iconst(types::I64, 0);
            builder.ins().return_(&[zero2]);
            builder.seal_all_blocks();
            builder.finalize(frontend_config);
            return Some(());
        }
    };
    builder.ins().return_(&[ret_val]);
    builder.seal_all_blocks();
    builder.finalize(frontend_config);
    Some(())
}

struct FnCodegen<'a, 'b> {
    builder: FunctionBuilder<'a>,
    plan: &'b JitFuncPlan,
    prog_plan: &'b JitProgramPlan,
    func_refs: Vec<FuncRef>,
    rt: RuntimeFuncRefs,
    ptr_ty: Type,
    ctx_ptr: IrValue,
    env_ptr: IrValue,
    blocks: HashMap<usize, Block>,
    loop_headers: HashSet<usize>,
    captured_cell_vars: HashMap<u32, Variable>,
    local_vars: HashMap<(u32, usize, Type), Variable>,
    trap_block: Block,
    err_exit: Block,
    tail_entry_block: Block,
    ret_ir_types: Vec<Type>,
    range_tmp_slot: cranelift_codegen::ir::StackSlot,
}

#[allow(clippy::too_many_arguments)]
fn compile_function(
    module: &mut JITModule,
    ctx: &mut Context,
    fb_ctx: &mut FunctionBuilderContext,
    fplan: &JitFuncPlan,
    prog_plan: &JitProgramPlan,
    func_ids: &[FuncId],
    imports: &RuntimeImports,
    ptr_ty: Type,
) -> Option<()> {
    let frontend_config = module.target_config();
    let mut builder = FunctionBuilder::new(&mut ctx.func, fb_ctx);
    let func_refs: Vec<FuncRef> = func_ids
        .iter()
        .map(|&id| module.declare_func_in_func(id, builder.func))
        .collect();
    let rt = RuntimeFuncRefs {
        fmod: module.declare_func_in_func(imports.fmod, builder.func),
        sin: module.declare_func_in_func(imports.sin, builder.func),
        cos: module.declare_func_in_func(imports.cos, builder.func),
        powf: module.declare_func_in_func(imports.powf, builder.func),
        powi: module.declare_func_in_func(imports.powi, builder.func),
        range_bounds: module.declare_func_in_func(imports.range_bounds, builder.func),
        coerce_f64_to_i64: module.declare_func_in_func(imports.coerce_f64_to_i64, builder.func),
        int_f64_eq: module.declare_func_in_func(imports.int_f64_eq, builder.func),
        int_f64_cmp: module.declare_func_in_func(imports.int_f64_cmp, builder.func),
        alloc_cells: module.declare_func_in_func(imports.alloc_cells, builder.func),
    };

    let ret_ir_types = flatten_ir_types(&fplan.return_type, &fplan.structs, ptr_ty);
    let range_tmp_slot =
        builder.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
            8,
            3,
        ));

    let entry_block = builder.create_block();
    builder.append_block_params_for_function_params(entry_block);

    let trap_block = builder.create_block();
    builder.append_block_param(trap_block, types::I32);
    builder.append_block_param(trap_block, types::I32);
    builder.append_block_param(trap_block, types::I32);

    let err_exit = builder.create_block();

    // Identify loop headers (targets of backward jumps and ForRangeStep).
    let mut loop_headers = HashSet::new();
    for (pc, op) in fplan.func.chunk.code.iter().enumerate() {
        if fplan.insn_states.get(pc).and_then(|s| s.as_ref()).is_none() {
            continue;
        }
        let check_target = |t: usize, lh: &mut HashSet<usize>| {
            if t <= pc {
                lh.insert(t);
            }
        };
        match *op {
            Opcode::Jump(t) | Opcode::JumpIfFalse(t) | Opcode::JumpIfTrue(t) => {
                check_target(t, &mut loop_headers);
            }
            Opcode::JumpIfFalseLocalLessImm { target, .. }
            | Opcode::JumpIfFalseLocalLessEqualImm { target, .. }
            | Opcode::JumpIfFalseLocalEqualImm { target, .. }
            | Opcode::JumpIfFalseEqualImm { target, .. }
            | Opcode::JumpIfFalseLocalLessIntImm { target, .. }
            | Opcode::JumpIfFalseLocalLessEqualIntImm { target, .. }
            | Opcode::JumpIfFalseLocalEqualIntImm { target, .. }
            | Opcode::JumpIfFalseEqualIntImm { target, .. } => {
                check_target(target, &mut loop_headers);
            }
            Opcode::ForRangeStep { .. } => {
                loop_headers.insert(pc);
            }
            _ => {}
        }
    }

    // Create blocks for all reachable block starts with matching flattened stack block params.
    let mut blocks = HashMap::new();
    for &start_pc in &fplan.block_starts {
        let Some(state) = fplan.insn_states.get(start_pc).and_then(|s| s.as_ref()) else {
            continue;
        };
        let blk = builder.create_block();
        for ty in &state.stack {
            for ir_ty in flatten_ir_types(ty, &fplan.structs, ptr_ty) {
                builder.append_block_param(blk, ir_ty);
            }
        }
        blocks.insert(start_pc, blk);
    }

    builder.switch_to_block(entry_block);
    let params = builder.block_params(entry_block).to_vec();
    let ctx_ptr = params[0];
    let env_ptr = params[1];

    let tail_entry_block = builder.create_block();
    for arg_ty in &fplan.arg_types {
        for ir_ty in flatten_ir_types(arg_ty, &fplan.structs, ptr_ty) {
            builder.append_block_param(tail_entry_block, ir_ty);
        }
    }

    let mut cg = FnCodegen {
        builder,
        plan: fplan,
        prog_plan,
        func_refs,
        rt,
        ptr_ty,
        ctx_ptr,
        env_ptr,
        blocks,
        loop_headers,
        captured_cell_vars: HashMap::new(),
        local_vars: HashMap::new(),
        trap_block,
        err_exit,
        tail_entry_block,
        ret_ir_types,
        range_tmp_slot,
    };

    // Check call depth (`depth >= max_depth` -> ERR_STACK_OVERFLOW) and increment `depth`.
    let span0 = fplan
        .func
        .chunk
        .spans
        .first()
        .copied()
        .unwrap_or(Span::new(0, 0));
    let cur_depth = cg.load_ctx_usize(std::mem::offset_of!(JitCtx, depth));
    let max_depth = cg.load_ctx_usize(std::mem::offset_of!(JitCtx, max_depth));
    let overflow = cg
        .builder
        .ins()
        .icmp(IntCC::UnsignedGreaterThanOrEqual, cur_depth, max_depth);
    let depth_ok = cg.builder.create_block();
    cg.emit_branch_trap(overflow, ERR_STACK_OVERFLOW, span0, depth_ok);
    cg.builder.switch_to_block(depth_ok);
    let one_ptr = cg.builder.ins().iconst(ptr_ty, 1);
    let next_depth = cg.builder.ins().iadd(cur_depth, one_ptr);
    cg.store_ctx_usize(std::mem::offset_of!(JitCtx, depth), next_depth);

    // Check cancellation on function entry.
    cg.emit_cancel_check(span0);

    // Declare cell vars before entering the tail-call loop block so self-tail calls
    // allocate fresh capture cells per iteration.
    let captured_slots: Vec<u32> = fplan.captured_locals.iter().copied().collect();
    for &slot in &captured_slots {
        let var = cg.builder.declare_var(ptr_ty);
        cg.captured_cell_vars.insert(slot, var);
    }

    let entry_args: Vec<BlockArg> = params[2..].iter().copied().map(BlockArg::Value).collect();
    cg.builder.ins().jump(tail_entry_block, &entry_args);
    cg.builder.switch_to_block(tail_entry_block);
    let tail_params = cg.builder.block_params(tail_entry_block).to_vec();

    // Allocate cells for captured local slots in this function/tail-iteration.
    for &slot in &captured_slots {
        let var = cg.captured_cell_vars[&slot];
        let cell_ptr = cg.emit_alloc_cells(1);
        cg.builder.def_var(var, cell_ptr);
    }

    // Bind incoming arguments into local slots.
    let mut param_cursor = 0usize;
    for (slot_idx, arg_ty) in fplan.arg_types.iter().enumerate() {
        let count = flatten_ir_types(arg_ty, &fplan.structs, ptr_ty).len();
        let vals = tail_params[param_cursor..param_cursor + count].to_vec();
        param_cursor += count;
        cg.store_local_vals(slot_idx as u32, arg_ty, &vals);
    }

    // Jump from entry_block into block 0.
    let blk0 = cg.blocks[&0];
    cg.builder.ins().jump(blk0, &[]);

    // Emit each reachable basic block.
    let ordered_starts: Vec<usize> = fplan
        .block_starts
        .iter()
        .copied()
        .filter(|pc| cg.blocks.contains_key(pc))
        .collect();

    for &start_pc in &ordered_starts {
        cg.emit_basic_block(start_pc)?;
    }

    cg.emit_trap_and_err_exit();
    cg.builder.seal_all_blocks();
    cg.builder.finalize(frontend_config);
    Some(())
}

impl<'a, 'b> FnCodegen<'a, 'b> {
    fn emit_trap_and_err_exit(&mut self) {
        self.builder.switch_to_block(self.trap_block);
        let p = self.builder.block_params(self.trap_block).to_vec();
        self.builder.ins().store(
            MemFlagsData::trusted(),
            p[0],
            self.ctx_ptr,
            std::mem::offset_of!(JitCtx, error_code) as i32,
        );
        self.builder.ins().store(
            MemFlagsData::trusted(),
            p[1],
            self.ctx_ptr,
            std::mem::offset_of!(JitCtx, error_span_start) as i32,
        );
        self.builder.ins().store(
            MemFlagsData::trusted(),
            p[2],
            self.ctx_ptr,
            std::mem::offset_of!(JitCtx, error_span_end) as i32,
        );
        self.builder.ins().jump(self.err_exit, &[]);

        self.builder.switch_to_block(self.err_exit);
        let ret_ir_types = self.ret_ir_types.clone();
        let dummy: Vec<IrValue> = ret_ir_types
            .into_iter()
            .map(|t| self.zero_of_type(t))
            .collect();
        self.builder.ins().return_(&dummy);
    }

    fn zero_of_type(&mut self, ty: Type) -> IrValue {
        if ty == types::F64 {
            self.builder.ins().f64const(0.0)
        } else {
            self.builder.ins().iconst(ty, 0)
        }
    }

    fn load_ctx_usize(&mut self, offset: usize) -> IrValue {
        self.builder.ins().load(
            self.ptr_ty,
            MemFlagsData::trusted(),
            self.ctx_ptr,
            offset as i32,
        )
    }

    fn store_ctx_usize(&mut self, offset: usize, val: IrValue) {
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), val, self.ctx_ptr, offset as i32);
    }

    fn emit_branch_trap(&mut self, cond: IrValue, code: u32, span: Span, ok_blk: Block) {
        let code_v = self.builder.ins().iconst(types::I32, i64::from(code));
        let ss = self.builder.ins().iconst(types::I32, span.start as i64);
        let se = self.builder.ins().iconst(types::I32, span.end as i64);
        self.builder.ins().brif(
            cond,
            self.trap_block,
            &[
                BlockArg::Value(code_v),
                BlockArg::Value(ss),
                BlockArg::Value(se),
            ],
            ok_blk,
            &[],
        );
    }

    fn emit_check_ctx_error(&mut self) {
        let err = self.builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            self.ctx_ptr,
            std::mem::offset_of!(JitCtx, error_code) as i32,
        );
        let ok_blk = self.builder.create_block();
        self.builder
            .ins()
            .brif(err, self.err_exit, &[], ok_blk, &[]);
        self.builder.switch_to_block(ok_blk);
    }

    fn emit_cancel_check(&mut self, span: Span) {
        let cancel_ptr = self.load_ctx_usize(std::mem::offset_of!(JitCtx, cancel_flag));
        let has_cancel = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, cancel_ptr, 0);
        let check_blk = self.builder.create_block();
        let cont_blk = self.builder.create_block();
        self.builder
            .ins()
            .brif(has_cancel, check_blk, &[], cont_blk, &[]);

        self.builder.switch_to_block(check_blk);
        let flag = self
            .builder
            .ins()
            .load(types::I8, MemFlagsData::trusted(), cancel_ptr, 0);
        self.emit_branch_trap(flag, ERR_CANCELLED, span, cont_blk);

        self.builder.switch_to_block(cont_blk);
    }

    fn emit_fuel_charge(&mut self, cost: usize, span: Span) {
        let cost = cost.max(1) as i64;
        let fuel = self.load_ctx_usize(std::mem::offset_of!(JitCtx, fuel));
        let cost_v = self.builder.ins().iconst(self.ptr_ty, cost);
        let out_of_fuel = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, fuel, cost_v);
        let ok_blk = self.builder.create_block();
        self.emit_branch_trap(out_of_fuel, ERR_FUEL, span, ok_blk);
        self.builder.switch_to_block(ok_blk);
        let rem = self.builder.ins().isub(fuel, cost_v);
        self.store_ctx_usize(std::mem::offset_of!(JitCtx, fuel), rem);
    }

    fn emit_alloc_cells(&mut self, count: usize) -> IrValue {
        let bump = self.load_ctx_usize(std::mem::offset_of!(JitCtx, upvalue_bump));
        let cap = self.load_ctx_usize(std::mem::offset_of!(JitCtx, upvalue_cap));
        let count_v = self.builder.ins().iconst(self.ptr_ty, count as i64);
        let new_bump = self.builder.ins().iadd(bump, count_v);
        let fits = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, new_bump, cap);

        let fast_blk = self.builder.create_block();
        let slow_blk = self.builder.create_block();
        let done_blk = self.builder.create_block();
        self.builder.append_block_param(done_blk, self.ptr_ty);

        self.builder.ins().brif(fits, fast_blk, &[], slow_blk, &[]);

        self.builder.switch_to_block(fast_blk);
        let base_ptr = self.load_ctx_usize(std::mem::offset_of!(JitCtx, upvalue_cells));
        let byte_off = self.builder.ins().imul_imm_s(bump, 8);
        let fast_ptr = self.builder.ins().iadd(base_ptr, byte_off);
        self.store_ctx_usize(std::mem::offset_of!(JitCtx, upvalue_bump), new_bump);
        self.builder
            .ins()
            .jump(done_blk, &[BlockArg::Value(fast_ptr)]);

        self.builder.switch_to_block(slow_blk);
        let call = self
            .builder
            .ins()
            .call(self.rt.alloc_cells, &[self.ctx_ptr, count_v]);
        let slow_ptr = self.builder.inst_results(call)[0];
        self.builder
            .ins()
            .jump(done_blk, &[BlockArg::Value(slow_ptr)]);

        self.builder.switch_to_block(done_blk);
        self.builder.block_params(done_blk)[0]
    }

    fn emit_check_f64_finite(&mut self, val: IrValue, err_code: u32, span: Span) {
        let bits = self
            .builder
            .ins()
            .bitcast(types::I64, MemFlagsData::new(), val);
        let mask = self
            .builder
            .ins()
            .iconst(types::I64, 0x7FF0_0000_0000_0000_i64);
        let masked = self.builder.ins().band(bits, mask);
        let non_fin = self.builder.ins().icmp(IntCC::Equal, masked, mask);
        let ok_blk = self.builder.create_block();
        self.emit_branch_trap(non_fin, err_code, span, ok_blk);
        self.builder.switch_to_block(ok_blk);
    }

    fn emit_int_to_word(&mut self, ty: &JitType, val: IrValue) -> IrValue {
        match ty {
            JitType::Int | JitType::Null => val,
            JitType::Float => self
                .builder
                .ins()
                .bitcast(types::I64, MemFlagsData::new(), val),
            JitType::Bool => self.builder.ins().uextend(types::I64, val),
            JitType::Closure { .. } => {
                if self.ptr_ty == types::I64 {
                    val
                } else {
                    self.builder.ins().uextend(types::I64, val)
                }
            }
            _ => unreachable!("non-scalar cell type"),
        }
    }

    fn emit_word_to_val(&mut self, ty: &JitType, word: IrValue) -> IrValue {
        match ty {
            JitType::Int | JitType::Null => word,
            JitType::Float => self
                .builder
                .ins()
                .bitcast(types::F64, MemFlagsData::new(), word),
            JitType::Bool => self.builder.ins().ireduce(types::I8, word),
            JitType::Closure { .. } => {
                if self.ptr_ty == types::I64 {
                    word
                } else {
                    self.builder.ins().ireduce(self.ptr_ty, word)
                }
            }
            _ => unreachable!("non-scalar cell type"),
        }
    }

    fn get_local_var(&mut self, slot: u32, lane: usize, ir_ty: Type) -> Variable {
        if let Some(&v) = self.local_vars.get(&(slot, lane, ir_ty)) {
            return v;
        }
        let v = self.builder.declare_var(ir_ty);
        self.local_vars.insert((slot, lane, ir_ty), v);
        v
    }

    fn load_local_vals(&mut self, slot: u32, ty: &JitType) -> Vec<IrValue> {
        if let Some(&cell_var) = self.captured_cell_vars.get(&slot) {
            let cell_ptr = self.builder.use_var(cell_var);
            let word = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), cell_ptr, 0);
            return vec![self.emit_word_to_val(ty, word)];
        }
        let ir_tys = flatten_ir_types(ty, &self.plan.structs, self.ptr_ty);
        ir_tys
            .into_iter()
            .enumerate()
            .map(|(lane, ir_ty)| {
                let v = self.get_local_var(slot, lane, ir_ty);
                self.builder.use_var(v)
            })
            .collect()
    }

    fn store_local_vals(&mut self, slot: u32, ty: &JitType, vals: &[IrValue]) {
        if let Some(&cell_var) = self.captured_cell_vars.get(&slot) {
            let cell_ptr = self.builder.use_var(cell_var);
            let word = self.emit_int_to_word(ty, vals[0]);
            self.builder
                .ins()
                .store(MemFlagsData::trusted(), word, cell_ptr, 0);
            return;
        }
        let ir_tys = flatten_ir_types(ty, &self.plan.structs, self.ptr_ty);
        for (lane, (ir_ty, &val)) in ir_tys.into_iter().zip(vals.iter()).enumerate() {
            let v = self.get_local_var(slot, lane, ir_ty);
            self.builder.def_var(v, val);
        }
    }

    fn emit_jump_with_stack(&mut self, target_pc: usize, stack_vals: &[Vec<IrValue>]) {
        let target_blk = self.blocks[&target_pc];
        let mut args = Vec::new();
        for item in stack_vals {
            for &v in item {
                args.push(BlockArg::Value(v));
            }
        }
        self.builder.ins().jump(target_blk, &args);
    }

    fn emit_basic_block(&mut self, start_pc: usize) -> Option<()> {
        let blk = self.blocks[&start_pc];
        self.builder.switch_to_block(blk);

        let entry_state = self.plan.insn_states[start_pc].as_ref()?;
        let blk_params = self.builder.block_params(blk).to_vec();
        let mut stack_vals: Vec<Vec<IrValue>> = Vec::with_capacity(entry_state.stack.len());
        let mut cursor = 0usize;
        for ty in &entry_state.stack {
            let n = flatten_ir_types(ty, &self.plan.structs, self.ptr_ty).len();
            stack_vals.push(blk_params[cursor..cursor + n].to_vec());
            cursor += n;
        }

        // Count opcodes in this straight-line block to charge fuel once at block entry.
        let code = &self.plan.func.chunk.code;
        let spans = &self.plan.func.chunk.spans;
        let mut end_pc = start_pc;
        while end_pc < code.len() {
            if end_pc > start_pc && self.plan.block_starts.contains(&end_pc) {
                break;
            }
            let op = code[end_pc];
            end_pc += 1;
            if matches!(
                op,
                Opcode::Jump(_)
                    | Opcode::JumpIfFalse(_)
                    | Opcode::JumpIfTrue(_)
                    | Opcode::JumpIfFalseLocalLessImm { .. }
                    | Opcode::JumpIfFalseLocalLessEqualImm { .. }
                    | Opcode::JumpIfFalseLocalEqualImm { .. }
                    | Opcode::JumpIfFalseEqualImm { .. }
                    | Opcode::JumpIfFalseLocalLessIntImm { .. }
                    | Opcode::JumpIfFalseLocalLessEqualIntImm { .. }
                    | Opcode::JumpIfFalseLocalEqualIntImm { .. }
                    | Opcode::JumpIfFalseEqualIntImm { .. }
                    | Opcode::ForRangeStep { .. }
                    | Opcode::Return
            ) {
                break;
            }
        }

        let block_cost = end_pc.saturating_sub(start_pc).max(1);
        if self.loop_headers.contains(&start_pc) {
            self.emit_cancel_check(spans[start_pc]);
        }
        self.emit_fuel_charge(block_cost, spans[start_pc]);

        for pc in start_pc..end_pc {
            let state = self.plan.insn_states[pc].as_ref()?;
            let op = code[pc];
            let span = spans[pc];

            match op {
                Opcode::Constant(idx) => {
                    let val = &self.plan.func.chunk.constants[idx as usize];
                    let pushed = match val {
                        Value::Int(i) => vec![self.builder.ins().iconst(types::I64, *i)],
                        Value::Number(f) => vec![self.builder.ins().f64const(*f)],
                        Value::Bool(b) => vec![self.builder.ins().iconst(types::I8, i64::from(*b))],
                        Value::Null => vec![self.builder.ins().iconst(types::I64, 0)],
                        Value::Vector(v) => v
                            .as_slice()
                            .iter()
                            .map(|&c| self.builder.ins().f64const(c))
                            .collect(),
                        Value::String(_) => Vec::new(),
                        _ => return None,
                    };
                    stack_vals.push(pushed);
                }
                Opcode::Null => {
                    stack_vals.push(vec![self.builder.ins().iconst(types::I64, 0)]);
                }
                Opcode::True => {
                    stack_vals.push(vec![self.builder.ins().iconst(types::I8, 1)]);
                }
                Opcode::False => {
                    stack_vals.push(vec![self.builder.ins().iconst(types::I8, 0)]);
                }
                Opcode::Pop => {
                    stack_vals.pop()?;
                }
                Opcode::Dup => {
                    let top = stack_vals.last()?.clone();
                    stack_vals.push(top);
                }
                Opcode::GetLocal(slot) => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    let vals = self.load_local_vals(slot, ty);
                    stack_vals.push(vals);
                }
                Opcode::SetLocal(slot) => {
                    let ty = state.stack.last()?;
                    let vals = stack_vals.last()?.clone();
                    self.store_local_vals(slot, ty, &vals);
                }
                Opcode::StoreLocal(slot) => {
                    let ty = state.stack.last()?;
                    let vals = stack_vals.pop()?;
                    self.store_local_vals(slot, ty, &vals);
                }
                Opcode::GetBuiltin(_) => {
                    stack_vals.push(Vec::new());
                }
                Opcode::GetUpvalue(idx) => {
                    let ty = &self.plan.upvalue_types[idx as usize];
                    let cell_ptr = self.builder.ins().load(
                        self.ptr_ty,
                        MemFlagsData::trusted(),
                        self.env_ptr,
                        (idx as i32) * (self.ptr_ty.bytes() as i32),
                    );
                    let word =
                        self.builder
                            .ins()
                            .load(types::I64, MemFlagsData::trusted(), cell_ptr, 0);
                    stack_vals.push(vec![self.emit_word_to_val(ty, word)]);
                }
                Opcode::SetUpvalue(idx) => {
                    let ty = &self.plan.upvalue_types[idx as usize];
                    let val = stack_vals.last()?[0];
                    let cell_ptr = self.builder.ins().load(
                        self.ptr_ty,
                        MemFlagsData::trusted(),
                        self.env_ptr,
                        (idx as i32) * (self.ptr_ty.bytes() as i32),
                    );
                    let word = self.emit_int_to_word(ty, val);
                    self.builder
                        .ins()
                        .store(MemFlagsData::trusted(), word, cell_ptr, 0);
                }
                Opcode::StoreUpvalue(idx) => {
                    let ty = &self.plan.upvalue_types[idx as usize];
                    let val = stack_vals.pop()?[0];
                    let cell_ptr = self.builder.ins().load(
                        self.ptr_ty,
                        MemFlagsData::trusted(),
                        self.env_ptr,
                        (idx as i32) * (self.ptr_ty.bytes() as i32),
                    );
                    let word = self.emit_int_to_word(ty, val);
                    self.builder
                        .ins()
                        .store(MemFlagsData::trusted(), word, cell_ptr, 0);
                }
                Opcode::MakeClosure(child_idx) => {
                    let child = &self.plan.func.chunk.functions[child_idx as usize];
                    let upval_count = child.upvalue_descriptors.len();
                    let env = if upval_count == 0 {
                        self.builder.ins().iconst(self.ptr_ty, 0)
                    } else {
                        let env_ptr = self.emit_alloc_cells(upval_count);
                        for (u_idx, desc) in child.upvalue_descriptors.iter().enumerate() {
                            let cell_ptr = if desc.is_local {
                                if let Some(&var) = self.captured_cell_vars.get(&desc.index) {
                                    self.builder.use_var(var)
                                } else {
                                    self.builder.ins().iconst(self.ptr_ty, 0)
                                }
                            } else {
                                self.builder.ins().load(
                                    self.ptr_ty,
                                    MemFlagsData::trusted(),
                                    self.env_ptr,
                                    (desc.index as i32) * (self.ptr_ty.bytes() as i32),
                                )
                            };
                            self.builder.ins().store(
                                MemFlagsData::trusted(),
                                cell_ptr,
                                env_ptr,
                                (u_idx as i32) * (self.ptr_ty.bytes() as i32),
                            );
                        }
                        env_ptr
                    };
                    stack_vals.push(vec![env]);
                }
                Opcode::Add
                | Opcode::Sub
                | Opcode::Mul
                | Opcode::Div
                | Opcode::Mod
                | Opcode::Pow => {
                    let r_ty = &state.stack[state.stack.len() - 1];
                    let l_ty = &state.stack[state.stack.len() - 2];
                    let r = stack_vals.pop()?;
                    let l = stack_vals.pop()?;
                    let res = self.emit_binary_arith(op, l_ty, &l, r_ty, &r, span)?;
                    stack_vals.push(res);
                }
                Opcode::BitAnd | Opcode::BitXor | Opcode::Shl | Opcode::Shr => {
                    let r = stack_vals.pop()?[0];
                    let l = stack_vals.pop()?[0];
                    let res = self.emit_int_bitwise(op, l, r, span);
                    stack_vals.push(vec![res]);
                }
                Opcode::Neg => {
                    let ty = state.stack.last()?;
                    let vals = stack_vals.pop()?;
                    let out = match ty {
                        JitType::Int => vec![self.emit_int_neg(vals[0], span)],
                        JitType::Float => {
                            let neg = self.builder.ins().fneg(vals[0]);
                            self.emit_check_f64_finite(neg, ERR_NON_FINITE, span);
                            vec![neg]
                        }
                        JitType::Vec(_) => vals
                            .into_iter()
                            .map(|c| {
                                let neg = self.builder.ins().fneg(c);
                                self.emit_check_f64_finite(neg, ERR_VEC_NON_FINITE, span);
                                neg
                            })
                            .collect(),
                        _ => return None,
                    };
                    stack_vals.push(out);
                }
                Opcode::Pos => {
                    let ty = state.stack.last()?;
                    let vals = stack_vals.pop()?;
                    match ty {
                        JitType::Int => {}
                        JitType::Float => self.emit_check_f64_finite(vals[0], ERR_NON_FINITE, span),
                        JitType::Vec(_) => {
                            for &c in &vals {
                                self.emit_check_f64_finite(c, ERR_VEC_NON_FINITE, span);
                            }
                        }
                        _ => return None,
                    }
                    stack_vals.push(vals);
                }
                Opcode::Not => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let is_true = self.emit_is_truthy(ty, v);
                    let not = self.builder.ins().bxor_imm_s(is_true, 1);
                    stack_vals.push(vec![not]);
                }
                Opcode::BitNot => {
                    let v = stack_vals.pop()?[0];
                    let inv = self.builder.ins().bnot(v);
                    stack_vals.push(vec![inv]);
                }
                Opcode::CoerceInt => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let out = self.emit_coerce_to_int(ty, v, span);
                    stack_vals.push(vec![out]);
                }
                Opcode::CoerceIntLocal(slot) => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    if *ty != JitType::Int {
                        let v = self.load_local_vals(slot, ty)[0];
                        let out = self.emit_coerce_to_int(ty, v, span);
                        self.store_local_vals(slot, &JitType::Int, &[out]);
                    }
                }
                Opcode::Equal
                | Opcode::NotEqual
                | Opcode::Less
                | Opcode::LessEqual
                | Opcode::Greater
                | Opcode::GreaterEqual => {
                    let r_ty = &state.stack[state.stack.len() - 1];
                    let l_ty = &state.stack[state.stack.len() - 2];
                    let r = stack_vals.pop()?[0];
                    let l = stack_vals.pop()?[0];
                    let res = self.emit_compare(op, l_ty, l, r_ty, r)?;
                    stack_vals.push(vec![res]);
                }
                Opcode::AddImm(imm)
                | Opcode::SubImm(imm)
                | Opcode::MulImm(imm)
                | Opcode::ModImm(imm) => {
                    let ty = state.stack.last()?;
                    let vals = stack_vals.pop()?;
                    let out = self.emit_imm_f64_arith(op, ty, &vals, imm, span)?;
                    stack_vals.push(out);
                }
                Opcode::EqualImm(imm)
                | Opcode::LessImm(imm)
                | Opcode::LessEqualImm(imm)
                | Opcode::GreaterImm(imm)
                | Opcode::GreaterEqualImm(imm) => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let imm_v = self.builder.ins().f64const(imm);
                    let cmp_op = match op {
                        Opcode::EqualImm(_) => Opcode::Equal,
                        Opcode::LessImm(_) => Opcode::Less,
                        Opcode::LessEqualImm(_) => Opcode::LessEqual,
                        Opcode::GreaterImm(_) => Opcode::Greater,
                        Opcode::GreaterEqualImm(_) => Opcode::GreaterEqual,
                        _ => unreachable!(),
                    };
                    let res = self.emit_compare(cmp_op, ty, v, &JitType::Float, imm_v)?;
                    stack_vals.push(vec![res]);
                }
                Opcode::LocalAddImm(slot, imm)
                | Opcode::LocalSubImm(slot, imm)
                | Opcode::LocalMulImm(slot, imm)
                | Opcode::LocalModImm(slot, imm) => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    let vals = self.load_local_vals(slot, ty);
                    let mapped_op = match op {
                        Opcode::LocalAddImm(..) => Opcode::AddImm(imm),
                        Opcode::LocalSubImm(..) => Opcode::SubImm(imm),
                        Opcode::LocalMulImm(..) => Opcode::MulImm(imm),
                        Opcode::LocalModImm(..) => Opcode::ModImm(imm),
                        _ => unreachable!(),
                    };
                    let out = self.emit_imm_f64_arith(mapped_op, ty, &vals, imm, span)?;
                    stack_vals.push(out);
                }
                Opcode::LocalEqualImm(slot, imm)
                | Opcode::LocalLessImm(slot, imm)
                | Opcode::LocalLessEqualImm(slot, imm) => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    let v = self.load_local_vals(slot, ty)[0];
                    let imm_v = self.builder.ins().f64const(imm);
                    let cmp_op = match op {
                        Opcode::LocalEqualImm(..) => Opcode::Equal,
                        Opcode::LocalLessImm(..) => Opcode::Less,
                        Opcode::LocalLessEqualImm(..) => Opcode::LessEqual,
                        _ => unreachable!(),
                    };
                    let res = self.emit_compare(cmp_op, ty, v, &JitType::Float, imm_v)?;
                    stack_vals.push(vec![res]);
                }
                Opcode::AddIntImm(_)
                | Opcode::SubIntImm(_)
                | Opcode::MulIntImm(_)
                | Opcode::ModIntImm(_)
                | Opcode::BitAndIntImm(_)
                | Opcode::BitXorIntImm(_)
                | Opcode::ShlIntImm(_)
                | Opcode::ShrIntImm(_) => {
                    let v = stack_vals.pop()?[0];
                    let out = self.emit_int_imm_arith(op, v, span);
                    stack_vals.push(vec![out]);
                }
                Opcode::EqualIntImm(imm)
                | Opcode::LessIntImm(imm)
                | Opcode::LessEqualIntImm(imm)
                | Opcode::GreaterIntImm(imm)
                | Opcode::GreaterEqualIntImm(imm) => {
                    let v = stack_vals.pop()?[0];
                    let imm_v = self.builder.ins().iconst(types::I64, imm);
                    let cc = match op {
                        Opcode::EqualIntImm(_) => IntCC::Equal,
                        Opcode::LessIntImm(_) => IntCC::SignedLessThan,
                        Opcode::LessEqualIntImm(_) => IntCC::SignedLessThanOrEqual,
                        Opcode::GreaterIntImm(_) => IntCC::SignedGreaterThan,
                        Opcode::GreaterEqualIntImm(_) => IntCC::SignedGreaterThanOrEqual,
                        _ => unreachable!(),
                    };
                    let res = self.builder.ins().icmp(cc, v, imm_v);
                    stack_vals.push(vec![res]);
                }
                Opcode::LocalAddIntImm(slot, imm)
                | Opcode::LocalSubIntImm(slot, imm)
                | Opcode::LocalMulIntImm(slot, imm)
                | Opcode::LocalModIntImm(slot, imm)
                | Opcode::LocalBitAndIntImm(slot, imm) => {
                    let v = self.load_local_vals(slot, &JitType::Int)[0];
                    let mapped_op = match op {
                        Opcode::LocalAddIntImm(..) => Opcode::AddIntImm(imm),
                        Opcode::LocalSubIntImm(..) => Opcode::SubIntImm(imm),
                        Opcode::LocalMulIntImm(..) => Opcode::MulIntImm(imm),
                        Opcode::LocalModIntImm(..) => Opcode::ModIntImm(imm),
                        Opcode::LocalBitAndIntImm(..) => Opcode::BitAndIntImm(imm),
                        _ => unreachable!(),
                    };
                    let out = self.emit_int_imm_arith(mapped_op, v, span);
                    stack_vals.push(vec![out]);
                }
                Opcode::LocalEqualIntImm(slot, imm)
                | Opcode::LocalLessIntImm(slot, imm)
                | Opcode::LocalLessEqualIntImm(slot, imm) => {
                    let v = self.load_local_vals(slot, &JitType::Int)[0];
                    let imm_v = self.builder.ins().iconst(types::I64, imm);
                    let cc = match op {
                        Opcode::LocalEqualIntImm(..) => IntCC::Equal,
                        Opcode::LocalLessIntImm(..) => IntCC::SignedLessThan,
                        Opcode::LocalLessEqualIntImm(..) => IntCC::SignedLessThanOrEqual,
                        _ => unreachable!(),
                    };
                    let res = self.builder.ins().icmp(cc, v, imm_v);
                    stack_vals.push(vec![res]);
                }
                Opcode::AddAssignLocal(slot) | Opcode::StoreAddLocal(slot) => {
                    let rhs_ty = state.stack.last()?;
                    let rhs = stack_vals.pop()?;
                    let lhs_ty = state.locals[slot as usize].as_ref()?;
                    let lhs = self.load_local_vals(slot, lhs_ty);
                    let res =
                        self.emit_binary_arith(Opcode::Add, lhs_ty, &lhs, rhs_ty, &rhs, span)?;
                    self.store_local_vals(slot, lhs_ty, &res);
                    if matches!(op, Opcode::AddAssignLocal(_)) {
                        stack_vals.push(res);
                    }
                }
                Opcode::AddAssignLocalImm(slot, imm) | Opcode::StoreAddLocalImm(slot, imm) => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    let lhs = self.load_local_vals(slot, ty);
                    let out = self.emit_imm_f64_arith(Opcode::AddImm(imm), ty, &lhs, imm, span)?;
                    self.store_local_vals(slot, ty, &out);
                    if matches!(op, Opcode::AddAssignLocalImm(..)) {
                        stack_vals.push(out);
                    }
                }
                Opcode::AddAssignLocalIntImm(slot, imm)
                | Opcode::StoreAddLocalIntImm(slot, imm) => {
                    let lhs = self.load_local_vals(slot, &JitType::Int)[0];
                    let out = self.emit_int_imm_arith(Opcode::AddIntImm(imm), lhs, span);
                    self.store_local_vals(slot, &JitType::Int, &[out]);
                    if matches!(op, Opcode::AddAssignLocalIntImm(..)) {
                        stack_vals.push(vec![out]);
                    }
                }
                Opcode::Jump(target) => {
                    self.emit_jump_with_stack(target, &stack_vals);
                    return Some(());
                }
                Opcode::JumpIfFalse(target) => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let cond = self.emit_is_truthy(ty, v);
                    let true_blk = self.blocks[&(pc + 1)];
                    let false_blk = self.blocks[&target];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::JumpIfTrue(target) => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let cond = self.emit_is_truthy(ty, v);
                    let true_blk = self.blocks[&target];
                    let false_blk = self.blocks[&(pc + 1)];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::JumpIfFalseLocalLessImm { slot, imm, target }
                | Opcode::JumpIfFalseLocalLessEqualImm { slot, imm, target }
                | Opcode::JumpIfFalseLocalEqualImm { slot, imm, target } => {
                    let ty = state.locals[slot as usize].as_ref()?;
                    let v = self.load_local_vals(slot, ty)[0];
                    let imm_v = self.builder.ins().f64const(imm);
                    let cmp_op = match op {
                        Opcode::JumpIfFalseLocalLessImm { .. } => Opcode::Less,
                        Opcode::JumpIfFalseLocalLessEqualImm { .. } => Opcode::LessEqual,
                        Opcode::JumpIfFalseLocalEqualImm { .. } => Opcode::Equal,
                        _ => unreachable!(),
                    };
                    let cond = self.emit_compare(cmp_op, ty, v, &JitType::Float, imm_v)?;
                    let true_blk = self.blocks[&(pc + 1)];
                    let false_blk = self.blocks[&target];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::JumpIfFalseEqualImm { imm, target } => {
                    let ty = state.stack.last()?;
                    let v = stack_vals.pop()?[0];
                    let imm_v = self.builder.ins().f64const(imm);
                    let cond = self.emit_compare(Opcode::Equal, ty, v, &JitType::Float, imm_v)?;
                    let true_blk = self.blocks[&(pc + 1)];
                    let false_blk = self.blocks[&target];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::JumpIfFalseLocalLessIntImm { slot, imm, target }
                | Opcode::JumpIfFalseLocalLessEqualIntImm { slot, imm, target }
                | Opcode::JumpIfFalseLocalEqualIntImm { slot, imm, target } => {
                    let v = self.load_local_vals(slot, &JitType::Int)[0];
                    let imm_v = self.builder.ins().iconst(types::I64, imm);
                    let cc = match op {
                        Opcode::JumpIfFalseLocalLessIntImm { .. } => IntCC::SignedLessThan,
                        Opcode::JumpIfFalseLocalLessEqualIntImm { .. } => {
                            IntCC::SignedLessThanOrEqual
                        }
                        Opcode::JumpIfFalseLocalEqualIntImm { .. } => IntCC::Equal,
                        _ => unreachable!(),
                    };
                    let cond = self.builder.ins().icmp(cc, v, imm_v);
                    let true_blk = self.blocks[&(pc + 1)];
                    let false_blk = self.blocks[&target];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::JumpIfFalseEqualIntImm { imm, target } => {
                    let v = stack_vals.pop()?[0];
                    let imm_v = self.builder.ins().iconst(types::I64, imm);
                    let cond = self.builder.ins().icmp(IntCC::Equal, v, imm_v);
                    let true_blk = self.blocks[&(pc + 1)];
                    let false_blk = self.blocks[&target];
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(cond, true_blk, &args, false_blk, &args);
                    return Some(());
                }
                Opcode::RequireBool(_) => {}
                Opcode::MakeVec2 | Opcode::MakeVec3 | Opcode::MakeVec4 => {
                    let dim = match op {
                        Opcode::MakeVec2 => 2,
                        Opcode::MakeVec3 => 3,
                        _ => 4,
                    };
                    let start = state.stack.len() - dim;
                    let mut comps = Vec::with_capacity(dim);
                    for i in 0..dim {
                        let cty = &state.stack[start + i];
                        let raw = stack_vals[start + i][0];
                        let f = self.emit_as_f64(cty, raw);
                        self.emit_check_f64_finite(f, ERR_VEC_NON_FINITE, span);
                        comps.push(f);
                    }
                    stack_vals.truncate(start);
                    stack_vals.push(comps);
                }
                Opcode::DotVec => {
                    let b = stack_vals.pop()?;
                    let a = stack_vals.pop()?;
                    let dot = self.emit_dot_vec(&a, &b, span);
                    stack_vals.push(vec![dot]);
                }
                Opcode::RegisterStruct { .. } => {}
                Opcode::ConstructStruct {
                    desc_idx,
                    shape_idx,
                } => {
                    let sinfo = &self.plan.structs[desc_idx as usize];
                    let shape_desc = &self.plan.func.chunk.record_shapes[shape_idx as usize];
                    let n = sinfo.field_types.len();
                    let start = state.stack.len() - n;
                    let arg_types: Vec<JitType> = state.stack[start..].to_vec();
                    let arg_vals: Vec<Vec<IrValue>> = stack_vals.drain(start..).collect();
                    let mut ordered: Vec<Option<(JitType, Vec<IrValue>)>> = vec![None; n];
                    for (src_idx, (ty, vals)) in arg_types.into_iter().zip(arg_vals).enumerate() {
                        let slot_idx = shape_desc
                            .source_to_slot
                            .as_ref()
                            .map_or(src_idx, |m| m[src_idx]);
                        let expected = &sinfo.field_types[slot_idx];
                        let coerced = self.emit_coerce_struct_field(expected, &ty, vals, span);
                        ordered[slot_idx] = Some((expected.clone(), coerced));
                    }
                    let mut flat = Vec::with_capacity(sinfo.total_slots);
                    for entry in ordered {
                        flat.extend(entry?.1);
                    }
                    stack_vals.push(flat);
                }
                Opcode::LocalMemberGet(slot, name_idx) => {
                    let target_ty = state.locals[slot as usize].as_ref()?;
                    let vals = self.load_local_vals(slot, target_ty);
                    let Value::String(field_name) =
                        &self.plan.func.chunk.constants[name_idx as usize]
                    else {
                        return None;
                    };
                    let out = self.emit_member_get(target_ty, &vals, field_name)?;
                    stack_vals.push(out);
                }
                Opcode::MemberGet(name_idx) => {
                    let target_ty = state.stack.last()?;
                    let vals = stack_vals.pop()?;
                    let Value::String(field_name) =
                        &self.plan.func.chunk.constants[name_idx as usize]
                    else {
                        return None;
                    };
                    let out = self.emit_member_get(target_ty, &vals, field_name)?;
                    stack_vals.push(out);
                }
                Opcode::ForRangeInit {
                    state_slot,
                    explicit_step,
                } => {
                    let arg_count = if explicit_step { 3 } else { 2 };
                    let start_idx = state.stack.len() - arg_count;
                    let start_f =
                        self.emit_as_f64(&state.stack[start_idx], stack_vals[start_idx][0]);
                    let end_f =
                        self.emit_as_f64(&state.stack[start_idx + 1], stack_vals[start_idx + 1][0]);
                    let (step_in, has_step) = if explicit_step {
                        (
                            self.emit_as_f64(
                                &state.stack[start_idx + 2],
                                stack_vals[start_idx + 2][0],
                            ),
                            1i64,
                        )
                    } else {
                        (self.builder.ins().f64const(1.0), 0i64)
                    };
                    stack_vals.truncate(start_idx);
                    let step_out =
                        self.emit_validate_range_bounds(start_f, end_f, step_in, has_step, span);
                    let zero_i = self.builder.ins().iconst(types::I64, 0);
                    self.store_local_vals(state_slot, &JitType::Float, &[start_f]);
                    self.store_local_vals(state_slot + 1, &JitType::Float, &[end_f]);
                    self.store_local_vals(state_slot + 2, &JitType::Float, &[step_out]);
                    self.store_local_vals(state_slot + 3, &JitType::Int, &[zero_i]);
                }
                Opcode::ForRangeStep {
                    state_slot,
                    binding_slot,
                    exit_jump,
                } => {
                    let start_f = self.load_local_vals(state_slot, &JitType::Float)[0];
                    let end_f = self.load_local_vals(state_slot + 1, &JitType::Float)[0];
                    let step_f = self.load_local_vals(state_slot + 2, &JitType::Float)[0];
                    let idx_i = self.load_local_vals(state_slot + 3, &JitType::Int)[0];

                    let current = self.emit_for_range_step_val(start_f, step_f, idx_i, span);

                    // Check termination: step > 0 ? current >= end : current <= end.
                    let zero_f = self.builder.ins().f64const(0.0);
                    let pos_step = self
                        .builder
                        .ins()
                        .fcmp(FloatCC::GreaterThan, step_f, zero_f);
                    let ge_end =
                        self.builder
                            .ins()
                            .fcmp(FloatCC::GreaterThanOrEqual, current, end_f);
                    let le_end = self
                        .builder
                        .ins()
                        .fcmp(FloatCC::LessThanOrEqual, current, end_f);
                    let done = self.builder.ins().select(pos_step, ge_end, le_end);

                    let exit_blk = self.blocks[&exit_jump];
                    let body_blk = self.builder.create_block();
                    let args = flatten_block_args(&stack_vals);
                    self.builder
                        .ins()
                        .brif(done, exit_blk, &args, body_blk, &[]);

                    self.builder.switch_to_block(body_blk);
                    let next_idx = self.builder.ins().iadd_imm_s(idx_i, 1);
                    self.store_local_vals(state_slot + 3, &JitType::Int, &[next_idx]);
                    self.store_local_vals(binding_slot, &JitType::Float, &[current]);
                    let next_blk = self.blocks[&(pc + 1)];
                    self.builder.ins().jump(next_blk, &args);
                    return Some(());
                }
                Opcode::TrackMutLocal(_) => {
                    if self.prog_plan.any_arena {
                        let budget =
                            self.load_ctx_usize(std::mem::offset_of!(JitCtx, region_budget));
                        let max_usize = self.builder.ins().iconst(self.ptr_ty, -1i64);
                        let in_region = self.builder.ins().icmp(IntCC::NotEqual, budget, max_usize);
                        let check_blk = self.builder.create_block();
                        let cont_blk = self.builder.create_block();
                        self.builder
                            .ins()
                            .brif(in_region, check_blk, &[], cont_blk, &[]);

                        self.builder.switch_to_block(check_blk);
                        let live = self.load_ctx_usize(std::mem::offset_of!(JitCtx, region_live));
                        let next_live = self.builder.ins().iadd_imm_s(live, 1);
                        self.store_ctx_usize(std::mem::offset_of!(JitCtx, region_live), next_live);
                        let exceeded =
                            self.builder
                                .ins()
                                .icmp(IntCC::UnsignedGreaterThan, next_live, budget);
                        self.emit_branch_trap(exceeded, ERR_REGION_BUDGET, span, cont_blk);

                        self.builder.switch_to_block(cont_blk);
                    }
                }
                Opcode::CloseScope {
                    first_slot,
                    end_slot,
                } => {
                    let captured: Vec<u32> = self
                        .plan
                        .captured_locals
                        .range(first_slot..end_slot)
                        .copied()
                        .collect();
                    for slot in captured {
                        let var = self.captured_cell_vars[&slot];
                        let fresh = self.emit_alloc_cells(1);
                        self.builder.def_var(var, fresh);
                    }
                }
                Opcode::CallSelf(argc) | Opcode::TailCallSelf(argc) => {
                    let is_tail = matches!(op, Opcode::TailCallSelf(_));
                    let argc = argc as usize;
                    let start = stack_vals.len() - argc;
                    let args_vals: Vec<Vec<IrValue>> = stack_vals.drain(start..).collect();
                    let resolved = self.plan.resolved_calls.get(&pc)?.clone();
                    if is_tail
                        && matches!(resolved, ResolvedCall::SelfCall)
                        && code.get(pc + 1) == Some(&Opcode::Return)
                    {
                        self.emit_cancel_check(span);
                        let flat_args: Vec<BlockArg> = args_vals
                            .into_iter()
                            .flatten()
                            .map(BlockArg::Value)
                            .collect();
                        self.builder.ins().jump(self.tail_entry_block, &flat_args);
                        return Some(());
                    }
                    let target_id = match resolved {
                        ResolvedCall::SelfCall => self.plan.id,
                        ResolvedCall::Direct(id) => id,
                        _ => return None,
                    };
                    let mut call_args = vec![self.ctx_ptr, self.env_ptr];
                    for av in args_vals {
                        call_args.extend(av);
                    }
                    let res = self.emit_jit_call(target_id, &call_args, is_tail);
                    stack_vals.push(res);
                }
                Opcode::CallLocal { slot, argc } => {
                    let argc = argc as usize;
                    let callee_ty = state.locals[slot as usize].as_ref()?;
                    let env = self.load_local_vals(slot, callee_ty)[0];
                    let start = stack_vals.len() - argc;
                    let args_vals: Vec<Vec<IrValue>> = stack_vals.drain(start..).collect();
                    let ResolvedCall::Direct(target_id) =
                        self.plan.resolved_calls.get(&pc)?.clone()
                    else {
                        return None;
                    };
                    let mut call_args = vec![self.ctx_ptr, env];
                    for av in args_vals {
                        call_args.extend(av);
                    }
                    let res = self.emit_jit_call(target_id, &call_args, false);
                    stack_vals.push(res);
                }
                Opcode::Call(argc) | Opcode::TailCall(argc) => {
                    let is_tail = matches!(op, Opcode::TailCall(_));
                    let start = stack_vals.len() - argc;
                    let args_vals: Vec<Vec<IrValue>> = stack_vals.drain(start..).collect();
                    let callee_vals = stack_vals.pop()?;
                    let resolved = self.plan.resolved_calls.get(&pc)?.clone();
                    match resolved {
                        ResolvedCall::Direct(target_id) => {
                            let mut call_args = vec![self.ctx_ptr, callee_vals[0]];
                            for av in args_vals {
                                call_args.extend(av);
                            }
                            let res = self.emit_jit_call(target_id, &call_args, is_tail);
                            stack_vals.push(res);
                        }
                        ResolvedCall::Builtin(_)
                        | ResolvedCall::PipelineFold { .. }
                        | ResolvedCall::PipelineSum { .. }
                        | ResolvedCall::PipelineCount { .. }
                        | ResolvedCall::ArenaRun { .. } => {
                            let callee_idx = state.stack.len() - argc - 1;
                            let arg_types = &state.stack[callee_idx + 1..];
                            let res = self
                                .emit_resolved_builtin(pc, resolved, arg_types, args_vals, span)?;
                            stack_vals.push(res);
                        }
                        ResolvedCall::SelfCall => return None,
                    }
                }
                Opcode::CallBuiltin(builtin, argc) => {
                    let start = state.stack.len() - argc;
                    let arg_types = &state.stack[start..];
                    let args_vals: Vec<Vec<IrValue>> = stack_vals.drain(start..).collect();
                    let resolved = self
                        .plan
                        .resolved_calls
                        .get(&pc)
                        .cloned()
                        .unwrap_or(ResolvedCall::Builtin(builtin));
                    let res =
                        self.emit_resolved_builtin(pc, resolved, arg_types, args_vals, span)?;
                    stack_vals.push(res);
                }
                Opcode::Return => {
                    let ret_vals = stack_vals.pop()?;
                    let cur_depth = self.load_ctx_usize(std::mem::offset_of!(JitCtx, depth));
                    let next_depth = self.builder.ins().iadd_imm_s(cur_depth, -1);
                    self.store_ctx_usize(std::mem::offset_of!(JitCtx, depth), next_depth);
                    self.builder.ins().return_(&ret_vals);
                    return Some(());
                }
                _ => return None,
            }
        }

        // Fallthrough to next block_start if end_pc did not terminate.
        if end_pc < code.len() && self.blocks.contains_key(&end_pc) {
            self.emit_jump_with_stack(end_pc, &stack_vals);
        }
        Some(())
    }

    fn emit_jit_call(
        &mut self,
        target_id: usize,
        call_args: &[IrValue],
        reuse_frame_depth: bool,
    ) -> Vec<IrValue> {
        if reuse_frame_depth {
            let cur_depth = self.load_ctx_usize(std::mem::offset_of!(JitCtx, depth));
            let dec_depth = self.builder.ins().iadd_imm_s(cur_depth, -1);
            self.store_ctx_usize(std::mem::offset_of!(JitCtx, depth), dec_depth);
            let call = self
                .builder
                .ins()
                .call(self.func_refs[target_id], call_args);
            let res = self.builder.inst_results(call).to_vec();
            self.emit_check_ctx_error();
            let after_depth = self.load_ctx_usize(std::mem::offset_of!(JitCtx, depth));
            let inc_depth = self.builder.ins().iadd_imm_s(after_depth, 1);
            self.store_ctx_usize(std::mem::offset_of!(JitCtx, depth), inc_depth);
            return res;
        }
        let call = self
            .builder
            .ins()
            .call(self.func_refs[target_id], call_args);
        let res = self.builder.inst_results(call).to_vec();
        self.emit_check_ctx_error();
        res
    }

    fn emit_is_truthy(&mut self, ty: &JitType, v: IrValue) -> IrValue {
        match ty {
            JitType::Bool => v,
            JitType::Null => self.builder.ins().iconst(types::I8, 0),
            JitType::Int => self.builder.ins().icmp_imm_s(IntCC::NotEqual, v, 0),
            JitType::Float => {
                let z = self.builder.ins().f64const(0.0);
                self.builder.ins().fcmp(FloatCC::NotEqual, v, z)
            }
            _ => self.builder.ins().iconst(types::I8, 1),
        }
    }

    fn emit_as_f64(&mut self, ty: &JitType, v: IrValue) -> IrValue {
        match ty {
            JitType::Float => v,
            JitType::Int => self.builder.ins().fcvt_from_sint(types::F64, v),
            JitType::Bool => {
                let ext = self.builder.ins().uextend(types::I64, v);
                self.builder.ins().fcvt_from_sint(types::F64, ext)
            }
            _ => unreachable!("non-numeric f64 conversion"),
        }
    }

    fn emit_coerce_to_int(&mut self, ty: &JitType, v: IrValue, span: Span) -> IrValue {
        match ty {
            JitType::Int => v,
            JitType::Float => {
                let ss = self.builder.ins().iconst(types::I32, span.start as i64);
                let se = self.builder.ins().iconst(types::I32, span.end as i64);
                let call = self
                    .builder
                    .ins()
                    .call(self.rt.coerce_f64_to_i64, &[self.ctx_ptr, v, ss, se]);
                let out = self.builder.inst_results(call)[0];
                self.emit_check_ctx_error();
                out
            }
            _ => unreachable!("invalid coerce_int type"),
        }
    }

    fn emit_coerce_struct_field(
        &mut self,
        expected: &JitType,
        actual: &JitType,
        vals: Vec<IrValue>,
        span: Span,
    ) -> Vec<IrValue> {
        if expected == actual {
            return vals;
        }
        match (expected, actual) {
            (JitType::Int, JitType::Float) => vec![self.emit_coerce_to_int(actual, vals[0], span)],
            (JitType::Float, JitType::Int) => vec![self.emit_as_f64(actual, vals[0])],
            _ => vals,
        }
    }

    fn emit_int_neg(&mut self, a: IrValue, span: Span) -> IrValue {
        let zero = self.builder.ins().iconst(types::I64, 0);
        let (res, of) = self.builder.ins().ssub_overflow(zero, a);
        let ok_blk = self.builder.create_block();
        self.emit_branch_trap(of, ERR_INT_OVERFLOW, span, ok_blk);
        self.builder.switch_to_block(ok_blk);
        res
    }

    fn emit_int_binary(&mut self, op: Opcode, l: IrValue, r: IrValue, span: Span) -> IrValue {
        match op {
            Opcode::Add => {
                let (res, of) = self.builder.ins().sadd_overflow(l, r);
                let ok_blk = self.builder.create_block();
                self.emit_branch_trap(of, ERR_INT_OVERFLOW, span, ok_blk);
                self.builder.switch_to_block(ok_blk);
                res
            }
            Opcode::Sub => {
                let (res, of) = self.builder.ins().ssub_overflow(l, r);
                let ok_blk = self.builder.create_block();
                self.emit_branch_trap(of, ERR_INT_OVERFLOW, span, ok_blk);
                self.builder.switch_to_block(ok_blk);
                res
            }
            Opcode::Mul => {
                let (res, of) = self.builder.ins().smul_overflow(l, r);
                let ok_blk = self.builder.create_block();
                self.emit_branch_trap(of, ERR_INT_OVERFLOW, span, ok_blk);
                self.builder.switch_to_block(ok_blk);
                res
            }
            Opcode::Div | Opcode::Mod => {
                let is_zero = self.builder.ins().icmp_imm_s(IntCC::Equal, r, 0);
                let nz_blk = self.builder.create_block();
                self.emit_branch_trap(is_zero, ERR_DIV_ZERO, span, nz_blk);
                self.builder.switch_to_block(nz_blk);

                let min_v = self.builder.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
                let neg1 = self.builder.ins().icmp_imm_s(IntCC::Equal, r, -1);
                let is_min_neg1 = self.builder.ins().band(min_v, neg1);
                let ok_blk = self.builder.create_block();
                self.emit_branch_trap(is_min_neg1, ERR_INT_OVERFLOW, span, ok_blk);
                self.builder.switch_to_block(ok_blk);

                if op == Opcode::Div {
                    self.builder.ins().sdiv(l, r)
                } else {
                    self.builder.ins().srem(l, r)
                }
            }
            Opcode::Pow => {
                let ss = self.builder.ins().iconst(types::I32, span.start as i64);
                let se = self.builder.ins().iconst(types::I32, span.end as i64);
                let call = self
                    .builder
                    .ins()
                    .call(self.rt.powi, &[self.ctx_ptr, l, r, ss, se]);
                let out = self.builder.inst_results(call)[0];
                self.emit_check_ctx_error();
                out
            }
            _ => unreachable!("unexpected int binary op"),
        }
    }

    fn emit_int_bitwise(&mut self, op: Opcode, l: IrValue, r: IrValue, span: Span) -> IrValue {
        match op {
            Opcode::BitAnd => self.builder.ins().band(l, r),
            Opcode::BitXor => self.builder.ins().bxor(l, r),
            Opcode::Shl | Opcode::Shr => {
                let bad = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, r, 64);
                let ok_blk = self.builder.create_block();
                self.emit_branch_trap(bad, ERR_SHIFT, span, ok_blk);
                self.builder.switch_to_block(ok_blk);
                if op == Opcode::Shl {
                    self.builder.ins().ishl(l, r)
                } else {
                    self.builder.ins().sshr(l, r)
                }
            }
            _ => unreachable!("unexpected bitwise op"),
        }
    }

    fn emit_int_imm_arith(&mut self, op: Opcode, l: IrValue, span: Span) -> IrValue {
        match op {
            Opcode::AddIntImm(imm) => {
                let imm_v = self.builder.ins().iconst(types::I64, imm);
                self.emit_int_binary(Opcode::Add, l, imm_v, span)
            }
            Opcode::SubIntImm(imm) => {
                let imm_v = self.builder.ins().iconst(types::I64, imm);
                self.emit_int_binary(Opcode::Sub, l, imm_v, span)
            }
            Opcode::MulIntImm(imm) => {
                let imm_v = self.builder.ins().iconst(types::I64, imm);
                self.emit_int_binary(Opcode::Mul, l, imm_v, span)
            }
            Opcode::ModIntImm(imm) => {
                let imm_v = self.builder.ins().iconst(types::I64, imm);
                self.emit_int_binary(Opcode::Mod, l, imm_v, span)
            }
            Opcode::BitAndIntImm(imm) => self.builder.ins().band_imm_s(l, imm),
            Opcode::BitXorIntImm(imm) => self.builder.ins().bxor_imm_s(l, imm),
            Opcode::ShlIntImm(shift) => {
                let s = self.builder.ins().iconst(types::I64, i64::from(shift));
                self.emit_int_bitwise(Opcode::Shl, l, s, span)
            }
            Opcode::ShrIntImm(shift) => {
                let s = self.builder.ins().iconst(types::I64, i64::from(shift));
                self.emit_int_bitwise(Opcode::Shr, l, s, span)
            }
            _ => unreachable!("unexpected int imm op"),
        }
    }

    fn emit_f64_mod(&mut self, l: IrValue, r: IrValue, imm_r: Option<f64>, span: Span) -> IrValue {
        let zero_f = self.builder.ins().f64const(0.0);
        let is_zero = self.builder.ins().fcmp(FloatCC::Equal, r, zero_f);
        let nz_blk = self.builder.create_block();
        self.emit_branch_trap(is_zero, ERR_DIV_ZERO, span, nz_blk);
        self.builder.switch_to_block(nz_blk);

        if let Some(imm) = imm_r
            && is_safe_int_f64(imm)
            && imm != 0.0
        {
            // Fast path when `l >= 0.0 && l <= 2^53 - 1 && trunc(l) == l`:
            // avoids `fmod` libcall and preserves exact `exact_remainder` semantics.
            let imm_i = imm as i64;
            let max_i = self.builder.ins().f64const(9_007_199_254_740_991.0);
            let ge_zero = self
                .builder
                .ins()
                .fcmp(FloatCC::GreaterThanOrEqual, l, zero_f);
            let le_max = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, max_i);
            let tr = self.builder.ins().trunc(l);
            let is_int = self.builder.ins().fcmp(FloatCC::Equal, tr, l);
            let in_range = self.builder.ins().band(ge_zero, le_max);
            let fast_ok = self.builder.ins().band(in_range, is_int);

            let fast_blk = self.builder.create_block();
            let slow_blk = self.builder.create_block();
            let done_blk = self.builder.create_block();
            self.builder.append_block_param(done_blk, types::F64);

            self.builder
                .ins()
                .brif(fast_ok, fast_blk, &[], slow_blk, &[]);

            self.builder.switch_to_block(fast_blk);
            let il = self.builder.ins().fcvt_to_sint(types::I64, l);
            let irem = if imm_i > 0 && (imm_i as u64).is_power_of_two() {
                self.builder.ins().band_imm_s(il, imm_i - 1)
            } else {
                let ir = self.builder.ins().iconst(types::I64, imm_i);
                self.builder.ins().srem(il, ir)
            };
            let fast_res = self.builder.ins().fcvt_from_sint(types::F64, irem);
            self.builder
                .ins()
                .jump(done_blk, &[BlockArg::Value(fast_res)]);

            self.builder.switch_to_block(slow_blk);
            let call = self.builder.ins().call(self.rt.fmod, &[l, r]);
            let slow_res = self.builder.inst_results(call)[0];
            self.builder
                .ins()
                .jump(done_blk, &[BlockArg::Value(slow_res)]);

            self.builder.switch_to_block(done_blk);
            let out = self.builder.block_params(done_blk)[0];
            self.emit_check_f64_finite(out, ERR_NON_FINITE, span);
            return out;
        }

        let call = self.builder.ins().call(self.rt.fmod, &[l, r]);
        let out = self.builder.inst_results(call)[0];
        self.emit_check_f64_finite(out, ERR_NON_FINITE, span);
        out
    }

    fn emit_f64_binary(
        &mut self,
        op: Opcode,
        l: IrValue,
        r: IrValue,
        imm_r: Option<f64>,
        span: Span,
    ) -> IrValue {
        let out = match op {
            Opcode::Add => self.builder.ins().fadd(l, r),
            Opcode::Sub => self.builder.ins().fsub(l, r),
            Opcode::Mul => self.builder.ins().fmul(l, r),
            Opcode::Div => {
                let z = self.builder.ins().f64const(0.0);
                let is_zero = self.builder.ins().fcmp(FloatCC::Equal, r, z);
                let nz_blk = self.builder.create_block();
                self.emit_branch_trap(is_zero, ERR_DIV_ZERO, span, nz_blk);
                self.builder.switch_to_block(nz_blk);
                self.builder.ins().fdiv(l, r)
            }
            Opcode::Mod => return self.emit_f64_mod(l, r, imm_r, span),
            Opcode::Pow => {
                let call = self.builder.ins().call(self.rt.powf, &[l, r]);
                self.builder.inst_results(call)[0]
            }
            _ => unreachable!("unexpected f64 binary op"),
        };
        self.emit_check_f64_finite(out, ERR_NON_FINITE, span);
        out
    }

    fn emit_imm_f64_arith(
        &mut self,
        op: Opcode,
        lhs_ty: &JitType,
        lhs: &[IrValue],
        imm: f64,
        span: Span,
    ) -> Option<Vec<IrValue>> {
        let bin_op = match op {
            Opcode::AddImm(_) => Opcode::Add,
            Opcode::SubImm(_) => Opcode::Sub,
            Opcode::MulImm(_) => Opcode::Mul,
            Opcode::ModImm(_) => Opcode::Mod,
            _ => return None,
        };
        match lhs_ty {
            JitType::Float => {
                let imm_v = self.builder.ins().f64const(imm);
                Some(vec![self.emit_f64_binary(
                    bin_op,
                    lhs[0],
                    imm_v,
                    Some(imm),
                    span,
                )])
            }
            JitType::Int => {
                if is_safe_int_f64(imm) {
                    let imm_v = self.builder.ins().iconst(types::I64, imm as i64);
                    Some(vec![self.emit_int_binary(bin_op, lhs[0], imm_v, span)])
                } else {
                    let lf = self.builder.ins().fcvt_from_sint(types::F64, lhs[0]);
                    let imm_v = self.builder.ins().f64const(imm);
                    Some(vec![self.emit_f64_binary(
                        bin_op,
                        lf,
                        imm_v,
                        Some(imm),
                        span,
                    )])
                }
            }
            JitType::Vec(_) if bin_op == Opcode::Mul => {
                let s = self.builder.ins().f64const(imm);
                let out = lhs
                    .iter()
                    .map(|&a| {
                        let v = self.builder.ins().fmul(a, s);
                        self.emit_check_f64_finite(v, ERR_VEC_NON_FINITE, span);
                        v
                    })
                    .collect();
                Some(out)
            }
            _ => None,
        }
    }

    fn emit_binary_arith(
        &mut self,
        op: Opcode,
        l_ty: &JitType,
        l: &[IrValue],
        r_ty: &JitType,
        r: &[IrValue],
        span: Span,
    ) -> Option<Vec<IrValue>> {
        match (l_ty, r_ty) {
            (JitType::Int, JitType::Int) => Some(vec![self.emit_int_binary(op, l[0], r[0], span)]),
            (JitType::Float, JitType::Float) => {
                Some(vec![self.emit_f64_binary(op, l[0], r[0], None, span)])
            }
            (JitType::Vec(_), JitType::Vec(_)) if matches!(op, Opcode::Add | Opcode::Sub) => {
                let out = l
                    .iter()
                    .zip(r.iter())
                    .map(|(&a, &b)| {
                        let v = if op == Opcode::Add {
                            self.builder.ins().fadd(a, b)
                        } else {
                            self.builder.ins().fsub(a, b)
                        };
                        self.emit_check_f64_finite(v, ERR_VEC_NON_FINITE, span);
                        v
                    })
                    .collect();
                Some(out)
            }
            (JitType::Vec(_), rt) if matches!(op, Opcode::Mul | Opcode::Div) => {
                let s = self.emit_as_f64(rt, r[0]);
                let out = l
                    .iter()
                    .map(|&a| {
                        let v = if op == Opcode::Mul {
                            self.builder.ins().fmul(a, s)
                        } else {
                            self.builder.ins().fdiv(a, s)
                        };
                        self.emit_check_f64_finite(v, ERR_VEC_NON_FINITE, span);
                        v
                    })
                    .collect();
                Some(out)
            }
            (lt, JitType::Vec(_)) if op == Opcode::Mul => {
                let s = self.emit_as_f64(lt, l[0]);
                let out = r
                    .iter()
                    .map(|&b| {
                        let v = self.builder.ins().fmul(s, b);
                        self.emit_check_f64_finite(v, ERR_VEC_NON_FINITE, span);
                        v
                    })
                    .collect();
                Some(out)
            }
            _ => None,
        }
    }

    fn emit_compare(
        &mut self,
        op: Opcode,
        l_ty: &JitType,
        l: IrValue,
        r_ty: &JitType,
        r: IrValue,
    ) -> Option<IrValue> {
        match (l_ty, r_ty) {
            (JitType::Int, JitType::Int) => {
                let cc = match op {
                    Opcode::Equal => IntCC::Equal,
                    Opcode::NotEqual => IntCC::NotEqual,
                    Opcode::Less => IntCC::SignedLessThan,
                    Opcode::LessEqual => IntCC::SignedLessThanOrEqual,
                    Opcode::Greater => IntCC::SignedGreaterThan,
                    Opcode::GreaterEqual => IntCC::SignedGreaterThanOrEqual,
                    _ => return None,
                };
                Some(self.builder.ins().icmp(cc, l, r))
            }
            (JitType::Float, JitType::Float) => {
                let cc = match op {
                    Opcode::Equal => FloatCC::Equal,
                    Opcode::NotEqual => FloatCC::NotEqual,
                    Opcode::Less => FloatCC::LessThan,
                    Opcode::LessEqual => FloatCC::LessThanOrEqual,
                    Opcode::Greater => FloatCC::GreaterThan,
                    Opcode::GreaterEqual => FloatCC::GreaterThanOrEqual,
                    _ => return None,
                };
                Some(self.builder.ins().fcmp(cc, l, r))
            }
            (JitType::Bool, JitType::Bool) => {
                let cc = match op {
                    Opcode::Equal => IntCC::Equal,
                    Opcode::NotEqual => IntCC::NotEqual,
                    _ => return None,
                };
                Some(self.builder.ins().icmp(cc, l, r))
            }
            (JitType::Null, JitType::Null) => match op {
                Opcode::Equal => Some(self.builder.ins().iconst(types::I8, 1)),
                Opcode::NotEqual => Some(self.builder.ins().iconst(types::I8, 0)),
                _ => None,
            },
            (JitType::Int, JitType::Float) | (JitType::Float, JitType::Int) => {
                let (i_val, f_val, swapped) = if *l_ty == JitType::Int {
                    (l, r, false)
                } else {
                    (r, l, true)
                };
                if matches!(op, Opcode::Equal | Opcode::NotEqual) {
                    let call = self.builder.ins().call(self.rt.int_f64_eq, &[i_val, f_val]);
                    let eq = self.builder.inst_results(call)[0];
                    if op == Opcode::Equal {
                        Some(eq)
                    } else {
                        Some(self.builder.ins().bxor_imm_s(eq, 1))
                    }
                } else {
                    let call = self
                        .builder
                        .ins()
                        .call(self.rt.int_f64_cmp, &[i_val, f_val]);
                    let ord = self.builder.inst_results(call)[0]; // -1, 0, 1, or 2 (NaN)
                    let eff_op = if !swapped {
                        op
                    } else {
                        match op {
                            Opcode::Less => Opcode::Greater,
                            Opcode::LessEqual => Opcode::GreaterEqual,
                            Opcode::Greater => Opcode::Less,
                            Opcode::GreaterEqual => Opcode::LessEqual,
                            _ => return None,
                        }
                    };
                    let not_nan = self.builder.ins().icmp_imm_s(IntCC::NotEqual, ord, 2);
                    let cmp_ok = match eff_op {
                        Opcode::Less => self.builder.ins().icmp_imm_s(IntCC::Equal, ord, -1),
                        Opcode::LessEqual => {
                            self.builder
                                .ins()
                                .icmp_imm_s(IntCC::SignedLessThanOrEqual, ord, 0)
                        }
                        Opcode::Greater => self.builder.ins().icmp_imm_s(IntCC::Equal, ord, 1),
                        Opcode::GreaterEqual => {
                            let is0 = self.builder.ins().icmp_imm_s(IntCC::Equal, ord, 0);
                            let is1 = self.builder.ins().icmp_imm_s(IntCC::Equal, ord, 1);
                            self.builder.ins().bor(is0, is1)
                        }
                        _ => return None,
                    };
                    Some(self.builder.ins().band(not_nan, cmp_ok))
                }
            }
            _ => None,
        }
    }

    fn emit_dot_vec(&mut self, a: &[IrValue], b: &[IrValue], span: Span) -> IrValue {
        let mut sum = self.builder.ins().fmul(a[0], b[0]);
        for i in 1..a.len() {
            sum = self.builder.ins().fma(a[i], b[i], sum);
        }
        self.emit_check_f64_finite(sum, ERR_MATH_NON_FINITE, span);
        sum
    }

    fn emit_member_get(
        &mut self,
        target_ty: &JitType,
        vals: &[IrValue],
        field_name: &str,
    ) -> Option<Vec<IrValue>> {
        match target_ty {
            JitType::Struct(desc_idx) => {
                let sinfo = &self.plan.structs[*desc_idx as usize];
                let idx = sinfo
                    .desc
                    .fields
                    .iter()
                    .position(|(name, _)| name == field_name)?;
                let offset = sinfo.field_offsets[idx];
                let len = sinfo.field_types[idx].flatten_len(&self.plan.structs);
                Some(vals[offset..offset + len].to_vec())
            }
            JitType::Vec(_) => {
                let mut out = Vec::with_capacity(field_name.len());
                for b in field_name.bytes() {
                    let lane = match b {
                        b'x' | b'r' => 0,
                        b'y' | b'g' => 1,
                        b'z' | b'b' => 2,
                        b'w' | b'a' => 3,
                        _ => return None,
                    };
                    out.push(*vals.get(lane)?);
                }
                Some(out)
            }
            _ => None,
        }
    }

    fn emit_validate_range_bounds(
        &mut self,
        start_f: IrValue,
        end_f: IrValue,
        step_in: IrValue,
        has_step: i64,
        span: Span,
    ) -> IrValue {
        let out_ptr = self
            .builder
            .ins()
            .stack_addr(self.ptr_ty, self.range_tmp_slot, 0);
        let has_step_v = self.builder.ins().iconst(types::I8, has_step);
        let ss = self.builder.ins().iconst(types::I32, span.start as i64);
        let se = self.builder.ins().iconst(types::I32, span.end as i64);
        let call = self.builder.ins().call(
            self.rt.range_bounds,
            &[
                self.ctx_ptr,
                start_f,
                end_f,
                step_in,
                has_step_v,
                out_ptr,
                ss,
                se,
            ],
        );
        let ok = self.builder.inst_results(call)[0];
        let is_err = self.builder.ins().icmp_imm_s(IntCC::Equal, ok, 0);
        let ok_blk = self.builder.create_block();
        self.builder
            .ins()
            .brif(is_err, self.err_exit, &[], ok_blk, &[]);
        self.builder.switch_to_block(ok_blk);
        self.builder
            .ins()
            .load(types::F64, MemFlagsData::trusted(), out_ptr, 0)
    }

    fn emit_for_range_step_val(
        &mut self,
        start_f: IrValue,
        step_f: IrValue,
        idx_i: IrValue,
        span: Span,
    ) -> IrValue {
        let idx_f = self.builder.ins().fcvt_from_sint(types::F64, idx_i);
        let current = self.builder.ins().fma(idx_f, step_f, start_f);
        self.emit_check_f64_finite(current, ERR_RANGE_ADVANCE, span);

        let gt_zero = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThan, idx_i, 0);
        let check_prev_blk = self.builder.create_block();
        let ok_blk = self.builder.create_block();
        self.builder
            .ins()
            .brif(gt_zero, check_prev_blk, &[], ok_blk, &[]);

        self.builder.switch_to_block(check_prev_blk);
        let prev_i = self.builder.ins().iadd_imm_s(idx_i, -1);
        let prev_f = self.builder.ins().fcvt_from_sint(types::F64, prev_i);
        let prev_val = self.builder.ins().fma(prev_f, step_f, start_f);
        let stagnated = self.builder.ins().fcmp(FloatCC::Equal, current, prev_val);
        self.emit_branch_trap(stagnated, ERR_RANGE_ADVANCE, span, ok_blk);

        self.builder.switch_to_block(ok_blk);
        current
    }

    fn emit_resolved_builtin(
        &mut self,
        _pc: usize,
        resolved: ResolvedCall,
        arg_types: &[JitType],
        mut args_vals: Vec<Vec<IrValue>>,
        span: Span,
    ) -> Option<Vec<IrValue>> {
        match resolved {
            ResolvedCall::PipelineFold {
                stages,
                fold_fn_id,
                acc_type,
            } => {
                let fold_env = args_vals[2][0];
                let init_vals = args_vals[1].clone();
                let src_vals = &args_vals[0];
                let (start_f, end_f, step_f) = (src_vals[0], src_vals[1], src_vals[2]);
                let stage_envs: Vec<IrValue> = src_vals[3..].to_vec();
                let out = self.emit_fused_pipeline_loop(
                    start_f,
                    end_f,
                    step_f,
                    &stages,
                    &stage_envs,
                    PipelineTerminator::Fold {
                        fold_fn_id,
                        fold_env,
                        init_vals,
                        acc_type,
                    },
                    span,
                );
                Some(out)
            }
            ResolvedCall::PipelineSum { stages, elem_type } => {
                let src_vals = &args_vals[0];
                let (start_f, end_f, step_f) = (src_vals[0], src_vals[1], src_vals[2]);
                let stage_envs: Vec<IrValue> = src_vals[3..].to_vec();
                let out = self.emit_fused_pipeline_loop(
                    start_f,
                    end_f,
                    step_f,
                    &stages,
                    &stage_envs,
                    PipelineTerminator::Sum { elem_type },
                    span,
                );
                Some(out)
            }
            ResolvedCall::PipelineCount { stages } => {
                let src_vals = &args_vals[0];
                let (start_f, end_f, step_f) = (src_vals[0], src_vals[1], src_vals[2]);
                let stage_envs: Vec<IrValue> = src_vals[3..].to_vec();
                let out = self.emit_fused_pipeline_loop(
                    start_f,
                    end_f,
                    step_f,
                    &stages,
                    &stage_envs,
                    PipelineTerminator::Count,
                    span,
                );
                Some(out)
            }
            ResolvedCall::ArenaRun { budget, cb_fn_id } => {
                let cb_env = args_vals[1][0];
                let old_budget = self.load_ctx_usize(std::mem::offset_of!(JitCtx, region_budget));
                let old_live = self.load_ctx_usize(std::mem::offset_of!(JitCtx, region_live));

                let new_budget = match budget {
                    Some(b) => self.builder.ins().iconst(self.ptr_ty, b as i64),
                    None => self.builder.ins().iconst(self.ptr_ty, -1i64),
                };
                let zero_ptr = self.builder.ins().iconst(self.ptr_ty, 0);
                self.store_ctx_usize(std::mem::offset_of!(JitCtx, region_budget), new_budget);
                self.store_ctx_usize(std::mem::offset_of!(JitCtx, region_live), zero_ptr);

                let call = self
                    .builder
                    .ins()
                    .call(self.func_refs[cb_fn_id], &[self.ctx_ptr, cb_env]);
                let res = self.builder.inst_results(call).to_vec();

                self.store_ctx_usize(std::mem::offset_of!(JitCtx, region_budget), old_budget);
                self.store_ctx_usize(std::mem::offset_of!(JitCtx, region_live), old_live);
                self.emit_check_ctx_error();
                Some(res)
            }
            ResolvedCall::Builtin(builtin) => match builtin {
                Builtin::RangeIter => {
                    let start_f = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                    let end_f = self.emit_as_f64(&arg_types[1], args_vals[1][0]);
                    let (step_in, has_step) = if arg_types.len() == 3 {
                        (self.emit_as_f64(&arg_types[2], args_vals[2][0]), 1i64)
                    } else {
                        (self.builder.ins().f64const(1.0), 0i64)
                    };
                    let step_out =
                        self.emit_validate_range_bounds(start_f, end_f, step_in, has_step, span);
                    Some(vec![start_f, end_f, step_out])
                }
                Builtin::Map | Builtin::Filter => {
                    let mut out = args_vals[0].clone();
                    out.push(args_vals[1][0]);
                    Some(out)
                }
                Builtin::Arena => Some(Vec::new()),
                Builtin::Sin | Builtin::Cos | Builtin::Sqrt | Builtin::Deg => {
                    let x = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                    let out = match builtin {
                        Builtin::Sin => {
                            let c = self.builder.ins().call(self.rt.sin, &[x]);
                            self.builder.inst_results(c)[0]
                        }
                        Builtin::Cos => {
                            let c = self.builder.ins().call(self.rt.cos, &[x]);
                            self.builder.inst_results(c)[0]
                        }
                        Builtin::Sqrt => self.builder.ins().sqrt(x),
                        Builtin::Deg => {
                            let factor = self.builder.ins().f64const(std::f64::consts::PI / 180.0);
                            self.builder.ins().fmul(x, factor)
                        }
                        _ => unreachable!(),
                    };
                    self.emit_check_f64_finite(out, ERR_MATH_NON_FINITE, span);
                    Some(vec![out])
                }
                Builtin::Clamp => {
                    if arg_types.iter().all(|t| *t == JitType::Int) {
                        let (x, lo, hi) = (args_vals[0][0], args_vals[1][0], args_vals[2][0]);
                        let bad = self.builder.ins().icmp(IntCC::SignedGreaterThan, lo, hi);
                        let ok_blk = self.builder.create_block();
                        self.emit_branch_trap(bad, ERR_CLAMP_BOUNDS, span, ok_blk);
                        self.builder.switch_to_block(ok_blk);
                        let lt_lo = self.builder.ins().icmp(IntCC::SignedLessThan, x, lo);
                        let clamped_lo = self.builder.ins().select(lt_lo, lo, x);
                        let gt_hi =
                            self.builder
                                .ins()
                                .icmp(IntCC::SignedGreaterThan, clamped_lo, hi);
                        let out = self.builder.ins().select(gt_hi, hi, clamped_lo);
                        Some(vec![out])
                    } else {
                        let x = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                        let lo = self.emit_as_f64(&arg_types[1], args_vals[1][0]);
                        let hi = self.emit_as_f64(&arg_types[2], args_vals[2][0]);
                        let le_ok = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, lo, hi);
                        let bad = self.builder.ins().bxor_imm_s(le_ok, 1);
                        let ok_blk = self.builder.create_block();
                        self.emit_branch_trap(bad, ERR_CLAMP_BOUNDS, span, ok_blk);
                        self.builder.switch_to_block(ok_blk);
                        let lt_lo = self.builder.ins().fcmp(FloatCC::LessThan, x, lo);
                        let c1 = self.builder.ins().select(lt_lo, lo, x);
                        let gt_hi = self.builder.ins().fcmp(FloatCC::GreaterThan, c1, hi);
                        let out = self.builder.ins().select(gt_hi, hi, c1);
                        self.emit_check_f64_finite(out, ERR_MATH_NON_FINITE, span);
                        Some(vec![out])
                    }
                }
                Builtin::Lerp => {
                    if matches!(arg_types[0], JitType::Vec(_)) {
                        let t = self.emit_as_f64(&arg_types[2], args_vals[2][0]);
                        let one = self.builder.ins().f64const(1.0);
                        let omt = self.builder.ins().fsub(one, t);
                        let out = args_vals[0]
                            .iter()
                            .zip(args_vals[1].iter())
                            .map(|(&a, &b)| {
                                let p1 = self.builder.ins().fmul(a, omt);
                                let v = self.builder.ins().fma(b, t, p1);
                                self.emit_check_f64_finite(v, ERR_VEC_NON_FINITE, span);
                                v
                            })
                            .collect();
                        Some(out)
                    } else {
                        let a = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                        let b = self.emit_as_f64(&arg_types[1], args_vals[1][0]);
                        let t = self.emit_as_f64(&arg_types[2], args_vals[2][0]);
                        let one = self.builder.ins().f64const(1.0);
                        let omt = self.builder.ins().fsub(one, t);
                        let p1 = self.builder.ins().fmul(a, omt);
                        let out = self.builder.ins().fma(b, t, p1);
                        self.emit_check_f64_finite(out, ERR_MATH_NON_FINITE, span);
                        Some(vec![out])
                    }
                }
                Builtin::Smoothstep => {
                    let lo = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                    let hi = self.emit_as_f64(&arg_types[1], args_vals[1][0]);
                    let x = self.emit_as_f64(&arg_types[2], args_vals[2][0]);
                    let lt_ok = self.builder.ins().fcmp(FloatCC::LessThan, lo, hi);
                    let bad = self.builder.ins().bxor_imm_s(lt_ok, 1);
                    let ok_blk = self.builder.create_block();
                    self.emit_branch_trap(bad, ERR_CLAMP_BOUNDS, span, ok_blk);
                    self.builder.switch_to_block(ok_blk);

                    let zero = self.builder.ins().f64const(0.0);
                    let one = self.builder.ins().f64const(1.0);
                    let width = self.builder.ins().fsub(hi, lo);
                    let num = self.builder.ins().fsub(x, lo);
                    let raw_t = self.builder.ins().fdiv(num, width);
                    let le_lo = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, x, lo);
                    let ge_hi = self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, x, hi);
                    let t1 = self.builder.ins().select(le_lo, zero, raw_t);
                    let t = self.builder.ins().select(ge_hi, one, t1);
                    let three = self.builder.ins().f64const(3.0);
                    let two = self.builder.ins().f64const(2.0);
                    let t2 = self.builder.ins().fmul(two, t);
                    let factor = self.builder.ins().fsub(three, t2);
                    let tt = self.builder.ins().fmul(t, t);
                    let out = self.builder.ins().fmul(tt, factor);
                    self.emit_check_f64_finite(out, ERR_MATH_NON_FINITE, span);
                    Some(vec![out])
                }
                Builtin::Dot => {
                    let b = args_vals.pop()?;
                    let a = args_vals.pop()?;
                    Some(vec![self.emit_dot_vec(&a, &b, span)])
                }
                Builtin::Cross => {
                    let b = args_vals.pop()?;
                    let a = args_vals.pop()?;
                    let p0 = self.builder.ins().fmul(a[1], b[2]);
                    let p1 = self.builder.ins().fmul(a[2], b[1]);
                    let x = self.builder.ins().fsub(p0, p1);
                    let q0 = self.builder.ins().fmul(a[2], b[0]);
                    let q1 = self.builder.ins().fmul(a[0], b[2]);
                    let y = self.builder.ins().fsub(q0, q1);
                    let r0 = self.builder.ins().fmul(a[0], b[1]);
                    let r1 = self.builder.ins().fmul(a[1], b[0]);
                    let z = self.builder.ins().fsub(r0, r1);
                    self.emit_check_f64_finite(x, ERR_VEC_NON_FINITE, span);
                    self.emit_check_f64_finite(y, ERR_VEC_NON_FINITE, span);
                    self.emit_check_f64_finite(z, ERR_VEC_NON_FINITE, span);
                    Some(vec![x, y, z])
                }
                Builtin::Int => {
                    let v = args_vals[0][0];
                    match arg_types[0] {
                        JitType::Int => Some(vec![v]),
                        JitType::Bool => Some(vec![self.builder.ins().uextend(types::I64, v)]),
                        JitType::Float => {
                            let min_f = self.builder.ins().f64const(i64::MIN as f64);
                            let max_f = self.builder.ins().f64const(9_223_372_036_854_775_808.0);
                            let ge_min =
                                self.builder
                                    .ins()
                                    .fcmp(FloatCC::GreaterThanOrEqual, v, min_f);
                            let lt_max = self.builder.ins().fcmp(FloatCC::LessThan, v, max_f);
                            let bits =
                                self.builder
                                    .ins()
                                    .bitcast(types::I64, MemFlagsData::new(), v);
                            let mask = self
                                .builder
                                .ins()
                                .iconst(types::I64, 0x7FF0_0000_0000_0000_i64);
                            let masked = self.builder.ins().band(bits, mask);
                            let is_fin = self.builder.ins().icmp(IntCC::NotEqual, masked, mask);
                            let in_bounds = self.builder.ins().band(ge_min, lt_max);
                            let ok = self.builder.ins().band(in_bounds, is_fin);
                            let bad = self.builder.ins().bxor_imm_s(ok, 1);
                            let ok_blk = self.builder.create_block();
                            self.emit_branch_trap(bad, ERR_INT_RANGE, span, ok_blk);
                            self.builder.switch_to_block(ok_blk);
                            Some(vec![self.builder.ins().fcvt_to_sint(types::I64, v)])
                        }
                        _ => None,
                    }
                }
                Builtin::Float => {
                    let f = self.emit_as_f64(&arg_types[0], args_vals[0][0]);
                    self.emit_check_f64_finite(f, ERR_MATH_NON_FINITE, span);
                    Some(vec![f])
                }
                Builtin::BitNot => Some(vec![self.builder.ins().bnot(args_vals[0][0])]),
                Builtin::BitAnd => Some(vec![
                    self.builder.ins().band(args_vals[0][0], args_vals[1][0]),
                ]),
                Builtin::BitOr => Some(vec![
                    self.builder.ins().bor(args_vals[0][0], args_vals[1][0]),
                ]),
                Builtin::BitXor => Some(vec![
                    self.builder.ins().bxor(args_vals[0][0], args_vals[1][0]),
                ]),
                Builtin::Shl => Some(vec![self.emit_int_bitwise(
                    Opcode::Shl,
                    args_vals[0][0],
                    args_vals[1][0],
                    span,
                )]),
                Builtin::Shr => Some(vec![self.emit_int_bitwise(
                    Opcode::Shr,
                    args_vals[0][0],
                    args_vals[1][0],
                    span,
                )]),
                _ => None,
            },
            ResolvedCall::SelfCall | ResolvedCall::Direct(_) => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_fused_pipeline_loop(
        &mut self,
        start_f: IrValue,
        end_f: IrValue,
        step_f: IrValue,
        stages: &[super::analyze::PipelineStageDesc],
        stage_envs: &[IrValue],
        term: PipelineTerminator,
        span: Span,
    ) -> Vec<IrValue> {
        let idx_var = self.builder.declare_var(types::I64);
        let zero_i = self.builder.ins().iconst(types::I64, 0);
        self.builder.def_var(idx_var, zero_i);

        let (acc_ty, acc_vars) = match &term {
            PipelineTerminator::Fold {
                init_vals,
                acc_type,
                ..
            } => {
                let vars: Vec<Variable> =
                    flatten_ir_types(acc_type, &self.plan.structs, self.ptr_ty)
                        .into_iter()
                        .zip(init_vals.iter())
                        .map(|(t, &v)| {
                            let var = self.builder.declare_var(t);
                            self.builder.def_var(var, v);
                            var
                        })
                        .collect();
                (acc_type.clone(), vars)
            }
            PipelineTerminator::Sum { elem_type } => {
                let var = if *elem_type == JitType::Int {
                    let v = self.builder.declare_var(types::I64);
                    let z = self.builder.ins().iconst(types::I64, 0);
                    self.builder.def_var(v, z);
                    v
                } else {
                    let v = self.builder.declare_var(types::F64);
                    let z = self.builder.ins().f64const(0.0);
                    self.builder.def_var(v, z);
                    v
                };
                (elem_type.clone(), vec![var])
            }
            PipelineTerminator::Count => {
                let v = self.builder.declare_var(types::F64);
                let z = self.builder.ins().f64const(0.0);
                self.builder.def_var(v, z);
                (JitType::Float, vec![v])
            }
        };

        let hdr_blk = self.builder.create_block();
        let body_blk = self.builder.create_block();
        let exit_blk = self.builder.create_block();

        self.builder.ins().jump(hdr_blk, &[]);
        self.builder.switch_to_block(hdr_blk);

        self.emit_cancel_check(span);
        self.emit_fuel_charge(1, span);

        let idx_i = self.builder.use_var(idx_var);
        let current = self.emit_for_range_step_val(start_f, step_f, idx_i, span);

        let zero_f = self.builder.ins().f64const(0.0);
        let pos_step = self
            .builder
            .ins()
            .fcmp(FloatCC::GreaterThan, step_f, zero_f);
        let ge_end = self
            .builder
            .ins()
            .fcmp(FloatCC::GreaterThanOrEqual, current, end_f);
        let le_end = self
            .builder
            .ins()
            .fcmp(FloatCC::LessThanOrEqual, current, end_f);
        let done = self.builder.ins().select(pos_step, ge_end, le_end);
        self.builder.ins().brif(done, exit_blk, &[], body_blk, &[]);

        self.builder.switch_to_block(body_blk);
        let next_idx = self.builder.ins().iadd_imm_s(idx_i, 1);
        self.builder.def_var(idx_var, next_idx);

        let mut item = current;
        for (stage, &env) in stages.iter().zip(stage_envs.iter()) {
            let call = self
                .builder
                .ins()
                .call(self.func_refs[stage.fn_id], &[self.ctx_ptr, env, item]);
            let res = self.builder.inst_results(call)[0];
            self.emit_check_ctx_error();
            match stage.kind {
                PipelineStageKind::Filter => {
                    let cont_stage = self.builder.create_block();
                    self.builder.ins().brif(res, cont_stage, &[], hdr_blk, &[]);
                    self.builder.switch_to_block(cont_stage);
                }
                PipelineStageKind::Map => {
                    item = res;
                }
            }
        }

        match &term {
            PipelineTerminator::Fold {
                fold_fn_id,
                fold_env,
                ..
            } => {
                let mut call_args = vec![self.ctx_ptr, *fold_env];
                for &v in &acc_vars {
                    call_args.push(self.builder.use_var(v));
                }
                call_args.push(item);
                let call = self
                    .builder
                    .ins()
                    .call(self.func_refs[*fold_fn_id], &call_args);
                let res = self.builder.inst_results(call).to_vec();
                self.emit_check_ctx_error();
                for (&var, &val) in acc_vars.iter().zip(res.iter()) {
                    self.builder.def_var(var, val);
                }
            }
            PipelineTerminator::Sum { elem_type } => {
                let cur_acc = self.builder.use_var(acc_vars[0]);
                if *elem_type == JitType::Int {
                    let next = self.emit_int_binary(Opcode::Add, cur_acc, item, span);
                    self.builder.def_var(acc_vars[0], next);
                } else {
                    let next = self.emit_f64_binary(Opcode::Add, cur_acc, item, None, span);
                    self.builder.def_var(acc_vars[0], next);
                }
            }
            PipelineTerminator::Count => {
                let cur_acc = self.builder.use_var(acc_vars[0]);
                let one_f = self.builder.ins().f64const(1.0);
                let next = self.builder.ins().fadd(cur_acc, one_f);
                self.builder.def_var(acc_vars[0], next);
            }
        }
        self.builder.ins().jump(hdr_blk, &[]);

        self.builder.switch_to_block(exit_blk);
        let _ = acc_ty;
        acc_vars.iter().map(|&v| self.builder.use_var(v)).collect()
    }
}

enum PipelineTerminator {
    Fold {
        fold_fn_id: usize,
        fold_env: IrValue,
        init_vals: Vec<IrValue>,
        acc_type: JitType,
    },
    Sum {
        elem_type: JitType,
    },
    Count,
}

fn flatten_block_args(stack_vals: &[Vec<IrValue>]) -> Vec<BlockArg> {
    let mut args = Vec::new();
    for item in stack_vals {
        for &v in item {
            args.push(BlockArg::Value(v));
        }
    }
    args
}
