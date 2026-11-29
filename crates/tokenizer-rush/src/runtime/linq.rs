//! Shared collection operators for the interpreter and bytecode VM.
mod collections;
mod pull;
use super::{Builtin, Result, RuntimeError, Value, int_f64_cmp};
use crate::{
    Span,
    memory::{Budget, Cover, CoverError},
};
pub use pull::{PullCursor, PullOp, PullPlan};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Debug)]
enum Numeric {
    Int(i64),
    Float(f64),
}
impl Ord for Numeric {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(b).unwrap(),
            (Self::Int(a), Self::Float(b)) => int_f64_cmp(*a, *b).unwrap(),
            (Self::Float(a), Self::Int(b)) => int_f64_cmp(*b, *a).unwrap().reverse(),
        }
    }
}
impl PartialOrd for Numeric {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Numeric {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Numeric {}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Null,
    Bool(bool),
    Number(Numeric),
    String(String),
    Tuple(Vec<Key>),
    List(Vec<Key>),
    Record(Vec<(String, Key)>),
    Variant(&'static str, Vec<Key>),
}
impl Key {
    fn from_value(value: &Value<'_>) -> std::result::Result<Self, &'static str> {
        fn convert(v: &Value<'_>, depth: usize) -> std::result::Result<Key, &'static str> {
            if depth > 64 {
                return Err("Collection key nesting limit exceeded");
            }
            let children = |xs: &[Value<'_>]| {
                xs.iter()
                    .map(|x| convert(x, depth + 1))
                    .collect::<std::result::Result<_, _>>()
            };
            Ok(match v {
                Value::Null => Key::Null,
                Value::Bool(b) => Key::Bool(*b),
                Value::Number(n) if n.is_finite() => Key::Number(Numeric::Float(*n)),
                Value::Int(n) => Key::Number(Numeric::Int(*n)),
                Value::String(s) => Key::String(s.clone()),
                Value::Tuple(xs) => Key::Tuple(children(xs)?),
                Value::List(xs) => Key::List(children(xs)?),
                Value::Variant(tag, xs) => Key::Variant(tag, children(xs)?),
                Value::Record(fields) => {
                    let mut pairs = fields
                        .iter()
                        .map(|(k, v)| Ok((k.clone(), convert(v, depth + 1)?)))
                        .collect::<std::result::Result<Vec<_>, &str>>()?;
                    pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                    Key::Record(pairs)
                }
                _ => return Err("Unsupported collection key"),
            })
        }
        convert(value, 0)
    }
}

/// Cursor clones share both the key and the reservation for its storage.
#[derive(Clone, Debug)]
struct StoredKey(std::rc::Rc<(Key, Cover)>);
impl StoredKey {
    fn new(value: &Value<'_>, budget: &Budget) -> std::result::Result<Self, &'static str> {
        fn bytes(key: &Key) -> usize {
            std::mem::size_of::<Key>()
                + match key {
                    Key::String(s) => s.len(),
                    Key::Tuple(xs) | Key::List(xs) | Key::Variant(_, xs) => {
                        xs.iter().map(bytes).sum()
                    }
                    Key::Record(xs) => xs
                        .iter()
                        .map(|(k, v)| std::mem::size_of::<String>() + k.len() + bytes(v))
                        .sum(),
                    _ => 0,
                }
        }
        let key = Key::from_value(value)?;
        let mut cover = Cover::new(budget);
        cover.cover_bytes(bytes(&key)).map_err(|e| match e {
            CoverError::Heap => "Heap limit exceeded",
            CoverError::Allocated => "Allocation limit exceeded",
        })?;
        Ok(Self(std::rc::Rc::new((key, cover))))
    }
}
impl PartialEq for StoredKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.0 == other.0.0
    }
}
impl Eq for StoredKey {}
impl Ord for StoredKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.0.cmp(&other.0.0)
    }
}
impl PartialOrd for StoredKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamOp {
    Take(usize),
    Skip(usize),
    Distinct,
    DistinctBy,
}

/// Per-consumption state. A completed take may still have downstream flat_map
/// output buffered. Its stage index determines which pending values can drain.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamState {
    visited: BTreeMap<usize, usize>,
    stop: Option<usize>,
    seen: BTreeMap<usize, BTreeSet<StoredKey>>,
}
impl StreamState {
    pub(crate) fn new(stages: impl Iterator<Item = Option<StreamOp>>) -> Self {
        let stop = stages
            .enumerate()
            .filter_map(|(i, k)| (k == Some(StreamOp::Take(0))).then_some(i))
            .last();
        Self {
            stop,
            ..Self::default()
        }
    }
    pub(crate) fn finished(&self, resume: usize) -> bool {
        self.stop.is_some_and(|stage| resume <= stage)
    }
    pub(crate) fn accepts(
        &mut self,
        index: usize,
        op: StreamOp,
        key: &Value<'_>,
        limit: usize,
        budget: &Budget,
    ) -> std::result::Result<bool, &'static str> {
        match op {
            StreamOp::Take(n) | StreamOp::Skip(n) => {
                let visited = self.visited.entry(index).or_default();
                if *visited >= n {
                    return Ok(matches!(op, StreamOp::Skip(_)));
                }
                *visited += 1;
                if op == StreamOp::Take(n) && *visited == n {
                    self.stop = Some(index.max(self.stop.unwrap_or(0)));
                }
                Ok(matches!(op, StreamOp::Take(_)))
            }
            StreamOp::Distinct | StreamOp::DistinctBy => {
                #[allow(clippy::mutable_key_type)]
                let seen = self.seen.entry(index).or_default();
                let key = StoredKey::new(key, budget)?;
                if seen.contains(&key) {
                    return Ok(false);
                }
                if seen.len() >= limit {
                    return Err("Collection item limit exceeded");
                }
                seen.insert(key);
                Ok(true)
            }
        }
    }
}

