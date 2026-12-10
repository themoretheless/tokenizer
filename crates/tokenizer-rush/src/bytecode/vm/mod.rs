//! Flat stack-based Bytecode Virtual Machine runtime with superinstructions,
//! zero-allocation builtin dispatch, and ExecutionLimits / CancellationToken support.

mod access;
mod builtins;
mod dispatch;
mod ops;
mod regions;

use crate::bytecode::opcode::{
    BytecodeClosure, BytecodeFunction, Chunk, StructDescriptor, Upvalue,
};
use crate::memory::{Budget, CoverError};
use crate::ops::eval_binary_values;
use crate::{CancellationToken, ExecutionLimits, RegionStats, RuntimeError, Value};
use regions::VmRegions;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

pub(super) struct StructVmContract {
    pub(super) desc: StructDescriptor,
    pub(super) validator: Option<Rc<BytecodeClosure>>,
}

pub(super) struct CallFrame {
    pub(super) closure: Rc<BytecodeClosure>,
    pub(super) ip: usize,
    pub(super) callee_base: usize,
    pub(super) stack_base: usize,
    pub(super) coerce_int: bool,
}

/// The flat stack Bytecode Virtual Machine runtime.
pub struct Vm<'c> {
    pub(crate) fuel: usize,
    pub(super) max_depth: usize,
    pub(super) max_string_bytes: usize,
    pub(crate) max_collection_items: usize,
    pub(super) cancel: Option<&'c CancellationToken>,
    pub(super) memory: Budget,
    pub(super) globals: HashMap<String, Value<'static>>,
    pub(super) struct_contracts: HashMap<String, StructVmContract>,
    pub(super) has_struct_validators: bool,
    pub(super) frames: Vec<CallFrame>,
    pub(super) stack: Vec<Value<'static>>,
    pub(super) open_upvalues: Vec<Rc<RefCell<Upvalue>>>,
    regions: VmRegions,
}

impl<'c> Vm<'c> {
    pub fn new(budget: usize) -> Self {
        Self::with_shared_budget(budget, Budget::with_allocated_limit(usize::MAX, usize::MAX))
    }

    pub fn with_limits(limits: ExecutionLimits, cancel: Option<&'c CancellationToken>) -> Self {
        Self {
            fuel: limits.steps,
            max_depth: limits.max_depth.max(1),
            max_string_bytes: limits.max_string_bytes,
            max_collection_items: limits.max_collection_items,
            cancel,
            memory: Budget::with_allocated_limit(limits.max_heap_bytes, limits.max_allocated_bytes),
            globals: HashMap::new(),
            struct_contracts: HashMap::new(),
            has_struct_validators: false,
            frames: Vec::with_capacity(16),
            stack: Vec::with_capacity(64),
            open_upvalues: Vec::new(),
            regions: VmRegions::default(),
        }
    }

    /// A nested VM sharing the caller's memory budget, so limits hold across
    /// tree-walk/bytecode boundaries. Fuel is synchronized back by the caller.
    pub(crate) fn with_shared_budget(fuel: usize, memory: Budget) -> Self {
        Self {
            fuel,
            max_depth: 512,
            max_string_bytes: usize::MAX,
            max_collection_items: usize::MAX,
            cancel: None,
            memory,
            globals: HashMap::new(),
            struct_contracts: HashMap::new(),
            has_struct_validators: false,
            frames: Vec::with_capacity(16),
            stack: Vec::with_capacity(64),
            open_upvalues: Vec::new(),
            regions: VmRegions::default(),
        }
    }

    pub fn fuel(&self) -> usize {
        self.fuel
    }

    /// Aggregated allocation metrics per region name (and anonymous regions).
    pub fn region_stats(&self) -> &[RegionStats] {
        &self.regions.stats
    }

    #[inline(always)]
    pub(crate) fn error(&self, span: Span, message: impl Into<String>) -> RuntimeError {
        RuntimeError {
            module: None,
            span,
            message: message.into(),
            stack: Vec::new(),
            location: None,
        }
    }

