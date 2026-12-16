//! Output emitters for human-readable Mica, compact wire Mica (with tabular compression),
//! JSON, YAML, and TOML.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::diagnostic::Diagnostic;
use crate::value::{Value, encode_base64, format_duration, format_float, format_size};

/// Options controlling Mica wire/human encoding.
#[derive(Debug, Clone, Copy, Default)]
pub struct EncodeOptions {
    pub compact: bool,
    pub tabular: bool,
}

/// Formats a [`Value`] as clean, human-readable indented Mica.
#[must_use]
pub fn to_mica_pretty(value: &Value) -> String {
    encode_mica(
        value,
        EncodeOptions {
            compact: false,
            tabular: true,
        },
    )
}

/// Formats a [`Value`] as compact single-line wire Mica (optionally using `@T0[...]` tabular compression).
#[must_use]
pub fn to_mica_compact(value: &Value, tabular: bool) -> String {
    encode_mica(
        value,
        EncodeOptions {
            compact: true,
            tabular,
        },
    )
}

#[must_use]
pub fn encode_mica(value: &Value, opts: EncodeOptions) -> String {
    let mut table_defs: Vec<Vec<String>> = Vec::new();
    let mut table_map: BTreeMap<Vec<String>, usize> = BTreeMap::new();
    if opts.tabular {
        collect_tabular_schemas(value, &mut table_defs, &mut table_map);
    }

    let mut out = String::new();
    for (idx, cols) in table_defs.iter().enumerate() {
        out.push_str("@type T");
        let _ = write!(out, "{idx}(");
        for (c_idx, col) in cols.iter().enumerate() {
            if c_idx > 0 {
                out.push_str(if opts.compact { "," } else { ", " });
            }
            write_mica_key(col, &mut out);
            out.push_str(if opts.compact { ":any" } else { ": any" });
        }
        out.push(')');
        out.push('\n');
    }

    if opts.compact {
        match value {
            Value::Object(entries) => {
                if entries.is_empty() {
                    out.push_str("{}");
                } else {
                    out.push('{');
                    for (i, (k, v)) in entries.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_mica_key(k, &mut out);
                        out.push(':');
                        write_mica_compact_val(v, &table_map, &mut out);
                    }
                    out.push('}');
                }
            }
            other => write_mica_compact_val(other, &table_map, &mut out),
        }
    } else {
        if !table_defs.is_empty() {
            out.push('\n');
        }
        match value {
            Value::Object(entries) if entries.is_empty() => out.push_str("{}\n"),
            Value::Object(entries) => {
                write_mica_pretty_object(entries, 0, &table_map, &mut out);
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            other => {
                write_mica_pretty_val(other, 0, &table_map, &mut out);
                out.push('\n');
            }
        }
    }
    out
}

fn collect_tabular_schemas(
    val: &Value,
    defs: &mut Vec<Vec<String>>,
    map: &mut BTreeMap<Vec<String>, usize>,
) {
    match val {
        Value::List(items) => {
            if let Some(cols) = detect_tabular_columns(items) {
                if !map.contains_key(&cols) {
                    let id = defs.len();
                    map.insert(cols.clone(), id);
                    defs.push(cols);
                }
            } else {
                for item in items {
                    collect_tabular_schemas(item, defs, map);
                }
            }
        }
        Value::Object(entries) => {
            for (_, v) in entries {
                collect_tabular_schemas(v, defs, map);
            }
        }
        _ => {}
    }
}

fn detect_tabular_columns(items: &[Value]) -> Option<Vec<String>> {
    if items.len() < 2 {
        return None;
    }
    let Value::Object(first) = &items[0] else {
        return None;
    };
    if first.len() < 2 {
        return None;
    }
    let cols: Vec<String> = first.iter().map(|(k, _)| k.clone()).collect();
    for item in &items[1..] {
        let Value::Object(entries) = item else {
            return None;
        };
        if entries.len() != cols.len() {
            return None;
        }
        for (i, (k, _)) in entries.iter().enumerate() {
            if k != &cols[i] {
                return None;
            }
        }
    }
    Some(cols)
}