pub(crate) trait Engine<'s> {
    type Cursor;
    fn pull(&mut self, op: PullOp, args: &[Value<'s>], span: Span) -> Result<Value<'s>>;
    fn defer(
        &mut self,
        source: &Value<'s>,
        op: StreamOp,
        callback: Value<'s>,
        span: Span,
    ) -> Result<Value<'s>>;
    fn callback_arity(&self, f: &Value<'s>, arity: usize) -> bool;
    fn cursor(&mut self, source: &Value<'s>, span: Span) -> Result<Self::Cursor>;
    fn next(&mut self, cursor: &mut Self::Cursor, span: Span) -> Result<Option<Value<'s>>>;
    fn invoke(&mut self, function: &Value<'s>, args: &[Value<'s>], span: Span)
    -> Result<Value<'s>>;
    fn charge_work(&mut self, n: usize, span: Span) -> Result<()>;
    fn failure(&self, span: Span, message: &str) -> RuntimeError;
    fn budget(&self) -> &Budget;
    fn limit(&self) -> usize;
    fn string_limit(&self) -> usize;
}

fn stream_op(b: Builtin, args: &[Value<'_>]) -> std::result::Result<StreamOp, &'static str> {
    match b {
        Builtin::Distinct => Ok(StreamOp::Distinct),
        Builtin::DistinctBy => Ok(StreamOp::DistinctBy),
        Builtin::Take | Builtin::Skip => {
            let n = args[1]
                .as_usize_index()
                .ok_or("Slice count must be a nonnegative integer")?;
            Ok(if b == Builtin::Take {
                StreamOp::Take(n)
            } else {
                StreamOp::Skip(n)
            })
        }
        _ => unreachable!(),
    }
}

fn push<'s, T>(
    engine: &impl Engine<'s>,
    items: &mut Vec<T>,
    cover: &mut Cover,
    item: T,
    span: Span,
) -> Result<()> {
    if items.len() >= engine.limit() {
        return Err(engine.failure(span, "Collection item limit exceeded"));
    }
    items.push(item);
    cover.cover_vec(items).map_err(|e| {
        engine.failure(
            span,
            match e {
                CoverError::Heap => "Heap limit exceeded",
                CoverError::Allocated => "Allocation limit exceeded",
            },
        )
    })
}

fn key<'s>(
    e: &mut impl Engine<'s>,
    item: &Value<'s>,
    select: Option<&Value<'s>>,
    span: Span,
) -> Result<StoredKey> {
    let selected;
    let v = if let Some(f) = select {
        selected = e.invoke(f, std::slice::from_ref(item), span)?;
        &selected
    } else {
        item
    };
    StoredKey::new(v, e.budget()).map_err(|msg| e.failure(span, msg))
}

fn optional(v: Option<Value<'_>>) -> Value<'_> {
    match v {
        Some(x) => Value::Variant("Some", vec![x]),
        None => Value::Variant("None", vec![]),
    }
}

struct Row<'s> {
    key: StoredKey,
    index: usize,
    item: Value<'s>,
}
fn indexed<'s, E: Engine<'s>>(
    e: &mut E,
    mut cursor: E::Cursor,
    selector: &Value<'s>,
    descending: bool,
    cover: &mut Cover,
    span: Span,
) -> Result<Vec<Row<'s>>> {
    let mut rows = Vec::new();
    while let Some(item) = e.next(&mut cursor, span)? {
        let key = key(e, &item, Some(selector), span)?;
        let index = rows.len();
        push(e, &mut rows, cover, Row { key, index, item }, span)?;
    }
    e.charge_work(
        rows.len()
            .saturating_mul(rows.len().checked_ilog2().unwrap_or(0) as usize),
        span,
    )?;
    rows.sort_unstable_by(|a, b| {
        let cmp = if descending {
            b.key.cmp(&a.key)
        } else {
            a.key.cmp(&b.key)
        };
        cmp.then_with(|| a.index.cmp(&b.index))
    });
    Ok(rows)
}

pub(crate) fn source_value(value: &Value<'_>) -> bool {
    match value {
        Value::List(_) | Value::Range { .. } | Value::Sequence(_) => true,
        #[cfg(feature = "vm")]
        Value::BytecodeSequence(_) => true,
        _ => false,
    }
}

pub(crate) fn sequence_terminal<'s>(
    e: &mut impl Engine<'s>,
    b: Builtin,
    args: &[Value<'s>],
    span: Span,
) -> Option<Result<Value<'s>>> {
    if !matches!(
        b,
        Builtin::Len | Builtin::Get | Builtin::Contains | Builtin::Join
    ) || !b.arity().contains(&args.len())
        || !source_value(&args[0])
        || matches!(args[0], Value::List(_))
    {
        return None;
    }
    Some((|| {
        let mut c = e.cursor(&args[0], span)?;
        let position = if b == Builtin::Get {
            Some(args[1].as_usize_index().ok_or_else(|| {
                e.failure(span, "Collection index must be a non-negative integer")
            })?)
        } else {
            None
        };
        let sep = if b == Builtin::Join {
            let Value::String(s) = &args[1] else {
                return Err(e.failure(span, "join requires a string separator"));
            };
            s.as_str()
        } else {
            ""
        };
        let mut i = 0;
        let mut text = String::new();
        while let Some(v) = e.next(&mut c, span)? {
            if position == Some(i) {
                return Ok(optional(Some(v)));
            }
            if b == Builtin::Contains && crate::ops::values_equal(&v, &args[1]) {
                return Ok(Value::Bool(true));
            }
            if b == Builtin::Join {
                let mut part = String::new();
                crate::runtime::format_value_for_display(&v, &mut part, 0);
                let extra = part.len().saturating_add(if i > 0 { sep.len() } else { 0 });
                if text.len().saturating_add(extra) > e.string_limit() {
                    return Err(e.failure(span, "String byte limit exceeded"));
                }
                e.charge_work(extra, span)?;
                if i > 0 {
                    text.push_str(sep)
                }
                text.push_str(&part);
            }
            i += 1;
        }
        Ok(match b {
            Builtin::Len => Value::Number(i as f64),
            Builtin::Get => optional(None),
            Builtin::Contains => Value::Bool(false),
            _ => Value::String(text),
        })
    })())
}

