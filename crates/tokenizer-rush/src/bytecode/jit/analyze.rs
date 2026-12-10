//! Static bytecode CFG & type-inference pass for the Cranelift JIT backend.
//!
//! Verifies that every reachable path from `<main>` stays within the sound,
//! statically-typed JIT subset (scalars, `vec2`/`vec3`/`vec4`, validator-free
//! scalarizable structs, scalar closures, `range_iter` loops, fused
//! `range_iter | map | filter | fold/sum/count` pipelines, and non-persistent
//! `arena_run`). Any dynamic construct returns `None` so execution seamlessly
//! uses the Bytecode VM.

use crate::bytecode::opcode::{BoolRequirement, Opcode, StructDescriptor};
use crate::{Builtin, BytecodeFunction, Value};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JitType {
    Int,
    Float,
    Bool,
    Null,
    Vec(u8),
    Struct(u32),
    Closure {
        fn_id: usize,
        upvalues: Vec<JitType>,
    },
    Range,
    Pipeline(Vec<PipelineStageDesc>),
    Arena {
        budget: Option<usize>,
        strict: bool,
    },
    ConstStr(String),
    Builtin(Builtin),
    PendingLocal(u32),
}

impl Hash for JitType {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Int | Self::Float | Self::Bool | Self::Null | Self::Range => {}
            Self::Vec(d) => d.hash(state),
            Self::Struct(idx) => idx.hash(state),
            Self::Closure { fn_id, upvalues } => {
                fn_id.hash(state);
                upvalues.hash(state);
            }
            Self::Pipeline(stages) => stages.hash(state),
            Self::Arena { budget, strict } => {
                budget.hash(state);
                strict.hash(state);
            }
            Self::ConstStr(s) => s.hash(state),
            Self::Builtin(b) => std::mem::discriminant(b).hash(state),
            Self::PendingLocal(s) => s.hash(state),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PipelineStageDesc {
    pub(crate) kind: PipelineStageKind,
    pub(crate) fn_id: usize,
    pub(crate) upvalues: Vec<JitType>,
    pub(crate) output_type: JitType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PipelineStageKind {
    Map,
    Filter,
}

impl JitType {
    pub(crate) fn is_captured_scalar(&self) -> bool {
        matches!(
            self,
            Self::Int | Self::Float | Self::Bool | Self::Null | Self::Closure { .. }
        )
    }

    pub(crate) fn is_non_escaping_from_strict_arena(&self) -> bool {
        !matches!(self, Self::Closure { .. } | Self::Pipeline(_))
    }

    pub(crate) fn flatten_len(&self, structs: &[JitStructInfo]) -> usize {
        match self {
            Self::Int | Self::Float | Self::Bool | Self::Null | Self::Closure { .. } => 1,
            Self::Vec(dim) => *dim as usize,
            Self::Struct(idx) => structs[*idx as usize].total_slots,
            Self::Range => 3,
            Self::Pipeline(stages) => 3 + stages.len(),
            Self::Arena { .. } | Self::ConstStr(_) | Self::Builtin(_) | Self::PendingLocal(_) => 0,
        }
    }

    pub(crate) fn contains_pending(&self) -> bool {
        match self {
            Self::PendingLocal(_) => true,
            Self::Closure { upvalues, .. } => upvalues.iter().any(Self::contains_pending),
            Self::Pipeline(stages) => stages.iter().any(|s| {
                s.upvalues.iter().any(Self::contains_pending) || s.output_type.contains_pending()
            }),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct JitStructInfo {
    pub(crate) desc: StructDescriptor,
    pub(crate) field_types: Vec<JitType>,
    pub(crate) field_offsets: Vec<usize>,
    pub(crate) total_slots: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct InsnState {
    pub(crate) stack: Vec<JitType>,
    pub(crate) locals: Vec<Option<JitType>>,
}

#[derive(Clone, Debug)]
pub(crate) enum ResolvedCall {
    SelfCall,
    Direct(usize),
    Builtin(Builtin),
    PipelineFold {
        stages: Vec<PipelineStageDesc>,
        fold_fn_id: usize,
        acc_type: JitType,
    },
    PipelineSum {
        stages: Vec<PipelineStageDesc>,
        elem_type: JitType,
    },
    PipelineCount {
        stages: Vec<PipelineStageDesc>,
    },
    ArenaRun {
        budget: Option<usize>,
        cb_fn_id: usize,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct JitFuncPlan {
    pub(crate) id: usize,
    pub(crate) func: Rc<BytecodeFunction>,
    pub(crate) arg_types: Vec<JitType>,
    pub(crate) upvalue_types: Vec<JitType>,
    pub(crate) return_type: JitType,
    pub(crate) captured_locals: BTreeSet<u32>,
    pub(crate) structs: Vec<JitStructInfo>,
    pub(crate) insn_states: Vec<Option<InsnState>>,
    pub(crate) resolved_calls: HashMap<usize, ResolvedCall>,
    pub(crate) block_starts: BTreeSet<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct JitProgramPlan {
    pub(crate) functions: Vec<JitFuncPlan>,
    pub(crate) entry_id: usize,
    pub(crate) any_arena: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FnSpecKey {
    fn_ptr: usize,
    arg_types: Vec<JitType>,
    upvalue_types: Vec<JitType>,
}

struct Analyzer {
    all_raw_fns: Vec<Rc<BytecodeFunction>>,
    raw_fn_ids: HashMap<usize, usize>,
    specs: HashMap<FnSpecKey, usize>,
    active: HashSet<FnSpecKey>,
    plans: Vec<Option<JitFuncPlan>>,
    any_arena: bool,
}

pub(crate) fn analyze_program(entry: &BytecodeFunction) -> Option<JitProgramPlan> {
    if entry.arity != 0 || !entry.upvalue_descriptors.is_empty() {
        return None;
    }
    let entry_rc = Rc::new(entry.clone());
    let mut analyzer = Analyzer {
        all_raw_fns: Vec::new(),
        raw_fn_ids: HashMap::new(),
        specs: HashMap::new(),
        active: HashSet::new(),
        plans: Vec::new(),
        any_arena: false,
    };
    let entry_id = analyzer.analyze_fn(&entry_rc, Vec::new(), Vec::new())?;
    let mut functions = Vec::with_capacity(analyzer.plans.len());
    for plan in analyzer.plans {
        let plan = plan?;
        if plan.return_type.contains_pending()
            || plan.arg_types.iter().any(JitType::contains_pending)
            || plan.upvalue_types.iter().any(JitType::contains_pending)
        {
            return None;
        }
        functions.push(plan);
    }
    // Only scalar / vec / null returns are supported at program entry boundary.
    match functions[entry_id].return_type {
        JitType::Int | JitType::Float | JitType::Bool | JitType::Null | JitType::Vec(_) => {}
        _ => return None,
    }
    Some(JitProgramPlan {
        functions,
        entry_id,
        any_arena: analyzer.any_arena,
    })
}

pub(crate) fn is_safe_int_f64(imm: f64) -> bool {
    imm.is_finite() && imm.fract() == 0.0 && imm.abs() <= 9_007_199_254_740_991.0
}

fn value_type_to_jit(ty: &crate::ValueType) -> Option<JitType> {
    match ty {
        crate::ValueType::Int => Some(JitType::Int),
        crate::ValueType::Number => Some(JitType::Float),
        crate::ValueType::Bool => Some(JitType::Bool),
        crate::ValueType::Null => Some(JitType::Null),
        crate::ValueType::Vector(dim) if (2..=4).contains(dim) => Some(JitType::Vec(*dim as u8)),
        _ => None,
    }
}

fn constant_to_jit(val: &Value<'static>) -> Option<JitType> {
    match val {
        Value::Int(_) => Some(JitType::Int),
        Value::Number(_) => Some(JitType::Float),
        Value::Bool(_) => Some(JitType::Bool),
        Value::Null => Some(JitType::Null),
        Value::Vector(v) if (2..=4).contains(&v.len()) => Some(JitType::Vec(v.len() as u8)),
        Value::String(s) => Some(JitType::ConstStr(s.clone())),
        _ => None,
    }
}

impl Analyzer {
    fn intern_raw_fn(&mut self, func: &Rc<BytecodeFunction>) -> usize {
        let ptr = Rc::as_ptr(func) as usize;
        if let Some(&id) = self.raw_fn_ids.get(&ptr) {
            return id;
        }
        let id = self.all_raw_fns.len();
        self.all_raw_fns.push(func.clone());
        self.raw_fn_ids.insert(ptr, id);
        id
    }

    fn analyze_fn(
        &mut self,
        func: &Rc<BytecodeFunction>,
        arg_types: Vec<JitType>,
        upvalue_types: Vec<JitType>,
    ) -> Option<usize> {
        if arg_types.len() != func.arity || upvalue_types.len() != func.upvalue_descriptors.len() {
            return None;
        }
        let key = FnSpecKey {
            fn_ptr: Rc::as_ptr(func) as usize,
            arg_types: arg_types.clone(),
            upvalue_types: upvalue_types.clone(),
        };
        if let Some(&id) = self.specs.get(&key) {
            return Some(id);
        }
        if self.active.contains(&key) {
            // Mutual recursion: fall back to VM cleanly.
            return None;
        }

        let id = self.plans.len();
        self.plans.push(None);
        self.specs.insert(key.clone(), id);
        self.active.insert(key.clone());

        let result = self.analyze_fn_body(id, func, arg_types, upvalue_types);
        self.active.remove(&key);
        match result {
            Some(plan) => {
                self.plans[id] = Some(plan);
                Some(id)
            }
            None => None,
        }
    }

    fn analyze_fn_body(
        &mut self,
        id: usize,
        func: &Rc<BytecodeFunction>,
        arg_types: Vec<JitType>,
        upvalue_types: Vec<JitType>,
    ) -> Option<JitFuncPlan> {
        let chunk = &func.chunk;
        let code = &chunk.code;
        if code.is_empty() {
            return None;
        }

        // Pre-scan structs in this chunk.
        let mut structs = Vec::with_capacity(chunk.struct_descriptors.len());
        for desc in &chunk.struct_descriptors {
            let mut field_types = Vec::with_capacity(desc.fields.len());
            let mut field_offsets = Vec::with_capacity(desc.fields.len());
            let mut offset = 0usize;
            for (_, vty) in &desc.fields {
                let jty = value_type_to_jit(vty)?;
                field_offsets.push(offset);
                offset += jty.flatten_len(&structs);
                field_types.push(jty);
            }
            structs.push(JitStructInfo {
                desc: desc.clone(),
                field_types,
                field_offsets,
                total_slots: offset,
            });
        }

        // Pre-scan which local slots of this function are actually used by child closures.
        let mut captured_locals = BTreeSet::new();
        for op in code {
            if let Opcode::MakeClosure(fn_idx) = op {
                let child = chunk.functions.get(*fn_idx as usize)?;
                let used = used_upvalue_mask(child);
                for (u_idx, desc) in child.upvalue_descriptors.iter().enumerate() {
                    if desc.is_local && used[u_idx] {
                        captured_locals.insert(desc.index);
                    }
                }
            }
        }

        let mut known_return: Option<JitType> = None;
        let mut known_captured_types: HashMap<u32, JitType> = HashMap::new();
        for (slot, ty) in arg_types.iter().enumerate() {
            if captured_locals.contains(&(slot as u32)) {
                if !ty.is_captured_scalar() {
                    return None;
                }
                known_captured_types.insert(slot as u32, ty.clone());
            }
        }

        // Up to 4 refinement passes to resolve self-recursive return types and hoisted
        // closures referencing captured mut locals declared later in the same block.
        for _pass in 0..4 {
            let outcome = self.run_cfg_pass(
                id,
                func,
                &arg_types,
                &upvalue_types,
                &captured_locals,
                &structs,
                &known_return,
                &mut known_captured_types,
            )?;
            if !outcome.needs_retry {
                let return_type = outcome.return_type?;
                return Some(JitFuncPlan {
                    id,
                    func: func.clone(),
                    arg_types,
                    upvalue_types,
                    return_type,
                    captured_locals,
                    structs,
                    insn_states: outcome.insn_states,
                    resolved_calls: outcome.resolved_calls,
                    block_starts: outcome.block_starts,
                });
            }
            if let Some(rt) = outcome.return_type
                && !rt.contains_pending()
            {
                known_return = Some(rt);
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn run_cfg_pass(
        &mut self,
        fn_id: usize,
        func: &Rc<BytecodeFunction>,
        arg_types: &[JitType],
        upvalue_types: &[JitType],
        captured_locals: &BTreeSet<u32>,
        structs: &[JitStructInfo],
        known_return: &Option<JitType>,
        known_captured_types: &mut HashMap<u32, JitType>,
    ) -> Option<CfgPassOutcome> {
        let chunk = &func.chunk;
        let code = &chunk.code;
        let local_count = chunk.local_count.max(arg_types.len());

        let mut initial_locals = vec![None; local_count];
        for (i, ty) in arg_types.iter().enumerate() {
            initial_locals[i] = Some(ty.clone());
        }

        let mut insn_states: Vec<Option<InsnState>> = vec![None; code.len()];
        let mut worklist: VecDeque<usize> = VecDeque::new();
        let mut block_starts = BTreeSet::new();
        block_starts.insert(0);

        insn_states[0] = Some(InsnState {
            stack: Vec::new(),
            locals: initial_locals,
        });
        worklist.push_back(0);

        let mut return_type: Option<JitType> = known_return.clone();
        let mut needs_retry = false;
        let mut resolved_calls: HashMap<usize, ResolvedCall> = HashMap::new();

        while let Some(pc) = worklist.pop_front() {
            let state = insn_states[pc].as_ref()?.clone();
            let mut stack = state.stack;
            let mut locals = state.locals;
            let op = code[pc];

            let mut push_edge =
                |target: usize, st: &[JitType], locs: &[Option<JitType>]| -> Option<()> {
                    if target >= code.len() {
                        return None;
                    }
                    match &mut insn_states[target] {
                        None => {
                            insn_states[target] = Some(InsnState {
                                stack: st.to_vec(),
                                locals: locs.to_vec(),
                            });
                            worklist.push_back(target);
                            Some(())
                        }
                        Some(existing) => {
                            if existing.stack != st {
                                return None;
                            }
                            let mut changed = false;
                            for (e_slot, inc_slot) in existing.locals.iter_mut().zip(locs.iter()) {
                                let merged = match (&*e_slot, inc_slot) {
                                    (Some(a), Some(b)) if a == b => Some(a.clone()),
                                    _ => None,
                                };
                                if *e_slot != merged {
                                    *e_slot = merged;
                                    changed = true;
                                }
                            }
                            if changed {
                                worklist.push_back(target);
                            }
                            Some(())
                        }
                    }
                };

            match op {
                Opcode::Constant(idx) => {
                    let val = chunk.constants.get(idx as usize)?;
                    stack.push(constant_to_jit(val)?);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Null => {
                    stack.push(JitType::Null);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::True | Opcode::False => {
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Pop => {
                    stack.pop()?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Dup => {
                    let top = stack.last()?.clone();
                    stack.push(top);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::GetLocal(slot) => {
                    let ty = locals.get(slot as usize)?.as_ref()?.clone();
                    stack.push(ty);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::SetLocal(slot) => {
                    let ty = stack.last()?.clone();
                    set_local_checked(
                        &mut locals,
                        slot,
                        ty,
                        captured_locals,
                        known_captured_types,
                    )?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::StoreLocal(slot) => {
                    let ty = stack.pop()?;
                    set_local_checked(
                        &mut locals,
                        slot,
                        ty,
                        captured_locals,
                        known_captured_types,
                    )?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::GetBuiltin(b) => {
                    stack.push(JitType::Builtin(b));
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::GetUpvalue(idx) => {
                    let ty = upvalue_types.get(idx as usize)?.clone();
                    stack.push(ty);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::SetUpvalue(idx) => {
                    let ty = stack.last()?.clone();
                    let expected = upvalue_types.get(idx as usize)?;
                    if &ty != expected {
                        return None;
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::StoreUpvalue(idx) => {
                    let ty = stack.pop()?;
                    let expected = upvalue_types.get(idx as usize)?;
                    if &ty != expected {
                        return None;
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::MakeClosure(child_idx) => {
                    let child = chunk.functions.get(child_idx as usize)?.clone();
                    let raw_fn_id = self.intern_raw_fn(&child);
                    let used = used_upvalue_mask(&child);
                    let mut child_upvals = Vec::with_capacity(child.upvalue_descriptors.len());
                    for (u_idx, desc) in child.upvalue_descriptors.iter().enumerate() {
                        if !used[u_idx] {
                            child_upvals.push(JitType::Null);
                            continue;
                        }
                        let ty = if desc.is_local {
                            if let Some(t) =
                                locals.get(desc.index as usize).and_then(|o| o.as_ref())
                            {
                                if !t.is_captured_scalar() {
                                    return None;
                                }
                                t.clone()
                            } else if let Some(t) = known_captured_types.get(&desc.index) {
                                if !t.is_captured_scalar() {
                                    return None;
                                }
                                t.clone()
                            } else {
                                needs_retry = true;
                                JitType::PendingLocal(desc.index)
                            }
                        } else {
                            let t = upvalue_types.get(desc.index as usize)?.clone();
                            if !t.is_captured_scalar() {
                                return None;
                            }
                            t
                        };
                        child_upvals.push(ty);
                    }
                    stack.push(JitType::Closure {
                        fn_id: raw_fn_id,
                        upvalues: child_upvals,
                    });
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Add
                | Opcode::Sub
                | Opcode::Mul
                | Opcode::Div
                | Opcode::Mod
                | Opcode::Pow => {
                    let r = stack.pop()?;
                    let l = stack.pop()?;
                    let out = check_binary_arith(op, &l, &r)?;
                    stack.push(out);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::BitAnd | Opcode::BitXor | Opcode::Shl | Opcode::Shr => {
                    let r = stack.pop()?;
                    let l = stack.pop()?;
                    if !matches!((&l, &r), (JitType::Int, JitType::Int)) {
                        return None;
                    }
                    stack.push(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Neg => {
                    let v = stack.pop()?;
                    match v {
                        JitType::Int | JitType::Float | JitType::Vec(_) => stack.push(v),
                        _ => return None,
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Pos => {
                    let v = stack.pop()?;
                    match v {
                        JitType::Int | JitType::Float | JitType::Vec(_) => stack.push(v),
                        _ => return None,
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Not => {
                    let v = stack.pop()?;
                    if !matches!(
                        v,
                        JitType::Bool | JitType::Int | JitType::Float | JitType::Null
                    ) {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::BitNot => {
                    let v = stack.pop()?;
                    if v != JitType::Int {
                        return None;
                    }
                    stack.push(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::CoerceInt => {
                    let v = stack.pop()?;
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    stack.push(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::CoerceIntLocal(slot) => {
                    let v = locals.get(slot as usize)?.as_ref()?.clone();
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    set_local_checked(
                        &mut locals,
                        slot,
                        JitType::Int,
                        captured_locals,
                        known_captured_types,
                    )?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Equal
                | Opcode::NotEqual
                | Opcode::Less
                | Opcode::LessEqual
                | Opcode::Greater
                | Opcode::GreaterEqual => {
                    let r = stack.pop()?;
                    let l = stack.pop()?;
                    if matches!(op, Opcode::Equal | Opcode::NotEqual) {
                        if !matches!(
                            (&l, &r),
                            (JitType::Int | JitType::Float, JitType::Int | JitType::Float)
                                | (JitType::Bool, JitType::Bool)
                                | (JitType::Null, JitType::Null)
                        ) {
                            return None;
                        }
                    } else if !matches!(
                        (&l, &r),
                        (JitType::Int | JitType::Float, JitType::Int | JitType::Float)
                    ) {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::AddImm(imm)
                | Opcode::SubImm(imm)
                | Opcode::MulImm(imm)
                | Opcode::ModImm(imm) => {
                    let v = stack.pop()?;
                    let out = check_imm_f64_arith(op, &v, imm)?;
                    stack.push(out);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::EqualImm(_)
                | Opcode::LessImm(_)
                | Opcode::LessEqualImm(_)
                | Opcode::GreaterImm(_)
                | Opcode::GreaterEqualImm(_) => {
                    let v = stack.pop()?;
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::LocalAddImm(slot, imm)
                | Opcode::LocalSubImm(slot, imm)
                | Opcode::LocalMulImm(slot, imm)
                | Opcode::LocalModImm(slot, imm) => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    let out = check_imm_f64_arith(op, v, imm)?;
                    stack.push(out);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::LocalEqualImm(slot, _)
                | Opcode::LocalLessImm(slot, _)
                | Opcode::LocalLessEqualImm(slot, _) => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::AddIntImm(_)
                | Opcode::SubIntImm(_)
                | Opcode::MulIntImm(_)
                | Opcode::ModIntImm(_)
                | Opcode::BitAndIntImm(_)
                | Opcode::BitXorIntImm(_)
                | Opcode::ShlIntImm(_)
                | Opcode::ShrIntImm(_) => {
                    let v = stack.pop()?;
                    if v != JitType::Int {
                        return None;
                    }
                    stack.push(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::EqualIntImm(_)
                | Opcode::LessIntImm(_)
                | Opcode::LessEqualIntImm(_)
                | Opcode::GreaterIntImm(_)
                | Opcode::GreaterEqualIntImm(_) => {
                    let v = stack.pop()?;
                    if v != JitType::Int {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::LocalAddIntImm(slot, _)
                | Opcode::LocalSubIntImm(slot, _)
                | Opcode::LocalMulIntImm(slot, _)
                | Opcode::LocalModIntImm(slot, _)
                | Opcode::LocalBitAndIntImm(slot, _) => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    if *v != JitType::Int {
                        return None;
                    }
                    stack.push(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::LocalEqualIntImm(slot, _)
                | Opcode::LocalLessIntImm(slot, _)
                | Opcode::LocalLessEqualIntImm(slot, _) => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    if *v != JitType::Int {
                        return None;
                    }
                    stack.push(JitType::Bool);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::AddAssignLocal(slot) | Opcode::StoreAddLocal(slot) => {
                    let rhs = stack.pop()?;
                    let cur = locals.get(slot as usize)?.as_ref()?.clone();
                    let out = check_binary_arith(Opcode::Add, &cur, &rhs)?;
                    if out != cur {
                        return None;
                    }
                    if matches!(op, Opcode::AddAssignLocal(_)) {
                        stack.push(out);
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::AddAssignLocalImm(slot, imm) | Opcode::StoreAddLocalImm(slot, imm) => {
                    let cur = locals.get(slot as usize)?.as_ref()?.clone();
                    let out = check_imm_f64_arith(Opcode::AddImm(imm), &cur, imm)?;
                    if out != cur {
                        return None;
                    }
                    if matches!(op, Opcode::AddAssignLocalImm(..)) {
                        stack.push(out);
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::AddAssignLocalIntImm(slot, _) | Opcode::StoreAddLocalIntImm(slot, _) => {
                    let cur = locals.get(slot as usize)?.as_ref()?.clone();
                    if cur != JitType::Int {
                        return None;
                    }
                    if matches!(op, Opcode::AddAssignLocalIntImm(..)) {
                        stack.push(JitType::Int);
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Jump(target) => {
                    block_starts.insert(target);
                    push_edge(target, &stack, &locals)?;
                }
                Opcode::JumpIfFalse(target) | Opcode::JumpIfTrue(target) => {
                    let cond = stack.pop()?;
                    if !matches!(
                        cond,
                        JitType::Bool | JitType::Int | JitType::Float | JitType::Null
                    ) {
                        return None;
                    }
                    block_starts.insert(target);
                    block_starts.insert(pc + 1);
                    push_edge(target, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::JumpIfFalseLocalLessImm { slot, target, .. }
                | Opcode::JumpIfFalseLocalLessEqualImm { slot, target, .. }
                | Opcode::JumpIfFalseLocalEqualImm { slot, target, .. } => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    block_starts.insert(target);
                    block_starts.insert(pc + 1);
                    push_edge(target, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::JumpIfFalseEqualImm { target, .. } => {
                    let v = stack.pop()?;
                    if !matches!(v, JitType::Int | JitType::Float) {
                        return None;
                    }
                    block_starts.insert(target);
                    block_starts.insert(pc + 1);
                    push_edge(target, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::JumpIfFalseLocalLessIntImm { slot, target, .. }
                | Opcode::JumpIfFalseLocalLessEqualIntImm { slot, target, .. }
                | Opcode::JumpIfFalseLocalEqualIntImm { slot, target, .. } => {
                    let v = locals.get(slot as usize)?.as_ref()?;
                    if *v != JitType::Int {
                        return None;
                    }
                    block_starts.insert(target);
                    block_starts.insert(pc + 1);
                    push_edge(target, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::JumpIfFalseEqualIntImm { target, .. } => {
                    let v = stack.pop()?;
                    if v != JitType::Int {
                        return None;
                    }
                    block_starts.insert(target);
                    block_starts.insert(pc + 1);
                    push_edge(target, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::RequireBool(
                    BoolRequirement::Condition | BoolRequirement::Operand | BoolRequirement::Guard,
                ) => {
                    let top = stack.last()?;
                    if *top != JitType::Bool {
                        return None;
                    }
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::MakeVec2 => {
                    let y = stack.pop()?;
                    let x = stack.pop()?;
                    if !is_num(&x) || !is_num(&y) {
                        return None;
                    }
                    stack.push(JitType::Vec(2));
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::MakeVec3 => {
                    let z = stack.pop()?;
                    let y = stack.pop()?;
                    let x = stack.pop()?;
                    if !is_num(&x) || !is_num(&y) || !is_num(&z) {
                        return None;
                    }
                    stack.push(JitType::Vec(3));
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::MakeVec4 => {
                    let w = stack.pop()?;
                    let z = stack.pop()?;
                    let y = stack.pop()?;
                    let x = stack.pop()?;
                    if !is_num(&x) || !is_num(&y) || !is_num(&z) || !is_num(&w) {
                        return None;
                    }
                    stack.push(JitType::Vec(4));
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::DotVec => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    match (a, b) {
                        (JitType::Vec(da), JitType::Vec(db)) if da == db => {}
                        _ => return None,
                    }
                    stack.push(JitType::Float);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::RegisterStruct {
                    desc_idx,
                    has_validator,
                } => {
                    if has_validator {
                        return None;
                    }
                    let _ = structs.get(desc_idx as usize)?;
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::ConstructStruct {
                    desc_idx,
                    shape_idx,
                } => {
                    let sinfo = structs.get(desc_idx as usize)?;
                    let shape_desc = chunk.record_shapes.get(shape_idx as usize)?;
                    let n = sinfo.field_types.len();
                    if stack.len() < n {
                        return None;
                    }
                    let start = stack.len() - n;
                    let pushed: Vec<JitType> = stack.drain(start..).collect();
                    for (src_idx, ty) in pushed.iter().enumerate() {
                        let slot_idx = shape_desc
                            .source_to_slot
                            .as_ref()
                            .map_or(src_idx, |m| m[src_idx]);
                        let expected = sinfo.field_types.get(slot_idx)?;
                        if !struct_field_compatible(expected, ty) {
                            return None;
                        }
                    }
                    stack.push(JitType::Struct(desc_idx));
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::LocalMemberGet(slot, name_idx) => {
                    let target_ty = locals.get(slot as usize)?.as_ref()?;
                    let Value::String(field_name) = chunk.constants.get(name_idx as usize)? else {
                        return None;
                    };
                    let out_ty = resolve_member_get(target_ty, field_name, structs)?;
                    stack.push(out_ty);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::MemberGet(name_idx) => {
                    let target_ty = stack.pop()?;
                    let Value::String(field_name) = chunk.constants.get(name_idx as usize)? else {
                        return None;
                    };
                    let out_ty = resolve_member_get(&target_ty, field_name, structs)?;
                    stack.push(out_ty);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::ForRangeInit {
                    state_slot,
                    explicit_step,
                } => {
                    let arg_count = if explicit_step { 3 } else { 2 };
                    if stack.len() < arg_count {
                        return None;
                    }
                    for _ in 0..arg_count {
                        if !is_num(&stack.pop()?) {
                            return None;
                        }
                    }
                    let s = state_slot as usize;
                    if s + 4 > locals.len() {
                        return None;
                    }
                    locals[s] = Some(JitType::Float);
                    locals[s + 1] = Some(JitType::Float);
                    locals[s + 2] = Some(JitType::Float);
                    locals[s + 3] = Some(JitType::Int);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::ForRangeStep {
                    state_slot,
                    binding_slot,
                    exit_jump,
                } => {
                    let s = state_slot as usize;
                    if locals.get(s)?.as_ref() != Some(&JitType::Float)
                        || locals.get(s + 1)?.as_ref() != Some(&JitType::Float)
                        || locals.get(s + 2)?.as_ref() != Some(&JitType::Float)
                        || locals.get(s + 3)?.as_ref() != Some(&JitType::Int)
                    {
                        return None;
                    }
                    let mut body_locals = locals.clone();
                    set_local_checked(
                        &mut body_locals,
                        binding_slot,
                        JitType::Float,
                        captured_locals,
                        known_captured_types,
                    )?;
                    block_starts.insert(exit_jump);
                    block_starts.insert(pc + 1);
                    push_edge(exit_jump, &stack, &locals)?;
                    push_edge(pc + 1, &stack, &body_locals)?;
                }
                Opcode::TrackMutLocal(_) => {
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::CloseScope { .. } => {
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::CallSelf(argc) | Opcode::TailCallSelf(argc) => {
                    let argc = argc as usize;
                    if stack.len() < argc {
                        return None;
                    }
                    let start = stack.len() - argc;
                    let call_args: Vec<JitType> = stack.drain(start..).collect();
                    if call_args == arg_types {
                        if let Some(rt) = &return_type {
                            resolved_calls.insert(pc, ResolvedCall::SelfCall);
                            stack.push(rt.clone());
                            push_edge(pc + 1, &stack, &locals)?;
                        } else {
                            needs_retry = true;
                        }
                    } else {
                        let spec_id = self.analyze_fn(func, call_args, upvalue_types.to_vec())?;
                        let rt = self.plans[spec_id].as_ref()?.return_type.clone();
                        resolved_calls.insert(pc, ResolvedCall::Direct(spec_id));
                        stack.push(rt);
                        push_edge(pc + 1, &stack, &locals)?;
                    }
                }
                Opcode::CallLocal { slot, argc } => {
                    let argc = argc as usize;
                    if stack.len() < argc {
                        return None;
                    }
                    let callee = locals.get(slot as usize)?.as_ref()?.clone();
                    let start = stack.len() - argc;
                    let call_args: Vec<JitType> = stack.drain(start..).collect();
                    let ret = self.resolve_call(
                        pc,
                        &callee,
                        call_args,
                        func,
                        known_captured_types,
                        &mut needs_retry,
                        &mut resolved_calls,
                    )?;
                    stack.push(ret);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Call(argc) | Opcode::TailCall(argc) => {
                    if stack.len() < argc + 1 {
                        return None;
                    }
                    let start = stack.len() - argc;
                    let call_args: Vec<JitType> = stack.drain(start..).collect();
                    let callee = stack.pop()?;
                    let ret = self.resolve_call(
                        pc,
                        &callee,
                        call_args,
                        func,
                        known_captured_types,
                        &mut needs_retry,
                        &mut resolved_calls,
                    )?;
                    stack.push(ret);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::CallBuiltin(builtin, argc) => {
                    if stack.len() < argc {
                        return None;
                    }
                    let start = stack.len() - argc;
                    let call_args: Vec<JitType> = stack.drain(start..).collect();
                    let ret = self.resolve_builtin_call(
                        pc,
                        builtin,
                        &call_args,
                        func,
                        known_captured_types,
                        &mut needs_retry,
                        &mut resolved_calls,
                    )?;
                    stack.push(ret);
                    push_edge(pc + 1, &stack, &locals)?;
                }
                Opcode::Return => {
                    let ret = stack.pop()?;
                    if let Some(prev) = &return_type {
                        if prev != &ret {
                            return None;
                        }
                    } else {
                        return_type = Some(ret);
                    }
                }
                _ => return None,
            }
        }

        let _ = fn_id;
        Some(CfgPassOutcome {
            return_type,
            needs_retry,
            insn_states,
            resolved_calls,
            block_starts,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_call(
        &mut self,
        pc: usize,
        callee: &JitType,
        call_args: Vec<JitType>,
        parent_fn: &BytecodeFunction,
        known_captured_types: &HashMap<u32, JitType>,
        needs_retry: &mut bool,
        resolved_calls: &mut HashMap<usize, ResolvedCall>,
    ) -> Option<JitType> {
        match callee {
            JitType::Builtin(b) => self.resolve_builtin_call(
                pc,
                *b,
                &call_args,
                parent_fn,
                known_captured_types,
                needs_retry,
                resolved_calls,
            ),
            JitType::Closure { fn_id, upvalues } => {
                let child = self.all_raw_fns.get(*fn_id)?.clone();
                let resolved_upvals =
                    refresh_closure_upvals(upvalues, known_captured_types, needs_retry)?;
                let spec_id = self.analyze_fn(&child, call_args, resolved_upvals)?;
                let ret = self.plans[spec_id].as_ref()?.return_type.clone();
                resolved_calls.insert(pc, ResolvedCall::Direct(spec_id));
                Some(ret)
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_builtin_call(
        &mut self,
        pc: usize,
        builtin: Builtin,
        args: &[JitType],
        parent_fn: &BytecodeFunction,
        known_captured_types: &HashMap<u32, JitType>,
        needs_retry: &mut bool,
        resolved_calls: &mut HashMap<usize, ResolvedCall>,
    ) -> Option<JitType> {
        match builtin {
            Builtin::RangeIter => {
                if (args.len() == 2 || args.len() == 3) && args.iter().all(is_num) {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Range)
                } else {
                    None
                }
            }
            Builtin::Map | Builtin::Filter => {
                let [src, JitType::Closure { fn_id, upvalues }] = args else {
                    return None;
                };
                let mut stages = match src {
                    JitType::Range => Vec::new(),
                    JitType::Pipeline(existing) => existing.clone(),
                    _ => return None,
                };
                let child = self.all_raw_fns.get(*fn_id)?.clone();
                let resolved_upvals =
                    refresh_closure_upvals(upvalues, known_captured_types, needs_retry)?;
                let elem_type = pipeline_output_type(&stages);
                let spec_id =
                    self.analyze_fn(&child, vec![elem_type.clone()], resolved_upvals.clone())?;
                let stage_ret = self.plans[spec_id].as_ref()?.return_type.clone();
                if builtin == Builtin::Filter {
                    if stage_ret != JitType::Bool {
                        return None;
                    }
                    stages.push(PipelineStageDesc {
                        kind: PipelineStageKind::Filter,
                        fn_id: spec_id,
                        upvalues: resolved_upvals,
                        output_type: elem_type,
                    });
                } else {
                    if !matches!(stage_ret, JitType::Int | JitType::Float | JitType::Bool) {
                        return None;
                    }
                    stages.push(PipelineStageDesc {
                        kind: PipelineStageKind::Map,
                        fn_id: spec_id,
                        upvalues: resolved_upvals,
                        output_type: stage_ret,
                    });
                }
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Pipeline(stages))
            }
            Builtin::Fold => {
                let [src, init_ty, JitType::Closure { fn_id, upvalues }] = args else {
                    return None;
                };
                let stages = match src {
                    JitType::Range => Vec::new(),
                    JitType::Pipeline(existing) => existing.clone(),
                    _ => return None,
                };
                if !matches!(init_ty, JitType::Int | JitType::Float | JitType::Bool) {
                    return None;
                }
                let child = self.all_raw_fns.get(*fn_id)?.clone();
                let resolved_upvals =
                    refresh_closure_upvals(upvalues, known_captured_types, needs_retry)?;
                let elem_type = pipeline_output_type(&stages);
                let spec_id =
                    self.analyze_fn(&child, vec![init_ty.clone(), elem_type], resolved_upvals)?;
                let ret_ty = self.plans[spec_id].as_ref()?.return_type.clone();
                if &ret_ty != init_ty {
                    return None;
                }
                resolved_calls.insert(
                    pc,
                    ResolvedCall::PipelineFold {
                        stages,
                        fold_fn_id: spec_id,
                        acc_type: init_ty.clone(),
                    },
                );
                Some(ret_ty)
            }
            Builtin::Sum => {
                let [src] = args else {
                    return None;
                };
                let stages = match src {
                    JitType::Range => Vec::new(),
                    JitType::Pipeline(existing) => existing.clone(),
                    _ => return None,
                };
                let elem_type = pipeline_output_type(&stages);
                if !is_num(&elem_type) {
                    return None;
                }
                resolved_calls.insert(
                    pc,
                    ResolvedCall::PipelineSum {
                        stages,
                        elem_type: elem_type.clone(),
                    },
                );
                Some(elem_type)
            }
            Builtin::Count => {
                let [src] = args else {
                    return None;
                };
                let stages = match src {
                    JitType::Range => Vec::new(),
                    JitType::Pipeline(existing) => existing.clone(),
                    _ => return None,
                };
                resolved_calls.insert(pc, ResolvedCall::PipelineCount { stages });
                Some(JitType::Float)
            }
            Builtin::Arena => {
                // `arena(name, budget?, persistent?, strict?)` with constant literals.
                // Note: `name` string is a Constant, `budget` is Constant Number/Int or Null,
                // `persistent` must be constant false (or omitted), `strict` constant bool (or omitted).
                let name = match args.first()? {
                    JitType::ConstStr(s) if !s.is_empty() => s,
                    _ => return None,
                };
                let _ = name;
                // We can only extract literal budget/persistent/strict from the chunk instructions
                // directly preceding this CallBuiltin, so check via constant-arg pattern.
                let (budget, persistent, strict) =
                    extract_const_arena_args(parent_fn, pc, args.len())?;
                if persistent {
                    return None;
                }
                self.any_arena = true;
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Arena { budget, strict })
            }
            Builtin::ArenaRun => {
                let [
                    JitType::Arena { budget, strict },
                    JitType::Closure { fn_id, upvalues },
                ] = args
                else {
                    return None;
                };
                let child = self.all_raw_fns.get(*fn_id)?.clone();
                let resolved_upvals =
                    refresh_closure_upvals(upvalues, known_captured_types, needs_retry)?;
                let spec_id = self.analyze_fn(&child, Vec::new(), resolved_upvals)?;
                let ret_ty = self.plans[spec_id].as_ref()?.return_type.clone();
                if *strict && !ret_ty.is_non_escaping_from_strict_arena() {
                    return None;
                }
                self.any_arena = true;
                resolved_calls.insert(
                    pc,
                    ResolvedCall::ArenaRun {
                        budget: *budget,
                        cb_fn_id: spec_id,
                    },
                );
                Some(ret_ty)
            }
            Builtin::Sin | Builtin::Cos | Builtin::Sqrt | Builtin::Deg => {
                let [x] = args else {
                    return None;
                };
                if !is_num(x) {
                    return None;
                }
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Float)
            }
            Builtin::Clamp => {
                let [x, lo, hi] = args else {
                    return None;
                };
                if x == &JitType::Int && lo == &JitType::Int && hi == &JitType::Int {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Int)
                } else if is_num(x) && is_num(lo) && is_num(hi) {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Float)
                } else {
                    None
                }
            }
            Builtin::Lerp => {
                let [a, b, t] = args else {
                    return None;
                };
                match (a, b, t) {
                    (JitType::Vec(da), JitType::Vec(db), t) if da == db && is_num(t) => {
                        resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                        Some(JitType::Vec(*da))
                    }
                    (a, b, t) if is_num(a) && is_num(b) && is_num(t) => {
                        resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                        Some(JitType::Float)
                    }
                    _ => None,
                }
            }
            Builtin::Smoothstep => {
                let [lo, hi, x] = args else {
                    return None;
                };
                if is_num(lo) && is_num(hi) && is_num(x) {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Float)
                } else {
                    None
                }
            }
            Builtin::Dot => {
                let [JitType::Vec(da), JitType::Vec(db)] = args else {
                    return None;
                };
                if da != db {
                    return None;
                }
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Float)
            }
            Builtin::Cross => {
                let [JitType::Vec(3), JitType::Vec(3)] = args else {
                    return None;
                };
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Vec(3))
            }
            Builtin::Int => {
                let [x] = args else {
                    return None;
                };
                if matches!(x, JitType::Int | JitType::Float | JitType::Bool) {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Int)
                } else {
                    None
                }
            }
            Builtin::Float => {
                let [x] = args else {
                    return None;
                };
                if matches!(x, JitType::Int | JitType::Float | JitType::Bool) {
                    resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                    Some(JitType::Float)
                } else {
                    None
                }
            }
            Builtin::BitNot => {
                let [JitType::Int] = args else {
                    return None;
                };
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Int)
            }
            Builtin::BitAnd | Builtin::BitOr | Builtin::BitXor | Builtin::Shl | Builtin::Shr => {
                let [JitType::Int, JitType::Int] = args else {
                    return None;
                };
                resolved_calls.insert(pc, ResolvedCall::Builtin(builtin));
                Some(JitType::Int)
            }
            _ => None,
        }
    }
}

struct CfgPassOutcome {
    return_type: Option<JitType>,
    needs_retry: bool,
    insn_states: Vec<Option<InsnState>>,
    resolved_calls: HashMap<usize, ResolvedCall>,
    block_starts: BTreeSet<usize>,
}

fn pipeline_output_type(stages: &[PipelineStageDesc]) -> JitType {
    stages
        .last()
        .map_or(JitType::Float, |s| s.output_type.clone())
}

fn refresh_closure_upvals(
    upvalues: &[JitType],
    known_captured_types: &HashMap<u32, JitType>,
    needs_retry: &mut bool,
) -> Option<Vec<JitType>> {
    let mut out = Vec::with_capacity(upvalues.len());
    for ty in upvalues {
        let resolved = match ty {
            JitType::PendingLocal(slot) => {
                if let Some(t) = known_captured_types.get(slot) {
                    t.clone()
                } else {
                    *needs_retry = true;
                    return None;
                }
            }
            other => other.clone(),
        };
        if !resolved.is_captured_scalar() {
            return None;
        }
        out.push(resolved);
    }
    Some(out)
}

fn extract_const_arena_args(
    func: &BytecodeFunction,
    pc: usize,
    argc: usize,
) -> Option<(Option<usize>, bool, bool)> {
    if !(1..=4).contains(&argc) || pc < argc {
        return None;
    }
    let slice = &func.chunk.code[pc - argc..pc];
    let mut vals = Vec::with_capacity(argc);
    for op in slice {
        match op {
            Opcode::Constant(idx) => vals.push(func.chunk.constants.get(*idx as usize)?.clone()),
            Opcode::Null => vals.push(Value::Null),
            Opcode::True => vals.push(Value::Bool(true)),
            Opcode::False => vals.push(Value::Bool(false)),
            _ => return None,
        }
    }
    let budget = match vals.get(1) {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_usize_index()?),
    };
    let persistent = match vals.get(2) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return None,
    };
    let strict = match vals.get(3) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return None,
    };
    Some((budget, persistent, strict))
}

fn is_num(ty: &JitType) -> bool {
    matches!(ty, JitType::Int | JitType::Float)
}

fn set_local_checked(
    locals: &mut [Option<JitType>],
    slot: u32,
    ty: JitType,
    captured_locals: &BTreeSet<u32>,
    known_captured_types: &mut HashMap<u32, JitType>,
) -> Option<()> {
    let idx = slot as usize;
    if idx >= locals.len() {
        return None;
    }
    if captured_locals.contains(&slot) {
        if !ty.is_captured_scalar() {
            return None;
        }
        if let Some(prev) = known_captured_types.get(&slot) {
            if prev != &ty {
                return None;
            }
        } else {
            known_captured_types.insert(slot, ty.clone());
        }
    }
    locals[idx] = Some(ty);
    Some(())
}

fn used_upvalue_mask(func: &BytecodeFunction) -> Vec<bool> {
    let mut used = vec![false; func.upvalue_descriptors.len()];
    for op in &func.chunk.code {
        match *op {
            Opcode::GetUpvalue(idx)
            | Opcode::SetUpvalue(idx)
            | Opcode::StoreUpvalue(idx)
            | Opcode::IndexSetUpvalue(idx)
            | Opcode::MemberSetUpvalue(idx, _)
            | Opcode::UpvalueIndexGet(idx)
            | Opcode::UpvalueMemberGet(idx, _)
            | Opcode::MoveUpvalue(idx) => {
                if let Some(flag) = used.get_mut(idx as usize) {
                    *flag = true;
                }
            }
            Opcode::GetPath {
                target: crate::bytecode::opcode::PathTarget::Upvalue(idx),
                ..
            }
            | Opcode::SetPath {
                target: crate::bytecode::opcode::PathTarget::Upvalue(idx),
                ..
            } => {
                if let Some(flag) = used.get_mut(idx as usize) {
                    *flag = true;
                }
            }
            Opcode::MakeClosure(child_idx) => {
                if let Some(child) = func.chunk.functions.get(child_idx as usize) {
                    let child_used = used_upvalue_mask(child);
                    for (cu_idx, desc) in child.upvalue_descriptors.iter().enumerate() {
                        if !desc.is_local
                            && child_used[cu_idx]
                            && let Some(flag) = used.get_mut(desc.index as usize)
                        {
                            *flag = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    used
}

fn check_imm_f64_arith(op: Opcode, lhs: &JitType, imm: f64) -> Option<JitType> {
    match lhs {
        JitType::Float => Some(JitType::Float),
        JitType::Int => {
            if is_safe_int_f64(imm) {
                Some(JitType::Int)
            } else {
                Some(JitType::Float)
            }
        }
        JitType::Vec(d) if matches!(op, Opcode::MulImm(_) | Opcode::LocalMulImm(_, _)) => {
            Some(JitType::Vec(*d))
        }
        _ => None,
    }
}

fn check_binary_arith(op: Opcode, l: &JitType, r: &JitType) -> Option<JitType> {
    match (l, r) {
        (JitType::Int, JitType::Int) => Some(JitType::Int),
        (JitType::Float, JitType::Float) => Some(JitType::Float),
        // Mixed Int & Float: comparison/pow/arith promote to Float unless dynamic exact int.
        // Fall back to VM for mixed Int/Float `+ - * / % **` except when both are Float or both Int,
        // wait: if `f` is `Float` and `i` is `Int`, Rush uses `eval_int_binary` when `f` is safe exact int!
        // Rejecting mixed Int/Float arithmetic cleanly falls back to VM unless coerced.
        (JitType::Vec(da), JitType::Vec(db))
            if da == db && matches!(op, Opcode::Add | Opcode::Sub) =>
        {
            Some(JitType::Vec(*da))
        }
        (JitType::Vec(d), r) if is_num(r) && matches!(op, Opcode::Mul | Opcode::Div) => {
            Some(JitType::Vec(*d))
        }
        (l, JitType::Vec(d)) if is_num(l) && matches!(op, Opcode::Mul) => Some(JitType::Vec(*d)),
        _ => None,
    }
}

fn struct_field_compatible(expected: &JitType, actual: &JitType) -> bool {
    expected == actual
        || matches!(
            (expected, actual),
            (JitType::Int, JitType::Float) | (JitType::Float, JitType::Int)
        )
}

pub(crate) fn resolve_member_get(
    target: &JitType,
    field: &str,
    structs: &[JitStructInfo],
) -> Option<JitType> {
    match target {
        JitType::Struct(desc_idx) => {
            let sinfo = structs.get(*desc_idx as usize)?;
            let idx = sinfo
                .desc
                .fields
                .iter()
                .position(|(name, _)| name == field)?;
            Some(sinfo.field_types[idx].clone())
        }
        JitType::Vec(dim) => {
            let swizzle_len = field.len();
            if !(1..=4).contains(&swizzle_len) {
                return None;
            }
            let valid = if field.bytes().all(|b| matches!(b, b'w'..=b'z')) {
                field.bytes().all(|b| match b {
                    b'x' => *dim >= 1,
                    b'y' => *dim >= 2,
                    b'z' => *dim >= 3,
                    b'w' => *dim >= 4,
                    _ => false,
                })
            } else if field
                .bytes()
                .all(|b| matches!(b, b'r' | b'g' | b'b' | b'a'))
            {
                field.bytes().all(|b| match b {
                    b'r' => *dim >= 1,
                    b'g' => *dim >= 2,
                    b'b' => *dim >= 3,
                    b'a' => *dim >= 4,
                    _ => false,
                })
            } else {
                false
            };
            if !valid {
                return None;
            }
            if swizzle_len == 1 {
                Some(JitType::Float)
            } else {
                Some(JitType::Vec(swizzle_len as u8))
            }
        }
        _ => None,
    }
}
