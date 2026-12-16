//! Zero-dependency Sparse HTTP-compatible Registry, immutable `RPKG1` blob archive,
//! and hash-chained Transparency Log for published Rush packages.
//!
//! Directory layout under `root`:
//! - `index/v1/<scope>/<name>.ndjson` — sparse NDJSON index (`release`, `yank`, `advisory` records)
//! - `blobs/sha256/<2hex>/<64hex>.rpkg` — immutable `RPKG1` package archives
//! - `log/transparency.ndjson` — append-only hash-chained publish log

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::api::{
    ApiLeakError, SemverCheckError, check_private_dependency_leaks, diff_api, verify_version_bump,
};
use crate::bundle::SourceProvider;
use crate::core::{Capability, CapabilitySet, PackageId, Version, VersionReq};
use crate::git::{GitDependencySpec, GitOid, GitRef, GitUrl};
use crate::hash::{ContentHash, hash_bytes, hash_source_tree};
use crate::manifest::{DependencySpec, ManifestError, PackageManifest, ParseError};
use crate::resolver::{Advisory, IndexEntry, PackageIndex};
use crate::store::{StoreError, read_dir_tree, write_atomic_file};
use crate::surface::extract_api_snapshot;

/// Error returned by [`SparseRegistry`] operations.
#[derive(Debug)]
pub enum RegistryError {
    /// Filesystem I/O failure.
    Io {
        /// Path involved in the failure.
        path: PathBuf,
        /// OS error message.
        message: String,
    },
    /// Manifest or registry JSON/NDJSON parse error.
    Parse(String),
    /// Manifest failed Rush library rules.
    Manifest(Vec<ManifestError>),
    /// Local tree/store error.
    Store(StoreError),
    /// Attempted to publish a version that is already recorded in the index.
    AlreadyPublished {
        /// Package identifier.
        package: PackageId,
        /// Duplicate version.
        version: Version,
    },
    /// Package manifest had no explicit `version` and none was supplied on `publish`.
    MissingVersion(PackageId),
    /// Package public API leaked types from a private dependency.
    PrivateDependencyLeak(Vec<ApiLeakError>),
    /// Candidate version violated Machine-Checked SemVer relative to the previous release.
    SemverViolation(SemverCheckError),
    /// Target version for yank/advisory was not found in the registry index.
    UnknownRelease {
        /// Package identifier.
        package: PackageId,
        /// Missing version.
        version: Version,
    },
    /// Stored `.rpkg` archive failed `RPKG1` decoding or `content_hash` verification.
    CorruptedArchive {
        /// Expected content digest.
        expected: ContentHash,
        /// Reason or actual digest.
        detail: String,
    },
    /// Transparency log verification detected missing, tampered, or broken hash-chain entries.
    TransparencyLogTampered(String),
}

impl RegistryError {
    fn io(path: impl Into<PathBuf>, err: &std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            message: err.to_string(),
        }
    }
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "I/O error at '{}': {message}", path.display()),
            Self::Parse(msg) => write!(f, "registry parse error: {msg}"),
            Self::Manifest(errs) => {
                writeln!(f, "manifest validation failed:")?;
                for e in errs {
                    writeln!(f, "  - {e}")?;
                }
                Ok(())
            }
            Self::Store(e) => write!(f, "{e}"),
            Self::AlreadyPublished { package, version } => {
                write!(f, "{package}@{version} is already published")
            }
            Self::MissingVersion(pkg) => {
                write!(
                    f,
                    "cannot publish {pkg}: pass `--version` or declare explicit version in rush.pkg"
                )
            }
            Self::PrivateDependencyLeak(leaks) => {
                writeln!(f, "private-dependency leak(s) block publishing:")?;
                for leak in leaks {
                    writeln!(f, "  - {leak}")?;
                }
                Ok(())
            }
            Self::SemverViolation(e) => write!(f, "semver violation: {e}"),
            Self::UnknownRelease { package, version } => {
                write!(f, "release {package}@{version} not found in registry index")
            }
            Self::CorruptedArchive { expected, detail } => {
                write!(f, "corrupted archive for {expected}: {detail}")
            }
            Self::TransparencyLogTampered(msg) => {
                write!(f, "transparency log verification failed: {msg}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

impl From<ParseError> for RegistryError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e.to_string())
    }
}

impl From<StoreError> for RegistryError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// Summary returned by [`SparseRegistry::publish_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishReport {
    /// Published package identifier.
    pub package: PackageId,
    /// Published exact version.
    pub version: Version,
    /// Canonical Merkle digest of the package source tree.
    pub content_hash: ContentHash,
    /// Public API snapshot digest.
    pub api_hash: ContentHash,
    /// Zero-based sequence number in `log/transparency.ndjson`.
    pub log_seq: u64,
    /// Chained entry digest recorded in the Transparency Log.
    pub entry_hash: ContentHash,
}

