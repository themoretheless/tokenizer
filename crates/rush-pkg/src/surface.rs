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

/// Declaration of a direct submodule (`mod name` / `pub mod name`) inside a Rush file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmoduleDecl {
    /// Submodule identifier (e.g. `"scope"` or `"sync"`).
    pub name: String,
    /// Whether this submodule is publicly re-exported outside the package (`pub mod` / `export mod` / `export name`).
    pub is_public: bool,
}

/// Discovered module in a package's file tree starting from its entrypoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredModule {
    /// Dot-separated submodule path relative to package root (`""` for entrypoint, `"scope"`, `"lazy.sync"`).
    pub module_path: String,
    /// Normalized relative path inside the package (e.g. `"src/lib.r"`, `"src/lazy/mod.r"`).
    pub rel_path: String,
    /// Effective visibility from package root (`parent.is_public && decl.is_public`).
    pub is_public: bool,
    /// Direct `mod` / `pub mod` children declared inside this module.
    pub children: Vec<SubmoduleDecl>,
}

/// Error returned while discovering or validating submodules in a Rush package tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmoduleError {
    /// Submodule name failed identifier rules (`[a-z][a-z0-9_]*` and not reserved).
    InvalidName {
        /// Declaring module path.
        parent: String,
        /// Invalid submodule name.
        name: String,
    },
    /// Declared submodule has neither `<name>.r` nor `<name>/mod.r`.
    MissingFile {
        /// Declaring module path.
        parent: String,
        /// Submodule name.
        name: String,
        /// Expected single-file module candidate path.
        file_candidate: String,
        /// Expected directory module candidate path.
        dir_candidate: String,
    },
    /// Declared submodule has both `<name>.r` and `<name>/mod.r` present.
    AmbiguousFile {
        /// Declaring module path.
        parent: String,
        /// Submodule name.
        name: String,
        /// Conflicting single-file module path.
        file_candidate: String,
        /// Conflicting directory module path.
        dir_candidate: String,
    },
    /// Submodule hierarchy formed a cycle pointing back to an already-visited file.
    Cycle {
        /// Relative module path forming the cycle.
        path: String,
    },
}

impl std::fmt::Display for SubmoduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName { parent, name } => {
                write!(f, "invalid submodule name '{name}' declared in '{parent}'")
            }
            Self::MissingFile {
                parent,
                name,
                file_candidate,
                dir_candidate,
            } => write!(
                f,
                "submodule '{name}' declared in '{parent}' not found (expected '{file_candidate}' or '{dir_candidate}')"
            ),
            Self::AmbiguousFile {
                parent,
                name,
                file_candidate,
                dir_candidate,
            } => write!(
                f,
                "ambiguous submodule '{name}' declared in '{parent}': both '{file_candidate}' and '{dir_candidate}' exist"
            ),
            Self::Cycle { path } => {
                write!(f, "cyclic submodule inclusion detected at '{path}'")
            }
        }
    }
}

impl std::error::Error for SubmoduleError {}

fn is_valid_submodule_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    {
        return false;
    }
    !matches!(
        name,
        "self" | "super" | "mod" | "lib" | "pub" | "export" | "import" | "use"
    )
}

fn upsert_submodule_decl(out: &mut Vec<SubmoduleDecl>, name: String, is_public: bool) {
    if let Some(existing) = out.iter_mut().find(|d| d.name == name) {
        if is_public {
            existing.is_public = true;
        }
    } else {
        out.push(SubmoduleDecl { name, is_public });
    }
}

