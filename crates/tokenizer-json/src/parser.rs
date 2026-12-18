//! Recovering recursive-descent parser for strict JSON and JSONC.

use std::{borrow::Cow, error::Error, fmt};

use themoretheless_tokenizer_core::Span;

use super::{
    ast::{Array, Boolean, Member, Null, Number, Object, StringValue, Value},
    lexer::{LexDiagnosticKind, LexToken, Lexed, LexerOptions, SyntaxKind, TokenFlags, lex_with},
};

/// Hard ceiling that keeps recursive parsing and AST destruction stack-safe.
pub const MAX_SUPPORTED_DEPTH: usize = 128;

/// Parser configuration with conservative resource limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParseOptions {
    lexer: LexerOptions,
    allow_trailing_commas: bool,
    max_depth: usize,
    max_diagnostics: usize,
}

impl ParseOptions {
    #[must_use]
    pub const fn strict() -> Self {
        Self {
            lexer: LexerOptions::strict().max_diagnostics(128),
            allow_trailing_commas: false,
            max_depth: MAX_SUPPORTED_DEPTH,
            max_diagnostics: 128,
        }
    }

    #[must_use]
    pub const fn jsonc() -> Self {
        Self {
            lexer: LexerOptions::jsonc().max_diagnostics(128),
            allow_trailing_commas: true,
            max_depth: MAX_SUPPORTED_DEPTH,
            max_diagnostics: 128,
        }
    }

    #[must_use]
    pub const fn json5() -> Self {
        Self {
            lexer: LexerOptions::json5().max_diagnostics(128),
            allow_trailing_commas: true,
            max_depth: MAX_SUPPORTED_DEPTH,
            max_diagnostics: 128,
        }
    }

    #[must_use]
    pub const fn json5_enabled(self) -> bool {
        self.lexer.json5_enabled()
    }

    /// Turns the JSON5 grammar on or off without touching resource limits.
    /// Turning it off does not take back the comments and byte-order marks that
    /// [`LexerOptions::json5_mode`] enabled — that setter is monotone — so clear
    /// them explicitly when a strict grammar is required. Trailing commas are a
    /// parser option, not a lexer mode, and stay untouched either way.
    #[must_use]
    pub const fn json5_mode(mut self, yes: bool) -> Self {
        self.lexer = self.lexer.json5_mode(yes);
        self
    }

    #[must_use]
    pub const fn allow_comments(mut self, yes: bool) -> Self {
        self.lexer = self.lexer.allow_comments(yes);
        self
    }

    #[must_use]
    pub const fn allow_bom(mut self, yes: bool) -> Self {
        self.lexer = self.lexer.allow_bom(yes);
        self
    }

    #[must_use]
    pub const fn allow_trailing_commas(mut self, yes: bool) -> Self {
        self.allow_trailing_commas = yes;
        self
    }

    /// Sets the maximum number of recursively nested arrays/objects.
    #[must_use]
    pub const fn max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = if max_depth > MAX_SUPPORTED_DEPTH {
            MAX_SUPPORTED_DEPTH
        } else {
            max_depth
        };
        self
    }

    /// Sets the number of detailed diagnostics retained before one truncation
    /// marker is emitted.
    #[must_use]
    pub const fn max_diagnostics(mut self, max_diagnostics: usize) -> Self {
        self.max_diagnostics = max_diagnostics;
        self.lexer = self.lexer.max_diagnostics(max_diagnostics);
        self
    }

    /// Bounds detailed lexical tokens. One final lossless error token may be
    /// appended to cover the unlexed suffix.
    #[must_use]
    pub const fn max_tokens(mut self, max_tokens: usize) -> Self {
        self.lexer = self.lexer.max_tokens(max_tokens);
        self
    }

    /// Bounds total UTF-8 input bytes before lexing or decoding begins.
    #[must_use]
    pub const fn max_input_bytes(mut self, max_input_bytes: usize) -> Self {
        self.lexer = self.lexer.max_input_bytes(max_input_bytes);
        self
    }

    #[must_use]
    pub const fn lexer_options(self) -> LexerOptions {
        self.lexer
    }

    #[must_use]
    pub const fn trailing_commas_allowed(self) -> bool {
        self.allow_trailing_commas
    }

    #[must_use]
    pub const fn depth_limit(self) -> usize {
        self.max_depth
    }

    #[must_use]
    pub const fn diagnostic_limit(self) -> usize {
        self.max_diagnostics
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self::strict()
    }
}

/// A structural or decoded-string error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseDiagnosticKind {
    Lexical(LexDiagnosticKind),
    ExpectedValue,
    ExpectedObjectKey,
    ExpectedColon,
    ExpectedCommaOrEnd,
    ExpectedArrayEnd,
    ExpectedObjectEnd,
    TrailingCommaNotAllowed,
    ExtraRootValue,
    UnexpectedClosingDelimiter,
    NestingLimitExceeded,
    InvalidUnicodeSurrogate,
    TooManyDiagnostics,
}

impl ParseDiagnosticKind {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Lexical(kind) => kind.code(),
            Self::ExpectedValue => "expected-value",
            Self::ExpectedObjectKey => "expected-object-key",
            Self::ExpectedColon => "expected-colon",
            Self::ExpectedCommaOrEnd => "expected-comma-or-end",
            Self::ExpectedArrayEnd => "expected-array-end",
            Self::ExpectedObjectEnd => "expected-object-end",
            Self::TrailingCommaNotAllowed => "trailing-comma-not-allowed",
            Self::ExtraRootValue => "extra-root-value",
            Self::UnexpectedClosingDelimiter => "unexpected-closing-delimiter",
            Self::NestingLimitExceeded => "nesting-limit-exceeded",
            Self::InvalidUnicodeSurrogate => "invalid-unicode-surrogate",
            Self::TooManyDiagnostics => "too-many-diagnostics",
        }
    }
    #[must_use]
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Lexical(kind) => kind.message(),
            Self::ExpectedValue => "expected a JSON value",
            Self::ExpectedObjectKey => "expected a quoted object key",
            Self::ExpectedColon => "expected `:` after the object key",
            Self::ExpectedCommaOrEnd => "expected a comma or the end of the container",
            Self::ExpectedArrayEnd => "expected `]` to close the array",
            Self::ExpectedObjectEnd => "expected `}` to close the object",
            Self::TrailingCommaNotAllowed => "trailing commas are not allowed in strict JSON",
            Self::ExtraRootValue => "expected exactly one root JSON value",
            Self::UnexpectedClosingDelimiter => "unexpected closing delimiter",
            Self::NestingLimitExceeded => "JSON nesting limit exceeded",
            Self::InvalidUnicodeSurrogate => "invalid UTF-16 surrogate pair in JSON string",
            Self::TooManyDiagnostics => "additional diagnostics were omitted",
        }
    }
}

impl fmt::Display for ParseDiagnosticKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

/// A parser diagnostic with a UTF-8 byte span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ParseDiagnostic {
    pub kind: ParseDiagnosticKind,
    pub span: Span,
}

impl fmt::Display for ParseDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} at {}..{}",
            self.kind, self.span.start, self.span.end
        )
    }
}

