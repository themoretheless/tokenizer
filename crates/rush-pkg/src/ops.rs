//! High-level filesystem and project operations: `init`, `add`, `sync` (`--frozen`/`--offline`),
//! `update` (`--dry-run` with epoch channel API guard), `verify` (`--check-tags`/`--verify-signatures`),
//! `check-semver`, `workspace` (`list`/`check`), `vendor`, `gc`, `bundle`, and local `[overrides]`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use crate::api::{
    ApiDiffReport, ApiLeakError, BumpKind, SemverCheckError, check_private_dependency_leaks,
    diff_api, verify_version_bump,
};
use crate::bundle::{BundleError, ModuleBundle, SourceProvider};
use crate::cache::{BuildCache, BuildKeyConfig, BuildPlan};
use crate::core::{CapabilitySet, PackageId, Version, VersionReq};
use crate::git::{
    GitError, GitPackageIndex, GitRef, GitStore, GitUrl, match_workspace_member,
    parse_channel_epoch, parse_git_version_tag, parse_locked_git_source, verify_channel_update,
};
use crate::hash::{ContentHash, hash_source_tree};
use crate::manifest::{
    DependencySpec, LockedPackage, Lockfile, ManifestError, PackageManifest, ParseError,
    parse_workspace_members,
};
use crate::registry::{RegistryError, ScopedRegistryRouter};
use crate::resolver::{
    IndexEntry, PackageIndex, ResolveError, ResolveMode, ResolveOptions, ResolvedGraph, resolve,
};
use crate::store::{CasStore, GcReport, StoreError, VendorReport, read_dir_tree};
use crate::surface::extract_api_snapshot;

/// Error returned by project operations in [`crate::ops`].
#[derive(Debug)]
pub enum OpsError {
    /// Filesystem I/O error.
    Io {
        /// Path where the failure occurred.
        path: PathBuf,
        /// OS error message.
        message: String,
    },
    /// Manifest or lockfile parse error.
    Parse(ParseError),
    /// Manifest validation error(s).
    Manifest(Vec<ManifestError>),
    /// Dependency resolution error.
    Resolve(Box<ResolveError>),
    /// Bundle construction/verification error.
    Bundle(Box<BundleError>),
    /// Git mirror or verification error.
    Git(Box<GitError>),
    /// Sparse/HTTP registry error.
    Registry(Box<RegistryError>),
    /// CAS storage error.
    Store(StoreError),
    /// Target project already has a `rush.pkg`.
    AlreadyExists(PathBuf),
    /// `rush.lock` was required (`--frozen`, `--offline`, `verify`, `vendor`) but missing.
    MissingLockfile(PathBuf),
    /// `--frozen` detected a mismatch between `rush.pkg` resolution and `rush.lock`.
    FrozenLockMismatch {
        /// Human-readable summary of lockfile drift.
        diff_summary: String,
    },
    /// `--offline` encountered a package not present in the local CAS / vendor directory.
    OfflineCacheMiss {
        /// Missing package identifier.
        package: PackageId,
        /// Locked version.
        version: Version,
        /// Expected content hash.
        hash: ContentHash,
    },
    /// Invalid CLI or API argument.
    InvalidArgument(String),
    /// Native Rush compiler/runtime returned a non-zero exit code.
    CompilerFailed {
        /// Combined compiler stderr/stdout diagnostic output.
        message: String,
    },
}

impl OpsError {
    fn io(path: impl Into<PathBuf>, err: &std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            message: err.to_string(),
        }
    }
}

impl fmt::Display for OpsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "I/O error at '{}': {message}", path.display()),
            Self::Parse(e) => write!(f, "parse error: {e}"),
            Self::Manifest(errs) => {
                writeln!(f, "manifest validation failed:")?;
                for e in errs {
                    writeln!(f, "  - {e}")?;
                }
                Ok(())
            }
            Self::Resolve(e) => write!(f, "{e}"),
            Self::Bundle(e) => write!(f, "{e}"),
            Self::Git(e) => write!(f, "{e}"),
            Self::Registry(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::AlreadyExists(p) => write!(f, "manifest already exists at '{}'", p.display()),
            Self::MissingLockfile(p) => write!(
                f,
                "lockfile missing at '{}' (run `rush-pkg sync` first)",
                p.display()
            ),
            Self::FrozenLockMismatch { diff_summary } => {
                write!(f, "rush.lock is out of date (--frozen): {diff_summary}")
            }
            Self::OfflineCacheMiss {
                package,
                version,
                hash,
            } => write!(
                f,
                "offline cache miss for {package}@{version} ({hash}): run `rush-pkg sync` online or pass `--vendor-dir`"
            ),
            Self::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Self::CompilerFailed { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for OpsError {}

impl From<ParseError> for OpsError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e)
    }
}

impl From<Vec<ManifestError>> for OpsError {
    fn from(e: Vec<ManifestError>) -> Self {
        Self::Manifest(e)
    }
}

impl From<ResolveError> for OpsError {
    fn from(e: ResolveError) -> Self {
        Self::Resolve(Box::new(e))
    }
}

impl From<BundleError> for OpsError {
    fn from(e: BundleError) -> Self {
        Self::Bundle(Box::new(e))
    }
}

impl From<GitError> for OpsError {
    fn from(e: GitError) -> Self {
        Self::Git(Box::new(e))
    }
}

impl From<RegistryError> for OpsError {
    fn from(e: RegistryError) -> Self {
        Self::Registry(Box::new(e))
    }
}

impl From<StoreError> for OpsError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// Filesystem locations used for a `rush-pkg` project invocation.
#[derive(Clone, Debug)]
pub struct ProjectPaths {
    /// Directory containing `rush.pkg` and `rush.lock`.
    pub project_dir: PathBuf,
    /// Global/user cache directory holding `store/` (CAS) and `git/` (bare mirrors).
    pub cache_dir: PathBuf,
    /// Optional vendored CAS directory (used instead of global `store/` when provided).
    pub vendor_dir: Option<PathBuf>,
}

impl ProjectPaths {
    /// Resolves the global Rush home directory from `$RUSH_HOME`, `$RUSH_PKG_CACHE`,
    /// `$HOME/.rush`, or `<temp_dir>/.rush`.
    ///
    /// Global packages live in `<rush_home>/packages/`, Git mirrors in `<rush_home>/git/`,
    /// and L2/L3 build artifacts in `<rush_home>/cache/`.
    pub fn with_defaults(project_dir: PathBuf) -> Self {
        let cache_dir = std::env::var_os("RUSH_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("RUSH_PKG_CACHE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".rush"))
            })
            .unwrap_or_else(|| std::env::temp_dir().join(".rush"));
        Self {
            project_dir,
            cache_dir,
            vendor_dir: None,
        }
    }

    /// Path to `rush.pkg` (or legacy `Rush.toml` if `rush.pkg` is absent).
    pub fn manifest_path(&self) -> PathBuf {
        let pkg = self.project_dir.join("rush.pkg");
        if pkg.is_file() {
            return pkg;
        }
        let toml = self.project_dir.join("Rush.toml");
        if toml.is_file() {
            return toml;
        }
        pkg
    }

    /// Path to `rush.lock`.
    pub fn lockfile_path(&self) -> PathBuf {
        self.project_dir.join("rush.lock")
    }

    /// Global packages CAS directory (`<rush_home>/packages`).
    pub fn packages_dir(&self) -> PathBuf {
        self.cache_dir.join("packages")
    }

    /// Global CAS store (`<rush_home>/packages`).
    pub fn cas_store(&self) -> CasStore {
        CasStore::new(self.packages_dir())
    }

    /// Bare Git mirror and metadata directory (`<rush_home>/git`).
    pub fn git_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("git")
    }

    /// L2/L3 build artifact cache (`<rush_home>/cache`).
    pub fn build_cache(&self) -> BuildCache {
        BuildCache::new(self.cache_dir.join("cache"))
    }

    /// Active CAS used for reading (`vendor_dir` if set, otherwise `cas_store()`).
    pub fn active_cas(&self) -> CasStore {
        match &self.vendor_dir {
            Some(v) => CasStore::new(v.clone()),
            None => self.cas_store(),
        }
    }
}

/// Specification for [`add_dependency`].
#[derive(Clone, Debug)]
pub struct AddDepSpec {
    /// Target scoped package identifier.
    pub package: PackageId,
    /// Optional local import alias when different from `package.default_alias()`.
    pub alias: Option<String>,
    /// Git repository URL.
    pub git_url: GitUrl,
    /// Version, tag, rev, or channel selector.
    pub reference: GitRef,
    /// Optional monorepo subdirectory.
    pub subdir: Option<String>,
    /// Optional SemVer tag prefix.
    pub tag_prefix: Option<String>,
    /// Place into `[public_dependencies]` instead of `[dependencies]`.
    pub is_public: bool,
}

/// Options for [`sync_project`].
#[derive(Clone, Debug)]
pub struct SyncOptions {
    /// Fail if `rush.lock` is missing or out of date; never modify `rush.lock`.
    pub frozen: bool,
    /// Resolve strictly from `rush.lock` + `active_cas()` + local `[overrides]` with zero Git/network access.
    pub offline: bool,
    /// Current Unix timestamp (seconds) for `cooldown` policy.
    pub now_secs: u64,
    /// Active Rush language version.
    pub current_lang: Version,
}