// Geometry constructors need random access. Consume sequence inputs only at this boundary.
pub(crate) fn geometry_args<'s>(
    e: &mut impl Engine<'s>,
    b: Builtin,
    args: &[Value<'s>],
    span: Span,
) -> Result<Option<Vec<Value<'s>>>> {
    let n = match b {
        Builtin::Polygon => 1,
        Builtin::Mesh | Builtin::GridMesh => 2,
        _ => return Ok(None),
    };
    if args.len() < n {
        return Ok(None);
    }
    let lazy = |v: &Value| source_value(v) && !matches!(v, Value::List(_));
    let nested = b == Builtin::Mesh && matches!(&args[1],Value::List(xs) if xs.iter().any(lazy));
    if !nested && !args[..n].iter().any(lazy) {
        return Ok(None);
    }
    let mut result = args.to_vec();
    for v in &mut result[..n] {
        if lazy(v) {
            *v = collections::evaluate(
                e,
                crate::CollectionOp::toList,
                std::slice::from_ref(v),
                span,
            )?;
        }
    }
    if b == Builtin::Mesh
        && let Value::List(rows) = &mut result[1]
    {
        for v in rows {
            if lazy(v) {
                *v = collections::evaluate(
                    e,
                    crate::CollectionOp::toList,
                    std::slice::from_ref(v),
                    span,
                )?;
            }
        }
    }
    Ok(Some(result))
}

