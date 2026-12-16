//! Zero-dependency Rush source API surface extractor.
//!
//! Parses exported top-level declarations (`fn`, `async fn`, `struct`, `enum`,
//! `let`/`param`/`const`, and `export name, ...` lists) from a package's entry
//! `.r` source file into an [`ApiSnapshot`] for `api_hash` early-cutoff caching,
//! Machine-Checked SemVer diffs, private-dependency leak checks, and epoch-channel guards.

use std::collections::{BTreeMap, BTreeSet};

use crate::api::{ApiSnapshot, ExportedItem, FieldSpec, NominalTypeId, ParamSpec, TypeRef};
use crate::core::{ApiEpoch, PackageId};
use crate::manifest::PackageManifest;

/// Extracts a canonical [`ApiSnapshot`] from a package's `manifest` and source `files` tree.
///
/// If the entry module (`manifest.entry`) is absent or invalid UTF-8, returns an
/// [`ApiSnapshot`] with empty exports and populated manifest metadata.
pub fn extract_api_snapshot(
    manifest: &PackageManifest,
    epoch: ApiEpoch,
    files: &BTreeMap<String, Vec<u8>>,
) -> ApiSnapshot {
    let source = files
        .get(&manifest.entry)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or("");
    extract_api_snapshot_from_source(manifest, epoch, source)
}