    /// Maps a Cover rejection to the corresponding limit error.
    pub(super) fn cover_error(&self, span: Span, error: CoverError) -> RuntimeError {
        self.error(
            span,
            match error {
                CoverError::Heap => "Heap limit exceeded",
                CoverError::Allocated => "Allocation limit exceeded",
            },
        )
    }

    /// Charges the cumulative work budget for a produced value's fresh
    /// storage, mirroring string_growth/collection_growth in the tree-walk
    /// runtime. Scalars and shared structures allocate nothing new.
    pub(super) fn charge_produced(
        &self,
        value: &Value<'static>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        let bytes = match value {
            Value::String(s) => {
                if s.len() > self.max_string_bytes {
                    return Err(self.error(span, "String byte limit exceeded"));
                }
                s.len()
            }
            Value::List(items) | Value::Tuple(items) => {
                if items.len() > self.max_collection_items {
                    return Err(self.error(span, "Collection item limit exceeded"));
                }
                items.len().saturating_mul(std::mem::size_of::<Value>())
            }
            Value::Record(fields) => {
                if fields.len() > self.max_collection_items {
                    return Err(self.error(span, "Collection item limit exceeded"));
                }
                // Record keys are fresh storage in the tree-walk
                // (`string_growth` per name), so the VM charges them too.
                let mut bytes = fields.len().saturating_mul(std::mem::size_of::<Value>());
                for (key, _) in fields {
                    if key.len() > self.max_string_bytes {
                        return Err(self.error(span, "String byte limit exceeded"));
                    }
                    bytes = bytes.saturating_add(key.len());
                }
                bytes
            }
            _ => 0,
        };
        if bytes > 0 && self.memory.charge_allocated(bytes).is_err() {
            return Err(self.error(span, "Allocation limit exceeded"));
        }
        Ok(())
    }

    /// Evaluates a pure builtin and validates its produced value against the
    /// VM's string/collection budgets.
    pub(super) fn eval_pure_builtin_checked(
        &self,
        builtin: crate::runtime::Builtin,
        args: &[Value<'static>],
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let value = crate::runtime::builtins::eval_pure_builtin(builtin, args)
            .map_err(|message| self.error(span, message))?;
        if matches!(
            value,
            Value::Number(_)
                | Value::Int(_)
                | Value::Bool(_)
                | Value::Null
                | Value::Vector(_)
                | Value::Angle(_)
        ) {
            return Ok(value);
        }
        // The variant constructors only wrap an existing argument; the
        // tree-walk charges nothing for them, so charging here would reject
        // `Some(1)` under an allocation budget the interpreter accepts.
        if !matches!(
            builtin,
            crate::runtime::Builtin::Some
                | crate::runtime::Builtin::None
                | crate::runtime::Builtin::Ok
                | crate::runtime::Builtin::Err
        ) {
            self.check_value_limits(&value, span, 0)?;
        }
        Ok(value)
    }

    /// Rejects a produced value that exceeds the string/collection budgets and
    /// charges its fresh storage to the cumulative work budget. Used for builtin
    /// results (`json_parse` returns `Variant("Ok", [..])`) whose nested payloads
    /// are not visible to `charge_produced`.
    pub(super) fn check_value_limits(
        &self,
        value: &Value<'static>,
        span: Span,
        depth: usize,
    ) -> Result<(), RuntimeError> {
        if depth > crate::MAX_BUILTIN_VALUE_DEPTH {
            return Err(self.error(span, "Host value nesting limit exceeded"));
        }
        let slot = std::mem::size_of::<Value>();
        match value {
            Value::String(s) => {
                if s.len() > self.max_string_bytes {
                    return Err(self.error(span, "String byte limit exceeded"));
                }
                self.charge_storage(s.len(), span)?;
                Ok(())
            }
            Value::List(items) | Value::Tuple(items) => {
                if items.len() > self.max_collection_items {
                    return Err(self.error(span, "Collection item limit exceeded"));
                }
                self.charge_storage(items.len().saturating_mul(slot), span)?;
                for item in items {
                    self.check_value_limits(item, span, depth + 1)?;
                }
                Ok(())
            }
            Value::Record(fields) => {
                if fields.len() > self.max_collection_items {
                    return Err(self.error(span, "Collection item limit exceeded"));
                }
                self.charge_storage(fields.len().saturating_mul(slot), span)?;
                for (key, value) in fields {
                    if key.len() > self.max_string_bytes {
                        return Err(self.error(span, "String byte limit exceeded"));
                    }
                    self.charge_storage(key.len(), span)?;
                    self.check_value_limits(value, span, depth + 1)?;
                }
                Ok(())
            }
            // `Some`/`None`/`Ok`/`Err` are fixed-arity wrappers: the tree-walk
            // does not charge their payload slots and does not count the
            // wrapper as a nesting level, so neither does the VM. `json_parse`
            // checks its payload at depth 0 in both engines.
            Value::Variant(_, items) => {
                for item in items {
                    self.check_value_limits(item, span, depth)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn charge_storage(&self, bytes: usize, span: Span) -> Result<(), RuntimeError> {
        if bytes > 0 && self.memory.charge_allocated(bytes).is_err() {
            return Err(self.error(span, "Allocation limit exceeded"));
        }
        Ok(())
    }

    /// Binary operation with the produced storage charged to the work budget.
    pub(super) fn eval_binary(
        &self,
        op: &str,
        left: Value<'static>,
        right: Value<'static>,
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let res = eval_binary_values(op, left, right).map_err(|m| self.error(span, m))?;
        self.charge_produced(&res, span)?;
        Ok(res)
    }

    #[inline(always)]
    pub(super) fn const_str(chunk: &Chunk, idx: u32) -> &str {
        match &chunk.constants[idx as usize] {
            Value::String(s) => s.as_str(),
            _ => unreachable!("Expected string constant"),
        }
    }

    #[inline]
    pub(super) fn coerce_int_in_place(
        &self,
        slot: &mut Value<'static>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        if let Some(i) = slot.as_exact_i64() {
            *slot = Value::Int(i);
            Ok(())
        } else if let Value::List(items) = slot {
            for item in items.iter_mut() {
                if let Some(i) = item.as_exact_i64() {
                    *item = Value::Int(i);
                }
            }
            Ok(())
        } else {
            Err(self.error(span, "Binding value does not match its type annotation"))
        }
    }

    #[inline]
    pub(super) fn unwind_frame(&mut self, exiting: CallFrame) {
        let exiting_depth = self.frames.len() + 1;
        if !self.open_upvalues.is_empty() {
            self.close_upvalues_range(exiting.stack_base, usize::MAX);
        }
        self.stack.truncate(exiting.callee_base);
        if self.regions.has_active_or_persistent() {
            self.regions.unwind_to_frame(exiting_depth);
        }
    }

    pub fn run(&mut self, chunk: &Chunk) -> Result<Value<'static>, RuntimeError> {
        let main_fn = Rc::new(BytecodeFunction {
            name: Some("<main>".into()),
            arity: 0,
            chunk: chunk.clone(),
            upvalue_descriptors: Vec::new(),
        });
        let main_closure = Rc::new(BytecodeClosure {
            function: main_fn,
            upvalues: Vec::new(),
        });
        self.run_closure(&main_closure, &[])
    }

    pub fn run_closure(
        &mut self,
        closure: &Rc<BytecodeClosure>,
        args: &[Value<'static>],
    ) -> Result<Value<'static>, RuntimeError> {
        if self.cancel.is_some_and(CancellationToken::is_cancelled) {
            let span = closure
                .function
                .chunk
                .spans
                .first()
                .copied()
                .unwrap_or(Span::new(0, 0));
            return Err(self.error(span, "Execution cancelled"));
        }
        if args.len() != closure.function.arity {
            return Err(self.error(
                Span::new(0, 0),
                format!(
                    "Argument count mismatch: expected {}, got {}",
                    closure.function.arity,
                    args.len()
                ),
            ));
        }

        let target_depth = self.frames.len();
        let callee_slot = self.stack.len();
        self.stack.push(Value::Null);
        let stack_base = self.stack.len();
        self.stack.extend_from_slice(args);
        let local_count = closure.function.chunk.local_count;
        if local_count > args.len() {
            self.stack.resize(stack_base + local_count, Value::Null);
        }
        self.frames.push(CallFrame {
            closure: closure.clone(),
            ip: 0,
            callee_base: callee_slot,
            stack_base,
            coerce_int: false,
        });

        match self.execute_to_depth(target_depth) {
            Ok(val) => Ok(val),
            Err(e) => {
                let exiting_depth = target_depth + 1;
                if !self.open_upvalues.is_empty() {
                    self.close_upvalues_range(stack_base, usize::MAX);
                }
                self.frames.truncate(target_depth);
                self.stack.truncate(callee_slot);
                if self.regions.has_active_or_persistent() {
                    self.regions.unwind_to_frame(exiting_depth);
                }
                Err(e)
            }
        }
    }

    pub(super) fn validate_struct_record(
        &mut self,
        type_name: &str,
        fields: &mut crate::RecordMap<'static>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        let validator = if let Some(contract) = self.struct_contracts.get(type_name) {
            if fields.len() != contract.desc.fields.len()
                || (!Rc::ptr_eq(fields.shape(), &contract.desc.shape)
                    && fields.keys_slice() != &*contract.desc.shape)
                || fields
                    .values_slice()
                    .iter()
                    .zip(&contract.desc.fields)
                    .any(|(value, (_, ty))| !ty.accepts(value))
            {
                return Err(self.error(span, "Struct fields do not match declaration"));
            }
            for (val, (_, ty)) in fields
                .values_mut_slice()
                .iter_mut()
                .zip(&contract.desc.fields)
            {
                let v = std::mem::replace(val, Value::Null);
                *val = v.coerce_for_type(ty);
            }
            fields.set_shape(contract.desc.shape.clone());
            contract.validator.clone()
        } else {
            None
        };
        if let Some(validator) = validator {
            let arg = Value::Record(fields.clone());
            self.run_closure(&validator, &[arg]).map_err(|mut e| {
                e.span = span;
                e
            })?;
        }
        Ok(())
    }

    pub(super) fn validate_container_structs(
        &mut self,
        value: &mut Value<'static>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        match value {
            Value::UserData(data) if data.variant.is_none() => {
                let type_name = data.type_name.clone();
                if let Some(Value::Record(fields)) = data.values.first_mut() {
                    for (_, sub) in fields
                        .keys_slice()
                        .to_vec()
                        .into_iter()
                        .zip(fields.values_mut_slice().iter_mut())
                    {
                        self.validate_container_structs(sub, span)?;
                    }
                    self.validate_struct_record(&type_name, fields, span)?;
                }
                Ok(())
            }
            Value::Record(fields) => {
                for sub in fields.values_mut_slice().iter_mut() {
                    self.validate_container_structs(sub, span)?;
                }
                Ok(())
            }
            Value::List(items) | Value::Tuple(items) => {
                for sub in items.iter_mut() {
                    self.validate_container_structs(sub, span)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn close_upvalues(&mut self, from_slot: usize) {
        self.close_upvalues_range(from_slot, usize::MAX);
    }

    pub(super) fn close_upvalues_range(&mut self, from_slot: usize, end_slot: usize) {
        let stack = &self.stack;
        let regions = &mut self.regions;
        let has_regions = regions.has_active();
        self.open_upvalues.retain(|upval| {
            let mut cell = upval.borrow_mut();
            if let Upvalue::Open(slot) = *cell
                && slot >= from_slot
                && slot < end_slot
            {
                let val = stack.get(slot).cloned().unwrap_or(Value::Null);
                *cell = Upvalue::Closed(val);
                if has_regions {
                    regions.convert_stack_to_upval(slot, upval);
                }
                return false;
            }
            true
        });
    }
}
