//! Host adapters for JSON, JSONC, JSON5, and JSON Lines.

use std::borrow::Cow;

use crate::{
    LexToken, LexerOptions, Parse, ParseOptions, SemanticKind, SyntaxKind, TokenFlags, lex_with,
    parser::parse_spans_with, tokenize_with,
};
use themoretheless_tokenizer_core::{
    Capabilities, DialectDescriptor, DialectId, HostAnalysisOptions, HostDiagnostic, HostError,
    HostLanguage, HostSpan, HostToken, HostTokenization, LanguageDescriptor, LanguageId, Severity,
    Span, language_descriptor,
};

pub const LANGUAGE_ID: LanguageId = LanguageId::JSON;

// ─── JSON / JSONC ────────────────────────────────────────────────────────────

/// Host adapter for strict JSON and JSONC.
#[derive(Debug, Default, Clone, Copy)]
pub struct JsonHost;

static JSON_DIALECTS: &[DialectDescriptor] = &[
    DialectDescriptor {
        id: DialectId::STRICT,
        display_name: "Strict JSON",
        aliases: &[],
    },
    DialectDescriptor {
        id: DialectId::JSONC,
        display_name: "JSONC",
        aliases: &["json-with-comments"],
    },
];

pub static DESCRIPTOR: LanguageDescriptor = LanguageDescriptor {
    language: LANGUAGE_ID,
    display_name: "JSON",
    dialects: JSON_DIALECTS,
    default_dialect: DialectId::STRICT,
    aliases: &[],
    extensions: &[".json", ".jsonc"],
    mime_types: &["application/json", "application/jsonc"],
    capabilities: Capabilities::JSON_FULL,
    engine_version: env!("CARGO_PKG_VERSION"),
};

pub static ENGINE: JsonHost = JsonHost;

fn bounded_lexer_options(base: LexerOptions, opts: &HostAnalysisOptions) -> LexerOptions {
    base.max_tokens(opts.limits.max_tokens)
        .max_diagnostics(opts.limits.max_diagnostics)
        .max_input_bytes(opts.limits.max_input_bytes)
}

fn bounded_parse_options(base: ParseOptions, opts: &HostAnalysisOptions) -> ParseOptions {
    base.max_tokens(opts.limits.max_tokens)
        .max_diagnostics(opts.limits.max_diagnostics)
        .max_depth(opts.limits.max_depth)
        .max_input_bytes(opts.limits.max_input_bytes)
}

impl HostLanguage for JsonHost {
    fn descriptor(&self) -> &'static LanguageDescriptor {
        &DESCRIPTOR
    }

    fn lex(&self, source: &str, opts: &HostAnalysisOptions) -> Result<HostTokenization, HostError> {
        let dialect = self.check_entry(source, opts)?;
        let base = match dialect {
            DialectId::JSONC => LexerOptions::jsonc(),
            _ => LexerOptions::strict(),
        };
        let result = lex_with(source, bounded_lexer_options(base, opts));
        let mut tokens = Vec::with_capacity(result.tokens().len());
        for token in result.tokens() {
            tokens.push(HostToken {
                kind: Cow::Borrowed(syntax_kind_str(token.kind)),
                span: token.span.into(),
                error: token.has_error(),
            });
        }
        let diagnostics = result
            .diagnostics()
            .iter()
            .map(|diagnostic| HostDiagnostic {
                code: Cow::Borrowed(diagnostic.kind.code()),
                message: Cow::Borrowed(diagnostic.kind.message()),
                span: diagnostic.span.into(),
                severity: Severity::Error,
            })
            .collect();
        Ok(HostTokenization {
            tokens,
            diagnostics,
            valid: !result.has_errors(),
        })
    }

    fn semantic_tokens(
        &self,
        source: &str,
        opts: &HostAnalysisOptions,
    ) -> Result<HostTokenization, HostError> {
        let dialect = self.check_entry(source, opts)?;
        let base = match dialect {
            DialectId::JSONC => ParseOptions::jsonc(),
            _ => ParseOptions::strict(),
        };
        let result = tokenize_with(source, bounded_parse_options(base, opts));
        let mut tokens = Vec::with_capacity(result.tokens.len());
        for token in &result.tokens {
            tokens.push(HostToken {
                kind: Cow::Borrowed(semantic_kind_str(token.kind)),
                span: token.span.into(),
                error: matches!(token.kind, SemanticKind::Invalid),
            });
        }
        let diagnostics = result
            .diagnostics
            .iter()
            .map(|diagnostic| HostDiagnostic {
                code: Cow::Borrowed(diagnostic.kind.code()),
                message: Cow::Borrowed(diagnostic.kind.message()),
                span: diagnostic.span.into(),
                severity: Severity::Error,
            })
            .collect();
        Ok(HostTokenization {
            tokens,
            diagnostics,
            valid: result.is_valid(),
        })
    }
}