impl Error for ParseDiagnostic {}

/// Recovering parse output. It always retains the lossless token stream and
/// returns a root value whenever one could be constructed.
#[derive(Debug, Clone, PartialEq)]
pub struct Parse<'source> {
    pub(crate) lexed: Lexed<'source>,
    value: Option<Value<'source>>,
    has_root_value: bool,
    pub(crate) diagnostics: Vec<ParseDiagnostic>,
    pub(crate) property_spans: Vec<Span>,
    pub(crate) invalid_value_spans: Vec<Span>,
    trailing_comma_spans: Vec<Span>,
}

impl<'source> Parse<'source> {
    #[must_use]
    pub fn source(&self) -> &'source str {
        self.lexed.source()
    }

    #[must_use]
    pub const fn value(&self) -> Option<&Value<'source>> {
        self.value.as_ref()
    }

    #[must_use]
    pub fn into_value(self) -> Option<Value<'source>> {
        self.value
    }

    #[must_use]
    pub const fn lexed(&self) -> &Lexed<'source> {
        &self.lexed
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[ParseDiagnostic] {
        &self.diagnostics
    }

    /// Spans of strings parsed in object-key position, including incomplete
    /// members whose value could not be recovered.
    #[must_use]
    pub fn property_spans(&self) -> &[Span] {
        &self.property_spans
    }

    /// Token spans whose decoded AST value is invalid even if diagnostics were
    /// truncated (currently malformed JSON strings/surrogate pairs).
    #[must_use]
    pub fn invalid_value_spans(&self) -> &[Span] {
        &self.invalid_value_spans
    }

    /// Commas that closed a container, which strict JSON rejects and JSON5 and
    /// JSONC allow. Empty unless the options permitted them.
    #[must_use]
    pub fn trailing_comma_spans(&self) -> &[Span] {
        &self.trailing_comma_spans
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.has_root_value && self.diagnostics.is_empty()
    }
}

/// Parses strict JSON with bounded recovery.
#[must_use]
pub fn parse(source: &str) -> Parse<'_> {
    parse_with(source, ParseOptions::strict())
}

/// Parses JSON or JSONC with explicit options.
#[must_use]
pub fn parse_with(source: &str, options: ParseOptions) -> Parse<'_> {
    run_parse::<AstValues>(source, options)
}

/// Recovers structure, spans, and diagnostics without materialising values.
pub(crate) fn parse_spans_with(source: &str, options: ParseOptions) -> Parse<'_> {
    run_parse::<SpanValues>(source, options)
}

pub(crate) fn parse_semantic_tokens_with<S: SemanticParseSink>(
    source: &str,
    options: ParseOptions,
    make_sink: impl FnOnce(&Lexed<'_>) -> S,
) -> (S, Vec<ParseDiagnostic>) {
    let lexed = lex_with(source, options.lexer);
    let sink = make_sink(&lexed);
    let mut parser = Parser::new(source, &lexed, options, sink);
    parser.parse_document::<SpanValues>();
    parser.finalize_diagnostics();
    (parser.sink, parser.diagnostics)
}

pub(crate) trait SemanticParseSink {
    fn record_property(&mut self, token_index: usize, token: LexToken);
    fn record_invalid_value(&mut self, token_index: usize, span: Span);
    fn record_trailing_comma(&mut self, span: Span);
}

struct ParseLists {
    property_spans: Vec<Span>,
    property_hint: usize,
    invalid_value_spans: Vec<Span>,
    trailing_comma_spans: Vec<Span>,
}

impl SemanticParseSink for ParseLists {
    #[inline]
    fn record_property(&mut self, _token_index: usize, token: LexToken) {
        if self.property_spans.is_empty() && self.property_hint > 0 {
            self.property_spans.reserve(self.property_hint);
        }
        self.property_spans.push(token.span);
    }

    #[inline]
    fn record_invalid_value(&mut self, _token_index: usize, span: Span) {
        self.invalid_value_spans.push(span);
    }

    #[inline]
    fn record_trailing_comma(&mut self, span: Span) {
        self.trailing_comma_spans.push(span);
    }
}

/// Value mode that keeps every recovered AST node.
struct AstValues;

/// Value mode that keeps only each recovered value's span.
///
/// Semantic highlighting needs property and invalid-value spans plus
/// diagnostics, so it reuses the exact parser control flow with value
/// construction compiled out.
struct SpanValues;

/// Compile-time switch that decides whether recovered values are built.
trait ValueMode<'source>: Sized {
    type Output;

    /// Whether this mode keeps the AST that [`Self::from_value`] was handed.
    const MATERIALIZES: bool;

    fn from_value(value: Value<'source>) -> Self::Output;

    fn from_span(span: Span) -> Self::Output;

    fn array(elements: Vec<Value<'source>>, span: Span) -> Self::Output;

    fn object(members: Vec<Member<'source>>, span: Span) -> Self::Output;

    fn span(output: &Self::Output) -> Span;

    /// Returns the materialised value; only called when [`Self::MATERIALIZES`].
    fn into_value(output: Self::Output) -> Option<Value<'source>>;
}

impl<'source> ValueMode<'source> for AstValues {
    type Output = Value<'source>;
    const MATERIALIZES: bool = true;

    #[inline]
    fn from_value(value: Value<'source>) -> Self::Output {
        value
    }

    #[inline]
    fn from_span(_span: Span) -> Self::Output {
        unreachable!("the AST value mode always materialises values")
    }

    #[inline]
    fn array(elements: Vec<Value<'source>>, span: Span) -> Self::Output {
        Value::Array(Array::new(elements, span))
    }

    #[inline]
    fn object(members: Vec<Member<'source>>, span: Span) -> Self::Output {
        Value::Object(Object::new(members, span))
    }

    #[inline]
    fn span(output: &Self::Output) -> Span {
        output.span()
    }

    #[inline]
    fn into_value(output: Self::Output) -> Option<Value<'source>> {
        Some(output)
    }
}

impl<'source> ValueMode<'source> for SpanValues {
    type Output = Span;
    const MATERIALIZES: bool = false;

    #[inline]
    fn from_value(value: Value<'source>) -> Self::Output {
        value.span()
    }

    #[inline]
    fn from_span(span: Span) -> Self::Output {
        span
    }

    #[inline]
    fn array(_elements: Vec<Value<'source>>, span: Span) -> Self::Output {
        span
    }

    #[inline]
    fn object(_members: Vec<Member<'source>>, span: Span) -> Self::Output {
        span
    }

    #[inline]
    fn span(output: &Self::Output) -> Span {
        *output
    }

    #[inline]
    fn into_value(_output: Self::Output) -> Option<Value<'source>> {
        None
    }
}

fn run_parse<'source, M: ValueMode<'source>>(
    source: &'source str,
    options: ParseOptions,
) -> Parse<'source> {
    let lexed = lex_with(source, options.lexer);
    let lists = ParseLists {
        property_spans: Vec::new(),
        property_hint: if lexed.tokens().len() >= 32 {
            lexed.tokens().len() / 8
        } else {
            0
        },
        invalid_value_spans: Vec::new(),
        trailing_comma_spans: Vec::new(),
    };
    let mut parser = Parser::new(source, &lexed, options, lists);
    let (has_root_value, value) = parser.parse_document::<M>();
    parser.finalize_diagnostics();
    let diagnostics = parser.diagnostics;
    let property_spans = parser.sink.property_spans;
    let invalid_value_spans = parser.sink.invalid_value_spans;
    let trailing_comma_spans = parser.sink.trailing_comma_spans;
    Parse {
        lexed,
        value,
        has_root_value,
        diagnostics,
        property_spans,
        invalid_value_spans,
        trailing_comma_spans,
    }
}

