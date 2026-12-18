//! Lossless lexer for Mica with trivia preservation, URL-safe comments,
//! `{expr}` / `${expr}` interpolation, durations, sizes, timestamps, and bytes.

use crate::diagnostic::Diagnostic;
use crate::span::Span;
use crate::value::validate_timestamp;

/// Kind of a lossless lexical token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    // Trivia
    Whitespace,
    Newline,
    LineComment,
    BlockComment,

    // Identifiers & keywords
    Ident,
    KwAmends,
    KwImport,
    KwAs,
    KwFrom,
    KwLet,
    KwFn,
    KwSchema,
    KwExtends,
    KwCheck,
    KwWith,
    KwIf,
    KwThen,
    KwElse,
    KwFor,
    KwIn,
    KwWhere,
    KwWhen,
    KwType,
    KwAnd,
    KwOr,
    KwNot,
    KwSelf,
    KwSuper,
    KwTrue,
    KwFalse,
    KwNull,

    // Literals
    Int,
    Float,
    Duration,
    Size,
    Timestamp,
    Bytes,
    RegexLit,
    String,
    RawString,
    MultilineString,
    RawMultilineString,

    // Interpolated string pieces
    StringStart,
    StringPart,
    InterpStart,
    InterpEnd,
    StringEnd,

    // Punctuation & operators
    DocSep,
    At,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Semi,
    Comma,
    Dot,
    DotDot,
    DotDotEq,
    DotDotLt,
    Ellipsis,
    Eq,
    PlusEq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    AmpAmp,
    PipePipe,
    Amp,
    Pipe,
    PipeGt,
    Question,
    QuestionQuestion,
    QuestionDot,
    FatArrow,

    // Lexer recovery token
    Error,
}

impl TokenKind {
    #[must_use]
    pub const fn is_trivia(self) -> bool {
        matches!(
            self,
            Self::Whitespace | Self::Newline | Self::LineComment | Self::BlockComment
        )
    }

    #[must_use]
    pub const fn is_keyword(self) -> bool {
        matches!(
            self,
            Self::KwAmends
                | Self::KwImport
                | Self::KwAs
                | Self::KwFrom
                | Self::KwLet
                | Self::KwFn
                | Self::KwSchema
                | Self::KwExtends
                | Self::KwCheck
                | Self::KwWith
                | Self::KwIf
                | Self::KwThen
                | Self::KwElse
                | Self::KwFor
                | Self::KwIn
                | Self::KwWhere
                | Self::KwWhen
                | Self::KwType
                | Self::KwAnd
                | Self::KwOr
                | Self::KwNot
                | Self::KwSelf
                | Self::KwSuper
                | Self::KwTrue
                | Self::KwFalse
                | Self::KwNull
        )
    }
}

/// A single token backed by a byte `Span` into the source string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    #[must_use]
    pub fn text(self, source: &str) -> &str {
        self.span.slice(source).unwrap_or("")
    }
}

/// Complete output of lexing: lossless token stream + diagnostics.
#[derive(Debug, Clone)]
pub struct LexResult {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexMode {
    Normal,
    InterpBrace { brace_depth: usize, multiline: bool },
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    modes: Vec<LexMode>,
    last_sig_was_match: bool,
}

/// Lexes `source` losslessly. Every byte of `source` is covered contiguously by `tokens`.
#[must_use]
pub fn lex(source: &str) -> LexResult {
    let mut lexer = Lexer {
        src: source,
        bytes: source.as_bytes(),
        pos: 0,
        tokens: if source.is_empty() {
            Vec::new()
        } else {
            Vec::with_capacity(source.len() / 4 + 1)
        },
        diagnostics: Vec::new(),
        modes: vec![LexMode::Normal],
        last_sig_was_match: false,
    };
    lexer.run();
    LexResult {
        tokens: lexer.tokens,
        diagnostics: lexer.diagnostics,
    }
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn starts_with(&self, pat: &[u8]) -> bool {
        self.bytes[self.pos..].starts_with(pat)
    }

    fn at_line_start_indent(&self) -> bool {
        let mut p = self.pos;
        while p > 0 {
            let prev = self.bytes[p - 1];
            if prev == b'\n' {
                return true;
            }
            if prev == b' ' || prev == b'\t' || prev == b'\r' {
                p -= 1;
            } else {
                return false;
            }
        }
        true
    }

    #[inline(always)]
    fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        if end > start {
            if !kind.is_trivia() {
                self.last_sig_was_match = kind == TokenKind::Ident
                    && matches!(end - start, 5 | 7)
                    && self.bytes[start] == b'm'
                    && matches!(&self.src[start..end], "match" | "matches");
            }
            self.tokens.push(Token {
                kind,
                span: Span::new(start, end),
            });
        }
    }