/// Result returned by [`sync_project`].
#[derive(Clone, Debug)]
pub struct SyncReport {
    /// Resolved dependency graph.
    pub graph: ResolvedGraph,
    /// Generated or verified lockfile.
    pub lockfile: Lockfile,
    /// Whether `rush.lock` was written or changed on disk.
    pub lock_updated: bool,
    /// Number of verified `.r` modules in the resulting [`ModuleBundle`].
    pub bundle_modules: usize,
}

/// Options for [`update_project`].
#[derive(Clone, Debug)]
pub struct UpdateOptions {
    /// Compute the update diff without modifying CAS or `rush.lock`.
    pub dry_run: bool,
    /// Current Unix timestamp (seconds) for `cooldown` policy.
    pub now_secs: u64,
    /// Active Rush language version.
    pub current_lang: Version,
}

/// Single package change reported by [`update_project`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateChange {
    /// Package identifier.
    pub package: PackageId,
    /// Previous version (`None` if newly added).
    pub old_version: Option<Version>,
    /// New version.
    pub new_version: Version,
    /// Whether `api_hash` changed (`None` for newly added packages).
    pub api_changed: Option<bool>,
    /// Capabilities newly added compared to the previous lockfile.
    pub added_capabilities: Vec<String>,
}

/// Summary returned by [`update_project`].
#[derive(Clone, Debug)]
pub struct UpdateReport {
    /// Package changes relative to the previous `rush.lock`.
    pub changes: Vec<UpdateChange>,
    /// Packages removed relative to the previous `rush.lock`.
    pub removed: Vec<(PackageId, Version)>,
    /// Updated lockfile.
    pub lockfile: Lockfile,
    /// Whether `rush.lock` was written on disk (`false` on `--dry-run`).
    pub wrote_lockfile: bool,
}

/// Options for [`verify_project_with_options`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyOptions {
    /// Verify locked Git tags against remote mirrors to detect force-pushed tag moves.
    pub check_remote_tags: bool,
    /// Verify cryptographic tag signatures via `git verify-tag` (implies `check_remote_tags`).
    pub verify_signatures: bool,
}

/// Summary returned by [`verify_project`] and [`verify_project_with_options`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    /// Number of locked packages verified against the CAS (or local override).
    pub verified_packages: usize,
    /// Number of Git tags verified against remote mirrors (`--check-tags`).
    pub checked_tags: usize,
    /// Number of Git tag signatures verified via `git verify-tag` (`--verify-signatures`).
    pub verified_signatures: usize,
}

/// Result of comparing two package snapshots via [`check_semver_dirs`] or [`check_semver_against_git_tag`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemverCheckReport {
    /// Checked package identifier.
    pub package: PackageId,
    /// Baseline version, if explicitly declared or derived from `--base-tag`.
    pub old_version: Option<Version>,
    /// Candidate version, if explicitly declared or provided via `--next`.
    pub new_version: Option<Version>,
    /// Minimum SemVer bump required by the API diff.
    pub required_bump: BumpKind,
    /// Next recommended version given `old_version` and `required_bump`.
    pub suggested_next_version: Option<Version>,
    /// Detailed Machine-Checked SemVer diff report.
    pub diff: ApiDiffReport,
    /// Private-dependency type leaks found in the candidate package's public exports.
    pub leaks: Vec<ApiLeakError>,
    /// `true` when `(old_version -> new_version)` satisfies `verify_version_bump` (or versions were omitted).
    pub version_ok: bool,
    /// Bump validation error when `version_ok` is `false`.
    pub bump_error: Option<SemverCheckError>,
}

/// Metadata for a single member package inside a monorepo `[workspace]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceMemberInfo {
    /// Member package identifier.
    pub package: PackageId,
    /// Relative POSIX subdirectory within the workspace root.
    pub subdir: String,
    /// Explicit version declared in member `rush.pkg` (`None` when tag-derived).
    pub version: Option<Version>,
    /// Whether `transactional = true` is enabled.
    pub transactional: bool,
    /// Capabilities required by the member.
    pub capabilities: CapabilitySet,
    /// Direct dependencies pointing to other members within the same workspace.
    pub workspace_deps: Vec<PackageId>,
}

/// Summary returned by [`check_workspace`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceCheckReport {
    /// Number of workspace member packages validated.
    pub checked: usize,
    /// Private-dependency leaks detected across workspace members: `(package, leak)`.
    pub leaks: Vec<(PackageId, ApiLeakError)>,
}

/// Planned or applied release action for a single package in [`ReleasePlanReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasePlanEntry {
    /// Package identifier.
    pub package: PackageId,
    /// Relative monorepo subdirectory (`None` for single-package root repositories).
    pub subdir: Option<String>,
    /// `true` when the working tree differs from the latest release tag (or no tag exists yet).
    pub changed: bool,
    /// Previous released version, if any matching tag existed.
    pub previous_version: Option<Version>,
    /// Previous Git tag name, if any matching tag existed.
    pub previous_tag: Option<String>,
    /// Computed Machine-Checked SemVer bump (`BumpKind::None` when unchanged).
    pub required_bump: BumpKind,
    /// Resulting release version (equal to `previous_version` when unchanged).
    pub next_version: Version,
    /// Resulting Git tag (`<subdir>/vX.Y.Z` for monorepo subdirs, `vX.Y.Z` for root).
    pub next_tag: String,
    /// Private-dependency type leaks blocking release.
    pub leaks: Vec<ApiLeakError>,
    /// `true` if struct/enum layout changed compat-breakingly without bumping `state_epoch`.
    pub state_epoch_bump_required: bool,
}

/// Summary returned by [`plan_or_apply_release`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasePlanReport {
    /// Release plan entries in topological workspace order.
    pub entries: Vec<ReleasePlanEntry>,
    /// Git tags actually created on disk (`empty` in dry-run mode).
    pub created_tags: Vec<String>,
}

/// Initializes a new Rush package in `dir` with `rush.pkg` and `src/lib.r`.
#[allow(clippy::result_large_err)]
pub fn init_project(dir: &Path, name: &PackageId) -> Result<PathBuf, OpsError> {
    let manifest_path = dir.join("rush.pkg");
    if manifest_path.exists() {
        return Err(OpsError::AlreadyExists(manifest_path));
    }
    fs::create_dir_all(dir.join("src")).map_err(|e| OpsError::io(dir.join("src"), &e))?;

    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nlang = \">= 1.2.0\"\n\n[policy]\ncooldown = \"72h\"\n"
    );
    fs::write(&manifest_path, manifest).map_err(|e| OpsError::io(&manifest_path, &e))?;

    let entry_path = dir.join("src/lib.r");
    if !entry_path.exists() {
        fs::write(
            &entry_path,
            "fn main() -> int {\n    return 0i\n}\n\nexport main\n",
        )
        .map_err(|e| OpsError::io(&entry_path, &e))?;
    }
    Ok(manifest_path)
}

/// Loads and parses either `rush.pkg` or `Rush.toml` from `dir`.
#[allow(clippy::result_large_err)]
pub fn load_manifest_from_dir(dir: &Path) -> Result<(PathBuf, PackageManifest), OpsError> {
    let pkg_path = dir.join("rush.pkg");
    let toml_path = dir.join("Rush.toml");
    let path = if pkg_path.is_file() {
        pkg_path
    } else if toml_path.is_file() {
        toml_path
    } else {
        pkg_path
    };
    let src = fs::read_to_string(&path).map_err(|e| OpsError::io(&path, &e))?;
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rush.pkg");
    let manifest = PackageManifest::parse_manifest_file(file_name, &src)?;
    Ok((path, manifest))
}

#[allow(clippy::result_large_err)]
fn parse_manifest_from_tree(
    files: &BTreeMap<String, Vec<u8>>,
    origin: &str,
) -> Result<PackageManifest, OpsError> {
    let (file_name, bytes) = if let Some(b) = files.get("rush.pkg") {
        ("rush.pkg", b)
    } else if let Some(b) = files.get("Rush.toml") {
        ("Rush.toml", b)
    } else {
        return Err(OpsError::InvalidArgument(format!(
            "{origin} is missing rush.pkg or Rush.toml"
        )));
    };
    let src = std::str::from_utf8(bytes).map_err(|_| {
        OpsError::InvalidArgument(format!("{file_name} at '{origin}' is not UTF-8"))
    })?;
    Ok(PackageManifest::parse_manifest_file(file_name, src)?)
}

/// Inserts a dependency into `rush.pkg` (or `Rush.toml`) and validates the updated manifest.
#[allow(clippy::result_large_err)]
pub fn add_dependency(dir: &Path, spec: &AddDepSpec) -> Result<PackageManifest, OpsError> {
    let (manifest_path, _) = load_manifest_from_dir(dir)?;
    let raw = fs::read_to_string(&manifest_path).map_err(|e| OpsError::io(&manifest_path, &e))?;
    let file_name = manifest_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rush.pkg");

    let section = if spec.is_public {
        "[public_dependencies]"
    } else {
        "[dependencies]"
    };
    let key = match &spec.alias {
        Some(alias) if alias != &spec.package.default_alias() => alias.clone(),
        _ => format!("\"{}\"", spec.package),
    };

    let mut fields = Vec::new();
    if spec
        .alias
        .as_ref()
        .is_some_and(|a| a != &spec.package.default_alias())
    {
        fields.push(format!("package = \"{}\"", spec.package));
    }
    fields.push(format!("git = \"{}\"", spec.git_url));
    if let Some(sub) = &spec.subdir {
        fields.push(format!("subdir = \"{sub}\""));
    }
    if let Some(prefix) = &spec.tag_prefix {
        fields.push(format!("tag_prefix = \"{prefix}\""));
    }
    match &spec.reference {
        GitRef::Version(req) => fields.push(format!("version = \"{req}\"")),
        GitRef::Tag(tag) => fields.push(format!("tag = \"{tag}\"")),
        GitRef::Rev(oid) => fields.push(format!("rev = \"{oid}\"")),
        GitRef::Channel(ch) => fields.push(format!("channel = \"{ch}\"")),
    }
    let entry_line = format!("{key} = {{ {} }}", fields.join(", "));

    let updated = insert_toml_section_line(&raw, section, &entry_line);
    let parsed = PackageManifest::parse_manifest_file(file_name, &updated)?;
    parsed.validate(true)?;

    fs::write(&manifest_path, updated).map_err(|e| OpsError::io(&manifest_path, &e))?;
    Ok(parsed)
}