fn write_mica_pretty_object(
    entries: &[(String, Value)],
    indent: usize,
    table_map: &BTreeMap<Vec<String>, usize>,
    out: &mut String,
) {
    for (i, (k, v)) in entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        push_indent(out, indent);
        write_mica_key(k, out);
        match v {
            Value::Object(child) if !child.is_empty() => {
                out.push_str(":\n");
                write_mica_pretty_object(child, indent + 2, table_map, out);
            }
            Value::List(items) if !items.is_empty() && detect_tabular_columns(items).is_none() => {
                out.push_str(":\n");
                for (j, item) in items.iter().enumerate() {
                    if j > 0 {
                        out.push('\n');
                    }
                    push_indent(out, indent + 2);
                    out.push_str("- ");
                    match item {
                        Value::Object(child) if !child.is_empty() => {
                            for (cj, (ck, cv)) in child.iter().enumerate() {
                                if cj > 0 {
                                    out.push('\n');
                                    push_indent(out, indent + 4);
                                }
                                write_mica_key(ck, out);
                                match cv {
                                    Value::Object(grand) if !grand.is_empty() => {
                                        out.push_str(":\n");
                                        write_mica_pretty_object(grand, indent + 6, table_map, out);
                                    }
                                    _ => {
                                        out.push_str(": ");
                                        write_mica_pretty_val(cv, indent + 4, table_map, out);
                                    }
                                }
                            }
                        }
                        _ => write_mica_pretty_val(item, indent + 4, table_map, out),
                    }
                }
            }
            _ => {
                out.push_str(": ");
                write_mica_pretty_val(v, indent, table_map, out);
            }
        }
    }
}

fn write_mica_pretty_val(
    val: &Value,
    indent: usize,
    table_map: &BTreeMap<Vec<String>, usize>,
    out: &mut String,
) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(f) => out.push_str(&format_float(*f)),
        Value::Duration(ns) => out.push_str(&format_duration(*ns)),
        Value::Size(b) => out.push_str(&format_size(*b)),
        Value::Timestamp(ts) => out.push_str(ts),
        Value::Bytes(b) => {
            out.push_str("b64\"");
            out.push_str(&encode_base64(b));
            out.push('"');
        }
        Value::String(s) => write_mica_str(s, false, out),
        Value::List(items) => {
            if items.is_empty() {
                out.push_str("[]");
            } else if let Some(cols) = detect_tabular_columns(items)
                && let Some(&tid) = table_map.get(&cols)
            {
                let _ = writeln!(out, "@T{tid}[");
                for item in items {
                    let Value::Object(entries) = item else {
                        unreachable!()
                    };
                    push_indent(out, indent + 2);
                    for (ci, (_, cv)) in entries.iter().enumerate() {
                        if ci > 0 {
                            out.push_str(", ");
                        }
                        write_mica_compact_val(cv, table_map, out);
                    }
                    out.push('\n');
                }
                push_indent(out, indent);
                out.push(']');
            } else {
                out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_mica_compact_val(it, table_map, out);
                }
                out.push(']');
            }
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
            } else {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_mica_key(k, out);
                    out.push_str(": ");
                    write_mica_compact_val(v, table_map, out);
                }
                out.push('}');
            }
        }
    }
}

fn write_mica_compact_val(val: &Value, table_map: &BTreeMap<Vec<String>, usize>, out: &mut String) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(f) => out.push_str(&format_float(*f)),
        Value::Duration(ns) => out.push_str(&format_duration(*ns)),
        Value::Size(b) => out.push_str(&format_size(*b)),
        Value::Timestamp(ts) => out.push_str(ts),
        Value::Bytes(b) => {
            out.push_str("b64\"");
            out.push_str(&encode_base64(b));
            out.push('"');
        }
        Value::String(s) => write_mica_str(s, true, out),
        Value::List(items) => {
            if let Some(cols) = detect_tabular_columns(items)
                && let Some(&tid) = table_map.get(&cols)
            {
                let _ = write!(out, "@T{tid}[");
                for (ri, item) in items.iter().enumerate() {
                    if ri > 0 {
                        out.push(';');
                    }
                    let Value::Object(entries) = item else {
                        unreachable!()
                    };
                    for (ci, (_, cv)) in entries.iter().enumerate() {
                        if ci > 0 {
                            out.push(',');
                        }
                        write_mica_compact_val(cv, table_map, out);
                    }
                }
                out.push(']');
            } else {
                out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_mica_compact_val(it, table_map, out);
                }
                out.push(']');
            }
        }
        Value::Object(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_mica_key(k, out);
                out.push(':');
                write_mica_compact_val(v, table_map, out);
            }
            out.push('}');
        }
    }
}

