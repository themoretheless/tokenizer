//! A lossless YAML 1.2 lexer with recovering diagnostics and a borrowing AST.
//!
//! Like the JSON and TOML engines, token text concatenation always
//! reconstructs the source byte-for-byte, so editors can tokenize incomplete
//! documents. Spans are UTF-8 byte offsets into the source string, and the AST
//! borrows from the parsed source instead of copying string data.
//!
//! Line breaks are significant [`SyntaxKind::LineBreak`] tokens because YAML
//! delimits nodes with line structure and indentation. The lexer tracks only
//! flow context; the parser derives block columns from token spans, so block
//! scalar content appears as ordinary tokens after a
//! [`SyntaxKind::BlockScalarHeader`] and the parser owns dedent detection,
//! folding, and anchor resolution.

mod ast;
mod lexer;
mod parser;

pub use ast::{
    Alias, Anchor, CollectionStyle, Directive, Document, Entry, Mapping, Node, NodeKind, Scalar,
    ScalarStyle, Sequence, TagHandle,
};

pub use lexer::{
    LexDiagnostic, LexDiagnosticKind, LexToken, Lexed, LexerOptions, SyntaxKind, TokenFlags, lex,
    lex_with,
};

pub use parser::{
    MAX_SUPPORTED_DEPTH, Parse, ParseDiagnostic, ParseDiagnosticKind, ParseOptions, parse,
    parse_with,
};

pub use themoretheless_tokenizer_core::Span;

// ─── Host adapter ────────────────────────────────────────────────────────────

use std::borrow::Cow;

use themoretheless_tokenizer_core::{
    Capabilities, HostAnalysisOptions, HostDiagnostic, HostError, HostLanguage, HostSpan,
    HostToken, HostTokenization, LanguageDescriptor, LanguageId, Severity, language_descriptor,
};

/// YAML's grammar is hand-written too, so the same claim as TOML: it rejects
/// unclosed flow collections and reports nothing on valid documents.
const CAPABILITIES: Capabilities = Capabilities::LEX
    .union(Capabilities::PARSE)
    .union(Capabilities::VALIDATE);

/// Host token kind: YAML's own node vocabulary, so an editor can tell a key
/// indicator from a flow entry, or an anchor from a plain scalar.
fn host_kind(kind: SyntaxKind) -> &'static str {
    match kind {
        SyntaxKind::Whitespace => "whitespace",
        SyntaxKind::LineBreak => "line-break",
        SyntaxKind::Bom => "bom",
        SyntaxKind::Comment => "comment",
        SyntaxKind::DocumentStart => "document-start",
        SyntaxKind::DocumentEnd => "document-end",
        SyntaxKind::Directive => "directive",
        SyntaxKind::BlockEntry => "block-entry",
        SyntaxKind::KeyIndicator => "key-indicator",
        SyntaxKind::ValueIndicator => "value-indicator",
        SyntaxKind::FlowSequenceStart => "flow-sequence-start",
        SyntaxKind::FlowSequenceEnd => "flow-sequence-end",
        SyntaxKind::FlowMappingStart => "flow-mapping-start",
        SyntaxKind::FlowMappingEnd => "flow-mapping-end",
        SyntaxKind::FlowEntry => "flow-entry",
        SyntaxKind::Anchor => "anchor",
        SyntaxKind::Alias => "alias",
        SyntaxKind::Tag => "tag",
        SyntaxKind::BlockScalarHeader => "block-scalar-header",
        SyntaxKind::SingleQuotedScalar => "single-quoted-scalar",
        SyntaxKind::DoubleQuotedScalar => "double-quoted-scalar",
        SyntaxKind::PlainScalar => "plain-scalar",
        SyntaxKind::Error => "error",
    }
}

/// Parse under the host's nesting budget. `ParseOptions::max_depth` clamps to
/// [`MAX_SUPPORTED_DEPTH`], so the host can only tighten the engine ceiling.
fn parse_with_options<'s>(source: &'s str, opts: &HostAnalysisOptions) -> Parse<'s> {
    parse_with(source, ParseOptions::new().max_depth(opts.limits.max_depth))
}

