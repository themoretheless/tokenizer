//! A lossless, single-pass JSON and JSON-with-comments lexer.

use std::{error::Error, fmt};

use themoretheless_tokenizer_core::Span;

/// Exact lexical categories emitted by the JSON lexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SyntaxKind {
    Whitespace,
    Bom,
    LineComment,
    BlockComment,
    LeftBrace,
    RightBrace,
    LeftBracket,
    RightBracket,
    Comma,
    Colon,
    String,
    Identifier,
    Number,
    True,
    False,
    Null,
    Error,
}

impl SyntaxKind {
    #[must_use]
    pub const fn is_trivia(self) -> bool {
        matches!(
            self,
            Self::Whitespace | Self::Bom | Self::LineComment | Self::BlockComment
        )
    }

    #[must_use]
    pub const fn is_punctuation(self) -> bool {
        matches!(
            self,
            Self::LeftBrace
                | Self::RightBrace
                | Self::LeftBracket
                | Self::RightBracket
                | Self::Comma
                | Self::Colon
        )
    }

    #[must_use]
    pub const fn can_start_value(self) -> bool {
        matches!(
            self,
            Self::LeftBrace
                | Self::LeftBracket
                | Self::String
                | Self::Number
                | Self::True
                | Self::False
                | Self::Null
        )
    }
}

/// Compact per-token state that survives diagnostic truncation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TokenFlags(u8);

impl TokenFlags {
    pub const HAS_ERROR: Self = Self(1);
    /// JSON5 wrote this string with `'` rather than `"`.
    pub const SINGLE_QUOTED: Self = Self(2);
    /// JSON5 wrote this number in hexadecimal, with a leading/trailing point,
    /// or as `Infinity`/`NaN` rather than as a JSON number.
    pub const JSON5_NUMBER: Self = Self(4);
    /// This number was written as `0x…`.
    pub const HEX_NUMBER: Self = Self(8);
    /// The string token spells at least one `\` escape. A string without this
    /// flag and without [`Self::HAS_ERROR`] is terminated, unescaped, and free
    /// of control bytes, so its decoded value is its inner slice.
    pub const HAS_ESCAPE: Self = Self(16);

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// A lexical token. Spans are non-empty UTF-8 byte ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LexToken {
    pub kind: SyntaxKind,
    pub span: Span,
    pub flags: TokenFlags,
}

impl LexToken {
    #[must_use]
    pub fn text(self, source: &str) -> Option<&str> {
        source.get(self.span.start..self.span.end)
    }

    #[must_use]
    pub const fn has_error(self) -> bool {
        self.flags.contains(TokenFlags::HAS_ERROR)
    }
}

/// A specific JSON number grammar violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NumberIssue {
    MissingInteger,
    LeadingZero,
    MissingFractionDigits,
    MissingExponentDigits,
}

/// The category of a lexical diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LexDiagnosticKind {
    UnexpectedCharacter,
    UnexpectedToken,
    InvalidEscape,
    InvalidUnicodeEscape,
    UnescapedControlCharacter,
    UnterminatedString,
    UnterminatedBlockComment,
    InvalidNumber(NumberIssue),
    CommentsNotAllowed,
    BomNotAllowed,
    InputLimitExceeded,
    TokenLimitExceeded,
    TooManyDiagnostics,
}

impl LexDiagnosticKind {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnexpectedCharacter => "unexpected-character",
            Self::UnexpectedToken => "unexpected-token",
            Self::InvalidEscape => "invalid-escape",
            Self::InvalidUnicodeEscape => "invalid-unicode-escape",
            Self::UnescapedControlCharacter => "unescaped-control-character",
            Self::UnterminatedString => "unterminated-string",
            Self::UnterminatedBlockComment => "unterminated-block-comment",
            Self::InvalidNumber(NumberIssue::MissingInteger) => "number-missing-integer",
            Self::InvalidNumber(NumberIssue::LeadingZero) => "number-leading-zero",
            Self::InvalidNumber(NumberIssue::MissingFractionDigits) => {
                "number-missing-fraction-digits"
            }
            Self::InvalidNumber(NumberIssue::MissingExponentDigits) => {
                "number-missing-exponent-digits"
            }
            Self::CommentsNotAllowed => "comments-not-allowed",
            Self::BomNotAllowed => "bom-not-allowed",
            Self::InputLimitExceeded => "input-limit-exceeded",
            Self::TokenLimitExceeded => "token-limit-exceeded",
            Self::TooManyDiagnostics => "too-many-lex-diagnostics",
        }
    }
    #[must_use]
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::UnexpectedCharacter => "unexpected character in JSON",
            Self::UnexpectedToken => "unexpected token in JSON",
            Self::InvalidEscape => "invalid JSON string escape",
            Self::InvalidUnicodeEscape => "expected four hexadecimal digits after `\\u`",
            Self::UnescapedControlCharacter => {
                "JSON strings cannot contain unescaped control characters"
            }
            Self::UnterminatedString => "unterminated JSON string",
            Self::UnterminatedBlockComment => "unterminated block comment",
            Self::InvalidNumber(NumberIssue::MissingInteger) => {
                "expected an integer after the minus sign"
            }
            Self::InvalidNumber(NumberIssue::LeadingZero) => {
                "JSON numbers cannot contain a leading zero"
            }
            Self::InvalidNumber(NumberIssue::MissingFractionDigits) => {
                "expected at least one digit after the decimal point"
            }
            Self::InvalidNumber(NumberIssue::MissingExponentDigits) => {
                "expected at least one exponent digit"
            }
            Self::CommentsNotAllowed => "comments are not allowed in strict JSON",
            Self::BomNotAllowed => "a byte-order mark is not allowed in strict JSON",
            Self::InputLimitExceeded => "the configured JSON input byte limit was exceeded",
            Self::TokenLimitExceeded => "the configured JSON token limit was exceeded",
            Self::TooManyDiagnostics => "additional lexical diagnostics were omitted",
        }
    }
}

impl fmt::Display for LexDiagnosticKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

/// A lexical problem with an exact source range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LexDiagnostic {
    pub kind: LexDiagnosticKind,
    pub span: Span,
}

impl fmt::Display for LexDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} at {}..{}",
            self.kind, self.span.start, self.span.end
        )
    }
}

impl Error for LexDiagnostic {}

/// Lexer configuration. Constructors and builders keep future additions
/// backward-compatible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LexerOptions {
    allow_comments: bool,
    allow_bom: bool,
    json5: bool,
    max_input_bytes: usize,
    max_tokens: usize,
    max_diagnostics: usize,
}

impl LexerOptions {
    #[must_use]
    pub const fn strict() -> Self {
        Self {
            allow_comments: false,
            allow_bom: false,
            json5: false,
            max_input_bytes: 16 * 1024 * 1024,
            max_tokens: 1_000_000,
            max_diagnostics: 256,
        }
    }

    #[must_use]
    pub const fn jsonc() -> Self {
        Self {
            allow_comments: true,
            allow_bom: true,
            json5: false,
            max_input_bytes: 16 * 1024 * 1024,
            max_tokens: 1_000_000,
            max_diagnostics: 256,
        }
    }

    /// JSON5: comments, byte-order marks, single-quoted and unquoted keys,
    /// trailing commas, hexadecimal and point-padded numbers, `Infinity`/`NaN`,
    /// and string line continuations.
    #[must_use]
    pub const fn json5() -> Self {
        Self {
            allow_comments: true,
            allow_bom: true,
            json5: true,
            max_input_bytes: 16 * 1024 * 1024,
            max_tokens: 1_000_000,
            max_diagnostics: 256,
        }
    }

    #[must_use]
    pub const fn json5_mode(mut self, yes: bool) -> Self {
        self.json5 = yes;
        self.allow_comments = yes || self.allow_comments;
        self.allow_bom = yes || self.allow_bom;
        self
    }

    #[must_use]
    pub const fn json5_enabled(self) -> bool {
        self.json5
    }

    #[must_use]
    pub const fn allow_comments(mut self, yes: bool) -> Self {
        self.allow_comments = yes;
        self
    }

    #[must_use]
    pub const fn allow_bom(mut self, yes: bool) -> Self {
        self.allow_bom = yes;
        self
    }