fn groups<'s>(
    e: &mut impl Engine<'s>,
    args: &[Value<'s>],
    fold: bool,
    span: Span,
) -> Result<Value<'s>> {
    let mut cursor = e.cursor(&args[0], span)?;
    let mut positions = BTreeMap::<String, usize>::new();
    let mut rows = Vec::<(String, Value<'s>, Cover)>::new();
    let mut cover = Cover::new(e.budget());
    while let Some(item) = e.next(&mut cursor, span)? {
        let Value::String(k) = e.invoke(&args[1], std::slice::from_ref(&item), span)? else {
            return Err(e.failure(span, "Group key must be a string"));
        };
        if k.len() > e.string_limit() {
            return Err(e.failure(span, "String byte limit exceeded"));
        }
        let pos = if let Some(&p) = positions.get(&k) {
            p
        } else {
            if e.limit() < 2 {
                return Err(e.failure(span, "Collection item limit exceeded"));
            }
            if (if fold { 5 } else { 6 }) > e.string_limit() {
                return Err(e.failure(span, "String byte limit exceeded"));
            }
            let p = rows.len();
            positions.insert(k.clone(), p);
            let init = if fold {
                args[2].clone()
            } else {
                Value::List(Vec::new())
            };
            push(
                e,
                &mut rows,
                &mut cover,
                (k, init, Cover::new(e.budget())),
                span,
            )?;
            p
        };
        let (_, acc, items_cover) = &mut rows[pos];
        if fold {
            *acc = e.invoke(&args[3], &[std::mem::replace(acc, Value::Null), item], span)?;
        } else if let Value::List(xs) = acc {
            push(e, xs, items_cover, item, span)?;
        }
    }
    Ok(Value::List(
        rows.into_iter()
            .map(|(k, v, _)| {
                Value::Record(crate::RecordMap::from([
                    ("key".into(), Value::String(k)),
                    (if fold { "value" } else { "values" }.into(), v),
                ]))
            })
            .collect(),
    ))
}

