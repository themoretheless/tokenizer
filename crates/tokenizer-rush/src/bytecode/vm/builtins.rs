use super::Vm;
use crate::bytecode::iterator::{
    BytecodeIterator, BytecodeSequence, BytecodeSequenceSource, BytecodeSequenceStage,
    BytecodeStageKind,
};
use crate::bytecode::{downcast_closure, downcast_sequence};
use crate::memory::Cover;
use crate::runtime::builtins::{eval_pure_builtin, range_bounds};
use crate::runtime::linq::{self, Engine};
use crate::{Builtin, RuntimeError, Value};
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

#[inline(always)]
pub(super) const fn is_higher_order_builtin(b: Builtin) -> bool {
    matches!(b, Builtin::Routine(_))
        || b.is_linq()
        || matches!(
            b,
            Builtin::Query(_, _)
                | Builtin::Map
                | Builtin::Filter
                | Builtin::Fold
                | Builtin::Range
                | Builtin::Iter
                | Builtin::Polygon
                | Builtin::Mesh
                | Builtin::GridMesh
                | Builtin::Get
                | Builtin::Contains
                | Builtin::Len
                | Builtin::Join
                | Builtin::Collect
                | Builtin::FlatMap
                | Builtin::First
                | Builtin::Count
                | Builtin::Any
                | Builtin::All
                | Builtin::Zip
                | Builtin::GroupBy
                | Builtin::FoldBy
                | Builtin::Promote
                | Builtin::ArenaRun
                | Builtin::ArenaStats
                | Builtin::ArenaReset
        )
}

