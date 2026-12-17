//! Declarative `rush.pkg` manifest and `rush.lock` lockfile parser, validator, and serializer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::core::{ApiEpoch, Capability, CapabilitySet, PackageId, Version, VersionReq};
use crate::git::{GitDependencySpec, GitOid, GitRef, GitUrl, validate_subdir};
use crate::hash::ContentHash;

/// Error returned while parsing a `rush.pkg` or `rush.lock` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based line number where the error occurred.
    pub line: usize,
    /// Human-readable error message.
    pub message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// Validation error reported by [`PackageManifest::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError {
    /// Human-readable validation failure reason.
    pub message: String,
}

impl ManifestError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

/// Declared dependency edge inside a manifest or index entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencySpec {
    /// Local import alias inside the declaring package's Rush modules.
    pub alias: String,
    /// Target scoped package identifier.
    pub package: PackageId,
    /// Strict version requirement.
    pub req: VersionReq,
    /// `true` when declared under `[public_dependencies]`.
    pub is_public: bool,
    /// Optional local workspace/override path.
    pub path: Option<String>,
    /// Optional decentralized Git repository source.
    pub git: Option<GitDependencySpec>,
}

/// Root-level security and update policy (`[policy]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyConfig {
    /// Minimum age of a release in seconds before auto-selection (`cooldown`).
    pub cooldown_secs: u64,
    /// Whether pre-release versions may be chosen globally.
    pub allow_prerelease: bool,
    /// Whether yanked versions are rejected during resolution.
    pub deny_yanked: bool,
    /// Whether versions with security advisories are rejected.
    pub deny_advisories: bool,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            cooldown_secs: 72 * 3600,
            allow_prerelease: false,
            deny_yanked: true,
            deny_advisories: true,
        }
    }
}

/// Parses human-readable durations such as `"72h"`, `"30m"`, `"7d"`, or `"0s"`.
pub fn parse_duration_secs(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty duration".to_string());
    }
    if let Some(num) = trimmed.strip_suffix('s') {
        return num
            .trim()
            .parse::<u64>()
            .map_err(|_| format!("invalid seconds duration '{raw}'"));
    }
    if let Some(num) = trimmed.strip_suffix('m') {
        return num
            .trim()
            .parse::<u64>()
            .map(|v| v * 60)
            .map_err(|_| format!("invalid minutes duration '{raw}'"));
    }
    if let Some(num) = trimmed.strip_suffix('h') {
        return num
            .trim()
            .parse::<u64>()
            .map(|v| v * 3600)
            .map_err(|_| format!("invalid hours duration '{raw}'"));
    }
    if let Some(num) = trimmed.strip_suffix('d') {
        return num
            .trim()
            .parse::<u64>()
            .map(|v| v * 86_400)
            .map_err(|_| format!("invalid days duration '{raw}'"));
    }
    trimmed
        .parse::<u64>()
        .map_err(|_| format!("duration '{raw}' must end with s, m, h, or d"))
}

fn validate_registry_spec(spec: &str, line: usize) -> Result<(), ParseError> {
    if spec.is_empty() {
        return Err(ParseError::new(line, "registry endpoint cannot be empty"));
    }
    if spec.starts_with('-') {
        return Err(ParseError::new(
            line,
            format!("registry endpoint '{spec}' cannot start with '-'"),
        ));
    }
    if spec
        .chars()
        .any(|c| c.is_control() || c.is_ascii_whitespace())
    {
        return Err(ParseError::new(
            line,
            format!("registry endpoint '{spec}' cannot contain whitespace or control characters"),
        ));
    }
    Ok(())
}