fn insert_toml_section_line(src: &str, section_header: &str, new_line: &str) -> String {
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    let mut section_idx = None;
    for (idx, line) in lines.iter().enumerate() {
        if line.trim() == section_header {
            section_idx = Some(idx);
            break;
        }
    }

    if let Some(start) = section_idx {
        let mut insert_at = start + 1;
        while insert_at < lines.len() {
            let trimmed = lines[insert_at].trim();
            if trimmed.starts_with('[') {
                break;
            }
            insert_at += 1;
        }
        while insert_at > start + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, new_line.to_string());
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(section_header.to_string());
        lines.push(new_line.to_string());
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

type TreeCache = BTreeMap<(PackageId, Version), BTreeMap<String, Vec<u8>>>;

/// Unified [`PackageIndex`] and [`SourceProvider`] combining local `[overrides]`,
/// offline CAS/vendor replay, and online Git resolution with automatic CAS caching.
pub struct LocalAndCasIndex {
    project_dir: PathBuf,
    overrides: BTreeMap<PackageId, String>,
    cas_read: CasStore,
    cas_write: CasStore,
    git_index: Option<GitPackageIndex>,
    registry_router: Option<ScopedRegistryRouter>,
    locked: Option<Lockfile>,
    offline: bool,
    override_trees: Mutex<TreeCache>,
    last_error: Mutex<Option<OpsError>>,
}

impl LocalAndCasIndex {
    /// Creates an online index backed by `GitPackageIndex` that populates `cas_store`.
    pub fn online(
        project_dir: PathBuf,
        overrides: BTreeMap<PackageId, String>,
        git_cache_dir: PathBuf,
        cas_store: CasStore,
    ) -> Self {
        Self {
            project_dir,
            overrides,
            cas_read: cas_store.clone(),
            cas_write: cas_store,
            git_index: Some(GitPackageIndex::new(git_cache_dir)),
            registry_router: None,
            locked: None,
            offline: false,
            override_trees: Mutex::new(BTreeMap::new()),
            last_error: Mutex::new(None),
        }
    }

    /// Creates a strictly offline index backed only by `lockfile`, `cas_read`, and `[overrides]`.
    pub fn offline(
        project_dir: PathBuf,
        overrides: BTreeMap<PackageId, String>,
        cas_read: CasStore,
        lockfile: Lockfile,
    ) -> Self {
        Self {
            project_dir,
            overrides,
            cas_read: cas_read.clone(),
            cas_write: cas_read,
            git_index: None,
            registry_router: None,
            locked: Some(lockfile),
            offline: true,
            override_trees: Mutex::new(BTreeMap::new()),
            last_error: Mutex::new(None),
        }
    }

    /// Attaches a scoped sparse/HTTP registry router for resolving non-Git dependencies.
    pub fn with_registries(mut self, router: ScopedRegistryRouter) -> Self {
        self.registry_router = Some(router);
        self
    }

    /// Takes the most recent deferred error recorded during [`PackageIndex::versions_for_dep`].
    pub fn take_last_error(&self) -> Option<OpsError> {
        if let Some(err) = self.last_error.lock().expect("mutex").take() {
            return Some(err);
        }
        if let Some(err) = self
            .git_index
            .as_ref()
            .and_then(GitPackageIndex::take_last_error)
        {
            return Some(OpsError::from(err));
        }
        self.registry_router
            .as_ref()
            .and_then(ScopedRegistryRouter::take_last_error)
            .map(OpsError::from)
    }

    fn record_error(&self, err: OpsError) {
        *self.last_error.lock().expect("mutex") = Some(err);
    }

    #[allow(clippy::result_large_err)]
    fn load_local_path_package(
        &self,
        dep: &DependencySpec,
        rel_or_abs_path: &str,
        origin_prefix: &str,
    ) -> Result<IndexEntry, OpsError> {
        let p = Path::new(rel_or_abs_path);
        let dir = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.project_dir.join(p)
        };
        let files = read_dir_tree(&dir)?;
        let manifest = parse_manifest_from_tree(&files, &dir.display().to_string())?;
        manifest.validate_for_git_repo()?;
        if manifest.name != dep.package {
            return Err(OpsError::InvalidArgument(format!(
                "{origin_prefix} at '{}' declares package {}, expected {}",
                dir.display(),
                manifest.name,
                dep.package
            )));
        }

        let version = if manifest.version_explicit {
            manifest.version.clone()
        } else if let Some(ep) = dep.req.epochs().first() {
            dep.req
                .min_for_epoch(*ep)
                .cloned()
                .unwrap_or_else(|| Version::new(0, 0, 0))
        } else {
            Version::new(0, 0, 0)
        };

        let content_hash = hash_source_tree(&files);
        let api_hash = extract_api_snapshot(&manifest, version.api_epoch(), &files).api_hash();

        self.override_trees
            .lock()
            .expect("mutex")
            .insert((manifest.name.clone(), version.clone()), files);

        Ok(IndexEntry {
            package: manifest.name,
            version,
            source: format!("{origin_prefix}+{rel_or_abs_path}"),
            content_hash,
            api_hash,
            state_epoch: manifest.state_epoch,
            lang_min: manifest.lang_req,
            published_at_secs: 0,
            transactional: manifest.transactional,
            singleton: manifest.singleton,
            entry: manifest.entry,
            capabilities: manifest.capabilities_required,
            public_deps: manifest.public_dependencies,
            deps: manifest.dependencies,
            yanked: None,
            advisories: Vec::new(),
        })
    }

    #[allow(clippy::result_large_err)]
    fn load_from_lock(&self, dep: &DependencySpec) -> Result<Vec<IndexEntry>, OpsError> {
        let Some(lock) = &self.locked else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for pkg in &lock.packages {
            if pkg.id != dep.package {
                continue;
            }
            if !locked_matches_dep(pkg, dep) {
                continue;
            }
            let files = match self.cas_read.get_tree(&pkg.content_hash) {
                Ok(files) => files,
                Err(StoreError::MissingEntry(_)) => {
                    return Err(OpsError::OfflineCacheMiss {
                        package: pkg.id.clone(),
                        version: pkg.version.clone(),
                        hash: pkg.content_hash,
                    });
                }
                Err(other) => return Err(OpsError::Store(other)),
            };

            let entry_rel = parse_manifest_from_tree(&files, &pkg.id.to_string())
                .ok()
                .map(|m| m.entry)
                .unwrap_or_else(|| "src/lib.r".to_string());

            self.override_trees
                .lock()
                .expect("mutex")
                .insert((pkg.id.clone(), pkg.version.clone()), files);

            let public_deps = pkg
                .public_deps
                .iter()
                .map(|ld| DependencySpec {
                    alias: ld.alias.clone(),
                    package: ld.id.clone(),
                    req: VersionReq::Exact(ld.version.clone()),
                    is_public: true,
                    path: None,
                    git: None,
                })
                .collect();
            let deps = pkg
                .deps
                .iter()
                .map(|ld| DependencySpec {
                    alias: ld.alias.clone(),
                    package: ld.id.clone(),
                    req: VersionReq::Exact(ld.version.clone()),
                    is_public: false,
                    path: None,
                    git: None,
                })
                .collect();

            out.push(IndexEntry {
                package: pkg.id.clone(),
                version: pkg.version.clone(),
                source: pkg.source.clone(),
                content_hash: pkg.content_hash,
                api_hash: pkg.api_hash,
                state_epoch: pkg.state_epoch,
                lang_min: None,
                published_at_secs: 0,
                transactional: pkg.transactional,
                singleton: pkg.singleton,
                entry: entry_rel,
                capabilities: pkg.capabilities.clone(),
                public_deps,
                deps,
                yanked: None,
                advisories: Vec::new(),
            });
        }
        Ok(out)
    }
}

fn locked_matches_dep(pkg: &LockedPackage, dep: &DependencySpec) -> bool {
    if let Some(git) = &dep.git {
        let Some(locked_git) = parse_locked_git_source(&pkg.source) else {
            return false;
        };
        if locked_git.url != git.url.canonical() {
            return false;
        }
        if let Some(sub) = &git.subdir
            && locked_git.subdir.as_deref() != Some(sub.as_str())
        {
            return false;
        }
        match &git.reference {
            GitRef::Version(req) => req.matches(&pkg.version),
            GitRef::Channel(ch) => locked_git.channel.as_deref() == Some(ch.as_str()),
            GitRef::Rev(oid) => &locked_git.commit == oid,
            GitRef::Tag(_) => true,
        }
    } else {
        dep.req.matches(&pkg.version)
    }
}