    #[must_use]
    pub const fn max_tokens(mut self, max_tokens: usize) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    #[must_use]
    pub const fn max_input_bytes(mut self, max_input_bytes: usize) -> Self {
        self.max_input_bytes = max_input_bytes;
        self
    }

    #[must_use]
    pub const fn max_diagnostics(mut self, max_diagnostics: usize) -> Self {
        self.max_diagnostics = max_diagnostics;
        self
    }

    #[must_use]
    pub const fn comments_allowed(self) -> bool {
        self.allow_comments
    }

    #[must_use]
    pub const fn bom_allowed(self) -> bool {
        self.allow_bom
    }

    #[must_use]
    pub const fn token_limit(self) -> usize {
        self.max_tokens
    }

    #[must_use]
    pub const fn input_byte_limit(self) -> usize {
        self.max_input_bytes
    }

    #[must_use]
    pub const fn diagnostic_limit(self) -> usize {
        self.max_diagnostics
    }
}

impl Default for LexerOptions {
    fn default() -> Self {
        Self::strict()
    }
}

/// Lossless lexer output. Concatenating token text always reconstructs the
/// original source byte-for-byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexed<'source> {
    source: &'source str,
    tokens: Vec<LexToken>,
    diagnostics: Vec<LexDiagnostic>,
    truncated: bool,
}

impl<'source> Lexed<'source> {
    #[must_use]
    pub const fn source(&self) -> &'source str {
        self.source
    }

    #[must_use]
    pub fn tokens(&self) -> &[LexToken] {
        &self.tokens
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[LexDiagnostic] {
        &self.diagnostics
    }

    pub fn significant_tokens(&self) -> impl Iterator<Item = LexToken> + '_ {
        self.tokens
            .iter()
            .copied()
            .filter(|token| !token.kind.is_trivia())
    }

    #[must_use]
    pub fn text(&self, token: LexToken) -> Option<&'source str> {
        token.text(self.source)
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }
}

/// Lexes strict JSON.
#[must_use]
pub fn lex(source: &str) -> Lexed<'_> {
    lex_with(source, LexerOptions::strict())
}

/// Lexes JSON using the supplied strict/JSONC options.
#[must_use]
pub fn lex_with(source: &str, options: LexerOptions) -> Lexed<'_> {
    if source.len() > options.max_input_bytes {
        let span = Span::new(0, source.len());
        return Lexed {
            source,
            tokens: vec![LexToken {
                kind: SyntaxKind::Error,
                span,
                flags: TokenFlags::HAS_ERROR,
            }],
            diagnostics: vec![LexDiagnostic {
                kind: LexDiagnosticKind::InputLimitExceeded,
                span,
            }],
            truncated: true,
        };
    }
    Lexer {
        source,
        options,
        cursor: 0,
        tokens: if source.is_empty() {
            Vec::new()
        } else {
            Vec::with_capacity((source.len() / 3 + 1).min(options.max_tokens))
        },
        diagnostics: Vec::new(),
        diagnostics_truncated: false,
        truncated: false,
    }
    .run()
}

struct Lexer<'source> {
    source: &'source str,
    options: LexerOptions,
    cursor: usize,
    tokens: Vec<LexToken>,
    diagnostics: Vec<LexDiagnostic>,
    diagnostics_truncated: bool,
    truncated: bool,
}