fn write_mica_key(key: &str, out: &mut String) {
    if is_safe_mica_ident(key) {
        out.push_str(key);
    } else {
        write_json_str(key, out);
    }
}

fn write_mica_str(s: &str, inline_delim: bool, out: &mut String) {
    if is_safe_mica_bare(s, inline_delim) {
        out.push_str(s);
    } else {
        write_mica_quoted(s, out);
    }
}

fn write_mica_quoted(s: &str, out: &mut String) {
    out.push('"');
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = s[i..].chars().next().unwrap_or('\0');
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if bytes.get(i + 1) == Some(&b'{') => out.push_str("\\$"),
            '{' => out.push_str("\\{"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
        i += ch.len_utf8();
    }
    out.push('"');
}

fn is_safe_mica_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn is_safe_mica_bare(s: &str, inline_delim: bool) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) {
        return false;
    }
    if matches!(s, "true" | "false" | "null") {
        return false;
    }
    let first = s.as_bytes()[0];
    if first.is_ascii_digit()
        || matches!(
            first,
            b'-' | b'&' | b'*' | b'@' | b'[' | b']' | b'{' | b'}' | b'"' | b'(' | b'#'
        )
    {
        return false;
    }
    if s.starts_with("r\"") || s.starts_with("b64\"") || s.starts_with("hex\"") {
        return false;
    }
    let bytes = s.as_bytes();
    for (idx, ch) in s.char_indices() {
        if (ch as u32) < 0x20 {
            return false;
        }
        if matches!(ch, '\\' | '"' | '{' | '}' | '$' | '(' | ')' | '[' | ']') {
            return false;
        }
        if inline_delim && matches!(ch, ',' | ';') {
            return false;
        }
        if ch == '/' && bytes.get(idx + 1) == Some(&b'*') {
            return false;
        }
        if ch == '/' && bytes.get(idx + 1) == Some(&b'/') && (idx == 0 || bytes[idx - 1] != b':') {
            return false;
        }
        if ch == '#' && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) {
            return false;
        }
    }
    true
}

// ─── JSON Emitter ────────────────────────────────────────────────────────────

/// Formats a [`Value`] as pretty-printed JSON with 2-space indentation.
#[must_use]
pub fn to_json_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out, Some(0));
    out
}

/// Formats a [`Value`] as compact single-line JSON.
#[must_use]
pub fn to_json_compact(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out, None);
    out
}

fn write_json(value: &Value, out: &mut String, indent: Option<usize>) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(f) => {
            if f.is_finite() {
                let norm = if *f == 0.0 { 0.0 } else { *f };
                out.push_str(&format_float(norm));
            } else {
                out.push_str("null");
            }
        }
        Value::Duration(ns) => write_json_str(&format_duration(*ns), out),
        Value::Size(bytes) => write_json_str(&format_size(*bytes), out),
        Value::Timestamp(ts) => write_json_str(ts, out),
        Value::Bytes(b) => write_json_str(&encode_base64(b), out),
        Value::String(s) => write_json_str(s, out),
        Value::List(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(level) = indent {
                    out.push('\n');
                    push_indent(out, level + 2);
                    write_json(item, out, Some(level + 2));
                } else {
                    write_json(item, out, None);
                }
            }
            if let Some(level) = indent {
                out.push('\n');
                push_indent(out, level);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(level) = indent {
                    out.push('\n');
                    push_indent(out, level + 2);
                    write_json_str(k, out);
                    out.push_str(": ");
                    write_json(v, out, Some(level + 2));
                } else {
                    write_json_str(k, out);
                    out.push(':');
                    write_json(v, out, None);
                }
            }
            if let Some(level) = indent {
                out.push('\n');
                push_indent(out, level);
            }
            out.push('}');
        }
    }
}

pub(crate) fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_indent(out: &mut String, spaces: usize) {
    for _ in 0..spaces {
        out.push(' ');
    }
}

// ─── YAML Emitter ────────────────────────────────────────────────────────────