const fn syntax_kind_str(kind: SyntaxKind) -> &'static str {
    match kind {
        SyntaxKind::Whitespace => "whitespace",
        SyntaxKind::Bom => "bom",
        SyntaxKind::LineComment => "line-comment",
        SyntaxKind::BlockComment => "block-comment",
        SyntaxKind::LeftBrace => "left-brace",
        SyntaxKind::RightBrace => "right-brace",
        SyntaxKind::LeftBracket => "left-bracket",
        SyntaxKind::RightBracket => "right-bracket",
        SyntaxKind::Comma => "comma",
        SyntaxKind::Colon => "colon",
        SyntaxKind::String => "string",
        SyntaxKind::Identifier => "identifier",
        SyntaxKind::Number => "number",
        SyntaxKind::True => "true",
        SyntaxKind::False => "false",
        SyntaxKind::Null => "null",
        SyntaxKind::Error => "error",
    }
}

const fn semantic_kind_str(kind: SemanticKind) -> &'static str {
    match kind {
        SemanticKind::Property => "property",
        SemanticKind::String => "string",
        SemanticKind::Number => "number",
        SemanticKind::Boolean => "boolean",
        SemanticKind::Null => "null",
        SemanticKind::Punctuation => "punctuation",
        SemanticKind::Comment => "comment",
        SemanticKind::Whitespace => "whitespace",
        SemanticKind::Invalid => "invalid",
    }
}

// ─── Shared JSON5 / JSONL Helpers ────────────────────────────────────────────

#[inline]
fn shift(span: Span, offset: usize) -> Span {
    Span::new(span.start + offset, span.end + offset)
}

fn host_kind(
    source: &str,
    token: &LexToken,
    is_key: bool,
    is_trailing: bool,
    semantic: bool,
) -> &'static str {
    if token.kind == SyntaxKind::Comma && is_trailing {
        return "trailing-comma";
    }
    if is_key {
        if semantic {
            return "property";
        }
        return match token.kind {
            SyntaxKind::String if token.flags.contains(TokenFlags::SINGLE_QUOTED) => {
                "single-quoted-key"
            }
            SyntaxKind::String => "quoted-key",
            SyntaxKind::Identifier => "unquoted-key",
            SyntaxKind::Number => "numeric-key",
            _ => "keyword-key",
        };
    }
    match token.kind {
        SyntaxKind::Whitespace => "whitespace",
        SyntaxKind::Bom => "byte-order-mark",
        SyntaxKind::LineComment => "line-comment",
        SyntaxKind::BlockComment => "block-comment",
        SyntaxKind::LeftBrace => "left-brace",
        SyntaxKind::RightBrace => "right-brace",
        SyntaxKind::LeftBracket => "left-bracket",
        SyntaxKind::RightBracket => "right-bracket",
        SyntaxKind::Comma => "comma",
        SyntaxKind::Colon => "colon",
        SyntaxKind::Identifier => "identifier",
        SyntaxKind::String if token.flags.contains(TokenFlags::SINGLE_QUOTED) => {
            "single-quoted-string"
        }
        SyntaxKind::String => "string",
        SyntaxKind::Number if token.flags.contains(TokenFlags::HEX_NUMBER) => "hex-number",
        SyntaxKind::Number => {
            let text = token.text(source).unwrap_or("");
            if text.ends_with("Infinity") {
                "infinity"
            } else if text.ends_with("NaN") {
                "nan"
            } else {
                "number"
            }
        }
        SyntaxKind::True => "true",
        SyntaxKind::False => "false",
        SyntaxKind::Null => "null",
        SyntaxKind::Error => "error",
    }
}

