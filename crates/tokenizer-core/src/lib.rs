//! Shared primitives for themoretheless-tokenizer language plugins.
//!
//! Spans are UTF-8 byte offsets. Language engines store only [`Span`]; hosts
//! convert to line/column or UTF-16 at their boundary via [`LineIndex`].
//!
//! The profiled languages share one pipeline: [`tokenization`] (lossless lex and
//! delimiter balance) feeds [`syntax`] (recovering parse into a borrowing AST),
//! which feeds [`semantic`] (AST-driven token kinds). [`engine`] drives those
//! layers from a [`profile::FullProfile`] description.
//!
//! See `docs/plugin-api-design.md` in the repository for the full plugin
//! architecture contract.

#![forbid(unsafe_code)]

pub mod capabilities;
pub mod diagnostic;
pub mod engine;
pub mod family;
pub mod profile;
pub mod semantic;
pub mod syntax;
pub mod tokenization;

pub mod host;
pub mod language;
pub mod limits;
pub mod lossless;
pub mod markup_full;
pub mod plugin_host;
pub mod registry;
pub mod scan;
pub mod source;
pub mod span;

#[cfg(test)]
mod pipeline_tests;

/// Compatibility paths for consumers of the previous module layout.
#[doc(hidden)]
pub mod fullkit {
    pub use crate::engine::{FULL_ENGINE_CAPS, FullEngine};
    pub use crate::profile::FullProfile;
    pub use crate::semantic::{
        SemanticToken, SemanticTokenization, analyze_full_host, semantic_full,
    };
    pub use crate::{engine, profile, semantic, syntax::*, tokenization::*};
}

pub use capabilities::{Capabilities, Capability, CapabilityError};
pub use diagnostic::{Diagnostic, DiagnosticKind, Severity};
pub use engine::{FULL_ENGINE_CAPS, FullEngine};
pub use family::{FORMAT_IDS, Family, NEXT20_IDS, Preset, TOP20_IDS, presets_of};
pub use host::{
    HostAnalysisOptions, HostDiagnostic, HostError, HostLanguage, HostSpan, HostToken,
    HostTokenization, TokenLayer, capped_host_diagnostics, capped_host_result,
    enforce_host_diagnostic_limits, enforce_host_output_limits,
};
pub use language::{DialectDescriptor, DialectId, LanguageDescriptor, LanguageId, LanguageKey};
pub use limits::{InputLimits, LimitExceeded};
pub use lossless::{LosslessViolation, verify_lossless_spans};
pub use markup_full::{
    HTML_RAW_TEXT, MAX_MARKUP_DEPTH, MToken, MarkupAttr, MarkupDoc, MarkupFlavor, MarkupNode,
    MarkupParse, MarkupTok, find_close_tag, lex_markup, markup_to_host, parse_markup,
    parse_markup_as, parse_markup_as_with_depth,
};
pub use plugin_host::{
    DEFAULT_DIALECTS, FULL_CAPS, HIGHLIGHT_CAPS, check_host_entry, full_descriptor,
    highlight_descriptor, language_descriptor, require_default_dialect,
};
pub use profile::FullProfile;
pub use registry::{LanguageRegistry, RegisterError, RegistryBuilder};
pub use scan::{is_ascii_decimal, is_ascii_integer, match_common_operator};
pub use semantic::{SemanticToken, SemanticTokenization, analyze_full_host, semantic_full};
pub use source::{ColumnEncoding, LineColumn, LineIndex, PositionError};
pub use span::Span;
pub use syntax::{
    Block, Expr, Item, LitKind, Module, Parse, Stmt, parse_full, parse_full_with_lookup,
    parse_full_with_lookup_depth,
};
pub use tokenization::{
    KeywordLookup, LexToken, Lexed, SyntaxKind, lex_full, lex_full_with_lookup, lex_to_host,
};
