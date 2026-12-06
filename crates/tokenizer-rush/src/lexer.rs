use themoretheless_tokenizer_core::{Diagnostic, InputLimits, LexToken, Lexed, Span, SyntaxKind};

pub(crate) fn run(source: &str, limits: InputLimits) -> (Lexed, bool) {
    let mut out = Lexed::default();
    if limits.exceeds_input_bytes(source.len()) {
        let span = Span::new(0, source.len());
        out.tokens.push(LexToken {
            kind: SyntaxKind::Error,
            span,
        });
        if limits.max_diagnostics > 0 {
            out.diagnostics.push(Diagnostic::new(
                span,
                "input-limit",
                "Input byte limit exceeded",
            ));
        }
        return (out, false);
    }

    let mut valid = true;
    let mut i = 0;
    while i < source.len() {
        let start = i;
        let rest = &source[i..];
        let c = rest.chars().next().unwrap();
        let mut error = None;
        let kind;
        if out.tokens.len() >= limits.max_tokens {
            error = Some(("token-limit", "Token limit exceeded"));
            i = source.len();
            kind = SyntaxKind::Error;
        } else if c.is_ascii_whitespace() {
            i += c.len_utf8();
            while i < source.len() && source.as_bytes()[i].is_ascii_whitespace() {
                i += 1;
            }
            kind = SyntaxKind::Whitespace;
        } else if rest.starts_with("//") || (i == 0 && rest.starts_with("#!")) {
            i += rest.find(['\r', '\n']).unwrap_or(rest.len());
            kind = SyntaxKind::LineComment;
        } else if let Some(comment) = rest.strip_prefix("/*") {
            if let Some(end) = comment.find("*/") {
                i += end + 4;
            } else {
                i = source.len();
                error = Some(("unclosed-comment", "Expected */ to close the comment"));
            }
            kind = SyntaxKind::BlockComment;
        } else if c == '"'
            || c == '\''
            || ((c == 'f' || c == 'F')
                && (rest[1..].starts_with('"') || rest[1..].starts_with('\'')))
        {
            let is_format = c == 'f' || c == 'F';
            let quote = if is_format {
                i += 1;
                source.as_bytes()[i] as char
            } else {
                c
            };
            i += 1;
            let mut closed = false;
            let mut brace_depth: usize = 0;
            while i < source.len() {
                let next = source[i..].chars().next().unwrap();
                if matches!(next, '\n' | '\r') {
                    break;
                }
                i += next.len_utf8();
                if is_format {
                    if brace_depth > 0 && (next == '"' || next == '\'') {
                        let inner_quote = next;
                        while i < source.len() {
                            let ch = source[i..].chars().next().unwrap();
                            if matches!(ch, '\n' | '\r') {
                                break;
                            }
                            i += ch.len_utf8();
                            if ch == inner_quote {
                                break;
                            }
                            if ch == '\\' && i < source.len() {
                                let esc = source[i..].chars().next().unwrap();
                                i += esc.len_utf8();
                            }
                        }
                        continue;
                    }
                    if next == '{' {
                        if source[i..].starts_with('{') {
                            i += 1; // skip escaped {{
                        } else {
                            brace_depth += 1;
                        }
                        continue;
                    } else if next == '}' {
                        if source[i..].starts_with('}') {
                            i += 1; // skip escaped }}
                        } else {
                            brace_depth = brace_depth.saturating_sub(1);
                        }
                        continue;
                    }
                }
                if next == quote && brace_depth == 0 {
                    closed = true;
                    break;
                }
                if next == '\\' && i < source.len() {
                    let escaped = source[i..].chars().next().unwrap();
                    if matches!(escaped, '\n' | '\r') {
                        break;
                    }
                    i += escaped.len_utf8();
                }
            }
            if !closed {
                error = Some((
                    "unclosed-string",
                    "Expected a closing quote before the end of the line",
                ));
            }
            kind = SyntaxKind::StringLit;
        } else if c.is_ascii_digit() {
            let bytes = source.as_bytes();
            let mut is_float = false;
            if c == '0'
                && matches!(
                    bytes.get(i + 1),
                    Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
                )
            {
                let radix_char = bytes[i + 1];
                i += 2;
                let digits_start = i;
                while i < bytes.len() {
                    let b = bytes[i];
                    let ok = match radix_char {
                        b'x' | b'X' => b.is_ascii_hexdigit() || b == b'_',
                        b'b' | b'B' => matches!(b, b'0' | b'1' | b'_'),
                        b'o' | b'O' => matches!(b, b'0'..=b'7' | b'_'),
                        _ => false,
                    };
                    if ok {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let has_digit = source[digits_start..i].bytes().any(|b| b != b'_');
                if !has_digit {
                    error = Some(("invalid-number", "Expected digits after radix prefix"));
                }
            } else {
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    is_float = true;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    is_float = true;
                    i += 1;
                    if matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    let digits = i;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if !source[digits..i].bytes().any(|b| b.is_ascii_digit()) {
                        error = Some(("invalid-number", "Expected exponent digits"));
                    }
                }
            }
            if source[i..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
            {
                let suffix_start = i;
                while i < source.len() {
                    let ch = source[i..].chars().next().unwrap();
                    if !ch.is_alphanumeric() && ch != '_' {
                        break;
                    }
                    i += ch.len_utf8();
                }
                let suffix = &source[suffix_start..i];
                let valid_int_suffix = !is_float && matches!(suffix, "i" | "i64");
                if !valid_int_suffix && error.is_none() {
                    error = Some((
                        "invalid-number",
                        "A number cannot contain an identifier suffix",
                    ));
                }
            }
            kind = SyntaxKind::NumberLit;
        } else if c.is_alphabetic() || c == '_' || c == '$' {
            i += c.len_utf8();
            let bytes = source.as_bytes();
            while i < bytes.len() {
                let b = bytes[i];
                if b.is_ascii_alphanumeric() || b == b'_' {
                    i += 1;
                } else if !b.is_ascii() {
                    let ch = source[i..].chars().next().unwrap();
                    if ch.is_alphanumeric() {
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            let text = &source[start..i];
            if text == "$" {
                error = Some(("invalid-name", "Expected a name after $"));
            }
            kind = if is_keyword(text) {
                SyntaxKind::Keyword
            } else if is_type_name(text) {
                SyntaxKind::TypeIdent
            } else {
                SyntaxKind::Identifier
            };
        } else {
            let operator = match rest.as_bytes() {
                [b'<', b'<', b'=', ..] | [b'>', b'>', b'=', ..] => Some(3usize),
                [b'-', b'>', ..]
                | [b'=', b'>', ..]
                | [b'=', b'=', ..]
                | [b'!', b'=', ..]
                | [b'<', b'=', ..]
                | [b'>', b'=', ..]
                | [b'<', b'<', ..]
                | [b'>', b'>', ..]
                | [b'+', b'=', ..]
                | [b'-', b'=', ..]
                | [b'*', b'=', ..]
                | [b'/', b'=', ..]
                | [b'%', b'=', ..]
                | [b'&', b'=', ..]
                | [b'^', b'=', ..]
                | [b'*', b'*', ..]
                | [b'.', b'.', ..]
                | [b'&', b'&', ..]
                | [b'?', b'?', ..]
                | [b'|', b'|', ..] => Some(2usize),
                _ => None,
            };
            if let Some(op_len) = operator {
                i += op_len;
                kind = SyntaxKind::Operator;
            } else {
                i += c.len_utf8();
                kind = if matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '.' | ',' | ':' | ';') {
                    SyntaxKind::Punctuation
                } else if matches!(
                    c,
                    '+' | '-'
                        | '*'
                        | '/'
                        | '%'
                        | '='
                        | '<'
                        | '>'
                        | '!'
                        | '|'
                        | '?'
                        | '&'
                        | '^'
                        | '~'
                ) {
                    SyntaxKind::Operator
                } else {
                    error = Some(("invalid-character", "Unexpected character in Rush source"));
                    SyntaxKind::Error
                };
            }
        }
        if let Some((code, message)) = error {
            valid = false;
            if out.diagnostics.len() < limits.max_diagnostics {
                out.diagnostics
                    .push(Diagnostic::new(Span::new(start, i), code, message));
            }
        }
        out.tokens.push(LexToken {
            kind,
            span: Span::new(start, i),
        });
    }
    (out, valid)
}

#[inline]
fn is_keyword(text: &str) -> bool {
    matches!(
        text,
        "param"
            | "node"
            | "show"
            | "struct"
            | "enum"
            | "fn"
            | "let"
            | "const"
            | "mut"
            | "return"
            | "yield"
            | "if"
            | "else"
            | "while"
            | "for"
            | "foreach"
            | "in"
            | "match"
            | "break"
            | "continue"
            | "and"
            | "or"
            | "not"
            | "true"
            | "false"
            | "null"
            | "region"
            | "try"
            | "async"
            | "await"
            | "import"
            | "export"
    )
}

#[inline]
fn is_type_name(text: &str) -> bool {
    matches!(
        text,
        "int" | "i64" | "f64" | "str" | "bool" | "list" | "map" | "float" | "string"
    )
}
