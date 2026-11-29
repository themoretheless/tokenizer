use super::{CancellationToken, Result, Runtime, RuntimeError, Value, ValueType, memory};
use crate::runtime::linq::{StreamOp, StreamState};
use std::borrow::Cow;
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

/// Factory for a host-owned source. Each consumption opens a fresh iterator.
/// Keep resource handles in the iterator and release them in its Drop implementation.
pub trait HostSequence: std::fmt::Debug {
    fn open(
        &self,
        cancellation: &CancellationToken,
    ) -> std::result::Result<Box<dyn HostSequenceIterator>, String>;
}

/// One opened source. Values own their data; no reference to a temporary host buffer escapes.
/// Blocking implementations must cooperate with the cancellation token themselves.
pub trait HostSequenceIterator {
    fn next(
        &mut self,
        cancellation: &CancellationToken,
    ) -> std::result::Result<Option<Value<'static>>, String>;
}

#[derive(Clone, Debug)]
pub(crate) struct HostSource {
    pub(crate) factory: Rc<dyn HostSequence>,
    pub(crate) item_type: ValueType,
}

impl PartialEq for HostSource {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.factory, &other.factory) && self.item_type == other.item_type
    }
}

/// Repeatable sequence with deferred transformations. Construct through Rush builtins.
#[derive(Clone, Debug, PartialEq)]
pub struct Sequence<'s> {
    pub(crate) source: SequenceSource<'s>,
    pub(crate) stages: SequenceStages<'s>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SequenceSource<'s> {
    Range { start: f64, end: f64, step: f64 },
    List(memory::Buffer<Value<'s>>),
    Host(HostSource),
    Pull(super::linq::PullPlan, memory::Buffer<Value<'s>>),
}

/// How a sequence stage transforms a source item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StageKind {
    /// Replaces the item with the callback result.
    Map,
    /// Keeps the item only while the callback returns true.
    Filter,
    /// Expands the item into the list returned by the callback, emitting its
    /// elements one at a time before the remaining source items.
    FlatMap,
    Stream(StreamOp),
}

impl StageKind {
    fn stream(self) -> Option<StreamOp> {
        match self {
            Self::Stream(op) => Some(op),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SequenceStage<'s> {
    pub(crate) callback: Value<'s>,
    pub(crate) kind: StageKind,
    pub(crate) span: Span,
    pub(crate) module: Option<&'s str>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SequenceStages<'s>(
    pub(crate) Option<memory::Shared<memory::Slots<SequenceStage<'s>>>>,
);

impl PartialEq for SequenceStages<'_> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<'s> std::ops::Deref for SequenceStages<'s> {
    type Target = [SequenceStage<'s>];

    fn deref(&self) -> &Self::Target {
        self.0.as_deref().map(|slots| &**slots).unwrap_or(&[])
    }
}

impl<'s> SequenceStages<'s> {
    pub(crate) fn capacity(&self) -> usize {
        self.0.as_ref().map_or(0, |slots| slots.capacity())
    }

    pub(crate) fn append(
        &mut self,
        budget: &memory::Budget,
        stage: SequenceStage<'s>,
    ) -> std::result::Result<(), memory::AllocationError> {
        let size = self
            .len()
            .checked_add(1)
            .ok_or(memory::AllocationError::Capacity)?;
        let mut slots = memory::Slots::new(budget, size)?;
        for existing in self.iter() {
            slots
                .push(existing.clone())
                .expect("stage capacity reserved");
        }
        slots.push(stage).expect("stage capacity reserved");
        let shared = memory::Shared::new(budget, slots)?;
        self.0 = Some(shared);
        Ok(())
    }
}

pub(crate) struct SequenceCursor<'s> {
    pub(crate) sequence: Rc<Sequence<'s>>,
    pub(crate) index: usize,
    pub(crate) previous: Option<f64>,
    pub(crate) host: Option<Box<dyn HostSequenceIterator>>,
    pub(crate) finished: bool,
    stream: StreamState,
    pull: Option<Box<super::linq::PullCursor<'s, SequenceCursor<'s>>>>,
    /// Buffered flat_map expansions: value plus the stage index it resumes at.
    pub(crate) pending: std::collections::VecDeque<(Value<'s>, usize)>,
}

impl<'s> Runtime<'_, 's> {
    pub(crate) fn sequence_cursor(
        &mut self,
        value: Value<'s>,
        span: Span,
    ) -> Result<SequenceCursor<'s>> {
        let sequence = match value {
            Value::Sequence(sequence) => sequence,
            #[cfg(feature = "vm")]
            Value::BytecodeSequence(seq) => {
                Rc::new(seq.to_runtime_sequence(&self.memory, self.module, span)?)
            }
            Value::Range { start, end, step } => Rc::new(Sequence {
                source: SequenceSource::Range { start, end, step },
                stages: SequenceStages::default(),
            }),
            Value::List(items) => Rc::new(Sequence {
                source: SequenceSource::List(
                    memory::Buffer::from_iter(&self.memory, items).map_err(|e| RuntimeError {
                        stack: Vec::new(),
                        location: None,
                        module: self.module.map(str::to_owned),
                        span,
                        message: e.message("Runtime sequence source allocation failed"),
                    })?,
                ),
                stages: SequenceStages::default(),
            }),
            _ => return self.error(span, "Expected a list or sequence"),
        };
        Ok(SequenceCursor {
            pull: None,
            stream: StreamState::new(sequence.stages.iter().map(|s| s.kind.stream())),
            sequence,
            index: 0,
            previous: None,
            host: None,
            finished: false,
            pending: std::collections::VecDeque::new(),
        })
    }

    pub(crate) fn sequence_next(
        &mut self,
        cursor: &mut SequenceCursor<'s>,
        span: Span,
    ) -> Result<Option<Value<'s>>> {
        if cursor.finished {
            return Ok(None);
        }
        'candidate: loop {
            if cursor
                .stream
                .finished(cursor.pending.front().map_or(0, |(_, resume)| *resume))
            {
                cursor.finished = true;
                cursor.host = None;
                cursor.pull = None;
                return Ok(None);
            }
            self.charge(1, span)?;
            let (mut item, mut stage_index) = if let Some((value, resume)) =
                cursor.pending.pop_front()
            {
                (value, resume)
            } else {
                let item = match &cursor.sequence.source {
                    SequenceSource::Pull(op, inputs) => {
                        let pull = cursor.pull.get_or_insert_with(Default::default);
                        let Some(item) = pull.next(self, op.op, inputs, span)? else {
                            cursor.finished = true;
                            cursor.pull = None;
                            return Ok(None);
                        };
                        item
                    }
                    SequenceSource::Host(source) => {
                        if cursor.host.is_none() {
                            cursor.host = Some(source.factory.open(self.cancellation).map_err(
                                |message| RuntimeError {
                                    stack: Vec::new(),
                                    location: None,
                                    module: self.module.map(str::to_owned),
                                    span,
                                    message,
                                },
                            )?);
                            self.check(span)?;
                        }
                        let next = cursor
                            .host
                            .as_mut()
                            .unwrap()
                            .next(self.cancellation)
                            .map_err(|message| RuntimeError {
                                stack: Vec::new(),
                                location: None,
                                module: self.module.map(str::to_owned),
                                span,
                                message,
                            })?;
                        self.check(span)?;
                        let Some(item) = next else {
                            cursor.finished = true;
                            cursor.host = None;
                            return Ok(None);
                        };
                        self.host_value_size(&item, span, 0)?;
                        if !source.item_type.accepts(&item) {
                            return self.error(
                                span,
                                "Host sequence item does not match its declared type",
                            );
                        }
                        item
                    }
                    SequenceSource::List(items) => match items.get(cursor.index) {
                        Some(item) => item.clone(),
                        None => return Ok(None),
                    },
                    SequenceSource::Range { start, end, step } => {
                        let current = (cursor.index as f64).mul_add(*step, *start);
                        if cursor.previous == Some(current) || !current.is_finite() {
                            return self.error(span, "Range cannot advance finitely");
                        }
                        if if *step > 0.0 {
                            current >= *end
                        } else {
                            current <= *end
                        } {
                            return Ok(None);
                        }
                        cursor.previous = Some(current);
                        Value::Number(current)
                    }
                };
                cursor.index = cursor.index.checked_add(1).ok_or_else(|| RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: self.module.map(str::to_owned),
                    span,
                    message: "Sequence index overflow".into(),
                })?;
                (item, 0)
            };
            while stage_index < cursor.sequence.stages.len() {
                let stage = &cursor.sequence.stages[stage_index];
                if let StageKind::Stream(op) = stage.kind {
                    let key;
                    let value = if op == StreamOp::DistinctBy {
                        let previous = self.module;
                        self.module = stage.module;
                        let res = self.call(
                            stage.callback.clone(),
                            Cow::Borrowed(std::slice::from_ref(&item)),
                            stage.span,
                        );
                        self.module = previous;
                        key = res?;
                        &key
                    } else {
                        &item
                    };
                    if !cursor
                        .stream
                        .accepts(
                            stage_index,
                            op,
                            value,
                            self.max_collection_items,
                            &self.memory,
                        )
                        .map_err(|message| RuntimeError {
                            module: stage.module.map(str::to_owned),
                            span: stage.span,
                            stack: Vec::new(),
                            location: None,
                            message: message.into(),
                        })?
                    {
                        continue 'candidate;
                    }
                    stage_index += 1;
                    continue;
                }
                let previous_module = self.module;
                self.module = stage.module;
                let result = self.call(
                    stage.callback.clone(),
                    Cow::Borrowed(std::slice::from_ref(&item)),
                    stage.span,
                );
                let result = match stage.kind {
                    StageKind::Stream(_) => unreachable!(),
                    StageKind::Filter => result.and_then(|value| {
                        if matches!(value, Value::Bool(_)) {
                            Ok(value)
                        } else {
                            self.error(stage.span, "Filter callback must return a boolean")
                        }
                    }),
                    StageKind::FlatMap => result.and_then(|value| {
                        if matches!(value, Value::List(_)) {
                            Ok(value)
                        } else {
                            self.error(stage.span, "Flat map callback must return a list")
                        }
                    }),
                    StageKind::Map => result,
                };
                self.module = previous_module;
                let result = result?;
                stage_index += 1;
                match stage.kind {
                    StageKind::Stream(_) => unreachable!(),
                    StageKind::Filter => {
                        if result == Value::Bool(false) {
                            continue 'candidate;
                        }
                    }
                    StageKind::Map => item = result,
                    StageKind::FlatMap => {
                        let Value::List(values) = result else {
                            unreachable!("flat_map result checked above")
                        };
                        let mut values = values.into_iter();
                        let Some(first) = values.next() else {
                            continue 'candidate;
                        };
                        let buffered: Vec<(Value<'s>, usize)> =
                            values.map(|value| (value, stage_index)).collect();
                        if !buffered.is_empty() {
                            self.collection_growth(cursor.pending.len(), buffered.len(), span)?;
                            for entry in buffered.into_iter().rev() {
                                cursor.pending.push_front(entry);
                            }
                        }
                        item = first;
                    }
                }
            }
            return Ok(Some(item));
        }
    }
}
