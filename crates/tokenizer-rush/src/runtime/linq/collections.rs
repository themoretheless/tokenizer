use super::*;
use crate::CollectionOp as Op;

fn size<'s>(e: &impl Engine<'s>, value: &Value<'_>, span: Span) -> Result<usize> {
    value
        .as_usize_index()
        .filter(|n| *n != 0)
        .ok_or_else(|| e.failure(span, "Window width and step must be positive integers"))
}

// StoredKey compares only immutable Key; Cover tracks memory budget.
#[allow(clippy::mutable_key_type)]
pub(super) fn insert<'s>(
    e: &impl Engine<'s>,
    set: &mut BTreeSet<StoredKey>,
    key: StoredKey,
    span: Span,
) -> Result<bool> {
    if set.len() >= e.limit() && !set.contains(&key) {
        return Err(e.failure(span, "Collection item limit exceeded"));
    }
    Ok(set.insert(key))
}

pub(super) fn evaluate<'s>(
    e: &mut impl Engine<'s>,
    op: Op,
    args: &[Value<'s>],
    span: Span,
) -> Result<Value<'s>> {
    if matches!(op, Op::keys | Op::values | Op::entries) {
        if !matches!(&args[0], Value::Record(_)) {
            return Err(e.failure(span, "Expected a record"));
        }
        return e.pull(PullOp::Fields(op), args, span);
    }
    if op == Op::fromEntries {
        let mut c = e.cursor(&args[0], span)?;
        let mut out = crate::RecordMap::default();
        while let Some(pair) = e.next(&mut c, span)? {
            let (Value::Tuple(fields) | Value::List(fields)) = pair else {
                return Err(e.failure(span, "Expected a key/value pair"));
            };
            let [Value::String(k), v] = fields.as_slice() else {
                return Err(e.failure(span, "Expected a string key and value"));
            };
            if !out.contains_key(k) && out.len() >= e.limit() {
                return Err(e.failure(span, "Collection item limit exceeded"));
            }
            out.insert(k.clone(), v.clone());
        }
        return Ok(Value::Record(out));
    }
    if op == Op::toList {
        let mut c = e.cursor(&args[0], span)?;
        let mut out = Vec::new();
        let mut cover = Cover::new(e.budget());
        while let Some(v) = e.next(&mut c, span)? {
            push(e, &mut out, &mut cover, v, span)?;
        }
        return Ok(Value::List(out));
    }
    if op == Op::unfold {
        if !e.callback_arity(&args[1], 1) {
            return Err(e.failure(span, "unfold requires a step function with one parameter"));
        }
        return e.pull(PullOp::Unfold, args, span);
    }
    let (operation, inputs) = match op {
        Op::window | Op::chunk => {
            let width = size(e, &args[1], span)?;
            let step = if op == Op::chunk {
                width
            } else if let Some(s) = args.get(2) {
                size(e, s, span)?
            } else {
                1
            };
            (
                PullOp::Window {
                    width,
                    step,
                    keep_tail: op == Op::chunk,
                },
                &args[..1],
            )
        }
        Op::mergeSorted => (PullOp::MergeSorted, args),
        Op::zipLongest => (PullOp::ZipLongest, args),
        Op::pairwise => (PullOp::Pairwise, args),
        Op::union => (PullOp::Union, args),
        Op::except => (PullOp::Except, args),
        Op::intersect => (PullOp::Intersect, args),
        Op::concat => (PullOp::Concat, args),
        _ => unreachable!(),
    };
    let sources = if op == Op::zipLongest {
        &inputs[..2]
    } else {
        inputs
    };
    for source in sources {
        let valid = match source {
            Value::List(_) | Value::Sequence(_) | Value::Range { .. } => true,
            #[cfg(feature = "vm")]
            Value::BytecodeSequence(_) => true,
            _ => false,
        };
        if !valid {
            return Err(e.failure(span, "Expected a list or sequence"));
        }
    }
    e.pull(operation, inputs, span)
}