impl<'source> Lexer<'source> {
    fn run(self) -> Lexed<'source> {
        let check_limit = self.source.len() > self.options.max_tokens;
        match (self.options.json5, check_limit) {
            (false, false) => self.run_mode::<false, false>(),
            (false, true) => self.run_mode::<false, true>(),
            (true, false) => self.run_mode::<true, false>(),
            (true, true) => self.run_mode::<true, true>(),
        }
    }

    fn run_mode<const JSON5: bool, const CHECK_LIMIT: bool>(mut self) -> Lexed<'source> {
        let bytes = self.source.as_bytes();
        while self.cursor < bytes.len() {
            if CHECK_LIMIT && self.tokens.len() >= self.options.max_tokens {
                let start = self.cursor;
                self.cursor = bytes.len();
                // The cover token must read as an error: the host facade uses
                // that flag to recognise an already-capped stream and skips a
                // second truncation and a duplicate limit diagnostic.
                self.push_with_flags(SyntaxKind::Error, start, self.cursor, TokenFlags::HAS_ERROR);
                self.problem(LexDiagnosticKind::TokenLimitExceeded, start, self.cursor);
                self.truncated = true;
                break;
            }
            let start = self.cursor;
            let byte = bytes[start];
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => self.scan_whitespace(start),
                b'{' => self.single(SyntaxKind::LeftBrace),
                b'}' => self.single(SyntaxKind::RightBrace),
                b'[' => self.single(SyntaxKind::LeftBracket),
                b']' => self.single(SyntaxKind::RightBracket),
                b',' => self.single(SyntaxKind::Comma),
                b':' => self.single(SyntaxKind::Colon),
                b'"' => self.scan_string::<JSON5>(start),
                b'\'' if JSON5 => self.scan_string::<JSON5>(start),
                b'/' if bytes.get(start + 1) == Some(&b'/') => self.scan_line_comment(start),
                b'/' if bytes.get(start + 1) == Some(&b'*') => self.scan_block_comment(start),
                b'-' | b'0'..=b'9' => self.scan_number::<JSON5>(start),
                b'+' | b'.' if JSON5 => self.scan_json5_number(start),
                b't' | b'f' | b'n' | b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    self.scan_word::<JSON5>(start)
                }
                b'$' if JSON5 => self.scan_word::<JSON5>(start),
                _ if start == 0 && self.source[start..].starts_with('\u{feff}') => {
                    self.cursor += '\u{feff}'.len_utf8();
                    self.push(SyntaxKind::Bom, start, self.cursor);
                    if !self.options.allow_bom {
                        self.problem(LexDiagnosticKind::BomNotAllowed, start, self.cursor);
                    }
                }
                _ => self.scan_unexpected(start),
            }
            debug_assert!(self.cursor > start, "the lexer must always make progress");
        }

        if self.diagnostics.len() > 1 {
            self.diagnostics
                .sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
        }
        Lexed {
            source: self.source,
            tokens: self.tokens,
            diagnostics: self.diagnostics,
            truncated: self.truncated || self.diagnostics_truncated,
        }
    }

    #[inline(always)]
    fn bytes(&self) -> &[u8] {
        self.source.as_bytes()
    }

    #[inline(always)]
    fn single(&mut self, kind: SyntaxKind) {
        let start = self.cursor;
        self.cursor += 1;
        self.push(kind, start, self.cursor);
    }

    #[inline]
    fn scan_whitespace(&mut self, start: usize) {
        let bytes = self.source.as_bytes();
        let mut cursor = start + 1;
        if cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | b'\r' | b'\n') {
            cursor += 1;
            while cursor + 8 <= bytes.len() {
                let window: [u8; 8] = bytes[cursor..cursor + 8].try_into().unwrap();
                let word = u64::from_le_bytes(window);
                let ws = swar_byte_eq_exact(word, b' ')
                    | swar_byte_eq_exact(word, b'\t')
                    | swar_byte_eq_exact(word, b'\r')
                    | swar_byte_eq_exact(word, b'\n');
                let stop = ws ^ SWAR_HIGHS;
                if stop != 0 {
                    cursor += (stop.trailing_zeros() >> 3) as usize;
                    self.cursor = cursor;
                    self.push(SyntaxKind::Whitespace, start, cursor);
                    return;
                }
                cursor += 8;
            }
            while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | b'\r' | b'\n') {
                cursor += 1;
            }
        }
        self.cursor = cursor;
        self.push(SyntaxKind::Whitespace, start, cursor);
    }

    fn scan_string<const JSON5: bool>(&mut self, start: usize) {
        let source = self.source;
        let bytes = source.as_bytes();
        let quote = bytes[start];
        let mut valid = true;
        let mut escaped = false;
        self.cursor += 1;
        while self.cursor < bytes.len() {
            // Ordinary string content is scanned in wide chunks; only the
            // closing quote, a backslash, and C0 controls stop the skip.
            self.cursor += plain_string_prefix(&bytes[self.cursor..], quote);
            let Some(&byte) = bytes.get(self.cursor) else {
                break;
            };
            match byte {
                b'\\' => {
                    escaped = true;
                    valid &= self.scan_escape::<JSON5>();
                }
                byte if byte == quote => {
                    self.cursor += 1;
                    let mut flags = TokenFlags::default();
                    if escaped {
                        flags.0 |= TokenFlags::HAS_ESCAPE.0;
                    }
                    if quote == b'\'' {
                        flags.0 |= TokenFlags::SINGLE_QUOTED.0;
                    }
                    if !valid {
                        flags.0 |= TokenFlags::HAS_ERROR.0;
                    }
                    self.push_with_flags(SyntaxKind::String, start, self.cursor, flags);
                    return;
                }
                b'\r' | b'\n' => {
                    let control_end = line_break_end(bytes, self.cursor);
                    self.problem(
                        LexDiagnosticKind::UnescapedControlCharacter,
                        self.cursor,
                        control_end,
                    );
                    self.problem(LexDiagnosticKind::UnterminatedString, start, self.cursor);
                    let mut flags = TokenFlags::HAS_ERROR;
                    if escaped {
                        flags.0 |= TokenFlags::HAS_ESCAPE.0;
                    }
                    self.push_with_flags(SyntaxKind::String, start, self.cursor, flags);
                    return;
                }
                0x00..=0x1f => {
                    valid = false;
                    let error_start = self.cursor;
                    self.cursor += 1;
                    self.problem(
                        LexDiagnosticKind::UnescapedControlCharacter,
                        error_start,
                        self.cursor,
                    );
                }
                0x20..=0x7f => self.cursor += 1,
                // The wide skip can land inside a multi-byte sequence; that is
                // harmless because every byte that can end the scan is ASCII.
                _ => self.cursor = skip_utf8_character(bytes, self.cursor),
            }
        }
        self.problem(
            LexDiagnosticKind::UnterminatedString,
            start,
            self.source.len(),
        );
        let mut flags = TokenFlags::HAS_ERROR;
        if escaped {
            flags.0 |= TokenFlags::HAS_ESCAPE.0;
        }
        self.push_with_flags(SyntaxKind::String, start, self.cursor, flags);
    }

    fn scan_escape<const JSON5: bool>(&mut self) -> bool {
        let start = self.cursor;
        self.cursor += 1;
        let Some(&escaped) = self.bytes().get(self.cursor) else {
            self.problem(LexDiagnosticKind::InvalidEscape, start, self.cursor);
            return false;
        };
        match escaped {
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                self.cursor += 1;
                true
            }
            b'\'' | b'v' if JSON5 => {
                self.cursor += 1;
                true
            }
            b'0' if JSON5 => {
                self.cursor += 1;
                // JSON5 allows `\0` only when a decimal digit does not follow;
                // `\01` would be an octal escape the grammar does not have.
                if self
                    .bytes()
                    .get(self.cursor)
                    .is_some_and(|byte| byte.is_ascii_digit())
                {
                    self.problem(LexDiagnosticKind::InvalidEscape, start, self.cursor);
                    false
                } else {
                    true
                }
            }
            b'x' if JSON5 => {
                self.cursor += 1;
                let digits_start = self.cursor;
                let end = digits_start + 2;
                if end <= self.source.len()
                    && self.bytes()[digits_start..end]
                        .iter()
                        .all(u8::is_ascii_hexdigit)
                {
                    self.cursor = end;
                    true
                } else {
                    self.cursor = digits_start;
                    while self.cursor < self.source.len()
                        && self.bytes()[self.cursor].is_ascii_hexdigit()
                    {
                        self.cursor += 1;
                    }
                    self.problem(
                        LexDiagnosticKind::InvalidEscape,
                        start,
                        self.cursor.max(start + 2),
                    );
                    false
                }
            }
            b'\'' | b'v' => {
                self.cursor += 1;
                self.problem(LexDiagnosticKind::InvalidEscape, start, self.cursor);
                false
            }
            b'u' if JSON5 && self.bytes().get(self.cursor + 1) == Some(&b'{') => {
                self.cursor += 1;
                self.scan_braced_unicode_escape(start)
            }
            b'u' => {
                self.cursor += 1;
                let digits_start = self.cursor;
                let available_end = self.cursor.saturating_add(4).min(self.source.len());
                let valid = available_end - digits_start == 4
                    && self.bytes()[digits_start..available_end]
                        .iter()
                        .all(u8::is_ascii_hexdigit);
                if valid {
                    self.cursor = available_end;
                    true
                } else {
                    while self.cursor < available_end
                        && self.bytes()[self.cursor].is_ascii_alphanumeric()
                    {
                        self.cursor += 1;
                    }
                    self.problem(
                        LexDiagnosticKind::InvalidUnicodeEscape,
                        start,
                        self.cursor.max(start + 2),
                    );
                    false
                }
            }
            b'\r' | b'\n' => {
                let end = line_break_end(self.bytes(), self.cursor);
                if JSON5 {
                    self.cursor = end;
                    return true;
                }
                self.problem(LexDiagnosticKind::InvalidEscape, start, end);
                false
            }
            _ => {
                self.cursor = next_boundary(self.source, self.cursor);
                self.problem(LexDiagnosticKind::InvalidEscape, start, self.cursor);
                false
            }
        }
    }

    fn scan_line_comment(&mut self, start: usize) {
        self.cursor = find_line_break(self.source.as_bytes(), start + 2);
        self.push(SyntaxKind::LineComment, start, self.cursor);
        if !self.options.allow_comments {
            self.problem(LexDiagnosticKind::CommentsNotAllowed, start, self.cursor);
        }
    }

    fn scan_block_comment(&mut self, start: usize) {
        let bytes = self.source.as_bytes();
        self.cursor += 2;
        while self.cursor + 1 < bytes.len() {
            self.cursor = find_byte(bytes, self.cursor, b'*');
            if self.cursor + 1 >= bytes.len() {
                break;
            }
            if bytes[self.cursor + 1] == b'/' {
                self.cursor += 2;
                self.push(SyntaxKind::BlockComment, start, self.cursor);
                if !self.options.allow_comments {
                    self.problem(LexDiagnosticKind::CommentsNotAllowed, start, self.cursor);
                }
                return;
            }
            self.cursor += 1;
        }
        self.cursor = bytes.len();
        self.push(SyntaxKind::BlockComment, start, self.cursor);
        if !self.options.allow_comments {
            self.problem(LexDiagnosticKind::CommentsNotAllowed, start, self.cursor);
        }
        self.problem(
            LexDiagnosticKind::UnterminatedBlockComment,
            start,
            self.cursor,
        );
    }

    /// JSON5 numbers: an optional `+`, hexadecimal integers, a leading or
    /// trailing decimal point, and signed `Infinity`/`NaN`.
    fn scan_json5_number(&mut self, start: usize) {
        let mut cursor = start;
        let signed = matches!(self.bytes().get(cursor), Some(&b'+') | Some(&b'-'));
        if signed {
            cursor += 1;
        }
        if let Some(word) = ["Infinity", "NaN"].into_iter().find(|word| {
            self.source[cursor..].starts_with(word)
                && !self
                    .bytes()
                    .get(cursor + word.len())
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        }) {
            let end = cursor + word.len();
            self.cursor = end;
            self.push(SyntaxKind::Number, start, end);
            self.mark_last_flag(TokenFlags::JSON5_NUMBER);
            if signed && word == "NaN" {
                self.problem(
                    LexDiagnosticKind::InvalidNumber(NumberIssue::MissingInteger),
                    start,
                    end,
                );
                self.mark_last_error();
            }
            return;
        }
        if self.bytes().get(cursor) == Some(&b'0')
            && matches!(self.bytes().get(cursor + 1), Some(&b'x') | Some(&b'X'))
        {
            let digits_start = cursor + 2;
            let mut end = digits_start;
            while self.bytes().get(end).is_some_and(u8::is_ascii_hexdigit) {
                end += 1;
            }
            self.cursor = end;
            self.push(SyntaxKind::Number, start, end);
            self.mark_last_flag(TokenFlags::JSON5_NUMBER);
            if end == digits_start {
                self.problem(
                    LexDiagnosticKind::InvalidNumber(NumberIssue::MissingInteger),
                    start,
                    end,
                );
                self.mark_last_error();
            } else {
                self.mark_last_flag(TokenFlags::HEX_NUMBER);
            }
            return;
        }
        let mut saw_digit = false;
        while self.bytes().get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
            saw_digit = true;
        }
        if self.bytes().get(cursor) == Some(&b'.') {
            cursor += 1;
            while self.bytes().get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
                saw_digit = true;
            }
        }
        if !saw_digit {
            self.cursor = cursor.max(next_boundary(self.source, start));
            self.push(SyntaxKind::Error, start, self.cursor);
            self.problem(LexDiagnosticKind::UnexpectedCharacter, start, self.cursor);
            self.mark_last_error();
            return;
        }
        if matches!(self.bytes().get(cursor), Some(b'e' | b'E')) {
            let exponent = cursor;
            cursor += 1;
            if matches!(self.bytes().get(cursor), Some(b'+' | b'-')) {
                cursor += 1;
            }
            let digits = cursor;
            while self.bytes().get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            if cursor == digits {
                self.cursor = cursor;
                self.push(SyntaxKind::Number, start, cursor);
                self.mark_last_flag(TokenFlags::JSON5_NUMBER);
                self.mark_last_error();
                self.problem(
                    LexDiagnosticKind::InvalidNumber(NumberIssue::MissingExponentDigits),
                    exponent,
                    cursor,
                );
                return;
            }
        }
        let mantissa = if signed { start + 1 } else { start };
        let leading_zero = self.bytes().get(mantissa) == Some(&b'0')
            && self
                .bytes()
                .get(mantissa + 1)
                .is_some_and(u8::is_ascii_digit);
        self.cursor = cursor;
        self.push(SyntaxKind::Number, start, cursor);
        if leading_zero {
            self.mark_last_error();
            self.problem(
                LexDiagnosticKind::InvalidNumber(NumberIssue::LeadingZero),
                mantissa + 1,
                mantissa + 2,
            );
        } else if cursor > mantissa + 1
            || self.source[mantissa..cursor].contains(['.', 'e', 'E', '+'])
        {
            self.mark_last_flag(TokenFlags::JSON5_NUMBER);
        }
    }

    fn scan_number<const JSON5: bool>(&mut self, start: usize) {
        if JSON5 {
            self.scan_json5_number(start);
            return;
        }
        let bytes = self.source.as_bytes();
        let mut cursor = start;
        if bytes.get(cursor) == Some(&b'-') {
            cursor += 1;
        }
        let mut issue: Option<(NumberIssue, usize, usize)> = None;
        match bytes.get(cursor) {
            Some(b'0') => {
                cursor += 1;
                if cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    issue = Some((NumberIssue::LeadingZero, cursor, cursor + 1));
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                        cursor += 1;
                    }
                }
            }
            Some(b'1'..=b'9') => {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    cursor += 1;
                }
            }
            _ => {
                // Span end is resolved once any trailing `.` or exponent is consumed.
                issue = Some((NumberIssue::MissingInteger, start, 0));
            }
        }
        if bytes.get(cursor) == Some(&b'.') {
            let decimal_point = cursor;
            cursor += 1;
            let digits = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == digits && issue.is_none() {
                issue = Some((
                    NumberIssue::MissingFractionDigits,
                    decimal_point,
                    decimal_point + 1,
                ));
            }
        }
        if bytes.get(cursor).is_some_and(|b| matches!(b, b'e' | b'E')) {
            let exponent = cursor;
            cursor += 1;
            if bytes.get(cursor).is_some_and(|b| matches!(b, b'+' | b'-')) {
                cursor += 1;
            }
            let digits = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == digits && issue.is_none() {
                issue = Some((NumberIssue::MissingExponentDigits, exponent, cursor));
            }
        }
        let end = cursor;
        self.cursor = end;
        if let Some((kind, err_start, err_end)) = issue {
            let err_end = if kind == NumberIssue::MissingInteger {
                end.max(start + 1)
            } else {
                err_end
            };
            self.push_with_flags(SyntaxKind::Number, start, end, TokenFlags::HAS_ERROR);
            self.problem(LexDiagnosticKind::InvalidNumber(kind), err_start, err_end);
        } else {
            self.push(SyntaxKind::Number, start, end);
        }
    }

    /// JSON5's `\\u{1F600}` form: braces, one to six hex digits, no leading
    /// `+`/`-`, and a code point that actually exists.
    fn scan_braced_unicode_escape(&mut self, start: usize) -> bool {
        self.cursor += 1;
        let digits_start = self.cursor;
        while self
            .bytes()
            .get(self.cursor)
            .is_some_and(u8::is_ascii_hexdigit)
        {
            self.cursor += 1;
        }
        let digits = self.cursor - digits_start;
        if self.bytes().get(self.cursor) != Some(&b'}') || digits == 0 || digits > 6 {
            self.problem(LexDiagnosticKind::InvalidUnicodeEscape, start, self.cursor);
            return false;
        }
        self.cursor += 1;
        let value = u32::from_str_radix(&self.source[digits_start..digits_start + digits], 16)
            .unwrap_or(u32::MAX);
        if !matches!(value, 0x0000..=0xD7FF | 0xE000..=0x10FFFF) {
            let digits_end = digits_start + digits;
            self.problem(
                LexDiagnosticKind::InvalidUnicodeEscape,
                digits_start,
                digits_end,
            );
            return false;
        }
        true
    }

    fn scan_word<const JSON5: bool>(&mut self, start: usize) {
        if !JSON5 {
            let bytes = self.source.as_bytes();
            match bytes[start] {
                b't' if start + 4 <= bytes.len()
                    && bytes[start..start + 4] == *b"true"
                    && (start + 4 == bytes.len() || !WORD_BYTE[bytes[start + 4] as usize]) =>
                {
                    self.cursor = start + 4;
                    self.push(SyntaxKind::True, start, self.cursor);
                    return;
                }
                b'f' if start + 5 <= bytes.len()
                    && bytes[start..start + 5] == *b"false"
                    && (start + 5 == bytes.len() || !WORD_BYTE[bytes[start + 5] as usize]) =>
                {
                    self.cursor = start + 5;
                    self.push(SyntaxKind::False, start, self.cursor);
                    return;
                }
                b'n' if start + 4 <= bytes.len()
                    && bytes[start..start + 4] == *b"null"
                    && (start + 4 == bytes.len() || !WORD_BYTE[bytes[start + 4] as usize]) =>
                {
                    self.cursor = start + 4;
                    self.push(SyntaxKind::Null, start, self.cursor);
                    return;
                }
                _ => {}
            }
        }
        self.cursor = self.word_end::<JSON5>(start);
        if JSON5 {
            let text = &self.source[start..self.cursor];
            match text {
                "true" | "false" | "null" => {}
                "Infinity" | "NaN" => {
                    self.push_with_flags(
                        SyntaxKind::Number,
                        start,
                        self.cursor,
                        TokenFlags::JSON5_NUMBER,
                    );
                    return;
                }
                _ => {
                    self.push(SyntaxKind::Identifier, start, self.cursor);
                    return;
                }
            }
        }
        let end = self.cursor;
        let bytes = self.source.as_bytes();
        let kind = match (end - start, bytes[start]) {
            (4, b't') if bytes[start..end] == *b"true" => SyntaxKind::True,
            (5, b'f') if bytes[start..end] == *b"false" => SyntaxKind::False,
            (4, b'n') if bytes[start..end] == *b"null" => SyntaxKind::Null,
            _ => SyntaxKind::Error,
        };
        self.push(kind, start, end);
        if kind == SyntaxKind::Error {
            self.problem(LexDiagnosticKind::UnexpectedToken, start, end);
        }
    }

    /// End of a bare word. JSON5 keys may hold `$` and any non-ASCII letter, so
    /// the scan widens to `char` boundaries only in that mode.
    fn word_end<const JSON5: bool>(&self, start: usize) -> usize {
        if !JSON5 {
            let bytes = self.source.as_bytes();
            let mut cursor = start + 1;
            while cursor < bytes.len() && WORD_BYTE[bytes[cursor] as usize] {
                cursor += 1;
            }
            return cursor;
        }
        let mut cursor = start;
        for (offset, ch) in self.source[start..].char_indices() {
            if offset == 0 {
                cursor = start + ch.len_utf8();
                continue;
            }
            if ch.is_alphanumeric() || ch == '_' || ch == '$' {
                cursor = start + offset + ch.len_utf8();
                continue;
            }
            break;
        }
        cursor
    }

    fn scan_unexpected(&mut self, start: usize) {
        self.cursor = next_boundary(self.source, self.cursor);
        while self.cursor < self.source.len() && !is_token_start(self.source, self.cursor) {
            self.cursor = next_boundary(self.source, self.cursor);
        }
        self.push(SyntaxKind::Error, start, self.cursor);
        self.problem(LexDiagnosticKind::UnexpectedCharacter, start, self.cursor);
    }

    #[inline(always)]
    fn push(&mut self, kind: SyntaxKind, start: usize, end: usize) {
        self.push_with_flags(kind, start, end, TokenFlags::default());
    }

    #[inline(always)]
    fn push_with_flags(&mut self, kind: SyntaxKind, start: usize, end: usize, flags: TokenFlags) {
        debug_assert!(start < end);
        debug_assert!(self.source.is_char_boundary(start));
        debug_assert!(self.source.is_char_boundary(end));
        self.tokens.push(LexToken {
            kind,
            span: Span::new(start, end),
            flags,
        });
    }

    fn mark_last_error(&mut self) {
        self.mark_last_flag(TokenFlags::HAS_ERROR);
    }

    fn mark_last_flag(&mut self, flags: TokenFlags) {
        if let Some(token) = self.tokens.last_mut() {
            token.flags = TokenFlags(token.flags.0 | flags.0);
        }
    }

    fn problem(&mut self, kind: LexDiagnosticKind, start: usize, end: usize) {
        if self.diagnostics.len() < self.options.max_diagnostics {
            self.diagnostics.push(LexDiagnostic {
                kind,
                span: Span::new(start, end),
            });
        } else if !self.diagnostics_truncated {
            self.diagnostics.push(LexDiagnostic {
                kind: LexDiagnosticKind::TooManyDiagnostics,
                span: Span::new(start, start),
            });
            self.diagnostics_truncated = true;
        }
    }
}

