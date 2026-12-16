//! Canonical human-readable source formatter for Mica.

use std::fmt::Write as _;

use crate::ast::{
    BinaryOp, CallArg, CmpOp, DocBody, Document, ElseEntries, Expr, ExprKind, FieldKey, FieldMode,
    ImportKind, ListItem, ObjEntry, Param, PredAst, SchemaEntry, StringSeg, UnaryOp,
};
use crate::diagnostic::Diagnostic;
use crate::emit::write_json_str;
use crate::parser::parse_stream;
use crate::value::{encode_base64, format_duration, format_float, format_size};

/// Formats a Mica source string (or `---` stream) with canonical 2-space indentation.
pub fn format_str(source: &str) -> Result<String, Vec<Diagnostic>> {
    let parsed = parse_stream(source);
    if !parsed.diagnostics.is_empty() {
        return Err(parsed.diagnostics);
    }
    let mut out = String::new();
    for (idx, doc) in parsed.stream.documents.iter().enumerate() {
        if idx > 0 {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("---\n");
        }
        fmt_document(doc, &mut out);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn fmt_document(doc: &Document, out: &mut String) {
    let mut wrote_header = false;
    if let Some(amends) = &doc.amends {
        out.push_str("extends ");
        write_json_str(&amends.path, out);
        out.push('\n');
        wrote_header = true;
    }
    if let Some(schema) = &doc.as_schema {
        out.push_str("as ");
        fmt_expr(schema, out, 0, false);
        out.push('\n');
        wrote_header = true;
    }
    for imp in &doc.imports {
        out.push_str("import ");
        match &imp.kind {
            ImportKind::Alias(alias) => {
                write_json_str(&imp.path, out);
                out.push_str(" as ");
                out.push_str(alias);
            }
            ImportKind::Named(items) => {
                out.push_str("{ ");
                for (i, (name, alias)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(name);
                    if let Some(a) = alias {
                        out.push_str(" as ");
                        out.push_str(a);
                    }
                }
                out.push_str(" } from ");
                write_json_str(&imp.path, out);
            }
        }
        out.push('\n');
        wrote_header = true;
    }

    match &doc.body {
        DocBody::Entries(entries) => {
            if wrote_header && !entries.is_empty() {
                out.push('\n');
            }
            fmt_entries(entries, out, 0);
        }
        DocBody::Expr { decls, expr } => {
            if wrote_header && (!decls.is_empty() || !matches!(expr.kind, ExprKind::Null)) {
                out.push('\n');
            }
            if !decls.is_empty() {
                fmt_entries(decls, out, 0);
                out.push('\n');
            }
            fmt_expr(expr, out, 0, false);
        }
    }
}

fn fmt_entries(entries: &[ObjEntry], out: &mut String, indent: usize) {
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        push_indent(out, indent);
        fmt_entry(entry, out, indent);
    }
}

fn fmt_entry(entry: &ObjEntry, out: &mut String, indent: usize) {
    match entry {
        ObjEntry::Anchor { name, value, .. } => {
            out.push('&');
            out.push_str(name);
            out.push_str(": ");
            fmt_expr(value, out, indent, false);
        }
        ObjEntry::AsSchema { schema, .. } => {
            out.push_str("as ");
            fmt_expr(schema, out, indent, false);
        }
        ObjEntry::TypeDecl { name, fields, .. } => {
            out.push_str("@type ");
            out.push_str(name);
            out.push('(');
            for (i, se) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_schema_member_inline(se, out);
            }
            out.push(')');
        }
        ObjEntry::Field {
            path,
            optional,
            mode,
            anchor,
            constraint,
            value,
            ..
        } => {
            for (i, seg) in path.iter().enumerate() {
                if i > 0 {
                    out.push('.');
                }
                fmt_field_key(seg, out);
            }
            if *mode == FieldMode::Block
                && let Some(val) = value
            {
                out.push(' ');
                fmt_expr(val, out, indent, false);
                return;
            }
            if *mode == FieldMode::Append {
                out.push_str(" += ");
                if let Some(v) = value {
                    fmt_expr(v, out, indent, false);
                }
                return;
            }
            if *mode == FieldMode::Expr && constraint.is_none() && !*optional {
                out.push_str(" = ");
                if let Some(v) = value {
                    fmt_expr(v, out, indent, false);
                }
                return;
            }
            if *optional {
                out.push('?');
            }
            out.push_str(": ");
            if let Some(anc) = anchor {
                out.push('&');
                out.push_str(anc);
                out.push(' ');
            }
            match (constraint, value) {
                (Some(c), Some(v)) => {
                    fmt_expr(c, out, indent, false);
                    out.push_str(" = ");
                    fmt_expr(v, out, indent, false);
                }
                (Some(c), None) => fmt_expr(c, out, indent, false),
                (None, Some(v)) => fmt_data_or_expr(v, out, indent),
                (None, None) => {}
            }
        }
        ObjEntry::Let {
            name,
            constraint,
            value,
            ..
        } => {
            out.push_str("let ");
            out.push_str(name);
            if let Some(c) = constraint {
                out.push_str(": ");
                fmt_expr(c, out, indent, false);
            }
            out.push_str(" = ");
            fmt_expr(value, out, indent, false);
        }
        ObjEntry::Fn {
            name,
            params,
            ret,
            body,
            ..
        } => {
            out.push_str("fn ");
            out.push_str(name);
            fmt_params(params, out, indent);
            if let Some(r) = ret {
                out.push_str(": ");
                fmt_expr(r, out, indent, false);
            }
            out.push_str(" => ");
            fmt_expr(body, out, indent, false);
        }
        ObjEntry::Schema {
            name,
            extends,
            entries,
            ..
        } => {
            out.push_str("schema ");
            out.push_str(name);
            if !extends.is_empty() {
                out.push_str(" extends ");
                for (i, e) in extends.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_expr(e, out, indent, false);
                }
            }
            out.push_str(":\n");
            for (idx, se) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                push_indent(out, indent + 2);
                fmt_schema_member_block(se, out, indent + 2);
            }
        }
        ObjEntry::Check { cond, message, .. } => {
            out.push_str("check ");
            fmt_expr(cond, out, indent, false);
            if let Some(m) = message {
                out.push_str(": ");
                fmt_expr(m, out, indent, false);
            }
        }
        ObjEntry::Spread { expr, .. } => {
            out.push_str("...");
            fmt_expr(expr, out, indent, false);
        }
        ObjEntry::If {
            cond,
            then_entries,
            else_branch,
            ..
        } => {
            out.push_str("when ");
            fmt_expr(cond, out, indent, false);
            out.push_str(":\n");
            if !then_entries.is_empty() {
                fmt_entries(then_entries, out, indent + 2);
            }
            if let Some(eb) = else_branch {
                out.push('\n');
                push_indent(out, indent);
                out.push_str("else:\n");
                match eb.as_ref() {
                    ElseEntries::Block(els) => {
                        if !els.is_empty() {
                            fmt_entries(els, out, indent + 2);
                        }
                    }
                    ElseEntries::If(nested) => {
                        push_indent(out, indent + 2);
                        fmt_entry(nested, out, indent + 2);
                    }
                }
            }
        }
        ObjEntry::For {
            key_var,
            val_var,
            iter,
            filter,
            key_expr,
            val_expr,
            block_entries,
            ..
        } => {
            out.push_str("for ");
            if let Some(k) = key_var {
                out.push_str(k);
                out.push_str(", ");
            }
            out.push_str(val_var);
            out.push_str(" in ");
            fmt_expr(iter, out, indent, false);
            if let Some(f) = filter {
                out.push_str(" if ");
                fmt_expr(f, out, indent, false);
            }
            if let (Some(ke), Some(ve)) = (key_expr, val_expr) {
                out.push_str(" => ");
                fmt_field_key(ke, out);
                out.push_str(": ");
                fmt_expr(ve, out, indent, false);
            } else {
                out.push_str(":\n");
                if !block_entries.is_empty() {
                    fmt_entries(block_entries, out, indent + 2);
                }
            }
        }
    }
}

