//! **Mica**: a human-readable, zero-dependency data, contract, and wire language
//! combining the best of JSON, YAML, CUE, Jsonnet, Pkl, KCL, Nickel, RCL, and HOCON.

#![forbid(unsafe_code)]

pub mod ast;
pub mod diagnostic;
pub mod emit;
pub mod eval;
pub mod fmt;
pub mod lexer;
pub mod parser;
pub mod regex;
pub mod span;
mod stdlib;
pub mod value;

pub use diagnostic::{Diagnostic, Severity};
pub use emit::{
    EncodeOptions, encode_mica, to_json_compact, to_json_pretty, to_mica_compact, to_mica_pretty,
    to_toml, to_yaml,
};
pub use eval::{
    EvalOptions, FsLoader, MemoryLoader, ModuleLoader, NoopLoader, check_file, check_str,
    eval_file, eval_str, eval_stream, eval_with_options, validate_payload,
};
pub use fmt::format_str;
pub use lexer::{LexResult, Token, TokenKind, lex};
pub use parser::{ParseResult, StreamParseResult, parse, parse_stream};
pub use span::{LineCol, LineIndex, Span};
pub use value::Value;