fn is_token_start(source: &str, cursor: usize) -> bool {
    let byte = source.as_bytes()[cursor];
    matches!(
        byte,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b','
            | b':'
            | b'"'
            | b'\''
            | b'/'
            | b'-'
            | b'+'
            | b'.'
            | b'0'..=b'9'
            | b'a'..=b'z'
            | b'A'..=b'Z'
            | b'_'
            | b'$'
    ) || source[cursor..].starts_with('\u{feff}')
}

fn next_boundary(source: &str, start: usize) -> usize {
    start + source[start..].chars().next().map_or(1, char::len_utf8)
}

/// Bytes that continue a strict JSON bare word: ASCII alphanumerics and `_`.
static WORD_BYTE: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0;
    while byte < 256 {
        let ascii = byte as u8;
        table[byte] = (ascii >= b'0' && ascii <= b'9')
            || (ascii >= b'a' && ascii <= b'z')
            || (ascii >= b'A' && ascii <= b'Z')
            || ascii == b'_';
        byte += 1;
    }
    table
};

/// One bit per byte lane of a 64-bit SWAR word.
const SWAR_ONES: u64 = 0x0101_0101_0101_0101;
const SWAR_HIGHS: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
const fn swar_byte_eq_exact(word: u64, byte: u8) -> u64 {
    let x = word ^ (SWAR_ONES * (byte as u64));
    !(((x & 0x7F7F_7F7F_7F7F_7F7F).wrapping_add(0x7F7F_7F7F_7F7F_7F7F)) | x) & SWAR_HIGHS
}