fn skip_balanced_tokens(tokens: &[Token], mut i: usize) -> usize {
    type TokPred = fn(&TokKind) -> bool;
    let (is_open, is_close): (TokPred, TokPred) = match tokens.get(i).map(|t| &t.kind) {
        Some(TokKind::LBrace) => (
            |k| matches!(k, TokKind::LBrace),
            |k| matches!(k, TokKind::RBrace),
        ),
        Some(TokKind::LParen) => (
            |k| matches!(k, TokKind::LParen),
            |k| matches!(k, TokKind::RParen),
        ),
        Some(TokKind::LBracket) => (
            |k| matches!(k, TokKind::LBracket),
            |k| matches!(k, TokKind::RBracket),
        ),
        _ => return i + 1,
    };
    let mut depth = 0usize;
    while i < tokens.len() {
        let kind = &tokens[i].kind;
        if is_open(kind) {
            depth += 1;
        } else if is_close(kind) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

/// Parses top-level `mod <name>`, `pub mod <name>`, `export mod <name>`, and
/// `export <mod_name>` visibility upgrades from a Rush source file.
pub fn parse_submodule_decls(source: &str) -> Vec<SubmoduleDecl> {
    let tokens = tokenize(source);
    let mut decls = Vec::new();
    let mut exported_idents = BTreeSet::new();
    let mut i = 0usize;
    let mut at_stmt_start = true;

    while i < tokens.len() {
        match &tokens[i].kind {
            TokKind::Newline | TokKind::Semi => {
                at_stmt_start = true;
                i += 1;
            }
            TokKind::LBrace | TokKind::LParen | TokKind::LBracket => {
                let is_brace = matches!(tokens[i].kind, TokKind::LBrace);
                i = skip_balanced_tokens(&tokens, i);
                if is_brace {
                    at_stmt_start = true;
                }
            }
            TokKind::Ident(kw) if at_stmt_start && kw == "pub" => {
                at_stmt_start = false;
                if matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokKind::Ident(m)) if m == "mod")
                    && let Some(TokKind::Ident(name)) = tokens.get(i + 2).map(|t| &t.kind)
                {
                    upsert_submodule_decl(&mut decls, name.clone(), true);
                    i += 3;
                    continue;
                }
                i += 1;
            }
            TokKind::Ident(kw) if at_stmt_start && kw == "mod" => {
                at_stmt_start = false;
                if let Some(TokKind::Ident(name)) = tokens.get(i + 1).map(|t| &t.kind) {
                    upsert_submodule_decl(&mut decls, name.clone(), false);
                    i += 2;
                    continue;
                }
                i += 1;
            }
            TokKind::Ident(kw) if at_stmt_start && kw == "export" => {
                at_stmt_start = false;
                i += 1;
                if matches!(tokens.get(i).map(|t| &t.kind), Some(TokKind::Ident(m)) if m == "mod") {
                    if let Some(TokKind::Ident(name)) = tokens.get(i + 1).map(|t| &t.kind) {
                        upsert_submodule_decl(&mut decls, name.clone(), true);
                        i += 2;
                    }
                    continue;
                }
                if matches!(
                    tokens.get(i).map(|t| &t.kind),
                    Some(TokKind::Ident(next))
                        if matches!(
                            next.as_str(),
                            "fn" | "async" | "struct" | "enum" | "let" | "param" | "const"
                        )
                ) {
                    continue;
                }
                while let Some(tok) = tokens.get(i) {
                    match &tok.kind {
                        TokKind::Newline | TokKind::Semi => {
                            at_stmt_start = true;
                            i += 1;
                            break;
                        }
                        TokKind::Comma => i += 1,
                        TokKind::Ident(name) => {
                            exported_idents.insert(name.clone());
                            i += 1;
                        }
                        _ => break,
                    }
                }
            }
            _ => {
                at_stmt_start = false;
                i += 1;
            }
        }
    }

    for decl in &mut decls {
        if exported_idents.contains(&decl.name) {
            decl.is_public = true;
        }
    }
    decls
}

fn child_base_dir(entry_rel_path: &str, parent_rel: &str) -> String {
    if parent_rel == entry_rel_path || parent_rel == "mod.r" || parent_rel.ends_with("/mod.r") {
        parent_rel
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default()
    } else if let Some(stem) = parent_rel.strip_suffix(".r") {
        stem.to_string()
    } else {
        parent_rel
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default()
    }
}

