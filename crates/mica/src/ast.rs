//! Abstract Syntax Tree definitions for Mica.

use crate::span::Span;

/// A stream of one or more Mica documents separated by `---`.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub documents: Vec<Document>,
}

/// Top-level Mica document.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub amends: Option<Amends>,
    pub as_schema: Option<Expr>,
    pub imports: Vec<Import>,
    pub body: DocBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Amends {
    pub path: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub path: String,
    pub kind: ImportKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportKind {
    Alias(String),
    Named(Vec<(String, Option<String>)>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DocBody {
    Entries(Vec<ObjEntry>),
    Expr { decls: Vec<ObjEntry>, expr: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldMode {
    Data,
    Expr,
    Append,
    Block,
}

/// An entry inside a root document or object literal.
#[derive(Debug, Clone, PartialEq)]
pub enum ObjEntry {
    Field {
        path: Vec<FieldKey>,
        optional: bool,
        mode: FieldMode,
        anchor: Option<String>,
        constraint: Option<Expr>,
        value: Option<Expr>,
        span: Span,
    },
    Anchor {
        name: String,
        value: Expr,
        span: Span,
    },
    AsSchema {
        schema: Expr,
        span: Span,
    },
    TypeDecl {
        name: String,
        fields: Vec<SchemaEntry>,
        span: Span,
    },
    Let {
        name: String,
        constraint: Option<Expr>,
        value: Expr,
        span: Span,
    },
    Fn {
        name: String,
        params: Vec<Param>,
        ret: Option<Expr>,
        body: Expr,
        span: Span,
    },
    Schema {
        name: String,
        extends: Vec<Expr>,
        entries: Vec<SchemaEntry>,
        span: Span,
    },
    Check {
        cond: Expr,
        message: Option<Expr>,
        span: Span,
    },
    Spread {
        expr: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_entries: Vec<ObjEntry>,
        else_branch: Option<Box<ElseEntries>>,
        span: Span,
    },
    For {
        key_var: Option<String>,
        val_var: String,
        iter: Expr,
        filter: Option<Expr>,
        key_expr: Option<FieldKey>,
        val_expr: Option<Expr>,
        block_entries: Vec<ObjEntry>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElseEntries {
    Block(Vec<ObjEntry>),
    If(Box<ObjEntry>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldKey {
    Ident(String, Span),
    Str(String, Span),
    Interp(Vec<StringSeg>, Span),
    Computed(Box<Expr>, Span),
}

impl FieldKey {
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Ident(_, s) | Self::Str(_, s) | Self::Interp(_, s) | Self::Computed(_, s) => *s,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SchemaEntry {
    Field {
        name: String,
        name_span: Span,
        optional: bool,
        constraint: Option<Expr>,
        default: Option<Expr>,
        span: Span,
    },
    Check {
        cond: Expr,
        message: Option<Expr>,
        span: Span,
    },
    When {
        cond: Expr,
        checks: Vec<SchemaEntry>,
        span: Span,
    },
    Open {
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub constraint: Option<Expr>,
    pub default: Option<Expr>,
    pub span: Span,
}

/// An item inside a list literal.
#[derive(Debug, Clone, PartialEq)]
pub enum ListItem {
    Expr(Expr),
    Spread(Expr, Span),
    If {
        cond: Expr,
        then_items: Vec<ListItem>,
        else_items: Option<Vec<ListItem>>,
        span: Span,
    },
    For {
        key_var: Option<String>,
        val_var: String,
        iter: Expr,
        filter: Option<Expr>,
        body: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum StringSeg {
    Literal(String),
    Interp(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Nullable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Coalesce,
    Union,
    Unify,
    Pipe,
    With,
    RangeExcl,
    RangeIncl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallArg {
    Expr(Expr),
    Pred(PredAst, Span),
}

/// Concise predicate inside type constraint calls like `Int(> 0)` or `String(len >= 3, matches "^a")`.
#[derive(Debug, Clone, PartialEq)]
pub enum PredAst {
    Compare(CmpOp, Box<Expr>),
    Len(CmpOp, Box<Expr>),
    Matches(Box<Expr>),
    StartsWith(Box<Expr>),
    EndsWith(Box<Expr>),
    Contains(Box<Expr>),
    Unique,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    #[must_use]
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Duration(i64),
    Size(u64),
    Timestamp(String),
    Bytes(Vec<u8>),
    String(String),
    Interpolated(Vec<StringSeg>),
    Ident(String),
    SelfRef,
    SuperRef,
    Placeholder,
    AnchorRef(String),
    Anchored {
        name: String,
        value: Box<Expr>,
    },
    List(Vec<ListItem>),
    Object(Vec<ObjEntry>),
    Tabular {
        schema: Box<Expr>,
        rows: Vec<Vec<Expr>>,
    },
    ListType {
        elem: Box<Expr>,
    },
    MapType {
        key: Box<Expr>,
        val: Box<Expr>,
    },
    FieldAccess {
        target: Box<Expr>,
        field: String,
        optional: bool,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<CallArg>,
    },
    GenericType {
        name: String,
        args: Vec<Expr>,
    },
    SchemaApply {
        schema: Box<Expr>,
        entries: Vec<ObjEntry>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Where {
        base: Box<Expr>,
        pred: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
    Lambda {
        params: Vec<Param>,
        body: Box<Expr>,
    },
}