fn push_parse(parsed: &Parse<'_>, offset: usize, tokens: &mut Vec<HostToken>, semantic: bool) {
    let source = parsed.source();
    let keys = parsed.property_spans();
    let mut key_cursor = 0;
    let trailing = parsed.trailing_comma_spans();
    let mut trailing_cursor = 0;
    for token in parsed.lexed().tokens() {
        while keys
            .get(key_cursor)
            .is_some_and(|span| span.end <= token.span.start)
        {
            key_cursor += 1;
        }
        while trailing
            .get(trailing_cursor)
            .is_some_and(|span| span.end <= token.span.start)
        {
            trailing_cursor += 1;
        }
        let is_key = keys.get(key_cursor).copied() == Some(token.span);
        let is_trailing = trailing.get(trailing_cursor).copied() == Some(token.span);
        let error = token.has_error();
        tokens.push(HostToken {
            kind: Cow::Borrowed(if error {
                "error"
            } else {
                host_kind(source, token, is_key, is_trailing, semantic)
            }),
            span: HostSpan::from(shift(token.span, offset)),
            error,
        });
    }
}

fn push_diagnostics(parsed: &Parse<'_>, offset: usize, out: &mut Vec<HostDiagnostic>) {
    for diagnostic in parsed.diagnostics() {
        out.push(HostDiagnostic {
            code: Cow::Borrowed(diagnostic.kind.code()),
            message: Cow::Borrowed(diagnostic.kind.message()),
            span: HostSpan::from(shift(diagnostic.span, offset)),
            severity: Severity::Error,
        });
    }
}

// ─── JSON5 ───────────────────────────────────────────────────────────────────

/// Host adapter for JSON5.
#[derive(Debug, Default, Clone, Copy)]
pub struct Json5Host;

pub static JSON5_ENGINE: Json5Host = Json5Host;

pub static JSON5_DESCRIPTOR: LanguageDescriptor = language_descriptor(
    LanguageId::JSON5,
    "JSON5",
    &[],
    &[".json5"],
    &["application/json5"],
    env!("CARGO_PKG_VERSION"),
    Capabilities::LEX
        .union(Capabilities::PARSE)
        .union(Capabilities::SEMANTIC)
        .union(Capabilities::VALIDATE),
);

fn json5_tokenization(
    source: &str,
    semantic: bool,
    opts: &HostAnalysisOptions,
) -> HostTokenization {
    let parsed = parse_spans_with(source, bounded_parse_options(ParseOptions::json5(), opts));
    let mut tokens = Vec::with_capacity(parsed.lexed().tokens().len());
    push_parse(&parsed, 0, &mut tokens, semantic);
    let mut diagnostics = Vec::with_capacity(parsed.diagnostics().len());
    push_diagnostics(&parsed, 0, &mut diagnostics);
    HostTokenization {
        tokens,
        diagnostics,
        valid: parsed.is_valid(),
    }
}

impl HostLanguage for Json5Host {
    fn descriptor(&self) -> &'static LanguageDescriptor {
        &JSON5_DESCRIPTOR
    }

    fn lex(&self, source: &str, opts: &HostAnalysisOptions) -> Result<HostTokenization, HostError> {
        let _ = self.check_entry(source, opts)?;
        Ok(json5_tokenization(source, false, opts))
    }

    fn semantic_tokens(
        &self,
        source: &str,
        opts: &HostAnalysisOptions,
    ) -> Result<HostTokenization, HostError> {
        let _ = self.check_entry(source, opts)?;
        Ok(json5_tokenization(source, true, opts))
    }

    fn diagnose(
        &self,
        source: &str,
        opts: &HostAnalysisOptions,
    ) -> Result<Vec<HostDiagnostic>, HostError> {
        let _ = self.check_entry(source, opts)?;
        let parsed = parse_spans_with(source, bounded_parse_options(ParseOptions::json5(), opts));
        let mut diagnostics = Vec::with_capacity(parsed.diagnostics().len());
        push_diagnostics(&parsed, 0, &mut diagnostics);
        Ok(diagnostics)
    }
}

// ─── JSONL ───────────────────────────────────────────────────────────────────

/// Host adapter for JSON Lines.
#[derive(Debug, Default, Clone, Copy)]
pub struct JsonlHost;

pub static JSONL_ENGINE: JsonlHost = JsonlHost;