/// Immutable append-only record in `log/transparency.ndjson`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransparencyLogEntry {
    /// Monotonic sequence number starting at `0`.
    pub seq: u64,
    /// Previous entry's `entry_hash` (32 zero bytes for `seq == 0`).
    pub prev_hash: ContentHash,
    /// Published package identifier.
    pub package: PackageId,
    /// Published exact version.
    pub version: Version,
    /// Package archive `content_hash`.
    pub content_hash: ContentHash,
    /// Public interface `api_hash`.
    pub api_hash: ContentHash,
    /// Publication Unix timestamp (seconds).
    pub published_at_secs: u64,
    /// Hash-chained digest committing to all fields above.
    pub entry_hash: ContentHash,
}

/// Verification summary returned by [`SparseRegistry::verify_transparency_log`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransparencyLogReport {
    /// Number of hash-chained entries verified in `log/transparency.ndjson`.
    pub entries_verified: usize,
    /// Number of `.rpkg` archives decoded and verified against `content_hash`.
    pub blobs_verified: usize,
    /// Final `entry_hash` of the verified log (`None` if log is empty).
    pub head_hash: Option<ContentHash>,
}

/// File-backed Sparse HTTP-layout Package Registry (`index/v1`, `blobs/sha256`, `log/`).
#[derive(Clone, Debug)]
pub struct SparseRegistry {
    root: PathBuf,
}

impl SparseRegistry {
    /// Creates a [`SparseRegistry`] rooted at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Returns the registry root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the sparse NDJSON index path (`index/v1/<scope>/<name>.ndjson`) for `pkg`.
    pub fn index_path(&self, pkg: &PackageId) -> PathBuf {
        self.root
            .join("index")
            .join("v1")
            .join(pkg.scope())
            .join(format!("{}.ndjson", pkg.name()))
    }

    /// Returns the content-addressed `.rpkg` archive path for `content_hash`.
    pub fn blob_path(&self, content_hash: &ContentHash) -> PathBuf {
        let hex_bytes = content_hash.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.root
            .join("blobs")
            .join("sha256")
            .join(&hex[..2])
            .join(format!("{hex}.rpkg"))
    }

    /// Returns the append-only Transparency Log path (`log/transparency.ndjson`).
    pub fn transparency_log_path(&self) -> PathBuf {
        self.root.join("log").join("transparency.ndjson")
    }

    /// Validates, SemVer-checks, archives, indexes, and transparency-logs a package directory.
    #[allow(clippy::result_large_err)]
    pub fn publish_dir(
        &self,
        pkg_dir: &Path,
        version_override: Option<Version>,
        published_at_secs: u64,
    ) -> Result<PublishReport, RegistryError> {
        let files = read_dir_tree(pkg_dir)?;
        let manifest_str = files
            .get("rush.pkg")
            .and_then(|b| std::str::from_utf8(b).ok())
            .ok_or_else(|| {
                RegistryError::Parse("package directory missing valid UTF-8 rush.pkg".into())
            })?;
        let mut manifest = PackageManifest::parse(manifest_str)?;
        if let Some(ver) = version_override {
            manifest.version = ver;
            manifest.version_explicit = true;
        } else if !manifest.version_explicit {
            return Err(RegistryError::MissingVersion(manifest.name));
        }
        manifest.validate(false).map_err(RegistryError::Manifest)?;

        let existing = self.load_package_entries(&manifest.name)?;
        if existing.iter().any(|e| e.version == manifest.version) {
            return Err(RegistryError::AlreadyPublished {
                package: manifest.name,
                version: manifest.version,
            });
        }

        let epoch = manifest.version.api_epoch();
        let new_api = extract_api_snapshot(&manifest, epoch, &files);
        let priv_deps: BTreeSet<PackageId> = manifest
            .dependencies
            .iter()
            .map(|d| d.package.clone())
            .collect();
        let leaks = check_private_dependency_leaks(&new_api, &priv_deps);
        if !leaks.is_empty() {
            return Err(RegistryError::PrivateDependencyLeak(leaks));
        }

        if let Some(prev) = existing
            .iter()
            .filter(|e| e.version < manifest.version)
            .max_by(|a, b| a.version.cmp(&b.version))
        {
            let prev_files = self.read_verified_archive(&prev.content_hash)?;
            let prev_manifest_str = prev_files
                .get("rush.pkg")
                .and_then(|b| std::str::from_utf8(b).ok())
                .ok_or_else(|| RegistryError::CorruptedArchive {
                    expected: prev.content_hash,
                    detail: "missing rush.pkg inside previous release archive".to_string(),
                })?;
            let prev_manifest = PackageManifest::parse(prev_manifest_str)?;
            let prev_api =
                extract_api_snapshot(&prev_manifest, prev.version.api_epoch(), &prev_files);
            let report = diff_api(&prev_api, &new_api);
            verify_version_bump(
                &prev.version,
                &manifest.version,
                prev.state_epoch,
                manifest.state_epoch,
                &report,
            )
            .map_err(RegistryError::SemverViolation)?;
        }

        let content_hash = hash_source_tree(&files);
        let api_hash = new_api.api_hash();

        let blob_path = self.blob_path(&content_hash);
        if !blob_path.is_file() {
            let archive = encode_rpkg_archive(&files);
            write_atomic_file(&blob_path, &archive)
                .map_err(|e| RegistryError::io(&blob_path, &e))?;
        }

        let source = format!("sparse+{}#{}", self.root.display(), manifest.name);
        let entry = IndexEntry {
            package: manifest.name.clone(),
            version: manifest.version.clone(),
            source,
            content_hash,
            api_hash,
            state_epoch: manifest.state_epoch,
            lang_min: manifest.lang_req,
            published_at_secs,
            transactional: manifest.transactional,
            singleton: manifest.singleton,
            entry: manifest.entry,
            capabilities: manifest.capabilities_required,
            public_deps: manifest.public_dependencies,
            deps: manifest.dependencies,
            yanked: None,
            advisories: Vec::new(),
        };

        let index_path = self.index_path(&entry.package);
        append_ndjson_line(&index_path, &encode_release_record(&entry))?;

        let tlog = self.read_transparency_log()?;
        let (log_seq, prev_hash) = match tlog.last() {
            Some(last) => (last.seq + 1, last.entry_hash),
            None => (0, ContentHash::from_bytes([0u8; 32])),
        };
        let entry_hash = compute_tlog_entry_hash(
            log_seq,
            &prev_hash,
            &entry.package,
            &entry.version,
            &content_hash,
            &api_hash,
            published_at_secs,
        );
        let log_entry = TransparencyLogEntry {
            seq: log_seq,
            prev_hash,
            package: entry.package.clone(),
            version: entry.version.clone(),
            content_hash,
            api_hash,
            published_at_secs,
            entry_hash,
        };
        append_ndjson_line(
            &self.transparency_log_path(),
            &encode_tlog_entry(&log_entry),
        )?;

        Ok(PublishReport {
            package: entry.package,
            version: entry.version,
            content_hash,
            api_hash,
            log_seq,
            entry_hash,
        })
    }