fn fmt_data_or_expr(expr: &Expr, out: &mut String, indent: usize) {
    match &expr.kind {
        ExprKind::Object(entries) if !entries.is_empty() => {
            out.push('\n');
            fmt_entries(entries, out, indent + 2);
        }
        _ => fmt_expr(expr, out, indent, false),
    }
}

fn fmt_schema_member_inline(se: &SchemaEntry, out: &mut String) {
    match se {
        SchemaEntry::Open { .. } => out.push_str("..."),
        SchemaEntry::Check { cond, message, .. } => {
            out.push_str("check ");
            fmt_expr(cond, out, 0, false);
            if let Some(m) = message {
                out.push_str(": ");
                fmt_expr(m, out, 0, false);
            }
        }
        SchemaEntry::When { cond, checks, .. } => {
            out.push_str("when ");
            fmt_expr(cond, out, 0, false);
            out.push_str(": ");
            for (i, c) in checks.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                fmt_schema_member_inline(c, out);
            }
        }
        SchemaEntry::Field {
            name,
            optional,
            constraint,
            default,
            ..
        } => {
            if is_plain_ident(name) {
                out.push_str(name);
            } else {
                write_json_str(name, out);
            }
            if *optional {
                out.push('?');
            }
            out.push_str(": ");
            if let Some(c) = constraint {
                fmt_expr(c, out, 0, false);
            }
            if let Some(d) = default {
                out.push_str(" = ");
                fmt_expr(d, out, 0, false);
            }
        }
    }
}

