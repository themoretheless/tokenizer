//! Built-in standard library functions for Mica.

use std::collections::BTreeSet;

use crate::ast::{DocBody, Expr, ExprKind, FieldKey, ListItem, ObjEntry, UnaryOp};
use crate::diagnostic::Diagnostic;
use crate::emit::to_json_compact;
use crate::eval::{EvalCtx, Evaluator, FuncVal, RVal};
use crate::parser::parse;
use crate::regex::Regex;
use crate::span::Span;
use crate::value::Value;

pub(crate) const BUILTIN_NAMES: &[&str] = &[
    // Collections
    "len",
    "keys",
    "values",
    "entries",
    "contains",
    "merge",
    "flatten",
    "unique",
    "sort",
    "reverse",
    "take",
    "skip",
    "map",
    "filter",
    "any",
    "all",
    "fold",
    "range",
    "enumerate",
    "zip",
    "min",
    "max",
    "sum",
    "join",
    "concat",
    // Strings
    "trim",
    "trim_start",
    "trim_end",
    "lower",
    "upper",
    "replace",
    "split",
    "starts_with",
    "ends_with",
    "matches",
    "substring",
    "repeat",
    // Conversions & utilities
    "to_string",
    "to_int",
    "to_float",
    "type_of",
    "to_json",
    "from_json",
    "var",
    "env",
    "assert",
];