pub static JSONL_DESCRIPTOR: LanguageDescriptor = language_descriptor(
    LanguageId::JSONL,
    "JSON Lines",
    &["ndjson"],
    &[".jsonl", ".ndjson"],
    &["application/jsonl", "application/x-ndjson"],
    env!("CARGO_PKG_VERSION"),
    Capabilities::LEX
        .union(Capabilities::PARSE)
        .union(Capabilities::SEMANTIC)
        .union(Capabilities::VALIDATE),
);

fn jsonl_diagnostics(document: &crate::Jsonl<'_>) -> Vec<HostDiagnostic> {
    let mut diagnostics = Vec::with_capacity(document.diagnostics().len());
    // `Jsonl::diagnostics` already carries every record diagnostic in document
    // coordinates, plus document-level limit markers; use it as the single
    // source of truth instead of re-emitting per-record messages.
    for diagnostic in document.diagnostics() {
        diagnostics.push(HostDiagnostic {
            code: Cow::Borrowed(diagnostic.kind.code()),
            message: Cow::Borrowed(diagnostic.kind.message()),
            span: HostSpan::from(diagnostic.span),
            severity: Severity::Error,
        });
    }

    diagnostics
}

fn jsonl_tokenization(
    source: &str,
    semantic: bool,
    opts: &HostAnalysisOptions,
) -> HostTokenization {
    let document = crate::jsonl::parse_host_records(
        source,
        bounded_parse_options(ParseOptions::strict(), opts),
    );
    let records = document.records();
    let breaks = document.line_breaks();
    let est_tokens: usize = records
        .iter()
        .map(|r| r.parsed().lexed().tokens().len())
        .sum::<usize>()
        .saturating_add(breaks.len())
        // Never reserve more than the output budget before truncation; a
        // token-dense document would otherwise allocate its full token vector
        // just to cut it down afterwards.
        .min(opts.limits.max_tokens.saturating_add(1));
    let mut tokens = Vec::with_capacity(est_tokens);
    let diagnostics = jsonl_diagnostics(&document);

    // Merge monotonic `records` and `line_breaks` in single linear order without sorting.
    let mut rec_idx = 0usize;
    let mut brk_idx = 0usize;
    while rec_idx < records.len() || brk_idx < breaks.len() {
        let take_break = match (records.get(rec_idx), breaks.get(brk_idx)) {
            (Some(rec), Some(brk)) => brk.start <= rec.span.start,
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => break,
        };
        if take_break {
            tokens.push(HostToken {
                kind: Cow::Borrowed("record-break"),
                span: HostSpan::from(breaks[brk_idx]),
                error: false,
            });
            brk_idx += 1;
        } else {
            let record = &records[rec_idx];
            push_parse(record.parsed(), record.span.start, &mut tokens, semantic);
            rec_idx += 1;
        }
    }

    // The record loop can stop early or skip records once the diagnostic budget
    // is spent, which leaves holes in the stream; the lossless contract wants
    // every byte covered, so each hole becomes one `error` token.
    let mut cursor = 0_usize;
    let mut holey = false;
    for token in &tokens {
        if token.span.start > cursor {
            holey = true;
            break;
        }
        cursor = cursor.max(token.span.end);
    }
    if holey {
        let mut covered: Vec<HostToken> = Vec::with_capacity(tokens.len() + 1);
        let mut fill_cursor = 0_usize;
        for token in tokens.drain(..) {
            if token.span.start > fill_cursor {
                covered.push(HostToken {
                    kind: Cow::Borrowed("error"),
                    span: HostSpan {
                        start: fill_cursor,
                        end: token.span.start,
                    },
                    error: true,
                });
            }
            fill_cursor = fill_cursor.max(token.span.end);
            covered.push(token);
        }
        if fill_cursor < source.len() {
            covered.push(HostToken {
                kind: Cow::Borrowed("error"),
                span: HostSpan {
                    start: fill_cursor,
                    end: source.len(),
                },
                error: true,
            });
        }
        tokens = covered;
    } else if cursor < source.len() {
        holey = true;
        tokens.push(HostToken {
            kind: Cow::Borrowed("error"),
            span: HostSpan {
                start: cursor,
                end: source.len(),
            },
            error: true,
        });
    }

    // A lexer limit inside a record covers the rest of that line. Extend
    // that single marker to include all unparsed records in the document.
    let token_limit = opts.limits.max_tokens;
    let truncated = tokens.len() > token_limit;
    if truncated {
        tokens.truncate(token_limit + 1);
        tokens[token_limit].span.end = source.len();
    }

    HostTokenization {
        tokens,
        diagnostics,
        valid: document.is_valid() && !truncated && !holey,
    }
}