fn fmt_schema_member_block(se: &SchemaEntry, out: &mut String, indent: usize) {
    match se {
        SchemaEntry::When { cond, checks, .. } => {
            out.push_str("when ");
            fmt_expr(cond, out, indent, false);
            out.push_str(":\n");
            for (i, c) in checks.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                push_indent(out, indent + 2);
                fmt_schema_member_block(c, out, indent + 2);
            }
        }
        _ => fmt_schema_member_inline(se, out),
    }
}

fn fmt_field_key(key: &FieldKey, out: &mut String) {
    match key {
        FieldKey::Ident(s, _) => out.push_str(s),
        FieldKey::Str(s, _) => {
            if is_plain_ident(s) {
                out.push_str(s);
            } else {
                write_json_str(s, out);
            }
        }
        FieldKey::Interp(segs, _) => fmt_interp_segs(segs, out),
        FieldKey::Computed(e, _) => {
            out.push('[');
            fmt_expr(e, out, 0, false);
            out.push(']');
        }
    }
}

fn fmt_params(params: &[Param], out: &mut String, indent: usize) {
    out.push('(');
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&p.name);
        if let Some(c) = &p.constraint {
            out.push_str(": ");
            fmt_expr(c, out, indent, false);
        }
        if let Some(d) = &p.default {
            out.push_str(" = ");
            fmt_expr(d, out, indent, false);
        }
    }
    out.push(')');
}

fn fmt_interp_segs(segs: &[StringSeg], out: &mut String) {
    out.push('"');
    for seg in segs {
        match seg {
            StringSeg::Literal(s) => {
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        '$' => out.push_str("\\$"),
                        '{' => out.push_str("\\{"),
                        c => out.push(c),
                    }
                }
            }
            StringSeg::Interp(e) => {
                out.push('{');
                fmt_expr(e, out, 0, false);
                out.push('}');
            }
        }
    }
    out.push('"');
}

