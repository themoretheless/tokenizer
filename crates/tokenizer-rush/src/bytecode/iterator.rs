//! Lazy sequence and iterator types for the Bytecode VM.
use crate::bytecode::vm::Vm;
use crate::runtime::linq::{Engine, StreamOp, StreamState};
use crate::{RuntimeError, Value};
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

/// A repeatable sequence with deferred transformation stages in bytecode VM.
#[derive(Clone, Debug, PartialEq)]
pub struct BytecodeSequence {
    pub source: BytecodeSequenceSource,
    pub stages: Vec<BytecodeSequenceStage>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BytecodeSequenceSource {
    List(Vec<Value<'static>>),
    Pull(crate::runtime::linq::PullPlan, Rc<[Value<'static>]>),
    Range { start: f64, end: f64, step: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BytecodeSequenceStage {
    pub callback: Value<'static>,
    pub kind: BytecodeStageKind,
    pub span: Span,
}

/// How a sequence stage transforms a source item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BytecodeStageKind {
    /// Replaces the item with the callback result.
    Map,
    /// Keeps the item only while the callback is truthy.
    Filter,
    /// Expands the item into the list returned by the callback, emitting its
    /// elements one at a time before the remaining source items.
    FlatMap,
    Stream(StreamOp),
}

/// Active cursor iterating over a list, range, or sequence in bytecode VM.
#[derive(Clone, Debug, PartialEq)]
pub enum BytecodeIterator {
    Pull {
        op: crate::runtime::linq::PullOp,
        inputs: Rc<[Value<'static>]>,
        state: Box<crate::runtime::linq::PullCursor<'static, BytecodeIterator>>,
    },
    List {
        items: Vec<Value<'static>>,
        index: usize,
    },
    Range {
        start: f64,
        end: f64,
        step: f64,
        index: usize,
        previous: Option<f64>,
    },
    Sequence {
        source_iter: Box<BytecodeIterator>,
        stages: Vec<BytecodeSequenceStage>,
        /// Buffered flat_map expansions: value plus the stage index it resumes at.
        pending: std::collections::VecDeque<(Value<'static>, usize)>,
        finished: bool,
        stream: StreamState,
    },
}

impl BytecodeStageKind {
    fn stream(self) -> Option<StreamOp> {
        match self {
            Self::Stream(op) => Some(op),
            _ => None,
        }
    }
}

impl BytecodeIterator {
    pub fn new(value: &Value<'static>, span: Span) -> Result<Self, RuntimeError> {
        match value {
            Value::List(items) => Ok(BytecodeIterator::List {
                items: items.clone(),
                index: 0,
            }),
            Value::Range { start, end, step } => {
                if *step == 0.0 {
                    return Err(RuntimeError {
                        module: None,
                        span,
                        message: "Range step must be nonzero".into(),
                        stack: Vec::new(),
                        location: None,
                    });
                }
                if !start.is_finite() || !end.is_finite() || !step.is_finite() {
                    return Err(RuntimeError {
                        module: None,
                        span,
                        message: "Range arguments must be finite".into(),
                        stack: Vec::new(),
                        location: None,
                    });
                }
                Ok(BytecodeIterator::Range {
                    start: *start,
                    end: *end,
                    step: *step,
                    index: 0,
                    previous: None,
                })
            }
            Value::BytecodeSequence(seq) => {
                let seq = super::native::downcast_sequence(seq);
                let source_iter = match &seq.source {
                    BytecodeSequenceSource::Pull(op, inputs) => Self::Pull {
                        op: op.op,
                        inputs: inputs.clone(),
                        state: Default::default(),
                    },
                    BytecodeSequenceSource::List(items) => BytecodeIterator::List {
                        items: items.clone(),
                        index: 0,
                    },
                    BytecodeSequenceSource::Range { start, end, step } => BytecodeIterator::Range {
                        start: *start,
                        end: *end,
                        step: *step,
                        index: 0,
                        previous: None,
                    },
                };
                Ok(BytecodeIterator::Sequence {
                    source_iter: Box::new(source_iter),
                    stages: seq.stages.clone(),
                    pending: std::collections::VecDeque::new(),
                    finished: false,
                    stream: StreamState::new(seq.stages.iter().map(|s| s.kind.stream())),
                })
            }
            Value::Sequence(seq) => {
                if let Some(b_seq) = BytecodeSequence::from_runtime_sequence(seq) {
                    return Self::new(&Value::BytecodeSequence(Rc::new(b_seq)), span);
                }
                Err(RuntimeError {
                    module: None,
                    span,
                    message: "Host sequence not supported in bytecode yet".into(),
                    stack: Vec::new(),
                    location: None,
                })
            }
            _ => Err(RuntimeError {
                module: None,
                span,
                message: "Expected a list or sequence".into(),
                stack: Vec::new(),
                location: None,
            }),
        }
    }

    #[inline]
    pub fn next(
        &mut self,
        vm: &mut Vm,
        span: Span,
    ) -> Result<Option<Value<'static>>, RuntimeError> {
        match self {
            Self::Pull { op, inputs, state } => state.next(vm, *op, inputs, span),
            BytecodeIterator::List { items, index } => {
                if *index < items.len() {
                    let item = items[*index].clone();
                    *index += 1;
                    Ok(Some(item))
                } else {
                    Ok(None)
                }
            }
            BytecodeIterator::Range {
                start,
                end,
                step,
                index,
                previous,
            } => {
                let current = (*index as f64).mul_add(*step, *start);
                if *previous == Some(current) || !current.is_finite() {
                    return Err(vm.error(span, "Range cannot advance finitely"));
                }
                if if *step > 0.0 {
                    current >= *end
                } else {
                    current <= *end
                } {
                    return Ok(None);
                }
                *previous = Some(current);
                *index += 1;
                Ok(Some(Value::Number(current)))
            }
            BytecodeIterator::Sequence {
                source_iter,
                stages,
                pending,
                finished,
                stream,
            } => {
                if *finished {
                    return Ok(None);
                }
                'candidate: loop {
                    if stream.finished(pending.front().map_or(0, |(_, resume)| *resume)) {
                        *finished = true;
                        return Ok(None);
                    }
                    if vm.fuel == 0 {
                        return Err(vm.error(span, "Execution limit exceeded"));
                    }
                    vm.fuel -= 1;

                    let (mut item, mut stage_index) =
                        if let Some((value, resume)) = pending.pop_front() {
                            (value, resume)
                        } else {
                            let Some(item) = source_iter.next(vm, span)? else {
                                *finished = true;
                                return Ok(None);
                            };
                            (item, 0)
                        };

                    while stage_index < stages.len() {
                        let stage = &stages[stage_index];
                        if let BytecodeStageKind::Stream(op) = stage.kind {
                            let key;
                            let value = if op == StreamOp::DistinctBy {
                                key = vm.invoke_callable(
                                    &stage.callback,
                                    std::slice::from_ref(&item),
                                    stage.span,
                                )?;
                                &key
                            } else {
                                &item
                            };
                            if !stream
                                .accepts(
                                    stage_index,
                                    op,
                                    value,
                                    vm.max_collection_items,
                                    vm.budget(),
                                )
                                .map_err(|m| vm.error(stage.span, m))?
                            {
                                continue 'candidate;
                            }
                            stage_index += 1;
                            continue;
                        }
                        let res = vm.invoke_callable(
                            &stage.callback,
                            std::slice::from_ref(&item),
                            stage.span,
                        )?;
                        stage_index += 1;
                        match stage.kind {
                            BytecodeStageKind::Stream(_) => unreachable!(),
                            BytecodeStageKind::Filter => {
                                let Value::Bool(keep) = res else {
                                    return Err(vm.error(
                                        stage.span,
                                        "Filter callback must return a boolean",
                                    ));
                                };
                                if !keep {
                                    continue 'candidate;
                                }
                            }
                            BytecodeStageKind::Map => item = res,
                            BytecodeStageKind::FlatMap => {
                                let Value::List(values) = res else {
                                    return Err(vm.error(
                                        stage.span,
                                        "flat_map callback must return a list",
                                    ));
                                };
                                let mut values = values.into_iter();
                                let Some(first) = values.next() else {
                                    continue 'candidate;
                                };
                                let buffered: Vec<(Value<'static>, usize)> =
                                    values.map(|value| (value, stage_index)).collect();
                                for entry in buffered.into_iter().rev() {
                                    pending.push_front(entry);
                                }
                                item = first;
                            }
                        }
                    }
                    return Ok(Some(item));
                }
            }
        }
    }
}