fn is_valid_scope_key(scope: &str) -> bool {
    let bytes = scope.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() || bytes[bytes.len() - 1] == b'-' {
        return false;
    }
    if scope.contains("--") {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Root-level `[registries]` routing configuration (`default` and per-scope overrides).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegistryConfig {
    /// Default sparse registry URL (`http://`/`https://`) or local directory / `file://` path.
    pub default: Option<String>,
    /// Scoped registry overrides keyed by normalized scope name without leading `@`.
    pub scoped: BTreeMap<String, String>,
}

impl RegistryConfig {
    /// Returns `true` if neither `default` nor any scoped registry is configured.
    pub fn is_empty(&self) -> bool {
        self.default.is_none() && self.scoped.is_empty()
    }
}

/// Parsed representation of a `rush.pkg` manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    /// Package identifier `@scope/name`.
    pub name: PackageId,
    /// Package SemVer version (may be `0.0.0` placeholder when derived from Git tags).
    pub version: Version,
    /// `true` if `version` was explicitly declared in `[package]`, `false` when inferred from Git tags.
    pub version_explicit: bool,
    /// Minimum required Rush language version.
    pub lang_req: Option<Version>,
    /// `StateValue` schema epoch for hot-reload compatibility.
    pub state_epoch: u32,
    /// SPDX license expression.
    pub license: Option<String>,
    /// Primary entry module relative path (defaults to `"src/lib.r"`).
    pub entry: String,
    /// Whether this package forbids multiple `ApiEpoch` instances in one graph.
    pub singleton: bool,
    /// Whether this package guarantees transactionality (`try { ... }`).
    pub transactional: bool,
    /// Named export sub-modules (`"."` -> `"src/lib.r"`).
    pub exports: BTreeMap<String, String>,
    /// Required host capabilities.
    pub capabilities_required: CapabilitySet,
    /// Optional host capabilities.
    pub capabilities_optional: CapabilitySet,
    /// Dependencies whose nominal types appear in exported APIs.
    pub public_dependencies: Vec<DependencySpec>,
    /// Private implementation dependencies.
    pub dependencies: Vec<DependencySpec>,
    /// Development/test dependencies (excluded from downstream consumers).
    pub dev_dependencies: Vec<DependencySpec>,
    /// Workspace member globs/paths (root only).
    pub workspace_members: Vec<String>,
    /// Root policy configuration (root only).
    pub policy: PolicyConfig,
    /// Explicit per-package capability grants (root only).
    pub grants: BTreeMap<PackageId, CapabilitySet>,
    /// Local path overrides (root only).
    pub overrides: BTreeMap<PackageId, String>,
    /// Sparse/HTTP registry routing configuration (root only).
    pub registries: RegistryConfig,
    has_root_only_sections: bool,
}

impl PackageManifest {
    /// Parses a `rush.pkg` manifest from TOML subset text.
    pub fn parse(src: &str) -> Result<Self, ParseError> {
        Self::parse_with_mode(src, false)
    }

    /// Parses a legacy `Rush.toml` manifest (unscoped names, `kind = "lib"|"bin"`, `rush = "..."`)
    /// into a unified [`PackageManifest`].
    pub fn parse_rush_toml(src: &str) -> Result<Self, ParseError> {
        Self::parse_with_mode(src, true)
    }

    /// Parses a manifest file, dispatching `Rush.toml` to [`Self::parse_rush_toml`] and
    /// `rush.pkg` (or any other file) to [`Self::parse`].
    pub fn parse_manifest_file(file_name: &str, src: &str) -> Result<Self, ParseError> {
        let base = std::path::Path::new(file_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(file_name);
        if base == "Rush.toml" {
            Self::parse_rush_toml(src)
        } else {
            Self::parse(src)
        }
    }

    fn parse_with_mode(src: &str, legacy_rush_toml: bool) -> Result<Self, ParseError> {
        let doc = parse_toml(src)?;
        let pkg_table = doc
            .tables
            .get("package")
            .ok_or_else(|| ParseError::new(1, "missing [package] section"))?;

        let raw_name = require_str(pkg_table, "name")?;
        let name: PackageId = if let Ok(id) = raw_name.parse() {
            id
        } else if legacy_rush_toml {
            normalize_legacy_package_id(raw_name, 1)?
        } else {
            return Err(raw_name
                .parse::<PackageId>()
                .map_err(|e| ParseError::new(1, format!("invalid package.name: {e}")))
                .unwrap_err());
        };
        let (version, version_explicit) = match pkg_table.get("version") {
            Some(v) => {
                let s = v
                    .as_str()
                    .ok_or_else(|| ParseError::new(v.line, "package.version must be a string"))?;
                let parsed: Version = s.parse().map_err(|e| {
                    ParseError::new(v.line, format!("invalid package.version: {e}"))
                })?;
                (parsed, true)
            }
            None => (Version::new(0, 0, 0), false),
        };

        let lang_req =
            match pkg_table.get("lang") {
                Some(v) => {
                    let s = v.as_str().ok_or_else(|| {
                        ParseError::new(v.line, "package.lang must be a version string")
                    })?;
                    let cleaned = s.strip_prefix(">=").unwrap_or(s).trim();
                    Some(cleaned.parse::<Version>().map_err(|e| {
                        ParseError::new(v.line, format!("invalid package.lang: {e}"))
                    })?)
                }
                None if legacy_rush_toml => match pkg_table.get("rush") {
                    Some(v) => {
                        let s = v.as_str().ok_or_else(|| {
                            ParseError::new(v.line, "package.rush must be a version string")
                        })?;
                        let cleaned = s
                            .trim()
                            .trim_start_matches(['^', '~', '>', '<', '='])
                            .trim();
                        Some(cleaned.parse::<Version>().map_err(|e| {
                            ParseError::new(v.line, format!("invalid package.rush: {e}"))
                        })?)
                    }
                    None => None,
                },
                None => None,
            };

        let state_epoch = match pkg_table.get("state_epoch") {
            Some(v) => v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| ParseError::new(v.line, "state_epoch must be a u32 integer"))?,
            None => 1,
        };

        let license = match pkg_table.get("license") {
            Some(v) => Some(
                v.as_str()
                    .ok_or_else(|| ParseError::new(v.line, "license must be a string"))?
                    .to_string(),
            ),
            None => None,
        };

        let default_entry = if legacy_rush_toml {
            match pkg_table.get("kind") {
                Some(v) => match v.as_str() {
                    Some("bin") => "src/main.r".to_string(),
                    Some("lib") => "src/lib.r".to_string(),
                    _ => {
                        return Err(ParseError::new(
                            v.line,
                            "package.kind must be \"lib\" or \"bin\"",
                        ));
                    }
                },
                None => "src/lib.r".to_string(),
            }
        } else {
            "src/lib.r".to_string()
        };

        let entry = match pkg_table.get("entry") {
            Some(v) => v
                .as_str()
                .ok_or_else(|| ParseError::new(v.line, "entry must be a string"))?
                .to_string(),
            None => default_entry,
        };

        let singleton = match pkg_table.get("singleton") {
            Some(v) => v
                .as_bool()
                .ok_or_else(|| ParseError::new(v.line, "singleton must be a boolean"))?,
            None => false,
        };

        let transactional = match pkg_table.get("transactional") {
            Some(v) => v
                .as_bool()
                .ok_or_else(|| ParseError::new(v.line, "transactional must be a boolean"))?,
            None => true,
        };

        let mut exports = BTreeMap::new();
        if let Some(exp_table) = doc.tables.get("exports") {
            for (k, v) in exp_table {
                let path = v
                    .as_str()
                    .ok_or_else(|| ParseError::new(v.line, "export entry must be a file path"))?;
                exports.insert(k.clone(), path.to_string());
            }
        } else {
            exports.insert(".".to_string(), entry.clone());
        }

        let mut capabilities_required = CapabilitySet::new();
        let mut capabilities_optional = CapabilitySet::new();
        if let Some(caps_table) = doc.tables.get("capabilities") {
            if let Some(req_val) = caps_table.get("required") {
                for item in req_val.as_str_array()? {
                    let cap: Capability = item
                        .parse()
                        .map_err(|e| ParseError::new(req_val.line, format!("{e}")))?;
                    capabilities_required.insert(cap);
                }
            }
            if let Some(opt_val) = caps_table.get("optional") {
                for item in opt_val.as_str_array()? {
                    let cap: Capability = item
                        .parse()
                        .map_err(|e| ParseError::new(opt_val.line, format!("{e}")))?;
                    capabilities_optional.insert(cap);
                }
            }
        }

        let public_dependencies = parse_dep_section(
            doc.tables.get("public_dependencies"),
            true,
            legacy_rush_toml,
        )?;
        let dependencies =
            parse_dep_section(doc.tables.get("dependencies"), false, legacy_rush_toml)?;
        let dev_dependencies =
            parse_dep_section(doc.tables.get("dev_dependencies"), false, legacy_rush_toml)?;

        let mut workspace_members = Vec::new();
        let mut has_root_only_sections = false;
        if let Some(ws) = doc.tables.get("workspace") {
            has_root_only_sections = true;
            if let Some(members) = ws.get("members") {
                workspace_members = members.as_str_array()?;
            }
        }

        let mut policy = PolicyConfig::default();
        if let Some(pol) = doc.tables.get("policy") {
            has_root_only_sections = true;
            if let Some(v) = pol.get("cooldown") {
                let s = v
                    .as_str()
                    .ok_or_else(|| ParseError::new(v.line, "policy.cooldown must be a string"))?;
                policy.cooldown_secs =
                    parse_duration_secs(s).map_err(|e| ParseError::new(v.line, e))?;
            }
            if let Some(v) = pol.get("allow_prerelease") {
                policy.allow_prerelease = v
                    .as_bool()
                    .ok_or_else(|| ParseError::new(v.line, "allow_prerelease must be bool"))?;
            }
            if let Some(v) = pol.get("deny_yanked") {
                policy.deny_yanked = v
                    .as_bool()
                    .ok_or_else(|| ParseError::new(v.line, "deny_yanked must be bool"))?;
            }
            if let Some(v) = pol.get("deny_advisories") {
                policy.deny_advisories = v
                    .as_bool()
                    .ok_or_else(|| ParseError::new(v.line, "deny_advisories must be bool"))?;
            }
        }

        let mut grants = BTreeMap::new();
        if let Some(grants_table) = doc.tables.get("grants") {
            has_root_only_sections = true;
            for (pkg_key, val) in grants_table {
                let pkg: PackageId = pkg_key
                    .parse()
                    .map_err(|e| ParseError::new(val.line, format!("invalid grants key: {e}")))?;
                let mut set = CapabilitySet::new();
                for item in val.as_str_array()? {
                    let cap: Capability = item
                        .parse()
                        .map_err(|e| ParseError::new(val.line, format!("{e}")))?;
                    set.insert(cap);
                }
                grants.insert(pkg, set);
            }
        }

        let mut overrides = BTreeMap::new();
        if let Some(ov_table) = doc.tables.get("overrides") {
            has_root_only_sections = true;
            for (pkg_key, val) in ov_table {
                let pkg: PackageId = pkg_key.parse().map_err(|e| {
                    ParseError::new(val.line, format!("invalid overrides key: {e}"))
                })?;
                let path = match &val.kind {
                    TomlKind::Str(s) => s.clone(),
                    TomlKind::InlineTable(map) => map.get("path").cloned().ok_or_else(|| {
                        ParseError::new(val.line, "override table must contain 'path'")
                    })?,
                    _ => {
                        return Err(ParseError::new(
                            val.line,
                            "override value must be a path string or { path = \"...\" }",
                        ));
                    }
                };
                overrides.insert(pkg, path);
            }
        }

        let mut registries = RegistryConfig::default();
        if let Some(reg_table) = doc.tables.get("registries") {
            has_root_only_sections = true;
            for (reg_key, val) in reg_table {
                let endpoint = val
                    .as_str()
                    .ok_or_else(|| {
                        ParseError::new(
                            val.line,
                            "registries value must be a URL or directory string",
                        )
                    })?
                    .trim()
                    .to_string();
                validate_registry_spec(&endpoint, val.line)?;
                if reg_key == "default" {
                    registries.default = Some(endpoint);
                } else {
                    let scope = reg_key.strip_prefix('@').unwrap_or(reg_key.as_str());
                    if !is_valid_scope_key(scope) {
                        return Err(ParseError::new(
                            val.line,
                            format!("invalid registry scope key '{reg_key}'"),
                        ));
                    }
                    if registries.scoped.contains_key(scope) {
                        return Err(ParseError::new(
                            val.line,
                            format!("duplicate registry scope '@{scope}'"),
                        ));
                    }
                    registries.scoped.insert(scope.to_string(), endpoint);
                }
            }
        }

        Ok(Self {
            name,
            version,
            version_explicit,
            lang_req,
            state_epoch,
            license,
            entry,
            singleton,
            transactional,
            exports,
            capabilities_required,
            capabilities_optional,
            public_dependencies,
            dependencies,
            dev_dependencies,
            workspace_members,
            policy,
            grants,
            overrides,
            registries,
            has_root_only_sections,
        })
    }

    /// Validates manifest invariants for either a root application (`is_root = true`)
    /// or a publishable library (`is_root = false`).
    pub fn validate(&self, is_root: bool) -> Result<(), Vec<ManifestError>> {
        self.validate_inner(is_root, false)
    }

    /// Validates a library manifest loaded from a Git repository, permitting
    /// intra-repository `path` dependencies while keeping all other library restrictions.
    pub fn validate_for_git_repo(&self) -> Result<(), Vec<ManifestError>> {
        self.validate_inner(false, true)
    }

    fn validate_inner(
        &self,
        is_root: bool,
        allow_repo_paths: bool,
    ) -> Result<(), Vec<ManifestError>> {
        let mut errors = Vec::new();

        if self.entry.is_empty() || self.entry.contains("..") || self.entry.starts_with('/') {
            errors.push(ManifestError::new(format!(
                "entry '{}' must be a safe relative path",
                self.entry
            )));
        }

        if !is_root && self.has_root_only_sections {
            errors.push(ManifestError::new(
                "library manifests cannot declare [workspace], [policy], [grants], [overrides], or [registries]",
            ));
        }

        let mut aliases = BTreeSet::new();
        for dep in self
            .public_dependencies
            .iter()
            .chain(self.dependencies.iter())
        {
            if !aliases.insert(dep.alias.clone()) {
                errors.push(ManifestError::new(format!(
                    "duplicate local import alias '{}' for dependency {}",
                    dep.alias, dep.package
                )));
            }
            if !is_root && dep.req.is_exact() {
                errors.push(ManifestError::new(format!(
                    "published library '{}' cannot pin exact version {} for {}",
                    self.name, dep.req, dep.package
                )));
            }
            if !is_root && !allow_repo_paths && dep.path.is_some() {
                errors.push(ManifestError::new(format!(
                    "published library '{}' cannot use path dependency for {}",
                    self.name, dep.package
                )));
            }
            if let Some(git) = &dep.git {
                if let Some(subdir) = &git.subdir
                    && let Err(msg) = validate_subdir(subdir)
                {
                    errors.push(ManifestError::new(format!(
                        "invalid git subdir for {}: {msg}",
                        dep.package
                    )));
                }
                if !is_root && matches!(git.reference, GitRef::Channel(_)) {
                    errors.push(ManifestError::new(format!(
                        "published library '{}' cannot depend on floating git channel for {}",
                        self.name, dep.package
                    )));
                }
                if dep.is_public && !matches!(git.reference, GitRef::Version(_)) {
                    errors.push(ManifestError::new(format!(
                        "public_dependencies git source for '{}' must use SemVer version tags, not rev/channel/tag",
                        dep.package
                    )));
                }
            }
        }

        for dep in &self.public_dependencies {
            if dep.req.is_multi_epoch() {
                errors.push(ManifestError::new(format!(
                    "public_dependencies entry '{}' cannot use multi-epoch constraint '{}'",
                    dep.package, dep.req
                )));
            }
            if self.version_explicit && self.version.major >= 1 {
                for epoch in dep.req.epochs() {
                    if matches!(epoch, ApiEpoch::Zero(_)) {
                        errors.push(ManifestError::new(format!(
                            "stable package {} ({}) cannot expose pre-1.0 public dependency {} (epoch {})",
                            self.name, self.version, dep.package, epoch
                        )));
                    }
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Extracts `[workspace] members` from a `rush.pkg` file (even if `[package]` is absent).
pub fn parse_workspace_members(src: &str) -> Result<Vec<String>, ParseError> {
    let doc = parse_toml(src)?;
    let Some(ws) = doc.tables.get("workspace") else {
        return Ok(Vec::new());
    };
    let Some(members) = ws.get("members") else {
        return Ok(Vec::new());
    };
    members.as_str_array()
}

fn normalize_legacy_package_id(raw: &str, line: usize) -> Result<PackageId, ParseError> {
    if let Ok(id) = raw.parse() {
        return Ok(id);
    }
    let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
    let candidate = format!("@local/{normalized}");
    candidate
        .parse()
        .map_err(|e| ParseError::new(line, format!("invalid Rush.toml package name '{raw}': {e}")))
}

fn parse_dep_section(
    table: Option<&BTreeMap<String, TomlValue>>,
    is_public: bool,
    legacy_rush_toml: bool,
) -> Result<Vec<DependencySpec>, ParseError> {
    let Some(table) = table else {
        return Ok(Vec::new());
    };
    let mut deps = Vec::new();
    for (key, val) in table {
        match &val.kind {
            TomlKind::Str(ver_str) => {
                let (package, alias) = if let Ok(pkg) = key.parse::<PackageId>() {
                    let alias = pkg.default_alias();
                    (pkg, alias)
                } else if legacy_rush_toml {
                    (normalize_legacy_package_id(key, val.line)?, key.clone())
                } else {
                    return Err(key
                        .parse::<PackageId>()
                        .map_err(|e| {
                            ParseError::new(
                                val.line,
                                format!("invalid dependency package '{key}': {e}"),
                            )
                        })
                        .unwrap_err());
                };
                let req: VersionReq = ver_str.parse().map_err(|e| {
                    ParseError::new(
                        val.line,
                        format!("invalid version requirement '{ver_str}': {e}"),
                    )
                })?;
                deps.push(DependencySpec {
                    alias,
                    package,
                    req,
                    is_public,
                    path: None,
                    git: None,
                });
            }
            TomlKind::InlineTable(fields) => {
                let (package, alias) = if let Some(pkg_str) = fields.get("package") {
                    let pkg: PackageId = pkg_str.parse().map_err(|e| {
                        ParseError::new(
                            val.line,
                            format!("invalid dependency package '{pkg_str}': {e}"),
                        )
                    })?;
                    (pkg, key.clone())
                } else if let Ok(pkg) = key.parse::<PackageId>() {
                    let alias = pkg.default_alias();
                    (pkg, alias)
                } else if legacy_rush_toml {
                    (normalize_legacy_package_id(key, val.line)?, key.clone())
                } else {
                    return Err(ParseError::new(
                        val.line,
                        format!("dependency '{key}' missing 'package' field"),
                    ));
                };

                let path = fields.get("path").cloned();
                if let Some(git_str) = fields.get("git") {
                    let url: GitUrl = git_str.parse().map_err(|e| {
                        ParseError::new(val.line, format!("invalid git URL '{git_str}': {e}"))
                    })?;
                    let subdir = match fields.get("subdir") {
                        Some(s) => {
                            validate_subdir(s).map_err(|e| ParseError::new(val.line, e))?;
                            Some(s.clone())
                        }
                        None => None,
                    };
                    let tag_prefix = fields.get("tag_prefix").cloned();

                    let selectors = ["version", "tag", "rev", "channel", "branch"]
                        .into_iter()
                        .filter(|k| fields.contains_key(*k))
                        .collect::<Vec<_>>();
                    if selectors.len() != 1 {
                        return Err(ParseError::new(
                            val.line,
                            format!(
                                "git dependency '{key}' must specify exactly one of 'version', 'tag', 'rev', 'channel', or 'branch'"
                            ),
                        ));
                    }

                    let (reference, req) = if let Some(ver_str) = fields.get("version") {
                        let req: VersionReq = ver_str.parse().map_err(|e| {
                            ParseError::new(
                                val.line,
                                format!("invalid version requirement '{ver_str}': {e}"),
                            )
                        })?;
                        (GitRef::Version(req.clone()), req)
                    } else if let Some(tag_str) = fields.get("tag") {
                        (
                            GitRef::Tag(tag_str.clone()),
                            VersionReq::Compatible(Version::new(0, 0, 0)),
                        )
                    } else if let Some(rev_str) = fields.get("rev") {
                        let oid: GitOid = rev_str.parse().map_err(|e| {
                            ParseError::new(val.line, format!("invalid git rev '{rev_str}': {e}"))
                        })?;
                        (
                            GitRef::Rev(oid),
                            VersionReq::Compatible(Version::new(0, 0, 0)),
                        )
                    } else {
                        let ch = fields
                            .get("channel")
                            .or_else(|| fields.get("branch"))
                            .expect("checked selectors.len() == 1");
                        (
                            GitRef::Channel(ch.clone()),
                            VersionReq::Compatible(Version::new(0, 0, 0)),
                        )
                    };

                    deps.push(DependencySpec {
                        alias,
                        package,
                        req,
                        is_public,
                        path,
                        git: Some(GitDependencySpec {
                            url,
                            subdir,
                            tag_prefix,
                            reference,
                        }),
                    });
                } else {
                    let req = if let Some(ver_str) = fields.get("version") {
                        ver_str.parse().map_err(|e| {
                            ParseError::new(
                                val.line,
                                format!("invalid version requirement '{ver_str}': {e}"),
                            )
                        })?
                    } else if path.is_some() {
                        VersionReq::Compatible(Version::new(0, 0, 0))
                    } else {
                        return Err(ParseError::new(
                            val.line,
                            format!("dependency '{key}' missing 'version' field"),
                        ));
                    };
                    deps.push(DependencySpec {
                        alias,
                        package,
                        req,
                        is_public,
                        path,
                        git: None,
                    });
                }
            }
            _ => {
                return Err(ParseError::new(
                    val.line,
                    format!("dependency '{key}' must be a version string or inline table"),
                ));
            }
        }
    }
    Ok(deps)
}

/// Dependency edge serialized inside `rush.lock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedDep {
    /// Local import alias used in code.
    pub alias: String,
    /// Target package identifier.
    pub id: PackageId,
    /// Exact resolved version.
    pub version: Version,
}

/// Locked package entry inside `rush.lock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedPackage {
    /// Package identifier.
    pub id: PackageId,
    /// Exact resolved version.
    pub version: Version,
    /// Origin string (`"workspace"` or `"registry+https://..."`).
    pub source: String,
    /// Canonical Merkle digest of the package source tree.
    pub content_hash: ContentHash,
    /// Canonical digest of the package's `ApiSnapshot`.
    pub api_hash: ContentHash,
    /// `StateValue` schema epoch.
    pub state_epoch: u32,
    /// Transactional contract guarantee.
    pub transactional: bool,
    /// Singleton epoch constraint flag.
    pub singleton: bool,
    /// Required capabilities.
    pub capabilities: CapabilitySet,
    /// Resolved public dependencies.
    pub public_deps: Vec<LockedDep>,
    /// Resolved private dependencies.
    pub deps: Vec<LockedDep>,
}

/// Deterministic, merge-friendly lockfile (`rush.lock`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lockfile {
    /// Lockfile format version (currently `1`).
    pub lockfile_version: u32,
    /// Rush language version used when generating the lockfile.
    pub lang_version: Version,
    /// Sorted list of locked packages.
    pub packages: Vec<LockedPackage>,
}

impl Lockfile {
    /// Serializes the lockfile into canonical sorted TOML.
    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("lockfile_version = {}\n", self.lockfile_version));
        out.push_str(&format!("lang_version = \"{}\"\n", self.lang_version));

        let mut sorted = self.packages.clone();
        sorted.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.version.cmp(&b.version)));

        for pkg in sorted {
            out.push_str("\n[[package]]\n");
            out.push_str(&format!("id = \"{}\"\n", pkg.id));
            out.push_str(&format!("version = \"{}\"\n", pkg.version));
            out.push_str(&format!("source = \"{}\"\n", escape_toml(&pkg.source)));
            out.push_str(&format!("content_hash = \"{}\"\n", pkg.content_hash));
            out.push_str(&format!("api_hash = \"{}\"\n", pkg.api_hash));
            out.push_str(&format!("state_epoch = {}\n", pkg.state_epoch));
            out.push_str(&format!("transactional = {}\n", pkg.transactional));
            out.push_str(&format!("singleton = {}\n", pkg.singleton));

            out.push_str("capabilities = [");
            for (idx, cap) in pkg.capabilities.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("\"{cap}\""));
            }
            out.push_str("]\n");

            write_locked_deps("public_deps", &pkg.public_deps, &mut out);
            write_locked_deps("deps", &pkg.deps, &mut out);
        }
        out
    }

    /// Parses a `rush.lock` file produced by [`Lockfile::to_toml_string`].
    pub fn parse(src: &str) -> Result<Self, ParseError> {
        let doc = parse_toml(src)?;
        let lockfile_version = match doc.root.get("lockfile_version") {
            Some(v) => v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| ParseError::new(v.line, "lockfile_version must be integer"))?,
            None => return Err(ParseError::new(1, "missing lockfile_version")),
        };
        let lang_version: Version = require_str(&doc.root, "lang_version")?
            .parse()
            .map_err(|e| ParseError::new(1, format!("invalid lang_version: {e}")))?;

        let mut packages = Vec::new();
        if let Some(entries) = doc.array_tables.get("package") {
            for table in entries {
                let id: PackageId = require_str(table, "id")?
                    .parse()
                    .map_err(|e| ParseError::new(1, format!("invalid package id: {e}")))?;
                let version: Version = require_str(table, "version")?
                    .parse()
                    .map_err(|e| ParseError::new(1, format!("invalid package version: {e}")))?;
                let source = require_str(table, "source")?.to_string();
                let content_hash: ContentHash = require_str(table, "content_hash")?
                    .parse()
                    .map_err(|e| ParseError::new(1, format!("invalid content_hash: {e}")))?;
                let api_hash: ContentHash = require_str(table, "api_hash")?
                    .parse()
                    .map_err(|e| ParseError::new(1, format!("invalid api_hash: {e}")))?;
                let state_epoch = match table.get("state_epoch") {
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| ParseError::new(v.line, "invalid state_epoch"))?,
                    None => 1,
                };
                let transactional = match table.get("transactional") {
                    Some(v) => v
                        .as_bool()
                        .ok_or_else(|| ParseError::new(v.line, "transactional must be bool"))?,
                    None => true,
                };
                let singleton = match table.get("singleton") {
                    Some(v) => v
                        .as_bool()
                        .ok_or_else(|| ParseError::new(v.line, "singleton must be bool"))?,
                    None => false,
                };
                let mut capabilities = CapabilitySet::new();
                if let Some(caps) = table.get("capabilities") {
                    for s in caps.as_str_array()? {
                        let cap: Capability = s
                            .parse()
                            .map_err(|e| ParseError::new(caps.line, format!("{e}")))?;
                        capabilities.insert(cap);
                    }
                }
                let public_deps = parse_locked_deps(table.get("public_deps"))?;
                let deps = parse_locked_deps(table.get("deps"))?;

                packages.push(LockedPackage {
                    id,
                    version,
                    source,
                    content_hash,
                    api_hash,
                    state_epoch,
                    transactional,
                    singleton,
                    capabilities,
                    public_deps,
                    deps,
                });
            }
        }

        Ok(Self {
            lockfile_version,
            lang_version,
            packages,
        })
    }
}