    /// Marks an already-published version as yanked in `index/v1/<scope>/<name>.ndjson`.
    #[allow(clippy::result_large_err)]
    pub fn yank(
        &self,
        pkg: &PackageId,
        version: &Version,
        reason: &str,
    ) -> Result<(), RegistryError> {
        let existing = self.load_package_entries(pkg)?;
        if !existing.iter().any(|e| &e.version == version) {
            return Err(RegistryError::UnknownRelease {
                package: pkg.clone(),
                version: version.clone(),
            });
        }
        let line = encode_yank_record(version, reason);
        append_ndjson_line(&self.index_path(pkg), &line)
    }

    /// Attaches a security advisory to a published version in `index/v1/<scope>/<name>.ndjson`.
    #[allow(clippy::result_large_err)]
    pub fn add_advisory(
        &self,
        pkg: &PackageId,
        version: &Version,
        advisory: &Advisory,
    ) -> Result<(), RegistryError> {
        let existing = self.load_package_entries(pkg)?;
        if !existing.iter().any(|e| &e.version == version) {
            return Err(RegistryError::UnknownRelease {
                package: pkg.clone(),
                version: version.clone(),
            });
        }
        let line = encode_advisory_record(version, advisory);
        append_ndjson_line(&self.index_path(pkg), &line)
    }

