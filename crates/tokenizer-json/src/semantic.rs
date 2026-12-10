//! Parser-aware semantic tokens for syntax highlighting.

use themoretheless_tokenizer_core::Span;

use super::{Lexed, Parse, ParseDiagnostic, ParseOptions, SyntaxKind};
use crate::parser::parse_spans_with;

/// A high-level highlighting category derived from syntax and parser context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SemanticKind {
    Property,
    String,
    Number,
    Boolean,
    Null,
    Punctuation,
    Comment,
    Whitespace,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SemanticToken {
    pub kind: SemanticKind,
    pub span: Span,
}

impl SemanticToken {
    #[must_use]
    pub fn text(self, source: &str) -> Option<&str> {
        self.span.slice(source)
    }
}

/// Parser-aware, lossless highlighting output.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticTokenization {
    pub tokens: Vec<SemanticToken>,
    pub diagnostics: Vec<ParseDiagnostic>,
}

impl SemanticTokenization {
    #[must_use]
    pub fn tokens(&self) -> &[SemanticToken] {
        &self.tokens
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[ParseDiagnostic] {
        &self.diagnostics
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.diagnostics.is_empty()
    }
}

/// Tokenizes strict JSON using structural parser context.
#[must_use]
pub fn tokenize(source: &str) -> SemanticTokenization {
    tokenize_with(source, ParseOptions::strict())
}

/// Tokenizes JSON/JSONC using structural parser context and explicit limits.
///
/// Highlighting needs the parser's property and invalid-value spans and its
/// diagnostics, not the AST, so the span-only parse mode skips value
/// construction without changing the recovery path.
#[must_use]
pub fn tokenize_with(source: &str, options: ParseOptions) -> SemanticTokenization {
    let parsed = parse_spans_with(source, options);
    build_semantic_tokens(
        &parsed.lexed,
        &parsed.property_spans,
        &parsed.invalid_value_spans,
        parsed.diagnostics,
    )
}

/// Builds semantic tokens from an existing parse without reparsing.
#[must_use]
pub fn semantic_tokens(parsed: &Parse<'_>) -> SemanticTokenization {
    build_semantic_tokens(
        parsed.lexed(),
        parsed.property_spans(),
        parsed.invalid_value_spans(),
        parsed.diagnostics().to_vec(),
    )
}

fn build_semantic_tokens(
    lexed: &Lexed<'_>,
    property_spans: &[Span],
    invalid_value_spans: &[Span],
    diagnostics: Vec<ParseDiagnostic>,
) -> SemanticTokenization {
    let lex_tokens = lexed.tokens();
    let mut property_cursor = 0;
    let mut tokens = Vec::with_capacity(lex_tokens.len());

    let lexical_diagnostics = lexed.diagnostics();
    if lexical_diagnostics.is_empty() && invalid_value_spans.is_empty() {
        for token in lex_tokens {
            while property_spans
                .get(property_cursor)
                .is_some_and(|span| span.end <= token.span.start)
            {
                property_cursor += 1;
            }
            let kind = if token.has_error() {
                SemanticKind::Invalid
            } else {
                classify_token(
                    token.kind,
                    property_spans.get(property_cursor).copied(),
                    token.span,
                )
            };
            tokens.push(SemanticToken {
                kind,
                span: token.span,
            });
        }
        return SemanticTokenization {
            tokens,
            diagnostics,
        };
    }

    let mut invalid_value_cursor = 0;
    let mut diagnostic_cursor = 0;
    for token in lex_tokens {
        while property_spans
            .get(property_cursor)
            .is_some_and(|span| span.end <= token.span.start)
        {
            property_cursor += 1;
        }
        while invalid_value_spans
            .get(invalid_value_cursor)
            .is_some_and(|span| span.end <= token.span.start)
        {
            invalid_value_cursor += 1;
        }
        while lexical_diagnostics
            .get(diagnostic_cursor)
            .is_some_and(|diagnostic| diagnostic.span.end <= token.span.start)
        {
            diagnostic_cursor += 1;
        }
        let lexically_invalid = token.has_error()
            || lexical_diagnostics[diagnostic_cursor..]
                .iter()
                .take_while(|diagnostic| diagnostic.span.start < token.span.end)
                .any(|diagnostic| {
                    diagnostic.span.start < token.span.end
                        && token.span.start < diagnostic.span.end
                        && !matches!(
                            token.kind,
                            SyntaxKind::LineComment | SyntaxKind::BlockComment | SyntaxKind::Bom
                        )
                });
        let decoded_string_invalid =
            invalid_value_spans.get(invalid_value_cursor).copied() == Some(token.span);
        let kind = if lexically_invalid || decoded_string_invalid {
            SemanticKind::Invalid
        } else {
            classify_token(
                token.kind,
                property_spans.get(property_cursor).copied(),
                token.span,
            )
        };
        tokens.push(SemanticToken {
            kind,
            span: token.span,
        });
    }

    SemanticTokenization {
        tokens,
        diagnostics,
    }
}

#[inline(always)]
fn classify_token(kind: SyntaxKind, next_property: Option<Span>, span: Span) -> SemanticKind {
    match kind {
        SyntaxKind::Whitespace | SyntaxKind::Bom => SemanticKind::Whitespace,
        SyntaxKind::LineComment | SyntaxKind::BlockComment => SemanticKind::Comment,
        kind if kind.is_punctuation() => SemanticKind::Punctuation,
        kind if next_property == Some(span)
            && matches!(kind, SyntaxKind::String | SyntaxKind::Identifier) =>
        {
            SemanticKind::Property
        }
        SyntaxKind::String => SemanticKind::String,
        SyntaxKind::Number => SemanticKind::Number,
        SyntaxKind::True | SyntaxKind::False => SemanticKind::Boolean,
        SyntaxKind::Null => SemanticKind::Null,
        SyntaxKind::Identifier | SyntaxKind::Error | _ => SemanticKind::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn significant(source: &str) -> Vec<(SemanticKind, &str)> {
        tokenize(source)
            .tokens
            .into_iter()
            .filter(|token| {
                !matches!(
                    token.kind,
                    SemanticKind::Whitespace | SemanticKind::Punctuation
                )
            })
            .map(|token| (token.kind, token.text(source).unwrap()))
            .collect()
    }

    #[test]
    fn properties_come_from_object_structure_not_colon_lookahead() {
        assert_eq!(
            significant(r#"{"x":1}"#),
            vec![
                (SemanticKind::Property, "\"x\""),
                (SemanticKind::Number, "1")
            ]
        );
        assert_eq!(
            significant(r#"["x":1]"#),
            vec![(SemanticKind::String, "\"x\""), (SemanticKind::Number, "1")]
        );
    }

    #[test]
    fn semantic_tokens_are_lossless_and_include_comments() {
        let source = "{/* hello */\"ok\":true}";
        let result = tokenize_with(source, ParseOptions::jsonc());
        let rebuilt: String = result
            .tokens
            .iter()
            .map(|token| token.text(source).unwrap())
            .collect();
        assert_eq!(rebuilt, source);
        assert!(
            result
                .tokens
                .iter()
                .any(|token| token.kind == SemanticKind::Comment)
        );
    }

    #[test]
    fn incomplete_object_keys_still_receive_property_highlighting() {
        assert_eq!(
            significant(r#"{"x":}"#),
            vec![(SemanticKind::Property, "\"x\"")]
        );
    }

    #[test]
    fn recovery_does_not_promote_a_bad_keys_value_to_property() {
        assert_eq!(
            significant(r#"{wat:"v","x":1}"#),
            vec![
                (SemanticKind::Invalid, "wat"),
                (SemanticKind::String, "\"v\""),
                (SemanticKind::Property, "\"x\""),
                (SemanticKind::Number, "1"),
            ]
        );
    }

    #[test]
    fn extra_root_objects_still_have_contextual_highlighting() {
        let result = significant(r#"{"a":1}{"b":2}"#);
        assert!(result.contains(&(SemanticKind::Property, "\"a\"")));
        assert!(result.contains(&(SemanticKind::Property, "\"b\"")));
    }

    #[test]
    fn token_flags_survive_diagnostic_truncation() {
        let source = "[01,02,03]";
        let result = tokenize_with(source, ParseOptions::strict().max_diagnostics(1));
        let invalid_numbers = result
            .tokens
            .iter()
            .filter(|token| token.kind == SemanticKind::Invalid)
            .filter(|token| token.text(source).is_some_and(|text| text.starts_with('0')))
            .count();
        assert_eq!(invalid_numbers, 3);
    }

    #[test]
    fn span_only_tokenize_matches_the_ast_tokenize() {
        use crate::parse_with;

        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        let cases = [
            "",
            "null",
            " true ",
            r#"{"x":[1,false,null]}"#,
            r#"{"a":1,"a":2}"#,
            "[1 2]",
            r#"{"a" 1}"#,
            r#"{"a":}"#,
            r#""\uD800""#,
            r#""\uD83D\uDE00""#,
            "{/*c*/\"x\":1,}",
            "{\"unterminated:1}",
            "[01,02]",
            "\u{feff}null",
            r#"{"a":[1,2}, "tail":999}"#,
            "{'k':'v'}",
            "{k:'v'}",
            "@ {\"a\":1}",
            "1,2 trailing",
            deep.as_str(),
        ];
        let option_sets = [
            ParseOptions::strict(),
            ParseOptions::strict()
                .allow_comments(true)
                .allow_trailing_commas(true),
            ParseOptions::json5(),
            ParseOptions::strict().max_depth(3),
            ParseOptions::strict().max_diagnostics(1),
            ParseOptions::strict().max_tokens(3),
            ParseOptions::jsonc().max_input_bytes(8),
        ];
        for options in option_sets {
            for source in cases {
                assert_eq!(
                    tokenize_with(source, options),
                    semantic_tokens(&parse_with(source, options)),
                    "{source:?} with {options:?}"
                );
            }
        }

        let characters = [
            '{', '}', '[', ']', ':', ',', '"', '\\', '/', '-', '+', '.', '0', '9', 'e', 'E', 't',
            'n', ' ', '\n', '\r', '\0', 'é', '😀', '\u{feff}', '\'', '*',
        ];
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..2_048 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = (state as usize) % 24;
            let mut source = String::with_capacity(length);
            for _ in 0..length {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                source.push(characters[(state as usize) % characters.len()]);
            }
            for options in [ParseOptions::strict(), ParseOptions::json5()] {
                assert_eq!(
                    tokenize_with(&source, options),
                    semantic_tokens(&parse_with(&source, options)),
                    "{source:?} with {options:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_unicode_surrogates_are_semantically_invalid() {
        let source = r#""\uD800""#;
        assert_eq!(significant(source), vec![(SemanticKind::Invalid, source)]);
        let truncated = tokenize_with(source, ParseOptions::strict().max_diagnostics(0));
        assert_eq!(truncated.tokens()[0].kind, SemanticKind::Invalid);
    }
}