fn write_locked_deps(key: &str, deps: &[LockedDep], out: &mut String) {
    let mut sorted = deps.to_vec();
    sorted.sort_by(|a, b| a.alias.cmp(&b.alias).then_with(|| a.id.cmp(&b.id)));
    if sorted.is_empty() {
        out.push_str(&format!("{key} = []\n"));
        return;
    }
    out.push_str(&format!("{key} = [\n"));
    for dep in sorted {
        out.push_str(&format!(
            "  {{ alias = \"{}\", id = \"{}\", version = \"{}\" }},\n",
            escape_toml(&dep.alias),
            dep.id,
            dep.version
        ));
    }
    out.push_str("]\n");
}

fn parse_locked_deps(val: Option<&TomlValue>) -> Result<Vec<LockedDep>, ParseError> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let TomlKind::Array(items) = &val.kind else {
        return Err(ParseError::new(val.line, "locked deps must be an array"));
    };
    let mut out = Vec::new();
    for item in items {
        let TomlKind::InlineTable(map) = &item.kind else {
            return Err(ParseError::new(
                item.line,
                "locked dep entry must be an inline table",
            ));
        };
        let alias = map
            .get("alias")
            .ok_or_else(|| ParseError::new(item.line, "locked dep missing 'alias'"))?
            .clone();
        let id_str = map
            .get("id")
            .ok_or_else(|| ParseError::new(item.line, "locked dep missing 'id'"))?;
        let ver_str = map
            .get("version")
            .ok_or_else(|| ParseError::new(item.line, "locked dep missing 'version'"))?;
        out.push(LockedDep {
            alias,
            id: id_str
                .parse()
                .map_err(|e| ParseError::new(item.line, format!("invalid locked dep id: {e}")))?,
            version: ver_str.parse().map_err(|e| {
                ParseError::new(item.line, format!("invalid locked dep version: {e}"))
            })?,
        });
    }
    Ok(out)
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn require_str<'a>(
    table: &'a BTreeMap<String, TomlValue>,
    key: &str,
) -> Result<&'a str, ParseError> {
    let val = table
        .get(key)
        .ok_or_else(|| ParseError::new(1, format!("missing required key '{key}'")))?;
    val.as_str()
        .ok_or_else(|| ParseError::new(val.line, format!("key '{key}' must be a string")))
}