    /// Reads all entries from `log/transparency.ndjson` without checking hashes.
    #[allow(clippy::result_large_err)]
    pub fn read_transparency_log(&self) -> Result<Vec<TransparencyLogEntry>, RegistryError> {
        let path = self.transparency_log_path();
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(RegistryError::io(&path, &e)),
        };
        let mut out = Vec::new();
        for (line_idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            out.push(decode_tlog_entry(trimmed, line_idx + 1)?);
        }
        Ok(out)
    }

    /// Verifies the full Transparency Log hash chain and the Merkle integrity of all referenced `.rpkg` blobs.
    #[allow(clippy::result_large_err)]
    pub fn verify_transparency_log(&self) -> Result<TransparencyLogReport, RegistryError> {
        let entries = self.read_transparency_log()?;
        let mut expected_prev = ContentHash::from_bytes([0u8; 32]);
        let mut head_hash = None;
        let mut blobs_verified = 0usize;

        for (expected_seq, entry) in entries.iter().enumerate() {
            if entry.seq != expected_seq as u64 {
                return Err(RegistryError::TransparencyLogTampered(format!(
                    "expected sequence {}, found {}",
                    expected_seq, entry.seq
                )));
            }
            if entry.prev_hash != expected_prev {
                return Err(RegistryError::TransparencyLogTampered(format!(
                    "broken prev_hash link at seq {} (expected {}, got {})",
                    entry.seq, expected_prev, entry.prev_hash
                )));
            }
            let recomputed = compute_tlog_entry_hash(
                entry.seq,
                &entry.prev_hash,
                &entry.package,
                &entry.version,
                &entry.content_hash,
                &entry.api_hash,
                entry.published_at_secs,
            );
            if recomputed != entry.entry_hash {
                return Err(RegistryError::TransparencyLogTampered(format!(
                    "entry_hash mismatch at seq {} (expected {}, got {})",
                    entry.seq, recomputed, entry.entry_hash
                )));
            }

            let files = self.read_verified_archive(&entry.content_hash)?;
            if !files.contains_key("rush.pkg") {
                return Err(RegistryError::CorruptedArchive {
                    expected: entry.content_hash,
                    detail: "missing rush.pkg inside archive".to_string(),
                });
            }
            blobs_verified += 1;
            expected_prev = entry.entry_hash;
            head_hash = Some(entry.entry_hash);
        }

        Ok(TransparencyLogReport {
            entries_verified: entries.len(),
            blobs_verified,
            head_hash,
        })
    }

    #[allow(clippy::result_large_err)]
    fn read_verified_archive(
        &self,
        expected_hash: &ContentHash,
    ) -> Result<BTreeMap<String, Vec<u8>>, RegistryError> {
        let path = self.blob_path(expected_hash);
        let raw = fs::read(&path).map_err(|e| RegistryError::io(&path, &e))?;
        let files = decode_rpkg_archive(&raw).ok_or_else(|| RegistryError::CorruptedArchive {
            expected: *expected_hash,
            detail: format!(
                "invalid RPKG1 archive header or framing at '{}'",
                path.display()
            ),
        })?;
        let actual = hash_source_tree(&files);
        if &actual != expected_hash {
            return Err(RegistryError::CorruptedArchive {
                expected: *expected_hash,
                detail: format!("content hash mismatch: got {actual}"),
            });
        }
        Ok(files)
    }

    #[allow(clippy::result_large_err)]
    fn load_package_entries(&self, pkg: &PackageId) -> Result<Vec<IndexEntry>, RegistryError> {
        let path = self.index_path(pkg);
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(RegistryError::io(&path, &e)),
        };

        let mut by_ver: BTreeMap<Version, IndexEntry> = BTreeMap::new();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let obj = parse_json_object(trimmed)
                .map_err(|e| RegistryError::Parse(format!("line {}: {e}", idx + 1)))?;
            let kind = json_req_str(&obj, "kind")?;
            match kind.as_str() {
                "release" => {
                    let entry = decode_release_object(pkg, &obj)?;
                    by_ver.insert(entry.version.clone(), entry);
                }
                "yank" => {
                    let ver: Version = json_req_str(&obj, "version")?
                        .parse()
                        .map_err(|e| RegistryError::Parse(format!("invalid version: {e}")))?;
                    let reason = json_req_str(&obj, "reason")?;
                    if let Some(entry) = by_ver.get_mut(&ver) {
                        entry.yanked = Some(reason);
                    }
                }
                "advisory" => {
                    let ver: Version = json_req_str(&obj, "version")?
                        .parse()
                        .map_err(|e| RegistryError::Parse(format!("invalid version: {e}")))?;
                    let adv = Advisory {
                        id: json_req_str(&obj, "id")?,
                        severity: json_req_str(&obj, "severity")?,
                        summary: json_req_str(&obj, "summary")?,
                    };
                    if let Some(entry) = by_ver.get_mut(&ver) {
                        entry.advisories.push(adv);
                    }
                }
                other => {
                    return Err(RegistryError::Parse(format!(
                        "unknown sparse index record kind '{other}'"
                    )));
                }
            }
        }
        Ok(by_ver.into_values().collect())
    }
}

impl PackageIndex for SparseRegistry {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        self.load_package_entries(package).unwrap_or_default()
    }
}

impl SourceProvider for SparseRegistry {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        let entries = self.load_package_entries(pkg).ok()?;
        let matched = entries.into_iter().find(|e| &e.version == version)?;
        self.read_verified_archive(&matched.content_hash).ok()
    }
}

fn append_ndjson_line(path: &Path, line: &str) -> Result<(), RegistryError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| RegistryError::io(parent, &e))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| RegistryError::io(path, &e))?;
    writeln!(file, "{line}").map_err(|e| RegistryError::io(path, &e))?;
    Ok(())
}

fn compute_tlog_entry_hash(
    seq: u64,
    prev_hash: &ContentHash,
    package: &PackageId,
    version: &Version,
    content_hash: &ContentHash,
    api_hash: &ContentHash,
    published_at_secs: u64,
) -> ContentHash {
    let payload = format!(
        "{seq}|{prev_hash}|{package}|{version}|{content_hash}|{api_hash}|{published_at_secs}"
    );
    hash_bytes("rush-tlog-v1", payload.as_bytes())
}

// --- Deterministic binary package archive (`RPKG1`) ---