struct Parser<'source, 'tokens, S> {
    source: &'source str,
    tokens: &'tokens [LexToken],
    cursor: usize,
    options: ParseOptions,
    diagnostics: Vec<ParseDiagnostic>,
    diagnostics_truncated: bool,
    truncation_offset: Option<usize>,
    sink: S,
}

impl<'source, 'tokens, S: SemanticParseSink> Parser<'source, 'tokens, S> {
    fn new(
        source: &'source str,
        lexed: &'tokens Lexed<'source>,
        options: ParseOptions,
        sink: S,
    ) -> Self {
        let mut parser = Self {
            source,
            tokens: lexed.tokens(),
            cursor: 0,
            options,
            diagnostics: Vec::new(),
            diagnostics_truncated: false,
            truncation_offset: None,
            sink,
        };
        parser.skip_trivia();
        for diagnostic in lexed.diagnostics() {
            if diagnostic.kind == LexDiagnosticKind::TooManyDiagnostics {
                parser.note_truncation(diagnostic.span.start);
                continue;
            }
            parser.problem(
                ParseDiagnosticKind::Lexical(diagnostic.kind),
                diagnostic.span,
            );
        }
        parser
    }

    fn parse_document<M: ValueMode<'source>>(&mut self) -> (bool, Option<Value<'source>>) {
        let mut saw_token = false;
        let (has_root, value) = loop {
            let Some(token) = self.peek() else {
                if !saw_token {
                    self.problem_at_cursor(ParseDiagnosticKind::ExpectedValue);
                }
                return (false, None);
            };
            saw_token = true;
            let before = self.cursor;
            if let Some(value) = self.parse_value::<M>(0) {
                break (true, M::into_value(value));
            }
            if self.cursor == before {
                self.problem(ParseDiagnosticKind::UnexpectedClosingDelimiter, token.span);
                self.bump();
            }
        };

        while let Some(token) = self.peek() {
            if matches!(
                token.kind,
                SyntaxKind::RightBrace | SyntaxKind::RightBracket
            ) {
                self.problem(ParseDiagnosticKind::UnexpectedClosingDelimiter, token.span);
                self.bump();
            } else {
                if token.kind.can_start_value() {
                    self.problem(ParseDiagnosticKind::ExtraRootValue, token.span);
                }
                let before = self.cursor;
                self.parse_value::<M>(0);
                if self.cursor == before {
                    self.bump();
                }
            }
        }
        (has_root, value)
    }

    #[inline]
    fn parse_value<M: ValueMode<'source>>(&mut self, depth: usize) -> Option<M::Output> {
        let Some(token) = self.peek() else {
            self.problem_at_cursor(ParseDiagnosticKind::ExpectedValue);
            return None;
        };
        match token.kind {
            SyntaxKind::LeftBrace => {
                if depth >= self.options.max_depth {
                    self.problem(ParseDiagnosticKind::NestingLimitExceeded, token.span);
                    self.skip_container();
                    None
                } else {
                    Some(self.parse_object::<M>(depth + 1))
                }
            }
            SyntaxKind::LeftBracket => {
                if depth >= self.options.max_depth {
                    self.problem(ParseDiagnosticKind::NestingLimitExceeded, token.span);
                    self.skip_container();
                    None
                } else {
                    Some(self.parse_array::<M>(depth + 1))
                }
            }
            SyntaxKind::String => {
                let token_index = self.cursor;
                self.bump();
                Some(if M::MATERIALIZES {
                    let string = self.string_value(token, token_index);
                    M::from_value(Value::String(string))
                } else {
                    if token.has_error() || token.flags.contains(TokenFlags::HAS_ESCAPE) {
                        self.validate_string_token(token, token_index);
                    }
                    M::from_span(token.span)
                })
            }
            SyntaxKind::Number => {
                self.bump();
                Some(if M::MATERIALIZES {
                    M::from_value(Value::Number(Number::new(
                        &self.source[token.span.range()],
                        token.span.start,
                        !token.has_error(),
                    )))
                } else {
                    M::from_span(token.span)
                })
            }
            SyntaxKind::True | SyntaxKind::False => {
                self.bump();
                let boolean = token.kind == SyntaxKind::True;
                Some(if M::MATERIALIZES {
                    M::from_value(Value::Boolean(Boolean::new(boolean, token.span)))
                } else {
                    M::from_span(token.span)
                })
            }
            SyntaxKind::Null => {
                self.bump();
                Some(if M::MATERIALIZES {
                    M::from_value(Value::Null(Null::new(token.span)))
                } else {
                    M::from_span(token.span)
                })
            }
            SyntaxKind::RightBrace | SyntaxKind::RightBracket => {
                self.problem(
                    ParseDiagnosticKind::ExpectedValue,
                    Span::new(token.span.start, token.span.start),
                );
                None
            }
            _ => {
                self.problem(ParseDiagnosticKind::ExpectedValue, token.span);
                self.bump();
                None
            }
        }
    }

    fn parse_array<M: ValueMode<'source>>(&mut self, depth: usize) -> M::Output {
        let open = self.bump().expect("parse_array starts at `[` token");
        let mut elements = Vec::new();
        let mut has_elements = false;
        let mut end = open.span.end;
        let mut after_comma = false;

        loop {
            let Some(token) = self.peek() else {
                self.problem_at_cursor(ParseDiagnosticKind::ExpectedArrayEnd);
                break;
            };
            if token.kind == SyntaxKind::RightBracket {
                let close = self.bump().expect("current token exists");
                if after_comma && has_elements {
                    if self.options.allow_trailing_commas {
                        self.sink
                            .record_trailing_comma(Span::new(end.saturating_sub(1), end));
                    } else {
                        self.problem(
                            ParseDiagnosticKind::TrailingCommaNotAllowed,
                            Span::new(end.saturating_sub(1), end),
                        );
                    }
                }
                end = close.span.end;
                break;
            }
            if token.kind == SyntaxKind::RightBrace {
                self.problem(ParseDiagnosticKind::ExpectedArrayEnd, token.span);
                end = self.bump().expect("current token exists").span.end;
                break;
            }
            if token.kind == SyntaxKind::Comma {
                self.problem(ParseDiagnosticKind::ExpectedValue, token.span);
                end = self.bump().expect("current token exists").span.end;
                after_comma = true;
                continue;
            }

            let before = self.cursor;
            if let Some(value) = self.parse_value::<M>(depth) {
                end = M::span(&value).end;
                has_elements = true;
                if M::MATERIALIZES {
                    let elem = M::into_value(value).expect("materialised array element");
                    if elements.is_empty()
                        && self
                            .peek()
                            .is_some_and(|next| next.kind == SyntaxKind::RightBracket)
                    {
                        elements.reserve_exact(1);
                    }
                    elements.push(elem);
                }
            }
            if self.cursor == before {
                // A mismatched closer belongs to the parent; do not swallow it.
                break;
            }
            after_comma = false;

            loop {
                let Some(next) = self.peek() else {
                    self.problem_at_cursor(ParseDiagnosticKind::ExpectedArrayEnd);
                    return M::array(elements, Span::new(open.span.start, end));
                };
                match next.kind {
                    SyntaxKind::Comma => {
                        end = self.bump().expect("current token exists").span.end;
                        after_comma = true;
                        break;
                    }
                    SyntaxKind::RightBracket => break,
                    SyntaxKind::RightBrace => {
                        self.problem(ParseDiagnosticKind::ExpectedArrayEnd, next.span);
                        end = self.bump().expect("current token exists").span.end;
                        return M::array(elements, Span::new(open.span.start, end));
                    }
                    kind if kind.can_start_value() => {
                        self.problem(
                            ParseDiagnosticKind::ExpectedCommaOrEnd,
                            Span::new(next.span.start, next.span.start),
                        );
                        break;
                    }
                    _ => {
                        self.problem(ParseDiagnosticKind::ExpectedCommaOrEnd, next.span);
                        end = self.bump().expect("current token exists").span.end;
                    }
                }
            }
        }

        let span = Span::new(open.span.start, end);
        M::array(elements, span)
    }

    fn parse_object<M: ValueMode<'source>>(&mut self, depth: usize) -> M::Output {
        let open = self.bump().expect("parse_object starts at `{` token");
        let mut members = Vec::new();
        let mut has_members = false;
        let mut end = open.span.end;
        let mut after_comma = false;

        loop {
            let Some(token) = self.peek() else {
                self.problem_at_cursor(ParseDiagnosticKind::ExpectedObjectEnd);
                break;
            };
            if token.kind == SyntaxKind::RightBrace {
                let close = self.bump().expect("current token exists");
                if after_comma && has_members {
                    if self.options.allow_trailing_commas {
                        self.sink
                            .record_trailing_comma(Span::new(end.saturating_sub(1), end));
                    } else {
                        self.problem(
                            ParseDiagnosticKind::TrailingCommaNotAllowed,
                            Span::new(end.saturating_sub(1), end),
                        );
                    }
                }
                end = close.span.end;
                break;
            }
            if token.kind == SyntaxKind::RightBracket {
                self.problem(ParseDiagnosticKind::ExpectedObjectEnd, token.span);
                end = self.bump().expect("current token exists").span.end;
                break;
            }
            if token.kind == SyntaxKind::Comma {
                self.problem(ParseDiagnosticKind::ExpectedObjectKey, token.span);
                end = self.bump().expect("current token exists").span.end;
                after_comma = true;
                continue;
            }
            let bare_key = self.options.json5_enabled()
                && matches!(
                    token.kind,
                    SyntaxKind::Identifier
                        | SyntaxKind::True
                        | SyntaxKind::False
                        | SyntaxKind::Null
                        | SyntaxKind::Number
                );
            if token.kind != SyntaxKind::String && !bare_key {
                self.problem(ParseDiagnosticKind::ExpectedObjectKey, token.span);
                if let Some(recovered_end) = self.recover_to_member() {
                    end = recovered_end.max(end);
                }
                after_comma = false;
                continue;
            }

            let key_index = self.cursor;
            let key_token = self.bump().expect("current token exists");
            self.sink.record_property(key_index, key_token);
            let key = if M::MATERIALIZES {
                Some(if key_token.kind == SyntaxKind::String {
                    self.string_value(key_token, key_index)
                } else {
                    StringValue::new_invalid(
                        &self.source[key_token.span.range()],
                        key_token.span.start,
                    )
                })
            } else {
                if key_token.kind == SyntaxKind::String
                    && (key_token.has_error() || key_token.flags.contains(TokenFlags::HAS_ESCAPE))
                {
                    self.validate_string_token(key_token, key_index);
                }
                None
            };
            end = key_token.span.end;
            let has_colon = if let Some(colon) = self.consume(SyntaxKind::Colon) {
                end = colon.span.end.max(end);
                true
            } else {
                self.problem_at_cursor(ParseDiagnosticKind::ExpectedColon);
                false
            };

            if !has_colon
                && self.peek().is_some_and(|next| {
                    next.kind == SyntaxKind::String
                        && self.next_significant_kind() == Some(SyntaxKind::Colon)
                })
            {
                self.problem_at_cursor(ParseDiagnosticKind::ExpectedValue);
                continue;
            }

            // Treat a comma after `key:` as the member separator as well as a
            // missing-value anchor. Consuming it inside `parse_value` would
            // make the following valid member look like it lacked a comma.
            if self
                .peek()
                .is_some_and(|next| next.kind == SyntaxKind::Comma)
            {
                let comma = self.bump().expect("current token exists");
                self.problem(ParseDiagnosticKind::ExpectedValue, comma.span);
                end = comma.span.end;
                after_comma = true;
                continue;
            }

            let before = self.cursor;
            if let Some(value) = self.parse_value::<M>(depth) {
                end = M::span(&value).end;
                has_members = true;
                if M::MATERIALIZES {
                    let value = M::into_value(value).expect("materialised member value");
                    members.push(Member::new(key.expect("materialised member key"), value));
                }
            }
            if self.cursor == before {
                // A closer can terminate the object after a missing value.
                if !matches!(
                    self.peek().map(|current| current.kind),
                    Some(SyntaxKind::RightBrace | SyntaxKind::RightBracket)
                ) {
                    self.bump();
                }
            }
            after_comma = false;

            loop {
                let Some(next) = self.peek() else {
                    self.problem_at_cursor(ParseDiagnosticKind::ExpectedObjectEnd);
                    return M::object(members, Span::new(open.span.start, end));
                };
                match next.kind {
                    SyntaxKind::Comma => {
                        end = self.bump().expect("current token exists").span.end;
                        after_comma = true;
                        break;
                    }
                    SyntaxKind::RightBrace => break,
                    SyntaxKind::RightBracket => {
                        self.problem(ParseDiagnosticKind::ExpectedObjectEnd, next.span);
                        end = self.bump().expect("current token exists").span.end;
                        return M::object(members, Span::new(open.span.start, end));
                    }
                    SyntaxKind::String => {
                        self.problem(
                            ParseDiagnosticKind::ExpectedCommaOrEnd,
                            Span::new(next.span.start, next.span.start),
                        );
                        break;
                    }
                    _ => {
                        self.problem(ParseDiagnosticKind::ExpectedCommaOrEnd, next.span);
                        end = self.bump().expect("current token exists").span.end;
                    }
                }
            }
        }

        let span = Span::new(open.span.start, end);
        M::object(members, span)
    }

    fn validate_string_token(&mut self, token: LexToken, token_index: usize) {
        let raw = &self.source[token.span.range()];
        let json5 = self.options.lexer.json5_enabled();
        let result = if !token.has_error() {
            debug_assert!(raw.len() >= 2);
            validate_clean_escaped_surrogates(&raw[1..raw.len() - 1], token.span.start, json5)
        } else {
            validate_string(raw, token.span.start, json5)
        };
        match result {
            Ok(()) => {}
            Err(DecodeError::Invalid) => {
                self.sink.record_invalid_value(token_index, token.span);
            }
            Err(DecodeError::Surrogate(span)) => {
                self.sink.record_invalid_value(token_index, token.span);
                self.problem(ParseDiagnosticKind::InvalidUnicodeSurrogate, span);
            }
        }
    }

    fn string_value(&mut self, token: LexToken, token_index: usize) -> StringValue<'source> {
        let raw = &self.source[token.span.range()];
        // The lexer already proved that an unflagged string is quoted,
        // terminated, and free of escapes and control bytes: decoding it is
        // just the inner slice. Escaped clean strings skip header/control checks;
        // malformed strings go through the full recovering decoder.
        if !token.has_error() {
            if token.flags.contains(TokenFlags::HAS_ESCAPE) {
                debug_assert!(raw.len() >= 2);
                match decode_clean_escaped_string(
                    &raw[1..raw.len() - 1],
                    token.span.start,
                    self.options.lexer.json5_enabled(),
                ) {
                    Ok(value) => StringValue::new_owned(raw, value, token.span.start),
                    Err(DecodeError::Invalid) => {
                        self.sink.record_invalid_value(token_index, token.span);
                        StringValue::new_invalid(raw, token.span.start)
                    }
                    Err(DecodeError::Surrogate(span)) => {
                        self.sink.record_invalid_value(token_index, token.span);
                        self.problem(ParseDiagnosticKind::InvalidUnicodeSurrogate, span);
                        StringValue::new_invalid(raw, token.span.start)
                    }
                }
            } else {
                debug_assert!(raw.len() >= 2);
                debug_assert_eq!(raw.as_bytes()[0], raw.as_bytes()[raw.len() - 1]);
                StringValue::new_unescaped(raw, token.span.start)
            }
        } else {
            match decode_string(raw, token.span.start, self.options.lexer.json5_enabled()) {
                Ok(Cow::Borrowed(_)) => StringValue::new_unescaped(raw, token.span.start),
                Ok(Cow::Owned(value)) => StringValue::new_owned(raw, value, token.span.start),
                Err(DecodeError::Invalid) => {
                    self.sink.record_invalid_value(token_index, token.span);
                    StringValue::new_invalid(raw, token.span.start)
                }
                Err(DecodeError::Surrogate(span)) => {
                    self.sink.record_invalid_value(token_index, token.span);
                    self.problem(ParseDiagnosticKind::InvalidUnicodeSurrogate, span);
                    StringValue::new_invalid(raw, token.span.start)
                }
            }
        }
    }

    fn recover_to_member(&mut self) -> Option<usize> {
        let mut nesting = 0_usize;
        let mut last_end = None;
        loop {
            let Some(token) = self.peek() else {
                return last_end;
            };
            match token.kind {
                SyntaxKind::Comma if nesting == 0 => {
                    if let Some(bumped) = self.bump() {
                        last_end = Some(bumped.span.end);
                    }
                    return last_end;
                }
                SyntaxKind::RightBrace | SyntaxKind::RightBracket if nesting == 0 => {
                    return last_end;
                }
                SyntaxKind::String | SyntaxKind::Identifier
                    if nesting == 0 && self.next_significant_kind() == Some(SyntaxKind::Colon) =>
                {
                    return last_end;
                }
                SyntaxKind::LeftBrace | SyntaxKind::LeftBracket => {
                    nesting += 1;
                    if let Some(bumped) = self.bump() {
                        last_end = Some(bumped.span.end);
                    }
                }
                SyntaxKind::RightBrace | SyntaxKind::RightBracket => {
                    nesting = nesting.saturating_sub(1);
                    if let Some(bumped) = self.bump() {
                        last_end = Some(bumped.span.end);
                    }
                }
                _ => {
                    if let Some(bumped) = self.bump() {
                        last_end = Some(bumped.span.end);
                    }
                }
            }
        }
    }

    fn skip_container(&mut self) {
        let mut balance = 0_usize;
        loop {
            let Some(token) = self.peek() else {
                return;
            };
            match token.kind {
                SyntaxKind::LeftBrace | SyntaxKind::LeftBracket => balance += 1,
                SyntaxKind::RightBrace | SyntaxKind::RightBracket => {
                    balance = balance.saturating_sub(1);
                }
                _ => {}
            }
            self.bump();
            if balance == 0 {
                return;
            }
        }
    }

    #[inline(always)]
    fn skip_trivia(&mut self) {
        while let Some(token) = self.tokens.get(self.cursor) {
            if !token.kind.is_trivia() {
                break;
            }
            self.cursor += 1;
        }
    }

    #[inline(always)]
    fn peek(&self) -> Option<LexToken> {
        self.tokens.get(self.cursor).copied()
    }

    #[inline(always)]
    fn bump(&mut self) -> Option<LexToken> {
        let token = self.peek()?;
        self.cursor += 1;
        self.skip_trivia();
        Some(token)
    }

    #[inline(always)]
    fn consume(&mut self, kind: SyntaxKind) -> Option<LexToken> {
        if self.peek().is_some_and(|token| token.kind == kind) {
            self.bump()
        } else {
            None
        }
    }

    fn next_significant_kind(&self) -> Option<SyntaxKind> {
        self.tokens[self.cursor.saturating_add(1)..]
            .iter()
            .find(|token| !token.kind.is_trivia())
            .map(|token| token.kind)
    }

    fn problem_at_cursor(&mut self, kind: ParseDiagnosticKind) {
        let offset = self
            .peek()
            .map_or(self.source.len(), |token| token.span.start);
        self.problem(kind, Span::new(offset, offset));
    }

    fn problem(&mut self, kind: ParseDiagnosticKind, span: Span) {
        let collection_limit = self
            .options
            .max_diagnostics
            .saturating_mul(2)
            .saturating_add(2);
        if self.diagnostics.len() < collection_limit {
            self.diagnostics.push(ParseDiagnostic { kind, span });
        } else {
            self.note_truncation(span.start);
        }
    }

    fn note_truncation(&mut self, offset: usize) {
        self.diagnostics_truncated = true;
        self.truncation_offset = Some(
            self.truncation_offset
                .map_or(offset, |current| current.min(offset)),
        );
    }

    fn finalize_diagnostics(&mut self) {
        self.diagnostics.sort_by_key(|diagnostic| {
            (
                diagnostic.span.start,
                diagnostic_priority(diagnostic.kind),
                diagnostic.span.end,
                diagnostic.kind.code(),
            )
        });
        self.diagnostics
            .dedup_by(|right, left| right.kind == left.kind && right.span == left.span);
        let omitted_at = self
            .diagnostics
            .get(self.options.max_diagnostics)
            .map(|diagnostic| diagnostic.span.start);
        if self.diagnostics.len() > self.options.max_diagnostics {
            self.diagnostics.truncate(self.options.max_diagnostics);
            if let Some(offset) = omitted_at {
                self.note_truncation(offset);
            }
        }
        if self.diagnostics_truncated {
            let offset = match (omitted_at, self.truncation_offset) {
                (Some(left), Some(right)) => left.min(right),
                (Some(offset), None) | (None, Some(offset)) => offset,
                (None, None) => self.source.len(),
            };
            self.diagnostics.push(ParseDiagnostic {
                kind: ParseDiagnosticKind::TooManyDiagnostics,
                span: Span::new(offset, offset),
            });
        }
    }
}