// --- Zero-dependency subset TOML parser ---

#[derive(Clone, Debug)]
struct TomlValue {
    line: usize,
    kind: TomlKind,
}

#[derive(Clone, Debug)]
enum TomlKind {
    Str(String),
    Int(u64),
    Bool(bool),
    Array(Vec<TomlValue>),
    InlineTable(BTreeMap<String, String>),
}

impl TomlValue {
    fn as_str(&self) -> Option<&str> {
        match &self.kind {
            TomlKind::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self.kind {
            TomlKind::Int(n) => Some(n),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self.kind {
            TomlKind::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn as_str_array(&self) -> Result<Vec<String>, ParseError> {
        let TomlKind::Array(items) = &self.kind else {
            return Err(ParseError::new(self.line, "expected string array"));
        };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let s = item
                .as_str()
                .ok_or_else(|| ParseError::new(item.line, "array element must be a string"))?;
            out.push(s.to_string());
        }
        Ok(out)
    }
}

struct TomlDoc {
    root: BTreeMap<String, TomlValue>,
    tables: BTreeMap<String, BTreeMap<String, TomlValue>>,
    array_tables: BTreeMap<String, Vec<BTreeMap<String, TomlValue>>>,
}

enum SectionTarget {
    Root,
    Table(String),
    ArrayTable(String, usize),
}

fn parse_toml(src: &str) -> Result<TomlDoc, ParseError> {
    let mut doc = TomlDoc {
        root: BTreeMap::new(),
        tables: BTreeMap::new(),
        array_tables: BTreeMap::new(),
    };
    let mut current = SectionTarget::Root;
    let lines: Vec<&str> = src.lines().collect();
    let mut idx = 0;

    while idx < lines.len() {
        let line_no = idx + 1;
        let stripped = strip_comment(lines[idx]).trim();
        idx += 1;
        if stripped.is_empty() {
            continue;
        }

        if stripped.starts_with("[[") && stripped.ends_with("]]") {
            let name = stripped[2..stripped.len() - 2].trim().to_string();
            if name.is_empty() {
                return Err(ParseError::new(line_no, "empty array table header"));
            }
            let list = doc.array_tables.entry(name.clone()).or_default();
            list.push(BTreeMap::new());
            current = SectionTarget::ArrayTable(name, list.len() - 1);
            continue;
        }

        if stripped.starts_with('[') && stripped.ends_with(']') {
            let name = stripped[1..stripped.len() - 1].trim().to_string();
            if name.is_empty() {
                return Err(ParseError::new(line_no, "empty table header"));
            }
            doc.tables.entry(name.clone()).or_default();
            current = SectionTarget::Table(name);
            continue;
        }

        let (raw_key, raw_rhs) = split_key_value(stripped, line_no)?;
        let key = parse_key(raw_key, line_no)?;
        let mut combined_rhs = raw_rhs.to_string();

        while needs_more_lines(&combined_rhs) {
            if idx >= lines.len() {
                return Err(ParseError::new(line_no, "unterminated multiline value"));
            }
            let next = strip_comment(lines[idx]).trim();
            idx += 1;
            if !next.is_empty() {
                combined_rhs.push(' ');
                combined_rhs.push_str(next);
            }
        }

        let value = parse_value(combined_rhs.trim(), line_no)?;
        let target = match &current {
            SectionTarget::Root => &mut doc.root,
            SectionTarget::Table(name) => doc.tables.get_mut(name).expect("table created"),
            SectionTarget::ArrayTable(name, pos) => {
                &mut doc.array_tables.get_mut(name).expect("array table created")[*pos]
            }
        };
        if target.contains_key(&key) {
            return Err(ParseError::new(line_no, format!("duplicate key '{key}'")));
        }
        target.insert(key, value);
    }

    Ok(doc)
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn split_key_value(line: &str, line_no: usize) -> Result<(&str, &str), ParseError> {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '=' && !in_quotes {
            return Ok((line[..idx].trim(), line[idx + 1..].trim()));
        }
    }
    Err(ParseError::new(
        line_no,
        format!("expected '=' in '{line}'"),
    ))
}

fn parse_key(raw: &str, line_no: usize) -> Result<String, ParseError> {
    if raw.starts_with('"') {
        parse_quoted_str(raw, line_no)
    } else if raw.is_empty() {
        Err(ParseError::new(line_no, "empty key"))
    } else {
        Ok(raw.to_string())
    }
}

fn needs_more_lines(rhs: &str) -> bool {
    let mut brackets = 0i32;
    let mut braces = 0i32;
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in rhs.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes {
            match ch {
                '[' => brackets += 1,
                ']' => brackets -= 1,
                '{' => braces += 1,
                '}' => braces -= 1,
                _ => {}
            }
        }
    }
    brackets > 0 || braces > 0
}

fn parse_value(raw: &str, line_no: usize) -> Result<TomlValue, ParseError> {
    if raw.starts_with('"') {
        let s = parse_quoted_str(raw, line_no)?;
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::Str(s),
        });
    }
    if raw == "true" {
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::Bool(true),
        });
    }
    if raw == "false" {
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::Bool(false),
        });
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = raw[1..raw.len() - 1].trim();
        let mut items = Vec::new();
        if !inner.is_empty() {
            for part in split_top_level(inner, ',', line_no)? {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    items.push(parse_value(trimmed, line_no)?);
                }
            }
        }
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::Array(items),
        });
    }
    if raw.starts_with('{') && raw.ends_with('}') {
        let inner = raw[1..raw.len() - 1].trim();
        let mut map = BTreeMap::new();
        if !inner.is_empty() {
            for part in split_top_level(inner, ',', line_no)? {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let (k, v) = split_key_value(trimmed, line_no)?;
                let key = parse_key(k, line_no)?;
                let val = parse_quoted_str(v, line_no)?;
                map.insert(key, val);
            }
        }
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::InlineTable(map),
        });
    }
    if let Ok(num) = raw.parse::<u64>() {
        return Ok(TomlValue {
            line: line_no,
            kind: TomlKind::Int(num),
        });
    }
    Err(ParseError::new(
        line_no,
        format!("unsupported TOML value '{raw}'"),
    ))
}