fn encode_rpkg_archive(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let payload_estimate: usize = files.iter().map(|(k, v)| 12 + k.len() + v.len()).sum();
    let mut out = Vec::with_capacity(9 + payload_estimate);
    out.extend_from_slice(b"RPKG1");
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (path, data) in files {
        let path_bytes = path.as_bytes();
        out.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(path_bytes);
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

fn decode_rpkg_archive(raw: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    if raw.len() < 9 || &raw[..5] != b"RPKG1" {
        return None;
    }
    let count = usize::try_from(u32::from_le_bytes(raw[5..9].try_into().ok()?)).ok()?;
    let mut pos = 9usize;
    let mut files = BTreeMap::new();
    for _ in 0..count {
        if pos + 4 > raw.len() {
            return None;
        }
        let path_len =
            usize::try_from(u32::from_le_bytes(raw[pos..pos + 4].try_into().ok()?)).ok()?;
        pos += 4;
        if pos + path_len + 8 > raw.len() {
            return None;
        }
        let path = std::str::from_utf8(&raw[pos..pos + path_len])
            .ok()?
            .to_string();
        pos += path_len;
        let data_len =
            usize::try_from(u64::from_le_bytes(raw[pos..pos + 8].try_into().ok()?)).ok()?;
        pos += 8;
        if pos + data_len > raw.len() {
            return None;
        }
        let data = raw[pos..pos + data_len].to_vec();
        pos += data_len;
        files.insert(path, data);
    }
    if pos != raw.len() {
        return None;
    }
    Some(files)
}

// --- Zero-dep JSON / NDJSON codec ---

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_dep(out: &mut String, dep: &DependencySpec) {
    out.push('{');
    out.push_str("\"package\":");
    push_json_str(out, &dep.package.to_string());
    out.push_str(",\"alias\":");
    push_json_str(out, &dep.alias);
    out.push_str(",\"req\":");
    push_json_str(out, &dep.req.to_string());
    if let Some(git) = &dep.git {
        out.push_str(",\"git\":{\"url\":");
        push_json_str(out, git.url.as_str());
        if let Some(sub) = &git.subdir {
            out.push_str(",\"subdir\":");
            push_json_str(out, sub);
        }
        if let Some(pfx) = &git.tag_prefix {
            out.push_str(",\"tag_prefix\":");
            push_json_str(out, pfx);
        }
        let (kind, val) = match &git.reference {
            GitRef::Version(r) => ("version", r.to_string()),
            GitRef::Tag(t) => ("tag", t.clone()),
            GitRef::Rev(o) => ("rev", o.to_string()),
            GitRef::Channel(c) => ("channel", c.clone()),
        };
        out.push_str(",\"ref_kind\":");
        push_json_str(out, kind);
        out.push_str(",\"ref_val\":");
        push_json_str(out, &val);
        out.push('}');
    }
    out.push('}');
}

fn encode_release_record(entry: &IndexEntry) -> String {
    let mut out = String::new();
    out.push_str("{\"kind\":\"release\",\"package\":");
    push_json_str(&mut out, &entry.package.to_string());
    out.push_str(",\"version\":");
    push_json_str(&mut out, &entry.version.to_string());
    out.push_str(",\"source\":");
    push_json_str(&mut out, &entry.source);
    out.push_str(",\"content_hash\":");
    push_json_str(&mut out, &entry.content_hash.to_string());
    out.push_str(",\"api_hash\":");
    push_json_str(&mut out, &entry.api_hash.to_string());
    out.push_str(&format!(",\"state_epoch\":{}", entry.state_epoch));
    if let Some(lang) = &entry.lang_min {
        out.push_str(",\"lang_min\":");
        push_json_str(&mut out, &lang.to_string());
    }
    out.push_str(&format!(
        ",\"published_at_secs\":{},\"transactional\":{},\"singleton\":{},\"entry\":",
        entry.published_at_secs, entry.transactional, entry.singleton
    ));
    push_json_str(&mut out, &entry.entry);
    out.push_str(",\"capabilities\":[");
    for (idx, cap) in entry.capabilities.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_json_str(&mut out, cap.as_str());
    }
    out.push_str("],\"public_deps\":[");
    for (idx, dep) in entry.public_deps.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_json_dep(&mut out, dep);
    }
    out.push_str("],\"deps\":[");
    for (idx, dep) in entry.deps.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_json_dep(&mut out, dep);
    }
    out.push_str("]}");
    out
}

fn encode_yank_record(version: &Version, reason: &str) -> String {
    let mut out = String::from("{\"kind\":\"yank\",\"version\":");
    push_json_str(&mut out, &version.to_string());
    out.push_str(",\"reason\":");
    push_json_str(&mut out, reason);
    out.push('}');
    out
}

fn encode_advisory_record(version: &Version, adv: &Advisory) -> String {
    let mut out = String::from("{\"kind\":\"advisory\",\"version\":");
    push_json_str(&mut out, &version.to_string());
    out.push_str(",\"id\":");
    push_json_str(&mut out, &adv.id);
    out.push_str(",\"severity\":");
    push_json_str(&mut out, &adv.severity);
    out.push_str(",\"summary\":");
    push_json_str(&mut out, &adv.summary);
    out.push('}');
    out
}

fn encode_tlog_entry(e: &TransparencyLogEntry) -> String {
    let mut out = format!("{{\"seq\":{},\"prev_hash\":", e.seq);
    push_json_str(&mut out, &e.prev_hash.to_string());
    out.push_str(",\"package\":");
    push_json_str(&mut out, &e.package.to_string());
    out.push_str(",\"version\":");
    push_json_str(&mut out, &e.version.to_string());
    out.push_str(",\"content_hash\":");
    push_json_str(&mut out, &e.content_hash.to_string());
    out.push_str(",\"api_hash\":");
    push_json_str(&mut out, &e.api_hash.to_string());
    out.push_str(&format!(
        ",\"published_at_secs\":{},\"entry_hash\":",
        e.published_at_secs
    ));
    push_json_str(&mut out, &e.entry_hash.to_string());
    out.push('}');
    out
}

