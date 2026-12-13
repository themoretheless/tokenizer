//! JSON Lines / JSONL: a stream of records, one strict JSON value per line.
//!
//! A `.jsonl` file is not one JSON document, so the JSON parser's "exactly one
//! root value" rule is precisely the wrong rule for it. This module supplies
//! the framing that rule cannot: it splits the document on line terminators,
//! parses every record with the strict JSON parser, and keeps the record
//! boundaries as first-class spans so a host can colour a record break
//! differently from whitespace inside a value.
//!
//! Record text is parsed exactly as JSON, so comments, trailing commas and
//! unquoted keys stay errors here even where JSON and JSON5 allow them; the
//! `application/jsonl` registration says each line is one JSON value. That
//! guarantee holds for [`parse_records`] as well, which adopts only the
//! resource limits a caller supplies, never its grammar.
//!
//! Blank lines are invalid empty records. A single final line terminator is
//! allowed; every line terminator stays visible as a record break.

use crate::{
    LexDiagnosticKind, Parse, ParseDiagnostic, ParseDiagnosticKind, ParseOptions, parse_with,
};
use themoretheless_tokenizer_core::Span;

/// One line of a JSONL document.
#[derive(Debug, Clone, PartialEq)]
pub struct Record<'source> {
    pub index: usize,
    /// Span of the record's own text, excluding its line terminator.
    pub span: Span,
    parsed: Parse<'source>,
}

impl<'source> Record<'source> {
    #[must_use]
    pub fn text(self, source: &'source str) -> Option<&'source str> {
        source.get(self.span.range())
    }

    #[must_use]
    pub const fn parsed(&self) -> &Parse<'source> {
        &self.parsed
    }

    /// This record's diagnostics with spans lifted into document coordinates.
    #[must_use]
    pub fn diagnostics(&self) -> Vec<ParseDiagnostic> {
        self.parsed
            .diagnostics()
            .iter()
            .map(|diagnostic| shift(*diagnostic, self.span.start))
            .collect()
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.parsed.is_valid()
    }
}

/// A parsed JSONL document.
#[derive(Debug, Clone, PartialEq)]
pub struct Jsonl<'source> {
    source: &'source str,
    records: Vec<Record<'source>>,
    line_breaks: Vec<Span>,
    diagnostics: Vec<ParseDiagnostic>,
    /// Set when the document was not fully accepted, even if every message was
    /// suppressed by a zero diagnostic budget.
    had_errors: bool,
}

impl<'source> Jsonl<'source> {
    #[must_use]
    pub const fn source(&self) -> &'source str {
        self.source
    }

    #[must_use]
    pub fn records(&self) -> &[Record<'source>] {
        &self.records
    }

    /// Line terminators in document order, including the ones that close a
    /// malformed record.
    #[must_use]
    pub fn line_breaks(&self) -> &[Span] {
        &self.line_breaks
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[ParseDiagnostic] {
        &self.diagnostics
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.had_errors || !self.diagnostics.is_empty()
    }

    /// Valid when the document holds at least one record and every record is a
    /// complete JSON value on its own line.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.records.is_empty() && !self.has_errors()
    }

    #[must_use]
    pub fn record_at(&self, offset: usize) -> Option<&Record<'source>> {
        self.records
            .iter()
            .find(|record| record.span.start <= offset && offset < record.span.end)
    }
}

/// Strict JSON grammar carrying over only the caller's resource limits.
///
/// `LexerOptions::json5_mode(false)` turns off the JSON5 grammar but never
/// widens or narrows the other knobs (`json5_mode` only ever enables comments
/// and byte-order marks), so each of the three grammar-widening knobs is
/// forced off here; `max_input_bytes`, `max_tokens`, `max_diagnostics` and
/// `max_depth` are left exactly as supplied.
fn strict_records(options: ParseOptions) -> ParseOptions {
    options
        .json5_mode(false)
        .allow_comments(false)
        .allow_bom(false)
        .allow_trailing_commas(false)
}

/// Parses JSONL with the strict JSON record parser.
#[must_use]
pub fn parse(source: &str) -> Jsonl<'_> {
    parse_records(source, ParseOptions::strict())
}

/// Parses JSONL with explicit record options. A record is always one strict
/// JSON value, so only the resource limits a caller supplies are adopted here;
/// the grammar is forced back to strict JSON, rejecting trailing commas,
/// comments, single-quoted strings and unquoted keys even where JSON5 and
/// JSONC accept them.
#[must_use]
pub fn parse_records(source: &str, options: ParseOptions) -> Jsonl<'_> {
    parse_lines(source, options, false)
}