    fn run(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b' ' | b'\t' | b'\r' => {
                    if b == b'\r' && self.peek_at(1) == Some(b'\n') {
                        let start = self.pos;
                        self.pos += 2;
                        self.push(TokenKind::Newline, start, self.pos);
                    } else {
                        let start = self.pos;
                        while let Some(c) = self.peek() {
                            if c == b' '
                                || c == b'\t'
                                || (c == b'\r' && self.peek_at(1) != Some(b'\n'))
                            {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                        self.push(TokenKind::Whitespace, start, self.pos);
                    }
                }
                b'\n' => {
                    let start = self.pos;
                    self.pos += 1;
                    self.push(TokenKind::Newline, start, self.pos);
                }
                b'#' if self.is_hash_comment_start() => {
                    let start = self.pos;
                    self.pos = find_line_break(self.bytes, self.pos + 1);
                    self.push(TokenKind::LineComment, start, self.pos);
                }
                b'#' => {
                    // Bare `#` inside data (e.g., `#ff00aa` or `docs#section`)
                    let start = self.pos;
                    self.pos += 1;
                    self.push(TokenKind::Error, start, self.pos);
                }
                b'/' if self.peek_at(1) == Some(b'/')
                    && (self.pos == 0 || self.bytes[self.pos - 1] != b':') =>
                {
                    let start = self.pos;
                    self.pos = find_line_break(self.bytes, self.pos + 2);
                    self.push(TokenKind::LineComment, start, self.pos);
                }
                b'/' if self.peek_at(1) == Some(b'*') => {
                    self.lex_block_comment();
                }
                b'/' if self.last_sig_was_match => {
                    self.lex_regex_literal();
                }
                b'-' if self.starts_with(b"---")
                    && self.at_line_start_indent()
                    && matches!(self.peek_at(3), None | Some(b' ' | b'\t' | b'\r' | b'\n')) =>
                {
                    let start = self.pos;
                    self.pos += 3;
                    self.push(TokenKind::DocSep, start, self.pos);
                }
                b'r' if self.peek_at(1) == Some(b'"') => {
                    if self.starts_with(b"r\"\"\"") {
                        self.lex_raw_string(true);
                    } else {
                        self.lex_raw_string(false);
                    }
                }
                b'b' if self.starts_with(b"b64\"") => {
                    self.lex_bytes_literal(4);
                }
                b'h' if self.starts_with(b"hex\"") => {
                    self.lex_bytes_literal(4);
                }
                b'"' => {
                    if self.starts_with(b"\"\"\"") {
                        self.lex_string(true);
                    } else {
                        self.lex_string(false);
                    }
                }
                b'0'..=b'9' => {
                    if !self.try_lex_timestamp() {
                        self.lex_number();
                    }
                }
                b'{' => {
                    let start = self.pos;
                    self.pos += 1;
                    if let Some(LexMode::InterpBrace { brace_depth, .. }) = self.modes.last_mut() {
                        *brace_depth += 1;
                    }
                    self.push(TokenKind::LBrace, start, self.pos);
                }
                b'}' => {
                    let start = self.pos;
                    self.pos += 1;
                    match self.modes.last_mut() {
                        Some(LexMode::InterpBrace {
                            brace_depth: 0,
                            multiline,
                        }) => {
                            let ml = *multiline;
                            self.modes.pop();
                            self.push(TokenKind::InterpEnd, start, self.pos);
                            self.continue_interpolated_string(ml);
                        }
                        Some(LexMode::InterpBrace { brace_depth, .. }) => {
                            *brace_depth -= 1;
                            self.push(TokenKind::RBrace, start, self.pos);
                        }
                        _ => {
                            self.push(TokenKind::RBrace, start, self.pos);
                        }
                    }
                }
                b'@' => self.single(TokenKind::At),
                b'[' => self.single(TokenKind::LBracket),
                b']' => self.single(TokenKind::RBracket),
                b'(' => self.single(TokenKind::LParen),
                b')' => self.single(TokenKind::RParen),
                b':' => self.single(TokenKind::Colon),
                b';' => self.single(TokenKind::Semi),
                b',' => self.single(TokenKind::Comma),
                b'+' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'=') {
                        self.pos += 2;
                        self.push(TokenKind::PlusEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Plus, start, self.pos);
                    }
                }
                b'-' => self.single(TokenKind::Minus),
                b'*' => self.single(TokenKind::Star),
                b'/' => self.single(TokenKind::Slash),
                b'%' => self.single(TokenKind::Percent),
                b'.' => {
                    let start = self.pos;
                    if self.starts_with(b"...") {
                        self.pos += 3;
                        self.push(TokenKind::Ellipsis, start, self.pos);
                    } else if self.starts_with(b"..=") {
                        self.pos += 3;
                        self.push(TokenKind::DotDotEq, start, self.pos);
                    } else if self.starts_with(b"..<") {
                        self.pos += 3;
                        self.push(TokenKind::DotDotLt, start, self.pos);
                    } else if self.starts_with(b"..") {
                        self.pos += 2;
                        self.push(TokenKind::DotDot, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Dot, start, self.pos);
                    }
                }
                b'=' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'=') {
                        self.pos += 2;
                        self.push(TokenKind::EqEq, start, self.pos);
                    } else if self.peek_at(1) == Some(b'>') {
                        self.pos += 2;
                        self.push(TokenKind::FatArrow, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Eq, start, self.pos);
                    }
                }
                b'!' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'=') {
                        self.pos += 2;
                        self.push(TokenKind::BangEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Bang, start, self.pos);
                    }
                }
                b'<' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'=') {
                        self.pos += 2;
                        self.push(TokenKind::LtEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Lt, start, self.pos);
                    }
                }
                b'>' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'=') {
                        self.pos += 2;
                        self.push(TokenKind::GtEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Gt, start, self.pos);
                    }
                }
                b'&' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'&') {
                        self.pos += 2;
                        self.push(TokenKind::AmpAmp, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Amp, start, self.pos);
                    }
                }
                b'|' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'|') {
                        self.pos += 2;
                        self.push(TokenKind::PipePipe, start, self.pos);
                    } else if self.peek_at(1) == Some(b'>') {
                        self.pos += 2;
                        self.push(TokenKind::PipeGt, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Pipe, start, self.pos);
                    }
                }
                b'?' => {
                    let start = self.pos;
                    if self.peek_at(1) == Some(b'?') {
                        self.pos += 2;
                        self.push(TokenKind::QuestionQuestion, start, self.pos);
                    } else if self.peek_at(1) == Some(b'.') {
                        self.pos += 2;
                        self.push(TokenKind::QuestionDot, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Question, start, self.pos);
                    }
                }
                _ if is_ident_start_byte(self.src, self.pos) => self.lex_ident(),
                _ => {
                    let start = self.pos;
                    let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                    self.pos += ch.len_utf8();
                    self.push(TokenKind::Error, start, self.pos);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "unexpected-character",
                            format!("unexpected character `{ch}`"),
                        )
                        .with_span(Span::new(start, self.pos)),
                    );
                }
            }
        }
    }

    fn is_hash_comment_start(&self) -> bool {
        if self.at_line_start_indent() {
            return true;
        }
        let prev_ws =
            self.pos > 0 && matches!(self.bytes[self.pos - 1], b' ' | b'\t' | b'\n' | b'\r');
        if !prev_ws {
            return false;
        }
        matches!(
            self.peek_at(1),
            None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'#' | b'!')
        )
    }

    fn single(&mut self, kind: TokenKind) {
        let start = self.pos;
        self.pos += 1;
        self.push(kind, start, self.pos);
    }

    fn lex_block_comment(&mut self) {
        let start = self.pos;
        self.pos += 2; // /*
        let mut closed = false;
        while self.pos < self.bytes.len() {
            if self.starts_with(b"*/") {
                self.pos += 2;
                closed = true;
                break;
            }
            if self.bytes[self.pos] < 0x80 {
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                self.pos += ch.len_utf8();
            }
        }
        self.push(TokenKind::BlockComment, start, self.pos);
        if !closed {
            self.diagnostics.push(
                Diagnostic::error("unterminated-comment", "unterminated block comment")
                    .with_span(Span::new(start, self.pos)),
            );
        }
    }

    fn lex_regex_literal(&mut self) {
        let start = self.pos;
        self.pos += 1; // '/'
        let mut closed = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'\n' || b == b'\r' {
                break;
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos < self.bytes.len() {
                    if self.bytes[self.pos] < 0x80 {
                        self.pos += 1;
                    } else {
                        let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                        self.pos += ch.len_utf8();
                    }
                }
                continue;
            }
            if b == b'/' {
                self.pos += 1;
                closed = true;
                break;
            }
            if b < 0x80 {
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                self.pos += ch.len_utf8();
            }
        }
        self.push(TokenKind::RegexLit, start, self.pos);
        if !closed {
            self.diagnostics.push(
                Diagnostic::error("unterminated-regex", "unterminated regex literal")
                    .with_span(Span::new(start, self.pos)),
            );
        }
    }

    fn lex_bytes_literal(&mut self, prefix_len: usize) {
        let start = self.pos;
        self.pos += prefix_len; // b64" or hex"
        let mut closed = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                closed = true;
                break;
            }
            if b == b'\n' || b == b'\r' {
                break;
            }
            if b < 0x80 {
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                self.pos += ch.len_utf8();
            }
        }
        self.push(TokenKind::Bytes, start, self.pos);
        if !closed {
            self.diagnostics.push(
                Diagnostic::error("unterminated-string", "unterminated bytes literal")
                    .with_span(Span::new(start, self.pos)),
            );
        }
    }

    fn try_lex_timestamp(&mut self) -> bool {
        let rest = &self.bytes[self.pos..];
        if rest.len() < 10 {
            return false;
        }
        if !(rest[0..4].iter().all(u8::is_ascii_digit)
            && rest[4] == b'-'
            && rest[5..7].iter().all(u8::is_ascii_digit)
            && rest[7] == b'-'
            && rest[8..10].iter().all(u8::is_ascii_digit))
        {
            return false;
        }
        let mut end = self.pos + 10;
        if end < self.bytes.len()
            && matches!(self.bytes[end], b'T' | b't')
            && self.bytes.len() >= end + 9
            && self.bytes[end + 1..end + 3].iter().all(u8::is_ascii_digit)
            && self.bytes[end + 3] == b':'
            && self.bytes[end + 4..end + 6].iter().all(u8::is_ascii_digit)
            && self.bytes[end + 6] == b':'
            && self.bytes[end + 7..end + 9].iter().all(u8::is_ascii_digit)
        {
            end += 9;
            if end < self.bytes.len() && self.bytes[end] == b'.' {
                let mut fpos = end + 1;
                while fpos < self.bytes.len() && self.bytes[fpos].is_ascii_digit() {
                    fpos += 1;
                }
                if fpos > end + 1 {
                    end = fpos;
                }
            }
            if end < self.bytes.len() && matches!(self.bytes[end], b'Z' | b'z') {
                end += 1;
            } else if end + 6 <= self.bytes.len()
                && matches!(self.bytes[end], b'+' | b'-')
                && self.bytes[end + 1..end + 3].iter().all(u8::is_ascii_digit)
                && self.bytes[end + 3] == b':'
                && self.bytes[end + 4..end + 6].iter().all(u8::is_ascii_digit)
            {
                end += 6;
            }
        }
        if end < self.bytes.len()
            && self.src[end..]
                .chars()
                .next()
                .is_some_and(|c| is_ident_continue_char(c) || c == '-')
        {
            return false;
        }
        let slice = &self.src[self.pos..end];
        if !validate_timestamp(slice) {
            return false;
        }
        let start = self.pos;
        self.pos = end;
        self.push(TokenKind::Timestamp, start, end);
        true
    }

    fn lex_ident(&mut self) {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b < 0x80 {
                if b.is_ascii_alphanumeric() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                if is_ident_continue_char(ch) {
                    self.pos += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match text {
            "amends" => TokenKind::KwAmends,
            "import" => TokenKind::KwImport,
            "as" => TokenKind::KwAs,
            "from" => TokenKind::KwFrom,
            "let" => TokenKind::KwLet,
            "fn" => TokenKind::KwFn,
            "schema" => TokenKind::KwSchema,
            "extends" => TokenKind::KwExtends,
            "check" => TokenKind::KwCheck,
            "with" => TokenKind::KwWith,
            "if" => TokenKind::KwIf,
            "then" => TokenKind::KwThen,
            "else" => TokenKind::KwElse,
            "for" => TokenKind::KwFor,
            "in" => TokenKind::KwIn,
            "where" => TokenKind::KwWhere,
            "when" => TokenKind::KwWhen,
            "type" => TokenKind::KwType,
            "and" => TokenKind::KwAnd,
            "or" => TokenKind::KwOr,
            "not" => TokenKind::KwNot,
            "self" => TokenKind::KwSelf,
            "super" => TokenKind::KwSuper,
            "true" => TokenKind::KwTrue,
            "false" => TokenKind::KwFalse,
            "null" => TokenKind::KwNull,
            _ => TokenKind::Ident,
        };
        self.push(kind, start, self.pos);
    }

    fn lex_number(&mut self) {
        let start = self.pos;
        if self.bytes[self.pos] == b'0'
            && let Some(prefix @ (b'x' | b'X' | b'b' | b'B' | b'o' | b'O')) = self.peek_at(1)
        {
            self.pos += 2;
            let mut has_digits = false;
            while let Some(c) = self.peek() {
                let valid = match prefix {
                    b'x' | b'X' => c.is_ascii_hexdigit(),
                    b'b' | b'B' => matches!(c, b'0' | b'1'),
                    b'o' | b'O' => matches!(c, b'0'..=b'7'),
                    _ => false,
                };
                if valid {
                    has_digits = true;
                    self.pos += 1;
                } else if c == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if !has_digits {
                self.diagnostics.push(
                    Diagnostic::error("invalid-number", "prefixed integer literal has no digits")
                        .with_span(Span::new(start, self.pos)),
                );
            }
            self.push(TokenKind::Int, start, self.pos);
            return;
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let mut is_float = false;

        if self.peek() == Some(b'.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            is_float = true;
            self.pos += 1;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() || c == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        if let Some(b'e' | b'E') = self.peek() {
            let exp_pos = self.pos;
            is_float = true;
            self.pos += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            let digit_start = self.pos;
            let mut has_exp_digits = false;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() || c == b'_' {
                    if c.is_ascii_digit() {
                        has_exp_digits = true;
                    }
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if !has_exp_digits {
                self.pos = digit_start;
                self.diagnostics.push(
                    Diagnostic::error("invalid-number", "exponent in number literal has no digits")
                        .with_span(Span::new(exp_pos, self.pos)),
                );
            }
        }

        if let Some((unit_len, kind)) = self.match_unit_suffix() {
            self.pos += unit_len;
            self.push(kind, start, self.pos);
            return;
        }

        self.push(
            if is_float {
                TokenKind::Float
            } else {
                TokenKind::Int
            },
            start,
            self.pos,
        );
    }

    fn match_unit_suffix(&self) -> Option<(usize, TokenKind)> {
        const UNITS: &[(&[u8], TokenKind)] = &[
            (b"KiB", TokenKind::Size),
            (b"MiB", TokenKind::Size),
            (b"GiB", TokenKind::Size),
            (b"TiB", TokenKind::Size),
            (b"KB", TokenKind::Size),
            (b"MB", TokenKind::Size),
            (b"GB", TokenKind::Size),
            (b"TB", TokenKind::Size),
            (b"ns", TokenKind::Duration),
            (b"us", TokenKind::Duration),
            (b"ms", TokenKind::Duration),
            (b"B", TokenKind::Size),
            (b"s", TokenKind::Duration),
            (b"m", TokenKind::Duration),
            (b"h", TokenKind::Duration),
            (b"d", TokenKind::Duration),
        ];
        let rest = &self.bytes[self.pos..];
        for (unit, kind) in UNITS {
            if rest.starts_with(unit) {
                let after = self.pos + unit.len();
                let next_is_ident = after < self.bytes.len()
                    && self.src[after..]
                        .chars()
                        .next()
                        .is_some_and(is_ident_continue_char);
                if !next_is_ident {
                    return Some((unit.len(), *kind));
                }
            }
        }
        None
    }

    fn lex_raw_string(&mut self, multiline: bool) {
        let start = self.pos;
        let delim: &[u8] = if multiline { b"\"\"\"" } else { b"\"" };
        self.pos += 1 + delim.len();
        let mut closed = false;
        while self.pos < self.bytes.len() {
            self.pos += plain_raw_string_prefix(&self.bytes[self.pos..], multiline);
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.starts_with(delim) {
                self.pos += delim.len();
                closed = true;
                break;
            }
            let b = self.bytes[self.pos];
            if !multiline && (b == b'\n' || b == b'\r') {
                break;
            }
            if b < 0x80 {
                self.pos += 1;
            } else {
                self.pos = skip_utf8_char(self.bytes, self.pos);
            }
        }
        let kind = if multiline {
            TokenKind::RawMultilineString
        } else {
            TokenKind::RawString
        };
        self.push(kind, start, self.pos);
        if !closed {
            self.diagnostics.push(
                Diagnostic::error("unterminated-string", "unterminated raw string literal")
                    .with_span(Span::new(start, self.pos)),
            );
        }
    }

    /// Checks if `idx` starts `${` or `{<ident|(>` interpolation.
    fn interp_prefix_len_at(&self, idx: usize) -> Option<usize> {
        let rest = &self.bytes[idx..];
        if rest.starts_with(b"${") {
            return Some(2);
        }
        if rest.starts_with(b"{") {
            let after = idx + 1;
            if after < self.bytes.len()
                && (self.bytes[after] == b'(' || is_ident_start_byte(self.src, after))
            {
                return Some(1);
            }
        }
        None
    }

    fn lex_string(&mut self, multiline: bool) {
        let open_start = self.pos;
        let delim_len = if multiline { 3 } else { 1 };
        self.pos += delim_len;
        let content_start = self.pos;

        let mut scan = self.pos;
        let mut has_interp = false;
        let mut saw_escape = false;
        let mut closed = false;
        while scan < self.bytes.len() {
            scan += plain_string_prefix(&self.bytes[scan..], true);
            if scan >= self.bytes.len() {
                break;
            }
            if multiline && self.bytes[scan..].starts_with(b"\"\"\"") {
                closed = true;
                break;
            }
            if !multiline && self.bytes[scan] == b'"' {
                closed = true;
                break;
            }
            let b = self.bytes[scan];
            if !multiline && (b == b'\n' || b == b'\r') {
                break;
            }
            if b == b'\\' {
                saw_escape = true;
                scan += 1;
                if scan < self.bytes.len() {
                    if self.bytes[scan] < 0x80 {
                        scan += 1;
                    } else {
                        scan = skip_utf8_char(self.bytes, scan);
                    }
                }
                continue;
            }
            if self.interp_prefix_len_at(scan).is_some() {
                has_interp = true;
                break;
            }
            if b < 0x80 {
                scan += 1;
            } else {
                scan = skip_utf8_char(self.bytes, scan);
            }
        }

        if !has_interp {
            let closed = if saw_escape {
                self.scan_string_segment(multiline)
            } else {
                self.pos = scan;
                closed
            };
            if closed {
                self.pos += delim_len;
            } else {
                self.diagnostics.push(
                    Diagnostic::error("unterminated-string", "unterminated string literal")
                        .with_span(Span::new(open_start, self.pos)),
                );
            }
            let kind = if multiline {
                TokenKind::MultilineString
            } else {
                TokenKind::String
            };
            self.push(kind, open_start, self.pos);
            return;
        }

        self.push(TokenKind::StringStart, open_start, content_start);
        self.continue_interpolated_string(multiline);
    }

    fn continue_interpolated_string(&mut self, multiline: bool) {
        let delim: &[u8] = if multiline { b"\"\"\"" } else { b"\"" };
        let part_start = self.pos;
        while self.pos < self.bytes.len() {
            self.pos += plain_string_prefix(&self.bytes[self.pos..], true);
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.starts_with(delim) {
                self.push(TokenKind::StringPart, part_start, self.pos);
                let end_start = self.pos;
                self.pos += delim.len();
                self.push(TokenKind::StringEnd, end_start, self.pos);
                return;
            }
            let b = self.bytes[self.pos];
            if !multiline && (b == b'\n' || b == b'\r') {
                self.push(TokenKind::StringPart, part_start, self.pos);
                self.diagnostics.push(
                    Diagnostic::error(
                        "unterminated-string",
                        "unterminated interpolated string literal",
                    )
                    .with_span(Span::new(part_start, self.pos)),
                );
                return;
            }
            if let Some(plen) = self.interp_prefix_len_at(self.pos) {
                self.push(TokenKind::StringPart, part_start, self.pos);
                let interp_start = self.pos;
                self.pos += plen;
                self.push(TokenKind::InterpStart, interp_start, self.pos);
                self.modes.push(LexMode::InterpBrace {
                    brace_depth: 0,
                    multiline,
                });
                return;
            }
            if b == b'\\' {
                self.validate_escape(multiline);
                continue;
            }
            if b < 0x80 {
                self.pos += 1;
            } else {
                self.pos = skip_utf8_char(self.bytes, self.pos);
            }
        }

        self.push(TokenKind::StringPart, part_start, self.pos);
        self.diagnostics.push(
            Diagnostic::error(
                "unterminated-string",
                "unterminated interpolated string literal",
            )
            .with_span(Span::new(part_start, self.pos)),
        );
    }

    fn scan_string_segment(&mut self, multiline: bool) -> bool {
        let delim: &[u8] = if multiline { b"\"\"\"" } else { b"\"" };
        while self.pos < self.bytes.len() {
            self.pos += plain_string_prefix(&self.bytes[self.pos..], false);
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.starts_with(delim) {
                return true;
            }
            let b = self.bytes[self.pos];
            if !multiline && (b == b'\n' || b == b'\r') {
                return false;
            }
            if b == b'\\' {
                self.validate_escape(multiline);
                continue;
            }
            if b < 0x80 {
                self.pos += 1;
            } else {
                self.pos = skip_utf8_char(self.bytes, self.pos);
            }
        }
        false
    }

    fn validate_escape(&mut self, multiline: bool) {
        let esc_start = self.pos;
        self.pos += 1;
        let Some(next) = self.peek() else {
            self.diagnostics.push(
                Diagnostic::error("invalid-escape", "trailing `\\` in string literal")
                    .with_span(Span::new(esc_start, self.pos)),
            );
            return;
        };
        match next {
            b'"' | b'\\' | b'/' | b'n' | b'r' | b't' | b'b' | b'f' | b'$' | b'{' | b'}' => {
                self.pos += 1;
            }
            b'\n' if multiline => {
                self.pos += 1;
            }
            b'\r' if multiline && self.peek_at(1) == Some(b'\n') => {
                self.pos += 2;
            }
            b'u' => {
                self.pos += 1;
                if self.peek() == Some(b'{') {
                    self.pos += 1;
                    let hex_start = self.pos;
                    while let Some(c) = self.peek() {
                        if c.is_ascii_hexdigit() {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    let hex_len = self.pos - hex_start;
                    if self.peek() == Some(b'}') && (1..=6).contains(&hex_len) {
                        let code_str = &self.src[hex_start..self.pos];
                        self.pos += 1;
                        let valid = u32::from_str_radix(code_str, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .is_some();
                        if !valid {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "invalid-escape",
                                    "invalid Unicode scalar value in `\\u{...}`",
                                )
                                .with_span(Span::new(esc_start, self.pos)),
                            );
                        }
                    } else {
                        if self.peek() == Some(b'}') {
                            self.pos += 1;
                        }
                        self.diagnostics.push(
                            Diagnostic::error(
                                "invalid-escape",
                                "malformed `\\u{...}` escape sequence",
                            )
                            .with_span(Span::new(esc_start, self.pos)),
                        );
                    }
                } else {
                    let hex_start = self.pos;
                    let mut count = 0;
                    while count < 4 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                        self.pos += 1;
                        count += 1;
                    }
                    if count < 4 {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "invalid-escape",
                                "expected 4 hex digits after `\\u`",
                            )
                            .with_span(Span::new(esc_start, self.pos.max(hex_start))),
                        );
                    }
                }
            }
            _ => {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                self.pos += ch.len_utf8();
                self.diagnostics.push(
                    Diagnostic::error(
                        "invalid-escape",
                        format!("unknown escape sequence `\\{ch}`"),
                    )
                    .with_span(Span::new(esc_start, self.pos)),
                );
            }
        }
    }
}

const SWAR_ONES: u64 = 0x0101_0101_0101_0101;
const SWAR_HIGHS: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
const fn swar_byte_eq(word: u64, needle: u8) -> u64 {
    let zeroed = word ^ (SWAR_ONES * needle as u64);
    zeroed.wrapping_sub(SWAR_ONES) & !zeroed & SWAR_HIGHS
}

#[inline]
fn skip_utf8_char(bytes: &[u8], pos: usize) -> usize {
    let mut next = pos + 1;
    while next < bytes.len() && (bytes[next] & 0xC0) == 0x80 {
        next += 1;
    }
    next
}

#[inline]
fn find_line_break(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let stop = swar_byte_eq(word, b'\n') | swar_byte_eq(word, b'\r');
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    while cursor < bytes.len() && bytes[cursor] != b'\n' && bytes[cursor] != b'\r' {
        cursor += 1;
    }
    cursor
}

#[inline]
fn plain_string_prefix(bytes: &[u8], stop_interp: bool) -> usize {
    let mut cursor = 0;
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let mut stop = swar_byte_eq(word, b'"')
            | swar_byte_eq(word, b'\\')
            | swar_byte_eq(word, b'\n')
            | swar_byte_eq(word, b'\r');
        if stop_interp {
            stop |= swar_byte_eq(word, b'$') | swar_byte_eq(word, b'{');
        }
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    cursor
}

#[inline]
fn plain_raw_string_prefix(bytes: &[u8], multiline: bool) -> usize {
    let mut cursor = 0;
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let mut stop = swar_byte_eq(word, b'"');
        if !multiline {
            stop |= swar_byte_eq(word, b'\n') | swar_byte_eq(word, b'\r');
        }
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    cursor
}

pub(crate) fn is_ident_start_byte(src: &str, pos: usize) -> bool {
    let Some(&b) = src.as_bytes().get(pos) else {
        return false;
    };
    if b < 0x80 {
        b.is_ascii_alphabetic() || b == b'_'
    } else {
        src[pos..]
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_alphabetic())
    }
}

pub(crate) fn is_ident_continue_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}