fn decode_tlog_entry(line: &str, line_no: usize) -> Result<TransparencyLogEntry, RegistryError> {
    let obj = parse_json_object(line)
        .map_err(|e| RegistryError::Parse(format!("transparency log line {line_no}: {e}")))?;
    Ok(TransparencyLogEntry {
        seq: json_req_u64(&obj, "seq")?,
        prev_hash: json_req_str(&obj, "prev_hash")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid prev_hash: {e}")))?,
        package: json_req_str(&obj, "package")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid package: {e}")))?,
        version: json_req_str(&obj, "version")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid version: {e}")))?,
        content_hash: json_req_str(&obj, "content_hash")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid content_hash: {e}")))?,
        api_hash: json_req_str(&obj, "api_hash")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid api_hash: {e}")))?,
        published_at_secs: json_req_u64(&obj, "published_at_secs")?,
        entry_hash: json_req_str(&obj, "entry_hash")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid entry_hash: {e}")))?,
    })
}

fn decode_release_object(
    pkg: &PackageId,
    obj: &BTreeMap<String, JsonVal>,
) -> Result<IndexEntry, RegistryError> {
    let package: PackageId = json_req_str(obj, "package")?
        .parse()
        .map_err(|e| RegistryError::Parse(format!("invalid package id: {e}")))?;
    if &package != pkg {
        return Err(RegistryError::Parse(format!(
            "index file package mismatch: expected {pkg}, got {package}"
        )));
    }
    let version: Version = json_req_str(obj, "version")?
        .parse()
        .map_err(|e| RegistryError::Parse(format!("invalid version: {e}")))?;
    let source = json_req_str(obj, "source")?;
    let content_hash: ContentHash = json_req_str(obj, "content_hash")?
        .parse()
        .map_err(|e| RegistryError::Parse(format!("invalid content_hash: {e}")))?;
    let api_hash: ContentHash = json_req_str(obj, "api_hash")?
        .parse()
        .map_err(|e| RegistryError::Parse(format!("invalid api_hash: {e}")))?;
    let state_epoch = json_req_u64(obj, "state_epoch")? as u32;
    let lang_min = match obj.get("lang_min") {
        Some(JsonVal::Str(s)) => Some(
            s.parse()
                .map_err(|e| RegistryError::Parse(format!("invalid lang_min: {e}")))?,
        ),
        Some(JsonVal::Null) | None => None,
        Some(_) => return Err(RegistryError::Parse("lang_min must be a string".into())),
    };
    let published_at_secs = json_req_u64(obj, "published_at_secs")?;
    let transactional = json_req_bool(obj, "transactional")?;
    let singleton = json_req_bool(obj, "singleton")?;
    let entry = json_req_str(obj, "entry")?;

    let mut capabilities = CapabilitySet::new();
    for item in json_req_array(obj, "capabilities")? {
        let JsonVal::Str(s) = item else {
            return Err(RegistryError::Parse("capability must be a string".into()));
        };
        let cap: Capability = s
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid capability: {e}")))?;
        capabilities.insert(cap);
    }

    let public_deps = decode_deps_array(json_req_array(obj, "public_deps")?, true)?;
    let deps = decode_deps_array(json_req_array(obj, "deps")?, false)?;

    Ok(IndexEntry {
        package,
        version,
        source,
        content_hash,
        api_hash,
        state_epoch,
        lang_min,
        published_at_secs,
        transactional,
        singleton,
        entry,
        capabilities,
        public_deps,
        deps,
        yanked: None,
        advisories: Vec::new(),
    })
}

fn decode_deps_array(
    arr: &[JsonVal],
    is_public: bool,
) -> Result<Vec<DependencySpec>, RegistryError> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let JsonVal::Object(dep_obj) = item else {
            return Err(RegistryError::Parse(
                "dependency entry must be a JSON object".into(),
            ));
        };
        let package: PackageId = json_req_str(dep_obj, "package")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid dep package: {e}")))?;
        let alias = json_req_str(dep_obj, "alias")?;
        let req: VersionReq = json_req_str(dep_obj, "req")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid dep req: {e}")))?;
        let git = match dep_obj.get("git") {
            Some(JsonVal::Object(g)) => {
                let url: GitUrl = json_req_str(g, "url")?
                    .parse()
                    .map_err(|e| RegistryError::Parse(format!("invalid git url: {e}")))?;
                let subdir = match g.get("subdir") {
                    Some(JsonVal::Str(s)) => Some(s.clone()),
                    _ => None,
                };
                let tag_prefix = match g.get("tag_prefix") {
                    Some(JsonVal::Str(s)) => Some(s.clone()),
                    _ => None,
                };
                let ref_kind = json_req_str(g, "ref_kind")?;
                let ref_val = json_req_str(g, "ref_val")?;
                let reference = match ref_kind.as_str() {
                    "version" => GitRef::Version(ref_val.parse().map_err(|e| {
                        RegistryError::Parse(format!("invalid git version req: {e}"))
                    })?),
                    "tag" => GitRef::Tag(ref_val),
                    "rev" => {
                        let oid: GitOid = ref_val
                            .parse()
                            .map_err(|e| RegistryError::Parse(format!("invalid git rev: {e}")))?;
                        GitRef::Rev(oid)
                    }
                    "channel" => GitRef::Channel(ref_val),
                    other => {
                        return Err(RegistryError::Parse(format!(
                            "unknown git ref_kind '{other}'"
                        )));
                    }
                };
                Some(GitDependencySpec {
                    url,
                    subdir,
                    tag_prefix,
                    reference,
                })
            }
            Some(JsonVal::Null) | None => None,
            Some(_) => return Err(RegistryError::Parse("dep git must be an object".into())),
        };
        out.push(DependencySpec {
            alias,
            package,
            req,
            is_public,
            path: None,
            git,
        });
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
}

