//! Indentation-aware, dual-mode (Data `:` vs Expr `=`) recovering parser for Mica.

use crate::ast::{
    Amends, BinaryOp, CallArg, CmpOp, DocBody, Document, ElseEntries, Expr, ExprKind, FieldKey,
    FieldMode, Import, ImportKind, ListItem, ObjEntry, Param, PredAst, SchemaEntry, Stream,
    StringSeg, UnaryOp,
};
use crate::diagnostic::Diagnostic;
use crate::lexer::{LexResult, Token, TokenKind, is_ident_start_byte, lex};
use crate::span::Span;
use crate::value::{decode_base64, decode_hex};

const MAX_PARSE_DEPTH: usize = 256;

/// Result of parsing a single Mica document.
#[derive(Debug, Clone)]
pub struct ParseResult {
    pub document: Option<Document>,
    pub lexed: LexResult,
    pub diagnostics: Vec<Diagnostic>,
}

/// Result of parsing a `---`-delimited stream of Mica documents.
#[derive(Debug, Clone)]
pub struct StreamParseResult {
    pub stream: Stream,
    pub lexed: LexResult,
    pub diagnostics: Vec<Diagnostic>,
}

/// Parses `source` as a single Mica document (if `---` is present, returns the first frame).
#[must_use]
pub fn parse(source: &str) -> ParseResult {
    let res = parse_stream(source);
    ParseResult {
        document: res.stream.documents.into_iter().next(),
        lexed: res.lexed,
        diagnostics: res.diagnostics,
    }
}

/// Parses `source` as a stream of one or more `---`-separated Mica documents.
#[must_use]
pub fn parse_stream(source: &str) -> StreamParseResult {
    let lexed = lex(source);
    let mut diagnostics = lexed.diagnostics.clone();
    let (layout_tokens, layout_diags) = build_layout_tokens(source, &lexed.tokens);
    diagnostics.extend(layout_diags);

    let mut parser = Parser {
        src: source,
        tokens: layout_tokens,
        pos: 0,
        diagnostics: Vec::new(),
        depth: 0,
        allow_lambda: true,
    };

    let mut documents = Vec::new();
    while !parser.is_eof() {
        parser.skip_layout_trivia();
        if parser.is_eof() {
            break;
        }
        if matches!(parser.peek_layout(), Some(LKind::DocSep)) {
            parser.next();
            continue;
        }
        documents.push(parser.parse_document());
        while matches!(parser.peek_layout(), Some(LKind::DocSep)) {
            parser.next();
        }
    }
    if documents.is_empty() {
        documents.push(Document {
            amends: None,
            as_schema: None,
            imports: Vec::new(),
            body: DocBody::Entries(Vec::new()),
            span: Span::empty(0),
        });
    }
    diagnostics.extend(parser.diagnostics);

    StreamParseResult {
        stream: Stream { documents },
        lexed,
        diagnostics,
    }
}

// ─── Layout Preprocessor ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LKind {
    Tok(Token),
    Indent,
    Dedent,
    LineEnd,
    DocSep,
}

#[derive(Debug, Clone, Copy)]
struct LToken {
    kind: LKind,
    span: Span,
    newline_before: bool,
}

fn build_layout_tokens(src: &str, raw_tokens: &[Token]) -> (Vec<LToken>, Vec<Diagnostic>) {
    let mut out = Vec::with_capacity(raw_tokens.len());
    let mut diags = Vec::new();
    let mut indent_stack: Vec<usize> = Vec::new();
    let mut bracket_depth: usize = 0;

    // Split raw tokens into lines along `TokenKind::Newline`.
    let mut line_start_idx = 0;
    let mut i = 0;
    let mut need_line_end = false;
    let mut pending_newline = false;

    while i <= raw_tokens.len() {
        let is_newline = i < raw_tokens.len() && raw_tokens[i].kind == TokenKind::Newline;
        let is_end = i == raw_tokens.len();

        if is_newline || is_end {
            let line_slice = &raw_tokens[line_start_idx..i];
            let sig: Vec<Token> = line_slice
                .iter()
                .copied()
                .filter(|t| !t.kind.is_trivia())
                .collect();

            if !sig.is_empty() {
                let first_span = sig[0].span;
                if sig.len() == 1 && sig[0].kind == TokenKind::DocSep && bracket_depth == 0 {
                    while indent_stack.len() > 1 {
                        indent_stack.pop();
                        out.push(LToken {
                            kind: LKind::Dedent,
                            span: Span::empty(first_span.start),
                            newline_before: false,
                        });
                    }
                    indent_stack.clear();
                    out.push(LToken {
                        kind: LKind::DocSep,
                        span: first_span,
                        newline_before: true,
                    });
                    need_line_end = false;
                    pending_newline = false;
                } else if bracket_depth == 0 {
                    let indent = measure_line_indent(src, line_slice, first_span, &mut diags);
                    if indent_stack.is_empty() {
                        indent_stack.push(indent);
                    } else {
                        let top = *indent_stack.last().unwrap_or(&0);
                        if indent > top {
                            indent_stack.push(indent);
                            out.push(LToken {
                                kind: LKind::Indent,
                                span: Span::empty(first_span.start),
                                newline_before: true,
                            });
                        } else if indent < top {
                            let mut matched = false;
                            while indent_stack.len() > 1 {
                                indent_stack.pop();
                                out.push(LToken {
                                    kind: LKind::Dedent,
                                    span: Span::empty(first_span.start),
                                    newline_before: true,
                                });
                                let new_top = *indent_stack.last().unwrap_or(&0);
                                if new_top == indent {
                                    matched = true;
                                    break;
                                }
                                if new_top < indent {
                                    break;
                                }
                            }
                            if !matched && *indent_stack.last().unwrap_or(&0) != indent {
                                diags.push(
                                    Diagnostic::error(
                                        "indentation-error",
                                        "unindent does not match any outer indentation level",
                                    )
                                    .with_span(first_span),
                                );
                            }
                        } else if need_line_end {
                            out.push(LToken {
                                kind: LKind::LineEnd,
                                span: Span::empty(first_span.start),
                                newline_before: true,
                            });
                        }
                    }

                    let mut first_on_line = true;
                    for tok in sig {
                        update_bracket_depth(tok.kind, &mut bracket_depth);
                        out.push(LToken {
                            kind: LKind::Tok(tok),
                            span: tok.span,
                            newline_before: first_on_line && pending_newline,
                        });
                        first_on_line = false;
                    }
                    need_line_end = bracket_depth == 0;
                } else {
                    // Inside (), [], {}, or interpolation: emit raw tokens with `newline_before` hint
                    let mut first_on_line = true;
                    for tok in sig {
                        update_bracket_depth(tok.kind, &mut bracket_depth);
                        out.push(LToken {
                            kind: LKind::Tok(tok),
                            span: tok.span,
                            newline_before: first_on_line,
                        });
                        first_on_line = false;
                    }
                    need_line_end = bracket_depth == 0;
                }
            }

            if is_newline {
                pending_newline = true;
            }
            line_start_idx = i + 1;
        }
        i += 1;
    }

    let eof_span = Span::empty(src.len());
    while indent_stack.len() > 1 {
        indent_stack.pop();
        out.push(LToken {
            kind: LKind::Dedent,
            span: eof_span,
            newline_before: false,
        });
    }

    (out, diags)
}

fn measure_line_indent(
    src: &str,
    line_tokens: &[Token],
    first_sig_span: Span,
    diags: &mut Vec<Diagnostic>,
) -> usize {
    let mut spaces = 0usize;
    let mut saw_tab = false;
    for tok in line_tokens {
        if tok.kind == TokenKind::Whitespace {
            for b in tok.text(src).bytes() {
                if b == b'\t' {
                    saw_tab = true;
                    spaces += 2;
                } else if b == b' ' {
                    spaces += 1;
                }
            }
        } else {
            break;
        }
    }
    if saw_tab {
        diags.push(
            Diagnostic::error(
                "tab-indentation",
                "tabs are not allowed for indentation; use spaces",
            )
            .with_span(first_sig_span),
        );
    }
    spaces
}

fn update_bracket_depth(kind: TokenKind, depth: &mut usize) {
    match kind {
        TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace | TokenKind::InterpStart => {
            *depth += 1;
        }
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace | TokenKind::InterpEnd => {
            *depth = depth.saturating_sub(1);
        }
        _ => {}
    }
}

// ─── Parser ──────────────────────────────────────────────────────────────────

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<LToken>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    depth: usize,
    allow_lambda: bool,
}

impl<'a> Parser<'a> {
    fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek_lt(&self) -> Option<LToken> {
        self.tokens.get(self.pos).copied()
    }

    fn peek_layout(&self) -> Option<LKind> {
        self.peek_lt().map(|lt| lt.kind)
    }

    fn peek_lt_at(&self, offset: usize) -> Option<LToken> {
        self.tokens.get(self.pos + offset).copied()
    }

    fn peek(&self) -> Option<Token> {
        match self.peek_layout() {
            Some(LKind::Tok(t)) => Some(t),
            _ => None,
        }
    }

    fn peek_kind(&self) -> Option<TokenKind> {
        self.peek().map(|t| t.kind)
    }

    fn peek_at(&self, offset: usize) -> Option<Token> {
        match self.peek_lt_at(offset).map(|lt| lt.kind) {
            Some(LKind::Tok(t)) => Some(t),
            _ => None,
        }
    }

    fn peek_kind_at(&self, offset: usize) -> Option<TokenKind> {
        self.peek_at(offset).map(|t| t.kind)
    }