/// Formats a [`Value`] as clean, Norway-problem-safe YAML.
#[must_use]
pub fn to_yaml(value: &Value) -> String {
    let mut out = String::new();
    write_yaml_root(value, &mut out);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn write_yaml_root(value: &Value, out: &mut String) {
    match value {
        Value::Object(entries) if entries.is_empty() => out.push_str("{}"),
        Value::List(items) if items.is_empty() => out.push_str("[]"),
        Value::Object(_) | Value::List(_) => write_yaml_block(value, out, 0),
        scalar => write_yaml_scalar(scalar, out, 0),
    }
}

fn write_yaml_block(value: &Value, out: &mut String, indent: usize) {
    match value {
        Value::Object(entries) => {
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                push_indent(out, indent);
                write_yaml_key(k, out);
                match v {
                    Value::Object(child) if child.is_empty() => out.push_str(": {}"),
                    Value::List(child) if child.is_empty() => out.push_str(": []"),
                    Value::Object(_) | Value::List(_) => {
                        out.push_str(":\n");
                        write_yaml_block(v, out, indent + 2);
                    }
                    scalar => {
                        out.push_str(": ");
                        write_yaml_scalar(scalar, out, indent + 2);
                    }
                }
            }
        }
        Value::List(items) => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                push_indent(out, indent);
                match item {
                    Value::Object(child) if child.is_empty() => out.push_str("- {}"),
                    Value::List(child) if child.is_empty() => out.push_str("- []"),
                    Value::Object(child) => {
                        out.push_str("- ");
                        for (j, (k, v)) in child.iter().enumerate() {
                            if j > 0 {
                                out.push('\n');
                                push_indent(out, indent + 2);
                            }
                            write_yaml_key(k, out);
                            match v {
                                Value::Object(c) if c.is_empty() => out.push_str(": {}"),
                                Value::List(c) if c.is_empty() => out.push_str(": []"),
                                Value::Object(_) | Value::List(_) => {
                                    out.push_str(":\n");
                                    write_yaml_block(v, out, indent + 4);
                                }
                                scalar => {
                                    out.push_str(": ");
                                    write_yaml_scalar(scalar, out, indent + 4);
                                }
                            }
                        }
                    }
                    Value::List(_) => {
                        out.push_str("-\n");
                        write_yaml_block(item, out, indent + 2);
                    }
                    scalar => {
                        out.push_str("- ");
                        write_yaml_scalar(scalar, out, indent + 2);
                    }
                }
            }
        }
        scalar => write_yaml_scalar(scalar, out, indent),
    }
}

fn write_yaml_key(key: &str, out: &mut String) {
    if is_safe_yaml_plain(key) && !key.contains('\n') {
        out.push_str(key);
    } else {
        write_json_str(key, out);
    }
}

fn write_yaml_scalar(value: &Value, out: &mut String, indent: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(f) => out.push_str(&format_float(*f)),
        Value::Duration(ns) => write_yaml_str(&format_duration(*ns), out, indent),
        Value::Size(bytes) => write_yaml_str(&format_size(*bytes), out, indent),
        Value::Timestamp(ts) => out.push_str(ts),
        Value::Bytes(b) => write_json_str(&encode_base64(b), out),
        Value::String(s) => write_yaml_str(s, out, indent),
        Value::List(_) | Value::Object(_) => write_yaml_block(value, out, indent),
    }
}

fn write_yaml_str(s: &str, out: &mut String, indent: usize) {
    if s.contains('\n') && !s.chars().any(|c| (c as u32) < 0x20 && c != '\n') {
        if let Some(body) = s.strip_suffix('\n') {
            out.push_str("|\n");
            for line in body.split('\n') {
                if !line.is_empty() {
                    push_indent(out, indent);
                    out.push_str(line);
                }
                out.push('\n');
            }
            if out.ends_with('\n') {
                out.pop();
            }
        } else {
            out.push_str("|-\n");
            for (i, line) in s.split('\n').enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                if !line.is_empty() {
                    push_indent(out, indent);
                    out.push_str(line);
                }
            }
        }
        return;
    }

    if is_safe_yaml_plain(s) {
        out.push_str(s);
    } else {
        write_json_str(s, out);
    }
}

fn is_safe_yaml_plain(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "y"
            | "n"
            | "null"
            | "~"
            | ".inf"
            | "-.inf"
            | "+.inf"
            | ".nan"
    ) {
        return false;
    }
    if s.parse::<f64>().is_ok() || s.starts_with("0x") || s.starts_with("0o") || s.starts_with("0b")
    {
        return false;
    }
    if let Some(first) = s.chars().next()
        && matches!(
            first,
            '-' | '?'
                | ':'
                | ','
                | '['
                | ']'
                | '{'
                | '}'
                | '#'
                | '&'
                | '*'
                | '!'
                | '|'
                | '>'
                | '\''
                | '"'
                | '%'
                | '@'
                | '`'
        )
    {
        return false;
    }
    for ch in s.chars() {
        if (ch as u32) < 0x20 || ch == ':' || ch == '#' {
            return false;
        }
    }
    true
}

