//! Bytecode-engine implementations of the runtime's native object traits.
//!
//! The tree-walk runtime owns the traits (`NativeClosure`, `NativeSequence`,
//! `NativeIterator`); this module adapts the concrete VM types to them and
//! provides downcast helpers for the engine's internal use.
use super::iterator::{
    BytecodeIterator, BytecodeSequence, BytecodeSequenceSource, BytecodeSequenceStage,
    BytecodeStageKind,
};
use super::opcode::BytecodeClosure;
use super::vm::Vm;
use crate::memory::{self, Budget};
use crate::runtime::{NativeClosure, NativeIterator, NativeSequence, SequenceSource, StageKind};
use crate::{RuntimeError, Sequence, Value};
use std::any::Any;
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

/// Recover the concrete VM closure behind a native closure handle.
pub(crate) fn downcast_closure(rc: &Rc<dyn NativeClosure>) -> Rc<BytecodeClosure> {
    rc.clone()
        .rc_any()
        .downcast::<BytecodeClosure>()
        .expect("native closure is a bytecode closure")
}

/// Borrow the concrete VM closure behind a native closure handle.
pub(crate) fn downcast_closure_ref(rc: &Rc<dyn NativeClosure>) -> &BytecodeClosure {
    rc.as_any()
        .downcast_ref::<BytecodeClosure>()
        .expect("native closure is a bytecode closure")
}

/// Recover the concrete VM sequence behind a native sequence handle.
pub(crate) fn downcast_sequence(rc: &Rc<dyn NativeSequence>) -> &BytecodeSequence {
    rc.as_any()
        .downcast_ref::<BytecodeSequence>()
        .expect("native sequence is a bytecode sequence")
}

impl NativeClosure for BytecodeClosure {
    fn fn_name(&self) -> Option<&str> {
        self.function.name.as_deref()
    }

    fn arity(&self) -> usize {
        self.function.arity
    }

    fn heap_size(&self) -> usize {
        std::mem::size_of::<BytecodeClosure>()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn rc_any(self: Rc<Self>) -> Rc<dyn Any> {
        self
    }

    fn native_eq(&self, other: &dyn NativeClosure) -> bool {
        other
            .as_any()
            .downcast_ref::<BytecodeClosure>()
            .is_some_and(|other| self == other)
    }

    fn run_with_budget(
        &self,
        arguments: &[Value<'static>],
        fuel: usize,
        memory: Budget,
    ) -> std::result::Result<(Value<'static>, usize), RuntimeError> {
        // The frame stack holds `Rc<BytecodeClosure>`; re-wrapping shares the
        // function and upvalue cells, preserving closure identity semantics.
        let closure = Rc::new(self.clone());
        let mut vm = Vm::with_shared_budget(fuel, memory);
        let value = vm.run_closure(&closure, arguments)?;
        Ok((value, vm.fuel()))
    }
}

impl NativeSequence for BytecodeSequence {
    fn source_depth(&self) -> usize {
        match &self.source {
            BytecodeSequenceSource::Pull(plan, _) => plan.depth,
            _ => 0,
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn native_eq(&self, other: &dyn NativeSequence) -> bool {
        other.as_any().downcast_ref::<BytecodeSequence>() == Some(self)
    }

    fn to_runtime_sequence<'s>(
        &self,
        memory: &Budget,
        module: Option<&'s str>,
        span: Span,
    ) -> std::result::Result<Sequence<'s>, RuntimeError> {
        let error = |e: memory::AllocationError, what: &str| RuntimeError {
            stack: Vec::new(),
            location: None,
            module: module.map(str::to_owned),
            span,
            message: e.message(what),
        };
        let source = match &self.source {
            BytecodeSequenceSource::Range { start, end, step } => SequenceSource::Range {
                start: *start,
                end: *end,
                step: *step,
            },
            BytecodeSequenceSource::Pull(op, items) => SequenceSource::Pull(
                *op,
                memory::Buffer::from_iter(memory, items.iter().cloned())
                    .map_err(|e| error(e, "Runtime sequence source allocation failed"))?,
            ),
            BytecodeSequenceSource::List(items) => SequenceSource::List(
                memory::Buffer::from_iter(memory, items.iter().cloned())
                    .map_err(|e| error(e, "Runtime sequence source allocation failed"))?,
            ),
        };
        let mut stages = crate::runtime::SequenceStages::default();
        for stage in &self.stages {
            stages
                .append(
                    memory,
                    crate::runtime::SequenceStage {
                        callback: stage.callback.clone(),
                        kind: match stage.kind {
                            BytecodeStageKind::Stream(op) => StageKind::Stream(op),
                            BytecodeStageKind::Map => StageKind::Map,
                            BytecodeStageKind::Filter => StageKind::Filter,
                            BytecodeStageKind::FlatMap => StageKind::FlatMap,
                        },
                        span: stage.span,
                        module,
                    },
                )
                .map_err(|e| error(e, "Runtime sequence stage allocation failed"))?;
        }
        Ok(Sequence { source, stages })
    }
}

impl NativeIterator for BytecodeIterator {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn native_eq(&self, other: &dyn NativeIterator) -> bool {
        other.as_any().downcast_ref::<BytecodeIterator>() == Some(self)
    }
}

impl BytecodeSequence {
    /// Convert a tree-walk runtime sequence into a VM sequence. Host-backed
    /// sources and non-static callbacks cannot cross the boundary.
    pub(crate) fn from_runtime_sequence(sequence: &Sequence<'_>) -> Option<BytecodeSequence> {
        let source = match &sequence.source {
            SequenceSource::Range { start, end, step } => BytecodeSequenceSource::Range {
                start: *start,
                end: *end,
                step: *step,
            },
            SequenceSource::Pull(op, items) => {
                let values = items
                    .iter()
                    .map(|v| match v {
                        Value::Sequence(seq) => Some(Value::BytecodeSequence(Rc::new(
                            Self::from_runtime_sequence(seq)?,
                        ))),
                        value => value.to_static(),
                    })
                    .collect::<Option<Vec<_>>>()?;
                BytecodeSequenceSource::Pull(*op, values.into())
            }
            SequenceSource::List(buf) => {
                let items: Option<Vec<Value<'static>>> =
                    buf.iter().map(|v| v.to_static()).collect();
                BytecodeSequenceSource::List(items?)
            }
            SequenceSource::Host(_) => return None,
        };
        let mut stages = Vec::with_capacity(sequence.stages.len());
        for stage in sequence.stages.iter() {
            stages.push(BytecodeSequenceStage {
                callback: stage.callback.to_static()?,
                kind: match stage.kind {
                    StageKind::Stream(op) => BytecodeStageKind::Stream(op),
                    StageKind::Map => BytecodeStageKind::Map,
                    StageKind::Filter => BytecodeStageKind::Filter,
                    StageKind::FlatMap => BytecodeStageKind::FlatMap,
                },
                span: stage.span,
            });
        }
        Some(BytecodeSequence { source, stages })
    }
}