pub(crate) fn evaluate<'s>(
    e: &mut impl Engine<'s>,
    b: Builtin,
    args: &[Value<'s>],
    span: Span,
) -> Result<Value<'s>> {
    use Builtin::{Average, JoinBy, Max, MaxBy, Min, MinBy, OrderBy, OrderByDescending, Sum};
    if !b.arity().contains(&args.len()) {
        return Err(e.failure(span, "Incorrect collection operator argument count"));
    }
    for &(index, arity) in b.callback_arities() {
        if args
            .get(index)
            .is_some_and(|callback| !e.callback_arity(callback, arity))
        {
            return Err(e.failure(
                span,
                "Expected a callable selector with the specified argument count",
            ));
        }
    }
    if let Builtin::Collection(op) = b {
        return collections::evaluate(e, op, args, span);
    }
    if matches!(
        b,
        Builtin::Take | Builtin::Skip | Builtin::Distinct | Builtin::DistinctBy
    ) {
        let op = stream_op(b, args).map_err(|m| e.failure(span, m))?;
        let selector = (b == Builtin::DistinctBy).then(|| &args[1]);
        return e.defer(&args[0], op, selector.cloned().unwrap_or(Value::Null), span);
    }
    if b == Builtin::Split {
        if !matches!(args, [Value::String(_), Value::String(_)]) {
            return Err(e.failure(span, "split requires string arguments"));
        }
        return e.pull(PullOp::Split, args, span);
    }
    let plan = match b {
        OrderBy | OrderByDescending => Some(PullOp::Order(b == OrderByDescending)),
        JoinBy => Some(PullOp::Join),
        Builtin::Zip => Some(PullOp::Zip),
        Builtin::FlatMap => Some(PullOp::FlatMap),
        Builtin::GroupBy | Builtin::FoldBy => Some(PullOp::Groups(b == Builtin::FoldBy)),
        Builtin::Query(action, predicate) => {
            predicate
                .validate(&args[1..])
                .map_err(|msg| e.failure(span, msg))?;
            Some(PullOp::Query(action, predicate))
        }
        _ => None,
    };
    if let Some(plan) = plan {
        if !source_value(&args[0])
            || (matches!(plan, PullOp::Join | PullOp::Zip) && !source_value(&args[1]))
        {
            return Err(e.failure(span, "Expected a list or sequence"));
        }
        return e.pull(plan, args, span);
    }
    let mut cursor = e.cursor(&args[0], span)?;
    let mut best: Option<(StoredKey, Value)> = None;
    let mut total = Value::Int(0);
    let mut count = 0usize;
    let mut mean = 0.0f64;
    while let Some(item) = e.next(&mut cursor, span)? {
        count += 1;
        if matches!(b, Min | Max | MinBy | MaxBy) {
            let k = key(e, &item, args.get(1), span)?;
            if best.as_ref().is_none_or(|(old, _)| {
                if matches!(b, Min | MinBy) {
                    k < *old
                } else {
                    k > *old
                }
            }) {
                best = Some((k, item));
            }
        } else {
            let value = if let Some(f) = args.get(1) {
                e.invoke(f, std::slice::from_ref(&item), span)?
            } else {
                item
            };
            let x = value
                .as_f64()
                .ok_or_else(|| e.failure(span, "Aggregate requires numeric values"))?;
            if b == Average {
                // Avoid overflow for opposite-sign extremes as well as repeated MAX.
                let n = count as f64;
                mean = if x.is_sign_negative() == mean.is_sign_negative() {
                    mean + (x - mean) / n
                } else {
                    mean * ((n - 1.0) / n) + x / n
                };
                continue;
            }
            total = match (&total, &value) {
                (Value::Int(a), Value::Int(x)) => Value::Int(
                    a.checked_add(*x)
                        .ok_or_else(|| e.failure(span, "Integer sum overflow"))?,
                ),
                _ => {
                    let sum = total.as_f64().unwrap() + x;
                    if !sum.is_finite() {
                        return Err(e.failure(span, "Non-finite aggregate"));
                    }
                    Value::Number(sum)
                }
            };
        }
    }
    Ok(match b {
        Sum if count == 0 => Value::Number(0.0),
        Sum => total,
        Average => optional((count != 0).then_some(Value::Number(mean))),
        _ => optional(best.map(|(_, v)| v)),
    })
}
