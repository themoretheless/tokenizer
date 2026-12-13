//! Lossless lexical layer shared by the profiled languages: the byte scanner,
//! its delimiter-balance pass, and the prebuilt keyword lookup table.

pub mod lexer;
pub mod lookup;

pub use lexer::{LexToken, Lexed, SyntaxKind, lex_full, lex_full_with_lookup, lex_to_host};
pub use lookup::KeywordLookup;