fn discover_recursive(
    entry_rel_path: &str,
    rel_path: &str,
    module_path: String,
    is_public: bool,
    files: &BTreeMap<String, Vec<u8>>,
    visited: &mut BTreeSet<String>,
    out: &mut Vec<DiscoveredModule>,
) -> Result<(), SubmoduleError> {
    let source = files
        .get(rel_path)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or("");
    let children = parse_submodule_decls(source);
    let base_dir = child_base_dir(entry_rel_path, rel_path);

    out.push(DiscoveredModule {
        module_path: module_path.clone(),
        rel_path: rel_path.to_string(),
        is_public,
        children: children.clone(),
    });

    for child in &children {
        if !is_valid_submodule_name(&child.name) {
            return Err(SubmoduleError::InvalidName {
                parent: rel_path.to_string(),
                name: child.name.clone(),
            });
        }
        let file_candidate = if base_dir.is_empty() {
            format!("{}.r", child.name)
        } else {
            format!("{base_dir}/{}.r", child.name)
        };
        let dir_candidate = if base_dir.is_empty() {
            format!("{}/mod.r", child.name)
        } else {
            format!("{base_dir}/{}/mod.r", child.name)
        };

        let has_file = files.contains_key(&file_candidate);
        let has_dir = files.contains_key(&dir_candidate);
        let child_rel = match (has_file, has_dir) {
            (true, true) => {
                return Err(SubmoduleError::AmbiguousFile {
                    parent: rel_path.to_string(),
                    name: child.name.clone(),
                    file_candidate,
                    dir_candidate,
                });
            }
            (false, false) => {
                return Err(SubmoduleError::MissingFile {
                    parent: rel_path.to_string(),
                    name: child.name.clone(),
                    file_candidate,
                    dir_candidate,
                });
            }
            (true, false) => file_candidate,
            (false, true) => dir_candidate,
        };

        if !visited.insert(child_rel.clone()) {
            return Err(SubmoduleError::Cycle { path: child_rel });
        }

        let child_mod_path = if module_path.is_empty() {
            child.name.clone()
        } else {
            format!("{module_path}.{}", child.name)
        };
        discover_recursive(
            entry_rel_path,
            &child_rel,
            child_mod_path,
            is_public && child.is_public,
            files,
            visited,
            out,
        )?;
    }

    Ok(())
}