const fn diagnostic_priority(kind: ParseDiagnosticKind) -> u8 {
    match kind {
        ParseDiagnosticKind::Lexical(_) | ParseDiagnosticKind::InvalidUnicodeSurrogate => 0,
        ParseDiagnosticKind::TooManyDiagnostics => 2,
        _ => 1,
    }
}

enum DecodeError {
    Invalid,
    Surrogate(Span),
}

trait StringSink {
    fn push_str(&mut self, text: &str);
    fn push(&mut self, ch: char);
}

impl StringSink for String {
    #[inline(always)]
    fn push_str(&mut self, text: &str) {
        String::push_str(self, text);
    }

    #[inline(always)]
    fn push(&mut self, ch: char) {
        String::push(self, ch);
    }
}

struct DiscardSink;

impl StringSink for DiscardSink {
    #[inline(always)]
    fn push_str(&mut self, _text: &str) {}

    #[inline(always)]
    fn push(&mut self, _ch: char) {}
}

fn check_string_header(raw: &str, json5: bool) -> Result<&str, DecodeError> {
    if raw.len() < 2 {
        return Err(DecodeError::Invalid);
    }
    let quote = raw.as_bytes()[0];
    if !matches!(quote, b'"' | b'\'') || raw.as_bytes()[raw.len() - 1] != quote {
        return Err(DecodeError::Invalid);
    }
    if quote == b'\'' && !json5 {
        return Err(DecodeError::Invalid);
    }
    Ok(&raw[1..raw.len() - 1])
}

