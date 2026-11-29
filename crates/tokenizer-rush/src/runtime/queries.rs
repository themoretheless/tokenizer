//! Single-pass collection queries. Both evaluators supply a budgeted input cursor.
use super::{Result, RuntimeError, Value, int_f64_cmp};
use crate::memory::{Budget, Cover, CoverError};
use crate::{QueryAction as A, QueryPredicate as P, Span};
use std::{borrow::Cow, cmp::Ordering};

fn numeric_cmp(a: &Value<'_>, b: &Value<'_>) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(b),
        (Value::Int(a), Value::Number(b)) => int_f64_cmp(*a, *b),
        (Value::Number(a), Value::Int(b)) => int_f64_cmp(*b, *a).map(Ordering::reverse),
        _ => None,
    }
}

impl P {
    pub(crate) fn validate(self, args: &[Value<'_>]) -> std::result::Result<(), &'static str> {
        if args.len() != self.arguments() {
            return Err("Incorrect query argument count");
        }
        match self {
            Self::Lt | Self::Le | Self::Gt | Self::Ge | Self::Between | Self::Outside => {
                if !args
                    .iter()
                    .all(|v| matches!(v, Value::Int(_) | Value::Number(_)))
                {
                    return Err("Query bounds must be numeric");
                }
                if args.len() == 2 && numeric_cmp(&args[0], &args[1]) == Some(Ordering::Greater) {
                    return Err("Lower query bound exceeds upper bound");
                }
            }
            Self::TextEq | Self::StartsWith | Self::EndsWith | Self::HasKey
                if !matches!(args, [Value::String(_)]) =>
            {
                return Err("Query requires a string argument");
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn accepts(self, item: &Value<'_>, args: &[Value<'_>]) -> bool {
        use Value as V;
        match self {
            Self::Lt => numeric_cmp(item, &args[0]).is_some_and(Ordering::is_lt),
            Self::Le => numeric_cmp(item, &args[0]).is_some_and(Ordering::is_le),
            Self::Gt => numeric_cmp(item, &args[0]).is_some_and(Ordering::is_gt),
            Self::Ge => numeric_cmp(item, &args[0]).is_some_and(Ordering::is_ge),
            Self::Between | Self::Outside => {
                let (Some(lo), Some(hi)) =
                    (numeric_cmp(item, &args[0]), numeric_cmp(item, &args[1]))
                else {
                    return false;
                };
                (lo.is_ge() && hi.is_le()) == (self == Self::Between)
            }
            Self::Negative => numeric_cmp(item, &V::Int(0)).is_some_and(Ordering::is_lt),
            Self::Positive => numeric_cmp(item, &V::Int(0)).is_some_and(Ordering::is_gt),
            Self::Zero => numeric_cmp(item, &V::Int(0)) == Some(Ordering::Equal),
            Self::Integral => {
                matches!(item, V::Int(_)) || matches!(item, V::Number(n) if n.fract() == 0.0)
            }
            Self::Even | Self::Odd => {
                let even = match item {
                    V::Int(i) => i % 2 == 0,
                    V::Number(n) if n.fract() == 0.0 => n % 2.0 == 0.0,
                    _ => return false,
                };
                even == (self == Self::Even)
            }
            Self::StartsWith | Self::EndsWith | Self::TextEq => {
                let (V::String(s), [V::String(pattern)]) = (item, args) else {
                    return false;
                };
                match self {
                    Self::StartsWith => s.starts_with(pattern),
                    Self::EndsWith => s.ends_with(pattern),
                    _ => s == pattern,
                }
            }
            Self::HasKey => {
                matches!((item, args), (V::Record(fields), [V::String(key)]) if fields.contains_key(key))
            }
            Self::EmptyText => matches!(item, V::String(s) if s.is_empty()),
            Self::Number => matches!(item, V::Number(_) | V::Int(_)),
            Self::Int => matches!(item, V::Int(_)),
            Self::Float => matches!(item, V::Number(_)),
            Self::Bool => matches!(item, V::Bool(_)),
            Self::True => matches!(item, V::Bool(true)),
            Self::False => matches!(item, V::Bool(false)),
            Self::Null => matches!(item, V::Null),
            Self::String => matches!(item, V::String(_)),
            Self::List => matches!(item, V::List(_)),
            Self::Tuple => matches!(item, V::Tuple(_)),
            Self::Record => matches!(item, V::Record(_)),
            Self::Some => matches!(item, V::Variant("Some", _)),
            Self::None => matches!(item, V::Variant("None", _)),
            Self::Ok => matches!(item, V::Variant("Ok", _)),
            Self::Err => matches!(item, V::Variant("Err", _)),
        }
    }
}

fn optional(item: Option<Value<'_>>) -> Value<'_> {
    match item {
        Some(value) => Value::Variant("Some", vec![value]),
        None => Value::Variant("None", vec![]),
    }
}

/// Iterate existing list items by reference. Sequence cursors yield owned values.
pub(crate) enum QueryInput<'a, 's, C> {
    List(std::slice::Iter<'a, Value<'s>>),
    Sequence(C),
}

impl<'a, 's, C> QueryInput<'a, 's, C> {
    pub(crate) fn new(source: &'a Value<'s>, cursor: impl FnOnce() -> Result<C>) -> Result<Self> {
        match source {
            Value::List(items) => Ok(Self::List(items.iter())),
            _ => Ok(Self::Sequence(cursor()?)),
        }
    }
}

pub(crate) struct QueryLimits {
    pub memory: Budget,
    pub max_items: usize,
}

pub(crate) fn run_query<'a, 's: 'a>(
    action: A,
    predicate: P,
    args: &[Value<'s>],
    limits: QueryLimits,
    span: Span,
    module: Option<&str>,
    mut next: impl FnMut() -> Result<Option<Cow<'a, Value<'s>>>>,
) -> Result<Value<'s>> {
    let error = |message: &str| RuntimeError {
        module: module.map(str::to_owned),
        span,
        location: None,
        stack: Vec::new(),
        message: message.into(),
    };
    predicate.validate(args).map_err(error)?;
    if action == A::Partition && limits.max_items < 2 {
        return Err(error("Collection item limit exceeded"));
    }
    let mut count = 0usize;
    let mut index = 0usize;
    let mut found = None;
    let mut skipping = true;
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    let mut kept_cover = Cover::new(&limits.memory);
    let mut rejected_cover = Cover::new(&limits.memory);
    while let Some(item) = next()? {
        let matched = predicate.accepts(&item, args);
        let position = Value::Number(index as f64);
        index += 1;
        let (output, cover, value) = match action {
            A::First if matched => return Ok(optional(Some(item.into_owned()))),
            A::FirstIndex if matched => return Ok(optional(Some(position))),
            A::Last if matched => {
                found = Some(item.into_owned());
                continue;
            }
            A::LastIndex if matched => {
                found = Some(position);
                continue;
            }
            A::Single if matched => {
                if found.is_some() {
                    return Ok(optional(None));
                }
                found = Some(item.into_owned());
                continue;
            }
            A::Count if matched => {
                count += 1;
                continue;
            }
            A::Any | A::None if matched => return Ok(Value::Bool(action == A::Any)),
            A::All if !matched => return Ok(Value::Bool(false)),
            A::Indices if matched => (&mut kept, &mut kept_cover, Cow::Owned(position)),
            A::Collect if matched => (&mut kept, &mut kept_cover, item),
            A::Reject if !matched => (&mut kept, &mut kept_cover, item),
            A::Partition if !matched => (&mut rejected, &mut rejected_cover, item),
            A::Partition => (&mut kept, &mut kept_cover, item),
            A::TakeWhile | A::TakeUntil => {
                if matched == (action == A::TakeUntil) {
                    break;
                }
                (&mut kept, &mut kept_cover, item)
            }
            A::SkipWhile | A::SkipUntil => {
                skipping &= matched == (action == A::SkipWhile);
                if skipping {
                    continue;
                }
                (&mut kept, &mut kept_cover, item)
            }
            _ => continue,
        };
        if output.len() >= limits.max_items {
            return Err(error("Collection item limit exceeded"));
        }
        output.push(value.into_owned());
        cover.cover_vec(output).map_err(|e| {
            error(match e {
                CoverError::Allocated => "Allocation limit exceeded",
                CoverError::Heap => "Heap limit exceeded",
            })
        })?;
    }
    Ok(match action {
        A::First | A::FirstIndex | A::Last | A::LastIndex | A::Single => optional(found),
        A::Count => Value::Number(count as f64),
        A::Any => Value::Bool(false),
        A::None | A::All => Value::Bool(true),
        A::Partition => Value::Tuple(vec![Value::List(kept), Value::List(rejected)]),
        _ => Value::List(kept),
    })
}