impl PackageIndex for LocalAndCasIndex {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        let mut out = self
            .git_index
            .as_ref()
            .map(|g| g.versions(package))
            .unwrap_or_default();
        if out.is_empty()
            && let Some(router) = &self.registry_router
        {
            out = router.versions(package);
        }
        out
    }

    fn versions_for_dep(&self, dep: &DependencySpec) -> Vec<IndexEntry> {
        if let Some(ov_path) = self.overrides.get(&dep.package) {
            return match self.load_local_path_package(dep, ov_path, "override") {
                Ok(entry) => vec![entry],
                Err(err) => {
                    self.record_error(err);
                    Vec::new()
                }
            };
        }

        if self.offline {
            return match self.load_from_lock(dep) {
                Ok(list) => list,
                Err(err) => {
                    self.record_error(err);
                    Vec::new()
                }
            };
        }

        if let Some(rel_path) = &dep.path {
            return match self.load_local_path_package(dep, rel_path, "path") {
                Ok(entry) => vec![entry],
                Err(err) => {
                    self.record_error(err);
                    Vec::new()
                }
            };
        }

        if dep.git.is_some() {
            let Some(git_index) = &self.git_index else {
                return Vec::new();
            };
            return git_index.versions_for_dep(dep);
        }

        if let Some(router) = &self.registry_router {
            return router.versions_for_dep(dep);
        }

        let Some(git_index) = &self.git_index else {
            return Vec::new();
        };
        git_index.versions_for_dep(dep)
    }
}

impl SourceProvider for LocalAndCasIndex {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        if let Some(files) = self
            .override_trees
            .lock()
            .expect("mutex")
            .get(&(pkg.clone(), version.clone()))
            .cloned()
        {
            return Some(files);
        }
        if let Some(git) = &self.git_index
            && let Some(files) = git.load_package_files(pkg, version)
        {
            let _ = self.cas_write.put_tree(&files);
            return Some(files);
        }
        if let Some(router) = &self.registry_router
            && let Some(files) = router.load_package_files(pkg, version)
        {
            let _ = self.cas_write.put_tree(&files);
            return Some(files);
        }
        None
    }
}

fn try_resolve_from_lock(
    paths: &ProjectPaths,
    root: &PackageManifest,
    resolve_opts: &ResolveOptions,
    prev_lock: &Lockfile,
) -> Option<(ResolvedGraph, LocalAndCasIndex)> {
    let lock_index = LocalAndCasIndex::offline(
        paths.project_dir.clone(),
        root.overrides.clone(),
        paths.active_cas(),
        prev_lock.clone(),
    );
    let graph = resolve(root, &lock_index, resolve_opts).ok()?;
    Some((graph, lock_index))
}

#[allow(clippy::result_large_err)]
fn build_online_index(
    paths: &ProjectPaths,
    root: &PackageManifest,
) -> Result<LocalAndCasIndex, OpsError> {
    let mut index = LocalAndCasIndex::online(
        paths.project_dir.clone(),
        root.overrides.clone(),
        paths.git_cache_dir(),
        paths.cas_store(),
    );
    if !root.registries.is_empty() {
        let reg_cache = paths.cache_dir.join("registry-cache");
        let router = ScopedRegistryRouter::from_config(&root.registries, &reg_cache)?;
        index = index.with_registries(router);
    }
    Ok(index)
}

#[allow(clippy::result_large_err)]
fn resolve_for_sync_or_bundle(
    paths: &ProjectPaths,
    root: &PackageManifest,
    resolve_opts: &ResolveOptions,
    offline: bool,
    existing_lock: Option<&Lockfile>,
) -> Result<(ResolvedGraph, LocalAndCasIndex), OpsError> {
    if offline {
        let lock = existing_lock
            .cloned()
            .ok_or_else(|| OpsError::MissingLockfile(paths.lockfile_path()))?;
        let index = LocalAndCasIndex::offline(
            paths.project_dir.clone(),
            root.overrides.clone(),
            paths.active_cas(),
            lock,
        );
        return match resolve(root, &index, resolve_opts) {
            Ok(g) => Ok((g, index)),
            Err(err) => Err(index
                .take_last_error()
                .unwrap_or_else(|| OpsError::from(err))),
        };
    }

    if let Some(prev) = existing_lock
        && let Some((graph, lock_index)) = try_resolve_from_lock(paths, root, resolve_opts, prev)
    {
        return Ok((graph, lock_index));
    }

    let index = build_online_index(paths, root)?;
    match resolve(root, &index, resolve_opts) {
        Ok(g) => Ok((g, index)),
        Err(err) => Err(index
            .take_last_error()
            .unwrap_or_else(|| OpsError::from(err))),
    }
}

/// Resolves the project dependency graph for inspection (`why`, `caps`) using
/// the same lockfile, override, Git, and `[registries]` routing rules as `sync`.
#[allow(clippy::result_large_err)]
pub fn resolve_project_graph(
    paths: &ProjectPaths,
    current_lang: &Version,
    now_secs: u64,
    offline: bool,
) -> Result<ResolvedGraph, OpsError> {
    let (_, root) = load_manifest_from_dir(&paths.project_dir)?;
    root.validate(true)?;

    let existing_lock = load_optional_lockfile(&paths.lockfile_path())?;
    let mut resolve_opts = ResolveOptions::from_root(&root, now_secs, current_lang.clone());
    resolve_opts.mode = ResolveMode::Minimal;

    let (graph, _index) =
        resolve_for_sync_or_bundle(paths, &root, &resolve_opts, offline, existing_lock.as_ref())?;
    Ok(graph)
}

/// Synchronizes the project graph, CAS store, `rush.lock`, and `ModuleBundle`.
#[allow(clippy::result_large_err)]
pub fn sync_project(paths: &ProjectPaths, opts: &SyncOptions) -> Result<SyncReport, OpsError> {
    let (_, root) = load_manifest_from_dir(&paths.project_dir)?;
    root.validate(true)?;

    let existing_lock = load_optional_lockfile(&paths.lockfile_path())?;
    if (opts.frozen || opts.offline) && existing_lock.is_none() {
        return Err(OpsError::MissingLockfile(paths.lockfile_path()));
    }

    let mut resolve_opts =
        ResolveOptions::from_root(&root, opts.now_secs, opts.current_lang.clone());
    resolve_opts.mode = ResolveMode::Minimal;

    let (graph, index) = resolve_for_sync_or_bundle(
        paths,
        &root,
        &resolve_opts,
        opts.offline,
        existing_lock.as_ref(),
    )?;

    let new_lock = graph.to_lockfile(opts.current_lang.clone());
    if opts.frozen
        && let Some(prev) = &existing_lock
        && let Some(diff) = lock_packages_diff(prev, &new_lock)
    {
        return Err(OpsError::FrozenLockMismatch { diff_summary: diff });
    }

    let root_files = read_dir_tree(&paths.project_dir)?;
    let bundle = ModuleBundle::build(&graph, &root_files, &index)?;
    let bundle_modules = bundle.modules.len();

    let lock_updated = if opts.frozen {
        false
    } else {
        let new_toml = new_lock.to_toml_string();
        let old_toml = existing_lock.as_ref().map(Lockfile::to_toml_string);
        if old_toml.as_deref() != Some(new_toml.as_str()) {
            fs::write(paths.lockfile_path(), new_toml)
                .map_err(|e| OpsError::io(paths.lockfile_path(), &e))?;
            true
        } else {
            false
        }
    };

    Ok(SyncReport {
        graph,
        lockfile: new_lock,
        lock_updated,
        bundle_modules,
    })
}

/// Updates dependencies to latest compatible versions (`ResolveMode::Latest`) with optional `--dry-run`.
#[allow(clippy::result_large_err)]
pub fn update_project(
    paths: &ProjectPaths,
    opts: &UpdateOptions,
) -> Result<UpdateReport, OpsError> {
    let (_, root) = load_manifest_from_dir(&paths.project_dir)?;
    root.validate(true)?;

    let prev_lock = load_optional_lockfile(&paths.lockfile_path())?;
    let mut resolve_opts =
        ResolveOptions::from_root(&root, opts.now_secs, opts.current_lang.clone());
    resolve_opts.mode = ResolveMode::Latest;

    let index = build_online_index(paths, &root)?;

    let graph = match resolve(&root, &index, &resolve_opts) {
        Ok(g) => g,
        Err(err) => {
            if let Some(deferred) = index.take_last_error() {
                return Err(deferred);
            }
            return Err(OpsError::from(err));
        }
    };

    let root_files = read_dir_tree(&paths.project_dir)?;
    let _bundle = ModuleBundle::build(&graph, &root_files, &index)?;
    let new_lock = graph.to_lockfile(opts.current_lang.clone());

    if let Some(prev) = &prev_lock {
        verify_epoch_channel_updates(paths, prev, &new_lock, &index)?;
    }

    let (changes, removed) = compute_update_diff(prev_lock.as_ref(), &new_lock);

    let wrote_lockfile = if opts.dry_run {
        false
    } else {
        fs::write(paths.lockfile_path(), new_lock.to_toml_string())
            .map_err(|e| OpsError::io(paths.lockfile_path(), &e))?;
        true
    };

    Ok(UpdateReport {
        changes,
        removed,
        lockfile: new_lock,
        wrote_lockfile,
    })
}