fn host_tokenization(parse: &Parse<'_>) -> HostTokenization {
    let lex_tokens = parse.lexed().tokens();
    let mut tokens = Vec::with_capacity(lex_tokens.len());
    for token in lex_tokens {
        let error = token.has_error();
        tokens.push(HostToken {
            kind: Cow::Borrowed(if error {
                "error"
            } else {
                host_kind(token.kind)
            }),
            span: HostSpan::from(token.span),
            error,
        });
    }
    let parsed_diags = parse.diagnostics();
    let mut diagnostics = Vec::with_capacity(parsed_diags.len());
    for diagnostic in parsed_diags {
        diagnostics.push(HostDiagnostic {
            code: Cow::Borrowed(diagnostic.kind.code()),
            message: Cow::Borrowed(diagnostic.kind.message()),
            span: HostSpan::from(diagnostic.span),
            severity: Severity::Error,
        });
    }
    let valid = parse.is_valid();
    HostTokenization {
        tokens,
        diagnostics,
        valid,
    }
}

/// Host adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct Host;

pub static ENGINE: Host = Host;

pub static DESCRIPTOR: LanguageDescriptor = language_descriptor(
    LanguageId::YAML,
    "YAML",
    &["yml"],
    &[".yaml", ".yml"],
    &["application/yaml", "text/yaml"],
    env!("CARGO_PKG_VERSION"),
    CAPABILITIES,
);

impl HostLanguage for Host {
    fn descriptor(&self) -> &'static LanguageDescriptor {
        &DESCRIPTOR
    }

    fn lex(&self, source: &str, opts: &HostAnalysisOptions) -> Result<HostTokenization, HostError> {
        let _ = self.check_entry(source, opts)?;
        themoretheless_tokenizer_core::capped_host_result(
            Ok(host_tokenization(&parse_with_options(source, opts))),
            source,
            opts.limits,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_lex() {
        let source = "---\nname: yaml\nlist:\n  - 1\n...\n";
        assert!(
            themoretheless_tokenizer_core::verify_lossless_spans(
                source,
                lex(source).tokens().iter().map(|t| t.span)
            )
            .is_ok()
        );
    }

    #[test]
    fn host_lex_honours_the_nesting_budget() {
        let source = format!("{}1{}", "[".repeat(40), "]".repeat(40));
        let tight = HostAnalysisOptions {
            limits: themoretheless_tokenizer_core::InputLimits::conservative().max_depth(16),
            ..HostAnalysisOptions::default()
        };
        let host = ENGINE.lex(&source, &tight).unwrap();
        assert!(!host.valid, "{host:?}");
        assert!(
            host.diagnostics
                .iter()
                .any(|d| d.code == "nesting-limit-exceeded"),
            "{:?}",
            host.diagnostics
        );
        let roomy = ENGINE
            .lex(&source, &HostAnalysisOptions::default())
            .unwrap();
        assert!(roomy.valid, "{:?}", roomy.diagnostics);
    }

    #[test]
    fn host_lex_uses_engine_tokens() {
        let source = "key: value\n";
        let opts = HostAnalysisOptions::default();
        let tokenization = ENGINE.lex(source, &opts).unwrap();
        assert!(tokenization.valid);
        let kinds: Vec<&str> = tokenization
            .tokens
            .iter()
            .map(|token| token.kind.as_ref())
            .collect();
        assert!(kinds.contains(&"value-indicator"), "{kinds:?}");
        assert!(kinds.contains(&"plain-scalar"), "{kinds:?}");
        assert!(kinds.contains(&"line-break"), "{kinds:?}");
    }

    #[test]
    fn host_diagnose_reports_unterminated_scalar() {
        let source = "key: \"oops\n";
        let opts = HostAnalysisOptions::default();
        let diagnostics = ENGINE.diagnose(source, &opts).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "unterminated-quoted-scalar")
        );
    }
}