fn json_req_str(obj: &BTreeMap<String, JsonVal>, key: &str) -> Result<String, RegistryError> {
    match obj.get(key) {
        Some(JsonVal::Str(s)) => Ok(s.clone()),
        _ => Err(RegistryError::Parse(format!(
            "missing or non-string field '{key}'"
        ))),
    }
}

fn json_req_u64(obj: &BTreeMap<String, JsonVal>, key: &str) -> Result<u64, RegistryError> {
    match obj.get(key) {
        Some(JsonVal::Num(n)) => Ok(*n),
        _ => Err(RegistryError::Parse(format!(
            "missing or non-integer field '{key}'"
        ))),
    }
}

fn json_req_bool(obj: &BTreeMap<String, JsonVal>, key: &str) -> Result<bool, RegistryError> {
    match obj.get(key) {
        Some(JsonVal::Bool(b)) => Ok(*b),
        _ => Err(RegistryError::Parse(format!(
            "missing or non-boolean field '{key}'"
        ))),
    }
}

fn json_req_array<'a>(
    obj: &'a BTreeMap<String, JsonVal>,
    key: &str,
) -> Result<&'a [JsonVal], RegistryError> {
    match obj.get(key) {
        Some(JsonVal::Array(a)) => Ok(a.as_slice()),
        _ => Err(RegistryError::Parse(format!(
            "missing or non-array field '{key}'"
        ))),
    }
}