#[allow(clippy::result_large_err)]
fn verify_epoch_channel_updates(
    paths: &ProjectPaths,
    prev: &Lockfile,
    next: &Lockfile,
    index: &LocalAndCasIndex,
) -> Result<(), OpsError> {
    let cas = paths.active_cas();
    let git_store = GitStore::new(paths.git_cache_dir());

    for new_pkg in &next.packages {
        let Some(new_git) = parse_locked_git_source(&new_pkg.source) else {
            continue;
        };
        let Some(ch) = new_git.channel.as_deref() else {
            continue;
        };
        if parse_channel_epoch(ch).is_none() {
            continue;
        }
        let Some(old_pkg) = prev
            .packages
            .iter()
            .find(|p| p.id == new_pkg.id && p.version.api_epoch() == new_pkg.version.api_epoch())
        else {
            continue;
        };
        let Some(old_git) = parse_locked_git_source(&old_pkg.source) else {
            continue;
        };
        if old_git.channel.as_deref() != Some(ch) || old_git.commit == new_git.commit {
            continue;
        }

        let old_files = match cas.get_tree(&old_pkg.content_hash) {
            Ok(files) => files,
            Err(_) => {
                let url: GitUrl = old_git.url.parse()?;
                let mirror = git_store.mirror_path(&url);
                git_store.read_tree_files(&mirror, &old_git.commit, old_git.subdir.as_deref())?
            }
        };
        let old_manifest = parse_manifest_from_tree(
            &old_files,
            &format!("locked {}@{}", old_pkg.id, old_pkg.version),
        )?;
        let old_api = extract_api_snapshot(&old_manifest, old_pkg.version.api_epoch(), &old_files);

        let new_files = index
            .load_package_files(&new_pkg.id, &new_pkg.version)
            .ok_or_else(|| {
                OpsError::InvalidArgument(format!(
                    "missing source tree for updated {}@{}",
                    new_pkg.id, new_pkg.version
                ))
            })?;
        let new_manifest = parse_manifest_from_tree(
            &new_files,
            &format!("updated {}@{}", new_pkg.id, new_pkg.version),
        )?;
        let new_api = extract_api_snapshot(&new_manifest, new_pkg.version.api_epoch(), &new_files);

        verify_channel_update(ch, &old_git.commit, &new_git.commit, &old_api, &new_api)?;
    }
    Ok(())
}

/// Verifies every locked package in `rush.lock` against the CAS (and remote Git tags when requested).
#[allow(clippy::result_large_err)]
pub fn verify_project(
    paths: &ProjectPaths,
    check_remote_tags: bool,
) -> Result<VerifyReport, OpsError> {
    verify_project_with_options(
        paths,
        &VerifyOptions {
            check_remote_tags,
            verify_signatures: false,
        },
    )
}

/// Verifies every locked package in `rush.lock` with configurable remote tag and signature checks.
#[allow(clippy::result_large_err)]
pub fn verify_project_with_options(
    paths: &ProjectPaths,
    opts: &VerifyOptions,
) -> Result<VerifyReport, OpsError> {
    let lock_path = paths.lockfile_path();
    let lock_src = fs::read_to_string(&lock_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            OpsError::MissingLockfile(lock_path.clone())
        } else {
            OpsError::io(&lock_path, &e)
        }
    })?;
    let lock = Lockfile::parse(&lock_src)?;
    let cas = paths.active_cas();
    let git_store = GitStore::new(paths.git_cache_dir());
    let check_tags = opts.check_remote_tags || opts.verify_signatures;

    let mut verified_packages = 0usize;
    let mut checked_tags = 0usize;
    let mut verified_signatures = 0usize;

    for pkg in &lock.packages {
        if let Some(ov_path) = pkg.source.strip_prefix("override+") {
            let p = Path::new(ov_path);
            let dir = if p.is_absolute() {
                p.to_path_buf()
            } else {
                paths.project_dir.join(p)
            };
            let files = read_dir_tree(&dir)?;
            let actual = hash_source_tree(&files);
            if actual != pkg.content_hash {
                return Err(OpsError::Store(StoreError::CorruptedEntry {
                    expected: pkg.content_hash,
                    actual,
                }));
            }
            verified_packages += 1;
            continue;
        }

        cas.get_tree(&pkg.content_hash)?;
        verified_packages += 1;

        if check_tags
            && let Some(parsed) = parse_locked_git_source(&pkg.source)
            && parsed.channel.is_none()
        {
            let url: GitUrl = parsed.url.parse()?;
            let mirror = git_store.sync_repo(&url)?;
            let mut candidates = Vec::new();
            if let Some(sub) = &parsed.subdir {
                candidates.push(format!("{sub}/v{}", pkg.version));
                let leaf = sub.rsplit('/').next().unwrap_or(sub);
                candidates.push(format!("{leaf}-v{}", pkg.version));
            }
            candidates.push(format!("v{}", pkg.version));

            let mut matched_tag = None;
            for tag_name in candidates {
                if git_store
                    .resolve_ref(&mirror, &url, &GitRef::Tag(tag_name.clone()))
                    .is_ok()
                {
                    matched_tag = Some(tag_name);
                    break;
                }
            }
            if let Some(tag_name) = matched_tag {
                git_store.verify_locked_tag(pkg, &tag_name)?;
                checked_tags += 1;
                if opts.verify_signatures {
                    git_store.verify_tag_signature(&mirror, &tag_name)?;
                    verified_signatures += 1;
                }
            }
        }
    }

    Ok(VerifyReport {
        verified_packages,
        checked_tags,
        verified_signatures,
    })
}

fn suggest_next_version(old: &Version, bump: BumpKind) -> Version {
    match bump {
        BumpKind::None | BumpKind::Patch => old.bump_patch(),
        BumpKind::Minor => {
            if old.major == 0 {
                old.bump_patch()
            } else {
                old.bump_minor()
            }
        }
        BumpKind::Major => {
            if old.major == 0 {
                old.bump_minor()
            } else {
                old.bump_major()
            }
        }
    }
}

#[allow(clippy::result_large_err)]
fn compute_semver_report(
    old_files: &BTreeMap<String, Vec<u8>>,
    new_files: &BTreeMap<String, Vec<u8>>,
    old_version_override: Option<Version>,
    new_version_override: Option<Version>,
) -> Result<SemverCheckReport, OpsError> {
    let old_manifest = parse_manifest_from_tree(old_files, "baseline package")?;
    old_manifest.validate_for_git_repo()?;

    let new_manifest = parse_manifest_from_tree(new_files, "candidate package")?;
    new_manifest.validate_for_git_repo()?;

    let old_version = old_version_override.or_else(|| {
        old_manifest
            .version_explicit
            .then(|| old_manifest.version.clone())
    });
    let new_version = new_version_override.or_else(|| {
        new_manifest
            .version_explicit
            .then(|| new_manifest.version.clone())
    });

    let old_epoch = old_version
        .as_ref()
        .map_or_else(|| old_manifest.version.api_epoch(), Version::api_epoch);
    let new_epoch = new_version
        .as_ref()
        .map_or_else(|| new_manifest.version.api_epoch(), Version::api_epoch);

    let old_api = extract_api_snapshot(&old_manifest, old_epoch, old_files);
    let new_api = extract_api_snapshot(&new_manifest, new_epoch, new_files);
    let diff = diff_api(&old_api, &new_api);
    let priv_deps = private_dep_set(&new_manifest);
    let leaks = check_private_dependency_leaks(&new_api, &priv_deps);
    let required_bump = diff.required_bump;
    let suggested_next_version = old_version
        .as_ref()
        .map(|ov| suggest_next_version(ov, required_bump));

    let (version_ok, bump_error) = match (&old_version, &new_version) {
        (Some(ov), Some(nv)) => match verify_version_bump(
            ov,
            nv,
            old_manifest.state_epoch,
            new_manifest.state_epoch,
            &diff,
        ) {
            Ok(()) => (true, None),
            Err(err) => (false, Some(err)),
        },
        _ => (true, None),
    };

    Ok(SemverCheckReport {
        package: new_manifest.name,
        old_version,
        new_version,
        required_bump,
        suggested_next_version,
        diff,
        leaks,
        version_ok,
        bump_error,
    })
}

/// Checks Machine-Checked SemVer compatibility between two local package directories.
#[allow(clippy::result_large_err)]
pub fn check_semver_dirs(
    old_dir: &Path,
    new_dir: &Path,
    old_version_override: Option<Version>,
    new_version_override: Option<Version>,
) -> Result<SemverCheckReport, OpsError> {
    let old_files = read_dir_tree(old_dir)?;
    let new_files = read_dir_tree(new_dir)?;
    compute_semver_report(
        &old_files,
        &new_files,
        old_version_override,
        new_version_override,
    )
}

/// Checks Machine-Checked SemVer compatibility of the working tree in `repo_dir`
/// (or `repo_dir/subdir`) against a baseline Git tag `base_tag`.
#[allow(clippy::result_large_err)]
pub fn check_semver_against_git_tag(
    repo_dir: &Path,
    subdir: Option<&str>,
    base_tag: &str,
    new_version_override: Option<Version>,
) -> Result<SemverCheckReport, OpsError> {
    let git_dir = resolve_git_dir(repo_dir)?;
    let url: GitUrl = repo_dir.to_string_lossy().as_ref().parse()?;
    let store = GitStore::new(git_dir.clone());
    let oid = store.resolve_ref(&git_dir, &url, &GitRef::Tag(base_tag.to_string()))?;
    let old_files = store.read_tree_files(&git_dir, &oid, subdir)?;

    let new_dir = match subdir {
        Some(sub) => repo_dir.join(sub),
        None => repo_dir.to_path_buf(),
    };
    let new_files = read_dir_tree(&new_dir)?;
    let old_ver_from_tag = parse_git_version_tag(base_tag, subdir, None);
    compute_semver_report(
        &old_files,
        &new_files,
        old_ver_from_tag,
        new_version_override,
    )
}