pub(crate) fn call_builtin(
    ev: &mut Evaluator,
    name: &str,
    args: Vec<RVal>,
    ctx: &EvalCtx,
    span: Span,
) -> Result<RVal, Diagnostic> {
    match name {
        "len" => {
            expect_argc(name, &args, 1, span)?;
            match &args[0] {
                RVal::String(s) => Ok(RVal::Int(s.chars().count() as i64)),
                RVal::Bytes(b) => Ok(RVal::Int(b.len() as i64)),
                RVal::List(xs) => Ok(RVal::Int(xs.len() as i64)),
                RVal::Object(obj) => Ok(RVal::Int(obj.fields.len() as i64)),
                other => Err(type_err(name, "text, bytes, list, or object", other, span)),
            }
        }
        "keys" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::Object(obj) = &args[0] else {
                return Err(type_err(name, "Object", &args[0], span));
            };
            Ok(RVal::List(
                obj.fields
                    .iter()
                    .map(|f| RVal::String(f.name.clone()))
                    .collect(),
            ))
        }
        "values" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::Object(obj) = &args[0] else {
                return Err(type_err(name, "Object", &args[0], span));
            };
            let mut out = Vec::with_capacity(obj.fields.len());
            for f in &obj.fields {
                out.push(ev.force_field(obj, &f.name, ctx, span)?);
            }
            Ok(RVal::List(out))
        }
        "entries" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::Object(obj) = &args[0] else {
                return Err(type_err(name, "Object", &args[0], span));
            };
            let mut out = Vec::with_capacity(obj.fields.len());
            for f in &obj.fields {
                let v = ev.force_field(obj, &f.name, ctx, span)?;
                let pair = vec![
                    (
                        "key".to_owned(),
                        ev.manifest_value(&RVal::String(f.name.clone()), "")?,
                    ),
                    ("value".to_owned(), ev.manifest_value(&v, "")?),
                ];
                out.push(RVal::from_value(&Value::Object(pair)));
            }
            Ok(RVal::List(out))
        }
        "contains" => {
            expect_argc(name, &args, 2, span)?;
            match &args[0] {
                RVal::String(s) => {
                    let RVal::String(sub) = &args[1] else {
                        return Err(type_err(name, "String", &args[1], span));
                    };
                    Ok(RVal::Bool(s.contains(sub.as_str())))
                }
                RVal::List(xs) => {
                    for x in xs {
                        if ev.rval_equal(x, &args[1])? {
                            return Ok(RVal::Bool(true));
                        }
                    }
                    Ok(RVal::Bool(false))
                }
                RVal::Object(obj) => {
                    let RVal::String(k) = &args[1] else {
                        return Err(type_err(name, "String", &args[1], span));
                    };
                    Ok(RVal::Bool(obj.fields.iter().any(|f| &f.name == k)))
                }
                other => Err(type_err(name, "String, List, or Object", other, span)),
            }
        }
        "merge" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(objs) = &args[0] else {
                return Err(type_err(name, "List<Object>", &args[0], span));
            };
            let mut acc = Value::Object(Vec::new());
            for item in objs {
                let RVal::Object(_) = item else {
                    return Err(type_err(name, "Object", item, span));
                };
                let concrete = ev.manifest_value(item, "")?;
                acc = deep_merge_values(acc, concrete);
            }
            Ok(RVal::from_value(&acc))
        }
        "flatten" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let mut out = Vec::new();
            for item in xs {
                match item {
                    RVal::List(inner) => out.extend(inner.iter().cloned()),
                    other => out.push(other.clone()),
                }
            }
            Ok(RVal::List(out))
        }
        "unique" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let mut out = Vec::new();
            for item in xs {
                let mut dup = false;
                for existing in &out {
                    if ev.rval_equal(existing, item)? {
                        dup = true;
                        break;
                    }
                }
                if !dup {
                    out.push(item.clone());
                }
            }
            Ok(RVal::List(out))
        }
        "sort" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let mut out = xs.clone();
            let mut sort_err: Option<Diagnostic> = None;
            out.sort_by(|a, b| {
                if sort_err.is_some() {
                    return std::cmp::Ordering::Equal;
                }
                match (
                    ev.compare_rvals(a, b, crate::ast::CmpOp::Lt, span),
                    ev.compare_rvals(a, b, crate::ast::CmpOp::Gt, span),
                ) {
                    (Ok(true), _) => std::cmp::Ordering::Less,
                    (_, Ok(true)) => std::cmp::Ordering::Greater,
                    (Ok(false), Ok(false)) => std::cmp::Ordering::Equal,
                    (Err(e), _) | (_, Err(e)) => {
                        sort_err = Some(e);
                        std::cmp::Ordering::Equal
                    }
                }
            });
            if let Some(e) = sort_err {
                return Err(e);
            }
            Ok(RVal::List(out))
        }
        "reverse" => {
            expect_argc(name, &args, 1, span)?;
            match &args[0] {
                RVal::List(xs) => {
                    let mut out = xs.clone();
                    out.reverse();
                    Ok(RVal::List(out))
                }
                RVal::String(s) => Ok(RVal::String(s.chars().rev().collect())),
                other => Err(type_err(name, "List or String", other, span)),
            }
        }
        "take" => {
            expect_argc(name, &args, 2, span)?;
            let n = as_nonneg_usize(name, &args[1], span)?;
            match &args[0] {
                RVal::List(xs) => Ok(RVal::List(xs.iter().take(n).cloned().collect())),
                RVal::String(s) => Ok(RVal::String(s.chars().take(n).collect())),
                other => Err(type_err(name, "List or String", other, span)),
            }
        }
        "skip" => {
            expect_argc(name, &args, 2, span)?;
            let n = as_nonneg_usize(name, &args[1], span)?;
            match &args[0] {
                RVal::List(xs) => Ok(RVal::List(xs.iter().skip(n).cloned().collect())),
                RVal::String(s) => Ok(RVal::String(s.chars().skip(n).collect())),
                other => Err(type_err(name, "List or String", other, span)),
            }
        }
        "map" => {
            expect_argc(name, &args, 2, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let func = as_func(name, &args[1], span)?;
            let mut out = Vec::with_capacity(xs.len());
            for x in xs {
                out.push(ev.invoke_func(func, vec![x.clone()], ctx, span)?);
            }
            Ok(RVal::List(out))
        }
        "filter" => {
            expect_argc(name, &args, 2, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let func = as_func(name, &args[1], span)?;
            let mut out = Vec::new();
            for x in xs {
                let res = ev.invoke_func(func, vec![x.clone()], ctx, span)?;
                let RVal::Bool(keep) = res else {
                    return Err(type_err(name, "Bool predicate result", &res, span));
                };
                if keep {
                    out.push(x.clone());
                }
            }
            Ok(RVal::List(out))
        }
        "any" => {
            expect_argc(name, &args, 2, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let func = as_func(name, &args[1], span)?;
            for x in xs {
                let res = ev.invoke_func(func, vec![x.clone()], ctx, span)?;
                let RVal::Bool(hit) = res else {
                    return Err(type_err(name, "Bool predicate result", &res, span));
                };
                if hit {
                    return Ok(RVal::Bool(true));
                }
            }
            Ok(RVal::Bool(false))
        }
        "all" => {
            expect_argc(name, &args, 2, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let func = as_func(name, &args[1], span)?;
            for x in xs {
                let res = ev.invoke_func(func, vec![x.clone()], ctx, span)?;
                let RVal::Bool(hit) = res else {
                    return Err(type_err(name, "Bool predicate result", &res, span));
                };
                if !hit {
                    return Ok(RVal::Bool(false));
                }
            }
            Ok(RVal::Bool(true))
        }
        "fold" => {
            expect_argc(name, &args, 3, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let mut acc = args[1].clone();
            let func = as_func(name, &args[2], span)?;
            for x in xs {
                acc = ev.invoke_func(func, vec![acc, x.clone()], ctx, span)?;
            }
            Ok(acc)
        }
        "range" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(Diagnostic::error(
                    "type-error",
                    format!("`range` expects 2 or 3 arguments, got {}", args.len()),
                )
                .with_span(span));
            }
            let (RVal::Int(start), RVal::Int(end)) = (&args[0], &args[1]) else {
                return Err(
                    Diagnostic::error("type-error", "`range` bounds must be Int").with_span(span),
                );
            };
            let step = if let Some(s) = args.get(2) {
                let RVal::Int(sv) = s else {
                    return Err(type_err(name, "Int", s, span));
                };
                if *sv == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "`range` step cannot be 0")
                            .with_span(span),
                    );
                }
                *sv
            } else if start <= end {
                1
            } else {
                -1
            };
            let mut out = Vec::new();
            let mut cur = *start;
            while (step > 0 && cur < *end) || (step < 0 && cur > *end) {
                if out.len() >= 100_000 {
                    return Err(Diagnostic::error(
                        "budget-exceeded",
                        "`range` output exceeds 100,000 elements",
                    )
                    .with_span(span));
                }
                out.push(RVal::Int(cur));
                cur += step;
            }
            Ok(RVal::List(out))
        }
        "enumerate" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let mut out = Vec::with_capacity(xs.len());
            for (i, x) in xs.iter().enumerate() {
                let entry = Value::Object(vec![
                    ("index".to_owned(), Value::Int(i as i64)),
                    ("value".to_owned(), ev.manifest_value(x, "")?),
                ]);
                out.push(RVal::from_value(&entry));
            }
            Ok(RVal::List(out))
        }
        "zip" => {
            expect_argc(name, &args, 2, span)?;
            let (RVal::List(a), RVal::List(b)) = (&args[0], &args[1]) else {
                return Err(
                    Diagnostic::error("type-error", "`zip` expects two Lists").with_span(span)
                );
            };
            Ok(RVal::List(
                a.iter()
                    .zip(b.iter())
                    .map(|(x, y)| RVal::List(vec![x.clone(), y.clone()]))
                    .collect(),
            ))
        }
        "min" | "max" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            if xs.is_empty() {
                return Err(Diagnostic::error(
                    "runtime-error",
                    format!("`{name}` called on empty list"),
                )
                .with_span(span));
            }
            let cmp = if name == "min" {
                crate::ast::CmpOp::Lt
            } else {
                crate::ast::CmpOp::Gt
            };
            let mut best = xs[0].clone();
            for item in &xs[1..] {
                if ev.compare_rvals(item, &best, cmp, span)? {
                    best = item.clone();
                }
            }
            Ok(best)
        }
        "sum" => {
            expect_argc(name, &args, 1, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            if xs.is_empty() {
                return Ok(RVal::Int(0));
            }
            let mut int_acc: i64 = 0;
            let mut float_acc: Option<f64> = None;
            for item in xs {
                match (item, float_acc) {
                    (RVal::Int(n), None) => {
                        int_acc = int_acc.checked_add(*n).ok_or_else(|| {
                            Diagnostic::error("runtime-error", "integer overflow in `sum`")
                                .with_span(span)
                        })?;
                    }
                    (RVal::Int(n), Some(f)) => float_acc = Some(f + *n as f64),
                    (RVal::Float(f), None) => float_acc = Some(int_acc as f64 + *f),
                    (RVal::Float(f), Some(acc)) => float_acc = Some(acc + *f),
                    (other, _) => return Err(type_err(name, "Int or Float", other, span)),
                }
            }
            Ok(match float_acc {
                Some(f) => RVal::Float(f),
                None => RVal::Int(int_acc),
            })
        }
        "join" => {
            expect_argc(name, &args, 2, span)?;
            let RVal::List(xs) = &args[0] else {
                return Err(type_err(name, "List", &args[0], span));
            };
            let RVal::String(sep) = &args[1] else {
                return Err(type_err(name, "String", &args[1], span));
            };
            let mut parts = Vec::with_capacity(xs.len());
            for x in xs {
                let v = ev.manifest_value(x, "")?;
                parts.push(v.display_string());
            }
            Ok(RVal::String(parts.join(sep)))
        }
        "concat" => {
            expect_argc(name, &args, 2, span)?;
            match (&args[0], &args[1]) {
                (RVal::List(a), RVal::List(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(RVal::List(out))
                }
                (RVal::String(a), RVal::String(b)) => Ok(RVal::String(format!("{a}{b}"))),
                _ => Err(Diagnostic::error(
                    "type-error",
                    "`concat` requires two Lists or two Strings",
                )
                .with_span(span)),
            }
        }

        // ─── Strings ─────────────────────────────────────────────────────────
        "trim" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            Ok(RVal::String(s.trim().to_owned()))
        }
        "trim_start" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            Ok(RVal::String(s.trim_start().to_owned()))
        }
        "trim_end" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            Ok(RVal::String(s.trim_end().to_owned()))
        }
        "lower" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            Ok(RVal::String(s.to_lowercase()))
        }
        "upper" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            Ok(RVal::String(s.to_uppercase()))
        }
        "replace" => {
            expect_argc(name, &args, 3, span)?;
            let s = as_str(name, &args[0], span)?;
            let from = as_str(name, &args[1], span)?;
            let to = as_str(name, &args[2], span)?;
            Ok(RVal::String(s.replace(from, to)))
        }
        "split" => {
            expect_argc(name, &args, 2, span)?;
            let s = as_str(name, &args[0], span)?;
            let sep = as_str(name, &args[1], span)?;
            Ok(RVal::List(
                s.split(sep).map(|p| RVal::String(p.to_owned())).collect(),
            ))
        }
        "starts_with" => {
            expect_argc(name, &args, 2, span)?;
            let s = as_str(name, &args[0], span)?;
            let pat = as_str(name, &args[1], span)?;
            Ok(RVal::Bool(s.starts_with(pat)))
        }
        "ends_with" => {
            expect_argc(name, &args, 2, span)?;
            let s = as_str(name, &args[0], span)?;
            let pat = as_str(name, &args[1], span)?;
            Ok(RVal::Bool(s.ends_with(pat)))
        }
        "matches" => {
            expect_argc(name, &args, 2, span)?;
            let s = as_str(name, &args[0], span)?;
            let pat = as_str(name, &args[1], span)?;
            let re = Regex::compile(pat).map_err(|e| {
                Diagnostic::error("runtime-error", format!("invalid regex `{pat}`: {e}"))
                    .with_span(span)
            })?;
            Ok(RVal::Bool(re.is_match(s)))
        }
        "substring" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(Diagnostic::error(
                    "type-error",
                    "`substring` expects 2 or 3 arguments",
                )
                .with_span(span));
            }
            let s = as_str(name, &args[0], span)?;
            let start = as_nonneg_usize(name, &args[1], span)?;
            let chars: Vec<char> = s.chars().collect();
            let end = if let Some(e) = args.get(2) {
                as_nonneg_usize(name, e, span)?.min(chars.len())
            } else {
                chars.len()
            };
            let start_clamped = start.min(end);
            Ok(RVal::String(chars[start_clamped..end].iter().collect()))
        }
        "repeat" => {
            expect_argc(name, &args, 2, span)?;
            let s = as_str(name, &args[0], span)?;
            let count = as_nonneg_usize(name, &args[1], span)?;
            if count > 10_000 {
                return Err(
                    Diagnostic::error("budget-exceeded", "`repeat` count exceeds 10,000")
                        .with_span(span),
                );
            }
            Ok(RVal::String(s.repeat(count)))
        }

        // ─── Conversions & Utilities ─────────────────────────────────────────
        "to_string" => {
            expect_argc(name, &args, 1, span)?;
            let v = ev.manifest_value(&args[0], "")?;
            Ok(RVal::String(v.display_string()))
        }
        "to_int" => {
            expect_argc(name, &args, 1, span)?;
            match &args[0] {
                RVal::Int(n) => Ok(RVal::Int(*n)),
                RVal::Float(f) => Ok(RVal::Int(*f as i64)),
                RVal::Bool(b) => Ok(RVal::Int(i64::from(*b))),
                RVal::String(s) => s.trim().parse::<i64>().map(RVal::Int).map_err(|_| {
                    Diagnostic::error("runtime-error", format!("cannot parse {s:?} as Int"))
                        .with_span(span)
                }),
                other => Err(type_err(name, "Int, Float, Bool, or String", other, span)),
            }
        }
        "to_float" => {
            expect_argc(name, &args, 1, span)?;
            match &args[0] {
                RVal::Int(n) => Ok(RVal::Float(*n as f64)),
                RVal::Float(f) => Ok(RVal::Float(*f)),
                RVal::String(s) => s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map(RVal::Float)
                    .ok_or_else(|| {
                        Diagnostic::error("runtime-error", format!("cannot parse {s:?} as Float"))
                            .with_span(span)
                    }),
                other => Err(type_err(name, "Int, Float, or String", other, span)),
            }
        }
        "type_of" => {
            expect_argc(name, &args, 1, span)?;
            Ok(RVal::String(args[0].type_name().to_owned()))
        }
        "to_json" => {
            expect_argc(name, &args, 1, span)?;
            let v = ev.manifest_value(&args[0], "")?;
            Ok(RVal::String(to_json_compact(&v)))
        }
        "from_json" => {
            expect_argc(name, &args, 1, span)?;
            let s = as_str(name, &args[0], span)?;
            let val = parse_strict_json(s, span)?;
            Ok(RVal::from_value(&val))
        }
        "var" => {
            if args.len() != 1 && args.len() != 2 {
                return Err(Diagnostic::error(
                    "type-error",
                    "`var` expects 1 or 2 arguments (name, optional default)",
                )
                .with_span(span));
            }
            let key = as_str(name, &args[0], span)?;
            if let Some(v) = ev.options.vars.get(key) {
                Ok(RVal::from_value(v))
            } else if let Some(def) = args.get(1) {
                Ok(def.clone())
            } else {
                Err(Diagnostic::error(
                    "undefined-variable",
                    format!("external variable `{key}` is not provided"),
                )
                .with_span(span))
            }
        }
        "env" => {
            if args.len() != 1 && args.len() != 2 {
                return Err(Diagnostic::error(
                    "type-error",
                    "`env` expects 1 or 2 arguments (name, optional default)",
                )
                .with_span(span));
            }
            if !ev.options.allow_env {
                return Err(Diagnostic::error(
                    "runtime-error",
                    "`env()` is disabled in hermetic mode (pass --allow-env or set allow_env = true)",
                )
                .with_span(span));
            }
            let key = as_str(name, &args[0], span)?;
            if let Ok(val) = std::env::var(key) {
                Ok(RVal::String(val))
            } else if let Some(def) = args.get(1) {
                Ok(def.clone())
            } else {
                Err(Diagnostic::error(
                    "undefined-variable",
                    format!("environment variable `{key}` is not set"),
                )
                .with_span(span))
            }
        }
        "assert" => {
            if args.len() != 1 && args.len() != 2 {
                return Err(
                    Diagnostic::error("type-error", "`assert` expects 1 or 2 arguments")
                        .with_span(span),
                );
            }
            let RVal::Bool(ok) = args[0] else {
                return Err(type_err(name, "Bool", &args[0], span));
            };
            if !ok {
                let msg = if let Some(m) = args.get(1) {
                    ev.manifest_value(m, "")?.display_string()
                } else {
                    "assertion failed".to_owned()
                };
                return Err(Diagnostic::error("check-failed", msg).with_span(span));
            }
            Ok(RVal::Bool(true))
        }
        _ => Err(
            Diagnostic::error("undefined-variable", format!("unknown builtin `{name}`"))
                .with_span(span),
        ),
    }
}