fn fmt_expr(expr: &Expr, out: &mut String, indent: usize, _in_parens: bool) {
    match &expr.kind {
        ExprKind::Null => out.push_str("null"),
        ExprKind::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        ExprKind::Int(n) => {
            let _ = write!(out, "{n}");
        }
        ExprKind::Float(f) => out.push_str(&format_float(*f)),
        ExprKind::Duration(d) => out.push_str(&format_duration(*d)),
        ExprKind::Size(s) => out.push_str(&format_size(*s)),
        ExprKind::Timestamp(ts) => out.push_str(ts),
        ExprKind::Bytes(b) => {
            out.push_str("b64\"");
            out.push_str(&encode_base64(b));
            out.push('"');
        }
        ExprKind::String(s) => write_json_str(s, out),
        ExprKind::Interpolated(segs) => fmt_interp_segs(segs, out),
        ExprKind::Ident(name) => out.push_str(name),
        ExprKind::SelfRef => out.push_str("self"),
        ExprKind::SuperRef => out.push_str("super"),
        ExprKind::Placeholder => out.push('_'),
        ExprKind::AnchorRef(name) => {
            out.push('*');
            out.push_str(name);
        }
        ExprKind::Anchored { name, value } => {
            out.push('&');
            out.push_str(name);
            out.push(' ');
            fmt_expr(value, out, indent, false);
        }
        ExprKind::ListType { elem } => {
            out.push('[');
            fmt_expr(elem, out, indent, false);
            out.push(']');
        }
        ExprKind::MapType { key, val } => {
            out.push('{');
            fmt_expr(key, out, indent, false);
            out.push_str(": ");
            fmt_expr(val, out, indent, false);
            out.push('}');
        }
        ExprKind::Tabular { schema, rows } => {
            out.push('@');
            fmt_expr(schema, out, indent, false);
            out.push_str("[\n");
            for row in rows {
                push_indent(out, indent + 2);
                for (ci, cell) in row.iter().enumerate() {
                    if ci > 0 {
                        out.push_str(", ");
                    }
                    fmt_expr(cell, out, indent + 2, false);
                }
                out.push('\n');
            }
            push_indent(out, indent);
            out.push(']');
        }
        ExprKind::List(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            let multiline = items.len() > 3
                || items
                    .iter()
                    .any(|it| !matches!(it, ListItem::Expr(e) if is_simple_expr(e)));
            if !multiline {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_list_item(item, out, indent);
                }
                out.push(']');
            } else {
                out.push_str("[\n");
                for item in items {
                    push_indent(out, indent + 2);
                    fmt_list_item(item, out, indent + 2);
                    out.push_str(",\n");
                }
                push_indent(out, indent);
                out.push(']');
            }
        }
        ExprKind::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str("{\n");
                fmt_entries(entries, out, indent + 2);
                out.push('\n');
                push_indent(out, indent);
                out.push('}');
            }
        }
        ExprKind::FieldAccess {
            target,
            field,
            optional,
        } => {
            fmt_expr_child(target, out, indent, 100);
            out.push_str(if *optional { "?." } else { "." });
            out.push_str(field);
        }
        ExprKind::Index { target, index } => {
            fmt_expr_child(target, out, indent, 100);
            out.push('[');
            fmt_expr(index, out, indent, false);
            out.push(']');
        }
        ExprKind::Call { callee, args } => {
            fmt_expr_child(callee, out, indent, 100);
            out.push('(');
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match a {
                    CallArg::Expr(e) => fmt_expr(e, out, indent, false),
                    CallArg::Pred(p, _) => fmt_pred(p, out, indent),
                }
            }
            out.push(')');
        }
        ExprKind::GenericType { name, args } => {
            out.push_str(name);
            out.push('<');
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(a, out, indent, false);
            }
            out.push('>');
        }
        ExprKind::SchemaApply { schema, entries } => {
            fmt_expr_child(schema, out, indent, 100);
            out.push(' ');
            if entries.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str("{\n");
                fmt_entries(entries, out, indent + 2);
                out.push('\n');
                push_indent(out, indent);
                out.push('}');
            }
        }
        ExprKind::Unary { op, expr: inner } => match op {
            UnaryOp::Neg => {
                out.push('-');
                fmt_expr_child(inner, out, indent, 35);
            }
            UnaryOp::Not => {
                out.push_str("not ");
                fmt_expr_child(inner, out, indent, 35);
            }
            UnaryOp::Nullable => {
                fmt_expr_child(inner, out, indent, 100);
                out.push('?');
            }
        },
        ExprKind::Binary { op, lhs, rhs } => {
            let prec = binary_prec(*op);
            fmt_expr_child(lhs, out, indent, prec);
            if matches!(op, BinaryOp::RangeExcl | BinaryOp::RangeIncl) {
                out.push_str(binary_str(*op));
            } else {
                out.push(' ');
                out.push_str(binary_str(*op));
                out.push(' ');
            }
            fmt_expr_child(rhs, out, indent, prec + 1);
        }
        ExprKind::Where { base, pred } => {
            fmt_expr_child(base, out, indent, 13);
            out.push_str(" where ");
            fmt_expr_child(pred, out, indent, 14);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            out.push_str("if ");
            fmt_expr(cond, out, indent, false);
            out.push(' ');
            fmt_branch(then_branch, out, indent);
            out.push_str(" else ");
            if matches!(else_branch.kind, ExprKind::If { .. }) {
                fmt_expr(else_branch, out, indent, false);
            } else {
                fmt_branch(else_branch, out, indent);
            }
        }
        ExprKind::Lambda { params, body } => {
            fmt_params(params, out, indent);
            out.push_str(" => ");
            fmt_expr(body, out, indent, false);
        }
    }
}

fn fmt_branch(expr: &Expr, out: &mut String, indent: usize) {
    if matches!(expr.kind, ExprKind::Object(_)) {
        fmt_expr(expr, out, indent, false);
    } else {
        out.push_str("{ ");
        fmt_expr(expr, out, indent, false);
        out.push_str(" }");
    }
}