/// Extracts a canonical [`ApiSnapshot`] directly from the entry module's Rush source text.
pub fn extract_api_snapshot_from_source(
    manifest: &PackageManifest,
    epoch: ApiEpoch,
    entry_source: &str,
) -> ApiSnapshot {
    let public_deps: BTreeMap<PackageId, ApiEpoch> = manifest
        .public_dependencies
        .iter()
        .map(|dep| {
            let dep_epoch = dep
                .req
                .epochs()
                .into_iter()
                .next()
                .unwrap_or(ApiEpoch::Major(1));
            (dep.package.clone(), dep_epoch)
        })
        .collect();

    let tokens = tokenize(entry_source);
    let mut parser = SurfaceParser {
        src: entry_source,
        tokens: &tokens,
        pos: 0,
        manifest,
        epoch,
        declarations: BTreeMap::new(),
        explicit_exports: BTreeSet::new(),
    };
    parser.parse_module();

    let exports = parser
        .declarations
        .into_iter()
        .filter(|(name, _)| parser.explicit_exports.contains(name))
        .collect();

    ApiSnapshot {
        package: manifest.name.clone(),
        state_epoch: manifest.state_epoch,
        transactional: manifest.transactional,
        capabilities: manifest.capabilities_required.clone(),
        public_deps,
        exports,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    Arrow,
    Colon,
    Comma,
    Semi,
    Eq,
    Dot,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Newline,
    Other,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokKind,
    start: usize,
    end: usize,
}

fn tokenize(src: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                tokens.push(Token {
                    kind: TokKind::Newline,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' {
                        tokens.push(Token {
                            kind: TokKind::Newline,
                            start: i,
                            end: i + 1,
                        });
                    }
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' | b'\'' => {
                let quote = b;
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                tokens.push(Token {
                    kind: TokKind::Other,
                    start,
                    end: i,
                });
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                tokens.push(Token {
                    kind: TokKind::Arrow,
                    start: i,
                    end: i + 2,
                });
                i += 2;
            }
            b':' => {
                tokens.push(Token {
                    kind: TokKind::Colon,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b',' => {
                tokens.push(Token {
                    kind: TokKind::Comma,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b';' => {
                tokens.push(Token {
                    kind: TokKind::Semi,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'=' if bytes.get(i + 1).copied() != Some(b'=') => {
                tokens.push(Token {
                    kind: TokKind::Eq,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'.' => {
                tokens.push(Token {
                    kind: TokKind::Dot,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'(' => {
                tokens.push(Token {
                    kind: TokKind::LParen,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b')' => {
                tokens.push(Token {
                    kind: TokKind::RParen,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'{' => {
                tokens.push(Token {
                    kind: TokKind::LBrace,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'}' => {
                tokens.push(Token {
                    kind: TokKind::RBrace,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'[' => {
                tokens.push(Token {
                    kind: TokKind::LBracket,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b']' => {
                tokens.push(Token {
                    kind: TokKind::RBracket,
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokKind::Ident(src[start..i].to_string()),
                    start,
                    end: i,
                });
            }
            _ => {
                let start = i;
                let ch_len = src[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
                if !bytes[start].is_ascii_digit() {
                    tokens.push(Token {
                        kind: TokKind::Other,
                        start,
                        end: i,
                    });
                } else {
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    tokens.push(Token {
                        kind: TokKind::Other,
                        start,
                        end: i,
                    });
                }
            }
        }
    }

    tokens
}

struct SurfaceParser<'a> {
    src: &'a str,
    tokens: &'a [Token],
    pos: usize,
    manifest: &'a PackageManifest,
    epoch: ApiEpoch,
    declarations: BTreeMap<String, ExportedItem>,
    explicit_exports: BTreeSet<String>,
}

impl<'a> SurfaceParser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) -> Option<&Token> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek().map(|t| &t.kind), Some(TokKind::Newline)) {
            self.pos += 1;
        }
    }

    fn matches_ident(&self, kw: &str) -> bool {
        matches!(self.peek().map(|t| &t.kind), Some(TokKind::Ident(s)) if s == kw)
    }

    fn consume_ident_str(&mut self) -> Option<String> {
        match self.peek().map(|t| &t.kind) {
            Some(TokKind::Ident(s)) => {
                let name = s.clone();
                self.pos += 1;
                Some(name)
            }
            _ => None,
        }
    }

    fn parse_module(&mut self) {
        while self.pos < self.tokens.len() {
            self.skip_newlines();
            let Some(tok) = self.peek() else {
                break;
            };
            match &tok.kind {
                TokKind::Ident(kw) if kw == "export" => {
                    self.pos += 1;
                    self.parse_export();
                }
                TokKind::Ident(kw) if kw == "async" || kw == "fn" => {
                    if let Some((name, item)) = self.parse_fn() {
                        self.declarations.insert(name, item);
                    }
                }
                TokKind::Ident(kw) if kw == "struct" => {
                    if let Some((name, item)) = self.parse_struct() {
                        self.declarations.insert(name, item);
                    }
                }
                TokKind::Ident(kw) if kw == "enum" => {
                    if let Some((name, item)) = self.parse_enum() {
                        self.declarations.insert(name, item);
                    }
                }
                TokKind::Ident(kw) if kw == "let" || kw == "param" || kw == "const" => {
                    if let Some((name, item)) = self.parse_binding_decl() {
                        self.declarations.insert(name, item);
                    }
                }
                TokKind::LBrace => {
                    self.skip_balanced_braces();
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
    }

    fn parse_export(&mut self) {
        if self.matches_ident("async") || self.matches_ident("fn") {
            if let Some((name, item)) = self.parse_fn() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return;
        }
        if self.matches_ident("struct") {
            if let Some((name, item)) = self.parse_struct() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return;
        }
        if self.matches_ident("enum") {
            if let Some((name, item)) = self.parse_enum() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return;
        }
        if self.matches_ident("let") || self.matches_ident("param") || self.matches_ident("const") {
            if let Some((name, item)) = self.parse_binding_decl() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return;
        }

        // Spec style: `export name1, name2` terminated by newline/semicolon/EOF.
        while let Some(tok) = self.peek() {
            match &tok.kind {
                TokKind::Newline | TokKind::Semi => {
                    self.pos += 1;
                    break;
                }
                TokKind::Comma => {
                    self.pos += 1;
                }
                TokKind::Ident(name) => {
                    self.explicit_exports.insert(name.clone());
                    self.pos += 1;
                }
                TokKind::LBrace => {
                    self.skip_balanced_braces();
                    break;
                }
                _ => break,
            }
        }
    }

    fn parse_fn(&mut self) -> Option<(String, ExportedItem)> {
        let is_async = if self.matches_ident("async") {
            self.pos += 1;
            true
        } else {
            false
        };
        if !self.matches_ident("fn") {
            return None;
        }
        self.pos += 1;
        let name = self.consume_ident_str()?;
        let mut params = Vec::new();
        if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LParen)) {
            self.pos += 1;
            params = self.parse_param_list();
        }
        self.skip_newlines();
        let ret = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Arrow)) {
            self.pos += 1;
            self.parse_type_ref().unwrap_or(TypeRef::Null)
        } else {
            TypeRef::Null
        };
        self.skip_newlines();
        if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LBrace)) {
            self.skip_balanced_braces();
        }
        Some((
            name,
            ExportedItem::Function {
                params,
                ret,
                is_async,
                is_transactional: self.manifest.transactional,
            },
        ))
    }

    fn parse_param_list(&mut self) -> Vec<ParamSpec> {
        let mut params = Vec::new();
        while let Some(tok) = self.peek() {
            match &tok.kind {
                TokKind::Newline | TokKind::Comma => {
                    self.pos += 1;
                }
                TokKind::RParen => {
                    self.pos += 1;
                    break;
                }
                TokKind::Ident(_) => {
                    if self.matches_ident("mut") {
                        self.pos += 1;
                    }
                    let Some(pname) = self.consume_ident_str() else {
                        break;
                    };
                    let ty = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Colon)) {
                        self.pos += 1;
                        self.parse_type_ref().unwrap_or(TypeRef::Null)
                    } else {
                        TypeRef::Null
                    };
                    let has_default = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Eq)) {
                        self.pos += 1;
                        self.skip_expr_until(&[TokKind::Comma, TokKind::RParen], false);
                        true
                    } else {
                        false
                    };
                    params.push(ParamSpec {
                        name: pname,
                        ty,
                        has_default,
                    });
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        params
    }

    fn parse_struct(&mut self) -> Option<(String, ExportedItem)> {
        self.pos += 1; // consume `struct`
        let name = self.consume_ident_str()?;
        self.skip_newlines();
        if !matches!(self.peek().map(|t| &t.kind), Some(TokKind::LBrace)) {
            return None;
        }
        self.pos += 1;

        let mut fields = BTreeMap::new();
        let mut invariants = Vec::new();
        while let Some(tok) = self.peek() {
            match &tok.kind {
                TokKind::Newline | TokKind::Comma | TokKind::Semi => {
                    self.pos += 1;
                }
                TokKind::RBrace => {
                    self.pos += 1;
                    break;
                }
                TokKind::Ident(_) => {
                    let Some(field_name) = self.consume_ident_str() else {
                        break;
                    };
                    let ty = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Colon)) {
                        self.pos += 1;
                        self.parse_type_ref().unwrap_or(TypeRef::Null)
                    } else {
                        TypeRef::Null
                    };
                    let mut has_default = false;
                    if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Eq)) {
                        self.pos += 1;
                        self.skip_expr_until(
                            &[
                                TokKind::Comma,
                                TokKind::RBrace,
                                TokKind::Semi,
                                TokKind::Newline,
                            ],
                            true,
                        );
                        has_default = true;
                    }
                    if self.matches_ident("where") {
                        self.pos += 1;
                        let start_byte = self.peek().map_or(self.src.len(), |t| t.start);
                        let end_byte = self.skip_expr_until(
                            &[
                                TokKind::Comma,
                                TokKind::RBrace,
                                TokKind::Semi,
                                TokKind::Newline,
                            ],
                            false,
                        );
                        if start_byte < end_byte {
                            let canonical = normalize_ws(&self.src[start_byte..end_byte]);
                            if !canonical.is_empty() {
                                invariants.push(format!("{field_name}: {canonical}"));
                            }
                        }
                    }
                    fields.insert(field_name, FieldSpec { ty, has_default });
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Some((name, ExportedItem::Struct { fields, invariants }))
    }

    fn parse_enum(&mut self) -> Option<(String, ExportedItem)> {
        self.pos += 1; // consume `enum`
        let name = self.consume_ident_str()?;
        self.skip_newlines();
        if !matches!(self.peek().map(|t| &t.kind), Some(TokKind::LBrace)) {
            return None;
        }
        self.pos += 1;

        let mut variants = BTreeMap::new();
        while let Some(tok) = self.peek() {
            match &tok.kind {
                TokKind::Newline | TokKind::Comma | TokKind::Semi => {
                    self.pos += 1;
                }
                TokKind::RBrace => {
                    self.pos += 1;
                    break;
                }
                TokKind::Ident(_) => {
                    let Some(var_name) = self.consume_ident_str() else {
                        break;
                    };
                    let mut payloads = Vec::new();
                    if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LParen)) {
                        self.pos += 1;
                        while let Some(t) = self.peek() {
                            match &t.kind {
                                TokKind::Newline | TokKind::Comma => {
                                    self.pos += 1;
                                }
                                TokKind::RParen => {
                                    self.pos += 1;
                                    break;
                                }
                                _ => {
                                    if let Some(ty) = self.parse_type_ref() {
                                        payloads.push(ty);
                                    } else {
                                        self.pos += 1;
                                    }
                                }
                            }
                        }
                    }
                    variants.insert(var_name, payloads);
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Some((name, ExportedItem::Enum { variants }))
    }

    fn parse_binding_decl(&mut self) -> Option<(String, ExportedItem)> {
        self.pos += 1; // consume `let` / `param` / `const`
        if self.matches_ident("mut") {
            self.pos += 1;
        }
        let name = self.consume_ident_str()?;
        let ty = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Colon)) {
            self.pos += 1;
            self.parse_type_ref().unwrap_or(TypeRef::Null)
        } else {
            TypeRef::Null
        };
        self.skip_expr_until(&[TokKind::Newline, TokKind::Semi], false);
        Some((name, ExportedItem::Const { ty }))
    }

    fn parse_type_ref(&mut self) -> Option<TypeRef> {
        let first = self.consume_ident_str()?;
        if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Dot)) {
            self.pos += 1;
            if let Some(type_name) = self.consume_ident_str() {
                if let Some(dep) = self
                    .manifest
                    .public_dependencies
                    .iter()
                    .chain(self.manifest.dependencies.iter())
                    .find(|d| d.alias == first)
                {
                    let dep_epoch = dep
                        .req
                        .epochs()
                        .into_iter()
                        .next()
                        .unwrap_or(ApiEpoch::Major(1));
                    return Some(TypeRef::Nominal(NominalTypeId {
                        package: dep.package.clone(),
                        epoch: dep_epoch,
                        module: "src/lib.r".to_string(),
                        name: type_name,
                    }));
                }
                return Some(TypeRef::Nominal(NominalTypeId {
                    package: self.manifest.name.clone(),
                    epoch: self.epoch,
                    module: self.manifest.entry.clone(),
                    name: format!("{first}.{type_name}"),
                }));
            }
        }

        if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LBracket)) {
            self.pos += 1;
            let ty = match first.as_str() {
                "list" => {
                    let inner = self.parse_type_ref().unwrap_or(TypeRef::Null);
                    self.consume_closing_bracket();
                    TypeRef::List(Box::new(inner))
                }
                "Option" => {
                    let inner = self.parse_type_ref().unwrap_or(TypeRef::Null);
                    self.consume_closing_bracket();
                    TypeRef::Option(Box::new(inner))
                }
                "Result" => {
                    let ok = self.parse_type_ref().unwrap_or(TypeRef::Null);
                    if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Comma)) {
                        self.pos += 1;
                    }
                    let err = self.parse_type_ref().unwrap_or(TypeRef::Null);
                    self.consume_closing_bracket();
                    TypeRef::Result(Box::new(ok), Box::new(err))
                }
                "tuple" => {
                    let elems = self.parse_type_list_until_bracket();
                    TypeRef::Tuple(elems)
                }
                "Fn" => {
                    let params = if self.matches_ident("tuple") {
                        self.pos += 1;
                        if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LBracket)) {
                            self.pos += 1;
                            self.parse_type_list_until_bracket()
                        } else {
                            Vec::new()
                        }
                    } else if matches!(self.peek().map(|t| &t.kind), Some(TokKind::LParen)) {
                        self.pos += 1;
                        let mut ps = Vec::new();
                        while let Some(t) = self.peek() {
                            match &t.kind {
                                TokKind::Comma | TokKind::Newline => self.pos += 1,
                                TokKind::RParen => {
                                    self.pos += 1;
                                    break;
                                }
                                _ => {
                                    if let Some(p) = self.parse_type_ref() {
                                        ps.push(p);
                                    } else {
                                        self.pos += 1;
                                    }
                                }
                            }
                        }
                        ps
                    } else {
                        Vec::new()
                    };
                    if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Comma)) {
                        self.pos += 1;
                    }
                    let ret = self.parse_type_ref().unwrap_or(TypeRef::Null);
                    self.consume_closing_bracket();
                    TypeRef::Fn {
                        params,
                        ret: Box::new(ret),
                    }
                }
                _ => {
                    let _ = self.parse_type_list_until_bracket();
                    TypeRef::Nominal(NominalTypeId {
                        package: self.manifest.name.clone(),
                        epoch: self.epoch,
                        module: self.manifest.entry.clone(),
                        name: first,
                    })
                }
            };
            return Some(ty);
        }

        Some(match first.as_str() {
            "number" | "f64" => TypeRef::Number,
            "int" | "i64" => TypeRef::Int,
            "str" | "string" => TypeRef::Str,
            "bool" => TypeRef::Bool,
            "null" => TypeRef::Null,
            "angle" => TypeRef::Angle,
            "vec2" => TypeRef::Vec2,
            "vec3" => TypeRef::Vec3,
            "vec4" => TypeRef::Vec4,
            "mat4" => TypeRef::Mat4,
            "quat" => TypeRef::Quat,
            "polygon" => TypeRef::Polygon,
            "mesh" => TypeRef::Mesh,
            "sequence" => TypeRef::Sequence,
            _ => TypeRef::Nominal(NominalTypeId {
                package: self.manifest.name.clone(),
                epoch: self.epoch,
                module: self.manifest.entry.clone(),
                name: first,
            }),
        })
    }

    fn parse_type_list_until_bracket(&mut self) -> Vec<TypeRef> {
        let mut out = Vec::new();
        while let Some(tok) = self.peek() {
            match &tok.kind {
                TokKind::Comma | TokKind::Newline => self.pos += 1,
                TokKind::RBracket => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    if let Some(ty) = self.parse_type_ref() {
                        out.push(ty);
                    } else {
                        self.pos += 1;
                    }
                }
            }
        }
        out
    }

    fn consume_closing_bracket(&mut self) {
        let mut depth = 1usize;
        while let Some(tok) = self.peek() {
            match tok.kind {
                TokKind::LBracket => {
                    depth += 1;
                    self.pos += 1;
                }
                TokKind::RBracket => {
                    self.pos += 1;
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                TokKind::Newline | TokKind::Semi => break,
                _ => self.pos += 1,
            }
        }
    }

    fn skip_expr_until(&mut self, stop_at: &[TokKind], stop_at_where: bool) -> usize {
        let mut depth = 0usize;
        let mut last_end = self.peek().map_or(self.src.len(), |t| t.start);
        while let Some(tok) = self.peek() {
            if depth == 0 {
                if stop_at_where && matches!(&tok.kind, TokKind::Ident(kw) if kw == "where") {
                    break;
                }
                if stop_at.contains(&tok.kind) {
                    break;
                }
            }
            match tok.kind {
                TokKind::LParen | TokKind::LBracket | TokKind::LBrace => depth += 1,
                TokKind::RParen | TokKind::RBracket | TokKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            last_end = tok.end;
            self.pos += 1;
        }
        last_end
    }

    fn skip_balanced_braces(&mut self) {
        let Some(first) = self.peek() else {
            return;
        };
        if first.kind != TokKind::LBrace {
            return;
        }
        self.pos += 1;
        let mut depth = 1usize;
        while let Some(tok) = self.bump() {
            match tok.kind {
                TokKind::LBrace => depth += 1,
                TokKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{BumpKind, check_private_dependency_leaks, diff_api};

    #[test]
    fn extracts_rush_functions_structs_enums_consts_and_both_export_forms() {
        let manifest = PackageManifest::parse(
            r#"
[package]
name = "@std/geom"
version = "1.2.0"
state_epoch = 3
transactional = true

[public_dependencies]
math = { package = "@std/math", version = "1.0.0" }
"#,
        )
        .unwrap();

        let src = r#"
// private helper must NOT be exported
fn hidden_helper(x: int) -> int {
    return x + 1i
}

struct Point {
    x: number = 0,
    y: number where y >= 0,
}

enum Shape {
    Circle(number),
    Rect(Point, number),
    Empty,
}

fn norm(p: Point, scale: number = 1) -> Result[math.Vec, str] {
    return Ok(p)
}

export Point, Shape, norm

export const VERSION_CODE: int = 42i
export async fn fetch_mesh(id: str) -> Option[mesh] {
    return None()
}
"#;
        let files = BTreeMap::from([("src/lib.r".to_string(), src.as_bytes().to_vec())]);
        let snap = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &files);

        assert!(!snap.exports.contains_key("hidden_helper"));
        assert_eq!(snap.exports.len(), 5);
        assert_eq!(snap.state_epoch, 3);
        assert!(snap.transactional);
        assert_eq!(
            snap.public_deps.get(&"@std/math".parse().unwrap()),
            Some(&ApiEpoch::Major(1))
        );

        match &snap.exports["Point"] {
            ExportedItem::Struct { fields, invariants } => {
                assert!(fields["x"].has_default);
                assert_eq!(fields["x"].ty, TypeRef::Number);
                assert!(!fields["y"].has_default);
                assert_eq!(invariants, &vec!["y: y >= 0".to_string()]);
            }
            other => panic!("expected struct, got {other:?}"),
        }

        match &snap.exports["Shape"] {
            ExportedItem::Enum { variants } => {
                assert_eq!(variants["Circle"], vec![TypeRef::Number]);
                assert_eq!(variants["Empty"], Vec::<TypeRef>::new());
                assert!(matches!(variants["Rect"][0], TypeRef::Nominal(_)));
            }
            other => panic!("expected enum, got {other:?}"),
        }

        match &snap.exports["norm"] {
            ExportedItem::Function {
                params,
                ret,
                is_async,
                is_transactional,
            } => {
                assert!(!is_async);
                assert!(*is_transactional);
                assert_eq!(params.len(), 2);
                assert!(!params[0].has_default);
                assert!(params[1].has_default);
                assert!(matches!(ret, TypeRef::Result(_, _)));
            }
            other => panic!("expected fn, got {other:?}"),
        }

        assert_eq!(
            snap.exports["VERSION_CODE"],
            ExportedItem::Const { ty: TypeRef::Int }
        );
        match &snap.exports["fetch_mesh"] {
            ExportedItem::Function {
                ret,
                is_async: true,
                ..
            } => {
                assert_eq!(ret, &TypeRef::Option(Box::new(TypeRef::Mesh)));
            }
            other => panic!("expected async fn, got {other:?}"),
        }
    }

    #[test]
    fn early_cutoff_ignores_body_and_private_changes_but_catches_api_changes() {
        let manifest =
            PackageManifest::parse("[package]\nname = \"@std/calc\"\nversion = \"1.0.0\"\n")
                .unwrap();

        let src_v1 = r#"
fn priv_add(a: int, b: int) -> int { return a + b }
export fn add(a: int, b: int) -> int {
    return priv_add(a, b)
}
"#;
        let src_v1_patch = r#"
// refactored body + new private helper
fn fast_add(x: int, y: int) -> int { return x + y + 0i }
export fn add(a: int, b: int) -> int {
    return fast_add(a, b)
}
"#;
        let src_v1_minor = r#"
fn fast_add(x: int, y: int) -> int { return x + y }
export fn add(a: int, b: int) -> int {
    return fast_add(a, b)
}
export fn mul(a: int, b: int) -> int {
    return a * b
}
"#;

        let s1 = extract_api_snapshot_from_source(&manifest, ApiEpoch::Major(1), src_v1);
        let s1_patch =
            extract_api_snapshot_from_source(&manifest, ApiEpoch::Major(1), src_v1_patch);
        let s1_minor =
            extract_api_snapshot_from_source(&manifest, ApiEpoch::Major(1), src_v1_minor);

        assert_eq!(s1.api_hash(), s1_patch.api_hash());
        assert_ne!(s1.api_hash(), s1_minor.api_hash());
        assert_eq!(diff_api(&s1, &s1_minor).required_bump, BumpKind::Minor);
    }

    #[test]
    fn detects_real_private_dependency_leak_in_rush_source() {
        let manifest = PackageManifest::parse(
            r#"
[package]
name = "@studio/ui"
version = "1.0.0"

[dependencies]
internal = { package = "@studio/internal", version = "1.0.0" }
"#,
        )
        .unwrap();

        let src = r#"
import internal
export fn make_widget() -> internal.Widget {
    return internal.create()
}
"#;
        let snap = extract_api_snapshot_from_source(&manifest, ApiEpoch::Major(1), src);
        let priv_deps: BTreeSet<PackageId> = manifest
            .dependencies
            .iter()
            .map(|d| d.package.clone())
            .collect();
        let leaks = check_private_dependency_leaks(&snap, &priv_deps);
        assert_eq!(leaks.len(), 1);
        assert_eq!(leaks[0].export_name, "make_widget");
        assert_eq!(
            leaks[0].referenced_package,
            "@studio/internal".parse().unwrap()
        );
    }
}