fn split_top_level(input: &str, delim: char, line_no: usize) -> Result<Vec<String>, ParseError> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut brackets = 0i32;
    let mut braces = 0i32;
    let mut in_quotes = false;
    let mut escaped = false;

    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes {
            match ch {
                '[' => brackets += 1,
                ']' => brackets -= 1,
                '{' => braces += 1,
                '}' => braces -= 1,
                c if c == delim && brackets == 0 && braces == 0 => {
                    parts.push(input[start..idx].to_string());
                    start = idx + ch.len_utf8();
                }
                _ => {}
            }
        }
    }
    if in_quotes || brackets != 0 || braces != 0 {
        return Err(ParseError::new(
            line_no,
            "unbalanced delimiters in TOML list or inline table",
        ));
    }
    parts.push(input[start..].to_string());
    Ok(parts)
}

fn parse_quoted_str(raw: &str, line_no: usize) -> Result<String, ParseError> {
    if !raw.starts_with('"') || !raw.ends_with('"') || raw.len() < 2 {
        return Err(ParseError::new(
            line_no,
            format!("expected quoted string, got '{raw}'"),
        ));
    }
    let inner = &raw[1..raw.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err(ParseError::new(
                        line_no,
                        format!("unsupported escape '\\{other}'"),
                    ));
                }
                None => return Err(ParseError::new(line_no, "trailing backslash in string")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::hash_bytes;

    #[test]
    fn parses_valid_manifest_and_validates_library_vs_root_rules() {
        let src = r#"
[package]
name = "@studio/procedural-mesh"
version = "1.4.0"
lang = ">= 1.2.0"
state_epoch = 2
transactional = true

[capabilities]
required = ["host:clock"]
optional = ["host:debug.draw"]

[public_dependencies]
"@std/math" = "2.1.0"

[dependencies]
"@std/noise" = "1.2"
fast_hash = { package = "@std/xxhash", version = "1.0.2" }

[policy]
cooldown = "48h"

[grants]
"@studio/scene-io" = ["host:scene.read"]
"#;

        let manifest = PackageManifest::parse(src).expect("valid manifest");
        assert_eq!(manifest.name.to_string(), "@studio/procedural-mesh");
        assert_eq!(manifest.state_epoch, 2);
        assert_eq!(manifest.policy.cooldown_secs, 48 * 3600);
        assert_eq!(manifest.dependencies.len(), 2);
        assert_eq!(manifest.dependencies[1].alias, "fast_hash");

        assert!(manifest.validate(true).is_ok());
        assert!(manifest.validate(false).is_err());
    }

    #[test]
    fn rejects_zero_epoch_public_dep_in_stable_package() {
        let src = r#"
[package]
name = "@studio/render"
version = "1.0.0"

[public_dependencies]
"@std/experimental" = "0.2.0"
"#;
        let manifest = PackageManifest::parse(src).unwrap();
        let errs = manifest.validate(false).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.message.contains("pre-1.0 public dependency"))
        );
    }

    #[test]
    fn lockfile_round_trip() {
        let lock = Lockfile {
            lockfile_version: 1,
            lang_version: "1.2.0".parse().unwrap(),
            packages: vec![LockedPackage {
                id: "@std/math".parse().unwrap(),
                version: "2.1.3".parse().unwrap(),
                source: "registry+https://registry.rush.dev".to_string(),
                content_hash: hash_bytes("c", b"1"),
                api_hash: hash_bytes("a", b"2"),
                state_epoch: 1,
                transactional: true,
                singleton: false,
                capabilities: CapabilitySet::new(),
                public_deps: vec![],
                deps: vec![LockedDep {
                    alias: "core".to_string(),
                    id: "@std/core".parse().unwrap(),
                    version: "1.0.0".parse().unwrap(),
                }],
            }],
        };

        let text = lock.to_toml_string();
        let parsed = Lockfile::parse(&text).expect("round-trip lockfile");
        assert_eq!(lock, parsed);
    }

    #[test]
    fn parses_git_dependencies_and_enforces_rules() {
        let src = r#"
[package]
name = "@studio/editor"
version = "1.0.0"

[public_dependencies]
"@std/math" = { git = "https://github.com/rush-lang/math.git", version = "1.2.0" }

[dependencies]
"@studio/geom" = { git = "https://github.com/studio/mono.git", subdir = "packages/geom", tag_prefix = "geom-", version = "1.0.0" }
fast_noise = { package = "@std/noise", git = "https://github.com/std/noise.git", rev = "0123456789abcdef0123456789abcdef01234567" }
live_ui = { package = "@studio/ui", git = "https://github.com/studio/ui.git", branch = "main" }
"#;
        let m = PackageManifest::parse(src).expect("valid git manifest");
        assert_eq!(m.public_dependencies.len(), 1);
        assert!(m.public_dependencies[0].git.is_some());
        assert_eq!(m.dependencies.len(), 3);
        assert_eq!(m.dependencies[0].alias, "geom");
        assert_eq!(
            m.dependencies[0].git.as_ref().unwrap().subdir.as_deref(),
            Some("packages/geom")
        );

        // Root allows channel/branch dependencies, library rejects them.
        assert!(m.validate(true).is_ok());
        let lib_errs = m.validate(false).unwrap_err();
        assert!(
            lib_errs
                .iter()
                .any(|e| e.message.contains("floating git channel"))
        );

        // Conflicting selectors (rev + branch) fail at parse time.
        let bad_conflict = r#"
[package]
name = "@app/x"
version = "0.1.0"
[dependencies]
"@std/a" = { git = "https://example.com/a.git", rev = "0123456789abcdef0123456789abcdef01234567", branch = "main" }
"#;
        assert!(PackageManifest::parse(bad_conflict).is_err());

        let bad_channel_branch = r#"
[package]
name = "@app/x"
[dependencies]
"@std/a" = { git = "https://example.com/a.git", channel = "v1", branch = "main" }
"#;
        assert!(PackageManifest::parse(bad_channel_branch).is_err());

        // Optional version + channel syntax + workspace-only members helper.
        let tag_driven = r#"
[package]
name = "@std/tag-only"
[dependencies]
"@std/ch" = { git = "https://example.com/ch.git", channel = "v1" }
"@studio/sibling" = { path = "../sibling" }
"#;
        let parsed_tag_only = PackageManifest::parse(tag_driven).unwrap();
        assert!(!parsed_tag_only.version_explicit);
        assert!(parsed_tag_only.validate_for_git_repo().is_err()); // channel still banned in libraries

        let ws_only = r#"
[workspace]
members = ["packages/*", "tools/cli"]
"#;
        assert_eq!(
            parse_workspace_members(ws_only).unwrap(),
            vec!["packages/*", "tools/cli"]
        );

        // Public dep with rev fails validate.
        let bad_pub = r#"
[package]
name = "@lib/x"
version = "1.0.0"
[public_dependencies]
"@std/a" = { git = "https://example.com/a.git", rev = "0123456789abcdef0123456789abcdef01234567" }
"#;
        let m_pub = PackageManifest::parse(bad_pub).unwrap();
        let errs = m_pub.validate(false).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.message.contains("must use SemVer version tags"))
        );
    }

    #[test]
    fn parses_registries_section_and_rejects_in_library() {
        let root_src = r#"
[package]
name = "@app/demo"
version = "0.1.0"

[dependencies]
"@std/math" = "1.0.0"
"@corp/utils" = "1.0.0"

[registries]
default = "https://pkg.rush-lang.org/"
"@corp" = "http://127.0.0.1:8080/corp"
"#;
        let m = PackageManifest::parse(root_src).unwrap();
        assert!(m.validate(true).is_ok());
        assert_eq!(
            m.registries.default.as_deref(),
            Some("https://pkg.rush-lang.org/")
        );
        assert_eq!(
            m.registries.scoped.get("corp").map(String::as_str),
            Some("http://127.0.0.1:8080/corp")
        );

        let lib_src = r#"
[package]
name = "@lib/bad"
version = "1.0.0"

[registries]
default = "https://pkg.rush-lang.org"
"#;
        let lib_m = PackageManifest::parse(lib_src).unwrap();
        assert!(lib_m.validate(false).is_err());

        let bad_url = r#"
[package]
name = "@app/demo"
[registries]
default = "--option-inject"
"#;
        assert!(PackageManifest::parse(bad_url).is_err());

        let bad_scope = r#"
[package]
name = "@app/demo"
[registries]
"@Bad_Scope" = "https://example.com"
"#;
        assert!(PackageManifest::parse(bad_scope).is_err());
    }

    #[test]
    fn parses_rush_toml_lib_and_bin_with_path_deps() {
        let lib_src = r#"
[package]
name = "lifecycle"
version = "0.2.0"
rush = "^0.1.0"
kind = "lib"
"#;
        let lib_m = PackageManifest::parse_manifest_file("Rush.toml", lib_src).unwrap();
        assert_eq!(lib_m.name, "@local/lifecycle".parse().unwrap());
        assert_eq!(lib_m.version, Version::new(0, 2, 0));
        assert_eq!(lib_m.lang_req, Some(Version::new(0, 1, 0)));
        assert_eq!(lib_m.entry, "src/lib.r");

        let bin_src = r#"
[package]
name = "serde_codegen_cli"
version = "0.2.0"
rush = "^0.1.0"
kind = "bin"

[dependencies]
serde_codegen = { path = ".." }
"#;
        let bin_m = PackageManifest::parse_rush_toml(bin_src).unwrap();
        assert_eq!(bin_m.name, "@local/serde-codegen-cli".parse().unwrap());
        assert_eq!(bin_m.entry, "src/main.r");
        assert_eq!(bin_m.dependencies.len(), 1);
        assert_eq!(bin_m.dependencies[0].alias, "serde_codegen");
        assert_eq!(
            bin_m.dependencies[0].package,
            "@local/serde-codegen".parse().unwrap()
        );
        assert_eq!(bin_m.dependencies[0].path.as_deref(), Some(".."));
        assert!(bin_m.validate(true).is_ok());

        // Strict `rush.pkg` still rejects unscoped identifiers.
        assert!(PackageManifest::parse(lib_src).is_err());
    }
}