/// Marks every byte lane of `word` equal to `needle`.
///
/// Subtraction borrows across lanes, so a lane directly after a match can be
/// flagged spuriously. A real match is never missed, and callers re-check the
/// byte they stop on, which keeps an early stop harmless.
#[inline]
const fn swar_byte_eq(word: u64, needle: u8) -> u64 {
    let zeroed = word ^ (SWAR_ONES * needle as u64);
    zeroed.wrapping_sub(SWAR_ONES) & !zeroed & SWAR_HIGHS
}

/// Marks every byte lane of `word` below `limit` (`limit <= 0x80`).
#[inline]
const fn swar_byte_lt(word: u64, limit: u8) -> u64 {
    word.wrapping_sub(SWAR_ONES * limit as u64) & !word & SWAR_HIGHS
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn plain_string_prefix_avx2(bytes: &[u8], quote: u8) -> (usize, bool) {
    use core::arch::x86_64::*;
    let mut cursor = 0;
    // SAFETY: `cursor + 32 <= bytes.len()` guarantees 32 readable bytes at `bytes.as_ptr().add(cursor)`,
    // and callers enter only after verifying AVX2 support at runtime.
    unsafe {
        let vquote = _mm256_set1_epi8(quote as i8);
        let vbackslash = _mm256_set1_epi8(b'\\' as i8);
        let vctrl_max = _mm256_set1_epi8(0x1f);
        while cursor + 32 <= bytes.len() {
            let v = _mm256_loadu_si256(bytes.as_ptr().add(cursor).cast());
            let m1 = _mm256_cmpeq_epi8(v, vquote);
            let m2 = _mm256_cmpeq_epi8(v, vbackslash);
            let m3 = _mm256_cmpeq_epi8(_mm256_min_epu8(v, vctrl_max), v);
            let combined = _mm256_or_si256(_mm256_or_si256(m1, m2), m3);
            let mask = _mm256_movemask_epi8(combined) as u32;
            if mask != 0 {
                return (cursor + mask.trailing_zeros() as usize, true);
            }
            cursor += 32;
        }
    }
    (cursor, false)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_backslash_avx2(bytes: &[u8], mut cursor: usize) -> (usize, bool) {
    use core::arch::x86_64::*;
    // SAFETY: `cursor + 32 <= bytes.len()` guarantees 32 readable bytes at `bytes.as_ptr().add(cursor)`,
    // and callers enter only after verifying AVX2 support at runtime.
    unsafe {
        let vbackslash = _mm256_set1_epi8(b'\\' as i8);
        while cursor + 32 <= bytes.len() {
            let v = _mm256_loadu_si256(bytes.as_ptr().add(cursor).cast());
            let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, vbackslash)) as u32;
            if mask != 0 {
                return (cursor + mask.trailing_zeros() as usize, true);
            }
            cursor += 32;
        }
    }
    (cursor, false)
}