fn parse_json_object(src: &str) -> Result<BTreeMap<String, JsonVal>, String> {
    let mut p = JsonParser {
        bytes: src.as_bytes(),
        pos: 0,
    };
    p.skip_ws();
    let val = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err("trailing characters after JSON object".to_string());
    }
    match val {
        JsonVal::Object(map) => Ok(map),
        _ => Err("expected JSON object".to_string()),
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err("unexpected end of JSON".to_string());
        };
        match b {
            b'"' => Ok(JsonVal::Str(self.parse_string()?)),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b't' => {
                if self.bytes[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(JsonVal::Bool(true))
                } else {
                    Err("invalid boolean literal".to_string())
                }
            }
            b'f' => {
                if self.bytes[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(JsonVal::Bool(false))
                } else {
                    Err("invalid boolean literal".to_string())
                }
            }
            b'n' => {
                if self.bytes[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(JsonVal::Null)
                } else {
                    Err("invalid null literal".to_string())
                }
            }
            b'0'..=b'9' => self.parse_u64(),
            other => Err(format!("unexpected byte '{}' in JSON", other as char)),
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected '\"'".to_string());
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(esc) = self.peek() else {
                    return Err("unterminated escape sequence".to_string());
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err("truncated \\u escape".to_string());
                        }
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .map_err(|_| "invalid UTF-8 in \\u escape".to_string())?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| format!("invalid hex '{hex}' in \\u escape"))?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| format!("invalid Unicode scalar {code}"))?;
                        out.push(ch);
                        self.pos += 4;
                    }
                    other => return Err(format!("unsupported JSON escape '\\{}'", other as char)),
                }
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                let ch = s.chars().next().ok_or("unexpected EOF")?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_u64(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid number".to_string())?;
        let n = s
            .parse::<u64>()
            .map_err(|_| format!("invalid unsigned integer '{s}'"))?;
        Ok(JsonVal::Num(n))
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // `[`
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(arr));
        }
        loop {
            arr.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err("expected ',' or ']' in JSON array".to_string()),
            }
        }
        Ok(JsonVal::Array(arr))
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // `{`
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err("expected ':' after JSON object key".to_string());
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err("expected ',' or '}' in JSON object".to_string()),
            }
        }
        Ok(JsonVal::Object(map))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::bundle::ModuleBundle;
    use crate::core::ApiEpoch;
    use crate::resolver::{ResolveMode, ResolveOptions, resolve};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rush-pkg-reg-test-{name}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn publish_resolve_bundle_yank_advisory_and_semver_enforcement() {
        let tmp = TempDir::new("e2e");
        let reg_dir = tmp.0.join("registry");
        let pkg_dir = tmp.0.join("math");
        fs::create_dir_all(pkg_dir.join("src")).unwrap();

        let reg = SparseRegistry::new(reg_dir);

        fs::write(
            pkg_dir.join("rush.pkg"),
            "[package]\nname = \"@std/math\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn add(a: int, b: int) -> int { return a + b }\n",
        )
        .unwrap();

        let rep1 = reg.publish_dir(&pkg_dir, None, 1_000).unwrap();
        assert_eq!(rep1.version, "1.0.0".parse().unwrap());
        assert_eq!(rep1.log_seq, 0);
        assert!(reg.index_path(&"@std/math".parse().unwrap()).is_file());
        assert!(reg.blob_path(&rep1.content_hash).is_file());

        // Duplicate version rejected.
        assert!(matches!(
            reg.publish_dir(&pkg_dir, None, 1_100).unwrap_err(),
            RegistryError::AlreadyPublished { .. }
        ));

        // Add new exported function (MINOR bump required): 1.0.1 is rejected, 1.1.0 succeeds!
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn add(a: int, b: int) -> int { return a + b }\nexport fn mul(a: int, b: int) -> int { return a * b }\n",
        )
        .unwrap();
        assert!(matches!(
            reg.publish_dir(&pkg_dir, Some("1.0.1".parse().unwrap()), 2_000)
                .unwrap_err(),
            RegistryError::SemverViolation(_)
        ));
        let rep2 = reg
            .publish_dir(&pkg_dir, Some("1.1.0".parse().unwrap()), 2_500)
            .unwrap();
        assert_eq!(rep2.log_seq, 1);

        // Yank 1.0.0 & attach advisory to 1.1.0, verify resolve respects SparseRegistry PackageIndex + SourceProvider.
        let math_id: PackageId = "@std/math".parse().unwrap();
        reg.yank(&math_id, &"1.0.0".parse().unwrap(), "superseded")
            .unwrap();
        let app_manifest = PackageManifest::parse(
            "[package]\nname = \"@app/reg-user\"\nversion = \"1.0.0\"\n[dependencies]\n\"@std/math\" = \"1.0.0\"\n[policy]\ncooldown = \"0s\"\n",
        )
        .unwrap();
        let mut opts = ResolveOptions::from_root(&app_manifest, 50_000, "1.2.0".parse().unwrap());
        opts.mode = ResolveMode::Minimal;
        // 1.0.0 was yanked, so MVS skips it and picks 1.1.0!
        let graph = resolve(&app_manifest, &reg, &opts).unwrap();
        assert_eq!(
            graph.packages[&(math_id.clone(), ApiEpoch::Major(1))].version,
            "1.1.0".parse().unwrap()
        );
        let root_files = BTreeMap::from([("src/lib.r".to_string(), b"import math".to_vec())]);
        let bundle = ModuleBundle::build(&graph, &root_files, &reg).unwrap();
        assert_eq!(bundle.packages.len(), 2);

        reg.add_advisory(
            &math_id,
            &"1.1.0".parse().unwrap(),
            &Advisory {
                id: "RUSH-SA-1".to_string(),
                severity: "high".to_string(),
                summary: "test advisory".to_string(),
            },
        )
        .unwrap();
        assert!(resolve(&app_manifest, &reg, &opts).is_err());

        let verified = reg.verify_transparency_log().unwrap();
        assert_eq!(verified.entries_verified, 2);
        assert_eq!(verified.blobs_verified, 2);
        assert_eq!(verified.head_hash, Some(rep2.entry_hash));
    }

    #[test]
    fn transparency_log_detects_chain_and_blob_tampering() {
        let tmp = TempDir::new("tamper");
        let reg = SparseRegistry::new(tmp.0.join("reg"));
        let pkg_dir = tmp.0.join("lib");
        fs::create_dir_all(pkg_dir.join("src")).unwrap();
        fs::write(
            pkg_dir.join("rush.pkg"),
            "[package]\nname = \"@std/lib\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn f() -> int { return 1i }\n",
        )
        .unwrap();

        let rep = reg.publish_dir(&pkg_dir, None, 1_000).unwrap();
        assert!(reg.verify_transparency_log().is_ok());

        // Tamper with blob content -> CorruptedArchive.
        let blob = reg.blob_path(&rep.content_hash);
        let mut raw = fs::read(&blob).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        fs::write(&blob, raw).unwrap();
        assert!(matches!(
            reg.verify_transparency_log().unwrap_err(),
            RegistryError::CorruptedArchive { .. }
        ));

        // Re-publish fresh registry & tamper with transparency.ndjson -> TransparencyLogTampered.
        let reg2 = SparseRegistry::new(tmp.0.join("reg2"));
        reg2.publish_dir(&pkg_dir, None, 1_000).unwrap();
        let tlog_path = reg2.transparency_log_path();
        let tampered_line = fs::read_to_string(&tlog_path)
            .unwrap()
            .replace("\"published_at_secs\":1000", "\"published_at_secs\":1001");
        fs::write(&tlog_path, tampered_line).unwrap();
        assert!(matches!(
            reg2.verify_transparency_log().unwrap_err(),
            RegistryError::TransparencyLogTampered(_)
        ));
    }
}