fn fmt_expr_child(expr: &Expr, out: &mut String, indent: usize, min_prec: u8) {
    let needs_parens = match &expr.kind {
        ExprKind::Binary { op, .. } => binary_prec(*op) < min_prec,
        ExprKind::Where { .. } => 13 < min_prec,
        ExprKind::Lambda { .. } | ExprKind::If { .. } => min_prec > 1,
        _ => false,
    };
    if needs_parens {
        out.push('(');
        fmt_expr(expr, out, indent, true);
        out.push(')');
    } else {
        fmt_expr(expr, out, indent, false);
    }
}

fn fmt_list_item(item: &ListItem, out: &mut String, indent: usize) {
    match item {
        ListItem::Expr(e) => fmt_expr(e, out, indent, false),
        ListItem::Spread(e, _) => {
            out.push_str("...");
            fmt_expr(e, out, indent, false);
        }
        ListItem::If {
            cond,
            then_items,
            else_items,
            ..
        } => {
            out.push_str("if ");
            fmt_expr(cond, out, indent, false);
            out.push_str(" {\n");
            for ti in then_items {
                push_indent(out, indent + 2);
                fmt_list_item(ti, out, indent + 2);
                out.push_str(",\n");
            }
            push_indent(out, indent);
            out.push('}');
            if let Some(els) = else_items {
                out.push_str(" else {\n");
                for ei in els {
                    push_indent(out, indent + 2);
                    fmt_list_item(ei, out, indent + 2);
                    out.push_str(",\n");
                }
                push_indent(out, indent);
                out.push('}');
            }
        }
        ListItem::For {
            key_var,
            val_var,
            iter,
            filter,
            body,
            ..
        } => {
            out.push_str("for ");
            if let Some(k) = key_var {
                out.push_str(k);
                out.push_str(", ");
            }
            out.push_str(val_var);
            out.push_str(" in ");
            fmt_expr(iter, out, indent, false);
            if let Some(f) = filter {
                out.push_str(" if ");
                fmt_expr(f, out, indent, false);
            }
            out.push_str(" => ");
            fmt_expr(body, out, indent, false);
        }
    }
}

fn fmt_pred(pred: &PredAst, out: &mut String, indent: usize) {
    match pred {
        PredAst::Compare(op, rhs) => {
            out.push_str(cmp_str(*op));
            out.push(' ');
            fmt_expr(rhs, out, indent, false);
        }
        PredAst::Len(op, rhs) => {
            out.push_str("len ");
            out.push_str(cmp_str(*op));
            out.push(' ');
            fmt_expr(rhs, out, indent, false);
        }
        PredAst::Matches(e) => {
            out.push_str("match ");
            fmt_expr(e, out, indent, false);
        }
        PredAst::StartsWith(e) => {
            out.push_str("starts_with ");
            fmt_expr(e, out, indent, false);
        }
        PredAst::EndsWith(e) => {
            out.push_str("ends_with ");
            fmt_expr(e, out, indent, false);
        }
        PredAst::Contains(e) => {
            out.push_str("contains ");
            fmt_expr(e, out, indent, false);
        }
        PredAst::Unique => out.push_str("unique"),
    }
}

fn cmp_str(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::Ne => "!=",
        CmpOp::Lt => "<",
        CmpOp::Le => "<=",
        CmpOp::Gt => ">",
        CmpOp::Ge => ">=",
    }
}

fn binary_prec(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::Pipe => 3,
        BinaryOp::Coalesce => 6,
        BinaryOp::Or => 7,
        BinaryOp::And => 9,
        BinaryOp::Union | BinaryOp::Unify => 11,
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            15
        }
        BinaryOp::RangeExcl | BinaryOp::RangeIncl => 17,
        BinaryOp::With => 19,
        BinaryOp::Add | BinaryOp::Sub => 21,
        BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => 23,
    }
}

fn binary_str(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Mod => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "and",
        BinaryOp::Or => "or",
        BinaryOp::Coalesce => "??",
        BinaryOp::Union => "|",
        BinaryOp::Unify => "&",
        BinaryOp::Pipe => "|>",
        BinaryOp::With => "with",
        BinaryOp::RangeExcl => "..<",
        BinaryOp::RangeIncl => "..",
    }
}

fn is_plain_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn is_simple_expr(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Null
            | ExprKind::Bool(_)
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Duration(_)
            | ExprKind::Size(_)
            | ExprKind::Timestamp(_)
            | ExprKind::Bytes(_)
            | ExprKind::String(_)
            | ExprKind::Ident(_)
    )
}