/// Counts leading bytes in `bytes` that are ordinary string content: neither
/// `quote`, nor `\`, nor a C0 control byte. Bytes inside multi-byte sequences
/// are ordinary content too.
#[inline]
fn plain_string_prefix(bytes: &[u8], quote: u8) -> usize {
    let mut cursor = 0;

    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if bytes.len() >= 16 {
        use core::arch::aarch64::*;
        let vquote = unsafe { vdupq_n_u8(quote) };
        let vbackslash = unsafe { vdupq_n_u8(b'\\') };
        let vctrl = unsafe { vdupq_n_u8(0x20) };
        while cursor + 16 <= bytes.len() {
            // SAFETY: `cursor + 16 <= bytes.len()` ensures 16 readable bytes at `bytes.as_ptr().add(cursor)`.
            let bits = unsafe {
                let v = vld1q_u8(bytes.as_ptr().add(cursor));
                let m1 = vceqq_u8(v, vquote);
                let m2 = vceqq_u8(v, vbackslash);
                let m3 = vcltq_u8(v, vctrl);
                let mask = vorrq_u8(vorrq_u8(m1, m2), m3);
                let packed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(mask));
                vget_lane_u64::<0>(vreinterpret_u64_u8(packed))
            };
            if bits != 0 {
                return cursor + (bits.trailing_zeros() >> 2) as usize;
            }
            cursor += 16;
        }
    }

    #[cfg(target_arch = "x86_64")]
    if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just checked via `is_x86_feature_detected!("avx2")`.
        let (pos, hit) = unsafe { plain_string_prefix_avx2(bytes, quote) };
        if hit {
            return pos;
        }
        cursor = pos;
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if bytes.len() - cursor >= 16 {
        use core::arch::x86_64::*;
        // SAFETY: SSE2 is architecturally guaranteed on `x86_64`, and `cursor + 16 <= bytes.len()`
        // guarantees 16 readable bytes at `bytes.as_ptr().add(cursor)`.
        unsafe {
            let vquote = _mm_set1_epi8(quote as i8);
            let vbackslash = _mm_set1_epi8(b'\\' as i8);
            let vctrl_max = _mm_set1_epi8(0x1f);
            while cursor + 16 <= bytes.len() {
                let v = _mm_loadu_si128(bytes.as_ptr().add(cursor).cast());
                let m1 = _mm_cmpeq_epi8(v, vquote);
                let m2 = _mm_cmpeq_epi8(v, vbackslash);
                let m3 = _mm_cmpeq_epi8(_mm_min_epu8(v, vctrl_max), v);
                let mask = _mm_movemask_epi8(_mm_or_si128(_mm_or_si128(m1, m2), m3));
                if mask != 0 {
                    return cursor + mask.trailing_zeros() as usize;
                }
                cursor += 16;
            }
        }
    }

    while cursor + 8 <= bytes.len() {
        let window: [u8; 8] = bytes[cursor..cursor + 8]
            .try_into()
            .expect("an eight-byte window");
        let word = u64::from_le_bytes(window);
        let stop = swar_byte_eq(word, quote) | swar_byte_eq(word, b'\\') | swar_byte_lt(word, 0x20);
        if stop != 0 {
            return cursor + (stop.trailing_zeros() / 8) as usize;
        }
        cursor += 8;
    }
    cursor
}

/// Returns the byte index of the first `b'\\'` at or after `cursor`, or `bytes.len()`.
#[inline]
pub(crate) fn find_backslash(bytes: &[u8], mut cursor: usize) -> usize {
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if cursor + 16 <= bytes.len() {
        use core::arch::aarch64::*;
        let vbackslash = unsafe { vdupq_n_u8(b'\\') };
        while cursor + 16 <= bytes.len() {
            // SAFETY: `cursor + 16 <= bytes.len()` ensures 16 readable bytes at `bytes.as_ptr().add(cursor)`.
            let bits = unsafe {
                let v = vld1q_u8(bytes.as_ptr().add(cursor));
                let mask = vceqq_u8(v, vbackslash);
                let packed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(mask));
                vget_lane_u64::<0>(vreinterpret_u64_u8(packed))
            };
            if bits != 0 {
                return cursor + (bits.trailing_zeros() >> 2) as usize;
            }
            cursor += 16;
        }
    }

    #[cfg(target_arch = "x86_64")]
    if bytes.len().saturating_sub(cursor) >= 32 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just checked via `is_x86_feature_detected!("avx2")`.
        let (pos, hit) = unsafe { find_backslash_avx2(bytes, cursor) };
        if hit {
            return pos;
        }
        cursor = pos;
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if cursor + 16 <= bytes.len() {
        use core::arch::x86_64::*;
        // SAFETY: SSE2 is architecturally guaranteed on `x86_64`, and `cursor + 16 <= bytes.len()`
        // guarantees 16 readable bytes at `bytes.as_ptr().add(cursor)`.
        unsafe {
            let vbackslash = _mm_set1_epi8(b'\\' as i8);
            while cursor + 16 <= bytes.len() {
                let v = _mm_loadu_si128(bytes.as_ptr().add(cursor).cast());
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(v, vbackslash));
                if mask != 0 {
                    return cursor + mask.trailing_zeros() as usize;
                }
                cursor += 16;
            }
        }
    }

    find_byte(bytes, cursor, b'\\')
}

/// Returns the byte offset of the first `needle` byte at or after `cursor`, or `bytes.len()`.
#[inline]
fn find_byte(bytes: &[u8], mut cursor: usize, needle: u8) -> usize {
    while cursor + 8 <= bytes.len() {
        let window: [u8; 8] = bytes[cursor..cursor + 8].try_into().unwrap();
        let word = u64::from_le_bytes(window);
        let stop = swar_byte_eq_exact(word, needle);
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }

    while cursor < bytes.len() && bytes[cursor] != needle {
        cursor += 1;
    }
    cursor
}

/// Returns the byte offset of the first `'\n'` or `'\r'` at or after `cursor`, or `bytes.len()`.
#[inline]
fn find_line_break(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor + 8 <= bytes.len() {
        let window: [u8; 8] = bytes[cursor..cursor + 8].try_into().unwrap();
        let word = u64::from_le_bytes(window);
        let stop = swar_byte_eq_exact(word, b'\n') | swar_byte_eq_exact(word, b'\r');
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }

    while cursor < bytes.len() && !matches!(bytes[cursor], b'\n' | b'\r') {
        cursor += 1;
    }
    cursor
}

/// Returns the next UTF-8 boundary at or after `cursor`, tolerating a cursor
/// that already points inside a multi-byte sequence.
#[inline]
fn skip_utf8_character(bytes: &[u8], cursor: usize) -> usize {
    let mut next = cursor + 1;
    while next < bytes.len() && bytes[next] & 0xC0 == 0x80 {
        next += 1;
    }
    next
}