fn expect_argc(name: &str, args: &[RVal], expected: usize, span: Span) -> Result<(), Diagnostic> {
    if args.len() == expected {
        Ok(())
    } else {
        Err(Diagnostic::error(
            "type-error",
            format!(
                "`{name}` expects {expected} argument(s), got {}",
                args.len()
            ),
        )
        .with_span(span))
    }
}

fn type_err(fn_name: &str, expected: &str, actual: &RVal, span: Span) -> Diagnostic {
    Diagnostic::error(
        "type-error",
        format!(
            "`{fn_name}` expected {expected}, got {}",
            actual.type_name()
        ),
    )
    .with_span(span)
}

fn as_str<'a>(fn_name: &str, val: &'a RVal, span: Span) -> Result<&'a str, Diagnostic> {
    match val {
        RVal::String(s) => Ok(s.as_str()),
        other => Err(type_err(fn_name, "String", other, span)),
    }
}

fn as_nonneg_usize(fn_name: &str, val: &RVal, span: Span) -> Result<usize, Diagnostic> {
    match val {
        RVal::Int(n) if *n >= 0 => Ok(*n as usize),
        RVal::Int(n) => Err(Diagnostic::error(
            "runtime-error",
            format!("`{fn_name}` expected non-negative integer, got {n}"),
        )
        .with_span(span)),
        other => Err(type_err(fn_name, "Int", other, span)),
    }
}