#[allow(clippy::result_large_err)]
fn resolve_git_dir(repo_dir: &Path) -> Result<PathBuf, OpsError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_dir)
        .args(["rev-parse", "--absolute-git-dir"])
        .output()
        .map_err(|e| OpsError::Io {
            path: repo_dir.to_path_buf(),
            message: format!("failed to run git rev-parse: {e}"),
        })?;
    if out.status.success() {
        Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
    } else {
        Ok(repo_dir.join(".git"))
    }
}

fn format_release_tag(subdir: Option<&str>, ver: &Version) -> String {
    match subdir {
        Some(sub) => format!("{sub}/v{ver}"),
        None => format!("v{ver}"),
    }
}

/// Computes an L2/L3 topologically layered [`BuildPlan`] for the project.
#[allow(clippy::result_large_err)]
pub fn build_plan_project(
    paths: &ProjectPaths,
    offline: bool,
    now_secs: u64,
    current_lang: Version,
    cfg: &BuildKeyConfig,
) -> Result<BuildPlan, OpsError> {
    let (_, root) = load_manifest_from_dir(&paths.project_dir)?;
    root.validate(true)?;

    let existing_lock = load_optional_lockfile(&paths.lockfile_path())?;
    if offline && existing_lock.is_none() {
        return Err(OpsError::MissingLockfile(paths.lockfile_path()));
    }

    let mut resolve_opts = ResolveOptions::from_root(&root, now_secs, current_lang);
    resolve_opts.mode = ResolveMode::Minimal;

    let (graph, _index) =
        resolve_for_sync_or_bundle(paths, &root, &resolve_opts, offline, existing_lock.as_ref())?;
    Ok(paths.build_cache().plan_build(&graph, cfg))
}

/// Plans (and optionally applies via `git tag`) Machine-Checked SemVer releases for a
/// repository or all changed `[workspace]` packages in topological order.
#[allow(clippy::result_large_err)]
pub fn plan_or_apply_release(
    repo_dir: &Path,
    subdir: Option<&str>,
    apply: bool,
    sign: bool,
) -> Result<ReleasePlanReport, OpsError> {
    let git_dir = resolve_git_dir(repo_dir)?;
    let store = GitStore::new(git_dir.clone());

    let targets: Vec<(Option<String>, PathBuf)> = if let Some(sub) = subdir {
        vec![(Some(sub.to_string()), repo_dir.join(sub))]
    } else {
        let (root_manifest_path, _) = load_manifest_from_dir(repo_dir)?;
        let root_src = fs::read_to_string(&root_manifest_path)
            .map_err(|e| OpsError::io(&root_manifest_path, &e))?;
        let members = parse_workspace_members(&root_src)?;
        if members.is_empty() {
            vec![(None, repo_dir.to_path_buf())]
        } else {
            list_workspace_packages(repo_dir)?
                .into_iter()
                .map(|m| {
                    let p = repo_dir.join(&m.subdir);
                    (Some(m.subdir), p)
                })
                .collect()
        }
    };

    let mut entries = Vec::with_capacity(targets.len());
    for (maybe_sub, pkg_dir) in targets {
        let new_files = read_dir_tree(&pkg_dir)?;
        let new_manifest =
            parse_manifest_from_tree(&new_files, &format!("package at '{}'", pkg_dir.display()))?;
        new_manifest.validate_for_git_repo()?;

        let priv_deps = private_dep_set(&new_manifest);
        let tags = store.list_version_tags(&git_dir, maybe_sub.as_deref(), None)?;

        let mut prev_match = None;
        for (tag_ver, tag_name, tag_oid) in tags.into_iter().rev() {
            if let Ok(old_files) = store.read_tree_files(&git_dir, &tag_oid, maybe_sub.as_deref())
                && (old_files.contains_key("rush.pkg") || old_files.contains_key("Rush.toml"))
            {
                prev_match = Some((tag_ver, tag_name, old_files));
                break;
            }
        }

        if let Some((old_ver, old_tag, old_files)) = prev_match {
            if hash_source_tree(&old_files) == hash_source_tree(&new_files) {
                entries.push(ReleasePlanEntry {
                    package: new_manifest.name,
                    subdir: maybe_sub,
                    changed: false,
                    previous_version: Some(old_ver.clone()),
                    previous_tag: Some(old_tag.clone()),
                    required_bump: BumpKind::None,
                    next_version: old_ver,
                    next_tag: old_tag,
                    leaks: Vec::new(),
                    state_epoch_bump_required: false,
                });
                continue;
            }

            let old_manifest = parse_manifest_from_tree(&old_files, &format!("tag '{old_tag}'"))?;
            let old_api = extract_api_snapshot(&old_manifest, old_ver.api_epoch(), &old_files);
            let tentative_next_epoch = suggest_next_version(&old_ver, BumpKind::Patch).api_epoch();
            let new_api = extract_api_snapshot(&new_manifest, tentative_next_epoch, &new_files);
            let diff = diff_api(&old_api, &new_api);
            let next_version = suggest_next_version(&old_ver, diff.required_bump);
            let leaks = check_private_dependency_leaks(&new_api, &priv_deps);
            let state_epoch_bump_required = diff.state_epoch_bump_required
                && new_manifest.state_epoch <= old_manifest.state_epoch;
            let next_tag = format_release_tag(maybe_sub.as_deref(), &next_version);

            entries.push(ReleasePlanEntry {
                package: new_manifest.name,
                subdir: maybe_sub,
                changed: true,
                previous_version: Some(old_ver),
                previous_tag: Some(old_tag),
                required_bump: diff.required_bump,
                next_version,
                next_tag,
                leaks,
                state_epoch_bump_required,
            });
        } else {
            let next_version = if new_manifest.version_explicit {
                new_manifest.version.clone()
            } else {
                Version::new(0, 1, 0)
            };
            let new_api = extract_api_snapshot(&new_manifest, next_version.api_epoch(), &new_files);
            let leaks = check_private_dependency_leaks(&new_api, &priv_deps);
            let next_tag = format_release_tag(maybe_sub.as_deref(), &next_version);
            entries.push(ReleasePlanEntry {
                package: new_manifest.name,
                subdir: maybe_sub,
                changed: true,
                previous_version: None,
                previous_tag: None,
                required_bump: BumpKind::Minor,
                next_version,
                next_tag,
                leaks,
                state_epoch_bump_required: false,
            });
        }
    }

    let mut created_tags = Vec::new();
    if apply {
        for entry in &entries {
            if !entry.changed {
                continue;
            }
            if !entry.leaks.is_empty() {
                return Err(OpsError::InvalidArgument(format!(
                    "cannot release {}: {} private-dependency leak(s) detected",
                    entry.package,
                    entry.leaks.len()
                )));
            }
            if entry.state_epoch_bump_required {
                return Err(OpsError::InvalidArgument(format!(
                    "cannot release {}: state_epoch must be bumped for hot-reload compatibility",
                    entry.package
                )));
            }
        }

        for entry in &entries {
            if !entry.changed {
                continue;
            }
            let flag = if sign { "-s" } else { "-a" };
            let msg = format!("release {} {}", entry.package, entry.next_version);
            let out = Command::new("git")
                .arg("-C")
                .arg(repo_dir)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["tag", flag, &entry.next_tag, "-m", &msg])
                .output()
                .map_err(|e| OpsError::Io {
                    path: repo_dir.to_path_buf(),
                    message: format!("failed to run git tag: {e}"),
                })?;
            if !out.status.success() {
                return Err(OpsError::InvalidArgument(format!(
                    "git tag '{}' failed: {}",
                    entry.next_tag,
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            created_tags.push(entry.next_tag.clone());
        }
    }

    Ok(ReleasePlanReport {
        entries,
        created_tags,
    })
}

/// Lists all `[workspace] members` under `workspace_root` in topological dependency order.
#[allow(clippy::result_large_err)]
pub fn list_workspace_packages(
    workspace_root: &Path,
) -> Result<Vec<WorkspaceMemberInfo>, OpsError> {
    let (root_manifest_path, _) = load_manifest_from_dir(workspace_root)?;
    let root_src = fs::read_to_string(&root_manifest_path)
        .map_err(|e| OpsError::io(&root_manifest_path, &e))?;
    let member_patterns = parse_workspace_members(&root_src)?;
    if member_patterns.is_empty() {
        return Ok(Vec::new());
    }

    let mut discovered_dirs = Vec::new();
    collect_workspace_member_dirs(workspace_root, "", &member_patterns, &mut discovered_dirs)?;
    discovered_dirs.sort();

    let mut parsed_members: Vec<(String, PackageManifest)> = Vec::new();
    let mut member_ids: BTreeSet<PackageId> = BTreeSet::new();
    for subdir in discovered_dirs {
        let (_, manifest) = load_manifest_from_dir(&workspace_root.join(&subdir))?;
        member_ids.insert(manifest.name.clone());
        parsed_members.push((subdir, manifest));
    }

    let mut raw_infos: BTreeMap<PackageId, WorkspaceMemberInfo> = BTreeMap::new();
    for (subdir, manifest) in parsed_members {
        let mut ws_deps = BTreeSet::new();
        for dep in manifest
            .public_dependencies
            .iter()
            .chain(manifest.dependencies.iter())
        {
            if dep.package != manifest.name && member_ids.contains(&dep.package) {
                ws_deps.insert(dep.package.clone());
            }
        }
        raw_infos.insert(
            manifest.name.clone(),
            WorkspaceMemberInfo {
                package: manifest.name,
                subdir,
                version: manifest.version_explicit.then_some(manifest.version),
                transactional: manifest.transactional,
                capabilities: manifest.capabilities_required,
                workspace_deps: ws_deps.into_iter().collect(),
            },
        );
    }

    // Topological order (dependencies before dependents; deterministic tie-breaking by subdir).
    let mut in_degree: BTreeMap<PackageId, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<PackageId, Vec<PackageId>> = BTreeMap::new();
    for (pkg, info) in &raw_infos {
        in_degree.insert(pkg.clone(), info.workspace_deps.len());
        for dep in &info.workspace_deps {
            dependents.entry(dep.clone()).or_default().push(pkg.clone());
        }
    }

    let mut ready: BTreeSet<(String, PackageId)> = raw_infos
        .iter()
        .filter(|(pkg, _)| in_degree[*pkg] == 0)
        .map(|(pkg, info)| (info.subdir.clone(), pkg.clone()))
        .collect();

    let mut ordered = Vec::with_capacity(raw_infos.len());
    let mut emitted = BTreeSet::new();
    while let Some((_, pkg)) = ready.pop_first() {
        if !emitted.insert(pkg.clone()) {
            continue;
        }
        if let Some(info) = raw_infos.get(&pkg) {
            ordered.push(info.clone());
        }
        if let Some(children) = dependents.get(&pkg) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0
                        && let Some(cinfo) = raw_infos.get(child)
                    {
                        ready.insert((cinfo.subdir.clone(), child.clone()));
                    }
                }
            }
        }
    }

    // Append any remaining packages (in case of WIP cycles) sorted by subdir.
    let mut remaining: Vec<WorkspaceMemberInfo> = raw_infos
        .into_iter()
        .filter(|(pkg, _)| !emitted.contains(pkg))
        .map(|(_, info)| info)
        .collect();
    remaining.sort_by(|a, b| a.subdir.cmp(&b.subdir));
    ordered.extend(remaining);

    Ok(ordered)
}