pub(crate) fn line_break_end(bytes: &[u8], cursor: usize) -> usize {
    if bytes.get(cursor) == Some(&b'\r') && bytes.get(cursor + 1) == Some(&b'\n') {
        cursor + 2
    } else {
        cursor + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use themoretheless_tokenizer_core::{ColumnEncoding, LineIndex};

    fn kinds(source: &str) -> Vec<SyntaxKind> {
        lex(source).tokens.iter().map(|token| token.kind).collect()
    }

    fn assert_lossless(source: &str, lexed: &Lexed<'_>) {
        let rebuilt: String = lexed
            .tokens()
            .iter()
            .map(|token| token.text(source).unwrap())
            .collect();
        assert_eq!(rebuilt, source);
        for pair in lexed.tokens().windows(2) {
            assert_eq!(pair[0].span.end, pair[1].span.start);
        }
        assert!(lexed.tokens().iter().all(|token| {
            token.span.start < token.span.end
                && source.is_char_boundary(token.span.start)
                && source.is_char_boundary(token.span.end)
        }));
    }

    #[test]
    fn emits_exact_json_categories() {
        let source = "{\"x\":[true,false,null,-1.2e+3]}";
        assert_eq!(
            kinds(source),
            vec![
                SyntaxKind::LeftBrace,
                SyntaxKind::String,
                SyntaxKind::Colon,
                SyntaxKind::LeftBracket,
                SyntaxKind::True,
                SyntaxKind::Comma,
                SyntaxKind::False,
                SyntaxKind::Comma,
                SyntaxKind::Null,
                SyntaxKind::Comma,
                SyntaxKind::Number,
                SyntaxKind::RightBracket,
                SyntaxKind::RightBrace,
            ]
        );
        assert!(lex(source).diagnostics().is_empty());
    }

    #[test]
    fn tokens_losslessly_cover_unicode_and_malformed_input() {
        for source in [
            "",
            "Москва 😀",
            "[\"unterminated\nnext]",
            "{\"x\":01,wat:@}",
            "\u{feff}// hi\r\n[1]",
        ] {
            assert_lossless(source, &lex(source));
        }
    }

    #[test]
    fn accepts_exact_number_grammar() {
        for source in ["0", "-0", "42", "-12.5", "1e9", "1E-9", "0.0e+0"] {
            assert!(lex(source).diagnostics().is_empty(), "{source}");
        }
        for (source, issue) in [
            ("-", NumberIssue::MissingInteger),
            ("01", NumberIssue::LeadingZero),
            ("1.", NumberIssue::MissingFractionDigits),
            ("1e+", NumberIssue::MissingExponentDigits),
        ] {
            assert_eq!(
                lex(source).diagnostics()[0].kind,
                LexDiagnosticKind::InvalidNumber(issue),
                "{source}"
            );
        }
        assert!(lex("1x").has_errors());
    }

    #[test]
    fn json5_recovers_at_utf8_boundaries() {
        for source in ["+é", ".Ж", r#""\u{😀}""#] {
            let lexed = lex_with(source, LexerOptions::json5());
            assert!(lexed.has_errors(), "{source}");
            let rebuilt: String = lexed
                .tokens()
                .iter()
                .map(|token| token.text(source).unwrap())
                .collect();
            assert_eq!(rebuilt, source);
            assert!(
                lexed
                    .diagnostics()
                    .iter()
                    .all(|d| d.span.is_valid_for(source))
            );
        }
    }

    #[test]
    fn validates_string_escapes_and_recovers_at_newline() {
        assert!(
            lex(r#""\\\"\/\b\f\n\r\t\uD83D\uDE00""#)
                .diagnostics()
                .is_empty()
        );
        assert_eq!(
            lex(r#""\q""#).diagnostics()[0].kind,
            LexDiagnosticKind::InvalidEscape
        );
        assert_eq!(
            lex(r#""\u12xz""#).diagnostics()[0].kind,
            LexDiagnosticKind::InvalidUnicodeEscape
        );
        let recovered = lex("\"bad\ntrue");
        assert!(
            recovered
                .tokens()
                .iter()
                .any(|token| token.kind == SyntaxKind::True)
        );
    }

    #[test]
    fn comments_and_bom_are_mode_dependent_but_always_lossless() {
        let source = "\u{feff}/* block */ // line\nnull";
        assert!(lex(source).diagnostics().len() >= 3);
        let jsonc = lex_with(source, LexerOptions::jsonc());
        assert!(jsonc.diagnostics().is_empty());
        assert_lossless(source, &jsonc);
    }

    #[test]
    fn reports_unterminated_block_comment() {
        let result = lex_with("/* never ends", LexerOptions::jsonc());
        assert_eq!(
            result.diagnostics()[0].kind,
            LexDiagnosticKind::UnterminatedBlockComment
        );
    }

    #[test]
    fn malformed_fragments_do_not_swallow_following_values() {
        assert_eq!(
            kinds("1+2"),
            vec![SyntaxKind::Number, SyntaxKind::Error, SyntaxKind::Number]
        );
        assert_eq!(kinds("@true"), vec![SyntaxKind::Error, SyntaxKind::True]);
        assert_eq!(kinds("true-1"), vec![SyntaxKind::True, SyntaxKind::Number]);
        assert_eq!(
            kinds("1é2"),
            vec![SyntaxKind::Number, SyntaxKind::Error, SyntaxKind::Number]
        );
    }

    #[test]
    fn resource_limits_keep_output_lossless_and_bounded() {
        let noisy = format!("\"{}\"", "\u{1}".repeat(100));
        let diagnostics = lex_with(&noisy, LexerOptions::strict().max_diagnostics(3));
        assert_eq!(diagnostics.diagnostics().len(), 4);
        assert_eq!(
            diagnostics.diagnostics().last().unwrap().kind,
            LexDiagnosticKind::TooManyDiagnostics
        );

        let source = "[1,2,3,4]";
        let limited = lex_with(source, LexerOptions::strict().max_tokens(3));
        assert!(limited.is_truncated());
        assert!(limited.tokens().len() <= 4);
        assert_lossless(source, &limited);
    }

    #[test]
    fn diagnostic_endpoints_never_split_crlf() {
        let source = "\"x\r\n";
        let result = lex(source);
        let index = LineIndex::new(source);
        for diagnostic in result.diagnostics() {
            assert!(
                index
                    .line_column(diagnostic.span.start, ColumnEncoding::Utf8Bytes)
                    .is_ok()
            );
            assert!(
                index
                    .line_column(diagnostic.span.end, ColumnEncoding::Utf8Bytes)
                    .is_ok()
            );
        }
    }

    #[test]
    fn malformed_number_diagnostics_anchor_the_failed_transition() {
        for (source, span) in [
            ("1.", Span::new(1, 2)),
            ("1.e2", Span::new(1, 2)),
            ("1e", Span::new(1, 2)),
            ("1e+", Span::new(1, 3)),
        ] {
            assert_eq!(lex(source).diagnostics()[0].span, span, "{source}");
        }
    }

    #[test]
    fn wide_string_scanning_keeps_exact_spans_and_diagnostics() {
        const FILLER: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
        for index in 0..FILLER.len() {
            // A control byte anywhere in a long string yields exactly one
            // diagnostic anchored at that byte, and the token stays lossless.
            let mut injected = String::from(FILLER);
            injected.insert(index, '\u{1}');
            let source = format!("\"{injected}\"");
            let lexed = lex(&source);
            assert_lossless(&source, &lexed);
            assert_eq!(lexed.diagnostics().len(), 1, "control at {index}");
            assert_eq!(
                lexed.diagnostics()[0].kind,
                LexDiagnosticKind::UnescapedControlCharacter
            );
            assert_eq!(lexed.diagnostics()[0].span, Span::new(index + 1, index + 2));
            assert!(lexed.tokens()[0].has_error());

            // Multi-byte characters are ordinary content at every offset.
            let mut wide = String::from(FILLER);
            wide.insert_str(index, "é😀Ж");
            let source = format!("\"{wide}\"");
            let lexed = lex(&source);
            assert_lossless(&source, &lexed);
            assert!(lexed.diagnostics().is_empty(), "wide at {index}");
            assert_eq!(lexed.tokens().len(), 1);

            // A backslash escape is recognised wherever it lands.
            let mut escaped = String::from(FILLER);
            escaped.insert_str(index, "\\n");
            let source = format!("\"{escaped}\"");
            let lexed = lex(&source);
            assert_lossless(&source, &lexed);
            assert!(lexed.diagnostics().is_empty(), "escape at {index}");
            assert_eq!(lexed.tokens().len(), 1);
        }

        let long = format!("\"{}\"", "x".repeat(4096));
        let lexed = lex(&long);
        assert_lossless(&long, &lexed);
        assert_eq!(lexed.tokens().len(), 1);
        assert!(lexed.diagnostics().is_empty());

        let unterminated = format!("\"{}", "y".repeat(4096));
        let lexed = lex(&unterminated);
        assert_lossless(&unterminated, &lexed);
        assert_eq!(lexed.tokens()[0].span.end, unterminated.len());
        assert_eq!(
            lexed.diagnostics()[0].kind,
            LexDiagnosticKind::UnterminatedString
        );
    }

    #[test]
    fn escape_flag_marks_only_strings_with_escapes() {
        let source = r#"["plain","esc\n","\u0041","a\\b",""]"#;
        let lexed = lex(source);
        let flags: Vec<bool> = lexed
            .tokens()
            .iter()
            .filter(|token| token.kind == SyntaxKind::String)
            .map(|token| token.flags.contains(TokenFlags::HAS_ESCAPE))
            .collect();
        assert_eq!(flags, vec![false, true, true, true, false]);
        assert_lossless(source, &lexed);
    }

    #[test]
    fn simd_plain_string_prefix_and_backslash_match_scalar() {
        fn scalar_prefix(bytes: &[u8], quote: u8) -> usize {
            bytes
                .iter()
                .position(|&b| b == quote || b == b'\\' || b < 0x20)
                .unwrap_or(bytes.len())
        }

        for len in 0..=128 {
            for quote in *b"\"'" {
                for term in [quote, b'\\', b'\n', b'\r', 0x00, 0x1f] {
                    let mut buf = vec![b'x'; len];
                    buf.push(term);
                    buf.extend_from_slice(b"tail");
                    for offset in 0..=len {
                        let slice = &buf[offset..];
                        let got = plain_string_prefix(slice, quote);
                        let expected = scalar_prefix(slice, quote);
                        assert!(
                            got <= expected && slice.len() - got < 8 || got == expected,
                            "prefix mismatch len={len} offset={offset} term={term} got={got} expected={expected}"
                        );
                        if expected + 8 <= slice.len() {
                            assert_eq!(got, expected);
                        }
                    }
                }
            }

            let mut bs_buf = vec![b'a'; len];
            bs_buf.push(b'\\');
            bs_buf.extend_from_slice(b"after");
            for offset in 0..=bs_buf.len() {
                let expected = bs_buf[offset..]
                    .iter()
                    .position(|&b| b == b'\\')
                    .map_or(bs_buf.len(), |p| offset + p);
                assert_eq!(find_backslash(&bs_buf, offset), expected);
            }
        }

        for b in 0u8..=255 {
            let mut buf = vec![b'a'; 64];
            buf[35] = b;
            let got = plain_string_prefix(&buf, b'"');
            let expected = scalar_prefix(&buf, b'"');
            if expected <= 56 {
                assert_eq!(got, expected, "byte {b:#04x}");
            }

            let mut wide = vec![b'a'; 96];
            wide[35] = b;
            let got_wide = plain_string_prefix(&wide, b'"');
            let expected_wide = scalar_prefix(&wide, b'"');
            if expected_wide <= 88 {
                assert_eq!(got_wide, expected_wide, "wide byte {b:#04x}");
            }
        }
    }

    #[test]
    fn input_limit_short_circuits_as_one_lossless_error_token() {
        let source = "{\"large\":true}";
        let limited = lex_with(source, LexerOptions::strict().max_input_bytes(4));
        assert!(limited.is_truncated());
        assert_eq!(limited.tokens().len(), 1);
        assert_eq!(limited.tokens()[0].text(source), Some(source));
        assert_eq!(
            limited.diagnostics()[0].kind,
            LexDiagnosticKind::InputLimitExceeded
        );
    }

    #[test]
    fn swar_whitespace_matches_scalar_across_bytes_and_alignments() {
        fn is_json_ws(b: u8) -> bool {
            matches!(b, b' ' | b'\t' | b'\r' | b'\n')
        }

        for len in 1..=36 {
            for &ws in b" \t\r\n" {
                let mut prefix = String::with_capacity(len + 4);
                for i in 0..len {
                    prefix.push(match i % 4 {
                        0 => ws as char,
                        1 => ' ',
                        2 => '\t',
                        _ => '\n',
                    });
                }
                for next in (0u8..=127).map(char::from).chain(['é', '€', '😀']) {
                    let mut source = prefix.clone();
                    source.push(next);
                    if !source.ends_with("0") && next.is_ascii_digit() {
                        source.push('0');
                    }
                    let lexed = lex_with(&source, LexerOptions::strict());
                    assert_lossless(&source, &lexed);
                    let expected_ws_end = source
                        .as_bytes()
                        .iter()
                        .position(|&b| !is_json_ws(b))
                        .unwrap_or(source.len());
                    assert_eq!(lexed.tokens()[0].kind, SyntaxKind::Whitespace);
                    assert_eq!(
                        lexed.tokens()[0].span,
                        Span::new(0, expected_ws_end),
                        "whitespace len={len} ws={ws:?} next={next:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn simd_and_swar_lex_matches_scalar_reference_tokens_and_diagnostics() {
        fn scalar_string_end(bytes: &[u8], start: usize, quote: u8) -> (usize, bool, bool) {
            let mut cursor = start + 1;
            let mut valid = true;
            let mut escaped = false;
            while cursor < bytes.len() {
                let b = bytes[cursor];
                if b == b'\\' {
                    escaped = true;
                    cursor += 1;
                    if let Some(&esc) = bytes.get(cursor) {
                        match esc {
                            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' | b'\''
                            | b'v' => {
                                cursor += 1;
                            }
                            b'u' => {
                                cursor += 1;
                                if bytes
                                    .get(cursor..cursor + 4)
                                    .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
                                {
                                    cursor += 4;
                                } else {
                                    valid = false;
                                }
                            }
                            _ => {
                                valid = false;
                                cursor = skip_utf8_character(bytes, cursor);
                            }
                        }
                    } else {
                        valid = false;
                    }
                } else if b == quote {
                    return (cursor + 1, valid, escaped);
                } else if b < 0x20 {
                    valid = false;
                    cursor += 1;
                } else {
                    cursor += 1;
                }
            }
            (bytes.len(), false, escaped)
        }

        let mut mixed = String::new();
        for len in 0..=36 {
            let pad = "a".repeat(len);
            mixed.push_str(&" ".repeat((len % 19) + 1));
            mixed.push('"');
            mixed.push_str(&pad);
            mixed.push_str("😀\\n\\\"\\q\\u0041");
            mixed.push('"');
            mixed.push(',');
            mixed.push_str("/* ");
            mixed.push_str(&pad);
            mixed.push_str(" */");
            mixed.push('\'');
            mixed.push_str(&pad);
            mixed.push_str("€'");
            mixed.push(',');
            mixed.push('"');
            mixed.push_str(&pad);
            mixed.push('\x07');
            mixed.push_str("é\"");
        }
        // Unterminated trailing string crossing an 8/16-byte boundary.
        mixed.push_str(&" ".repeat(17));
        mixed.push('"');
        mixed.push_str(&"z".repeat(21));
        mixed.push('😀');

        let bytes = mixed.as_bytes();
        let lexed = lex_with(&mixed, LexerOptions::json5());
        assert_lossless(&mixed, &lexed);

        for token in lexed.tokens() {
            if token.kind == SyntaxKind::String {
                let quote = bytes[token.span.start];
                let (exp_end, exp_valid, exp_escaped) =
                    scalar_string_end(bytes, token.span.start, quote);
                assert_eq!(
                    token.span.end, exp_end,
                    "string span mismatch at {:?}",
                    token
                );
                assert_eq!(
                    token.has_error(),
                    !exp_valid,
                    "string error flag at {:?}",
                    token
                );
                assert_eq!(
                    token.flags.contains(TokenFlags::HAS_ESCAPE),
                    exp_escaped,
                    "escape flag at {:?}",
                    token
                );
            } else if token.kind == SyntaxKind::Whitespace {
                assert!(
                    bytes[token.span.range()]
                        .iter()
                        .all(|&b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                );
                if let Some(&after) = bytes.get(token.span.end) {
                    assert!(!matches!(after, b' ' | b'\t' | b'\r' | b'\n'));
                }
            }
        }
        assert!(
            lexed
                .diagnostics()
                .iter()
                .any(|d| d.kind == LexDiagnosticKind::UnescapedControlCharacter)
        );
        assert!(
            lexed
                .diagnostics()
                .iter()
                .any(|d| d.kind == LexDiagnosticKind::InvalidEscape)
        );
        assert!(
            lexed
                .diagnostics()
                .iter()
                .any(|d| d.kind == LexDiagnosticKind::UnterminatedString)
        );
    }

    #[test]
    fn swar_comment_scanning_handles_utf8_boundaries_stars_and_unterminated() {
        let pad = "x".repeat(35);
        let cases = [
            format!("//{pad} Привет 😀\n1"),
            format!("//{pad}\r\n2"),
            format!("//{pad} trailing"),
            format!("/*{pad} * ** 😀 */3"),
            format!("/* * /* inner {pad} * */4"),
            format!("/*{pad} ends with *"),
            format!("/*{pad} unterminated 😀"),
            "/*/".to_owned(),
            "/**/".to_owned(),
        ];

        for source in cases {
            let strict = lex_with(&source, LexerOptions::strict());
            assert_lossless(&source, &strict);
            assert!(
                strict
                    .diagnostics()
                    .iter()
                    .any(|d| d.kind == LexDiagnosticKind::CommentsNotAllowed),
                "expected CommentsNotAllowed on {source:?}"
            );

            let jsonc = lex_with(&source, LexerOptions::jsonc());
            assert_lossless(&source, &jsonc);
            let is_unterminated = source.starts_with("/*") && !source[2..].contains("*/");
            if is_unterminated {
                assert_eq!(
                    jsonc
                        .diagnostics()
                        .iter()
                        .map(|d| d.kind)
                        .collect::<Vec<_>>(),
                    vec![LexDiagnosticKind::UnterminatedBlockComment],
                    "{source:?}"
                );
            } else {
                assert!(jsonc.diagnostics().is_empty(), "{source:?}");
            }
        }
    }
}