// ─── TOML Emitter ────────────────────────────────────────────────────────────

/// Formats an Object [`Value`] as TOML. Rejects non-object roots and `null` values.
pub fn to_toml(value: &Value) -> Result<String, Diagnostic> {
    let Value::Object(entries) = value else {
        return Err(Diagnostic::error(
            "emit-error",
            format!("TOML root must be an object, got {}", value.type_name()),
        ));
    };
    let mut out = String::new();
    write_toml_table(entries, &[], &mut out, false)?;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn write_toml_table(
    entries: &[(String, Value)],
    prefix: &[String],
    out: &mut String,
    emit_header: bool,
) -> Result<(), Diagnostic> {
    let mut scalar_or_inline = Vec::new();
    let mut subtables = Vec::new();
    let mut array_tables = Vec::new();

    for (k, v) in entries {
        match v {
            Value::Null => {
                let mut path = prefix.to_vec();
                path.push(k.clone());
                return Err(Diagnostic::error(
                    "emit-error",
                    format!("TOML does not support `null` (at `{}`)", path.join(".")),
                ));
            }
            Value::Object(child) => subtables.push((k, child.as_slice())),
            Value::List(items)
                if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) =>
            {
                array_tables.push((k, items.as_slice()));
            }
            _ => scalar_or_inline.push((k, v)),
        }
    }

    if emit_header
        && (!scalar_or_inline.is_empty() || (subtables.is_empty() && array_tables.is_empty()))
    {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push('[');
        write_toml_dotted_path(prefix, out);
        out.push_str("]\n");
    }

    for (k, v) in scalar_or_inline {
        write_toml_key(k, out);
        out.push_str(" = ");
        let mut path = prefix.to_vec();
        path.push(k.clone());
        write_toml_value(v, &path, out)?;
        out.push('\n');
    }

    for (k, child) in subtables {
        let mut path = prefix.to_vec();
        path.push(k.clone());
        write_toml_table(child, &path, out, true)?;
    }

    for (k, items) in array_tables {
        let mut path = prefix.to_vec();
        path.push(k.clone());
        for item in items {
            let Value::Object(child) = item else {
                unreachable!();
            };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("[[");
            write_toml_dotted_path(&path, out);
            out.push_str("]]\n");
            write_toml_table(child, &path, out, false)?;
        }
    }

    Ok(())
}

fn write_toml_dotted_path(path: &[String], out: &mut String) {
    for (i, seg) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        write_toml_key(seg, out);
    }
}

fn write_toml_key(key: &str, out: &mut String) {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        out.push_str(key);
    } else {
        write_json_str(key, out);
    }
}

fn write_toml_value(value: &Value, path: &[String], out: &mut String) -> Result<(), Diagnostic> {
    match value {
        Value::Null => Err(Diagnostic::error(
            "emit-error",
            format!("TOML does not support `null` (at `{}`)", path.join(".")),
        )),
        Value::Bool(b) => {
            out.push_str(if *b { "true" } else { "false" });
            Ok(())
        }
        Value::Int(n) => {
            let _ = write!(out, "{n}");
            Ok(())
        }
        Value::Float(f) => {
            out.push_str(&format_float(*f));
            Ok(())
        }
        Value::Duration(ns) => {
            write_json_str(&format_duration(*ns), out);
            Ok(())
        }
        Value::Size(bytes) => {
            write_json_str(&format_size(*bytes), out);
            Ok(())
        }
        Value::Timestamp(ts) => {
            out.push_str(ts);
            Ok(())
        }
        Value::Bytes(b) => {
            write_json_str(&encode_base64(b), out);
            Ok(())
        }
        Value::String(s) => {
            write_json_str(s, out);
            Ok(())
        }
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_toml_value(item, path, out)?;
            }
            out.push(']');
            Ok(())
        }
        Value::Object(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_toml_key(k, out);
                out.push_str(" = ");
                let mut child_path = path.to_vec();
                child_path.push(k.clone());
                write_toml_value(v, &child_path, out)?;
            }
            out.push('}');
            Ok(())
        }
    }
}