fn as_func<'a>(fn_name: &str, val: &'a RVal, span: Span) -> Result<&'a FuncVal, Diagnostic> {
    match val {
        RVal::Func(f) => Ok(f),
        other => Err(type_err(fn_name, "Function", other, span)),
    }
}

fn deep_merge_values(base: Value, overlay: Value) -> Value {
    match (base, overlay) {
        (Value::Object(mut b), Value::Object(o)) => {
            for (k, v) in o {
                if let Some(idx) = b.iter().position(|(bk, _)| bk == &k) {
                    let prev = std::mem::replace(&mut b[idx].1, Value::Null);
                    b[idx].1 = deep_merge_values(prev, v);
                } else {
                    b.push((k, v));
                }
            }
            Value::Object(b)
        }
        (_, over) => over,
    }
}

fn parse_strict_json(src: &str, span: Span) -> Result<Value, Diagnostic> {
    let parsed = parse(src);
    if !parsed.diagnostics.is_empty() {
        return Err(
            Diagnostic::error("runtime-error", "invalid JSON input to `from_json`").with_span(span),
        );
    }
    let Some(doc) = parsed.document else {
        return Err(Diagnostic::error("runtime-error", "empty JSON input").with_span(span));
    };
    if doc.amends.is_some() || !doc.imports.is_empty() {
        return Err(Diagnostic::error("runtime-error", "invalid JSON input").with_span(span));
    }
    match doc.body {
        DocBody::Expr { decls, expr } if decls.is_empty() => json_expr_to_value(&expr, span),
        _ => Err(Diagnostic::error("runtime-error", "invalid JSON root value").with_span(span)),
    }
}

