//! Complete Forma component/design frontend.

pub mod syntax;
pub mod tokenization;

pub(crate) use syntax::{SpanTable, parse_with_span_table};
pub use syntax::{
    format_source, lint_document, lint_document_with_context, parse, parse_expression,
    parse_with_options, serialize_value,
};
pub(crate) use tokenization::{BorrowedToken, Comment, tokenize_borrowed};
pub use tokenization::{Error, Token, tokenize, tokenize_with_trivia};
