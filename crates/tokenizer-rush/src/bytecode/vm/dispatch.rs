//! Core bytecode instruction dispatch loop.
use super::builtins::is_higher_order_builtin;
use super::{CallFrame, StructVmContract, Vm};
use crate::bytecode::downcast_closure;
use crate::bytecode::iterator::BytecodeIterator;
use crate::bytecode::opcode::{BytecodeClosure, Opcode, PathTarget, Upvalue};
use crate::ops::{format_value_for_display, is_truthy};
use crate::runtime::builtins::{lookup_builtin, range_bounds};
use crate::runtime::{int_f64_cmp, int_f64_eq};
use crate::{InlineVec, RecordMap, RuntimeError, UserData, Value, ValueType};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

#[inline]
fn contains_userdata(value: &Value<'static>) -> bool {
    match value {
        Value::UserData(_) => true,
        Value::Record(fields) => fields.values_slice().iter().any(contains_userdata),
        Value::List(items) | Value::Tuple(items) => items.iter().any(contains_userdata),
        _ => false,
    }
}

#[inline]
fn validate_and_coerce_struct_fields(
    values: &mut [Value<'static>],
    fields: &[(String, ValueType)],
) -> Result<(), &'static str> {
    for (val, (_, ty)) in values.iter_mut().zip(fields) {
        if !ty.accepts(val) {
            return Err("Struct fields do not match declaration");
        }
        if matches!(
            (ty, &*val),
            (ValueType::Int, Value::Number(_))
                | (ValueType::Number, Value::Int(_))
                | (
                    ValueType::List(_)
                        | ValueType::Tuple(_)
                        | ValueType::Option(_)
                        | ValueType::Result(..),
                    _,
                )
        ) {
            let v = std::mem::replace(val, Value::Null);
            *val = v.coerce_for_type(ty);
        }
    }
    Ok(())
}

#[inline(always)]
fn read_finite_f64(val: &Value<'static>, span: Span, vm: &Vm<'_>) -> Result<f64, RuntimeError> {
    let Some(n) = val.as_f64() else {
        return Err(vm.error(span, "Vector components must be numbers"));
    };
    if !n.is_finite() {
        return Err(vm.error(span, "Non-finite vector result"));
    }
    Ok(n)
}