/// The host exposes one document-wide token stream (including record breaks),
/// unlike the typed API which retains an AST and applies per-record options.
pub(crate) fn parse_host_records(source: &str, options: ParseOptions) -> Jsonl<'_> {
    parse_lines(source, options, true)
}

fn parse_lines(source: &str, options: ParseOptions, host: bool) -> Jsonl<'_> {
    let records_options = strict_records(options);
    let lexer_options = records_options.lexer_options();
    // The input budget is a document budget: per-record checks cannot see that
    // a stream of many short records is over the caller's limit.
    if source.len() > lexer_options.input_byte_limit() {
        return Jsonl {
            source,
            records: Vec::new(),
            line_breaks: Vec::new(),
            diagnostics: vec![ParseDiagnostic {
                kind: ParseDiagnosticKind::Lexical(LexDiagnosticKind::InputLimitExceeded),
                span: Span::new(0, source.len()),
            }],
            had_errors: true,
        };
    }

    let line_limit = lexer_options.token_limit();
    let mut remaining = line_limit;
    let diagnostic_limit = records_options.diagnostic_limit();
    let mut records = Vec::new();
    let mut line_breaks = Vec::new();
    let mut diagnostics = Vec::new();
    // Offset of the first omitted diagnostic; the closing marker takes its span.
    let mut truncation_offset = None;
    let mut had_errors = false;
    let bytes = source.as_bytes();
    let mut start = 0_usize;
    let mut index = 0_usize;

    if host && source.is_empty() {
        had_errors = true;
        if diagnostic_limit == 0 {
            truncation_offset = Some(0);
        } else {
            diagnostics.push(ParseDiagnostic {
                kind: ParseDiagnosticKind::ExpectedValue,
                span: Span::new(0, 0),
            });
        }
    }

    while start < bytes.len() {
        if remaining == 0 {
            if diagnostics.len() < diagnostic_limit {
                diagnostics.push(ParseDiagnostic {
                    kind: ParseDiagnosticKind::Lexical(LexDiagnosticKind::TokenLimitExceeded),
                    span: Span::new(
                        start,
                        source[start..]
                            .chars()
                            .next()
                            .map_or(start, |ch| start + ch.len_utf8()),
                    ),
                });
            } else {
                truncation_offset.get_or_insert(start);
            }
            had_errors = true;
            break;
        }
        let mut end = start;
        while end < bytes.len() && !matches!(bytes[end], b'\n' | b'\r') {
            end += 1;
        }
        let terminator = if end < bytes.len() {
            let break_start = end;
            let after = crate::lexer::line_break_end(bytes, end);
            Some((Span::new(break_start, after), after))
        } else {
            None
        };
        let parsed = if host {
            crate::parser::parse_spans_with(
                &source[start..end],
                records_options.max_tokens(remaining),
            )
        } else {
            parse_with(&source[start..end], records_options)
        };
        let used = if host {
            parsed.lexed().tokens().len()
        } else {
            1
        };
        let capped = used > remaining;
        remaining = remaining.saturating_sub(used);
        if !parsed.diagnostics().is_empty() {
            had_errors = true;
        }
        if parsed.diagnostics().is_empty() || diagnostics.len() < diagnostic_limit {
            for diagnostic in parsed.diagnostics() {
                if diagnostics.len() < diagnostic_limit {
                    diagnostics.push(shift(*diagnostic, start));
                } else {
                    // A single record can report more messages than the budget
                    // has left; the omission must still be visible.
                    truncation_offset.get_or_insert(start);
                }
            }
            records.push(Record {
                index,
                span: Span::new(start, end),
                parsed,
            });
        } else {
            // Budget spent: do not retain a record whose diagnostics cannot be
            // reported, and mark that the list is incomplete.
            truncation_offset.get_or_insert(start);
        }
        // A capped lexer has emitted its own error token and diagnostic.
        // Do not parse any more records or report the same limit twice.
        if capped {
            break;
        }
        index += 1;
        match terminator {
            Some(_) if host && remaining == 0 => start = end,
            Some((span, after)) => {
                if host {
                    remaining -= 1;
                }
                line_breaks.push(span);
                start = after;
            }
            None => start = end,
        }
    }
    if let Some(offset) = truncation_offset {
        diagnostics.push(ParseDiagnostic {
            kind: ParseDiagnosticKind::TooManyDiagnostics,
            span: Span::new(offset, offset),
        });
    }
    Jsonl {
        source,
        records,
        line_breaks,
        diagnostics,
        had_errors,
    }
}

