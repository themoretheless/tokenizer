//! Structured diagnostics and human-readable rendering.

use std::fmt;

use crate::span::{LineIndex, Span};

/// Diagnostic severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

/// Compiler / evaluator diagnostic with exact source location and optional notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub span: Option<Span>,
    pub file: Option<String>,
    pub notes: Vec<String>,
}

impl Diagnostic {
    #[must_use]
    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message: message.into(),
            span: None,
            file: None,
            notes: Vec::new(),
        }
    }

    #[must_use]
    pub fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: Severity::Warning,
            message: message.into(),
            span: None,
            file: None,
            notes: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_span(mut self, span: Span) -> Self {
        self.span = Some(span);
        self
    }

    #[must_use]
    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// Renders a Rust-style diagnostic snippet when `source` and `span` are available.
    #[must_use]
    pub fn render(&self, source: Option<&str>) -> String {
        let mut out = format!(
            "{}[{}]: {}",
            self.severity.as_str(),
            self.code,
            self.message
        );
        if let (Some(src), Some(span)) = (source, self.span) {
            let index = LineIndex::new(src);
            let lc = index.line_col(span.start);
            let file_label = self.file.as_deref().unwrap_or("<input>");
            out.push_str(&format!("\n --> {file_label}:{}:{}", lc.line, lc.col));
            let line_str = index.line_text(lc.line);
            let line_num = lc.line.to_string();
            let gutter = " ".repeat(line_num.len());
            out.push_str(&format!("\n{gutter} |"));
            out.push_str(&format!("\n{line_num} | {line_str}"));

            let start_col = lc.col.saturating_sub(1);
            let end_lc = index.line_col(span.end);
            let caret_len = if end_lc.line == lc.line {
                end_lc.col.saturating_sub(lc.col).max(1)
            } else {
                line_str.chars().count().saturating_sub(start_col).max(1)
            };
            let pad = " ".repeat(start_col);
            let tildes = "~".repeat(caret_len.saturating_sub(1));
            out.push_str(&format!("\n{gutter} | {pad}^{tildes}"));
        } else if let Some(file) = &self.file {
            out.push_str(&format!("\n --> {file}"));
        }

        for note in &self.notes {
            out.push_str(&format!("\n = note: {note}"));
        }
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render(None))
    }
}