fn validate_string(raw: &str, absolute_start: usize, json5: bool) -> Result<(), DecodeError> {
    let inner = check_string_header(raw, json5)?;
    if !inner.as_bytes().contains(&b'\\') {
        if inner.bytes().any(|byte| byte <= 0x1f) {
            return Err(DecodeError::Invalid);
        }
        return Ok(());
    }
    let mut sink = DiscardSink;
    decode_escapes_impl::<DiscardSink, true>(inner, absolute_start, json5, &mut sink)
}

/// Validates UTF-16 surrogate pairs in a clean lexed string (`!token.has_error()`).
///
/// The lexer already guaranteed quotes, termination, absence of unescaped C0
/// controls, and escape syntax, so we jump directly from `\` to `\`.
fn validate_clean_escaped_surrogates(
    inner: &str,
    absolute_start: usize,
    json5: bool,
) -> Result<(), DecodeError> {
    let bytes = inner.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        cursor = crate::lexer::find_backslash(bytes, cursor);
        if cursor >= bytes.len() {
            break;
        }
        let escape_start = cursor;
        cursor += 1;
        let Some(&escaped) = bytes.get(cursor) else {
            return Err(DecodeError::Invalid);
        };
        cursor += 1;
        match escaped {
            b'u' if json5 && bytes.get(cursor) == Some(&b'{') => {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor] != b'}' {
                    cursor += 1;
                }
                if cursor < bytes.len() {
                    cursor += 1;
                }
            }
            b'u' => {
                let Some(first) = read_hex_quad(bytes, cursor) else {
                    return Err(DecodeError::Invalid);
                };
                cursor += 4;
                if (0xd800..=0xdbff).contains(&first) {
                    if bytes.get(cursor) != Some(&b'\\') || bytes.get(cursor + 1) != Some(&b'u') {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + cursor,
                        )));
                    }
                    let Some(second) = read_hex_quad(bytes, cursor + 2) else {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + (cursor + 2).min(bytes.len()),
                        )));
                    };
                    if !(0xdc00..=0xdfff).contains(&second) {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + (cursor + 6).min(bytes.len()),
                        )));
                    }
                    cursor += 6;
                } else if (0xdc00..=0xdfff).contains(&first) {
                    return Err(DecodeError::Surrogate(Span::new(
                        absolute_start + 1 + escape_start,
                        absolute_start + 1 + cursor,
                    )));
                }
            }
            b'x' if json5 => cursor = (cursor + 2).min(bytes.len()),
            b'\r' if json5 && bytes.get(cursor) == Some(&b'\n') => cursor += 1,
            _ => {}
        }
    }
    Ok(())
}