fn json_expr_to_value(expr: &Expr, span: Span) -> Result<Value, Diagnostic> {
    match &expr.kind {
        ExprKind::Null => Ok(Value::Null),
        ExprKind::Bool(b) => Ok(Value::Bool(*b)),
        ExprKind::Int(n) => Ok(Value::Int(*n)),
        ExprKind::Float(f) => Ok(Value::Float(*f)),
        ExprKind::String(s) => Ok(Value::String(s.clone())),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => match json_expr_to_value(inner, span)? {
            Value::Int(n) => n.checked_neg().map(Value::Int).ok_or_else(|| {
                Diagnostic::error("runtime-error", "JSON integer overflow").with_span(span)
            }),
            Value::Float(f) => Ok(Value::Float(-f)),
            _ => Err(
                Diagnostic::error("runtime-error", "invalid JSON negated value").with_span(span),
            ),
        },
        ExprKind::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    ListItem::Expr(e) => out.push(json_expr_to_value(e, span)?),
                    _ => {
                        return Err(Diagnostic::error(
                            "runtime-error",
                            "invalid JSON array element",
                        )
                        .with_span(span));
                    }
                }
            }
            Ok(Value::List(out))
        }
        ExprKind::Object(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            let mut seen = BTreeSet::new();
            for entry in entries {
                let ObjEntry::Field {
                    path,
                    optional: false,
                    constraint: None,
                    value: Some(v_expr),
                    mode: crate::ast::FieldMode::Data | crate::ast::FieldMode::Expr,
                    ..
                } = entry
                else {
                    return Err(
                        Diagnostic::error("runtime-error", "invalid JSON object entry")
                            .with_span(span),
                    );
                };
                if path.len() != 1 {
                    return Err(
                        Diagnostic::error("runtime-error", "invalid JSON key").with_span(span)
                    );
                }
                let FieldKey::Str(key, _) = &path[0] else {
                    return Err(
                        Diagnostic::error("runtime-error", "JSON keys must be strings")
                            .with_span(span),
                    );
                };
                if !seen.insert(key.clone()) {
                    return Err(Diagnostic::error(
                        "duplicate-field",
                        format!("duplicate JSON key `{key}`"),
                    )
                    .with_span(span));
                }
                out.push((key.clone(), json_expr_to_value(v_expr, span)?));
            }
            Ok(Value::Object(out))
        }
        _ => Err(
            Diagnostic::error("runtime-error", "non-JSON expression in `from_json`")
                .with_span(span),
        ),
    }
}