#[allow(clippy::result_large_err)]
fn collect_workspace_member_dirs(
    dir: &Path,
    rel_prefix: &str,
    patterns: &[String],
    out: &mut Vec<String>,
) -> Result<(), OpsError> {
    let entries = fs::read_dir(dir).map_err(|e| OpsError::io(dir, &e))?;
    let mut subdirs = Vec::new();
    let mut has_manifest = false;
    for entry in entries {
        let entry = entry.map_err(|e| OpsError::io(dir, &e))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if matches!(
            name.as_str(),
            ".git" | ".rush" | "target" | "vendor" | ".DS_Store"
        ) {
            continue;
        }
        let Ok(ftype) = entry.file_type() else {
            continue;
        };
        if ftype.is_symlink() {
            continue;
        }
        if ftype.is_file() && (name == "rush.pkg" || name == "Rush.toml") && !rel_prefix.is_empty()
        {
            has_manifest = true;
        } else if ftype.is_dir() {
            let child_rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };
            subdirs.push((entry.path(), child_rel));
        }
    }
    if has_manifest
        && patterns
            .iter()
            .any(|p| match_workspace_member(p, rel_prefix))
    {
        out.push(rel_prefix.to_string());
    }
    for (path, child_rel) in subdirs {
        collect_workspace_member_dirs(&path, &child_rel, patterns, out)?;
    }
    Ok(())
}

/// Validates every `[workspace]` member's manifest and public API surface for private-dependency leaks.
#[allow(clippy::result_large_err)]
pub fn check_workspace(workspace_root: &Path) -> Result<WorkspaceCheckReport, OpsError> {
    let members = list_workspace_packages(workspace_root)?;
    let mut leaks = Vec::new();
    for m in &members {
        let member_dir = workspace_root.join(&m.subdir);
        let files = read_dir_tree(&member_dir)?;
        let manifest = parse_manifest_from_tree(
            &files,
            &format!("workspace member {} at '{}'", m.package, m.subdir),
        )?;
        manifest.validate_for_git_repo()?;
        let api = extract_api_snapshot(&manifest, manifest.version.api_epoch(), &files);
        let priv_deps = private_dep_set(&manifest);
        for leak in check_private_dependency_leaks(&api, &priv_deps) {
            leaks.push((manifest.name.clone(), leak));
        }
    }
    Ok(WorkspaceCheckReport {
        checked: members.len(),
        leaks,
    })
}

fn private_dep_set(manifest: &PackageManifest) -> BTreeSet<PackageId> {
    manifest
        .dependencies
        .iter()
        .map(|d| d.package.clone())
        .collect()
}

/// Exports all locked packages into a self-contained vendored CAS directory.
#[allow(clippy::result_large_err)]
pub fn vendor_project(paths: &ProjectPaths, output_dir: &Path) -> Result<VendorReport, OpsError> {
    let lock_path = paths.lockfile_path();
    let lock_src = fs::read_to_string(&lock_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            OpsError::MissingLockfile(lock_path.clone())
        } else {
            OpsError::io(&lock_path, &e)
        }
    })?;
    let lock = Lockfile::parse(&lock_src)?;
    Ok(paths.active_cas().vendor(&lock, output_dir)?)
}

/// Runs garbage collection on the global CAS, preserving digests referenced by `rush.lock`.
#[allow(clippy::result_large_err)]
pub fn gc_project(paths: &ProjectPaths) -> Result<GcReport, OpsError> {
    let mut keep = BTreeSet::new();
    if let Some(lock) = load_optional_lockfile(&paths.lockfile_path())? {
        for pkg in &lock.packages {
            keep.insert(pkg.content_hash);
        }
    }
    Ok(paths.cas_store().gc(&keep)?)
}

/// Builds a sealed, verified [`ModuleBundle`] for the project.
#[allow(clippy::result_large_err)]
pub fn bundle_project(
    paths: &ProjectPaths,
    offline: bool,
    now_secs: u64,
    current_lang: Version,
) -> Result<ModuleBundle, OpsError> {
    let (_, root) = load_manifest_from_dir(&paths.project_dir)?;
    root.validate(true)?;

    let existing_lock = load_optional_lockfile(&paths.lockfile_path())?;
    if offline && existing_lock.is_none() {
        return Err(OpsError::MissingLockfile(paths.lockfile_path()));
    }

    let mut resolve_opts = ResolveOptions::from_root(&root, now_secs, current_lang);
    resolve_opts.mode = ResolveMode::Minimal;

    let (graph, index) =
        resolve_for_sync_or_bundle(paths, &root, &resolve_opts, offline, existing_lock.as_ref())?;

    let root_files = read_dir_tree(&paths.project_dir)?;
    Ok(ModuleBundle::build(&graph, &root_files, &index)?)
}

/// Serializes a deterministic manifest summary of a sealed [`ModuleBundle`].
pub fn format_bundle_manifest(bundle: &ModuleBundle) -> String {
    let mut out = String::new();
    out.push_str(&format!("root_package = \"{}\"\n", bundle.root_package));
    out.push_str(&format!("root_entry = \"{}\"\n", bundle.root_entry));
    out.push_str(&format!("package_count = {}\n", bundle.packages.len()));
    out.push_str(&format!("module_count = {}\n", bundle.modules.len()));

    for pkg in bundle.packages.values() {
        out.push_str("\n[[bundled_package]]\n");
        out.push_str(&format!("id = \"{}\"\n", pkg.id));
        out.push_str(&format!("version = \"{}\"\n", pkg.version));
        out.push_str(&format!("epoch = \"{}\"\n", pkg.epoch));
        out.push_str(&format!("content_hash = \"{}\"\n", pkg.content_hash));
        out.push_str(&format!("state_epoch = {}\n", pkg.state_epoch));
        out.push_str(&format!("transactional = {}\n", pkg.transactional));
        let caps: Vec<String> = pkg
            .capabilities
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect();
        out.push_str(&format!("capabilities = [{}]\n", caps.join(", ")));
        let subs: Vec<String> = pkg
            .public_submodules
            .keys()
            .map(|s| format!("\"{s}\""))
            .collect();
        out.push_str(&format!("public_submodules = [{}]\n", subs.join(", ")));
    }
    for m in bundle.modules.values() {
        out.push_str("\n[[bundled_module]]\n");
        out.push_str(&format!("key = \"{}\"\n", m.key));
        out.push_str(&format!("bytes = {}\n", m.source.len()));
        for (alias, target) in &m.imports {
            out.push_str(&format!("import.{alias} = \"{target}\"\n"));
        }
    }
    out
}

