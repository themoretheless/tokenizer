//! Syntax layer shared by the profiled languages: the borrowing AST and the
//! silently recovering recursive-descent parser that builds it.

pub mod ast;
pub mod parser;

pub use ast::{Block, Expr, Item, LitKind, Module, Parse, Stmt};
pub use parser::{parse_full, parse_full_with_lookup, parse_full_with_lookup_depth};