impl<'c> Vm<'c> {
    pub fn invoke_callable(
        &mut self,
        callable: &Value<'static>,
        args: &[Value<'static>],
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        match callable {
            Value::BytecodeFunction(closure) => self.run_closure(&downcast_closure(closure), args),
            Value::Builtin(b) => self.call_builtin(*b, args, span),
            _ => Err(self.error(span, "Value is not callable")),
        }
    }

    pub(super) fn call_builtin(
        &mut self,
        builtin: Builtin,
        args: &[Value<'static>],
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let owned = linq::geometry_args(self, builtin, args, span)?;
        let args = owned.as_deref().unwrap_or(args);
        if let Some(v) = linq::sequence_terminal(self, builtin, args, span) {
            return v;
        }
        match builtin {
            Builtin::Map | Builtin::Filter => {
                let [source, callback] = args else {
                    return Err(self.error(span, "Expected a source and callback"));
                };
                if !self.callback_arity(callback, 1) {
                    return Err(self.error(span, "Callback must accept one argument"));
                }
                let Value::BytecodeSequence(seq) =
                    self.call_builtin(Builtin::Iter, std::slice::from_ref(source), span)?
                else {
                    unreachable!()
                };
                let mut seq = downcast_sequence(&seq).clone();
                seq.stages.push(BytecodeSequenceStage {
                    callback: callback.clone(),
                    kind: if builtin == Builtin::Map {
                        BytecodeStageKind::Map
                    } else {
                        BytecodeStageKind::Filter
                    },
                    span,
                });
                Ok(Value::BytecodeSequence(Rc::new(seq)))
            }
            Builtin::Fold => {
                if args.len() != 3 {
                    return Err(self.error(span, "fold requires 3 arguments"));
                }
                let (source, initial, callback) = (&args[0], &args[1], &args[2]);
                match source {
                    Value::List(items) => {
                        let mut acc = initial.clone();
                        for item in items {
                            acc = self.invoke_callable(callback, &[acc, item.clone()], span)?;
                        }
                        Ok(acc)
                    }
                    Value::BytecodeSequence(seq_rc) => {
                        let seq = downcast_sequence(seq_rc);
                        if let BytecodeSequenceSource::Range { start, end, step } = seq.source
                            && seq.stages.iter().all(|s| {
                                matches!(
                                    s.kind,
                                    BytecodeStageKind::Map | BytecodeStageKind::Filter
                                )
                            })
                        {
                            let mut acc = initial.clone();
                            let mut index: usize = 0;
                            let mut previous: Option<f64> = None;
                            let fast_unit = step == 1.0
                                && start.abs() <= 4_503_599_627_370_496.0
                                && end.abs() <= 4_503_599_627_370_496.0;
                            'candidate: loop {
                                if self.fuel == 0 {
                                    return Err(self.error(span, "Execution limit exceeded"));
                                }
                                self.fuel -= 1;
                                let current = if fast_unit {
                                    let c = start + (index as f64);
                                    if c >= end {
                                        break;
                                    }
                                    c
                                } else {
                                    let c = (index as f64).mul_add(step, start);
                                    if previous == Some(c) || !c.is_finite() {
                                        return Err(
                                            self.error(span, "Range cannot advance finitely")
                                        );
                                    }
                                    if if step > 0.0 { c >= end } else { c <= end } {
                                        break;
                                    }
                                    previous = Some(c);
                                    c
                                };
                                index += 1;
                                let mut item = Value::Number(current);
                                for stage in &seq.stages {
                                    let res = self.invoke_callable(
                                        &stage.callback,
                                        std::slice::from_ref(&item),
                                        stage.span,
                                    )?;
                                    match stage.kind {
                                        BytecodeStageKind::Filter => {
                                            let Value::Bool(keep) = res else {
                                                return Err(self.error(
                                                    stage.span,
                                                    "Filter callback must return a boolean",
                                                ));
                                            };
                                            if !keep {
                                                continue 'candidate;
                                            }
                                        }
                                        BytecodeStageKind::Map => item = res,
                                        _ => unreachable!(),
                                    }
                                }
                                acc = self.invoke_callable(callback, &[acc, item], span)?;
                            }
                            return Ok(acc);
                        }
                        let mut iter = BytecodeIterator::new(source, span)?;
                        let mut acc = initial.clone();
                        while let Some(item) = iter.next(self, span)? {
                            acc = self.invoke_callable(callback, &[acc, item], span)?;
                        }
                        Ok(acc)
                    }
                    Value::Range { .. } => {
                        let mut iter = BytecodeIterator::new(source, span)?;
                        let mut acc = initial.clone();
                        while let Some(item) = iter.next(self, span)? {
                            acc = self.invoke_callable(callback, &[acc, item], span)?;
                        }
                        Ok(acc)
                    }
                    _ => Err(self.error(
                        span,
                        "fold requires a list, an initial value and a callback",
                    )),
                }
            }
            Builtin::Routine(id) => {
                thread_local! { static CACHE: std::cell::RefCell<std::collections::HashMap<crate::RoutineId,Value<'static>>> = std::cell::RefCell::default(); }
                let f = CACHE.with(|cache| -> Result<_, RuntimeError> {
                    if let Some(f) = cache.borrow().get(&id) {
                        return Ok(f.clone());
                    }
                    let f = crate::evaluate_bytecode(id.spec().source, 10_000)?;
                    cache.borrow_mut().insert(id, f.clone());
                    Ok(f)
                })?;
                if id.returns_sequence() {
                    let mut inputs = vec![f];
                    inputs.extend_from_slice(args);
                    self.pull(linq::PullOp::Deferred, &inputs, span)
                } else {
                    self.invoke_callable(&f, args, span)
                }
            }
            b if b.is_linq() => linq::evaluate(self, b, args, span),
            Builtin::Query(action, predicate) => {
                let Some((source, params)) = args.split_first() else {
                    return Err(self.error(span, "Query requires a source"));
                };
                use crate::runtime::QueryInput;
                let mut input = QueryInput::new(source, || BytecodeIterator::new(source, span))?;
                let limits = crate::runtime::QueryLimits {
                    memory: self.memory.clone(),
                    max_items: self.max_collection_items,
                };
                crate::runtime::run_query(action, predicate, params, limits, span, None, || {
                    if self.cancel.is_some_and(|c| c.is_cancelled()) {
                        return Err(self.error(span, "Execution cancelled"));
                    }
                    self.fuel = self
                        .fuel
                        .checked_sub(1)
                        .ok_or_else(|| self.error(span, "Execution limit exceeded"))?;
                    match &mut input {
                        QueryInput::List(iter) => Ok(iter.next().map(std::borrow::Cow::Borrowed)),
                        QueryInput::Sequence(cursor) => {
                            Ok(cursor.next(self, span)?.map(std::borrow::Cow::Owned))
                        }
                    }
                })
            }
            Builtin::First | Builtin::Count => {
                if !builtin.arity().contains(&args.len()) {
                    return Err(
                        self.error(span, "first/count require a source and optional predicate")
                    );
                }
                let predicate = args.get(1);
                if let Some(predicate) = predicate {
                    match predicate {
                        Value::Builtin(b) if b.arity().contains(&1) => {}
                        Value::BytecodeFunction(f) if f.arity() == 1 => {}
                        Value::Builtin(_) | Value::BytecodeFunction(_) => {
                            return Err(self
                                .error(span, "Callback argument count does not match operation"));
                        }
                        _ => return Err(self.error(span, "Predicate must be callable")),
                    }
                }
                if let [Value::List(items)] = args {
                    return Ok(match builtin {
                        Builtin::Count => Value::Number(items.len() as f64),
                        _ => match items.first() {
                            Some(item) => Value::Variant("Some", vec![item.clone()]),
                            None => Value::Variant("None", vec![]),
                        },
                    });
                }
                let mut cursor = BytecodeIterator::new(&args[0], span)?;
                let mut count = 0usize;
                while let Some(item) = cursor.next(self, span)? {
                    self.fuel = self
                        .fuel
                        .checked_sub(1)
                        .ok_or_else(|| self.error(span, "Execution limit exceeded"))?;
                    if let Some(predicate) = predicate {
                        let Value::Bool(matched) =
                            self.invoke_callable(predicate, std::slice::from_ref(&item), span)?
                        else {
                            return Err(self.error(span, "Predicate must return a boolean"));
                        };
                        if !matched {
                            continue;
                        }
                    }
                    if builtin == Builtin::First {
                        return Ok(Value::Variant("Some", vec![item]));
                    }
                    count += 1;
                }
                Ok(if builtin == Builtin::First {
                    Value::Variant("None", vec![])
                } else {
                    Value::Number(count as f64)
                })
            }
            Builtin::Any | Builtin::All => {
                if args.len() != 2 {
                    return Err(self.error(span, "any and all require a list and a callback"));
                }
                let (Value::List(items), callback) = (&args[0], &args[1]) else {
                    return Err(self.error(span, "any and all require a list and a callback"));
                };
                for item in items {
                    let Value::Bool(matched) =
                        self.invoke_callable(callback, std::slice::from_ref(item), span)?
                    else {
                        return Err(self.error(span, "Predicate callback must return bool"));
                    };
                    if builtin == Builtin::Any && matched {
                        return Ok(Value::Bool(true));
                    }
                    if builtin == Builtin::All && !matched {
                        return Ok(Value::Bool(false));
                    }
                }
                Ok(Value::Bool(builtin == Builtin::All))
            }
            Builtin::Range => {
                let (start, end, step) = range_bounds(args).map_err(|m| self.error(span, m))?;
                Ok(Value::Range { start, end, step })
            }
            Builtin::Iter => {
                let Some(source) = args.first() else {
                    return Err(self.error(span, "iter requires one list or sequence"));
                };
                match source {
                    Value::List(items) => Ok(Value::BytecodeSequence(Rc::new(BytecodeSequence {
                        source: BytecodeSequenceSource::List(items.clone()),
                        stages: Vec::new(),
                    }))),
                    Value::Range { start, end, step } => {
                        Ok(Value::BytecodeSequence(Rc::new(BytecodeSequence {
                            source: BytecodeSequenceSource::Range {
                                start: *start,
                                end: *end,
                                step: *step,
                            },
                            stages: Vec::new(),
                        })))
                    }
                    Value::BytecodeSequence(seq) => Ok(Value::BytecodeSequence(seq.clone())),
                    _ => Err(self.error(span, "iter requires one list or sequence")),
                }
            }
            Builtin::Collect => {
                if args.len() != 2 {
                    return Err(
                        self.error(span, "collect requires a sequence and maximum item count")
                    );
                }
                let source = &args[0];
                let Some(max_count) = args[1].as_usize_index() else {
                    if matches!(args[1], Value::Int(_) | Value::Number(_)) {
                        return Err(self.error(
                            span,
                            "Collection limit must be a nonnegative representable integer",
                        ));
                    }
                    return Err(
                        self.error(span, "collect requires a sequence and maximum item count")
                    );
                };
                // The requested maximum is checked before the source is opened,
                // like the tree-walk: refusing later would still pull from the
                // iterator, and the engines would disagree on the same script.
                if max_count > self.max_collection_items {
                    return Err(self.error(span, "Collection item limit exceeded"));
                }
                let mut iter = BytecodeIterator::new(source, span)?;
                let mut output = Vec::new();
                let mut cover = Cover::new(&self.memory);
                for _ in 0..max_count {
                    match iter.next(self, span)? {
                        Some(item) => {
                            if output.len() >= self.max_collection_items {
                                return Err(self.error(span, "Collection item limit exceeded"));
                            }
                            output.push(item);
                            cover
                                .cover_vec(&output)
                                .map_err(|e| self.cover_error(span, e))?;
                        }
                        None => break,
                    }
                }
                Ok(Value::List(output))
            }
            Builtin::Promote => {
                let [val] = args else {
                    return Err(self.error(span, "promote requires one argument"));
                };
                self.regions.bless_vm_value(val, &self.stack);
                Ok(val.clone())
            }
            Builtin::ArenaStats | Builtin::ArenaReset => {
                let Some(descriptor) = args.first() else {
                    return Err(self.error(span, "an arena record from arena(...) is required"));
                };
                let Value::Record(fields) = descriptor else {
                    return Err(self.error(span, "an arena record from arena(...) is required"));
                };
                let Some(Value::String(name)) = fields.get("name") else {
                    return Err(self.error(span, "arena record requires a name string"));
                };
                if builtin == Builtin::ArenaStats {
                    if args.len() != 1 {
                        return Err(self.error(span, "arena_stats requires one argument"));
                    }
                    return Ok(Value::Record(self.regions.arena_stats_record(name)));
                }
                if args.len() != 1 {
                    return Err(self.error(span, "arena_reset requires one argument"));
                }
                if self.regions.is_active_persistent(name) {
                    return Err(self.error(span, "cannot reset an active persistent arena"));
                }
                self.regions.reset_persistent(name);
                Ok(Value::Null)
            }
            Builtin::ArenaRun => {
                if args.len() != 2 {
                    return Err(self.error(span, "arena_run requires an arena and a callable"));
                }
                self.exec_arena_run_parts(&args[0], &args[1], span)
            }
            other => {
                let value = eval_pure_builtin(other, args).map_err(|msg| self.error(span, msg))?;
                self.check_value_limits(&value, span, 0)?;
                Ok(value)
            }
        }
    }

    pub(super) fn exec_arena_run_parts(
        &mut self,
        descriptor: &Value<'static>,
        callback: &Value<'static>,
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let Value::Record(fields) = descriptor else {
            return Err(self.error(span, "an arena record from arena(...) is required"));
        };
        let (budget_val, name_val, persistent_val, strict_val) = match fields.keys_slice() {
            [k0, k1, k2, k3]
                if k0 == "budget" && k1 == "name" && k2 == "persistent" && k3 == "strict" =>
            {
                let vals = fields.values_slice();
                (
                    Some(&vals[0]),
                    Some(&vals[1]),
                    Some(&vals[2]),
                    Some(&vals[3]),
                )
            }
            _ => (
                fields.get("budget"),
                fields.get("name"),
                fields.get("persistent"),
                fields.get("strict"),
            ),
        };
        let Some(Value::String(name)) = name_val else {
            return Err(self.error(span, "arena record requires a name string"));
        };
        if !matches!(callback, Value::BytecodeFunction(_) | Value::Builtin(_)) {
            return Err(self.error(span, "arena_run requires a callable"));
        }
        let budget = match budget_val {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_usize_index() {
                Some(b) => Some(b),
                None => {
                    return Err(self.error(span, "arena budget must be a non-negative integer"));
                }
            },
        };
        let strict = matches!(strict_val, Some(Value::Bool(true)));
        if matches!(persistent_val, Some(Value::Bool(true))) {
            if self.regions.is_active_persistent(name) {
                return Err(self.error(span, "persistent arena is already active"));
            }
            let (id, parked_set) =
                self.regions
                    .enter_persistent_arena(name, budget, strict, self.frames.len());
            let result = match &callback {
                Value::BytecodeFunction(handle) => {
                    let closure = downcast_closure(handle);
                    self.run_closure(&closure, &[])
                }
                _ => self.invoke_callable(&callback, &[], span),
            };
            let exit = self
                .regions
                .exit_persistent_arena(name.clone(), id, &parked_set, strict);
            let value = result?;
            exit.map_err(|msg| self.error(span, msg))?;
            return Ok(value);
        }
        let region = self
            .regions
            .enter_region(budget, Some(name), strict, true, self.frames.len());
        let result = match callback {
            Value::BytecodeFunction(handle) => {
                let closure = downcast_closure(handle);
                self.run_closure(&closure, &[])
            }
            _ => self.invoke_callable(callback, &[], span),
        };
        let exit = self.regions.exit_region(Some(region));
        let value = result?;
        exit.map_err(|msg| self.error(span, msg))?;
        Ok(value)
    }
}

impl Engine<'static> for Vm<'_> {
    type Cursor = BytecodeIterator;
    fn pull(
        &mut self,
        op: linq::PullOp,
        inputs: &[Value<'static>],
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let plan =
            linq::PullPlan::new(op, inputs, self.max_depth).map_err(|msg| self.error(span, msg))?;
        Ok(Value::BytecodeSequence(Rc::new(BytecodeSequence {
            source: BytecodeSequenceSource::Pull(plan, Rc::from(inputs)),
            stages: Vec::new(),
        })))
    }
    fn callback_arity(&self, f: &Value<'static>, arity: usize) -> bool {
        match f {
            Value::BytecodeFunction(f) => f.arity() == arity,
            Value::Builtin(b) => b.arity().contains(&arity),
            _ => false,
        }
    }
    fn defer(
        &mut self,
        source: &Value<'static>,
        op: linq::StreamOp,
        callback: Value<'static>,
        span: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        let Value::BytecodeSequence(source) =
            self.call_builtin(Builtin::Iter, std::slice::from_ref(source), span)?
        else {
            unreachable!()
        };
        let mut seq = (*downcast_sequence(&source)).clone();
        seq.stages.push(BytecodeSequenceStage {
            kind: BytecodeStageKind::Stream(op),
            callback,
            span,
        });
        Ok(Value::BytecodeSequence(Rc::new(seq)))
    }
    fn cursor(&mut self, v: &Value<'static>, s: Span) -> Result<Self::Cursor, RuntimeError> {
        BytecodeIterator::new(v, s)
    }
    fn next(
        &mut self,
        c: &mut Self::Cursor,
        s: Span,
    ) -> Result<Option<Value<'static>>, RuntimeError> {
        self.charge_work(1, s)?;
        c.next(self, s)
    }
    fn invoke(
        &mut self,
        f: &Value<'static>,
        a: &[Value<'static>],
        s: Span,
    ) -> Result<Value<'static>, RuntimeError> {
        self.invoke_callable(f, a, s)
    }
    fn charge_work(&mut self, n: usize, s: Span) -> Result<(), RuntimeError> {
        if self.cancel.is_some_and(|t| t.is_cancelled()) {
            return Err(self.error(s, "Execution cancelled"));
        }
        self.fuel = self
            .fuel
            .checked_sub(n)
            .ok_or_else(|| self.error(s, "Execution limit exceeded"))?;
        Ok(())
    }
    fn failure(&self, s: Span, m: &str) -> RuntimeError {
        self.error(s, m)
    }
    fn budget(&self) -> &crate::memory::Budget {
        &self.memory
    }
    fn string_limit(&self) -> usize {
        self.max_string_bytes
    }
    fn limit(&self) -> usize {
        self.max_collection_items
    }
}
