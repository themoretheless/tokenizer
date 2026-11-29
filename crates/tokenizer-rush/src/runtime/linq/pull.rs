//! Repeatable collection plans. Only a consumption owns cursors and buffered data.
use super::*;
use std::{collections::VecDeque, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullOp {
    Deferred,
    Order(bool),
    Join,
    Zip,
    ZipLongest,
    MergeSorted,
    Unfold,
    FlatMap,
    Split,
    Pairwise,
    Fields(crate::CollectionOp),
    Query(crate::QueryAction, crate::QueryPredicate),
    Groups(bool),
    Concat,
    Union,
    Intersect,
    Except,
    Window {
        width: usize,
        step: usize,
        keep_tail: bool,
    },
}

/// Downstream stages run iteratively, but a nested source pulls its parent
/// recursively. Cache the depth when composing plans (including shared DAGs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PullPlan {
    pub(crate) op: PullOp,
    pub(crate) depth: usize,
}
impl PullPlan {
    pub(crate) fn new(
        op: PullOp,
        inputs: &[Value<'_>],
        limit: usize,
    ) -> std::result::Result<Self, &'static str> {
        let depth = 1 + inputs
            .iter()
            .map(|v| match v {
                Value::Sequence(s) => match &s.source {
                    crate::runtime::SequenceSource::Pull(plan, _) => plan.depth,
                    _ => 0,
                },
                #[cfg(feature = "vm")]
                Value::BytecodeSequence(s) => s.source_depth(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        if depth > limit.min(64) {
            return Err("Sequence nesting limit exceeded");
        }
        Ok(Self { op, depth })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Input<C> {
    cursor: Option<Box<C>>,
    index: usize,
    ended: bool,
}
impl<C> Default for Input<C> {
    fn default() -> Self {
        Self {
            cursor: None,
            index: 0,
            ended: false,
        }
    }
}
impl<C> Input<C> {
    fn read<'s>(
        &mut self,
        e: &mut impl Engine<'s, Cursor = C>,
        value: &Value<'s>,
        span: Span,
    ) -> Result<Option<Value<'s>>> {
        if self.ended {
            return Ok(None);
        }
        let item = if let Value::List(items) = value {
            e.charge_work(1, span)?;
            let item = items.get(self.index).cloned();
            self.index += usize::from(item.is_some());
            self.ended = self.index == items.len();
            item
        } else {
            if self.cursor.is_none() {
                self.cursor = Some(Box::new(e.cursor(value, span)?))
            }
            e.next(self.cursor.as_deref_mut().unwrap(), span)?
        };
        if item.is_none() {
            self.ended = true;
            self.cursor = None;
        }
        Ok(item)
    }
}

#[derive(Debug)]
struct Slot<'s>(Value<'s>, #[allow(dead_code)] Cover);
impl PartialEq for Slot<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<'s> Slot<'s> {
    fn reserve(e: &impl Engine<'s>, item: Value<'s>, span: Span) -> Result<Rc<Self>> {
        let mut cover = Cover::new(e.budget());
        cover
            .cover_bytes(std::mem::size_of::<Self>() + std::mem::size_of::<Rc<Self>>())
            .map_err(|err| {
                e.failure(
                    span,
                    match err {
                        CoverError::Heap => "Heap limit exceeded",
                        CoverError::Allocated => "Allocation limit exceeded",
                    },
                )
            })?;
        Ok(Rc::new(Self(item, cover)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PullCursor<'s, C> {
    inputs: [Input<C>; 2],
    keys: BTreeSet<StoredKey>,
    emitted: BTreeSet<StoredKey>,
    window: VecDeque<Rc<Slot<'s>>>,
    skip: usize,
    position: usize,
    result: Option<Value<'s>>,
    lookahead: Option<Value<'s>>,
    join: Option<BTreeMap<StoredKey, Vec<Rc<Slot<'s>>>>>,
    current_key: Option<StoredKey>,
}

impl<C> Default for PullCursor<'_, C> {
    fn default() -> Self {
        Self {
            inputs: Default::default(),
            keys: BTreeSet::new(),
            emitted: BTreeSet::new(),
            window: VecDeque::new(),
            skip: 0,
            position: 0,
            result: None,
            lookahead: None,
            join: None,
            current_key: None,
        }
    }
}

impl<'s, C> PullCursor<'s, C> {
    #[cfg(feature = "vm")]
    pub(crate) fn children(&self) -> impl Iterator<Item = &C> {
        self.inputs.iter().filter_map(|i| i.cursor.as_deref())
    }
    #[cfg(feature = "vm")]
    pub(crate) fn buffered(&self) -> impl Iterator<Item = &Value<'s>> {
        self.window
            .iter()
            .map(|s| &s.0)
            .chain(self.result.iter())
            .chain(self.lookahead.iter())
            .chain(
                self.join
                    .iter()
                    .flat_map(|j| j.values().flatten().map(|s| &s.0)),
            )
    }
    pub(crate) fn next(
        &mut self,
        e: &mut impl Engine<'s, Cursor = C>,
        op: PullOp,
        args: &[Value<'s>],
        span: Span,
    ) -> Result<Option<Value<'s>>> {
        // A deferred callback may return a newly constructed sequence whose parent
        // depth could not be included when the outer plan was constructed.
        thread_local! {static DEPTH:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
        struct DepthGuard;
        impl Drop for DepthGuard {
            fn drop(&mut self) {
                DEPTH.set(DEPTH.get() - 1);
            }
        }
        if DEPTH.get() >= 64 {
            return Err(e.failure(span, "Sequence nesting limit exceeded"));
        }
        DEPTH.set(DEPTH.get() + 1);
        let _depth = DepthGuard;
        let [left, right] = &mut self.inputs;
        match op {
            PullOp::Deferred | PullOp::Order(_) | PullOp::Groups(_) => {
                if self.result.is_none() {
                    self.result = Some(match op {
                        PullOp::Deferred => e.invoke(&args[0], &args[1..], span)?,
                        PullOp::Order(desc) => {
                            let cursor = e.cursor(&args[0], span)?;
                            let mut cover = Cover::new(e.budget());
                            Value::List(
                                indexed(e, cursor, &args[1], desc, &mut cover, span)?
                                    .into_iter()
                                    .map(|r| r.item)
                                    .collect(),
                            )
                        }
                        PullOp::Groups(fold) => groups(e, args, fold, span)?,
                        _ => unreachable!(),
                    });
                }
                left.read(e, self.result.as_ref().unwrap(), span)
            }
            PullOp::FlatMap => loop {
                if let Some(inner) = &self.result
                    && let Some(v) = right.read(e, inner, span)?
                {
                    return Ok(Some(v));
                }
                let Some(v) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                let nested = e.invoke(&args[1], &[v], span)?;
                if !source_value(&nested) {
                    return Err(e.failure(span, "flat_map callback must return a list or sequence"));
                }
                self.result = Some(nested);
                *right = Input::default();
            },
            PullOp::Split => {
                let [Value::String(text), Value::String(separator)] = args else {
                    unreachable!()
                };
                if self.position > text.len() {
                    return Ok(None);
                }
                let rest = &text[self.position..];
                let n = if separator.is_empty() {
                    let Some(c) = rest.chars().next() else {
                        return Ok(None);
                    };
                    c.len_utf8()
                } else {
                    rest.find(separator).unwrap_or(rest.len())
                };
                let part = &rest[..n];
                self.position = if !separator.is_empty() && n == rest.len() {
                    text.len() + 1
                } else {
                    self.position + n + separator.len()
                };
                e.charge_work(n, span)?;
                if n > e.string_limit() {
                    return Err(e.failure(span, "String byte limit exceeded"));
                }
                Ok(Some(Value::String(part.to_owned())))
            }
            PullOp::Unfold => {
                let seed = self.result.take().unwrap_or_else(|| args[0].clone());
                match e.invoke(&args[1], &[seed], span)? {
                    Value::Variant("None", _) => Ok(None),
                    Value::Variant("Some", mut values) if values.len() == 1 => {
                        if let Value::Tuple(mut pair) = values.pop().unwrap()
                            && pair.len() == 2
                        {
                            self.result = pair.pop();
                            return Ok(pair.pop());
                        }
                        Err(e.failure(span, "unfold step must return Some((item,state)) or None()"))
                    }
                    _ => {
                        Err(e.failure(span, "unfold step must return Some((item,state)) or None()"))
                    }
                }
            }
            PullOp::MergeSorted => {
                if self.result.is_none() {
                    self.result = left.read(e, &args[0], span)?
                }
                if self.lookahead.is_none() {
                    self.lookahead = right.read(e, &args[1], span)?
                }
                let from_left = match (&self.result, &self.lookahead) {
                    (Some(a), Some(b)) => matches!(
                        crate::ops::eval_binary_values("<=", a.clone(), b.clone())
                            .map_err(|msg| e.failure(span, msg))?,
                        Value::Bool(true)
                    ),
                    _ => self.result.is_some(),
                };
                Ok(if from_left {
                    self.result.take()
                } else {
                    self.lookahead.take()
                })
            }
            PullOp::ZipLongest => {
                let a = left.read(e, &args[0], span)?;
                let b = right.read(e, &args[1], span)?;
                if a.is_none() && b.is_none() {
                    return Ok(None);
                }
                if e.limit() < 2 {
                    return Err(e.failure(span, "Collection item limit exceeded"));
                }
                Ok(Some(Value::Tuple(vec![
                    a.unwrap_or_else(|| args[2].clone()),
                    b.unwrap_or_else(|| args[2].clone()),
                ])))
            }
            PullOp::Zip => {
                let Some(a) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                let Some(b) = right.read(e, &args[1], span)? else {
                    return Ok(None);
                };
                if e.limit() < 2 {
                    return Err(e.failure(span, "Collection item limit exceeded"));
                }
                Ok(Some(Value::Tuple(vec![a, b])))
            }
            PullOp::Pairwise => {
                if self.result.is_none() {
                    self.result = left.read(e, &args[0], span)?;
                }
                let Some(next) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                let prev = self.result.replace(next.clone()).unwrap();
                Ok(Some(Value::Tuple(vec![prev, next])))
            }
            PullOp::Fields(op) => {
                let Value::Record(fields) = &args[0] else {
                    return Err(e.failure(span, "Expected a record"));
                };
                let i = self.position;
                let Some(k) = fields.keys_slice().get(i) else {
                    return Ok(None);
                };
                self.position += 1;
                Ok(Some(match op {
                    crate::CollectionOp::keys => Value::String(k.clone()),
                    crate::CollectionOp::values => fields.values_slice()[i].clone(),
                    _ => Value::Tuple(vec![
                        Value::String(k.clone()),
                        fields.values_slice()[i].clone(),
                    ]),
                }))
            }
            PullOp::Query(action, predicate) => loop {
                use crate::QueryAction::{
                    Collect, Indices, Reject, SkipUntil, SkipWhile, TakeUntil, TakeWhile,
                };
                let Some(item) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                let matched = predicate.accepts(&item, &args[1..]);
                let i = self.position;
                self.position += 1;
                match action {
                    Indices if matched => return Ok(Some(Value::Number(i as f64))),
                    Collect if matched => return Ok(Some(item)),
                    Reject if !matched => return Ok(Some(item)),
                    TakeWhile | TakeUntil => {
                        return Ok((matched == (action == TakeWhile)).then_some(item));
                    }
                    SkipWhile | SkipUntil if self.skip != 0 || matched != (action == SkipWhile) => {
                        self.skip = 1;
                        return Ok(Some(item));
                    }
                    _ => {}
                }
            },
            PullOp::Join => loop {
                if let Some(k) = &self.current_key
                    && let Some(v) = self
                        .join
                        .as_ref()
                        .unwrap()
                        .get(k)
                        .and_then(|xs| xs.get(self.position))
                {
                    self.position += 1;
                    let pair = vec![self.result.as_ref().unwrap().clone(), v.0.clone()];
                    return Ok(Some(if let Some(f) = args.get(4) {
                        e.invoke(f, &pair, span)?
                    } else {
                        Value::Tuple(pair)
                    }));
                }
                let Some(item) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                if self.join.is_none() {
                    #[allow(clippy::mutable_key_type)]
                    let mut groups = BTreeMap::<StoredKey, Vec<Rc<Slot>>>::new();
                    let mut count = 0;
                    while let Some(v) = right.read(e, &args[1], span)? {
                        if count >= e.limit() {
                            return Err(e.failure(span, "Collection item limit exceeded"));
                        }
                        let k = key(e, &v, Some(&args[3]), span)?;
                        groups
                            .entry(k)
                            .or_default()
                            .push(Slot::reserve(e, v, span)?);
                        count += 1;
                    }
                    if groups.is_empty() {
                        return Ok(None);
                    }
                    self.join = Some(groups);
                }
                self.current_key = Some(key(e, &item, Some(&args[2]), span)?);
                self.result = Some(item);
                self.position = 0;
            },
            PullOp::Window {
                width,
                step,
                keep_tail,
            } => {
                while self.skip > 0 {
                    if left.read(e, &args[0], span)?.is_none() {
                        return Ok(None);
                    }
                    self.skip -= 1;
                }
                while self.window.len() < width {
                    let Some(item) = left.read(e, &args[0], span)? else {
                        break;
                    };
                    if self.window.len() >= e.limit() {
                        return Err(e.failure(span, "Collection item limit exceeded"));
                    }
                    self.window.push_back(Slot::reserve(e, item, span)?);
                }
                if self.window.is_empty() || (!keep_tail && self.window.len() < width) {
                    self.window.clear();
                    return Ok(None);
                }
                e.charge_work(self.window.len(), span)?;
                let row = self.window.iter().map(|item| item.0.clone()).collect();
                self.window.drain(..step.min(self.window.len()));
                self.skip = step.saturating_sub(width);
                Ok(Some(Value::List(row)))
            }
            PullOp::Concat | PullOp::Union => loop {
                let value = match left.read(e, &args[0], span)? {
                    Some(item) => item,
                    None => match right.read(e, &args[1], span)? {
                        Some(item) => item,
                        None => return Ok(None),
                    },
                };
                if op == PullOp::Concat {
                    return Ok(Some(value));
                }
                let k = key(e, &value, None, span)?;
                if collections::insert(e, &mut self.keys, k, span)? {
                    return Ok(Some(value));
                }
            },
            PullOp::Intersect | PullOp::Except => loop {
                if op == PullOp::Intersect
                    && self.keys.is_empty()
                    && (right.ended || matches!(&args[1], Value::List(xs) if xs.is_empty()))
                {
                    return Ok(None);
                }
                let Some(item) = left.read(e, &args[0], span)? else {
                    return Ok(None);
                };
                let k = key(e, &item, None, span)?;
                if self.emitted.contains(&k) {
                    continue;
                }
                let mut found = self.keys.contains(&k);
                while !found && !right.ended {
                    let Some(value) = right.read(e, &args[1], span)? else {
                        self.emitted.clear();
                        break;
                    };
                    let candidate = key(e, &value, None, span)?;
                    found = candidate == k;
                    if !self.emitted.contains(&candidate) {
                        collections::insert(e, &mut self.keys, candidate, span)?;
                    }
                }
                if op == PullOp::Intersect && found {
                    self.keys.remove(&k);
                    if !right.ended {
                        collections::insert(e, &mut self.emitted, k, span)?;
                    }
                    return Ok(Some(item));
                }
                if op == PullOp::Except && !found {
                    collections::insert(e, &mut self.keys, k, span)?;
                    return Ok(Some(item));
                }
            },
        }
    }
}