/// Discovers the module tree rooted at `entry_rel_path` by following `mod` / `pub mod` declarations.
pub fn discover_package_modules(
    entry_rel_path: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<DiscoveredModule>, SubmoduleError> {
    let Some(entry_bytes) = files.get(entry_rel_path) else {
        return Ok(Vec::new());
    };
    if std::str::from_utf8(entry_bytes).is_err() {
        return Ok(Vec::new());
    }

    let mut visited = BTreeSet::from([entry_rel_path.to_string()]);
    let mut out = Vec::new();
    discover_recursive(
        entry_rel_path,
        entry_rel_path,
        String::new(),
        true,
        files,
        &mut visited,
        &mut out,
    )?;
    Ok(out)
}

fn extract_module_exports(
    manifest: &PackageManifest,
    epoch: ApiEpoch,
    module_rel_path: &str,
    source: &str,
) -> BTreeMap<String, ExportedItem> {
    let tokens = tokenize(source);
    let mut parser = SurfaceParser {
        src: source,
        tokens: &tokens,
        pos: 0,
        manifest,
        epoch,
        module_rel_path,
        declarations: BTreeMap::new(),
        explicit_exports: BTreeSet::new(),
    };
    parser.parse_module();

    parser
        .declarations
        .into_iter()
        .filter(|(name, _)| parser.explicit_exports.contains(name))
        .collect()
}

/// Extracts a canonical [`ApiSnapshot`] from a package's `manifest` and source `files` tree.
///
/// Includes public submodules (`pub mod` / `export mod` / `export <submod>`) under
/// dot-qualified keys (`"<submodule>.<item>"`), while excluding private submodules so
/// changes inside private submodules preserve `api_hash` (early cutoff).
/// If the entry module (`manifest.entry`) is absent or invalid UTF-8, returns an
/// [`ApiSnapshot`] with empty exports and populated manifest metadata.
pub fn extract_api_snapshot(
    manifest: &PackageManifest,
    epoch: ApiEpoch,
    files: &BTreeMap<String, Vec<u8>>,
) -> ApiSnapshot {
    let entry_source = files
        .get(&manifest.entry)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or("");
    let mut snapshot = extract_api_snapshot_from_source(manifest, epoch, entry_source);

    if let Ok(discovered) = discover_package_modules(&manifest.entry, files) {
        for module in discovered {
            if module.module_path.is_empty() || !module.is_public {
                continue;
            }
            let Some(sub_source) = files
                .get(&module.rel_path)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
            else {
                continue;
            };
            let sub_exports = extract_module_exports(manifest, epoch, &module.rel_path, sub_source);
            for (name, item) in sub_exports {
                snapshot
                    .exports
                    .insert(format!("{}.{}", module.module_path, name), item);
            }
        }
    }

    snapshot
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

    let exports = extract_module_exports(manifest, epoch, &manifest.entry, entry_source);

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
    module_rel_path: &'a str,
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
                TokKind::Ident(kw) if kw == "pub" => {
                    self.pos += 1;
                    self.parse_pub();
                }
                TokKind::Ident(kw) if kw == "mod" => {
                    self.pos += 1;
                    let _ = self.consume_ident_str();
                    if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Semi)) {
                        self.pos += 1;
                    }
                }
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

    fn parse_pub(&mut self) {
        if self.matches_ident("mod") {
            self.pos += 1;
            let _ = self.consume_ident_str();
            if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Semi)) {
                self.pos += 1;
            }
            return;
        }
        self.parse_exported_decl();
    }

    fn parse_exported_decl(&mut self) -> bool {
        if self.matches_ident("async") || self.matches_ident("fn") {
            if let Some((name, item)) = self.parse_fn() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return true;
        }
        if self.matches_ident("struct") {
            if let Some((name, item)) = self.parse_struct() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return true;
        }
        if self.matches_ident("enum") {
            if let Some((name, item)) = self.parse_enum() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return true;
        }
        if self.matches_ident("let") || self.matches_ident("param") || self.matches_ident("const") {
            if let Some((name, item)) = self.parse_binding_decl() {
                self.explicit_exports.insert(name.clone());
                self.declarations.insert(name, item);
            }
            return true;
        }
        false
    }

    fn parse_export(&mut self) {
        if self.matches_ident("mod") {
            self.pos += 1;
            let _ = self.consume_ident_str();
            if matches!(self.peek().map(|t| &t.kind), Some(TokKind::Semi)) {
                self.pos += 1;
            }
            return;
        }
        if self.parse_exported_decl() {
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
            let mut segments = vec![first];
            while matches!(self.peek().map(|t| &t.kind), Some(TokKind::Dot)) {
                self.pos += 1;
                if let Some(seg) = self.consume_ident_str() {
                    segments.push(seg);
                } else {
                    break;
                }
            }
            if segments.len() >= 2 {
                if let Some(dep) = self
                    .manifest
                    .public_dependencies
                    .iter()
                    .chain(self.manifest.dependencies.iter())
                    .find(|d| d.alias == segments[0])
                {
                    let dep_epoch = dep
                        .req
                        .epochs()
                        .into_iter()
                        .next()
                        .unwrap_or(ApiEpoch::Major(1));
                    let type_name = segments.last().cloned().unwrap_or_default();
                    let module = if segments.len() == 2 {
                        "src/lib.r".to_string()
                    } else {
                        format!("src/{}.r", segments[1..segments.len() - 1].join("/"))
                    };
                    return Some(TypeRef::Nominal(NominalTypeId {
                        package: dep.package.clone(),
                        epoch: dep_epoch,
                        module,
                        name: type_name,
                    }));
                }
                return Some(TypeRef::Nominal(NominalTypeId {
                    package: self.manifest.name.clone(),
                    epoch: self.epoch,
                    module: self.module_rel_path.to_string(),
                    name: segments.join("."),
                }));
            }
            let first = segments.into_iter().next().unwrap();
            return Some(TypeRef::Nominal(NominalTypeId {
                package: self.manifest.name.clone(),
                epoch: self.epoch,
                module: self.module_rel_path.to_string(),
                name: first,
            }));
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
                        module: self.module_rel_path.to_string(),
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
                module: self.module_rel_path.to_string(),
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

    #[test]
    fn discovers_file_and_dir_submodules_and_enforces_visibility_and_errors() {
        let files = BTreeMap::from([
            (
                "src/lib.r".to_string(),
                b"pub mod scope\npub mod lazy\nmod internal\n".to_vec(),
            ),
            ("src/scope.r".to_string(), b"pub fn create() {}".to_vec()),
            ("src/lazy/mod.r".to_string(), b"pub mod sync\n".to_vec()),
            ("src/lazy/sync.r".to_string(), b"pub fn once() {}".to_vec()),
            (
                "src/internal.r".to_string(),
                b"pub mod hidden\npub fn secret() {}".to_vec(),
            ),
            (
                "src/internal/hidden.r".to_string(),
                b"pub fn buried() {}".to_vec(),
            ),
        ]);

        let discovered = discover_package_modules("src/lib.r", &files).unwrap();
        let summary: Vec<(&str, &str, bool)> = discovered
            .iter()
            .map(|m| (m.module_path.as_str(), m.rel_path.as_str(), m.is_public))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("", "src/lib.r", true),
                ("scope", "src/scope.r", true),
                ("lazy", "src/lazy/mod.r", true),
                ("lazy.sync", "src/lazy/sync.r", true),
                ("internal", "src/internal.r", false),
                ("internal.hidden", "src/internal/hidden.r", false),
            ]
        );

        let missing = BTreeMap::from([("src/lib.r".to_string(), b"pub mod absent\n".to_vec())]);
        assert!(matches!(
            discover_package_modules("src/lib.r", &missing),
            Err(SubmoduleError::MissingFile { name, .. }) if name == "absent"
        ));

        let ambiguous = BTreeMap::from([
            ("src/lib.r".to_string(), b"pub mod scope\n".to_vec()),
            ("src/scope.r".to_string(), b"".to_vec()),
            ("src/scope/mod.r".to_string(), b"".to_vec()),
        ]);
        assert!(matches!(
            discover_package_modules("src/lib.r", &ambiguous),
            Err(SubmoduleError::AmbiguousFile { name, .. }) if name == "scope"
        ));

        let invalid = BTreeMap::from([("src/lib.r".to_string(), b"pub mod BadName\n".to_vec())]);
        assert!(matches!(
            discover_package_modules("src/lib.r", &invalid),
            Err(SubmoduleError::InvalidName { name, .. }) if name == "BadName"
        ));
    }

    #[test]
    fn submodule_api_snapshot_semver_early_cutoff_and_private_dep_leak() {
        let manifest = PackageManifest::parse(
            r#"
[package]
name = "@std/lifecycle"
version = "1.0.0"

[dependencies]
priv_dep = { package = "@std/secret", version = "1.0.0" }
"#,
        )
        .unwrap();

        let base_files = BTreeMap::from([
            (
                "src/lib.r".to_string(),
                b"pub mod scope\npub mod lazy\nmod internal\npub fn version() -> int { return 1i }\n"
                    .to_vec(),
            ),
            (
                "src/scope.r".to_string(),
                b"pub struct Scope { cap: int }\npub fn new(cap: int) -> Scope { return Scope { cap: cap } }\n"
                    .to_vec(),
            ),
            ("src/lazy/mod.r".to_string(), b"pub mod sync\n".to_vec()),
            (
                "src/lazy/sync.r".to_string(),
                b"export fn once(x: int) -> int { return x }\n".to_vec(),
            ),
            (
                "src/internal.r".to_string(),
                b"pub fn helper() -> int { return 10i }\n".to_vec(),
            ),
        ]);

        let snap1 = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &base_files);
        assert!(snap1.exports.contains_key("version"));
        assert!(snap1.exports.contains_key("scope.Scope"));
        assert!(snap1.exports.contains_key("scope.new"));
        assert!(snap1.exports.contains_key("lazy.sync.once"));
        assert!(!snap1.exports.contains_key("internal.helper"));

        match &snap1.exports["scope.new"] {
            ExportedItem::Function {
                ret: TypeRef::Nominal(nom),
                ..
            } => {
                assert_eq!(nom.module, "src/scope.r");
                assert_eq!(nom.name, "Scope");
            }
            other => panic!("expected scope.new fn, got {other:?}"),
        }

        // Editing a private submodule must preserve `api_hash` (early cutoff).
        let mut patch_files = base_files.clone();
        patch_files.insert(
            "src/internal.r".to_string(),
            b"pub fn helper() -> int { return 99i }\npub struct Hidden { a: int }\n".to_vec(),
        );
        let snap_patch = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &patch_files);
        assert_eq!(snap1.api_hash(), snap_patch.api_hash());
        assert_eq!(diff_api(&snap1, &snap_patch).required_bump, BumpKind::Patch);

        // Adding a `pub fn` inside a public submodule requires Minor.
        let mut minor_files = base_files.clone();
        minor_files.insert(
            "src/scope.r".to_string(),
            b"pub struct Scope { cap: int }\npub fn new(cap: int) -> Scope { return Scope { cap: cap } }\npub fn close(s: Scope) -> int { return 0i }\n".to_vec(),
        );
        let snap_minor = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &minor_files);
        assert_eq!(diff_api(&snap1, &snap_minor).required_bump, BumpKind::Minor);

        // Making `pub mod scope` private requires Major.
        let mut major_files = base_files.clone();
        major_files.insert(
            "src/lib.r".to_string(),
            b"mod scope\npub mod lazy\nmod internal\npub fn version() -> int { return 1i }\n"
                .to_vec(),
        );
        let snap_major = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &major_files);
        assert_eq!(diff_api(&snap1, &snap_major).required_bump, BumpKind::Major);

        // Leaking a private dependency submodule type in `src/scope.r` must be caught.
        let mut leak_files = base_files;
        leak_files.insert(
            "src/scope.r".to_string(),
            b"pub fn leak() -> priv_dep.sub.Secret { return 0 }\n".to_vec(),
        );
        let snap_leak = extract_api_snapshot(&manifest, ApiEpoch::Major(1), &leak_files);
        let priv_deps: BTreeSet<PackageId> = manifest
            .dependencies
            .iter()
            .map(|d| d.package.clone())
            .collect();
        let leaks = check_private_dependency_leaks(&snap_leak, &priv_deps);
        assert_eq!(leaks.len(), 1);
        assert_eq!(leaks[0].export_name, "scope.leak");
        assert_eq!(leaks[0].referenced_package, "@std/secret".parse().unwrap());
    }

    #[test]
    fn ignores_mod_inside_expressions_params_and_braces() {
        let src = "\
let r = a mod b
let s = (mod expr) + [mod idx]
fn helper(mod: int) -> int {
    mod inner_ignored
    return mod
}
pub mod scope
mod internal
";
        let decls = parse_submodule_decls(src);
        assert_eq!(
            decls,
            vec![
                SubmoduleDecl {
                    name: "scope".to_string(),
                    is_public: true,
                },
                SubmoduleDecl {
                    name: "internal".to_string(),
                    is_public: false,
                },
            ]
        );
    }
}