impl<'c> Vm<'c> {
    pub(super) fn execute_to_depth(
        &mut self,
        target_depth: usize,
    ) -> Result<Value<'static>, RuntimeError> {
        let mut fuel = self.fuel;
        let result = self.execute_to_depth_loop(target_depth, &mut fuel);
        self.fuel = fuel;
        result
    }

    fn execute_to_depth_loop(
        &mut self,
        target_depth: usize,
        fuel: &mut usize,
    ) -> Result<Value<'static>, RuntimeError> {
        while self.frames.len() > target_depth {
            let mut frame_idx = self.frames.len() - 1;
            let current_closure: Rc<BytecodeClosure> = self.frames[frame_idx].closure.clone();
            let chunk = &current_closure.function.chunk;
            let code = chunk.code.as_slice();
            let mut stack_base = self.frames[frame_idx].stack_base;
            let mut ip = self.frames[frame_idx].ip;

            loop {
                if *fuel == 0 {
                    self.frames[frame_idx].ip = ip;
                    let span = chunk.spans.get(ip).copied().unwrap_or(Span::new(0, 0));
                    return Err(self.error(span, "Execution limit exceeded"));
                }
                *fuel -= 1;

                if (*fuel & 0x3FF) == 0
                    && let Some(cancel) = self.cancel
                    && cancel.is_cancelled()
                {
                    self.frames[frame_idx].ip = ip;
                    let span = chunk.spans.get(ip).copied().unwrap_or(Span::new(0, 0));
                    return Err(self.error(span, "Execution cancelled"));
                }

                if ip >= code.len() {
                    let mut ret_val = self.stack.pop().unwrap_or(Value::Null);
                    let exiting = self.frames.pop().unwrap();
                    let coerce_int = exiting.coerce_int;
                    self.unwind_frame(exiting);
                    if coerce_int {
                        self.coerce_int_in_place(&mut ret_val, Span::new(0, 0))?;
                    }
                    if self.frames.len() == target_depth {
                        return Ok(ret_val);
                    }
                    self.stack.push(ret_val);
                    let caller_idx = self.frames.len() - 1;
                    if Rc::ptr_eq(&self.frames[caller_idx].closure, &current_closure) {
                        frame_idx = caller_idx;
                        stack_base = self.frames[caller_idx].stack_base;
                        ip = self.frames[caller_idx].ip;
                        continue;
                    }
                    break;
                }

                let instr_ip = ip;
                let op = code[instr_ip];
                ip += 1;

                match op {
                    Opcode::Constant(idx) => {
                        let val = chunk.constants[idx as usize].clone();
                        // A constant-folded record literal is still evaluated on
                        // every hit, so charge it like the tree-walk literal
                        // instead of letting it bypass the collection budgets.
                        if matches!(val, Value::Record(_)) {
                            self.charge_produced(&val, chunk.spans[instr_ip])?;
                        }
                        self.stack.push(val);
                    }
                    Opcode::Null => self.stack.push(Value::Null),
                    Opcode::True => self.stack.push(Value::Bool(true)),
                    Opcode::False => self.stack.push(Value::Bool(false)),
                    Opcode::Pop => {
                        self.stack.pop();
                    }
                    Opcode::Dup => {
                        let top = self.stack.last().cloned().unwrap_or(Value::Null);
                        self.stack.push(top);
                    }
                    Opcode::GetLocal(slot) => {
                        let idx = stack_base + slot as usize;
                        let val = self.stack.get(idx).cloned().unwrap_or(Value::Null);
                        self.stack.push(val);
                    }
                    Opcode::SetLocal(slot) => {
                        let val = self.stack.last().cloned().unwrap_or(Value::Null);
                        let idx = stack_base + slot as usize;
                        if idx >= self.stack.len() {
                            self.stack.resize(idx + 1, Value::Null);
                        }
                        self.stack[idx] = val;
                    }
                    Opcode::StoreLocal(slot) => {
                        let val = self.stack.pop().unwrap_or(Value::Null);
                        let idx = stack_base + slot as usize;
                        if idx >= self.stack.len() {
                            self.stack.resize(idx + 1, Value::Null);
                        }
                        self.stack[idx] = val;
                    }
                    Opcode::CoerceIntLocal(slot) => {
                        let idx = stack_base + slot as usize;
                        if !matches!(self.stack.get(idx), Some(Value::Int(_))) {
                            let span = chunk.spans[instr_ip];
                            let mut val = std::mem::replace(&mut self.stack[idx], Value::Null);
                            if let Err(e) = self.coerce_int_in_place(&mut val, span) {
                                self.stack[idx] = val;
                                self.frames[frame_idx].ip = ip;
                                return Err(e);
                            }
                            self.stack[idx] = val;
                        }
                    }
                    Opcode::GetBuiltin(builtin) => {
                        self.stack.push(Value::Builtin(builtin));
                    }
                    Opcode::CallBuiltin(builtin, arg_count) => {
                        let span = chunk.spans[instr_ip];
                        if builtin == crate::Builtin::ArenaRun && arg_count == 2 {
                            let callback = self.stack.pop().unwrap();
                            let descriptor = self.stack.pop().unwrap();
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let res = self.exec_arena_run_parts(&descriptor, &callback, span);
                            *fuel = self.fuel;
                            self.stack.push(res?);
                        } else {
                            let arg_start = self.stack.len() - arg_count;
                            if !is_higher_order_builtin(builtin) {
                                let res = self.eval_pure_builtin_checked(
                                    builtin,
                                    &self.stack[arg_start..],
                                    span,
                                )?;
                                self.stack.truncate(arg_start);
                                self.stack.push(res);
                            } else {
                                let args: Vec<_> = self.stack.drain(arg_start..).collect();
                                self.frames[frame_idx].ip = ip;
                                self.fuel = *fuel;
                                let res = self.call_builtin(builtin, &args, span);
                                *fuel = self.fuel;
                                self.stack.push(res?);
                            }
                        }
                    }
                    Opcode::GetUpvalue(idx) => {
                        let cell = &current_closure.upvalues[idx as usize];
                        let val = match &*cell.borrow() {
                            Upvalue::Open(slot) => {
                                self.stack.get(*slot).cloned().unwrap_or(Value::Null)
                            }
                            Upvalue::Closed(v) => v.clone(),
                        };
                        self.stack.push(val);
                    }
                    Opcode::SetUpvalue(idx) => {
                        let val = self.stack.last().cloned().unwrap_or(Value::Null);
                        let cell = &current_closure.upvalues[idx as usize];
                        let mut borrow = cell.borrow_mut();
                        match &mut *borrow {
                            Upvalue::Open(slot) => {
                                let slot = *slot;
                                if slot >= self.stack.len() {
                                    self.stack.resize(slot + 1, Value::Null);
                                }
                                self.stack[slot] = val;
                            }
                            Upvalue::Closed(v) => *v = val,
                        }
                    }
                    Opcode::StoreUpvalue(idx) => {
                        let val = self.stack.pop().unwrap_or(Value::Null);
                        let cell = &current_closure.upvalues[idx as usize];
                        let mut borrow = cell.borrow_mut();
                        match &mut *borrow {
                            Upvalue::Open(slot) => {
                                let slot = *slot;
                                if slot >= self.stack.len() {
                                    self.stack.resize(slot + 1, Value::Null);
                                }
                                self.stack[slot] = val;
                            }
                            Upvalue::Closed(v) => *v = val,
                        }
                    }
                    Opcode::IndexSetUpvalue(upval_idx) => {
                        let val = self.stack.pop().unwrap();
                        let idx = self.stack.pop().unwrap();
                        let cell = &current_closure.upvalues[upval_idx as usize];
                        let mut borrow = cell.borrow_mut();
                        let err = match &mut *borrow {
                            Upvalue::Open(s) => {
                                let slot = *s;
                                Self::mutate_index(&mut self.stack[slot], &idx, val.clone())
                            }
                            Upvalue::Closed(c) => Self::mutate_index(c, &idx, val.clone()),
                        };
                        drop(borrow);
                        if let Some(msg) = err {
                            return Err(self.error(chunk.spans[instr_ip], msg));
                        }
                        self.stack.push(val);
                    }
                    Opcode::MemberSetUpvalue(upval_idx, field_idx) => {
                        let val = self.stack.pop().unwrap();
                        let cell = &current_closure.upvalues[upval_idx as usize];
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let check_structs = !self.struct_contracts.is_empty();
                        let mut backup = None;
                        let err = {
                            let mut borrow = cell.borrow_mut();
                            match &mut *borrow {
                                Upvalue::Open(s) => {
                                    let slot = *s;
                                    if check_structs && contains_userdata(&self.stack[slot]) {
                                        backup = Some(self.stack[slot].clone());
                                    }
                                    Self::mutate_member(
                                        &mut self.stack[slot],
                                        field_name,
                                        val.clone(),
                                        Some(ic_cell),
                                    )
                                }
                                Upvalue::Closed(c) => {
                                    if check_structs && contains_userdata(c) {
                                        backup = Some(c.clone());
                                    }
                                    Self::mutate_member(c, field_name, val.clone(), Some(ic_cell))
                                }
                            }
                        };
                        if let Some(msg) = err {
                            return Err(self.error(chunk.spans[instr_ip], msg));
                        }
                        if let Some(prev) = backup {
                            let span = chunk.spans[instr_ip];
                            let mut container = {
                                let borrow = cell.borrow();
                                match &*borrow {
                                    Upvalue::Open(s) => self.stack[*s].clone(),
                                    Upvalue::Closed(c) => c.clone(),
                                }
                            };
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let vres = self.validate_container_structs(&mut container, span);
                            *fuel = self.fuel;
                            match vres {
                                Ok(()) => {
                                    let mut borrow = cell.borrow_mut();
                                    match &mut *borrow {
                                        Upvalue::Open(s) => self.stack[*s] = container,
                                        Upvalue::Closed(c) => *c = container,
                                    }
                                }
                                Err(e) => {
                                    let mut borrow = cell.borrow_mut();
                                    match &mut *borrow {
                                        Upvalue::Open(s) => self.stack[*s] = prev,
                                        Upvalue::Closed(c) => *c = prev,
                                    }
                                    return Err(e);
                                }
                            }
                        }
                        self.stack.push(val);
                    }
                    Opcode::GetPath {
                        target,
                        depth,
                        member_mask,
                    } => {
                        let depth = depth as usize;
                        let keys_start = self.stack.len() - depth;
                        let span = chunk.spans[instr_ip];
                        let val = match target {
                            PathTarget::Local(slot) => {
                                let target_slot = stack_base + slot as usize;
                                Self::read_path_vm(
                                    &self.stack[target_slot],
                                    &self.stack[keys_start..],
                                    member_mask,
                                    0,
                                )
                            }
                            PathTarget::Upvalue(upval_idx) => {
                                let cell = &current_closure.upvalues[upval_idx as usize];
                                let borrow = cell.borrow();
                                match &*borrow {
                                    Upvalue::Open(s) => Self::read_path_vm(
                                        &self.stack[*s],
                                        &self.stack[keys_start..],
                                        member_mask,
                                        0,
                                    ),
                                    Upvalue::Closed(c) => Self::read_path_vm(
                                        c,
                                        &self.stack[keys_start..],
                                        member_mask,
                                        0,
                                    ),
                                }
                            }
                            PathTarget::Global(name_idx) => {
                                let name = Self::const_str(chunk, name_idx);
                                let Some(root) = self.globals.get(name) else {
                                    return Err(self.error(span, format!("Unknown name: {name}")));
                                };
                                Self::read_path_vm(root, &self.stack[keys_start..], member_mask, 0)
                            }
                        };
                        match val {
                            Ok(v) => self.stack.push(v),
                            Err(msg) => return Err(self.error(span, msg)),
                        }
                    }
                    Opcode::SetPath {
                        target,
                        depth,
                        member_mask,
                    } => {
                        let val = self.stack.pop().unwrap();
                        let depth = depth as usize;
                        let keys_start = self.stack.len() - depth;
                        let keys: Vec<Value<'static>> = self.stack.drain(keys_start..).collect();
                        let span = chunk.spans[instr_ip];
                        let check_structs = !self.struct_contracts.is_empty();
                        match target {
                            PathTarget::Local(slot) => {
                                let target_slot = stack_base + slot as usize;
                                let backup = (check_structs
                                    && contains_userdata(&self.stack[target_slot]))
                                .then(|| self.stack[target_slot].clone());
                                if let Some(msg) = Self::mutate_path_vm(
                                    &mut self.stack[target_slot],
                                    &keys,
                                    member_mask,
                                    0,
                                    val.clone(),
                                ) {
                                    if let Some(prev) = backup {
                                        self.stack[target_slot] = prev;
                                    }
                                    return Err(self.error(span, msg));
                                }
                                if let Some(prev) = backup {
                                    let mut updated = self.stack[target_slot].clone();
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let vres = self.validate_container_structs(&mut updated, span);
                                    *fuel = self.fuel;
                                    match vres {
                                        Ok(()) => self.stack[target_slot] = updated,
                                        Err(e) => {
                                            self.stack[target_slot] = prev;
                                            return Err(e);
                                        }
                                    }
                                }
                            }
                            PathTarget::Upvalue(upval_idx) => {
                                let cell = &current_closure.upvalues[upval_idx as usize];
                                let mut backup = None;
                                let err = {
                                    let mut borrow = cell.borrow_mut();
                                    match &mut *borrow {
                                        Upvalue::Open(s) => {
                                            let slot = *s;
                                            if check_structs && contains_userdata(&self.stack[slot])
                                            {
                                                backup = Some(self.stack[slot].clone());
                                            }
                                            Self::mutate_path_vm(
                                                &mut self.stack[slot],
                                                &keys,
                                                member_mask,
                                                0,
                                                val.clone(),
                                            )
                                        }
                                        Upvalue::Closed(c) => {
                                            if check_structs && contains_userdata(c) {
                                                backup = Some(c.clone());
                                            }
                                            Self::mutate_path_vm(
                                                c,
                                                &keys,
                                                member_mask,
                                                0,
                                                val.clone(),
                                            )
                                        }
                                    }
                                };
                                if let Some(msg) = err {
                                    if let Some(prev) = backup {
                                        let mut borrow = cell.borrow_mut();
                                        match &mut *borrow {
                                            Upvalue::Open(s) => self.stack[*s] = prev,
                                            Upvalue::Closed(c) => *c = prev,
                                        }
                                    }
                                    return Err(self.error(span, msg));
                                }
                                if let Some(prev) = backup {
                                    let mut container = {
                                        let borrow = cell.borrow();
                                        match &*borrow {
                                            Upvalue::Open(s) => self.stack[*s].clone(),
                                            Upvalue::Closed(c) => c.clone(),
                                        }
                                    };
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let vres =
                                        self.validate_container_structs(&mut container, span);
                                    *fuel = self.fuel;
                                    match vres {
                                        Ok(()) => {
                                            let mut borrow = cell.borrow_mut();
                                            match &mut *borrow {
                                                Upvalue::Open(s) => self.stack[*s] = container,
                                                Upvalue::Closed(c) => *c = container,
                                            }
                                        }
                                        Err(e) => {
                                            let mut borrow = cell.borrow_mut();
                                            match &mut *borrow {
                                                Upvalue::Open(s) => self.stack[*s] = prev,
                                                Upvalue::Closed(c) => *c = prev,
                                            }
                                            return Err(e);
                                        }
                                    }
                                }
                            }
                            PathTarget::Global(name_idx) => {
                                let name = Self::const_str(chunk, name_idx).to_string();
                                let backup = {
                                    let Some(root) = self.globals.get_mut(&name) else {
                                        return Err(
                                            self.error(span, format!("Unknown name: {name}"))
                                        );
                                    };
                                    let bk = (check_structs && contains_userdata(root))
                                        .then(|| root.clone());
                                    if let Some(msg) = Self::mutate_path_vm(
                                        root,
                                        &keys,
                                        member_mask,
                                        0,
                                        val.clone(),
                                    ) {
                                        if let Some(prev) = bk {
                                            *root = prev;
                                        }
                                        return Err(self.error(span, msg));
                                    }
                                    bk
                                };
                                if let Some(prev) = backup {
                                    let mut updated = self.globals.get(&name).unwrap().clone();
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let vres = self.validate_container_structs(&mut updated, span);
                                    *fuel = self.fuel;
                                    match vres {
                                        Ok(()) => {
                                            self.globals.insert(name, updated);
                                        }
                                        Err(e) => {
                                            self.globals.insert(name, prev);
                                            return Err(e);
                                        }
                                    }
                                }
                            }
                        }
                        self.stack.push(val);
                    }
                    Opcode::MakeClosure(fn_idx) => {
                        let target_fn = chunk.functions[fn_idx as usize].clone();
                        let mut upvals = Vec::with_capacity(target_fn.upvalue_descriptors.len());
                        for desc in &target_fn.upvalue_descriptors {
                            if desc.is_local {
                                let slot = stack_base + desc.index as usize;
                                let upval =
                                    if let Some(existing) = self.open_upvalues.iter().find(
                                        |u| matches!(*u.borrow(), Upvalue::Open(s) if s == slot),
                                    ) {
                                        existing.clone()
                                    } else {
                                        let created = Rc::new(RefCell::new(Upvalue::Open(slot)));
                                        self.open_upvalues.push(created.clone());
                                        created
                                    };
                                upvals.push(upval);
                            } else {
                                let parent_upval =
                                    current_closure.upvalues[desc.index as usize].clone();
                                upvals.push(parent_upval);
                            }
                        }
                        let closure = BytecodeClosure {
                            function: target_fn,
                            upvalues: upvals,
                        };
                        self.stack.push(Value::BytecodeFunction(Rc::new(closure)));
                    }
                    Opcode::GetGlobal(name_idx) => {
                        let name = Self::const_str(chunk, name_idx);
                        if let Some(val) = self.globals.get(name) {
                            self.stack.push(val.clone());
                        } else if let Some(builtin) = lookup_builtin(name) {
                            self.stack.push(Value::Builtin(builtin));
                        } else {
                            let err_msg = format!("Undefined variable '{name}'");
                            return Err(self.error(chunk.spans[instr_ip], err_msg));
                        }
                    }
                    Opcode::SetGlobal(name_idx) => {
                        let name = Self::const_str(chunk, name_idx).to_string();
                        let val = self.stack.last().cloned().unwrap_or(Value::Null);
                        self.globals.insert(name, val);
                    }
                    Opcode::Add
                    | Opcode::Sub
                    | Opcode::Mul
                    | Opcode::Div
                    | Opcode::Mod
                    | Opcode::Pow
                    | Opcode::BitAnd
                    | Opcode::BitXor
                    | Opcode::Shl
                    | Opcode::Shr
                    | Opcode::Neg
                    | Opcode::Pos
                    | Opcode::BitNot
                    | Opcode::CoerceInt
                    | Opcode::Not
                    | Opcode::Equal
                    | Opcode::NotEqual
                    | Opcode::Less
                    | Opcode::LessEqual
                    | Opcode::Greater
                    | Opcode::GreaterEqual
                    | Opcode::AddImm(_)
                    | Opcode::SubImm(_)
                    | Opcode::MulImm(_)
                    | Opcode::ModImm(_)
                    | Opcode::EqualImm(_)
                    | Opcode::LessImm(_)
                    | Opcode::LessEqualImm(_)
                    | Opcode::GreaterImm(_)
                    | Opcode::GreaterEqualImm(_)
                    | Opcode::LocalAddImm(_, _)
                    | Opcode::LocalSubImm(_, _)
                    | Opcode::LocalMulImm(_, _)
                    | Opcode::LocalModImm(_, _)
                    | Opcode::LocalEqualImm(_, _)
                    | Opcode::LocalLessImm(_, _)
                    | Opcode::LocalLessEqualImm(_, _)
                    | Opcode::AddIntImm(_)
                    | Opcode::SubIntImm(_)
                    | Opcode::MulIntImm(_)
                    | Opcode::ModIntImm(_)
                    | Opcode::BitAndIntImm(_)
                    | Opcode::BitXorIntImm(_)
                    | Opcode::ShlIntImm(_)
                    | Opcode::ShrIntImm(_)
                    | Opcode::EqualIntImm(_)
                    | Opcode::LessIntImm(_)
                    | Opcode::LessEqualIntImm(_)
                    | Opcode::GreaterIntImm(_)
                    | Opcode::GreaterEqualIntImm(_)
                    | Opcode::LocalAddIntImm(_, _)
                    | Opcode::LocalSubIntImm(_, _)
                    | Opcode::LocalMulIntImm(_, _)
                    | Opcode::LocalModIntImm(_, _)
                    | Opcode::LocalBitAndIntImm(_, _)
                    | Opcode::LocalEqualIntImm(_, _)
                    | Opcode::LocalLessIntImm(_, _)
                    | Opcode::LocalLessEqualIntImm(_, _)
                    | Opcode::AddAssignLocal(_)
                    | Opcode::StoreAddLocal(_)
                    | Opcode::AddAssignLocalImm(_, _)
                    | Opcode::StoreAddLocalImm(_, _)
                    | Opcode::AddAssignLocalIntImm(_, _)
                    | Opcode::StoreAddLocalIntImm(_, _) => {
                        self.exec_numeric_op(op, stack_base, chunk.spans[instr_ip])?;
                    }
                    Opcode::Jump(target) => {
                        ip = target;
                    }
                    Opcode::JumpIfFalse(target) => {
                        let span = chunk.spans[instr_ip];
                        match self.stack.pop() {
                            Some(Value::Bool(false)) => ip = target,
                            Some(Value::Bool(true)) => {}
                            _ => {
                                return Err(self.error(span, "Condition must be boolean"));
                            }
                        }
                    }
                    Opcode::RequireBool(kind) => {
                        if !matches!(self.stack.last(), Some(Value::Bool(_))) {
                            return Err(self.error(chunk.spans[instr_ip], kind.message()));
                        }
                    }
                    Opcode::JumpIfFalseLocalLessImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Number(a)) => *a < imm,
                            Some(Value::Int(a)) => int_f64_cmp(*a, imm).is_some_and(|o| o.is_lt()),
                            Some(other) => {
                                let res = self.eval_binary(
                                    "<",
                                    other.clone(),
                                    Value::Number(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for <")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseLocalLessEqualImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Number(a)) => *a <= imm,
                            Some(Value::Int(a)) => int_f64_cmp(*a, imm).is_some_and(|o| o.is_le()),
                            Some(other) => {
                                let res = self.eval_binary(
                                    "<=",
                                    other.clone(),
                                    Value::Number(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for <=")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseLocalEqualImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Number(a)) => *a == imm,
                            Some(Value::Int(a)) => int_f64_eq(*a, imm),
                            Some(other) => {
                                let res = self.eval_binary(
                                    "==",
                                    other.clone(),
                                    Value::Number(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for ==")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseEqualImm { imm, target } => {
                        let left = self.stack.pop().unwrap();
                        let cond = match &left {
                            Value::Number(a) => *a == imm,
                            Value::Int(a) => int_f64_eq(*a, imm),
                            _ => {
                                let res = self.eval_binary(
                                    "==",
                                    left,
                                    Value::Number(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseLocalLessIntImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Int(a)) => *a < imm,
                            Some(other) => {
                                let res = self.eval_binary(
                                    "<",
                                    other.clone(),
                                    Value::Int(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for <")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseLocalLessEqualIntImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Int(a)) => *a <= imm,
                            Some(other) => {
                                let res = self.eval_binary(
                                    "<=",
                                    other.clone(),
                                    Value::Int(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for <=")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseLocalEqualIntImm { slot, imm, target } => {
                        let idx = stack_base + slot as usize;
                        let cond = match self.stack.get(idx) {
                            Some(Value::Int(a)) => *a == imm,
                            Some(other) => {
                                let res = self.eval_binary(
                                    "==",
                                    other.clone(),
                                    Value::Int(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                            None => {
                                return Err(
                                    self.error(chunk.spans[instr_ip], "Invalid operands for ==")
                                );
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfFalseEqualIntImm { imm, target } => {
                        let left = self.stack.pop().unwrap();
                        let cond = match &left {
                            Value::Int(a) => *a == imm,
                            _ => {
                                let res = self.eval_binary(
                                    "==",
                                    left,
                                    Value::Int(imm),
                                    chunk.spans[instr_ip],
                                )?;
                                is_truthy(&res)
                            }
                        };
                        if !cond {
                            ip = target;
                        }
                    }
                    Opcode::JumpIfTrue(target) => {
                        let span = chunk.spans[instr_ip];
                        match self.stack.pop() {
                            Some(Value::Bool(true)) => ip = target,
                            Some(Value::Bool(false)) => {}
                            _ => {
                                return Err(self.error(span, "Condition must be boolean"));
                            }
                        }
                    }
                    Opcode::MakeVec2 => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - 2;
                        let x = read_finite_f64(&self.stack[start], span, self)?;
                        let y = read_finite_f64(&self.stack[start + 1], span, self)?;
                        self.stack.truncate(start + 1);
                        self.stack[start] = Value::Vector(InlineVec::vec2(x, y));
                    }
                    Opcode::MakeVec3 => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - 3;
                        let x = read_finite_f64(&self.stack[start], span, self)?;
                        let y = read_finite_f64(&self.stack[start + 1], span, self)?;
                        let z = read_finite_f64(&self.stack[start + 2], span, self)?;
                        self.stack.truncate(start + 1);
                        self.stack[start] = Value::Vector(InlineVec::vec3(x, y, z));
                    }
                    Opcode::MakeVec4 => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - 4;
                        let x = read_finite_f64(&self.stack[start], span, self)?;
                        let y = read_finite_f64(&self.stack[start + 1], span, self)?;
                        let z = read_finite_f64(&self.stack[start + 2], span, self)?;
                        let w = read_finite_f64(&self.stack[start + 3], span, self)?;
                        self.stack.truncate(start + 1);
                        self.stack[start] = Value::Vector(InlineVec::vec4(x, y, z, w));
                    }
                    Opcode::DotVec => {
                        let b = self.stack.pop().unwrap();
                        let span = chunk.spans[instr_ip];
                        let Some(slot) = self.stack.last_mut() else {
                            return Err(self.error(span, "Invalid mathematical arguments"));
                        };
                        if let (Value::Vector(va), Value::Vector(vb)) = (&*slot, &b)
                            && va.len() == vb.len()
                        {
                            let sum = crate::simd_math::vec_dot(
                                *va.raw_data(),
                                *vb.raw_data(),
                                va.len(),
                            );
                            if !sum.is_finite() {
                                return Err(self.error(span, "Non-finite mathematical result"));
                            }
                            *slot = Value::Number(sum);
                        } else {
                            return Err(self.error(span, "Invalid mathematical arguments"));
                        }
                    }
                    Opcode::BuildList(count) => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - count;
                        let items = self.stack.drain(start..).collect();
                        let value = Value::List(items);
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::BuildTuple(count) => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - count;
                        let items = self.stack.drain(start..).collect();
                        let value = Value::Tuple(items);
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::BuildRecord(count) => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - (count * 2);
                        let mut pairs = Vec::with_capacity(count);
                        let mut seen = std::collections::HashSet::with_capacity(count);
                        let mut iter = self.stack.drain(start..);
                        while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                            let Value::String(key) = k else {
                                drop(iter);
                                return Err(self.error(span, "Record key must be a string"));
                            };
                            if !seen.insert(key.clone()) {
                                drop(iter);
                                return Err(self.error(span, "Duplicate record field"));
                            }
                            pairs.push((key, v));
                        }
                        drop(iter);
                        let value = Value::Record(RecordMap::from_unique_entries(pairs));
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::BuildRecordShape(shape_idx) => {
                        let span = chunk.spans[instr_ip];
                        let desc = &chunk.record_shapes[shape_idx as usize];
                        let len = desc.shape.len();
                        let shape = desc.shape.clone();
                        let start = self.stack.len() - len;
                        let rec = if let Some(perm) = &desc.source_to_slot {
                            let mut sorted_vals = vec![Value::Null; len];
                            for (src_i, val) in self.stack.drain(start..).enumerate() {
                                sorted_vals[perm[src_i]] = val;
                            }
                            RecordMap::from_shape_and_values(shape, sorted_vals)
                        } else {
                            RecordMap::from_shape_and_iter(shape, self.stack.drain(start..))
                        };
                        let value = Value::Record(rec);
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::ConstructStruct {
                        desc_idx,
                        shape_idx,
                    } => {
                        let struct_desc = &chunk.struct_descriptors[desc_idx as usize];
                        let shape_desc = &chunk.record_shapes[shape_idx as usize];
                        let len = struct_desc.fields.len();
                        let bytes = len.saturating_mul(std::mem::size_of::<Value>());
                        if bytes > 0 && self.memory.charge_allocated(bytes).is_err() {
                            return Err(
                                self.error(chunk.spans[instr_ip], "Allocation limit exceeded")
                            );
                        }
                        let start = self.stack.len() - len;
                        let rec = if let Some(perm) = &shape_desc.source_to_slot {
                            let mut sorted_vals = vec![Value::Null; len];
                            for (src_i, val) in self.stack.drain(start..).enumerate() {
                                sorted_vals[perm[src_i]] = val;
                            }
                            validate_and_coerce_struct_fields(
                                &mut sorted_vals,
                                &struct_desc.fields,
                            )
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                            RecordMap::from_shape_and_values(struct_desc.shape.clone(), sorted_vals)
                        } else {
                            let res = validate_and_coerce_struct_fields(
                                &mut self.stack[start..],
                                &struct_desc.fields,
                            );
                            if let Err(msg) = res {
                                self.stack.truncate(start);
                                return Err(self.error(chunk.spans[instr_ip], msg));
                            }
                            RecordMap::from_shape_and_iter(
                                struct_desc.shape.clone(),
                                self.stack.drain(start..),
                            )
                        };
                        if self.has_struct_validators
                            && let Some(validator) = self
                                .struct_contracts
                                .get(&struct_desc.type_name)
                                .and_then(|c| c.validator.clone())
                        {
                            let span = chunk.spans[instr_ip];
                            let arg = Value::Record(rec.clone());
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let res = self.run_closure(&validator, &[arg]);
                            *fuel = self.fuel;
                            res.map_err(|mut e| {
                                e.span = span;
                                e
                            })?;
                        }
                        self.stack.push(Value::UserData(Box::new(UserData {
                            type_name: struct_desc.type_name.clone(),
                            variant: None,
                            values: vec![Value::Record(rec)],
                        })));
                    }
                    Opcode::IndexGet => {
                        let idx = self.stack.pop().unwrap();
                        let obj = self.stack.pop().unwrap();
                        let val = Self::read_index(&obj, &idx)
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::LocalIndexGet(slot) => {
                        let idx = self.stack.pop().unwrap();
                        let target_slot = stack_base + slot as usize;
                        let val = Self::read_index(&self.stack[target_slot], &idx)
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::UpvalueIndexGet(upval_idx) => {
                        let idx = self.stack.pop().unwrap();
                        let upval = current_closure.upvalues[upval_idx as usize].borrow();
                        let val_res = match &*upval {
                            Upvalue::Open(slot_idx) => {
                                Self::read_index(&self.stack[*slot_idx], &idx)
                            }
                            Upvalue::Closed(container) => Self::read_index(container, &idx),
                        };
                        drop(upval);
                        let val = val_res.map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::IndexSet(slot) => {
                        let val = self.stack.pop().unwrap();
                        let idx = self.stack.pop().unwrap();
                        let target_slot = stack_base + slot as usize;
                        if let Some(msg) =
                            Self::mutate_index(&mut self.stack[target_slot], &idx, val.clone())
                        {
                            return Err(self.error(chunk.spans[instr_ip], msg));
                        }
                        self.stack.push(val);
                    }
                    Opcode::StoreIndexSet(slot) => {
                        let val = self.stack.pop().unwrap();
                        let idx = self.stack.pop().unwrap();
                        let target_slot = stack_base + slot as usize;
                        if let Some(msg) =
                            Self::mutate_index(&mut self.stack[target_slot], &idx, val)
                        {
                            return Err(self.error(chunk.spans[instr_ip], msg));
                        }
                    }
                    Opcode::MemberGet(field_idx) => {
                        let obj = self.stack.pop().unwrap();
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let val = Self::read_member(&obj, field_name, ic_cell)
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::LocalMemberGet(slot, field_idx) => {
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let target_slot = stack_base + slot as usize;
                        let val = Self::read_member(&self.stack[target_slot], field_name, ic_cell)
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::UpvalueMemberGet(upval_idx, field_idx) => {
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let upval = current_closure.upvalues[upval_idx as usize].borrow();
                        let val_res = match &*upval {
                            Upvalue::Open(slot_idx) => {
                                Self::read_member(&self.stack[*slot_idx], field_name, ic_cell)
                            }
                            Upvalue::Closed(container) => {
                                Self::read_member(container, field_name, ic_cell)
                            }
                        };
                        drop(upval);
                        let val = val_res.map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.push(val);
                    }
                    Opcode::MemberSet(slot, field_idx) => {
                        let val = self.stack.pop().unwrap();
                        let target_slot = stack_base + slot as usize;
                        let backup = (!self.struct_contracts.is_empty()
                            && matches!(self.stack[target_slot], Value::UserData(_)))
                        .then(|| self.stack[target_slot].clone());
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let span = chunk.spans[instr_ip];
                        if let Some(msg) = Self::mutate_member(
                            &mut self.stack[target_slot],
                            field_name,
                            val.clone(),
                            Some(ic_cell),
                        ) {
                            return Err(self.error(span, msg));
                        }
                        if let Some(prev) = backup {
                            let mut updated = self.stack[target_slot].clone();
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let vres = self.validate_container_structs(&mut updated, span);
                            *fuel = self.fuel;
                            match vres {
                                Ok(()) => self.stack[target_slot] = updated,
                                Err(e) => {
                                    self.stack[target_slot] = prev;
                                    return Err(e);
                                }
                            }
                        }
                        self.stack.push(val);
                    }
                    Opcode::StoreMemberSet(slot, field_idx) => {
                        let val = self.stack.pop().unwrap();
                        let target_slot = stack_base + slot as usize;
                        let backup = (!self.struct_contracts.is_empty()
                            && matches!(self.stack[target_slot], Value::UserData(_)))
                        .then(|| self.stack[target_slot].clone());
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let span = chunk.spans[instr_ip];
                        if let Some(msg) = Self::mutate_member(
                            &mut self.stack[target_slot],
                            field_name,
                            val,
                            Some(ic_cell),
                        ) {
                            return Err(self.error(span, msg));
                        }
                        if let Some(prev) = backup {
                            let mut updated = self.stack[target_slot].clone();
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let vres = self.validate_container_structs(&mut updated, span);
                            *fuel = self.fuel;
                            match vres {
                                Ok(()) => self.stack[target_slot] = updated,
                                Err(e) => {
                                    self.stack[target_slot] = prev;
                                    return Err(e);
                                }
                            }
                        }
                    }
                    Opcode::Interpolate(count) => {
                        let span = chunk.spans[instr_ip];
                        let start = self.stack.len() - count;
                        let mut out = String::new();
                        for part in &self.stack[start..] {
                            format_value_for_display(part, &mut out, 0);
                        }
                        self.stack.truncate(start);
                        let value = Value::String(out);
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::Call(arg_count) => {
                        let span = chunk.spans[instr_ip];
                        let callee_idx = self.stack.len() - arg_count - 1;
                        match &self.stack[callee_idx] {
                            Value::Builtin(b) => {
                                let b = *b;
                                let arg_start = callee_idx + 1;
                                if !is_higher_order_builtin(b) {
                                    let res = self.eval_pure_builtin_checked(
                                        b,
                                        &self.stack[arg_start..],
                                        span,
                                    )?;
                                    self.stack.truncate(callee_idx);
                                    self.stack.push(res);
                                } else {
                                    let args: Vec<_> = self.stack.drain(arg_start..).collect();
                                    self.stack.pop();
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let res = self.call_builtin(b, &args, span);
                                    *fuel = self.fuel;
                                    self.stack.push(res?);
                                }
                            }
                            Value::BytecodeFunction(native) => {
                                let target_closure = downcast_closure(native);
                                if arg_count != target_closure.function.arity {
                                    return Err(self.error(
                                        span,
                                        format!(
                                            "Argument count mismatch: expected {}, got {}",
                                            target_closure.function.arity, arg_count
                                        ),
                                    ));
                                }
                                if self.frames.len() >= self.max_depth {
                                    return Err(self.error(span, "Call stack overflow"));
                                }
                                let new_stack_base = callee_idx + 1;
                                let needed =
                                    new_stack_base + target_closure.function.chunk.local_count;
                                if self.stack.len() < needed {
                                    self.stack.resize(needed, Value::Null);
                                }
                                self.frames[frame_idx].ip = ip;
                                self.frames.push(CallFrame {
                                    closure: target_closure,
                                    ip: 0,
                                    callee_base: callee_idx,
                                    stack_base: new_stack_base,
                                    coerce_int: false,
                                });
                                break;
                            }
                            _ => return Err(self.error(span, "Value is not callable")),
                        }
                    }
                    Opcode::CallLocal { slot, argc } => {
                        let span = chunk.spans[instr_ip];
                        let argc = argc as usize;
                        let callee_slot_idx = stack_base + slot as usize;
                        match &self.stack[callee_slot_idx] {
                            Value::BytecodeFunction(rc) => {
                                let target_closure = downcast_closure(rc);
                                if argc != target_closure.function.arity {
                                    return Err(self.error(
                                        span,
                                        format!(
                                            "Argument count mismatch: expected {}, got {}",
                                            target_closure.function.arity, argc
                                        ),
                                    ));
                                }
                                if self.frames.len() >= self.max_depth {
                                    return Err(self.error(span, "Call stack overflow"));
                                }
                                let new_stack_base = self.stack.len() - argc;
                                let needed =
                                    new_stack_base + target_closure.function.chunk.local_count;
                                if self.stack.len() < needed {
                                    self.stack.resize(needed, Value::Null);
                                }
                                self.frames[frame_idx].ip = ip;
                                let same_closure = Rc::ptr_eq(&target_closure, &current_closure);
                                self.frames.push(CallFrame {
                                    closure: target_closure,
                                    ip: 0,
                                    callee_base: new_stack_base,
                                    stack_base: new_stack_base,
                                    coerce_int: false,
                                });
                                if same_closure {
                                    frame_idx = self.frames.len() - 1;
                                    stack_base = new_stack_base;
                                    ip = 0;
                                    continue;
                                }
                                break;
                            }
                            Value::Builtin(b) => {
                                let b = *b;
                                let arg_start = self.stack.len() - argc;
                                if !is_higher_order_builtin(b) {
                                    let res = self.eval_pure_builtin_checked(
                                        b,
                                        &self.stack[arg_start..],
                                        span,
                                    )?;
                                    self.stack.truncate(arg_start);
                                    self.stack.push(res);
                                } else {
                                    let args: Vec<_> = self.stack.drain(arg_start..).collect();
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let res = self.call_builtin(b, &args, span);
                                    *fuel = self.fuel;
                                    self.stack.push(res?);
                                }
                            }
                            _ => return Err(self.error(span, "Value is not callable")),
                        }
                    }
                    Opcode::CallSelf(argc) => {
                        let argc = argc as usize;
                        if argc != current_closure.function.arity {
                            return Err(self.error(
                                chunk.spans[instr_ip],
                                format!(
                                    "Argument count mismatch: expected {}, got {}",
                                    current_closure.function.arity, argc
                                ),
                            ));
                        }
                        if self.frames.len() >= self.max_depth {
                            return Err(self.error(chunk.spans[instr_ip], "Call stack overflow"));
                        }
                        let new_stack_base = self.stack.len() - argc;
                        let needed = new_stack_base + chunk.local_count;
                        if self.stack.len() < needed {
                            self.stack.resize(needed, Value::Null);
                        }
                        self.frames[frame_idx].ip = ip;
                        self.frames.push(CallFrame {
                            closure: current_closure.clone(),
                            ip: 0,
                            callee_base: new_stack_base,
                            stack_base: new_stack_base,
                            coerce_int: false,
                        });
                        frame_idx = self.frames.len() - 1;
                        stack_base = new_stack_base;
                        ip = 0;
                        continue;
                    }
                    Opcode::TailCall(arg_count) => {
                        let span = chunk.spans[instr_ip];
                        let callee_idx = self.stack.len() - arg_count - 1;
                        let callee = self.stack[callee_idx].clone();
                        match callee {
                            Value::Builtin(b) => {
                                let arg_start = callee_idx + 1;
                                if !is_higher_order_builtin(b) {
                                    let res = self.eval_pure_builtin_checked(
                                        b,
                                        &self.stack[arg_start..],
                                        span,
                                    )?;
                                    self.stack.truncate(callee_idx);
                                    self.stack.push(res);
                                } else {
                                    let args: Vec<_> = self.stack.drain(arg_start..).collect();
                                    self.stack.pop();
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let res = self.call_builtin(b, &args, span);
                                    *fuel = self.fuel;
                                    self.stack.push(res?);
                                }
                            }
                            Value::BytecodeFunction(native) => {
                                let target_closure = downcast_closure(&native);
                                if arg_count != target_closure.function.arity {
                                    return Err(self.error(
                                        span,
                                        format!(
                                            "Argument count mismatch: expected {}, got {}",
                                            target_closure.function.arity, arg_count
                                        ),
                                    ));
                                }
                                if !self.open_upvalues.is_empty() {
                                    self.close_upvalues(stack_base);
                                }
                                if self.regions.has_active_or_persistent() {
                                    self.regions.sweep_exiting_frame(self.frames.len());
                                }
                                let arg_start = callee_idx + 1;
                                for i in 0..arg_count {
                                    self.stack.swap(stack_base + i, arg_start + i);
                                }
                                let needed = stack_base + target_closure.function.chunk.local_count;
                                self.stack.truncate(stack_base + arg_count);
                                if needed > stack_base + arg_count {
                                    self.stack.resize(needed, Value::Null);
                                }
                                if code.get(ip) == Some(&Opcode::CoerceInt) {
                                    self.frames[frame_idx].coerce_int = true;
                                }
                                self.frames[frame_idx].closure = target_closure;
                                self.frames[frame_idx].ip = 0;
                                break;
                            }
                            _ => return Err(self.error(span, "Value is not callable")),
                        }
                    }
                    Opcode::TailCallSelf(argc) => {
                        let argc = argc as usize;
                        if argc != current_closure.function.arity {
                            return Err(self.error(
                                chunk.spans[instr_ip],
                                format!(
                                    "Argument count mismatch: expected {}, got {}",
                                    current_closure.function.arity, argc
                                ),
                            ));
                        }
                        if !self.open_upvalues.is_empty() {
                            self.close_upvalues(stack_base);
                        }
                        if self.regions.has_active_or_persistent() {
                            self.regions.sweep_exiting_frame(self.frames.len());
                        }
                        let arg_start = self.stack.len() - argc;
                        if arg_start != stack_base {
                            for i in 0..argc {
                                self.stack.swap(stack_base + i, arg_start + i);
                            }
                        }
                        let needed = stack_base + chunk.local_count;
                        self.stack.truncate(stack_base + argc);
                        if needed > stack_base + argc {
                            self.stack.resize(needed, Value::Null);
                        }
                        if code.get(ip) == Some(&Opcode::CoerceInt) {
                            self.frames[frame_idx].coerce_int = true;
                        }
                        ip = 0;
                        self.frames[frame_idx].ip = 0;
                        continue;
                    }
                    Opcode::CheckTuple(expected_len) => {
                        let val = self.stack.pop().unwrap();
                        let matches =
                            matches!(val, Value::Tuple(items) if items.len() == expected_len);
                        self.stack.push(Value::Bool(matches));
                    }
                    Opcode::AssertTuple(expected_len) => {
                        let val = self.stack.pop().unwrap();
                        match val {
                            Value::Tuple(items) if items.len() == expected_len => {}
                            _ => {
                                return Err(self.error(
                                    chunk.spans[instr_ip],
                                    "Value does not match binding pattern",
                                ));
                            }
                        }
                    }
                    Opcode::TupleGet(idx) => {
                        let val = self.stack.pop().unwrap();
                        match val {
                            Value::Tuple(items) => {
                                let item = items.get(idx as usize).cloned().unwrap_or(Value::Null);
                                self.stack.push(item);
                            }
                            _ => return Err(self.error(chunk.spans[instr_ip], "Expected tuple")),
                        }
                    }
                    Opcode::CheckRecord => {
                        let val = self.stack.pop().unwrap();
                        let matches = match &val {
                            Value::Record(_) => true,
                            Value::UserData(data) if data.variant.is_none() => {
                                matches!(data.values.first(), Some(Value::Record(_)))
                            }
                            _ => false,
                        };
                        self.stack.push(Value::Bool(matches));
                    }
                    Opcode::AssertRecord => {
                        let val = self.stack.pop().unwrap();
                        match &val {
                            Value::Record(_) => {}
                            Value::UserData(data)
                                if data.variant.is_none()
                                    && matches!(data.values.first(), Some(Value::Record(_))) => {}
                            _ => {
                                return Err(self.error(
                                    chunk.spans[instr_ip],
                                    "Value does not match binding pattern",
                                ));
                            }
                        }
                    }
                    Opcode::CheckRecordField(field_idx) => {
                        let val = self.stack.pop().unwrap();
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let hint = ic_cell.get();
                        let contains = match &val {
                            Value::Record(fields) => {
                                if let Some(slot) = fields.contains_key_with_hint(field_name, hint)
                                {
                                    if slot != hint {
                                        ic_cell.set(slot);
                                    }
                                    true
                                } else {
                                    false
                                }
                            }
                            Value::UserData(data) if data.variant.is_none() => {
                                if let Some(Value::Record(fields)) = data.values.first() {
                                    if let Some(slot) =
                                        fields.contains_key_with_hint(field_name, hint)
                                    {
                                        if slot != hint {
                                            ic_cell.set(slot);
                                        }
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            }
                            _ => false,
                        };
                        self.stack.push(Value::Bool(contains));
                    }
                    Opcode::RecordGetAssert(field_idx) => {
                        let val = self.stack.pop().unwrap();
                        let field_name = Self::const_str(chunk, field_idx);
                        let ic_cell = &chunk.ic_slots[instr_ip];
                        let hint = ic_cell.get();
                        let found = match &val {
                            Value::Record(fields) => {
                                fields.get_with_hint(field_name, hint).map(|(slot, v)| {
                                    if slot != hint {
                                        ic_cell.set(slot);
                                    }
                                    v.clone()
                                })
                            }
                            Value::UserData(data) if data.variant.is_none() => {
                                if let Some(Value::Record(fields)) = data.values.first() {
                                    fields.get_with_hint(field_name, hint).map(|(slot, v)| {
                                        if slot != hint {
                                            ic_cell.set(slot);
                                        }
                                        v.clone()
                                    })
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        match found {
                            Some(v) => self.stack.push(v),
                            None => {
                                return Err(self
                                    .error(chunk.spans[instr_ip], "Missing record pattern field"));
                            }
                        }
                    }
                    Opcode::CheckVariant(tag_idx, expected_arity) => {
                        let val = self.stack.pop().unwrap();
                        let tag = Self::const_str(chunk, tag_idx);
                        let matches = match &val {
                            Value::Variant(t, items) => *t == tag && items.len() == expected_arity,
                            Value::UserData(data) => {
                                let variant_matches = data.variant.as_deref() == Some(tag)
                                    || (data.variant.is_none() && data.type_name.as_str() == tag);
                                variant_matches && data.values.len() == expected_arity
                            }
                            _ => false,
                        };
                        self.stack.push(Value::Bool(matches));
                    }
                    Opcode::VariantGet(idx) => {
                        let val = self.stack.pop().unwrap();
                        let item = match &val {
                            Value::Variant(_, items) => {
                                items.get(idx as usize).cloned().unwrap_or(Value::Null)
                            }
                            Value::UserData(data) => data
                                .values
                                .get(idx as usize)
                                .cloned()
                                .unwrap_or(Value::Null),
                            _ => return Err(self.error(chunk.spans[instr_ip], "Expected variant")),
                        };
                        self.stack.push(item);
                    }
                    Opcode::MatchError => {
                        return Err(self.error(chunk.spans[instr_ip], "No matching pattern"));
                    }
                    Opcode::MakeUserData {
                        type_name_idx,
                        variant_idx,
                        arity,
                    } => {
                        let span = chunk.spans[instr_ip];
                        let type_name = Self::const_str(chunk, type_name_idx).to_string();
                        let variant =
                            variant_idx.map(|idx| Self::const_str(chunk, idx).to_string());
                        let start = self.stack.len() - arity;
                        let mut values: Vec<Value<'static>> = self.stack.drain(start..).collect();
                        if variant.is_none() {
                            let mut rec = match values.pop() {
                                Some(Value::Record(fields)) => fields,
                                Some(Value::UserData(existing))
                                    if existing.variant.is_none()
                                        && existing.type_name == type_name =>
                                {
                                    let mut vs = existing.values;
                                    match vs.pop() {
                                        Some(Value::Record(fields)) => fields,
                                        _ => {
                                            return Err(self.error(
                                                span,
                                                "Struct constructor requires a record",
                                            ));
                                        }
                                    }
                                }
                                _ => {
                                    return Err(
                                        self.error(span, "Struct constructor requires a record")
                                    );
                                }
                            };
                            self.frames[frame_idx].ip = ip;
                            self.fuel = *fuel;
                            let vres = self.validate_struct_record(&type_name, &mut rec, span);
                            *fuel = self.fuel;
                            vres?;
                            values = vec![Value::Record(rec)];
                        }
                        self.stack.push(Value::UserData(Box::new(UserData {
                            type_name,
                            variant,
                            values,
                        })));
                    }
                    Opcode::AssertWhere(msg_idx) => {
                        let cond = self.stack.pop().unwrap();
                        match cond {
                            Value::Bool(true) => {}
                            Value::Bool(false) => {
                                let msg = Self::const_str(chunk, msg_idx).to_string();
                                return Err(self.error(chunk.spans[instr_ip], msg));
                            }
                            _ => {
                                return Err(self.error(
                                    chunk.spans[instr_ip],
                                    "Where constraint must evaluate to a boolean",
                                ));
                            }
                        }
                    }
                    Opcode::RegisterStruct {
                        desc_idx,
                        has_validator,
                    } => {
                        let validator = if has_validator {
                            match self.stack.pop().unwrap() {
                                Value::BytecodeFunction(closure) => {
                                    self.has_struct_validators = true;
                                    Some(downcast_closure(&closure))
                                }
                                _ => {
                                    return Err(self.error(
                                        chunk.spans[instr_ip],
                                        "Expected struct validator closure",
                                    ));
                                }
                            }
                        } else {
                            None
                        };
                        let desc = chunk.struct_descriptors[desc_idx as usize].clone();
                        let name = desc.type_name.clone();
                        self.struct_contracts
                            .insert(name, StructVmContract { desc, validator });
                    }
                    Opcode::RecordUpdate { count, spread_mask } => {
                        let span = chunk.spans[instr_ip];
                        let count = count as usize;
                        let mut total_slots = 0usize;
                        for i in 0..count {
                            total_slots += if (spread_mask & (1u64 << i)) != 0 {
                                1
                            } else {
                                2
                            };
                        }
                        let start = self.stack.len() - total_slots;
                        let raw_vec: Vec<Value<'static>> = self.stack.drain(start..).collect();
                        let mut raw = raw_vec.into_iter();

                        let first_is_spread = count > 0 && (spread_mask & 1) != 0;
                        if first_is_spread {
                            let first_val = raw.next().unwrap();
                            match first_val {
                                Value::UserData(data) if data.variant.is_none() => {
                                    let UserData {
                                        type_name,
                                        mut values,
                                        ..
                                    } = *data;
                                    let Some(Value::Record(mut fields)) = values.pop() else {
                                        return Err(self.error(span, "Invalid struct value"));
                                    };
                                    for i in 1..count {
                                        if (spread_mask & (1u64 << i)) != 0 {
                                            let other = raw.next().unwrap();
                                            let overlay = match other {
                                                Value::Record(rec) => rec,
                                                Value::UserData(other_data)
                                                    if other_data.variant.is_none()
                                                        && other_data.type_name == type_name =>
                                                {
                                                    let mut vs = other_data.values;
                                                    let Some(Value::Record(rec)) = vs.pop() else {
                                                        return Err(self
                                                            .error(span, "Invalid struct value"));
                                                    };
                                                    rec
                                                }
                                                _ => {
                                                    return Err(self.error(
                                                        span,
                                                        "Struct update spread requires a record or matching struct",
                                                    ));
                                                }
                                            };
                                            for (k, v) in overlay {
                                                let Some(slot) = fields.get_mut(&k) else {
                                                    return Err(self.error(
                                                        span,
                                                        format!("Unknown struct field: {k}"),
                                                    ));
                                                };
                                                *slot = v;
                                            }
                                        } else {
                                            let Value::String(k) = raw.next().unwrap() else {
                                                return Err(self.error(
                                                    span,
                                                    "Record key must be a name or string",
                                                ));
                                            };
                                            let v = raw.next().unwrap();
                                            let Some(slot) = fields.get_mut(&k) else {
                                                return Err(self.error(
                                                    span,
                                                    format!("Unknown struct field: {k}"),
                                                ));
                                            };
                                            *slot = v;
                                        }
                                    }
                                    drop(raw);
                                    self.frames[frame_idx].ip = ip;
                                    self.fuel = *fuel;
                                    let vres =
                                        self.validate_struct_record(&type_name, &mut fields, span);
                                    *fuel = self.fuel;
                                    vres?;
                                    self.stack.push(Value::UserData(Box::new(UserData {
                                        type_name,
                                        variant: None,
                                        values: vec![Value::Record(fields)],
                                    })));
                                    continue;
                                }
                                Value::Record(rec) => {
                                    let mut map: BTreeMap<String, Value<'static>> =
                                        rec.into_iter().collect();
                                    for i in 1..count {
                                        if (spread_mask & (1u64 << i)) != 0 {
                                            let Value::Record(other) = raw.next().unwrap() else {
                                                return Err(self.error(
                                                    span,
                                                    "Spread operand in record update must be a record",
                                                ));
                                            };
                                            for (k, v) in other {
                                                map.insert(k, v);
                                            }
                                        } else {
                                            let Value::String(k) = raw.next().unwrap() else {
                                                return Err(self.error(
                                                    span,
                                                    "Record key must be a name or string",
                                                ));
                                            };
                                            let v = raw.next().unwrap();
                                            map.insert(k, v);
                                        }
                                    }
                                    drop(raw);
                                    let value = Value::Record(RecordMap::from_iter(map));
                                    self.charge_produced(&value, span)?;
                                    self.stack.push(value);
                                    continue;
                                }
                                _ => {
                                    return Err(self.error(
                                        span,
                                        "Spread operand in record update must be a record or struct",
                                    ));
                                }
                            }
                        }

                        let mut map: BTreeMap<String, Value<'static>> = BTreeMap::new();
                        for i in 0..count {
                            if (spread_mask & (1u64 << i)) != 0 {
                                let Value::Record(other) = raw.next().unwrap() else {
                                    return Err(self.error(
                                        span,
                                        "Spread operand in record update must be a record",
                                    ));
                                };
                                for (k, v) in other {
                                    map.insert(k, v);
                                }
                            } else {
                                let Value::String(k) = raw.next().unwrap() else {
                                    return Err(
                                        self.error(span, "Record key must be a name or string")
                                    );
                                };
                                let v = raw.next().unwrap();
                                map.insert(k, v);
                            }
                        }
                        drop(raw);
                        let value = Value::Record(RecordMap::from_iter(map));
                        self.charge_produced(&value, span)?;
                        self.stack.push(value);
                    }
                    Opcode::ForRangeInit {
                        state_slot,
                        explicit_step,
                    } => {
                        let arg_count = if explicit_step { 3 } else { 2 };
                        let arg_start = self.stack.len() - arg_count;
                        let (start, end, step) = range_bounds(&self.stack[arg_start..])
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        self.stack.truncate(arg_start);
                        let base = stack_base + state_slot as usize;
                        if base + 4 > self.stack.len() {
                            self.stack.resize(base + 4, Value::Null);
                        }
                        self.stack[base] = Value::Number(start);
                        self.stack[base + 1] = Value::Number(end);
                        self.stack[base + 2] = Value::Number(step);
                        self.stack[base + 3] = Value::Int(0);
                    }
                    Opcode::ForRangeStep {
                        state_slot,
                        binding_slot,
                        exit_jump,
                    } => {
                        let base = stack_base + state_slot as usize;
                        let (start, end, step, idx) = match (
                            &self.stack[base],
                            &self.stack[base + 1],
                            &self.stack[base + 2],
                            &self.stack[base + 3],
                        ) {
                            (
                                Value::Number(s),
                                Value::Number(e),
                                Value::Number(st),
                                Value::Int(i),
                            ) => (*s, *e, *st, *i),
                            _ => unreachable!("corrupted ForRange state"),
                        };
                        if step == 1.0
                            && start.abs() <= 4_503_599_627_370_496.0
                            && end.abs() <= 4_503_599_627_370_496.0
                        {
                            let current = start + (idx as f64);
                            if current >= end {
                                ip = exit_jump;
                            } else {
                                self.stack[base + 3] = Value::Int(idx + 1);
                                let bind_idx = stack_base + binding_slot as usize;
                                if bind_idx >= self.stack.len() {
                                    self.stack.resize(bind_idx + 1, Value::Null);
                                }
                                self.stack[bind_idx] = Value::Number(current);
                            }
                        } else {
                            let current = (idx as f64).mul_add(step, start);
                            if !current.is_finite()
                                || (idx > 0 && current == ((idx - 1) as f64).mul_add(step, start))
                            {
                                return Err(self.error(
                                    chunk.spans[instr_ip],
                                    "Range cannot advance finitely",
                                ));
                            }
                            if (step > 0.0 && current >= end) || (step < 0.0 && current <= end) {
                                ip = exit_jump;
                            } else {
                                self.stack[base + 3] = Value::Int(idx + 1);
                                let bind_idx = stack_base + binding_slot as usize;
                                if bind_idx >= self.stack.len() {
                                    self.stack.resize(bind_idx + 1, Value::Null);
                                }
                                self.stack[bind_idx] = Value::Number(current);
                            }
                        }
                    }
                    Opcode::IterInit(slot) => {
                        let val = self.stack.pop().unwrap();
                        let iter = BytecodeIterator::new(&val, chunk.spans[instr_ip])?;
                        let local_idx = stack_base + slot as usize;
                        if local_idx >= self.stack.len() {
                            self.stack.resize(local_idx + 1, Value::Null);
                        }
                        self.stack[local_idx] =
                            Value::BytecodeIterator(Rc::new(RefCell::new(iter)));
                    }
                    Opcode::EnterRegion { name_idx, flags } => {
                        let budget = if (flags & 1) != 0 {
                            let val = self.stack.pop().unwrap();
                            let Some(b) = val.as_usize_index() else {
                                return Err(self.error(
                                    chunk.spans[instr_ip],
                                    "Region budget must be a non-negative integer",
                                ));
                            };
                            Some(b)
                        } else {
                            None
                        };
                        let name = if name_idx == u32::MAX {
                            None
                        } else {
                            Some(Self::const_str(chunk, name_idx).to_owned())
                        };
                        let strict = (flags & 2) != 0;
                        self.regions.enter_region(
                            budget,
                            name.as_deref(),
                            strict,
                            false,
                            self.frames.len(),
                        );
                    }
                    Opcode::ExitRegion => {
                        self.regions
                            .exit_region(None)
                            .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                    }
                    Opcode::TrackMutLocal(slot) => {
                        if self.regions.has_active() {
                            let abs_slot = stack_base + slot as usize;
                            self.regions
                                .track_local(self.frames.len(), abs_slot)
                                .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                        }
                    }
                    Opcode::CloseScope {
                        first_slot,
                        end_slot,
                    } => {
                        let start = stack_base + first_slot as usize;
                        let end = stack_base + end_slot as usize;
                        if !self.open_upvalues.is_empty() {
                            self.close_upvalues_range(start, end);
                        }
                        let end_clamped = end.min(self.stack.len());
                        if start < end_clamped {
                            for slot in &mut self.stack[start..end_clamped] {
                                *slot = Value::Null;
                            }
                        }
                        if self.regions.has_active_or_persistent() {
                            self.regions.sweep_scope(self.frames.len(), start, end);
                        }
                    }
                    Opcode::MoveLocal(slot) => {
                        let abs_slot = stack_base + slot as usize;
                        let previous = if abs_slot < self.stack.len() {
                            std::mem::replace(&mut self.stack[abs_slot], Value::Null)
                        } else {
                            Value::Null
                        };
                        self.regions.bless_vm_value(&previous, &self.stack);
                        self.stack.push(previous);
                    }
                    Opcode::MoveUpvalue(idx) => {
                        let cell = &current_closure.upvalues[idx as usize];
                        let previous = {
                            let mut borrow = cell.borrow_mut();
                            match &mut *borrow {
                                Upvalue::Open(s) => {
                                    let slot = *s;
                                    if slot < self.stack.len() {
                                        std::mem::replace(&mut self.stack[slot], Value::Null)
                                    } else {
                                        Value::Null
                                    }
                                }
                                Upvalue::Closed(v) => std::mem::replace(v, Value::Null),
                            }
                        };
                        self.regions.bless_vm_value(&previous, &self.stack);
                        self.stack.push(previous);
                    }
                    Opcode::IterNext {
                        iter_slot,
                        exit_jump,
                    } => {
                        let local_idx = stack_base + iter_slot as usize;
                        let iter_val = self.stack[local_idx].clone();
                        let span = chunk.spans[instr_ip];
                        match iter_val {
                            Value::BytecodeIterator(cell) => {
                                self.frames[frame_idx].ip = ip;
                                self.fuel = *fuel;
                                let next_item = {
                                    let guard = cell.borrow_mut();
                                    let mut iter = std::cell::RefMut::map(guard, |inner| {
                                        inner
                                            .as_any_mut()
                                            .downcast_mut::<BytecodeIterator>()
                                            .expect("bytecode iterator")
                                    });
                                    iter.next(self, span)
                                };
                                *fuel = self.fuel;
                                match next_item? {
                                    Some(item) => {
                                        self.stack.push(item);
                                    }
                                    None => {
                                        ip = exit_jump;
                                    }
                                }
                            }
                            _ => return Err(self.error(span, "Expected iterator in loop")),
                        }
                    }
                    Opcode::CoalesceSome(target) => {
                        let option = self.stack.pop().unwrap();
                        let payload = crate::ops::option_payload(option)
                            .map_err(|message| self.error(chunk.spans[instr_ip], message))?;
                        if let Some(value) = payload {
                            self.stack.push(value);
                            ip = target;
                        }
                    }
                    Opcode::TryPropagate => {
                        let val = self.stack.pop().unwrap();
                        match val {
                            Value::Variant("Some" | "Ok", mut items) if items.len() == 1 => {
                                self.stack.push(items.remove(0));
                            }
                            val @ Value::Variant("None" | "Err", _) => {
                                let exiting = self.frames.pop().unwrap();
                                let exiting_depth = self.frames.len() + 1;
                                if !self.open_upvalues.is_empty() {
                                    self.close_upvalues_range(exiting.stack_base, usize::MAX);
                                }
                                self.stack.truncate(exiting.callee_base);
                                if self.regions.has_active_or_persistent() {
                                    self.regions
                                        .exit_regions_to_frame(exiting_depth)
                                        .map_err(|msg| self.error(chunk.spans[instr_ip], msg))?;
                                }
                                if self.frames.len() == target_depth {
                                    return Ok(val);
                                }
                                self.stack.push(val);
                                break;
                            }
                            _ => {
                                return Err(self
                                    .error(chunk.spans[instr_ip], "? requires Option or Result"));
                            }
                        }
                    }
                    Opcode::Return => {
                        let mut ret_val = self.stack.pop().unwrap_or(Value::Null);
                        let exiting = self.frames.pop().unwrap();
                        let coerce_int = exiting.coerce_int;
                        self.unwind_frame(exiting);
                        if coerce_int {
                            self.coerce_int_in_place(&mut ret_val, chunk.spans[instr_ip])?;
                        }
                        if self.frames.len() == target_depth {
                            return Ok(ret_val);
                        }
                        self.stack.push(ret_val);
                        let caller_idx = self.frames.len() - 1;
                        if Rc::ptr_eq(&self.frames[caller_idx].closure, &current_closure) {
                            frame_idx = caller_idx;
                            stack_base = self.frames[caller_idx].stack_base;
                            ip = self.frames[caller_idx].ip;
                            continue;
                        }
                        break;
                    }
                }
            }
        }

        Ok(self.stack.pop().unwrap_or(Value::Null))
    }
}