fn decode_clean_escaped_string(
    inner: &str,
    absolute_start: usize,
    json5: bool,
) -> Result<String, DecodeError> {
    let mut output = String::with_capacity(inner.len());
    decode_escapes_impl::<String, false>(inner, absolute_start, json5, &mut output)?;
    Ok(output)
}

fn decode_string<'source>(
    raw: &'source str,
    absolute_start: usize,
    json5: bool,
) -> Result<Cow<'source, str>, DecodeError> {
    let inner = check_string_header(raw, json5)?;
    if !inner.as_bytes().contains(&b'\\') {
        if inner.bytes().any(|byte| byte <= 0x1f) {
            return Err(DecodeError::Invalid);
        }
        return Ok(Cow::Borrowed(inner));
    }

    let mut output = String::with_capacity(inner.len());
    decode_escapes_impl::<String, true>(inner, absolute_start, json5, &mut output)?;
    Ok(Cow::Owned(output))
}

fn decode_escapes_impl<S: StringSink, const CHECK_CONTROLS: bool>(
    inner: &str,
    absolute_start: usize,
    json5: bool,
    output: &mut S,
) -> Result<(), DecodeError> {
    let bytes = inner.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        // Copy the run before the next backslash in one go. Both ends are ASCII
        // boundaries, so the slice is valid UTF-8 even with multi-byte content.
        let run_start = cursor;
        if CHECK_CONTROLS {
            while cursor < bytes.len() && bytes[cursor] != b'\\' {
                if bytes[cursor] <= 0x1f {
                    return Err(DecodeError::Invalid);
                }
                cursor += 1;
            }
        } else {
            cursor = crate::lexer::find_backslash(bytes, cursor);
        }
        if cursor > run_start {
            output.push_str(&inner[run_start..cursor]);
        }
        if cursor == bytes.len() {
            break;
        }

        let escape_start = cursor;
        cursor += 1;
        let Some(&escaped) = bytes.get(cursor) else {
            return Err(DecodeError::Invalid);
        };
        cursor += 1;
        match escaped {
            b'"' => output.push('"'),
            b'\\' => output.push('\\'),
            b'/' => output.push('/'),
            b'\'' if json5 => output.push('\''),
            b'b' => output.push('\u{0008}'),
            b'f' => output.push('\u{000c}'),
            b'n' => output.push('\n'),
            b'r' => output.push('\r'),
            b't' => output.push('\t'),
            b'v' if json5 => output.push('\u{000b}'),
            b'0' if json5 => {
                // `\0` followed by a decimal digit is not a JSON5 escape.
                if bytes.get(cursor).is_some_and(|byte| byte.is_ascii_digit()) {
                    return Err(DecodeError::Invalid);
                }
                output.push('\u{0000}');
            }
            b'x' if json5 => {
                let Some(high) = bytes.get(cursor).and_then(|byte| hex_value(*byte)) else {
                    return Err(DecodeError::Invalid);
                };
                let Some(low) = bytes.get(cursor + 1).and_then(|byte| hex_value(*byte)) else {
                    return Err(DecodeError::Invalid);
                };
                cursor += 2;
                output.push(
                    char::from_u32(u32::from(high) * 16 + u32::from(low))
                        .ok_or(DecodeError::Invalid)?,
                );
            }
            b'\n' if json5 => {}
            b'\r' if json5 => {
                if bytes.get(cursor) == Some(&b'\n') {
                    cursor += 1;
                }
            }
            b'u' if json5 && bytes.get(cursor) == Some(&b'{') => {
                cursor += 1;
                let digits_start = cursor;
                let mut scalar = 0_u32;
                while let Some(&byte) = bytes.get(cursor) {
                    let Some(digit) = hex_value(byte) else {
                        break;
                    };
                    scalar = scalar
                        .checked_mul(16)
                        .and_then(|value| value.checked_add(u32::from(digit)))
                        .ok_or(DecodeError::Invalid)?;
                    cursor += 1;
                }
                let digits = cursor - digits_start;
                if digits == 0
                    || digits > 6
                    || bytes.get(cursor) != Some(&b'}')
                    || scalar > 0x10_ffff
                    || (0xd800..=0xdfff).contains(&scalar)
                {
                    return Err(DecodeError::Invalid);
                }
                cursor += 1;
                output.push(char::from_u32(scalar).ok_or(DecodeError::Invalid)?);
            }
            b'u' => {
                let Some(first) = read_hex_quad(bytes, cursor) else {
                    return Err(DecodeError::Invalid);
                };
                cursor += 4;
                let scalar = if (0xd800..=0xdbff).contains(&first) {
                    if bytes.get(cursor) != Some(&b'\\') || bytes.get(cursor + 1) != Some(&b'u') {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + cursor,
                        )));
                    }
                    let Some(second) = read_hex_quad(bytes, cursor + 2) else {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + (cursor + 2).min(bytes.len()),
                        )));
                    };
                    if !(0xdc00..=0xdfff).contains(&second) {
                        return Err(DecodeError::Surrogate(Span::new(
                            absolute_start + 1 + escape_start,
                            absolute_start + 1 + (cursor + 6).min(bytes.len()),
                        )));
                    }
                    cursor += 6;
                    0x1_0000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00)
                } else if (0xdc00..=0xdfff).contains(&first) {
                    return Err(DecodeError::Surrogate(Span::new(
                        absolute_start + 1 + escape_start,
                        absolute_start + 1 + cursor,
                    )));
                } else {
                    u32::from(first)
                };
                output.push(char::from_u32(scalar).ok_or(DecodeError::Invalid)?);
            }
            _ => return Err(DecodeError::Invalid),
        }
    }
    Ok(())
}