#[allow(clippy::result_large_err)]
fn load_optional_lockfile(path: &Path) -> Result<Option<Lockfile>, OpsError> {
    match fs::read_to_string(path) {
        Ok(src) => Ok(Some(Lockfile::parse(&src)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(OpsError::io(path, &e)),
    }
}

fn lock_packages_diff(prev: &Lockfile, next: &Lockfile) -> Option<String> {
    let mut a = prev.packages.clone();
    let mut b = next.packages.clone();
    a.sort_by(|x, y| x.id.cmp(&y.id).then_with(|| x.version.cmp(&y.version)));
    b.sort_by(|x, y| x.id.cmp(&y.id).then_with(|| x.version.cmp(&y.version)));
    if a == b {
        return None;
    }
    Some(format!(
        "expected {} locked package(s), resolved {} package(s)",
        a.len(),
        b.len()
    ))
}

fn compute_update_diff(
    prev: Option<&Lockfile>,
    next: &Lockfile,
) -> (Vec<UpdateChange>, Vec<(PackageId, Version)>) {
    let mut old_by_epoch: BTreeMap<(PackageId, crate::core::ApiEpoch), &LockedPackage> =
        BTreeMap::new();
    if let Some(p) = prev {
        for pkg in &p.packages {
            old_by_epoch.insert((pkg.id.clone(), pkg.version.api_epoch()), pkg);
        }
    }

    let mut changes = Vec::new();
    let mut seen = BTreeSet::new();
    for pkg in &next.packages {
        let key = (pkg.id.clone(), pkg.version.api_epoch());
        seen.insert(key.clone());
        match old_by_epoch.get(&key) {
            None => changes.push(UpdateChange {
                package: pkg.id.clone(),
                old_version: None,
                new_version: pkg.version.clone(),
                api_changed: None,
                added_capabilities: pkg.capabilities.iter().map(|c| c.to_string()).collect(),
            }),
            Some(old) if old.version != pkg.version || old.content_hash != pkg.content_hash => {
                let added_capabilities = pkg
                    .capabilities
                    .difference(&old.capabilities)
                    .iter()
                    .map(|c| c.to_string())
                    .collect();
                changes.push(UpdateChange {
                    package: pkg.id.clone(),
                    old_version: Some(old.version.clone()),
                    new_version: pkg.version.clone(),
                    api_changed: Some(old.api_hash != pkg.api_hash),
                    added_capabilities,
                });
            }
            Some(_) => {}
        }
    }

    let mut removed = Vec::new();
    if let Some(p) = prev {
        for pkg in &p.packages {
            let key = (pkg.id.clone(), pkg.version.api_epoch());
            if !seen.contains(&key) {
                removed.push((pkg.id.clone(), pkg.version.clone()));
            }
        }
        removed.sort();
    }

    (changes, removed)
}

/// Options controlling native Rush compiler integration (`check`, `build`, `run`).
#[derive(Clone, Debug)]
pub struct CompilerOptions {
    /// Resolve strictly from `rush.lock` and CAS without network/git access.
    pub offline: bool,
    /// Current UNIX timestamp for registry/cooldown evaluation.
    pub now_secs: u64,
    /// Active Rush compiler language version.
    pub current_lang: Version,
    /// Optional explicit path to the native `rush` / `rush-asm` binary.
    pub rush_bin: Option<PathBuf>,
    /// When `true` in `build_project`, invoke `rush --emit-asm` to produce assembly output.
    pub emit_asm: bool,
    /// Optional output path for emitted program (`.r`) or assembly (`.s`).
    pub out_path: Option<PathBuf>,
    /// Extra arguments forwarded after `--` in `run_project`.
    pub extra_args: Vec<String>,
}

/// Result returned by [`check_project`] or [`build_project`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileReport {
    /// Compiler binary path used for compilation.
    pub compiler: PathBuf,
    /// Path to the sealed combined Rush program file (`.r`).
    pub program_path: PathBuf,
    /// Optional output artifact path (assembly `.s` or program `.r`).
    pub output_path: Option<PathBuf>,
    /// Whether `--io` was enabled based on bundle capability grants.
    pub io_enabled: bool,
    /// Number of modules sealed in the [`ModuleBundle`].
    pub modules_count: usize,
    /// Compiler stdout (empty unless `--emit-asm` succeeded without file redirect).
    pub stdout: String,
}

/// Result returned by [`run_project`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReport {
    /// Compiler/runtime binary path used to execute the program.
    pub compiler: PathBuf,
    /// Path to the sealed combined Rush program file (`.r`).
    pub program_path: PathBuf,
    /// Whether `--io` was enabled based on bundle capability grants.
    pub io_enabled: bool,
    /// Child process exit status code.
    pub exit_code: i32,
    /// Captured stdout from the Rush program.
    pub stdout: String,
    /// Captured stderr from the Rush program.
    pub stderr: String,
}

/// Discovers the native Rush compiler (`rush` / `rush-asm`) from explicit path,
/// `$RUSH_BIN`, sibling workspace `../rush/build/`, or `$PATH`.
#[allow(clippy::result_large_err)]
pub fn discover_rush_compiler(explicit: Option<&Path>) -> Result<PathBuf, OpsError> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(OpsError::InvalidArgument(format!(
            "rush compiler not found at '{}'",
            p.display()
        )));
    }
    if let Some(env_bin) = std::env::var_os("RUSH_BIN").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(env_bin);
        if p.is_file() {
            return Ok(p);
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(ws_parent) = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        for name in ["rush", "rush-asm"] {
            let candidate = ws_parent.join("rush").join("build").join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let fallback = Path::new("/Users/themoretheless/Documents/Sources/rush/build/rush");
    if fallback.is_file() {
        return Ok(fallback.to_path_buf());
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["rush-asm", "rush"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(OpsError::InvalidArgument(
        "could not locate native Rush compiler (pass `--rush-bin <path>` or set `$RUSH_BIN`)"
            .to_string(),
    ))
}

#[allow(clippy::result_large_err)]
fn emit_sealed_program(
    paths: &ProjectPaths,
    opts: &CompilerOptions,
) -> Result<(PathBuf, ModuleBundle, bool), OpsError> {
    let bundle = bundle_project(
        paths,
        opts.offline,
        opts.now_secs,
        opts.current_lang.clone(),
    )?;
    let io_enabled = bundle.requires_host_io();
    let program_src = bundle.emit_rush_program()?;
    let program_path = if let Some(out) = &opts.out_path
        && !opts.emit_asm
    {
        out.clone()
    } else {
        paths
            .project_dir
            .join(".rush")
            .join("build")
            .join("program.r")
    };
    if let Some(parent) = program_path.parent() {
        fs::create_dir_all(parent).map_err(|e| OpsError::io(parent, &e))?;
    }
    fs::write(&program_path, program_src).map_err(|e| OpsError::io(&program_path, &e))?;
    Ok((program_path, bundle, io_enabled))
}

/// Seals the project into a [`ModuleBundle`], emits a topologically-ordered Rush program,
/// and validates it using the native compiler (`rush [--io] --check`).
#[allow(clippy::result_large_err)]
pub fn check_project(
    paths: &ProjectPaths,
    opts: &CompilerOptions,
) -> Result<CompileReport, OpsError> {
    let compiler = discover_rush_compiler(opts.rush_bin.as_deref())?;
    let (program_path, bundle, io_enabled) = emit_sealed_program(paths, opts)?;
    let mut cmd = Command::new(&compiler);
    if io_enabled {
        cmd.arg("--io");
    }
    cmd.arg("--check").arg(&program_path);
    let out = cmd.output().map_err(|e| OpsError::Io {
        path: compiler.clone(),
        message: format!("failed to run rush compiler: {e}"),
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(OpsError::CompilerFailed {
            message: if detail.is_empty() {
                format!("rush --check exited with {}", out.status)
            } else {
                detail
            },
        });
    }
    Ok(CompileReport {
        compiler,
        program_path,
        output_path: None,
        io_enabled,
        modules_count: bundle.modules.len(),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
    })
}

/// Seals and builds the project into a verified Rush program (`.r`) or ARM64 assembly (`.s` with `emit_asm = true`).
#[allow(clippy::result_large_err)]
pub fn build_project(
    paths: &ProjectPaths,
    opts: &CompilerOptions,
) -> Result<CompileReport, OpsError> {
    let compiler = discover_rush_compiler(opts.rush_bin.as_deref())?;
    let (program_path, bundle, io_enabled) = emit_sealed_program(paths, opts)?;
    let mut cmd = Command::new(&compiler);
    if io_enabled {
        cmd.arg("--io");
    }
    cmd.arg(if opts.emit_asm {
        "--emit-asm"
    } else {
        "--check"
    })
    .arg(&program_path);
    let out = cmd.output().map_err(|e| OpsError::Io {
        path: compiler.clone(),
        message: format!("failed to run rush compiler: {e}"),
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(OpsError::CompilerFailed {
            message: if detail.is_empty() {
                format!("rush build exited with {}", out.status)
            } else {
                detail
            },
        });
    }
    let output_path = if opts.emit_asm {
        let asm_path = opts.out_path.clone().unwrap_or_else(|| {
            paths
                .project_dir
                .join(".rush")
                .join("build")
                .join("program.s")
        });
        if let Some(parent) = asm_path.parent() {
            fs::create_dir_all(parent).map_err(|e| OpsError::io(parent, &e))?;
        }
        fs::write(&asm_path, &out.stdout).map_err(|e| OpsError::io(&asm_path, &e))?;
        Some(asm_path)
    } else {
        Some(program_path.clone())
    };
    Ok(CompileReport {
        compiler,
        program_path,
        output_path,
        io_enabled,
        modules_count: bundle.modules.len(),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
    })
}

/// Seals, compiles, and executes the project with the native Rush JIT runtime.
#[allow(clippy::result_large_err)]
pub fn run_project(paths: &ProjectPaths, opts: &CompilerOptions) -> Result<RunReport, OpsError> {
    let compiler = discover_rush_compiler(opts.rush_bin.as_deref())?;
    let (program_path, _bundle, io_enabled) = emit_sealed_program(paths, opts)?;
    let mut cmd = Command::new(&compiler);
    if io_enabled {
        cmd.arg("--io");
    }
    cmd.arg(&program_path);
    if !opts.extra_args.is_empty() {
        cmd.arg("--");
        cmd.args(&opts.extra_args);
    }
    let out = cmd.output().map_err(|e| OpsError::Io {
        path: compiler.clone(),
        message: format!("failed to execute rush runtime: {e}"),
    })?;
    Ok(RunReport {
        compiler,
        program_path,
        io_enabled,
        exit_code: out.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    })
}