    fn newline_before(&self) -> bool {
        self.peek_lt().is_some_and(|lt| lt.newline_before)
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span
        } else {
            Span::empty(0)
        }
    }

    fn next(&mut self) -> Option<LToken> {
        let lt = self.peek_lt()?;
        self.pos += 1;
        Some(lt)
    }

    fn next_tok(&mut self) -> Option<Token> {
        match self.peek_layout() {
            Some(LKind::Tok(t)) => {
                self.pos += 1;
                Some(t)
            }
            _ => None,
        }
    }

    fn text(&self, tok: Token) -> &'a str {
        tok.text(self.src)
    }

    fn skip_layout_trivia(&mut self) {
        while matches!(self.peek_layout(), Some(LKind::LineEnd))
            || matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi))
        {
            self.next();
        }
    }

    fn eat_line_or_sep(&mut self) {
        while matches!(self.peek_layout(), Some(LKind::LineEnd))
            || matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi))
        {
            self.next();
        }
    }

    fn at_entry_terminator(&self) -> bool {
        self.is_eof()
            || matches!(
                self.peek_layout(),
                Some(LKind::LineEnd | LKind::Dedent | LKind::DocSep)
            )
            || matches!(
                self.peek_kind(),
                Some(TokenKind::Comma | TokenKind::Semi | TokenKind::RBrace)
            )
    }

    fn error_at_current(&mut self, code: &'static str, msg: impl Into<String>) {
        let span = self
            .peek_lt()
            .map(|t| t.span)
            .unwrap_or_else(|| Span::empty(self.src.len()));
        self.diagnostics
            .push(Diagnostic::error(code, msg).with_span(span));
    }

    fn error_at(&mut self, code: &'static str, span: Span, msg: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::error(code, msg).with_span(span));
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Option<Token> {
        if self.peek_kind() == Some(kind) {
            self.next_tok()
        } else {
            self.error_at_current("unexpected-token", format!("expected {what}"));
            None
        }
    }

    fn skip_to_entry_sync(&mut self) {
        while let Some(lt) = self.peek_lt() {
            match lt.kind {
                LKind::LineEnd | LKind::Dedent | LKind::DocSep => {
                    if matches!(lt.kind, LKind::LineEnd) {
                        self.next();
                    }
                    break;
                }
                LKind::Tok(tok)
                    if matches!(
                        tok.kind,
                        TokenKind::Comma
                            | TokenKind::Semi
                            | TokenKind::RBrace
                            | TokenKind::RBracket
                    ) =>
                {
                    if matches!(tok.kind, TokenKind::Comma | TokenKind::Semi) {
                        self.next();
                    }
                    break;
                }
                _ => {
                    if self.newline_before() {
                        break;
                    }
                    self.next();
                }
            }
        }
    }

    fn enter_depth(&mut self) -> bool {
        if self.depth >= MAX_PARSE_DEPTH {
            self.error_at_current(
                "budget-exceeded",
                format!("maximum syntax nesting depth ({MAX_PARSE_DEPTH}) exceeded"),
            );
            false
        } else {
            self.depth += 1;
            true
        }
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    // ─── Document ────────────────────────────────────────────────────────────

    fn parse_document(&mut self) -> Document {
        let start_span = self.peek_lt().map_or_else(|| Span::empty(0), |t| t.span);

        let mut amends = None;
        let mut as_schema = None;
        let mut imports = Vec::new();
        let mut decls = Vec::new();

        loop {
            self.eat_line_or_sep();
            if self.is_eof() || matches!(self.peek_layout(), Some(LKind::DocSep)) {
                break;
            }

            if amends.is_none()
                && matches!(
                    self.peek_kind(),
                    Some(TokenKind::KwAmends | TokenKind::KwExtends)
                )
                && !self.is_field_assign_at(self.pos)
            {
                amends = Some(self.parse_amends());
                continue;
            }
            if as_schema.is_none()
                && self.peek_kind() == Some(TokenKind::KwAs)
                && !self.is_field_assign_at(self.pos)
            {
                self.next();
                as_schema = Some(self.parse_expr(false));
                continue;
            }
            if self.peek_kind() == Some(TokenKind::KwImport) && !self.is_field_assign_at(self.pos) {
                if let Some(imp) = self.parse_import() {
                    imports.push(imp);
                }
                continue;
            }

            let is_decl = matches!(
                self.peek_kind(),
                Some(TokenKind::KwLet | TokenKind::KwFn | TokenKind::KwSchema)
            ) && !self.is_field_assign_at(self.pos)
                || (self.peek_kind() == Some(TokenKind::At)
                    && self.peek_kind_at(1) == Some(TokenKind::KwType));

            if !is_decl {
                break;
            }
            if let Some(entry) = self.parse_obj_entry() {
                decls.push(entry);
            } else {
                self.skip_to_entry_sync();
            }
        }

        self.eat_line_or_sep();
        let body = if self.is_eof() || matches!(self.peek_layout(), Some(LKind::DocSep)) {
            DocBody::Entries(decls)
        } else if self.looks_like_root_entries() {
            let mut entries = decls;
            while !self.is_eof() && !matches!(self.peek_layout(), Some(LKind::DocSep)) {
                let before = self.pos;
                if let Some(entry) = self.parse_obj_entry() {
                    entries.push(entry);
                } else {
                    self.skip_to_entry_sync();
                    if self.pos == before {
                        self.next();
                    }
                }
                self.eat_line_or_sep();
            }
            DocBody::Entries(entries)
        } else {
            let expr = self.parse_expr(true);
            self.eat_line_or_sep();
            if !self.is_eof() && !matches!(self.peek_layout(), Some(LKind::DocSep)) {
                self.error_at_current(
                    "unexpected-token",
                    "unexpected trailing tokens after root expression",
                );
                while !self.is_eof() && !matches!(self.peek_layout(), Some(LKind::DocSep)) {
                    self.next();
                }
            }
            DocBody::Expr { decls, expr }
        };

        let end_span = self.prev_span();
        Document {
            amends,
            as_schema,
            imports,
            body,
            span: start_span.merge(end_span),
        }
    }

    fn parse_amends(&mut self) -> Amends {
        let kw = self.next_tok().expect("amends/extends token");
        let path = self.parse_path_or_string("module path");
        self.eat_line_or_sep();
        Amends {
            path,
            span: kw.span.merge(self.prev_span()),
        }
    }

    fn parse_path_or_string(&mut self, what: &str) -> String {
        if let Some(s) = self.try_parse_plain_string_literal() {
            return s;
        }
        // Allow unquoted file paths like `extends base.mica` or `extends ./shared/base.mica`
        let start = self.pos;
        let mut first_span: Option<Span> = None;
        let mut last_span: Option<Span> = None;
        while !self.at_entry_terminator() {
            let Some(tok) = self.next_tok() else {
                break;
            };
            if first_span.is_none() {
                first_span = Some(tok.span);
            }
            last_span = Some(tok.span);
        }
        if let (Some(f), Some(l)) = (first_span, last_span) {
            self.src[f.start..l.end].trim().to_owned()
        } else {
            let _ = start;
            self.error_at_current("unexpected-token", format!("expected {what}"));
            String::new()
        }
    }

    fn parse_import(&mut self) -> Option<Import> {
        let kw = self.next_tok()?;
        if self.peek_kind() == Some(TokenKind::LBrace) {
            self.next();
            let mut items = Vec::new();
            while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
                let name_tok = match self.peek() {
                    Some(t) if is_ident_or_kw(t.kind) => {
                        self.next();
                        t
                    }
                    _ => {
                        self.error_at_current("unexpected-token", "expected imported symbol name");
                        break;
                    }
                };
                let name = self.text(name_tok).to_owned();
                let alias = if self.peek_kind() == Some(TokenKind::KwAs) {
                    self.next();
                    match self.peek() {
                        Some(t) if is_ident_or_kw(t.kind) => {
                            self.next();
                            Some(self.text(t).to_owned())
                        }
                        _ => {
                            self.error_at_current("unexpected-token", "expected alias after `as`");
                            None
                        }
                    }
                } else {
                    None
                };
                items.push((name, alias));
                if self.peek_kind() == Some(TokenKind::Comma) {
                    self.next();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RBrace, "`}`");
            self.expect(TokenKind::KwFrom, "`from`");
            let path = self.parse_path_or_string("module path after `from`");
            return Some(Import {
                path,
                kind: ImportKind::Named(items),
                span: kw.span.merge(self.prev_span()),
            });
        }

        let path = self
            .try_parse_plain_string_literal()
            .unwrap_or_else(|| self.parse_unquoted_until_kw(TokenKind::KwAs));
        self.expect(TokenKind::KwAs, "`as`");
        let alias = match self.peek() {
            Some(t) if is_ident_or_kw(t.kind) => {
                self.next();
                self.text(t).to_owned()
            }
            _ => {
                self.error_at_current("unexpected-token", "expected alias identifier after `as`");
                "_".to_owned()
            }
        };
        Some(Import {
            path,
            kind: ImportKind::Alias(alias),
            span: kw.span.merge(self.prev_span()),
        })
    }

    fn parse_unquoted_until_kw(&mut self, stop: TokenKind) -> String {
        let mut first: Option<Span> = None;
        let mut last: Option<Span> = None;
        while !self.at_entry_terminator() && self.peek_kind() != Some(stop) {
            let Some(tok) = self.next_tok() else { break };
            if first.is_none() {
                first = Some(tok.span);
            }
            last = Some(tok.span);
        }
        match (first, last) {
            (Some(f), Some(l)) => self.src[f.start..l.end].trim().to_owned(),
            _ => String::new(),
        }
    }

    fn try_parse_plain_string_literal(&mut self) -> Option<String> {
        let tok = self.peek()?;
        match tok.kind {
            TokenKind::String | TokenKind::RawString => {
                self.next();
                Some(self.decode_string_token(tok))
            }
            _ => None,
        }
    }

    // ─── Entry / Root Disambiguation ─────────────────────────────────────────

    fn is_field_assign_at(&self, idx: usize) -> bool {
        let next = self.tokens.get(idx + 1).map(|t| t.kind);
        let next2 = self.tokens.get(idx + 2).map(|t| t.kind);
        matches!(
            next,
            Some(LKind::Tok(Token {
                kind: TokenKind::Colon | TokenKind::Eq | TokenKind::PlusEq,
                ..
            }))
        ) || (matches!(
            next,
            Some(LKind::Tok(Token {
                kind: TokenKind::Question,
                ..
            }))
        ) && matches!(
            next2,
            Some(LKind::Tok(Token {
                kind: TokenKind::Colon,
                ..
            }))
        ))
    }

    fn looks_like_root_entries(&self) -> bool {
        self.looks_like_obj_entry_at(self.pos, true)
    }

    fn looks_like_obj_entry_at(&self, idx: usize, at_root: bool) -> bool {
        let Some(LKind::Tok(tok)) = self.tokens.get(idx).map(|lt| lt.kind) else {
            return false;
        };
        match tok.kind {
            TokenKind::KwLet
            | TokenKind::KwFn
            | TokenKind::KwSchema
            | TokenKind::KwCheck
            | TokenKind::KwWhen
            | TokenKind::KwAs
            | TokenKind::Ellipsis => true,
            TokenKind::At => matches!(
                self.tokens.get(idx + 1).map(|lt| lt.kind),
                Some(LKind::Tok(Token {
                    kind: TokenKind::KwType,
                    ..
                }))
            ),
            TokenKind::Amp => {
                // `&anchor: value`
                matches!(
                    self.tokens.get(idx + 2).map(|lt| lt.kind),
                    Some(LKind::Tok(Token {
                        kind: TokenKind::Colon,
                        ..
                    }))
                )
            }
            TokenKind::KwFor => true,
            TokenKind::KwIf => {
                if !at_root {
                    return true;
                }
                self.root_if_is_entry(idx)
            }
            TokenKind::LBracket => self.is_computed_key_at(idx),
            TokenKind::LBrace => self.is_interp_key_at(idx),
            _ if is_field_key_start(tok.kind) => self.is_field_path_start_at(idx),
            _ => false,
        }
    }

    fn root_if_is_entry(&self, idx: usize) -> bool {
        let mut p = idx + 1;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(tok) = lt.kind {
                match tok.kind {
                    TokenKind::LParen => paren += 1,
                    TokenKind::RParen => paren = paren.saturating_sub(1),
                    TokenKind::LBracket => bracket += 1,
                    TokenKind::RBracket => bracket = bracket.saturating_sub(1),
                    TokenKind::LBrace if paren == 0 && bracket == 0 => break,
                    TokenKind::KwThen if paren == 0 && bracket == 0 => return false,
                    _ => {}
                }
            }
            p += 1;
        }
        let Some(after_then) = self.skip_balanced_braces(p) else {
            return false;
        };
        if !matches!(
            self.tokens.get(after_then).map(|lt| lt.kind),
            Some(LKind::Tok(Token {
                kind: TokenKind::KwElse,
                ..
            }))
        ) {
            return true;
        }
        let mut q = after_then + 1;
        while let Some(lt) = self.tokens.get(q) {
            if let LKind::Tok(tok) = lt.kind {
                if tok.kind == TokenKind::KwIf {
                    return self.root_if_is_entry(q);
                }
                if tok.kind == TokenKind::LBrace {
                    let Some(after_else) = self.skip_balanced_braces(q) else {
                        return false;
                    };
                    // Check if anything significant remains after `else { ... }`
                    let mut r = after_else;
                    while let Some(next_lt) = self.tokens.get(r) {
                        match next_lt.kind {
                            LKind::LineEnd | LKind::Dedent => r += 1,
                            LKind::DocSep => return false,
                            _ => return true,
                        }
                    }
                    return false;
                }
            }
            q += 1;
        }
        false
    }

    fn skip_balanced_braces(&self, start: usize) -> Option<usize> {
        if !matches!(
            self.tokens.get(start).map(|lt| lt.kind),
            Some(LKind::Tok(Token {
                kind: TokenKind::LBrace,
                ..
            }))
        ) {
            return None;
        }
        let mut depth = 0usize;
        let mut p = start;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(tok) = lt.kind {
                match tok.kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(p + 1);
                        }
                    }
                    _ => {}
                }
            }
            p += 1;
        }
        None
    }

    fn is_computed_key_at(&self, idx: usize) -> bool {
        let Some(LKind::Tok(Token {
            kind: TokenKind::LBracket,
            ..
        })) = self.tokens.get(idx).map(|lt| lt.kind)
        else {
            return false;
        };
        let mut depth = 0usize;
        let mut p = idx;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(tok) = lt.kind {
                match tok.kind {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => {
                        depth -= 1;
                        if depth == 0 {
                            let next = self.tokens.get(p + 1).map(|t| t.kind);
                            let next2 = self.tokens.get(p + 2).map(|t| t.kind);
                            return matches!(
                                next,
                                Some(LKind::Tok(Token {
                                    kind: TokenKind::Colon
                                        | TokenKind::Eq
                                        | TokenKind::PlusEq
                                        | TokenKind::LBrace
                                        | TokenKind::Dot,
                                    ..
                                }))
                            ) || (matches!(
                                next,
                                Some(LKind::Tok(Token {
                                    kind: TokenKind::Question,
                                    ..
                                }))
                            ) && matches!(
                                next2,
                                Some(LKind::Tok(Token {
                                    kind: TokenKind::Colon,
                                    ..
                                }))
                            ));
                        }
                    }
                    _ => {}
                }
            }
            p += 1;
        }
        false
    }

    fn is_interp_key_at(&self, idx: usize) -> bool {
        let Some(LKind::Tok(Token {
            kind: TokenKind::LBrace,
            ..
        })) = self.tokens.get(idx).map(|lt| lt.kind)
        else {
            return false;
        };
        let mut depth = 0usize;
        let mut p = idx;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(tok) = lt.kind {
                match tok.kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => {
                        depth -= 1;
                        if depth == 0 {
                            return matches!(
                                self.tokens.get(p + 1).map(|t| t.kind),
                                Some(LKind::Tok(Token {
                                    kind: TokenKind::Colon
                                        | TokenKind::Eq
                                        | TokenKind::PlusEq
                                        | TokenKind::Dot,
                                    ..
                                }))
                            );
                        }
                    }
                    _ => {}
                }
            }
            p += 1;
        }
        false
    }

    fn is_field_path_start_at(&self, mut idx: usize) -> bool {
        let Some(LKind::Tok(first)) = self.tokens.get(idx).map(|lt| lt.kind) else {
            return false;
        };
        if !is_field_key_start(first.kind) {
            return false;
        }
        if self.is_field_assign_at(idx) {
            return true;
        }
        if first.kind.is_keyword() {
            return false;
        }

        idx += 1;
        loop {
            match self.tokens.get(idx).map(|lt| lt.kind) {
                Some(LKind::Tok(Token {
                    kind: TokenKind::Colon | TokenKind::Eq | TokenKind::PlusEq,
                    ..
                })) => return true,
                Some(LKind::Tok(Token {
                    kind: TokenKind::Question,
                    ..
                })) if matches!(
                    self.tokens.get(idx + 1).map(|lt| lt.kind),
                    Some(LKind::Tok(Token {
                        kind: TokenKind::Colon,
                        ..
                    }))
                ) =>
                {
                    return true;
                }
                Some(LKind::Tok(Token {
                    kind: TokenKind::LBrace,
                    ..
                })) => {
                    if first.kind == TokenKind::Ident {
                        let name = self.text(first);
                        if idx == 1 {
                            return !name.chars().next().is_some_and(char::is_uppercase);
                        }
                    }
                    return true;
                }
                Some(LKind::Tok(Token {
                    kind: TokenKind::Dot,
                    ..
                })) => {
                    idx += 1;
                    match self.tokens.get(idx).map(|lt| lt.kind) {
                        Some(LKind::Tok(Token {
                            kind: TokenKind::LBracket,
                            ..
                        })) => {
                            let mut depth = 0usize;
                            while let Some(lt) = self.tokens.get(idx) {
                                if let LKind::Tok(t) = lt.kind {
                                    match t.kind {
                                        TokenKind::LBracket => depth += 1,
                                        TokenKind::RBracket => {
                                            depth -= 1;
                                            if depth == 0 {
                                                break;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                idx += 1;
                            }
                            idx += 1;
                        }
                        Some(LKind::Tok(t)) if is_field_key_start(t.kind) => {
                            idx += 1;
                        }
                        _ => return false,
                    }
                }
                _ => return false,
            }
        }
    }

    // ─── Object Entries ──────────────────────────────────────────────────────

    fn parse_obj_entry(&mut self) -> Option<ObjEntry> {
        if !self.enter_depth() {
            return None;
        }
        let res = self.parse_obj_entry_inner();
        self.leave_depth();
        res
    }

    fn parse_obj_entry_inner(&mut self) -> Option<ObjEntry> {
        let tok = self.peek()?;
        if !self.is_field_assign_at(self.pos) {
            match tok.kind {
                TokenKind::At if self.peek_kind_at(1) == Some(TokenKind::KwType) => {
                    return self.parse_type_decl();
                }
                TokenKind::Amp => return self.parse_anchor_decl(),
                TokenKind::KwAs => {
                    let kw = self.next_tok()?;
                    let schema = self.parse_expr(false);
                    let span = kw.span.merge(schema.span);
                    return Some(ObjEntry::AsSchema { schema, span });
                }
                TokenKind::KwLet => return self.parse_let_entry(),
                TokenKind::KwFn => return self.parse_fn_entry(),
                TokenKind::KwSchema => return self.parse_schema_entry(),
                TokenKind::KwCheck => return self.parse_check_entry(),
                TokenKind::KwWhen => return self.parse_when_entries(),
                TokenKind::Ellipsis => {
                    let dots = self.next_tok()?;
                    let expr = self.parse_expr(true);
                    let span = dots.span.merge(expr.span);
                    return Some(ObjEntry::Spread { expr, span });
                }
                TokenKind::KwIf => return self.parse_if_entries(),
                TokenKind::KwFor => return self.parse_for_entry(),
                _ => {}
            }
        }
        self.parse_field_entry()
    }

    fn parse_anchor_decl(&mut self) -> Option<ObjEntry> {
        let amp = self.next_tok()?;
        let name = self.parse_ident_or_kw("anchor name after `&`")?;
        self.expect(TokenKind::Colon, "`:` after anchor name");
        let value = self.parse_data_value(false);
        let span = amp.span.merge(value.span);
        Some(ObjEntry::Anchor { name, value, span })
    }

    fn parse_type_decl(&mut self) -> Option<ObjEntry> {
        let at = self.next_tok()?;
        self.next_tok()?; // type
        let name = self.parse_ident_or_kw("type name after `@type`")?;
        self.expect(TokenKind::LParen, "`(` after type name");
        let mut fields = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RParen) {
            if let Some(se) = self.parse_schema_member(true) {
                fields.push(se);
            } else {
                self.skip_to_entry_sync();
            }
            if matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi)) {
                self.next();
            } else {
                break;
            }
        }
        let end = self
            .expect(TokenKind::RParen, "`)` closing `@type`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        Some(ObjEntry::TypeDecl {
            name,
            fields,
            span: at.span.merge(end),
        })
    }

    fn parse_let_entry(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let name = self.parse_ident_or_kw("variable name after `let`")?;
        let constraint = if self.peek_kind() == Some(TokenKind::Colon) {
            self.next();
            Some(self.parse_schema_type_expr(false))
        } else {
            None
        };
        self.expect(TokenKind::Eq, "`=` in `let` binding");
        let value = self.parse_expr(true);
        let span = kw.span.merge(value.span);
        Some(ObjEntry::Let {
            name,
            constraint,
            value,
            span,
        })
    }

    fn parse_fn_entry(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let name = self.parse_ident_or_kw("function name after `fn`")?;
        let params = self.parse_param_list();
        let ret = if self.peek_kind() == Some(TokenKind::Colon) {
            self.next();
            Some(self.parse_expr_no_lambda(false))
        } else {
            None
        };
        let body = if matches!(self.peek_kind(), Some(TokenKind::FatArrow | TokenKind::Eq)) {
            self.next();
            self.parse_expr(true)
        } else if self.peek_kind() == Some(TokenKind::LBrace) {
            self.parse_object_expr()
        } else {
            self.error_at_current(
                "unexpected-token",
                "expected `=>`, `=`, or `{` for function body",
            );
            Expr::new(ExprKind::Null, self.prev_span())
        };
        let span = kw.span.merge(body.span);
        Some(ObjEntry::Fn {
            name,
            params,
            ret,
            body,
            span,
        })
    }

    fn parse_param_list(&mut self) -> Vec<Param> {
        let mut params = Vec::new();
        if self.expect(TokenKind::LParen, "`(`").is_none() {
            return params;
        }
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RParen) {
            let Some(name_tok) = self.peek() else { break };
            let name = if is_ident_or_kw(name_tok.kind) {
                self.next();
                self.text(name_tok).to_owned()
            } else {
                self.error_at_current("unexpected-token", "expected parameter name");
                break;
            };
            let constraint = if self.peek_kind() == Some(TokenKind::Colon) {
                self.next();
                Some(self.parse_schema_type_expr(false))
            } else {
                None
            };
            let default = if self.peek_kind() == Some(TokenKind::Eq) {
                self.next();
                Some(self.parse_expr(false))
            } else {
                None
            };
            params.push(Param {
                name,
                constraint,
                default,
                span: name_tok.span.merge(self.prev_span()),
            });
            if self.peek_kind() == Some(TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "`)`");
        params
    }

    fn parse_schema_entry(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let name = self.parse_ident_or_kw("schema name")?;
        let mut extends = Vec::new();
        if self.peek_kind() == Some(TokenKind::KwExtends) {
            self.next();
            loop {
                extends.push(self.parse_expr(false));
                if self.peek_kind() == Some(TokenKind::Comma) {
                    self.next();
                } else {
                    break;
                }
            }
        }

        let mut entries = Vec::new();
        if self.peek_kind() == Some(TokenKind::Colon) {
            // Indented schema block: `schema Service:`
            self.next();
            self.eat_line_or_sep();
            if matches!(self.peek_layout(), Some(LKind::Indent)) {
                self.next();
                while !self.is_eof()
                    && !matches!(self.peek_layout(), Some(LKind::Dedent | LKind::DocSep))
                {
                    let before = self.pos;
                    if let Some(se) = self.parse_schema_member(false) {
                        entries.push(se);
                    } else {
                        self.skip_to_entry_sync();
                        if self.pos == before {
                            self.next();
                        }
                    }
                    self.eat_line_or_sep();
                }
                if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                    self.next();
                }
            }
        } else {
            // Braced schema block: `schema Service { ... }`
            let lbrace = self.expect(TokenKind::LBrace, "`:` or `{` in schema definition");
            if lbrace.is_some() {
                while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
                    let before = self.pos;
                    if let Some(se) = self.parse_schema_member(false) {
                        entries.push(se);
                    } else {
                        self.skip_to_entry_sync();
                        if self.pos == before {
                            self.next();
                        }
                    }
                    self.eat_line_or_sep();
                }
                self.expect(TokenKind::RBrace, "`}` closing schema");
            }
        }
        let span = kw.span.merge(self.prev_span());
        Some(ObjEntry::Schema {
            name,
            extends,
            entries,
            span,
        })
    }

    fn parse_schema_member(&mut self, inline_mode: bool) -> Option<SchemaEntry> {
        let tok = self.peek()?;
        if tok.kind == TokenKind::Ellipsis {
            self.next();
            return Some(SchemaEntry::Open { span: tok.span });
        }
        if tok.kind == TokenKind::KwCheck && !self.is_field_assign_at(self.pos) {
            self.next();
            let cond = self.parse_expr(true);
            let message = if self.peek_kind() == Some(TokenKind::Colon) {
                self.next();
                Some(self.parse_data_value(inline_mode))
            } else {
                None
            };
            let span = tok.span.merge(self.prev_span());
            return Some(SchemaEntry::Check {
                cond,
                message,
                span,
            });
        }
        if tok.kind == TokenKind::KwWhen && !self.is_field_assign_at(self.pos) {
            self.next();
            let cond = self.parse_expr(false);
            self.expect(TokenKind::Colon, "`:` after `when` condition");
            self.eat_line_or_sep();
            let mut checks = Vec::new();
            if matches!(self.peek_layout(), Some(LKind::Indent)) {
                self.next();
                while !self.is_eof()
                    && !matches!(self.peek_layout(), Some(LKind::Dedent | LKind::DocSep))
                {
                    if let Some(se) = self.parse_schema_member(false) {
                        checks.push(se);
                    } else {
                        self.skip_to_entry_sync();
                    }
                    self.eat_line_or_sep();
                }
                if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                    self.next();
                }
            } else if let Some(se) = self.parse_schema_member(inline_mode) {
                checks.push(se);
            }
            return Some(SchemaEntry::When {
                cond,
                checks,
                span: tok.span.merge(self.prev_span()),
            });
        }

        let key = self.parse_single_field_key()?;
        let (name, name_span) = match key {
            FieldKey::Ident(n, s) | FieldKey::Str(n, s) => (n, s),
            other => {
                self.error_at(
                    "unexpected-token",
                    other.span(),
                    "schema field names must be identifiers or string literals",
                );
                return None;
            }
        };
        let optional = if self.peek_kind() == Some(TokenKind::Question) {
            self.next();
            true
        } else {
            false
        };
        self.expect(TokenKind::Colon, "`:` after schema field name");

        // Handle schema URL / bare template default like `url: https://{name}.{env}.internal:{port}`
        let (constraint, default) = if self.looks_like_bare_schema_template() {
            let tmpl = self.parse_bare_data_until_eq_or_end(inline_mode);
            (
                Some(Expr::new(ExprKind::Ident("text".to_owned()), name_span)),
                Some(tmpl),
            )
        } else {
            let c = self.parse_schema_type_expr(inline_mode);
            let def = if self.peek_kind() == Some(TokenKind::Eq) {
                self.next();
                Some(self.parse_schema_default_value(inline_mode))
            } else {
                None
            };
            (Some(c), def)
        };

        Some(SchemaEntry::Field {
            name,
            name_span,
            optional,
            constraint,
            default,
            span: name_span.merge(self.prev_span()),
        })
    }

    fn looks_like_bare_schema_template(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        if tok.kind == TokenKind::Ident
            && self.peek_kind_at(1) == Some(TokenKind::Colon)
            && !matches!(
                self.text(tok),
                "text"
                    | "int"
                    | "float"
                    | "number"
                    | "bool"
                    | "null"
                    | "any"
                    | "duration"
                    | "size"
                    | "timestamp"
                    | "bytes"
            )
        {
            // e.g. `https://...`
            return true;
        }
        false
    }

    fn parse_bare_data_until_eq_or_end(&mut self, inline_mode: bool) -> Expr {
        self.parse_data_value(inline_mode)
    }

    fn parse_schema_default_value(&mut self, inline_mode: bool) -> Expr {
        if inline_mode {
            // In `@type User(role: admin | user = user)`: stop before `,` or `)`
            if self.peek_kind() == Some(TokenKind::LBracket)
                || self.peek_kind() == Some(TokenKind::LBrace)
                || matches!(
                    self.peek_kind(),
                    Some(
                        TokenKind::String
                            | TokenKind::RawString
                            | TokenKind::StringStart
                            | TokenKind::Bytes
                    )
                )
            {
                self.parse_expr(true)
            } else {
                self.parse_bare_data_in_delim(&[
                    TokenKind::Comma,
                    TokenKind::Semi,
                    TokenKind::RParen,
                ])
            }
        } else {
            self.parse_data_value(false)
        }
    }

    /// Parses a schema type / constraint expression:
    /// - `[T]` (list type), `{K: V}` (map type)
    /// - `int 1..65535`, `int > 0`, `duration 100ms..30s`, `size <= 4GiB`
    /// - `text, len >= 2, match /^[a-z0-9-]+$/`
    /// - `dev | staging | prod`
    /// - `T?`
    /// - `Int(1..=65535)`, `List<String>(len >= 1, unique)`, `Int where _ % 2 == 0`
    fn parse_schema_type_expr(&mut self, inline_mode: bool) -> Expr {
        let mut lhs = self.parse_schema_type_union(inline_mode);

        // Comma-separated trailing predicates: `text, len >= 2, match /^[a-z]+$/`
        // Note: in `@type(...)` (`inline_mode`), `,` separates fields, UNLESS next token is a predicate!
        if !inline_mode || self.looks_like_comma_predicate() {
            let mut extra_preds = Vec::new();
            while self.peek_kind() == Some(TokenKind::Comma) && self.looks_like_comma_predicate() {
                self.next(); // ','
                extra_preds.push(self.parse_call_arg());
            }
            if !extra_preds.is_empty() {
                let end = extra_preds.last().map_or(lhs.span, |a| match a {
                    CallArg::Expr(e) => e.span,
                    CallArg::Pred(_, s) => *s,
                });
                let span = lhs.span.merge(end);
                lhs = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(lhs),
                        args: extra_preds,
                    },
                    span,
                );
            }
        }

        if self.peek_kind() == Some(TokenKind::KwWhere) {
            self.next();
            let pred = self.parse_bp(14, false);
            let span = lhs.span.merge(pred.span);
            lhs = Expr::new(
                ExprKind::Where {
                    base: Box::new(lhs),
                    pred: Box::new(pred),
                },
                span,
            );
        }

        lhs
    }

    fn looks_like_comma_predicate(&self) -> bool {
        let Some(tok) = self.peek_at(1) else {
            return false;
        };
        if token_to_cmp(tok.kind).is_some() {
            return true;
        }
        if tok.kind == TokenKind::Ident {
            let name = self.text(tok);
            let next2 = self.peek_kind_at(2);
            if name == "unique" && next2 != Some(TokenKind::Colon) {
                return true;
            }
            if name == "len" && next2.and_then(token_to_cmp).is_some() {
                return true;
            }
            if matches!(
                name,
                "match" | "matches" | "starts_with" | "ends_with" | "contains"
            ) && next2 != Some(TokenKind::Colon)
            {
                return true;
            }
        }
        false
    }

    fn parse_schema_type_union(&mut self, _inline_mode: bool) -> Expr {
        let mut lhs = self.parse_schema_type_atom();
        while self.peek_kind() == Some(TokenKind::Pipe) {
            self.next();
            let rhs = self.parse_schema_type_atom();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op: BinaryOp::Union,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        while self.peek_kind() == Some(TokenKind::Amp) {
            self.next();
            let rhs = self.parse_schema_type_atom();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op: BinaryOp::Unify,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        lhs
    }

    fn parse_schema_type_atom(&mut self) -> Expr {
        let Some(tok) = self.peek() else {
            self.error_at_current("unexpected-token", "expected type or constraint");
            return Expr::new(ExprKind::Null, self.prev_span());
        };

        let mut base = match tok.kind {
            TokenKind::LBracket => {
                // `[T]` list type shorthand
                let open = self.next_tok().expect("[");
                let elem = self.parse_schema_type_union(true);
                let close = self
                    .expect(TokenKind::RBracket, "`]` closing list type")
                    .map_or(elem.span, |t| t.span);
                Expr::new(
                    ExprKind::ListType {
                        elem: Box::new(elem),
                    },
                    open.span.merge(close),
                )
            }
            TokenKind::LBrace => {
                // `{K: V}` map type shorthand
                let open = self.next_tok().expect("{");
                let key = self.parse_schema_type_union(true);
                self.expect(TokenKind::Colon, "`:` in `{K: V}` map type");
                let val = self.parse_schema_type_union(true);
                let close = self
                    .expect(TokenKind::RBrace, "`}` closing map type")
                    .map_or(val.span, |t| t.span);
                Expr::new(
                    ExprKind::MapType {
                        key: Box::new(key),
                        val: Box::new(val),
                    },
                    open.span.merge(close),
                )
            }
            TokenKind::LParen => {
                self.next();
                let inner = self.parse_schema_type_union(true);
                let close = self
                    .expect(TokenKind::RParen, "`)`")
                    .map_or(inner.span, |t| t.span);
                Expr::new(inner.kind, tok.span.merge(close))
            }
            TokenKind::Ident => {
                let name = self.text(tok).to_owned();
                if !is_builtin_type_name(&name)
                    && !name.chars().next().is_some_and(char::is_uppercase)
                    && !matches!(
                        self.peek_kind_at(1),
                        Some(TokenKind::LParen | TokenKind::Lt | TokenKind::Dot)
                    )
                {
                    // Lowercase enum label like `dev | staging | prod` -> String("dev")
                    self.next();
                    Expr::new(ExprKind::String(name), tok.span)
                } else {
                    self.next();
                    let mut expr = Expr::new(ExprKind::Ident(name.clone()), tok.span);
                    if self.peek_kind() == Some(TokenKind::Lt)
                        && matches!(name.as_str(), "List" | "Map")
                    {
                        let (type_args, end) = self.parse_generic_args();
                        expr = Expr::new(
                            ExprKind::GenericType {
                                name,
                                args: type_args,
                            },
                            tok.span.merge(end),
                        );
                    }
                    while self.peek_kind() == Some(TokenKind::Dot) {
                        self.next();
                        let field = self
                            .parse_ident_or_kw("member name after `.`")
                            .unwrap_or_default();
                        let span = expr.span.merge(self.prev_span());
                        expr = Expr::new(
                            ExprKind::FieldAccess {
                                target: Box::new(expr),
                                field,
                                optional: false,
                            },
                            span,
                        );
                    }
                    expr
                }
            }
            _ => self.parse_bp(15, false),
        };

        // Optional call constraints `Int(1..=65535)` or space-separated range/predicate `int 1..65535` / `int > 0`
        if self.peek_kind() == Some(TokenKind::LParen) {
            let (args, end) = self.parse_call_args();
            let span = base.span.merge(end);
            base = Expr::new(
                ExprKind::Call {
                    callee: Box::new(base),
                    args,
                },
                span,
            );
        } else if self.looks_like_inline_type_constraint() {
            let arg = self.parse_call_arg();
            let end = match &arg {
                CallArg::Expr(e) => e.span,
                CallArg::Pred(_, s) => *s,
            };
            let span = base.span.merge(end);
            base = Expr::new(
                ExprKind::Call {
                    callee: Box::new(base),
                    args: vec![arg],
                },
                span,
            );
        }

        if self.peek_kind() == Some(TokenKind::Question) {
            let q = self.next_tok().expect("?");
            let span = base.span.merge(q.span);
            base = Expr::new(
                ExprKind::Unary {
                    op: UnaryOp::Nullable,
                    expr: Box::new(base),
                },
                span,
            );
        }

        base
    }

    fn looks_like_inline_type_constraint(&self) -> bool {
        let Some(k) = self.peek_kind() else {
            return false;
        };
        if token_to_cmp(k).is_some() {
            return true;
        }
        // Range like `1..65535`, `100ms..30s`, `0..=100`
        if matches!(
            k,
            TokenKind::Int
                | TokenKind::Float
                | TokenKind::Duration
                | TokenKind::Size
                | TokenKind::Minus
        ) {
            let mut p = 1;
            if k == TokenKind::Minus {
                p = 2;
            }
            if matches!(
                self.peek_kind_at(p),
                Some(TokenKind::DotDot | TokenKind::DotDotEq | TokenKind::DotDotLt)
            ) {
                return true;
            }
        }
        false
    }

    fn parse_check_entry(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let cond = self.parse_expr(true);
        let message = if self.peek_kind() == Some(TokenKind::Colon) {
            self.next();
            Some(self.parse_data_value(false))
        } else {
            None
        };
        Some(ObjEntry::Check {
            cond,
            message,
            span: kw.span.merge(self.prev_span()),
        })
    }

    fn parse_when_entries(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let cond = self.parse_expr(false);
        self.expect(TokenKind::Colon, "`:` after `when` condition");
        let then_entries = self.parse_block_or_single_entries();
        self.eat_line_or_sep();
        let else_branch = if self.peek_kind() == Some(TokenKind::KwElse) {
            self.next();
            if self.peek_kind() == Some(TokenKind::KwWhen)
                || self.peek_kind() == Some(TokenKind::KwIf)
            {
                let nested = if self.peek_kind() == Some(TokenKind::KwWhen) {
                    self.parse_when_entries()?
                } else {
                    self.parse_if_entries()?
                };
                Some(Box::new(ElseEntries::If(Box::new(nested))))
            } else {
                self.expect(TokenKind::Colon, "`:` after `else`");
                let els = self.parse_block_or_single_entries();
                Some(Box::new(ElseEntries::Block(els)))
            }
        } else {
            None
        };
        Some(ObjEntry::If {
            cond,
            then_entries,
            else_branch,
            span: kw.span.merge(self.prev_span()),
        })
    }

    fn parse_block_or_single_entries(&mut self) -> Vec<ObjEntry> {
        self.eat_line_or_sep();
        if matches!(self.peek_layout(), Some(LKind::Indent)) {
            self.next();
            let entries = self.parse_indented_entries();
            if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                self.next();
            }
            entries
        } else if self.peek_kind() == Some(TokenKind::LBrace) {
            self.parse_braced_entries().unwrap_or_default()
        } else if let Some(single) = self.parse_obj_entry() {
            vec![single]
        } else {
            Vec::new()
        }
    }

    fn parse_if_entries(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let cond = self.parse_expr(false);
        let then_entries = if self.peek_kind() == Some(TokenKind::Colon) {
            self.next();
            self.parse_block_or_single_entries()
        } else {
            self.parse_braced_entries()?
        };
        let else_branch = if self.peek_kind() == Some(TokenKind::KwElse) {
            self.next();
            if self.peek_kind() == Some(TokenKind::KwIf) {
                let nested = self.parse_if_entries()?;
                Some(Box::new(ElseEntries::If(Box::new(nested))))
            } else if self.peek_kind() == Some(TokenKind::Colon) {
                self.next();
                Some(Box::new(ElseEntries::Block(
                    self.parse_block_or_single_entries(),
                )))
            } else {
                let entries = self.parse_braced_entries()?;
                Some(Box::new(ElseEntries::Block(entries)))
            }
        } else {
            None
        };
        Some(ObjEntry::If {
            cond,
            then_entries,
            else_branch,
            span: kw.span.merge(self.prev_span()),
        })
    }

    fn parse_for_entry(&mut self) -> Option<ObjEntry> {
        let kw = self.next_tok()?;
        let first_var = self.parse_ident_or_kw("loop variable after `for`")?;
        let (key_var, val_var) = if self.peek_kind() == Some(TokenKind::Comma) {
            self.next();
            let second = self.parse_ident_or_kw("second loop variable")?;
            (Some(first_var), second)
        } else {
            (None, first_var)
        };
        self.expect(TokenKind::KwIn, "`in` in `for` comprehension");
        let iter = self.parse_expr_no_lambda(false);
        let filter = if self.peek_kind() == Some(TokenKind::KwIf) {
            self.next();
            Some(self.parse_expr_no_lambda(false))
        } else {
            None
        };

        if self.peek_kind() == Some(TokenKind::Colon) {
            // Indented block form: `for i, r in regions:`
            self.next();
            let block_entries = self.parse_block_or_single_entries();
            let span = kw.span.merge(self.prev_span());
            return Some(ObjEntry::For {
                key_var,
                val_var,
                iter,
                filter,
                key_expr: None,
                val_expr: None,
                block_entries,
                span,
            });
        }

        self.expect(TokenKind::FatArrow, "`=>` or `:` in `for` comprehension");
        let key_expr = self.parse_single_field_key()?;
        self.expect(TokenKind::Colon, "`:` in `for` object comprehension");
        let val_expr = self.parse_expr(true);
        let span = kw.span.merge(val_expr.span);
        Some(ObjEntry::For {
            key_var,
            val_var,
            iter,
            filter,
            key_expr: Some(key_expr),
            val_expr: Some(val_expr),
            block_entries: Vec::new(),
            span,
        })
    }

    fn parse_field_entry(&mut self) -> Option<ObjEntry> {
        let first_key = self.parse_single_field_key()?;
        let start_span = first_key.span();
        let mut path = vec![first_key];
        while self.peek_kind() == Some(TokenKind::Dot) {
            self.next();
            let seg = self.parse_single_field_key()?;
            path.push(seg);
        }

        if self.peek_kind() == Some(TokenKind::LBrace) {
            let block = self.parse_object_expr();
            let span = start_span.merge(block.span);
            return Some(ObjEntry::Field {
                path,
                optional: false,
                mode: FieldMode::Block,
                anchor: None,
                constraint: None,
                value: Some(block),
                span,
            });
        }

        if self.peek_kind() == Some(TokenKind::Eq) {
            self.next();
            let val = self.parse_expr(true);
            let span = start_span.merge(val.span);
            return Some(ObjEntry::Field {
                path,
                optional: false,
                mode: FieldMode::Expr,
                anchor: None,
                constraint: None,
                value: Some(val),
                span,
            });
        }

        if self.peek_kind() == Some(TokenKind::PlusEq) {
            self.next();
            let val = self.parse_data_value(false);
            let span = start_span.merge(val.span);
            return Some(ObjEntry::Field {
                path,
                optional: false,
                mode: FieldMode::Append,
                anchor: None,
                constraint: None,
                value: Some(val),
                span,
            });
        }

        let optional = if self.peek_kind() == Some(TokenKind::Question) {
            self.next();
            true
        } else {
            false
        };

        self.expect(TokenKind::Colon, "`:`, `=`, `+=`, or `{` after field name");

        // Optional inline anchor `&name` right after `:`
        let mut anchor = None;
        if self.peek_kind() == Some(TokenKind::Amp) {
            self.next();
            anchor = self.parse_ident_or_kw("anchor name after `&`");
        }

        // Check if this is an inline/root typed field (`port: Int(1..=65535) = 8080`, `nick: String? = null`, `env: "dev" | "prod" = "prod"`)
        if optional || self.looks_like_typed_field_value() {
            let lhs = self.parse_schema_type_expr(false);
            let (constraint, value) = if self.peek_kind() == Some(TokenKind::Eq) {
                self.next();
                let rhs = self.parse_expr(true);
                (Some(lhs), Some(rhs))
            } else {
                (None, Some(lhs))
            };
            let end_span = value.as_ref().map_or_else(|| self.prev_span(), |e| e.span);
            return Some(ObjEntry::Field {
                path,
                optional,
                mode: FieldMode::Expr,
                anchor,
                constraint,
                value,
                span: start_span.merge(end_span),
            });
        }

        // Data mode (`:`): indented block, `-` list, `{...}`, `[...]`, `@Type[...]`, `*anchor`, or bare/quoted scalar/string
        let value = self.parse_data_value(false);
        let span = start_span.merge(value.span);
        Some(ObjEntry::Field {
            path,
            optional,
            mode: FieldMode::Data,
            anchor,
            constraint: None,
            value: Some(value),
            span,
        })
    }

    /// Detects typed field declarations inside objects (compatibility with `port: Int(1..=65535) = 8080`,
    /// `env: "dev" | "prod" = "prod"`, `tags: [text] = []`, etc.).
    fn looks_like_typed_field_value(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match tok.kind {
            TokenKind::Ident => {
                let name = self.text(tok);
                let is_cap_type = matches!(
                    name,
                    "Any"
                        | "Null"
                        | "Bool"
                        | "Int"
                        | "Float"
                        | "Number"
                        | "String"
                        | "Duration"
                        | "Size"
                        | "Timestamp"
                        | "Bytes"
                        | "List"
                        | "Map"
                );
                if is_cap_type {
                    return matches!(
                        self.peek_kind_at(1),
                        Some(
                            TokenKind::LParen
                                | TokenKind::Lt
                                | TokenKind::Question
                                | TokenKind::KwWhere
                                | TokenKind::Pipe
                                | TokenKind::Amp
                                | TokenKind::Eq
                                | TokenKind::Comma
                        )
                    ) || self.has_top_level_eq_on_line();
                }
                let is_lower_type = matches!(
                    name,
                    "any"
                        | "null"
                        | "bool"
                        | "int"
                        | "float"
                        | "number"
                        | "text"
                        | "duration"
                        | "size"
                        | "timestamp"
                        | "bytes"
                );
                if is_lower_type {
                    return self.has_top_level_eq_on_line();
                }
                false
            }
            TokenKind::String | TokenKind::RawString => {
                matches!(self.peek_kind_at(1), Some(TokenKind::Pipe | TokenKind::Amp))
            }
            TokenKind::LBracket => {
                // `[text] = ...` vs `[1, 2, 3]`
                self.has_top_level_eq_on_line()
            }
            _ => false,
        }
    }

    fn has_top_level_eq_on_line(&self) -> bool {
        let mut p = self.pos;
        let mut depth = 0usize;
        while let Some(lt) = self.tokens.get(p) {
            if lt.newline_before && p > self.pos && depth == 0 {
                return false;
            }
            match lt.kind {
                LKind::LineEnd | LKind::Dedent | LKind::DocSep if depth == 0 => return false,
                LKind::Tok(t) => match t.kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                    TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                        if depth == 0 {
                            return false;
                        }
                        depth -= 1;
                    }
                    TokenKind::Eq if depth == 0 => return true,
                    _ => {}
                },
                _ => {}
            }
            p += 1;
        }
        false
    }

    // ─── Data Value Parsing ──────────────────────────────────────────────────

    fn parse_data_value(&mut self, inline_mode: bool) -> Expr {
        if !self.enter_depth() {
            return Expr::new(ExprKind::Null, self.prev_span());
        }
        let res = self.parse_data_value_inner(inline_mode);
        self.leave_depth();
        res
    }

    fn parse_data_value_inner(&mut self, inline_mode: bool) -> Expr {
        // 1. Indented block after `key:\n`
        if !inline_mode && matches!(self.peek_layout(), Some(LKind::Indent)) {
            let start = self
                .peek_lt()
                .map_or_else(|| self.prev_span(), |lt| lt.span);
            self.next(); // Indent
            let expr = if self.is_dash_list_start() {
                self.parse_block_list(start)
            } else {
                let entries = self.parse_indented_entries();
                Expr::new(ExprKind::Object(entries), start.merge(self.prev_span()))
            };
            if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                self.next();
            }
            return expr;
        }

        // Empty block value (newline with no indent!)
        if self.at_entry_terminator() {
            return Expr::new(ExprKind::Null, self.prev_span());
        }

        let tok = match self.peek() {
            Some(t) => t,
            None => return Expr::new(ExprKind::Null, self.prev_span()),
        };

        // 2. Inline anchor `&name value`
        if tok.kind == TokenKind::Amp {
            self.next();
            let name = self
                .parse_ident_or_kw("anchor name")
                .unwrap_or_else(|| "_".to_owned());
            let inner = self.parse_data_value(inline_mode);
            let span = tok.span.merge(inner.span);
            return Expr::new(
                ExprKind::Anchored {
                    name,
                    value: Box::new(inner),
                },
                span,
            );
        }

        // 3. Anchor reference `*name` (with optional `+ { ... }` / `with { ... }`)
        if tok.kind == TokenKind::Star {
            return self.parse_expr(true);
        }

        // 4. Typed table / schema application `@Type[...]` or `@Type { ... }`
        if tok.kind == TokenKind::At {
            return self.parse_at_expr(inline_mode);
        }

        // 5. Explicit collections or quoted strings/bytes
        if matches!(
            tok.kind,
            TokenKind::LBrace
                | TokenKind::LBracket
                | TokenKind::String
                | TokenKind::RawString
                | TokenKind::MultilineString
                | TokenKind::RawMultilineString
                | TokenKind::StringStart
                | TokenKind::Bytes
        ) {
            return self.parse_data_collection_or_expr(inline_mode);
        }

        // 6. Capitalized SchemaApply `Service { ... }` or `Service:\n  ...`
        if tok.kind == TokenKind::Ident
            && self
                .text(tok)
                .chars()
                .next()
                .is_some_and(char::is_uppercase)
            && matches!(self.peek_kind_at(1), Some(TokenKind::LBrace))
        {
            return self.parse_expr(true);
        }

        // 7. Bare unquoted data value (scalar or bare text with optional `{expr}` interpolation)
        let stop_kinds: &[TokenKind] = if inline_mode {
            &[
                TokenKind::Comma,
                TokenKind::Semi,
                TokenKind::RBrace,
                TokenKind::RBracket,
            ]
        } else {
            &[TokenKind::Comma, TokenKind::Semi, TokenKind::RBrace]
        };
        self.parse_bare_data_in_delim(stop_kinds)
    }

    fn parse_data_collection_or_expr(&mut self, _inline_mode: bool) -> Expr {
        let Some(tok) = self.peek() else {
            return Expr::new(ExprKind::Null, self.prev_span());
        };
        if tok.kind == TokenKind::LBracket {
            return self.parse_data_list_expr();
        }
        self.parse_expr(true)
    }

    fn parse_data_list_expr(&mut self) -> Expr {
        let open = self.next_tok().expect("[");
        let mut items = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBracket) {
            let before = self.pos;
            match self.peek_kind() {
                Some(TokenKind::Ellipsis) => {
                    let dots = self.next_tok().expect("...");
                    let e = self.parse_expr(true);
                    let span = dots.span.merge(e.span);
                    items.push(ListItem::Spread(e, span));
                }
                Some(TokenKind::KwFor) | Some(TokenKind::KwIf) => {
                    items.push(self.parse_list_item());
                }
                _ => {
                    let val = self.parse_data_value(true);
                    items.push(ListItem::Expr(val));
                }
            }
            while matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi)) {
                self.next();
            }
            if self.pos == before && self.peek_kind() != Some(TokenKind::RBracket) {
                self.next();
            }
        }
        let close = self
            .expect(TokenKind::RBracket, "`]`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        Expr::new(ExprKind::List(items), open.span.merge(close))
    }

    fn parse_at_expr(&mut self, inline_mode: bool) -> Expr {
        let at = self.next_tok().expect("@");
        let name = self
            .parse_ident_or_kw("type/schema name after `@`")
            .unwrap_or_default();
        let mut schema = Expr::new(ExprKind::Ident(name), at.span.merge(self.prev_span()));
        while self.peek_kind() == Some(TokenKind::Dot) {
            self.next();
            let f = self
                .parse_ident_or_kw("member name after `.`")
                .unwrap_or_default();
            let span = schema.span.merge(self.prev_span());
            schema = Expr::new(
                ExprKind::FieldAccess {
                    target: Box::new(schema),
                    field: f,
                    optional: false,
                },
                span,
            );
        }

        if self.peek_kind() == Some(TokenKind::LBracket) {
            // Tabular array: `@User[ 1, Alice, admin; 2, Bob ]`
            self.next(); // '['
            let mut rows = Vec::new();
            while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBracket) {
                let mut row = Vec::new();
                while !self.is_eof()
                    && !matches!(
                        self.peek_kind(),
                        Some(TokenKind::RBracket | TokenKind::Semi)
                    )
                {
                    if !row.is_empty() && self.newline_before() {
                        break;
                    }
                    let cell = self.parse_tabular_cell();
                    row.push(cell);
                    if self.peek_kind() == Some(TokenKind::Comma) {
                        self.next();
                        if matches!(
                            self.peek_kind(),
                            Some(TokenKind::Semi | TokenKind::RBracket)
                        ) {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                if !row.is_empty() {
                    rows.push(row);
                }
                while self.peek_kind() == Some(TokenKind::Semi) {
                    self.next();
                }
            }
            let close = self
                .expect(TokenKind::RBracket, "`]` closing tabular array")
                .map_or_else(|| self.prev_span(), |t| t.span);
            return Expr::new(
                ExprKind::Tabular {
                    schema: Box::new(schema),
                    rows,
                },
                at.span.merge(close),
            );
        }

        if self.peek_kind() == Some(TokenKind::LBrace) {
            let entries = self.parse_braced_entries().unwrap_or_default();
            return Expr::new(
                ExprKind::SchemaApply {
                    schema: Box::new(schema),
                    entries,
                },
                at.span.merge(self.prev_span()),
            );
        }

        if !inline_mode && self.peek_kind() == Some(TokenKind::Colon) {
            self.next();
            let entries = self.parse_block_or_single_entries();
            return Expr::new(
                ExprKind::SchemaApply {
                    schema: Box::new(schema),
                    entries,
                },
                at.span.merge(self.prev_span()),
            );
        }

        self.error_at_current(
            "unexpected-token",
            "expected `[...]` or `{...}` after `@Schema`",
        );
        schema
    }

    fn parse_tabular_cell(&mut self) -> Expr {
        let Some(tok) = self.peek() else {
            return Expr::new(ExprKind::Null, self.prev_span());
        };
        if matches!(
            tok.kind,
            TokenKind::LBrace
                | TokenKind::LBracket
                | TokenKind::String
                | TokenKind::RawString
                | TokenKind::MultilineString
                | TokenKind::RawMultilineString
                | TokenKind::StringStart
                | TokenKind::Bytes
                | TokenKind::Star
                | TokenKind::At
        ) {
            return self.parse_data_collection_or_expr(true);
        }
        self.parse_bare_data_in_delim(&[TokenKind::Comma, TokenKind::Semi, TokenKind::RBracket])
    }

    fn parse_bare_data_in_delim(&mut self, stop_kinds: &[TokenKind]) -> Expr {
        let start_idx = self.pos;
        let mut raw_tokens: Vec<Token> = Vec::new();
        while let Some(lt) = self.peek_lt() {
            if matches!(
                lt.kind,
                LKind::LineEnd | LKind::Dedent | LKind::DocSep | LKind::Indent
            ) {
                break;
            }
            if !raw_tokens.is_empty() && lt.newline_before {
                break;
            }
            let LKind::Tok(tok) = lt.kind else { break };
            if stop_kinds.contains(&tok.kind) {
                break;
            }
            // Keep balanced (), [], {} inside bare text/interpolation intact
            if matches!(
                tok.kind,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
            ) {
                let open = tok.kind;
                let close = match open {
                    TokenKind::LParen => TokenKind::RParen,
                    TokenKind::LBracket => TokenKind::RBracket,
                    _ => TokenKind::RBrace,
                };
                let mut depth = 0usize;
                while let Some(inner_lt) = self.peek_lt() {
                    if let LKind::Tok(inner_tok) = inner_lt.kind {
                        self.next();
                        raw_tokens.push(inner_tok);
                        if inner_tok.kind == open {
                            depth += 1;
                        } else if inner_tok.kind == close {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
                continue;
            }
            self.next();
            raw_tokens.push(tok);
        }

        if raw_tokens.is_empty() {
            return Expr::new(ExprKind::Null, self.prev_span());
        }

        let span = raw_tokens[0]
            .span
            .merge(raw_tokens[raw_tokens.len() - 1].span);

        // Check single typed scalar literals first
        if raw_tokens.len() == 1 {
            let t = raw_tokens[0];
            match t.kind {
                TokenKind::KwTrue => return Expr::new(ExprKind::Bool(true), t.span),
                TokenKind::KwFalse => return Expr::new(ExprKind::Bool(false), t.span),
                TokenKind::KwNull => return Expr::new(ExprKind::Null, t.span),
                TokenKind::Int => {
                    let v = self.parse_int_literal(t);
                    return Expr::new(ExprKind::Int(v), t.span);
                }
                TokenKind::Float => {
                    let v = self.parse_float_literal(t);
                    return Expr::new(ExprKind::Float(v), t.span);
                }
                TokenKind::Duration => {
                    let ns = self.parse_duration_literal(t);
                    return Expr::new(ExprKind::Duration(ns), t.span);
                }
                TokenKind::Size => {
                    let b = self.parse_size_literal(t);
                    return Expr::new(ExprKind::Size(b), t.span);
                }
                TokenKind::Timestamp => {
                    return Expr::new(ExprKind::Timestamp(self.text(t).to_owned()), t.span);
                }
                TokenKind::Bytes => {
                    let bytes = self.decode_bytes_token(t);
                    return Expr::new(ExprKind::Bytes(bytes), t.span);
                }
                _ => {}
            }
        }

        // Check negated single numeric / duration literal (`-42`, `-1.5`, `-500ms`)
        if raw_tokens.len() == 2
            && raw_tokens[0].kind == TokenKind::Minus
            && raw_tokens[0].span.end == raw_tokens[1].span.start
        {
            let num = raw_tokens[1];
            match num.kind {
                TokenKind::Int => {
                    let v = self.parse_int_literal(num);
                    return Expr::new(ExprKind::Int(v.saturating_neg()), span);
                }
                TokenKind::Float => {
                    let v = self.parse_float_literal(num);
                    return Expr::new(ExprKind::Float(-v), span);
                }
                TokenKind::Duration => {
                    let ns = self.parse_duration_literal(num);
                    return Expr::new(ExprKind::Duration(ns.saturating_neg()), span);
                }
                _ => {}
            }
        }

        // Check if it was an interpolated string or anchor expression accidentally? No, handled before.
        let _ = start_idx;
        let raw_slice = self.src[span.start..span.end].trim_end_matches([' ', '\t', '\r']);
        self.parse_bare_string_interpolation(raw_slice, span)
    }

    fn parse_bare_string_interpolation(&mut self, raw: &str, span: Span) -> Expr {
        let bytes = raw.as_bytes();
        let mut i = 0;
        let mut has_interp = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 1;
                if i < bytes.len() {
                    let ch = raw[i..].chars().next().unwrap_or('\0');
                    i += ch.len_utf8();
                }
                continue;
            }
            if bare_interp_prefix_at(raw, i).is_some() {
                has_interp = true;
                break;
            }
            let ch = raw[i..].chars().next().unwrap_or('\0');
            i += ch.len_utf8();
        }

        if !has_interp {
            let unesc = unescape_bare_braces(raw);
            return Expr::new(ExprKind::String(unesc), span);
        }

        let mut segs = Vec::new();
        let mut cur = 0usize;
        let mut lit = String::new();
        while cur < bytes.len() {
            if bytes[cur] == b'\\' {
                if cur + 1 < bytes.len() && matches!(bytes[cur + 1], b'{' | b'}' | b'$') {
                    lit.push(bytes[cur + 1] as char);
                    cur += 2;
                    continue;
                }
                lit.push('\\');
                cur += 1;
                continue;
            }
            if let Some(plen) = bare_interp_prefix_at(raw, cur) {
                if !lit.is_empty() {
                    segs.push(StringSeg::Literal(std::mem::take(&mut lit)));
                }
                let expr_start = cur + plen;
                if let Some(expr_end) = find_matching_brace(raw, expr_start) {
                    let inner_src = &raw[expr_start..expr_end];
                    let expr = self.parse_inline_expr_fragment(inner_src, span.start + expr_start);
                    segs.push(StringSeg::Interp(expr));
                    cur = expr_end + 1;
                    continue;
                }
            }
            let ch = raw[cur..].chars().next().unwrap_or('\0');
            lit.push(ch);
            cur += ch.len_utf8();
        }
        if !lit.is_empty() {
            segs.push(StringSeg::Literal(lit));
        }
        Expr::new(ExprKind::Interpolated(segs), span)
    }

    fn parse_inline_expr_fragment(&mut self, fragment: &str, base_offset: usize) -> Expr {
        let lexed = lex(fragment);
        self.diagnostics
            .extend(lexed.diagnostics.into_iter().map(|mut d| {
                if let Some(s) = d.span {
                    d.span = Some(Span::new(s.start + base_offset, s.end + base_offset));
                }
                d
            }));
        let sig: Vec<LToken> = lexed
            .tokens
            .into_iter()
            .filter(|t| !t.kind.is_trivia())
            .map(|t| LToken {
                kind: LKind::Tok(Token {
                    kind: t.kind,
                    span: Span::new(t.span.start + base_offset, t.span.end + base_offset),
                }),
                span: Span::new(t.span.start + base_offset, t.span.end + base_offset),
                newline_before: false,
            })
            .collect();
        let mut sub = Parser {
            src: self.src,
            tokens: sig,
            pos: 0,
            diagnostics: Vec::new(),
            depth: self.depth,
            allow_lambda: true,
        };
        let expr = sub.parse_expr(true);
        self.diagnostics.extend(sub.diagnostics);
        expr
    }

    fn is_dash_list_start(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        if tok.kind != TokenKind::Minus {
            return false;
        }
        // `- ` or `-\n` starts a block list item; `-5` has `Int` right after `-` with zero gap.
        match self.peek_at(1) {
            Some(next) => next.span.start > tok.span.end,
            None => true,
        }
    }

    fn parse_block_list(&mut self, start_span: Span) -> Expr {
        let mut items = Vec::new();
        while !self.is_eof() && !matches!(self.peek_layout(), Some(LKind::Dedent | LKind::DocSep)) {
            if !self.is_dash_list_start() {
                break;
            }
            let dash = self.next_tok().expect("-");
            let item_expr = if matches!(self.peek_layout(), Some(LKind::Indent)) {
                self.next();
                let entries = self.parse_indented_entries();
                if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                    self.next();
                }
                Expr::new(ExprKind::Object(entries), dash.span.merge(self.prev_span()))
            } else if self.is_field_assign_at(self.pos) || self.is_field_path_start_at(self.pos) {
                // `- id: 1\n  name: Alice` -> object inside list!
                let mut entries = Vec::new();
                if let Some(first_entry) = self.parse_obj_entry() {
                    entries.push(first_entry);
                }
                self.eat_line_or_sep();
                if matches!(self.peek_layout(), Some(LKind::Indent)) {
                    self.next();
                    entries.extend(self.parse_indented_entries());
                    if matches!(self.peek_layout(), Some(LKind::Dedent)) {
                        self.next();
                    }
                }
                Expr::new(ExprKind::Object(entries), dash.span.merge(self.prev_span()))
            } else {
                self.parse_data_value(false)
            };
            items.push(ListItem::Expr(item_expr));
            self.eat_line_or_sep();
        }
        Expr::new(ExprKind::List(items), start_span.merge(self.prev_span()))
    }

    fn parse_indented_entries(&mut self) -> Vec<ObjEntry> {
        let mut entries = Vec::new();
        self.eat_line_or_sep();
        while !self.is_eof() && !matches!(self.peek_layout(), Some(LKind::Dedent | LKind::DocSep)) {
            let before = self.pos;
            if let Some(e) = self.parse_obj_entry() {
                entries.push(e);
            } else {
                self.skip_to_entry_sync();
                if self.pos == before {
                    self.next();
                }
            }
            self.eat_line_or_sep();
        }
        entries
    }

    fn parse_single_field_key(&mut self) -> Option<FieldKey> {
        let tok = self.peek()?;
        match tok.kind {
            TokenKind::LBracket => {
                self.next();
                let expr = self.parse_expr(true);
                let r = self.expect(TokenKind::RBracket, "`]`");
                let span = tok.span.merge(r.map_or(expr.span, |t| t.span));
                Some(FieldKey::Computed(Box::new(expr), span))
            }
            TokenKind::LBrace => {
                // `{r}:` interpolated key
                let open = self.next_tok()?;
                let expr = self.parse_expr(true);
                let close = self
                    .expect(TokenKind::RBrace, "`}`")
                    .map_or(expr.span, |t| t.span);
                Some(FieldKey::Interp(
                    vec![StringSeg::Interp(expr)],
                    open.span.merge(close),
                ))
            }
            TokenKind::String | TokenKind::RawString => {
                self.next();
                Some(FieldKey::Str(self.decode_string_token(tok), tok.span))
            }
            TokenKind::StringStart => {
                let (segs, span) = self.parse_interpolated_segments();
                Some(FieldKey::Interp(segs, span))
            }
            _ if is_ident_or_kw(tok.kind) => {
                self.next();
                Some(FieldKey::Ident(self.text(tok).to_owned(), tok.span))
            }
            _ => {
                self.error_at_current("unexpected-token", "expected field key");
                None
            }
        }
    }

    fn parse_braced_entries(&mut self) -> Option<Vec<ObjEntry>> {
        self.expect(TokenKind::LBrace, "`{`")?;
        let mut entries = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
            let before = self.pos;
            if let Some(e) = self.parse_obj_entry() {
                entries.push(e);
            } else {
                self.skip_to_entry_sync();
                if self.pos == before {
                    self.next();
                }
            }
            self.eat_line_or_sep();
        }
        self.expect(TokenKind::RBrace, "`}`");
        Some(entries)
    }

    fn parse_ident_or_kw(&mut self, what: &str) -> Option<String> {
        let tok = self.peek()?;
        if is_ident_or_kw(tok.kind) {
            self.next();
            Some(self.text(tok).to_owned())
        } else {
            self.error_at_current("unexpected-token", format!("expected {what}"));
            None
        }
    }

    // ─── Expressions (Pratt) ─────────────────────────────────────────────────

    fn parse_expr(&mut self, allow_struct_lit: bool) -> Expr {
        if !self.enter_depth() {
            return Expr::new(ExprKind::Null, self.prev_span());
        }
        let expr = self.parse_bp(1, allow_struct_lit);
        self.leave_depth();
        expr
    }

    fn parse_expr_no_lambda(&mut self, allow_struct_lit: bool) -> Expr {
        let prev = self.allow_lambda;
        self.allow_lambda = false;
        let expr = self.parse_expr(allow_struct_lit);
        self.allow_lambda = prev;
        expr
    }

    fn parse_bp(&mut self, min_bp: u8, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_prefix(allow_struct_lit);

        loop {
            if let Some(op_kind) = self.peek_kind() {
                match op_kind {
                    TokenKind::Dot => {
                        self.next();
                        let field = self
                            .parse_ident_or_kw("field name after `.`")
                            .unwrap_or_default();
                        let span = lhs.span.merge(self.prev_span());
                        lhs = Expr::new(
                            ExprKind::FieldAccess {
                                target: Box::new(lhs),
                                field,
                                optional: false,
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::QuestionDot => {
                        self.next();
                        let field = self
                            .parse_ident_or_kw("field name after `?.`")
                            .unwrap_or_default();
                        let span = lhs.span.merge(self.prev_span());
                        lhs = Expr::new(
                            ExprKind::FieldAccess {
                                target: Box::new(lhs),
                                field,
                                optional: true,
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::LBracket => {
                        self.next();
                        let index = self.parse_expr(true);
                        let end = self
                            .expect(TokenKind::RBracket, "`]`")
                            .map_or(index.span, |t| t.span);
                        let span = lhs.span.merge(end);
                        lhs = Expr::new(
                            ExprKind::Index {
                                target: Box::new(lhs),
                                index: Box::new(index),
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::LParen => {
                        let (args, end_span) = self.parse_call_args();
                        let span = lhs.span.merge(end_span);
                        lhs = Expr::new(
                            ExprKind::Call {
                                callee: Box::new(lhs),
                                args,
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::Lt if self.looks_like_generic_type(&lhs) => {
                        let (type_args, end_span) = self.parse_generic_args();
                        let name = match &lhs.kind {
                            ExprKind::Ident(n) => n.clone(),
                            _ => unreachable!(),
                        };
                        let span = lhs.span.merge(end_span);
                        lhs = Expr::new(
                            ExprKind::GenericType {
                                name,
                                args: type_args,
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::LBrace if allow_struct_lit && is_schema_callee(&lhs) => {
                        let entries = self.parse_braced_entries().unwrap_or_default();
                        let span = lhs.span.merge(self.prev_span());
                        lhs = Expr::new(
                            ExprKind::SchemaApply {
                                schema: Box::new(lhs),
                                entries,
                            },
                            span,
                        );
                        continue;
                    }
                    TokenKind::Question => {
                        let q = self.next_tok().expect("?");
                        let span = lhs.span.merge(q.span);
                        lhs = Expr::new(
                            ExprKind::Unary {
                                op: UnaryOp::Nullable,
                                expr: Box::new(lhs),
                            },
                            span,
                        );
                        continue;
                    }
                    _ => {}
                }
            }

            let Some(op_kind) = self.peek_kind() else {
                break;
            };

            if op_kind == TokenKind::KwWhere {
                let (l_bp, r_bp) = (13, 14);
                if l_bp < min_bp {
                    break;
                }
                self.next();
                let pred = self.parse_bp(r_bp, allow_struct_lit);
                let span = lhs.span.merge(pred.span);
                lhs = Expr::new(
                    ExprKind::Where {
                        base: Box::new(lhs),
                        pred: Box::new(pred),
                    },
                    span,
                );
                continue;
            }

            let Some((op, l_bp, r_bp)) = infix_binding_power(op_kind) else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            self.next();
            let rhs = self.parse_bp(r_bp, allow_struct_lit);
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }

        lhs
    }

    fn looks_like_generic_type(&self, lhs: &Expr) -> bool {
        let ExprKind::Ident(name) = &lhs.kind else {
            return false;
        };
        if !matches!(name.as_str(), "List" | "Map") {
            return false;
        }
        let mut depth = 0usize;
        let mut p = self.pos;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(t) = lt.kind {
                match t.kind {
                    TokenKind::Lt => depth += 1,
                    TokenKind::Gt => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return true;
                        }
                    }
                    TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eq => {
                        return false;
                    }
                    _ => {}
                }
            }
            p += 1;
            if p - self.pos > 64 {
                return false;
            }
        }
        false
    }

    fn parse_generic_args(&mut self) -> (Vec<Expr>, Span) {
        self.next(); // '<'
        let mut args = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::Gt) {
            args.push(self.parse_bp(17, false));
            if self.peek_kind() == Some(TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        let end = self
            .expect(TokenKind::Gt, "`>`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        (args, end)
    }

    fn parse_call_args(&mut self) -> (Vec<CallArg>, Span) {
        self.next(); // '('
        let mut args = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RParen) {
            args.push(self.parse_call_arg());
            if self.peek_kind() == Some(TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        let end = self
            .expect(TokenKind::RParen, "`)`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        (args, end)
    }

    fn parse_call_arg(&mut self) -> CallArg {
        let Some(tok) = self.peek() else {
            return CallArg::Expr(Expr::new(ExprKind::Null, self.prev_span()));
        };

        if let Some(cmp) = token_to_cmp(tok.kind) {
            self.next();
            let rhs = self.parse_expr(true);
            let span = tok.span.merge(rhs.span);
            return CallArg::Pred(PredAst::Compare(cmp, Box::new(rhs)), span);
        }

        if tok.kind == TokenKind::Ident {
            let name = self.text(tok);
            let next_kind = self.peek_kind_at(1);
            if name == "unique"
                && !matches!(
                    next_kind,
                    Some(TokenKind::LParen | TokenKind::Dot | TokenKind::LBracket)
                )
            {
                self.next();
                return CallArg::Pred(PredAst::Unique, tok.span);
            }
            if name == "len"
                && let Some(cmp) = next_kind.and_then(token_to_cmp)
            {
                self.next(); // len
                self.next(); // cmp
                let rhs = self.parse_expr(true);
                let span = tok.span.merge(rhs.span);
                return CallArg::Pred(PredAst::Len(cmp, Box::new(rhs)), span);
            }
            if matches!(
                name,
                "match" | "matches" | "starts_with" | "ends_with" | "contains"
            ) && !matches!(
                next_kind,
                Some(
                    TokenKind::LParen
                        | TokenKind::Dot
                        | TokenKind::LBracket
                        | TokenKind::Comma
                        | TokenKind::RParen
                        | TokenKind::EqEq
                        | TokenKind::BangEq
                )
            ) {
                self.next();
                let arg = self.parse_expr(true);
                let span = tok.span.merge(arg.span);
                let pred = match name {
                    "match" | "matches" => PredAst::Matches(Box::new(arg)),
                    "starts_with" => PredAst::StartsWith(Box::new(arg)),
                    "ends_with" => PredAst::EndsWith(Box::new(arg)),
                    _ => PredAst::Contains(Box::new(arg)),
                };
                return CallArg::Pred(pred, span);
            }
        }

        CallArg::Expr(self.parse_expr(true))
    }

    fn parse_prefix(&mut self, allow_struct_lit: bool) -> Expr {
        let Some(tok) = self.peek() else {
            self.error_at_current("unexpected-token", "unexpected end of input in expression");
            return Expr::new(ExprKind::Null, self.prev_span());
        };

        match tok.kind {
            TokenKind::Minus => {
                self.next();
                let operand = self.parse_bp(35, allow_struct_lit);
                let span = tok.span.merge(operand.span);
                Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(operand),
                    },
                    span,
                )
            }
            TokenKind::Bang | TokenKind::KwNot => {
                self.next();
                let operand = self.parse_bp(35, allow_struct_lit);
                let span = tok.span.merge(operand.span);
                Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(operand),
                    },
                    span,
                )
            }
            TokenKind::KwNull => {
                self.next();
                Expr::new(ExprKind::Null, tok.span)
            }
            TokenKind::KwTrue => {
                self.next();
                Expr::new(ExprKind::Bool(true), tok.span)
            }
            TokenKind::KwFalse => {
                self.next();
                Expr::new(ExprKind::Bool(false), tok.span)
            }
            TokenKind::KwSelf => {
                self.next();
                Expr::new(ExprKind::SelfRef, tok.span)
            }
            TokenKind::KwSuper => {
                self.next();
                Expr::new(ExprKind::SuperRef, tok.span)
            }
            TokenKind::Star => {
                self.next();
                let name = self
                    .parse_ident_or_kw("anchor name after `*`")
                    .unwrap_or_default();
                Expr::new(ExprKind::AnchorRef(name), tok.span.merge(self.prev_span()))
            }
            TokenKind::Amp => {
                self.next();
                let name = self
                    .parse_ident_or_kw("anchor name after `&`")
                    .unwrap_or_default();
                let val = self.parse_bp(35, allow_struct_lit);
                let span = tok.span.merge(val.span);
                Expr::new(
                    ExprKind::Anchored {
                        name,
                        value: Box::new(val),
                    },
                    span,
                )
            }
            TokenKind::At => self.parse_at_expr(true),
            TokenKind::Int => {
                self.next();
                let val = self.parse_int_literal(tok);
                Expr::new(ExprKind::Int(val), tok.span)
            }
            TokenKind::Float => {
                self.next();
                let val = self.parse_float_literal(tok);
                Expr::new(ExprKind::Float(val), tok.span)
            }
            TokenKind::Duration => {
                self.next();
                let nanos = self.parse_duration_literal(tok);
                Expr::new(ExprKind::Duration(nanos), tok.span)
            }
            TokenKind::Size => {
                self.next();
                let bytes = self.parse_size_literal(tok);
                Expr::new(ExprKind::Size(bytes), tok.span)
            }
            TokenKind::Timestamp => {
                self.next();
                Expr::new(ExprKind::Timestamp(self.text(tok).to_owned()), tok.span)
            }
            TokenKind::Bytes => {
                self.next();
                let bytes = self.decode_bytes_token(tok);
                Expr::new(ExprKind::Bytes(bytes), tok.span)
            }
            TokenKind::RegexLit => {
                self.next();
                let raw = self.text(tok);
                let inner = raw
                    .strip_prefix('/')
                    .unwrap_or(raw)
                    .strip_suffix('/')
                    .unwrap_or(raw);
                Expr::new(ExprKind::String(inner.to_owned()), tok.span)
            }
            TokenKind::String
            | TokenKind::RawString
            | TokenKind::MultilineString
            | TokenKind::RawMultilineString => {
                self.next();
                let s = self.decode_string_token(tok);
                Expr::new(ExprKind::String(s), tok.span)
            }
            TokenKind::StringStart => {
                let (segs, span) = self.parse_interpolated_segments();
                Expr::new(ExprKind::Interpolated(segs), span)
            }
            TokenKind::Ident => {
                let name = self.text(tok).to_owned();
                self.next();
                if self.allow_lambda && self.peek_kind() == Some(TokenKind::FatArrow) {
                    self.next();
                    let body = self.parse_expr(allow_struct_lit);
                    let span = tok.span.merge(body.span);
                    return Expr::new(
                        ExprKind::Lambda {
                            params: vec![Param {
                                name,
                                constraint: None,
                                default: None,
                                span: tok.span,
                            }],
                            body: Box::new(body),
                        },
                        span,
                    );
                }
                if name == "_" {
                    Expr::new(ExprKind::Placeholder, tok.span)
                } else {
                    Expr::new(ExprKind::Ident(name), tok.span)
                }
            }
            TokenKind::LParen => {
                if self.allow_lambda && self.looks_like_lambda_params() {
                    let params = self.parse_param_list();
                    self.expect(TokenKind::FatArrow, "`=>` after lambda parameters");
                    let body = self.parse_expr(allow_struct_lit);
                    let span = tok.span.merge(body.span);
                    Expr::new(
                        ExprKind::Lambda {
                            params,
                            body: Box::new(body),
                        },
                        span,
                    )
                } else {
                    self.next();
                    let prev_lambda = self.allow_lambda;
                    self.allow_lambda = true;
                    let inner = self.parse_expr(true);
                    self.allow_lambda = prev_lambda;
                    self.expect(TokenKind::RParen, "`)`");
                    let span = tok.span.merge(self.prev_span());
                    Expr::new(inner.kind, span)
                }
            }
            TokenKind::LBracket => self.parse_list_expr(),
            TokenKind::LBrace => self.parse_object_expr(),
            TokenKind::KwIf => self.parse_if_expr(),
            _ => {
                self.next();
                self.error_at(
                    "unexpected-token",
                    tok.span,
                    format!("unexpected token `{}` in expression", self.text(tok)),
                );
                Expr::new(ExprKind::Null, tok.span)
            }
        }
    }

    fn looks_like_lambda_params(&self) -> bool {
        let mut depth = 0usize;
        let mut p = self.pos;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(t) = lt.kind {
                match t.kind {
                    TokenKind::LParen => depth += 1,
                    TokenKind::RParen => {
                        depth -= 1;
                        if depth == 0 {
                            return self.peek_kind_at(p - self.pos + 1)
                                == Some(TokenKind::FatArrow);
                        }
                    }
                    _ => {}
                }
            }
            p += 1;
        }
        false
    }

    fn parse_list_expr(&mut self) -> Expr {
        let open = self.next_tok().expect("[");
        let mut items = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBracket) {
            let before = self.pos;
            items.push(self.parse_list_item());
            while matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi)) {
                self.next();
            }
            if self.pos == before && self.peek_kind() != Some(TokenKind::RBracket) {
                self.next();
            }
        }
        let close = self
            .expect(TokenKind::RBracket, "`]`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        Expr::new(ExprKind::List(items), open.span.merge(close))
    }

    fn parse_list_item(&mut self) -> ListItem {
        let Some(tok) = self.peek() else {
            return ListItem::Expr(Expr::new(ExprKind::Null, self.prev_span()));
        };
        match tok.kind {
            TokenKind::Ellipsis => {
                self.next();
                let expr = self.parse_expr(true);
                let span = tok.span.merge(expr.span);
                ListItem::Spread(expr, span)
            }
            TokenKind::KwFor => {
                self.next();
                let first = self
                    .parse_ident_or_kw("loop variable")
                    .unwrap_or_else(|| "_".to_owned());
                let (key_var, val_var) = if self.peek_kind() == Some(TokenKind::Comma) {
                    self.next();
                    let second = self
                        .parse_ident_or_kw("second loop variable")
                        .unwrap_or_else(|| "_".to_owned());
                    (Some(first), second)
                } else {
                    (None, first)
                };
                self.expect(TokenKind::KwIn, "`in`");
                let iter = self.parse_expr_no_lambda(false);
                let filter = if self.peek_kind() == Some(TokenKind::KwIf) {
                    self.next();
                    Some(self.parse_expr_no_lambda(false))
                } else {
                    None
                };
                self.expect(TokenKind::FatArrow, "`=>`");
                let body = self.parse_expr(true);
                let span = tok.span.merge(body.span);
                ListItem::For {
                    key_var,
                    val_var,
                    iter,
                    filter,
                    body,
                    span,
                }
            }
            TokenKind::KwIf if self.is_list_if_block() => {
                self.next();
                let cond = self.parse_expr(false);
                self.expect(TokenKind::LBrace, "`{`");
                let mut then_items = Vec::new();
                while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
                    then_items.push(self.parse_list_item());
                    while matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi)) {
                        self.next();
                    }
                }
                self.expect(TokenKind::RBrace, "`}`");
                let else_items = if self.peek_kind() == Some(TokenKind::KwElse) {
                    self.next();
                    self.expect(TokenKind::LBrace, "`{`");
                    let mut els = Vec::new();
                    while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
                        els.push(self.parse_list_item());
                        while matches!(self.peek_kind(), Some(TokenKind::Comma | TokenKind::Semi)) {
                            self.next();
                        }
                    }
                    self.expect(TokenKind::RBrace, "`}`");
                    Some(els)
                } else {
                    None
                };
                ListItem::If {
                    cond,
                    then_items,
                    else_items,
                    span: tok.span.merge(self.prev_span()),
                }
            }
            _ => ListItem::Expr(self.parse_expr(true)),
        }
    }

    fn is_list_if_block(&self) -> bool {
        let mut p = self.pos + 1;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        while let Some(lt) = self.tokens.get(p) {
            if let LKind::Tok(t) = lt.kind {
                match t.kind {
                    TokenKind::LParen => paren += 1,
                    TokenKind::RParen => paren = paren.saturating_sub(1),
                    TokenKind::LBracket => bracket += 1,
                    TokenKind::RBracket => bracket = bracket.saturating_sub(1),
                    TokenKind::LBrace if paren == 0 && bracket == 0 => break,
                    TokenKind::KwThen if paren == 0 && bracket == 0 => return false,
                    _ => {}
                }
            }
            p += 1;
        }
        let Some(after_then) = self.skip_balanced_braces(p) else {
            return false;
        };
        !matches!(
            self.tokens.get(after_then).map(|lt| lt.kind),
            Some(LKind::Tok(Token {
                kind: TokenKind::KwElse,
                ..
            }))
        )
    }

    fn parse_object_expr(&mut self) -> Expr {
        let open = self
            .peek()
            .map_or_else(|| Span::empty(self.src.len()), |t| t.span);
        let entries = self.parse_braced_entries().unwrap_or_default();
        let close = self.prev_span();
        Expr::new(ExprKind::Object(entries), open.merge(close))
    }

    fn parse_if_expr(&mut self) -> Expr {
        let kw = self.next_tok().expect("if");
        let cond = self.parse_expr(false);
        if self.peek_kind() == Some(TokenKind::KwThen) {
            self.next();
            let then_branch = self.parse_expr(true);
            self.expect(TokenKind::KwElse, "`else` after `then` branch");
            let else_branch = if self.peek_kind() == Some(TokenKind::KwIf) {
                self.parse_if_expr()
            } else {
                self.parse_expr(true)
            };
            let span = kw.span.merge(else_branch.span);
            return Expr::new(
                ExprKind::If {
                    cond: Box::new(cond),
                    then_branch: Box::new(then_branch),
                    else_branch: Box::new(else_branch),
                },
                span,
            );
        }

        self.expect(TokenKind::LBrace, "`{` or `then` after `if` condition");
        let then_branch = self.parse_block_expr();
        self.expect(TokenKind::KwElse, "`else` in `if` expression");
        let else_branch = if self.peek_kind() == Some(TokenKind::KwIf) {
            self.parse_if_expr()
        } else {
            self.expect(TokenKind::LBrace, "`{` after `else`");
            self.parse_block_expr()
        };
        let span = kw.span.merge(else_branch.span);
        Expr::new(
            ExprKind::If {
                cond: Box::new(cond),
                then_branch: Box::new(then_branch),
                else_branch: Box::new(else_branch),
            },
            span,
        )
    }

    fn parse_block_expr(&mut self) -> Expr {
        let start = self.prev_span();
        if self.peek_kind() == Some(TokenKind::RBrace) {
            let end = self.next_tok().expect("}").span;
            return Expr::new(ExprKind::Object(Vec::new()), start.merge(end));
        }

        let mut entries = Vec::new();
        while !self.is_eof() && self.peek_kind() != Some(TokenKind::RBrace) {
            let is_decl = matches!(
                self.peek_kind(),
                Some(TokenKind::KwLet | TokenKind::KwFn | TokenKind::KwSchema)
            ) && !self.is_field_assign_at(self.pos);
            if is_decl || self.looks_like_obj_entry_at(self.pos, false) {
                let before = self.pos;
                if let Some(e) = self.parse_obj_entry() {
                    entries.push(e);
                } else {
                    self.skip_to_entry_sync();
                    if self.pos == before {
                        self.next();
                    }
                }
                self.eat_line_or_sep();
            } else {
                let expr = self.parse_expr(true);
                self.eat_line_or_sep();
                let close = self
                    .expect(TokenKind::RBrace, "`}`")
                    .map_or(expr.span, |t| t.span);
                return Expr::new(expr.kind, start.merge(close));
            }
        }
        let close = self
            .expect(TokenKind::RBrace, "`}`")
            .map_or_else(|| self.prev_span(), |t| t.span);
        Expr::new(ExprKind::Object(entries), start.merge(close))
    }

    // ─── String, Bytes, and Number Decoding ──────────────────────────────────

    fn parse_interpolated_segments(&mut self) -> (Vec<StringSeg>, Span) {
        let start_tok = self.next_tok().expect("StringStart");
        let multiline = self.text(start_tok) == "\"\"\"";
        let mut raw_parts: Vec<RawInterpSeg> = Vec::new();
        let mut end_span = start_tok.span;

        while !self.is_eof() {
            let Some(tok) = self.peek() else { break };
            match tok.kind {
                TokenKind::StringPart => {
                    self.next();
                    raw_parts.push(RawInterpSeg::Text(self.text(tok), tok.span));
                }
                TokenKind::InterpStart => {
                    self.next();
                    let expr = self.parse_expr(true);
                    self.expect(TokenKind::InterpEnd, "`}` closing interpolation");
                    raw_parts.push(RawInterpSeg::Expr(expr));
                }
                TokenKind::StringEnd => {
                    self.next();
                    end_span = tok.span;
                    break;
                }
                _ => {
                    self.error_at_current(
                        "unterminated-string",
                        "unterminated interpolated string",
                    );
                    break;
                }
            }
        }

        let dedent_prefix = if multiline {
            let last_text = raw_parts
                .iter()
                .rev()
                .find_map(|seg| match seg {
                    RawInterpSeg::Text(t, _) => Some(*t),
                    _ => None,
                })
                .unwrap_or("");
            multiline_indent_prefix(last_text)
        } else {
            ""
        };

        let mut segs = Vec::new();
        let mut first_text = true;
        let last_idx = raw_parts.len().saturating_sub(1);
        for (i, seg) in raw_parts.into_iter().enumerate() {
            match seg {
                RawInterpSeg::Text(raw, span) => {
                    let mut slice = raw;
                    if multiline && first_text {
                        slice = strip_leading_newline(slice);
                        first_text = false;
                    }
                    if multiline
                        && i == last_idx
                        && let Some(pos) = slice.rfind('\n')
                    {
                        let after = &slice[pos + 1..];
                        if after.chars().all(|c| c == ' ' || c == '\t') {
                            slice = slice[..pos].strip_suffix('\r').unwrap_or(&slice[..pos]);
                        }
                    } else if multiline
                        && i == last_idx
                        && slice.chars().all(|c| c == ' ' || c == '\t')
                    {
                        slice = "";
                    }
                    let dedented = if multiline && !dedent_prefix.is_empty() {
                        dedent_chunk(slice, dedent_prefix)
                    } else {
                        slice.to_owned()
                    };
                    let unescaped = self.unescape_string(&dedented, multiline, span);
                    if !unescaped.is_empty() {
                        segs.push(StringSeg::Literal(unescaped));
                    }
                }
                RawInterpSeg::Expr(e) => {
                    first_text = false;
                    segs.push(StringSeg::Interp(e));
                }
            }
        }

        (segs, start_tok.span.merge(end_span))
    }

    fn decode_bytes_token(&mut self, tok: Token) -> Vec<u8> {
        let raw = self.text(tok);
        if let Some(rest) = raw.strip_prefix("b64\"") {
            let inner = rest.strip_suffix('"').unwrap_or(rest);
            match decode_base64(inner) {
                Ok(b) => b,
                Err(msg) => {
                    self.error_at("invalid-bytes", tok.span, msg);
                    Vec::new()
                }
            }
        } else if let Some(rest) = raw.strip_prefix("hex\"") {
            let inner = rest.strip_suffix('"').unwrap_or(rest);
            match decode_hex(inner) {
                Ok(b) => b,
                Err(msg) => {
                    self.error_at("invalid-bytes", tok.span, msg);
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        }
    }

    fn decode_string_token(&mut self, tok: Token) -> String {
        let raw = self.text(tok);
        match tok.kind {
            TokenKind::String => {
                let inner = raw.strip_prefix('"').unwrap_or(raw);
                let inner = inner.strip_suffix('"').unwrap_or(inner);
                self.unescape_string(inner, false, tok.span)
            }
            TokenKind::RawString => {
                let inner = raw.strip_prefix("r\"").unwrap_or(raw);
                inner.strip_suffix('"').unwrap_or(inner).to_owned()
            }
            TokenKind::MultilineString => {
                let inner = raw.strip_prefix("\"\"\"").unwrap_or(raw);
                let inner = inner.strip_suffix("\"\"\"").unwrap_or(inner);
                let dedented = dedent_multiline(inner);
                self.unescape_string(&dedented, true, tok.span)
            }
            TokenKind::RawMultilineString => {
                let inner = raw.strip_prefix("r\"\"\"").unwrap_or(raw);
                let inner = inner.strip_suffix("\"\"\"").unwrap_or(inner);
                dedent_multiline(inner)
            }
            _ => raw.to_owned(),
        }
    }

    fn unescape_string(&mut self, input: &str, multiline: bool, span: Span) -> String {
        let mut out = String::with_capacity(input.len());
        let bytes = input.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'\\' {
                let ch = input[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'"' => {
                    out.push('"');
                    i += 1;
                }
                b'\\' => {
                    out.push('\\');
                    i += 1;
                }
                b'/' => {
                    out.push('/');
                    i += 1;
                }
                b'n' => {
                    out.push('\n');
                    i += 1;
                }
                b'r' => {
                    out.push('\r');
                    i += 1;
                }
                b't' => {
                    out.push('\t');
                    i += 1;
                }
                b'b' => {
                    out.push('\u{0008}');
                    i += 1;
                }
                b'f' => {
                    out.push('\u{000C}');
                    i += 1;
                }
                b'$' => {
                    out.push('$');
                    i += 1;
                }
                b'{' => {
                    out.push('{');
                    i += 1;
                }
                b'}' => {
                    out.push('}');
                    i += 1;
                }
                b'\n' if multiline => {
                    i += 1;
                }
                b'\r' if multiline && bytes.get(i + 1) == Some(&b'\n') => {
                    i += 2;
                }
                b'u' => {
                    i += 1;
                    if bytes.get(i) == Some(&b'{') {
                        i += 1;
                        let start = i;
                        while i < bytes.len() && bytes[i] != b'}' {
                            i += 1;
                        }
                        if let Ok(code) = u32::from_str_radix(&input[start..i], 16)
                            && let Some(ch) = char::from_u32(code)
                        {
                            out.push(ch);
                        }
                        if bytes.get(i) == Some(&b'}') {
                            i += 1;
                        }
                    } else if i + 4 <= bytes.len()
                        && let Ok(code) = u16::from_str_radix(&input[i..i + 4], 16)
                    {
                        i += 4;
                        if (0xD800..=0xDBFF).contains(&code)
                            && bytes.get(i) == Some(&b'\\')
                            && bytes.get(i + 1) == Some(&b'u')
                            && i + 6 <= bytes.len()
                            && let Ok(low) = u16::from_str_radix(&input[i + 2..i + 6], 16)
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            i += 6;
                            let scalar = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            if let Some(ch) = char::from_u32(scalar) {
                                out.push(ch);
                            }
                        } else if let Some(ch) = char::from_u32(u32::from(code)) {
                            out.push(ch);
                        } else {
                            self.error_at(
                                "invalid-escape",
                                span,
                                "unpaired UTF-16 surrogate escape in string",
                            );
                        }
                    }
                }
                _ => {
                    let ch = input[i..].chars().next().unwrap_or('\0');
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        out
    }

    fn parse_int_literal(&mut self, tok: Token) -> i64 {
        let raw = self.text(tok).replace('_', "");
        let parsed = if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            i64::from_str_radix(hex, 16)
        } else if let Some(bin) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
            i64::from_str_radix(bin, 2)
        } else if let Some(oct) = raw.strip_prefix("0o").or_else(|| raw.strip_prefix("0O")) {
            i64::from_str_radix(oct, 8)
        } else {
            raw.parse::<i64>()
        };
        match parsed {
            Ok(v) => v,
            Err(_) => {
                self.error_at(
                    "invalid-number",
                    tok.span,
                    format!("integer literal `{}` out of 64-bit range", self.text(tok)),
                );
                0
            }
        }
    }

    fn parse_float_literal(&mut self, tok: Token) -> f64 {
        let raw = self.text(tok).replace('_', "");
        match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => v,
            _ => {
                self.error_at(
                    "invalid-number",
                    tok.span,
                    format!("invalid floating-point literal `{}`", self.text(tok)),
                );
                0.0
            }
        }
    }

    fn parse_duration_literal(&mut self, tok: Token) -> i64 {
        let raw = self.text(tok);
        let units: &[(&str, f64)] = &[
            ("ns", 1.0),
            ("us", 1_000.0),
            ("ms", 1_000_000.0),
            ("s", 1_000_000_000.0),
            ("m", 60.0 * 1_000_000_000.0),
            ("h", 3600.0 * 1_000_000_000.0),
            ("d", 86_400.0 * 1_000_000_000.0),
        ];
        for (suffix, scale) in units {
            if let Some(num_str) = raw.strip_suffix(suffix) {
                let clean = num_str.replace('_', "");
                if let Ok(val) = clean.parse::<f64>()
                    && val.is_finite()
                {
                    let nanos = val * scale;
                    if nanos >= i64::MIN as f64 && nanos <= i64::MAX as f64 {
                        return nanos.round() as i64;
                    }
                }
                self.error_at(
                    "invalid-number",
                    tok.span,
                    format!("duration literal `{raw}` out of range"),
                );
                return 0;
            }
        }
        0
    }

    fn parse_size_literal(&mut self, tok: Token) -> u64 {
        let raw = self.text(tok);
        let units: &[(&str, f64)] = &[
            ("TiB", 1_099_511_627_776.0),
            ("GiB", 1_073_741_824.0),
            ("MiB", 1_048_576.0),
            ("KiB", 1024.0),
            ("TB", 1_000_000_000_000.0),
            ("GB", 1_000_000_000.0),
            ("MB", 1_000_000.0),
            ("KB", 1_000.0),
            ("B", 1.0),
        ];
        for (suffix, scale) in units {
            if let Some(num_str) = raw.strip_suffix(suffix) {
                let clean = num_str.replace('_', "");
                if let Ok(val) = clean.parse::<f64>()
                    && val.is_finite()
                    && val >= 0.0
                {
                    let bytes = val * scale;
                    if bytes <= u64::MAX as f64 {
                        return bytes.round() as u64;
                    }
                }
                self.error_at(
                    "invalid-number",
                    tok.span,
                    format!("size literal `{raw}` out of range"),
                );
                return 0;
            }
        }
        0
    }
}

enum RawInterpSeg<'a> {
    Text(&'a str, Span),
    Expr(Expr),
}

fn is_ident_or_kw(kind: TokenKind) -> bool {
    kind == TokenKind::Ident || kind.is_keyword()
}

fn is_field_key_start(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident
            | TokenKind::String
            | TokenKind::RawString
            | TokenKind::StringStart
            | TokenKind::LBracket
            | TokenKind::LBrace
    ) || kind.is_keyword()
}

fn is_builtin_type_name(name: &str) -> bool {
    matches!(
        name,
        "Any"
            | "Null"
            | "Bool"
            | "Int"
            | "Float"
            | "Number"
            | "String"
            | "Duration"
            | "Size"
            | "Timestamp"
            | "Bytes"
            | "List"
            | "Map"
            | "any"
            | "null"
            | "bool"
            | "int"
            | "float"
            | "number"
            | "text"
            | "duration"
            | "size"
            | "timestamp"
            | "bytes"
    )
}

fn is_schema_callee(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(name) => name.chars().next().is_some_and(char::is_uppercase),
        ExprKind::FieldAccess { field, .. } => field.chars().next().is_some_and(char::is_uppercase),
        _ => false,
    }
}

fn token_to_cmp(kind: TokenKind) -> Option<CmpOp> {
    match kind {
        TokenKind::EqEq => Some(CmpOp::Eq),
        TokenKind::BangEq => Some(CmpOp::Ne),
        TokenKind::Lt => Some(CmpOp::Lt),
        TokenKind::LtEq => Some(CmpOp::Le),
        TokenKind::Gt => Some(CmpOp::Gt),
        TokenKind::GtEq => Some(CmpOp::Ge),
        _ => None,
    }
}

fn infix_binding_power(kind: TokenKind) -> Option<(BinaryOp, u8, u8)> {
    Some(match kind {
        TokenKind::PipeGt => (BinaryOp::Pipe, 3, 4),
        TokenKind::QuestionQuestion => (BinaryOp::Coalesce, 6, 5),
        TokenKind::PipePipe | TokenKind::KwOr => (BinaryOp::Or, 7, 8),
        TokenKind::AmpAmp | TokenKind::KwAnd => (BinaryOp::And, 9, 10),
        TokenKind::Pipe => (BinaryOp::Union, 11, 12),
        TokenKind::Amp => (BinaryOp::Unify, 11, 12),
        TokenKind::EqEq => (BinaryOp::Eq, 15, 16),
        TokenKind::BangEq => (BinaryOp::Ne, 15, 16),
        TokenKind::Lt => (BinaryOp::Lt, 15, 16),
        TokenKind::LtEq => (BinaryOp::Le, 15, 16),
        TokenKind::Gt => (BinaryOp::Gt, 15, 16),
        TokenKind::GtEq => (BinaryOp::Ge, 15, 16),
        TokenKind::DotDot | TokenKind::DotDotEq => (BinaryOp::RangeIncl, 17, 18),
        TokenKind::DotDotLt => (BinaryOp::RangeExcl, 17, 18),
        TokenKind::KwWith => (BinaryOp::With, 19, 20),
        TokenKind::Plus => (BinaryOp::Add, 21, 22),
        TokenKind::Minus => (BinaryOp::Sub, 21, 22),
        TokenKind::Star => (BinaryOp::Mul, 23, 24),
        TokenKind::Slash => (BinaryOp::Div, 23, 24),
        TokenKind::Percent => (BinaryOp::Mod, 23, 24),
        _ => return None,
    })
}

fn bare_interp_prefix_at(s: &str, idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes[idx..].starts_with(b"${") {
        return Some(2);
    }
    if bytes[idx] == b'{' {
        let after = idx + 1;
        if after < bytes.len() && (bytes[after] == b'(' || is_ident_start_byte(s, after)) {
            return Some(1);
        }
    }
    None
}

fn find_matching_brace(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut depth = 1usize;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn unescape_bare_braces(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'{' | b'}' | b'$') {
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_leading_newline(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("\r\n") {
        rest
    } else if let Some(rest) = s.strip_prefix('\n') {
        rest
    } else {
        s
    }
}

fn multiline_indent_prefix(last_segment: &str) -> &str {
    if let Some(pos) = last_segment.rfind('\n') {
        let tail = &last_segment[pos + 1..];
        if tail.chars().all(|c| c == ' ' || c == '\t') {
            return tail;
        }
    } else if last_segment.chars().all(|c| c == ' ' || c == '\t') {
        return last_segment;
    }
    ""
}

fn dedent_chunk(s: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for (idx, line) in s.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let clean = line.strip_suffix('\r').unwrap_or(line);
        if let Some(stripped) = clean.strip_prefix(prefix) {
            out.push_str(stripped);
        } else {
            out.push_str(clean);
        }
    }
    out
}

fn dedent_multiline(raw: &str) -> String {
    let trimmed_start = strip_leading_newline(raw);
    let prefix = multiline_indent_prefix(trimmed_start);
    let trimmed_end = if let Some(pos) = trimmed_start.rfind('\n') {
        let after = &trimmed_start[pos + 1..];
        if after.chars().all(|c| c == ' ' || c == '\t') {
            trimmed_start[..pos]
                .strip_suffix('\r')
                .unwrap_or(&trimmed_start[..pos])
        } else {
            trimmed_start
        }
    } else if trimmed_start.chars().all(|c| c == ' ' || c == '\t') {
        ""
    } else {
        trimmed_start
    };
    dedent_chunk(trimmed_end, prefix)
}