const HEX_LUT: [u8; 256] = {
    let mut table = [0xff_u8; 256];
    let mut b = 0usize;
    while b < 256 {
        table[b] = match b as u8 {
            b'0'..=b'9' => (b as u8) - b'0',
            b'a'..=b'f' => (b as u8) - b'a' + 10,
            b'A'..=b'F' => (b as u8) - b'A' + 10,
            _ => 0xff,
        };
        b += 1;
    }
    table
};

#[inline]
fn read_hex_quad(bytes: &[u8], start: usize) -> Option<u16> {
    let digits = bytes.get(start..start.checked_add(4)?)?;
    let d0 = HEX_LUT[digits[0] as usize];
    let d1 = HEX_LUT[digits[1] as usize];
    let d2 = HEX_LUT[digits[2] as usize];
    let d3 = HEX_LUT[digits[3] as usize];
    if (d0 | d1 | d2 | d3) & 0xf0 != 0 {
        return None;
    }
    Some((u16::from(d0) << 12) | (u16::from(d1) << 8) | (u16::from(d2) << 4) | u16::from(d3))
}

#[inline]
const fn hex_value(byte: u8) -> Option<u8> {
    let val = HEX_LUT[byte as usize];
    if val == 0xff { None } else { Some(val) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(source: &str) -> Vec<&'static str> {
        parse(source)
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.kind.code())
            .collect()
    }

    #[test]
    fn json5_decodes_single_quoted_strings_keys_and_extended_escapes() {
        let parsed = parse_with(
            r#"{'k': 'it\'s', "braced": "\u{1F600}", "hex": "\x41", "line": "a\
b"}"#,
            ParseOptions::json5(),
        );
        assert!(parsed.is_valid(), "{:?}", parsed.diagnostics());
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert_eq!(object.get("k").and_then(Value::as_str), Some("it's"));
        assert_eq!(object.get("braced").and_then(Value::as_str), Some("😀"));
        assert_eq!(object.get("hex").and_then(Value::as_str), Some("A"));
        assert_eq!(object.get("line").and_then(Value::as_str), Some("ab"));
        assert_eq!(
            parse_with("'abc'", ParseOptions::json5())
                .value()
                .and_then(Value::as_str),
            Some("abc")
        );
        // Strict JSON still rejects the single-quoted form.
        assert!(!parse_with("'abc'", ParseOptions::strict()).is_valid());
        // `\0` is only valid when no decimal digit follows it.
        assert_eq!(
            parse_with("\"\\0\"", ParseOptions::json5())
                .value()
                .and_then(Value::as_str),
            Some("\0"),
            "{:?}",
            parse_with("\"\\0\"", ParseOptions::json5()).diagnostics()
        );
        for source in ["\"\\01\"", "'\\01'", "\"a\\02b\""] {
            assert!(
                !parse_with(source, ParseOptions::json5()).is_valid(),
                "{source} must be rejected"
            );
        }
    }

    #[test]
    fn parses_nested_values_and_decodes_strings() {
        let parsed = parse(r#"{"city":"Москва","emoji":"\uD83D\uDE00","n":-1.2e3}"#);
        assert!(parsed.is_valid(), "{:?}", parsed.diagnostics());
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert_eq!(object.get("city").and_then(Value::as_str), Some("Москва"));
        assert_eq!(object.get("emoji").and_then(Value::as_str), Some("😀"));
        assert_eq!(
            object
                .get("n")
                .and_then(Value::as_number)
                .and_then(|number| number.as_f64().ok()),
            Some(-1200.0)
        );
    }

    #[test]
    fn validates_structure_that_is_lexically_clean() {
        for (source, expected) in [
            ("[1 2]", "expected-comma-or-end"),
            (r#"{"a" 1}"#, "expected-colon"),
            (r#"{"a":}"#, "expected-value"),
            ("true false", "extra-root-value"),
            ("[1", "expected-array-end"),
        ] {
            assert!(
                codes(source).contains(&expected),
                "{source}: {:?}",
                codes(source)
            );
        }
    }

    #[test]
    fn strict_and_jsonc_options_differ_explicitly() {
        let source = "{/*c*/\"x\":1,}";
        assert!(parse(source).has_errors());
        assert!(parse_with(source, ParseOptions::jsonc()).is_valid());
        let strict_comments = parse_with(
            source,
            ParseOptions::strict()
                .allow_comments(true)
                .allow_trailing_commas(false),
        );
        assert_eq!(
            strict_comments.diagnostics()[0].kind,
            ParseDiagnosticKind::TrailingCommaNotAllowed
        );
    }

    #[test]
    fn reports_lone_surrogates_but_accepts_pairs() {
        assert!(parse(r#""\uD83D\uDE00""#).is_valid());
        assert!(codes(r#""\uD83D""#).contains(&"invalid-unicode-surrogate"));
        assert!(codes(r#""\uDE00""#).contains(&"invalid-unicode-surrogate"));
    }

    #[test]
    fn depth_and_diagnostic_limits_are_bounded() {
        let deep = "[[[[[[0]]]]]]";
        let parsed = parse_with(deep, ParseOptions::strict().max_depth(3));
        assert!(codes(deep).is_empty());
        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind == ParseDiagnosticKind::NestingLimitExceeded)
        );

        let noisy = parse_with(
            "[,,:,,] trailing",
            ParseOptions::strict().max_diagnostics(2),
        );
        assert!(noisy.diagnostics().len() <= 3);
        assert_eq!(
            noisy.diagnostics().last().unwrap().kind,
            ParseDiagnosticKind::TooManyDiagnostics
        );
    }

    #[test]
    fn duplicate_keys_and_source_spans_are_preserved() {
        let source = r#"{"x":1,"x":2}"#;
        let parsed = parse(source);
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert_eq!(object.get_all("x").count(), 2);
        assert_eq!(object.span().slice(source), Some(source));
    }

    #[test]
    fn recovery_keeps_a_root_after_leading_garbage() {
        let parsed = parse("@ {\"a\":1}");
        assert!(parsed.value().and_then(Value::as_object).is_some());
        assert!(
            parsed
                .diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.kind != ParseDiagnosticKind::ExtraRootValue)
        );
    }

    #[test]
    fn missing_member_value_does_not_lose_its_separator() {
        let parsed = parse(r#"{"a":,"b":2}"#);
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert!(object.get("b").is_some());
        assert!(
            !parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind == ParseDiagnosticKind::ExpectedCommaOrEnd })
        );
    }

    #[test]
    fn mismatched_root_closer_has_a_single_specific_diagnostic() {
        let parsed = parse("[}");
        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind == ParseDiagnosticKind::ExpectedArrayEnd })
        );
        assert!(
            !parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind == ParseDiagnosticKind::ExtraRootValue })
        );
    }

    #[test]
    fn diagnostics_are_source_ordered_before_truncation() {
        let parsed = parse_with("[, @]", ParseOptions::strict().max_diagnostics(1));
        assert_eq!(parsed.diagnostics()[0].span.start, 1);
        assert_eq!(
            parsed.diagnostics().last().unwrap().kind,
            ParseDiagnosticKind::TooManyDiagnostics
        );
    }

    #[test]
    fn malformed_numbers_cannot_be_converted_as_valid_ast_values() {
        for source in ["01", "1.", "1.e2", "-"] {
            let parsed = parse(source);
            let number = parsed.value().and_then(Value::as_number).unwrap();
            assert!(!number.is_valid(), "{source}");
            assert_eq!(
                number.as_f64(),
                Err(crate::NumberError::InvalidJsonNumber),
                "{source}"
            );
        }
    }

    #[test]
    fn truncation_keeps_the_earliest_omitted_position_and_specific_error() {
        let parsed = parse_with("[01,02]", ParseOptions::strict().max_diagnostics(1));
        assert_eq!(parsed.diagnostics().last().unwrap().span, Span::new(5, 5));

        let parsed = parse_with("@", ParseOptions::strict().max_diagnostics(1));
        assert_eq!(
            parsed.diagnostics()[0].kind,
            ParseDiagnosticKind::Lexical(LexDiagnosticKind::UnexpectedCharacter)
        );
    }

    #[test]
    fn hard_depth_ceiling_is_enforced_at_its_boundary() {
        let source = format!(
            "{}0{}",
            "[".repeat(MAX_SUPPORTED_DEPTH + 1),
            "]".repeat(MAX_SUPPORTED_DEPTH + 1)
        );
        let parsed = parse_with(&source, ParseOptions::strict().max_depth(usize::MAX));
        assert_eq!(parsed.lexed().source(), source);
        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind == ParseDiagnosticKind::NestingLimitExceeded })
        );
    }

    #[test]
    fn recovery_does_not_hoist_nested_invalid_keys() {
        let parsed = parse(r#"{"a":1,{"b":2},"tail":999}"#);
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert!(object.get("b").is_none());
        assert!(object.get("tail").is_some());
    }

    #[test]
    fn mismatched_child_closer_preserves_parent_siblings() {
        let parsed = parse(r#"{"a":[1,2},"tail":999}"#);
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert!(object.get("a").is_some());
        assert!(object.get("tail").is_some());
    }

    #[test]
    fn obvious_member_after_missing_colon_is_not_used_as_a_value() {
        let parsed = parse(r#"{"a" "b":2,"tail":999}"#);
        let object = parsed.value().and_then(Value::as_object).unwrap();
        assert!(object.get("a").is_none());
        assert!(object.get("b").is_some());
        assert!(object.get("tail").is_some());
    }

    #[test]
    fn non_values_after_root_do_not_get_extra_root_diagnostics() {
        let parsed = parse("1,2");
        assert_eq!(
            parsed
                .diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.kind == ParseDiagnosticKind::ExtraRootValue)
                .count(),
            1
        );
    }

    #[test]
    fn object_recovery_span_excludes_trailing_trivia_and_comments() {
        use crate::syntax::{SyntaxElement, SyntaxTree};

        let strict = parse_with("{ 123 ,   ", ParseOptions::strict());
        let strict_obj = strict.value().and_then(Value::as_object).unwrap();
        assert_eq!(strict_obj.span(), Span::new(0, 7));

        let jsonc_src = "{ 123 , /* tail */";
        let jsonc = parse_with(jsonc_src, ParseOptions::jsonc());
        let jsonc_obj = jsonc.value().and_then(Value::as_object).unwrap();
        assert_eq!(jsonc_obj.span(), Span::new(0, 7));

        let tree = SyntaxTree::from_parse(jsonc);
        assert!(tree.root().elements().iter().any(|element| {
            matches!(
                element,
                SyntaxElement::Token(token)
                    if tree.token(*token).unwrap().text(jsonc_src) == Some("/* tail */")
            )
        }));
    }
}