fn shift(diagnostic: ParseDiagnostic, offset: usize) -> ParseDiagnostic {
    ParseDiagnostic {
        kind: diagnostic.kind,
        span: Span::new(diagnostic.span.start + offset, diagnostic.span.end + offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json5_options_cannot_widen_the_record_grammar() {
        for (construct, source) in [
            ("unquoted key", "{a:1}\n"),
            ("single-quoted string", "{'a':1}\n"),
            ("line comment", "//x\n{\"a\":1}\n"),
            ("trailing comma", "{\"a\":[1,]}\n"),
        ] {
            assert!(
                !parse_records(source, ParseOptions::json5()).is_valid(),
                "{construct} was accepted through JSON5 options"
            );
        }
        assert!(parse_records("{\"a\":1}\n", ParseOptions::json5()).is_valid());
        assert!(
            !parse_records("\u{feff}1\n", ParseOptions::json5()).is_valid(),
            "JSONL must not inherit the JSON5 BOM allowance"
        );
    }

    #[test]
    fn caller_resource_limits_survive_the_strict_forcing() {
        let source = "{\"a\":true}\n";
        assert!(
            parse_records(source, ParseOptions::strict().max_input_bytes(4)).has_errors(),
            "strict grammar forcing reset the caller's input limit"
        );
        assert!(parse_records(source, ParseOptions::strict()).is_valid());
    }

    #[test]
    fn document_limits_bound_records_diagnostics_and_work() {
        // The input budget applies to the whole document, not to one line.
        let limited = parse_records("1\n2\n3\n", ParseOptions::strict().max_input_bytes(3));
        assert!(!limited.is_valid());
        assert!(limited.records().is_empty());
        assert_eq!(limited.diagnostics()[0].kind.code(), "input-limit-exceeded");

        // Every newline is a record break, but invalid empty records stop at
        // the diagnostic budget instead of allocating one Parse per line.
        let noisy = "\n".repeat(20_000);
        let bounded = parse_records(&noisy, ParseOptions::strict().max_diagnostics(4));
        assert!(bounded.records().len() <= 5, "{}", bounded.records().len());
        assert!(bounded.diagnostics().len() <= 5);
        assert_eq!(bounded.line_breaks().len(), 20_000);

        // Valid records are retained and still bounded by the token budget.
        let capped = parse_records("1\n2\n3\n", ParseOptions::strict().max_tokens(2));
        assert_eq!(capped.records().len(), 2);
        assert!(capped.has_errors());
        let valid = parse_records("1\n2\n3\n", ParseOptions::strict());
        assert_eq!(valid.records().len(), 3);
        assert!(valid.is_valid());
    }

    #[test]
    fn omitted_diagnostics_always_end_with_the_marker() {
        // The last record reports more messages than the budget has left; the
        // dropped ones must be visible as a truncation marker.
        let partial = parse_records("a\n[1,]x\n0\n", ParseOptions::strict().max_diagnostics(3));
        assert_eq!(
            partial.diagnostics().len(),
            4,
            "{:?}",
            partial.diagnostics()
        );
        assert_eq!(
            partial.diagnostics().last().unwrap().kind.code(),
            "too-many-diagnostics"
        );

        // Records dropped after the budget is spent are marked too.
        let dropped = parse_records("a\nb\nc\n", ParseOptions::strict().max_diagnostics(1));
        assert_eq!(
            dropped.diagnostics().last().unwrap().kind.code(),
            "too-many-diagnostics",
            "{:?}",
            dropped.diagnostics()
        );

        // A zero token budget keeps no records at all, matching the host cover.
        let zero = parse_records("1\n2\n", ParseOptions::strict().max_tokens(0));
        assert!(zero.records().is_empty());
        assert!(zero.line_breaks().is_empty());
        assert!(zero.has_errors());
    }

    #[test]
    fn blank_lines_are_invalid_records_with_preserved_breaks() {
        for source in ["\n{\"a\":1}\n", "{\"a\":1}\n\n", "1\n\n2", "1\n \n2"] {
            let document = parse(source);
            assert!(!document.is_valid(), "{source:?}");
            assert!(!document.diagnostics().is_empty());
            assert_eq!(document.line_breaks().len(), 2);
        }
        let document = parse("1\n");
        assert!(document.is_valid());
        assert_eq!(document.records().len(), 1);
    }
}