impl HostLanguage for JsonlHost {
    fn descriptor(&self) -> &'static LanguageDescriptor {
        &JSONL_DESCRIPTOR
    }

    fn lex(&self, source: &str, opts: &HostAnalysisOptions) -> Result<HostTokenization, HostError> {
        let _ = self.check_entry(source, opts)?;
        Ok(jsonl_tokenization(source, false, opts))
    }

    fn semantic_tokens(
        &self,
        source: &str,
        opts: &HostAnalysisOptions,
    ) -> Result<HostTokenization, HostError> {
        let _ = self.check_entry(source, opts)?;
        Ok(jsonl_tokenization(source, true, opts))
    }

    fn diagnose(
        &self,
        source: &str,
        opts: &HostAnalysisOptions,
    ) -> Result<Vec<HostDiagnostic>, HostError> {
        let _ = self.check_entry(source, opts)?;
        let document = crate::jsonl::parse_host_records(
            source,
            bounded_parse_options(ParseOptions::strict(), opts),
        );
        Ok(jsonl_diagnostics(&document))
    }
}

#[cfg(test)]
mod host_limit_tests {
    use super::*;
    use themoretheless_tokenizer_core::InputLimits;
    use themoretheless_tokenizer_core::verify_lossless_spans;

    #[test]
    fn empty_jsonl_is_invalid_with_a_diagnostic() {
        for (budget, code) in [(0, "too-many-diagnostics"), (1, "expected-value")] {
            let opts = HostAnalysisOptions::default()
                .with_limits(InputLimits::default().max_diagnostics(budget));
            let errors = JSONL_ENGINE.diagnose("", &opts).unwrap();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].code, code);
            assert_eq!(errors[0].span.start, 0);
            assert_eq!(errors[0].span.end, 0);
            for analysis in [
                JSONL_ENGINE.lex("", &opts).unwrap(),
                JSONL_ENGINE.semantic_tokens("", &opts).unwrap(),
            ] {
                assert!(!analysis.valid);
                assert!(analysis.tokens.is_empty());
                assert_eq!(analysis.diagnostics, errors);
            }
        }
    }
    #[test]
    fn jsonl_diagnosis_uses_strict_records_and_document_offsets() {
        let opts = HostAnalysisOptions::default();
        for (source, valid) in [("1\r\n2\n", true), ("1\r\n{'a':1}\n", false)] {
            let diagnostics = JSONL_ENGINE.diagnose(source, &opts).unwrap();
            assert_eq!(diagnostics.is_empty(), valid);
            assert!(diagnostics.iter().all(|d| d.span.start >= 3));
            assert_eq!(
                diagnostics,
                JSONL_ENGINE
                    .semantic_tokens(source, &opts)
                    .unwrap()
                    .diagnostics
            );
        }
    }

    #[test]
    fn jsonl_token_budget_bounds_retained_storage_and_marks_one_tail() {
        let source = "[0,1,2]\r\n".repeat(500);
        for budget in [0, 1, 7, 8, 9, 16, 47] {
            let opts = HostAnalysisOptions::default()
                .with_limits(InputLimits::default().max_tokens(budget));
            let result = JSONL_ENGINE.lex(&source, &opts).unwrap();
            assert!(!result.valid);
            assert_eq!(result.tokens.len(), budget + 1);
            assert!(result.tokens.capacity() <= (budget + 1).max(4) * 2);
            let tail = result.tokens.last().unwrap();
            assert!(tail.error);
            assert_eq!(tail.span.end, source.len());
            assert_eq!(tail.span.start, budget + budget / 8);
            assert_eq!(
                result
                    .diagnostics
                    .iter()
                    .filter(|d| d.code == "token-limit-exceeded")
                    .count(),
                1
            );
            assert_eq!(
                JSONL_ENGINE.diagnose(&source, &opts).unwrap(),
                result.diagnostics
            );
        }
    }

    #[test]
    fn host_honours_token_diagnostic_and_depth_limits() {
        let opts = HostAnalysisOptions {
            limits: InputLimits::conservative()
                .max_tokens(2)
                .max_diagnostics(1)
                .max_depth(1),
            ..HostAnalysisOptions::default()
        };

        let lexed = ENGINE.lex("[1,2,3,4,5,6]", &opts).unwrap();
        assert!(
            lexed.tokens.len() <= 3,
            "token cap leaked: {}",
            lexed.tokens.len()
        );
        assert!(
            lexed
                .diagnostics
                .iter()
                .any(|d| d.code == "token-limit-exceeded")
        );

        let nested = format!("{}0{}", "[".repeat(10), "]".repeat(10));
        let semantic = ENGINE.semantic_tokens(&nested, &opts).unwrap();
        assert!(!semantic.valid);
        assert!(
            semantic
                .diagnostics
                .iter()
                .any(|d| d.code == "nesting-limit-exceeded"),
            "expected nesting-limit, got {:?}",
            semantic
                .diagnostics
                .iter()
                .map(|d| d.code.as_ref())
                .collect::<Vec<_>>()
        );

        let json5 = JSON5_ENGINE.semantic_tokens(&nested, &opts).unwrap();
        assert!(!json5.valid);
        assert!(
            json5
                .diagnostics
                .iter()
                .any(|d| d.code == "nesting-limit-exceeded")
        );

        let mut jsonl_opts = opts.clone();
        jsonl_opts.limits.max_diagnostics = 16;
        let jsonl = JSONL_ENGINE.lex(&"\n".repeat(100), &jsonl_opts).unwrap();
        assert!(jsonl.tokens.len() <= 3, "{}", jsonl.tokens.len());
        assert!(jsonl.diagnostics.len() <= 17, "{}", jsonl.diagnostics.len());
        assert!(!jsonl.valid);
        assert!(
            jsonl
                .diagnostics
                .iter()
                .any(|d| d.code == "token-limit-exceeded")
        );
    }

    #[test]
    fn a_capped_stream_reports_the_limit_once() {
        use themoretheless_tokenizer_core::TokenLayer;
        let opts = HostAnalysisOptions {
            limits: InputLimits::conservative().max_tokens(2),
            ..HostAnalysisOptions::default()
        };
        for engine in [&ENGINE as &dyn HostLanguage, &JSON5_ENGINE] {
            let result = engine
                .tokenize_layer("[1,2,3,4,5,6]", &opts, TokenLayer::Syntax)
                .unwrap();
            assert!(result.tokens.len() <= 3, "{}", result.tokens.len());
            let cover = result.tokens.last().expect("cover");
            assert_eq!(cover.kind.as_ref(), "error");
            assert!(cover.error, "the cover token must be flagged as an error");
            assert_eq!(
                result
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.code == "token-limit-exceeded")
                    .count(),
                1,
                "{:?}",
                result
                    .diagnostics
                    .iter()
                    .map(|d| d.code.as_ref())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn jsonl_host_covers_every_byte_under_a_tight_budget() {
        for (label, source, limits) in [
            (
                "line budget",
                "\n".repeat(100),
                InputLimits::conservative()
                    .max_tokens(2)
                    .max_diagnostics(16),
            ),
            (
                "dropped records",
                "{\n".repeat(60),
                InputLimits::conservative()
                    .max_tokens(64)
                    .max_diagnostics(2),
            ),
            (
                "zero tokens",
                "1\n2\n3\n".repeat(12),
                InputLimits::conservative().max_tokens(0),
            ),
            (
                // The truncated line itself starts with a multi-byte
                // character, so the marker must round up past it.
                "multi-byte line after the budget",
                "1\n\u{e9}x\n".to_string(),
                InputLimits::conservative().max_tokens(1).max_diagnostics(4),
            ),
        ] {
            let opts = HostAnalysisOptions {
                limits,
                ..HostAnalysisOptions::default()
            };
            let lexed = JSONL_ENGINE.lex(&source, &opts).unwrap();
            for diagnostic in &lexed.diagnostics {
                let span = Span::new(diagnostic.span.start, diagnostic.span.end);
                assert!(
                    span.is_valid_for(&source),
                    "{label}: diagnostic {diagnostic:?} splits a character in {source:?}"
                );
            }
            let spans: Vec<Span> = lexed
                .tokens
                .iter()
                .map(|token| Span::new(token.span.start, token.span.end))
                .collect();
            let violation = verify_lossless_spans(&source, spans.clone()).err();
            assert_eq!(
                violation.map(|failure| format!("{failure:?}")),
                None,
                "{label}: {spans:?}"
            );
        }
    }
}
