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
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::api::{
    ApiLeakError, SemverCheckError, check_private_dependency_leaks, diff_api, verify_version_bump,
};
use crate::bundle::SourceProvider;
use crate::core::{Capability, CapabilitySet, PackageId, Version, VersionReq};
use crate::git::{GitDependencySpec, GitOid, GitRef, GitUrl};
use crate::hash::{ContentHash, hash_bytes, hash_source_tree};
use crate::manifest::{DependencySpec, ManifestError, PackageManifest, ParseError, RegistryConfig};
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
    /// Remote HTTP sparse registry request failed or returned an unexpected status.
    Http {
        /// Request URL.
        url: String,
        /// Optional HTTP status code.
        status: Option<u16>,
        /// Error detail.
        message: String,
    },
    /// Registry rejected publish or authentication credentials (HTTP 401/403).
    Unauthorized {
        /// Request URL.
        url: String,
        /// HTTP 401 or 403 status code.
        status: u16,
        /// Error detail.
        message: String,
    },
    /// Registry endpoint URL or specification was invalid or unsafe.
    InvalidUrl(String),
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
            Self::Http {
                url,
                status,
                message,
            } => match status {
                Some(code) => write!(f, "HTTP {code} fetching '{url}': {message}"),
                None => write!(f, "HTTP error fetching '{url}': {message}"),
            },
            Self::Unauthorized {
                url,
                status,
                message,
            } => write!(f, "unauthorized (HTTP {status}) at '{url}': {message}"),
            Self::InvalidUrl(msg) => write!(f, "invalid registry endpoint: {msg}"),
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
        let source_hint = format!("sparse+{}#", self.root.display());
        self.publish_files_with_source(files, version_override, published_at_secs, &source_hint)
    }

    /// Validates and commits an uploaded `RPKG1` archive into the sparse index, blob store,
    /// and append-only Transparency Log (server-side receiver for remote HTTP publish).
    #[allow(clippy::result_large_err)]
    pub fn accept_rpkg_publish(
        &self,
        rpkg_bytes: &[u8],
        expected_content_hash: Option<&ContentHash>,
        version_override: Option<Version>,
        published_at_secs: u64,
    ) -> Result<PublishReport, RegistryError> {
        let files = match expected_content_hash {
            Some(expected) => decode_rpkg_verified(expected, rpkg_bytes, "http-publish")?,
            None => decode_rpkg_entries(rpkg_bytes, "http-publish")?,
        };
        let source_hint = format!("sparse+{}#", self.root.display());
        self.publish_files_with_source(files, version_override, published_at_secs, &source_hint)
    }

    /// Validates, SemVer-checks, archives, indexes, and transparency-logs an in-memory file tree.
    #[allow(clippy::result_large_err)]
    pub fn publish_files(
        &self,
        files: BTreeMap<String, Vec<u8>>,
        version_override: Option<Version>,
        published_at_secs: u64,
    ) -> Result<PublishReport, RegistryError> {
        let source_hint = format!("sparse+{}#", self.root.display());
        self.publish_files_with_source(files, version_override, published_at_secs, &source_hint)
    }

    #[allow(clippy::result_large_err)]
    fn publish_files_with_source(
        &self,
        files: BTreeMap<String, Vec<u8>>,
        version_override: Option<Version>,
        published_at_secs: u64,
        source_prefix: &str,
    ) -> Result<PublishReport, RegistryError> {
        let mut manifest = parse_manifest_from_pkg_files(&files, "package directory")?;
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
            let prev_manifest =
                parse_manifest_from_pkg_files(&prev_files, "previous release archive")?;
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

        let source = format!("{source_prefix}{}", manifest.name);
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
        decode_tlog_ndjson(&raw)
    }

    /// Verifies the full Transparency Log hash chain and the Merkle integrity of all referenced `.rpkg` blobs.
    #[allow(clippy::result_large_err)]
    pub fn verify_transparency_log(&self) -> Result<TransparencyLogReport, RegistryError> {
        let entries = self.read_transparency_log()?;
        verify_tlog_entries(&entries, |hash| self.read_verified_archive(hash))
    }

    #[allow(clippy::result_large_err)]
    fn read_verified_archive(
        &self,
        expected_hash: &ContentHash,
    ) -> Result<BTreeMap<String, Vec<u8>>, RegistryError> {
        let path = self.blob_path(expected_hash);
        let raw = fs::read(&path).map_err(|e| RegistryError::io(&path, &e))?;
        decode_rpkg_verified(expected_hash, &raw, &path.display().to_string())
    }

    #[allow(clippy::result_large_err)]
    fn load_package_entries(&self, pkg: &PackageId) -> Result<Vec<IndexEntry>, RegistryError> {
        let path = self.index_path(pkg);
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(RegistryError::io(&path, &e)),
        };
        decode_index_ndjson(pkg, &raw)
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

/// Cache outcome of a conditional sparse HTTP fetch (`If-None-Match` / `ETag`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpCacheStatus {
    /// Server returned `200 OK` with fresh data (written to local cache).
    Fetched,
    /// Server returned `304 Not Modified`; response served from local verified cache.
    NotModified,
    /// Server returned `404 Not Found`.
    NotFound,
}

/// HTTP/HTTPS sparse registry client with `ETag`/`If-None-Match` caching and content verification.
///
/// Uses `std::net::TcpStream` HTTP/1.1 directly for `http://` URLs and `curl` for `https://` URLs.
#[derive(Clone, Debug)]
pub struct HttpSparseRegistry {
    base_url: String,
    cache_root: PathBuf,
    version_hashes: Arc<Mutex<BTreeMap<(PackageId, Version), ContentHash>>>,
    last_error: Arc<Mutex<Option<RegistryError>>>,
}

impl HttpSparseRegistry {
    /// Creates an HTTP/HTTPS sparse registry client storing cached indexes/blobs under `cache_dir`.
    #[allow(clippy::result_large_err)]
    pub fn new(
        base_url: impl Into<String>,
        cache_dir: impl Into<PathBuf>,
    ) -> Result<Self, RegistryError> {
        let raw = base_url.into();
        let trimmed = raw.trim().trim_end_matches('/');
        validate_http_url(trimmed)?;
        let url_key_bytes = hash_bytes("rush-reg-url", trimmed.as_bytes()).to_hex_bytes();
        let url_key = std::str::from_utf8(&url_key_bytes).expect("ASCII hex");
        let cache_root = cache_dir.into().join(format!("reg-{}", &url_key[..16]));
        Ok(Self {
            base_url: trimmed.to_string(),
            cache_root,
            version_hashes: Arc::new(Mutex::new(BTreeMap::new())),
            last_error: Arc::new(Mutex::new(None)),
        })
    }

    fn record_error(&self, err: RegistryError) {
        *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
    }

    fn record_version_hashes(&self, pkg: &PackageId, entries: &[IndexEntry]) {
        let mut cache = self
            .version_hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for entry in entries {
            cache.insert((pkg.clone(), entry.version.clone()), entry.content_hash);
        }
    }

    /// Takes and clears the most recent background HTTP/parse error recorded during
    /// [`PackageIndex`] or [`SourceProvider`] calls.
    pub fn take_last_error(&self) -> Option<RegistryError> {
        self.last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Returns the normalized base URL (without trailing slash).
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the local cache root directory used for `ETag` and `.rpkg` blob caching.
    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    fn cached_index_paths(&self, pkg: &PackageId) -> (PathBuf, PathBuf) {
        let ndjson = self
            .cache_root
            .join("index")
            .join("v1")
            .join(pkg.scope())
            .join(format!("{}.ndjson", pkg.name()));
        let etag = ndjson.with_extension("ndjson.etag");
        (ndjson, etag)
    }

    fn cached_tlog_paths(&self) -> (PathBuf, PathBuf) {
        let ndjson = self.cache_root.join("log").join("transparency.ndjson");
        let etag = self.cache_root.join("log").join("transparency.ndjson.etag");
        (ndjson, etag)
    }

    fn cached_blob_path(&self, hash: &ContentHash) -> PathBuf {
        let hex_bytes = hash.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.cache_root
            .join("blobs")
            .join("sha256")
            .join(&hex[..2])
            .join(format!("{hex}.rpkg"))
    }

    #[allow(clippy::result_large_err)]
    fn fetch_ndjson_with_etag(
        &self,
        rel_url: &str,
        data_path: &Path,
        etag_path: &Path,
    ) -> Result<(Option<String>, HttpCacheStatus), RegistryError> {
        let url = format!("{}/{rel_url}", self.base_url);
        let cached_body = fs::read_to_string(data_path).ok();
        let cached_etag = if cached_body.is_some() {
            fs::read_to_string(etag_path)
                .ok()
                .and_then(|s| sanitize_etag(&s))
        } else {
            None
        };

        let resp = http_get(&url, cached_etag.as_deref())?;
        match resp.status {
            304 => {
                let raw = cached_body.ok_or_else(|| RegistryError::Http {
                    url: url.clone(),
                    status: Some(304),
                    message: "server returned 304 Not Modified without local cache body"
                        .to_string(),
                })?;
                Ok((Some(raw), HttpCacheStatus::NotModified))
            }
            200 => {
                let raw = String::from_utf8(resp.body).map_err(|_| {
                    RegistryError::Parse(format!("non-UTF-8 NDJSON response from '{url}'"))
                })?;
                write_cached_atomic(data_path, raw.as_bytes())?;
                if let Some(etag) = resp.etag {
                    write_cached_atomic(etag_path, etag.as_bytes())?;
                }
                Ok((Some(raw), HttpCacheStatus::Fetched))
            }
            404 => Ok((None, HttpCacheStatus::NotFound)),
            code => Err(RegistryError::Http {
                url,
                status: Some(code),
                message: format!("unexpected HTTP status {code}"),
            }),
        }
    }

    /// Fetches `index/v1/<scope>/<name>.ndjson` using conditional `If-None-Match` (`ETag`) caching.
    #[allow(clippy::result_large_err)]
    pub fn fetch_package_entries(
        &self,
        pkg: &PackageId,
    ) -> Result<(Vec<IndexEntry>, HttpCacheStatus), RegistryError> {
        let rel = format!("index/v1/{}/{}.ndjson", pkg.scope(), pkg.name());
        let (data_path, etag_path) = self.cached_index_paths(pkg);
        let (raw_opt, status) = self.fetch_ndjson_with_etag(&rel, &data_path, &etag_path)?;
        let Some(raw) = raw_opt else {
            return Ok((Vec::new(), status));
        };
        let entries = decode_index_ndjson(pkg, &raw)?;
        self.record_version_hashes(pkg, &entries);
        Ok((entries, status))
    }

    /// Fetches and verifies an immutable `.rpkg` archive from local cache or HTTP.
    ///
    /// Corrupted or tampered network payloads fail Merkle verification and are never cached.
    #[allow(clippy::result_large_err)]
    pub fn fetch_verified_archive(
        &self,
        expected_hash: &ContentHash,
    ) -> Result<BTreeMap<String, Vec<u8>>, RegistryError> {
        let cache_path = self.cached_blob_path(expected_hash);
        if let Ok(cached_raw) = fs::read(&cache_path)
            && let Ok(files) = decode_rpkg_verified(
                expected_hash,
                &cached_raw,
                &cache_path.display().to_string(),
            )
        {
            return Ok(files);
        }

        let hex_bytes = expected_hash.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        let url = format!("{}/blobs/sha256/{}/{}.rpkg", self.base_url, &hex[..2], hex);
        let resp = http_get(&url, None)?;
        if resp.status != 200 {
            return Err(RegistryError::Http {
                url,
                status: Some(resp.status),
                message: format!("failed to fetch blob (HTTP {})", resp.status),
            });
        }
        let files = decode_rpkg_verified(expected_hash, &resp.body, &url)?;
        write_cached_atomic(&cache_path, &resp.body)?;
        Ok(files)
    }

    /// Fetches `log/transparency.ndjson` and verifies the full hash chain and all referenced `.rpkg` blobs.
    #[allow(clippy::result_large_err)]
    pub fn verify_transparency_log(&self) -> Result<TransparencyLogReport, RegistryError> {
        let (data_path, etag_path) = self.cached_tlog_paths();
        let (raw_opt, _status) =
            self.fetch_ndjson_with_etag("log/transparency.ndjson", &data_path, &etag_path)?;
        let entries = match raw_opt {
            Some(raw) => decode_tlog_ndjson(&raw)?,
            None => Vec::new(),
        };
        verify_tlog_entries(&entries, |hash| self.fetch_verified_archive(hash))
    }

    /// Validates, SemVer-checks, archives as `RPKG1`, and publishes a package directory
    /// to `<base_url>/api/v1/publish` with optional Bearer authentication.
    #[allow(clippy::result_large_err)]
    pub fn publish_dir(
        &self,
        pkg_dir: &Path,
        version_override: Option<Version>,
        published_at_secs: u64,
        auth_token: Option<&str>,
    ) -> Result<PublishReport, RegistryError> {
        let files = read_dir_tree(pkg_dir)?;
        let mut manifest = parse_manifest_from_pkg_files(&files, "package directory")?;
        if let Some(ver) = version_override {
            manifest.version = ver;
            manifest.version_explicit = true;
        } else if !manifest.version_explicit {
            return Err(RegistryError::MissingVersion(manifest.name));
        }
        manifest.validate(false).map_err(RegistryError::Manifest)?;

        let (existing, _) = self.fetch_package_entries(&manifest.name)?;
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
            let prev_files = self.fetch_verified_archive(&prev.content_hash)?;
            let prev_manifest =
                parse_manifest_from_pkg_files(&prev_files, "previous release archive")?;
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
        let archive = encode_rpkg_archive(&files);
        let url = format!("{}/api/v1/publish", self.base_url);
        let headers = [
            ("X-Rush-Package", manifest.name.to_string()),
            ("X-Rush-Version", manifest.version.to_string()),
            ("X-Rush-Content-Hash", content_hash.to_string()),
            ("X-Rush-Api-Hash", api_hash.to_string()),
            ("X-Rush-Published-At", published_at_secs.to_string()),
        ];
        let resp = http_post_bytes(&url, &archive, &headers, auth_token)?;
        match resp.status {
            200 | 201 => {
                let raw = String::from_utf8(resp.body).map_err(|_| RegistryError::Http {
                    url: url.clone(),
                    status: Some(resp.status),
                    message: "publish response body is not UTF-8 JSON".to_string(),
                })?;
                let rep = decode_publish_report_json(&raw)?;
                if rep.package != manifest.name
                    || rep.version != manifest.version
                    || rep.content_hash != content_hash
                    || rep.api_hash != api_hash
                {
                    return Err(RegistryError::Http {
                        url,
                        status: Some(resp.status),
                        message: format!(
                            "server publish receipt mismatch for {}@{}",
                            manifest.name, manifest.version
                        ),
                    });
                }
                self.version_hashes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert((rep.package.clone(), rep.version.clone()), rep.content_hash);
                let _ = write_cached_atomic(&self.cached_blob_path(&rep.content_hash), &archive);
                Ok(rep)
            }
            401 | 403 => {
                let msg = String::from_utf8_lossy(&resp.body).trim().to_string();
                Err(RegistryError::Unauthorized {
                    url,
                    status: resp.status,
                    message: if msg.is_empty() {
                        "missing or invalid registry token".to_string()
                    } else {
                        msg
                    },
                })
            }
            409 => Err(RegistryError::AlreadyPublished {
                package: manifest.name,
                version: manifest.version,
            }),
            code => {
                let msg = String::from_utf8_lossy(&resp.body).trim().to_string();
                Err(RegistryError::Http {
                    url,
                    status: Some(code),
                    message: if msg.is_empty() {
                        format!("publish failed with HTTP {code}")
                    } else {
                        msg
                    },
                })
            }
        }
    }
}

impl PackageIndex for HttpSparseRegistry {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        match self.fetch_package_entries(package) {
            Ok((entries, _)) => entries,
            Err(err) => {
                self.record_error(err);
                Vec::new()
            }
        }
    }
}

impl SourceProvider for HttpSparseRegistry {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        let cached_hash = self
            .version_hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(pkg.clone(), version.clone()))
            .copied();
        let hash = match cached_hash {
            Some(h) => h,
            None => match self.fetch_package_entries(pkg) {
                Ok((entries, _)) => entries
                    .into_iter()
                    .find(|e| &e.version == version)
                    .map(|e| e.content_hash)?,
                Err(err) => {
                    self.record_error(err);
                    return None;
                }
            },
        };
        match self.fetch_verified_archive(&hash) {
            Ok(files) => Some(files),
            Err(err) => {
                self.record_error(err);
                None
            }
        }
    }
}

/// Unified sparse registry endpoint backed either by a local directory or an HTTP(S) sparse server.
#[derive(Clone, Debug)]
pub enum RegistryEndpoint {
    /// Local filesystem directory (`SparseRegistry`).
    Local(SparseRegistry),
    /// Remote HTTP or HTTPS sparse server (`HttpSparseRegistry`).
    Http(HttpSparseRegistry),
}

impl RegistryEndpoint {
    /// Parses a registry endpoint string (`http://...`, `https://...`, `file://...`, or local path).
    #[allow(clippy::result_large_err)]
    pub fn parse(spec: &str, cache_dir: impl Into<PathBuf>) -> Result<Self, RegistryError> {
        let trimmed = spec.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('-')
            || trimmed
                .chars()
                .any(|c| c.is_control() || c.is_ascii_whitespace())
        {
            return Err(RegistryError::InvalidUrl(format!(
                "unsafe or empty registry endpoint '{spec}'"
            )));
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            Ok(Self::Http(HttpSparseRegistry::new(trimmed, cache_dir)?))
        } else if let Some(path) = trimmed.strip_prefix("file://") {
            if path.is_empty() {
                return Err(RegistryError::InvalidUrl(format!(
                    "empty file:// registry path in '{spec}'"
                )));
            }
            Ok(Self::Local(SparseRegistry::new(PathBuf::from(path))))
        } else {
            Ok(Self::Local(SparseRegistry::new(PathBuf::from(trimmed))))
        }
    }

    /// Verifies the endpoint's Transparency Log and every referenced `.rpkg` archive.
    #[allow(clippy::result_large_err)]
    pub fn verify_transparency_log(&self) -> Result<TransparencyLogReport, RegistryError> {
        match self {
            Self::Local(reg) => reg.verify_transparency_log(),
            Self::Http(reg) => reg.verify_transparency_log(),
        }
    }

    /// Publishes a package directory to this registry endpoint (locally or via HTTP(S) `POST`).
    #[allow(clippy::result_large_err)]
    pub fn publish_dir(
        &self,
        pkg_dir: &Path,
        version_override: Option<Version>,
        published_at_secs: u64,
        auth_token: Option<&str>,
    ) -> Result<PublishReport, RegistryError> {
        match self {
            Self::Local(reg) => reg.publish_dir(pkg_dir, version_override, published_at_secs),
            Self::Http(reg) => {
                reg.publish_dir(pkg_dir, version_override, published_at_secs, auth_token)
            }
        }
    }

    /// Takes and clears the most recent background HTTP/parse error recorded on this endpoint.
    pub fn take_last_error(&self) -> Option<RegistryError> {
        match self {
            Self::Local(_) => None,
            Self::Http(reg) => reg.take_last_error(),
        }
    }
}

impl PackageIndex for RegistryEndpoint {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        match self {
            Self::Local(reg) => reg.versions(package),
            Self::Http(reg) => reg.versions(package),
        }
    }
}

impl SourceProvider for RegistryEndpoint {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        match self {
            Self::Local(reg) => reg.load_package_files(pkg, version),
            Self::Http(reg) => reg.load_package_files(pkg, version),
        }
    }
}

/// Strict per-scope registry router (`[registries]`), preventing dependency-confusion fallback.
///
/// Packages whose `@scope` has a configured entry in `scoped` are resolved **exclusively**
/// against that scoped endpoint and NEVER fall back to `default`.
#[derive(Clone, Debug, Default)]
pub struct ScopedRegistryRouter {
    default: Option<RegistryEndpoint>,
    scoped: BTreeMap<String, RegistryEndpoint>,
}

impl ScopedRegistryRouter {
    /// Creates a new router with an optional `default` fallback endpoint.
    pub fn new(default: Option<RegistryEndpoint>) -> Self {
        Self {
            default,
            scoped: BTreeMap::new(),
        }
    }

    /// Registers a strict routing override for `scope` (with or without leading `@`).
    pub fn add_scope(&mut self, scope: impl Into<String>, endpoint: RegistryEndpoint) {
        let raw = scope.into();
        let normalized = raw.strip_prefix('@').unwrap_or(raw.as_str()).to_string();
        self.scoped.insert(normalized, endpoint);
    }

    /// Builds a [`ScopedRegistryRouter`] from parsed `[registries]` manifest configuration.
    #[allow(clippy::result_large_err)]
    pub fn from_config(cfg: &RegistryConfig, cache_dir: &Path) -> Result<Self, RegistryError> {
        let default = match &cfg.default {
            Some(spec) => Some(RegistryEndpoint::parse(spec, cache_dir)?),
            None => None,
        };
        let mut router = Self::new(default);
        for (scope, spec) in &cfg.scoped {
            let ep = RegistryEndpoint::parse(spec, cache_dir)?;
            router.add_scope(scope.clone(), ep);
        }
        Ok(router)
    }

    /// Returns the strict target endpoint for `pkg` (scoped override without fallback, or `default`).
    pub fn route_for(&self, pkg: &PackageId) -> Option<&RegistryEndpoint> {
        if let Some(ep) = self.scoped.get(pkg.scope()) {
            Some(ep)
        } else {
            self.default.as_ref()
        }
    }

    /// Takes and clears the first recorded background HTTP/parse error across configured endpoints.
    pub fn take_last_error(&self) -> Option<RegistryError> {
        let mut first = self
            .default
            .as_ref()
            .and_then(RegistryEndpoint::take_last_error);
        for ep in self.scoped.values() {
            if let Some(err) = ep.take_last_error()
                && first.is_none()
            {
                first = Some(err);
            }
        }
        first
    }
}

impl PackageIndex for ScopedRegistryRouter {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        self.route_for(package)
            .map(|ep| ep.versions(package))
            .unwrap_or_default()
    }
}

impl SourceProvider for ScopedRegistryRouter {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        self.route_for(pkg)?.load_package_files(pkg, version)
    }
}

#[allow(clippy::result_large_err)]
fn write_cached_atomic(path: &Path, bytes: &[u8]) -> Result<(), RegistryError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| RegistryError::io(parent, &e))?;
    }
    write_atomic_file(path, bytes).map_err(|e| RegistryError::io(path, &e))
}

#[allow(clippy::result_large_err)]
fn parse_manifest_from_pkg_files(
    files: &BTreeMap<String, Vec<u8>>,
    origin: &str,
) -> Result<PackageManifest, RegistryError> {
    let (file_name, raw) = if let Some(b) = files.get("rush.pkg") {
        ("rush.pkg", b)
    } else if let Some(b) = files.get("Rush.toml") {
        ("Rush.toml", b)
    } else {
        return Err(RegistryError::Parse(format!(
            "{origin} missing valid UTF-8 rush.pkg or Rush.toml"
        )));
    };
    let manifest_str = std::str::from_utf8(raw)
        .map_err(|_| RegistryError::Parse(format!("{origin} contains non-UTF-8 {file_name}")))?;
    PackageManifest::parse_manifest_file(file_name, manifest_str).map_err(RegistryError::from)
}

#[allow(clippy::result_large_err)]
fn decode_rpkg_entries(
    raw: &[u8],
    origin: &str,
) -> Result<BTreeMap<String, Vec<u8>>, RegistryError> {
    decode_rpkg_archive(raw).ok_or_else(|| {
        RegistryError::Parse(format!(
            "invalid RPKG1 archive header or framing at '{origin}'"
        ))
    })
}

#[allow(clippy::result_large_err)]
fn decode_rpkg_verified(
    expected_hash: &ContentHash,
    raw: &[u8],
    origin: &str,
) -> Result<BTreeMap<String, Vec<u8>>, RegistryError> {
    let files = decode_rpkg_archive(raw).ok_or_else(|| RegistryError::CorruptedArchive {
        expected: *expected_hash,
        detail: format!("invalid RPKG1 archive header or framing at '{origin}'"),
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
fn decode_tlog_ndjson(raw: &str) -> Result<Vec<TransparencyLogEntry>, RegistryError> {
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

#[allow(clippy::result_large_err)]
fn verify_tlog_entries<F>(
    entries: &[TransparencyLogEntry],
    mut load_blob: F,
) -> Result<TransparencyLogReport, RegistryError>
where
    F: FnMut(&ContentHash) -> Result<BTreeMap<String, Vec<u8>>, RegistryError>,
{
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

        let files = load_blob(&entry.content_hash)?;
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
fn decode_index_ndjson(pkg: &PackageId, raw: &str) -> Result<Vec<IndexEntry>, RegistryError> {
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

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    etag: Option<String>,
    body: Vec<u8>,
}

#[allow(clippy::result_large_err)]
fn validate_http_url(url: &str) -> Result<(), RegistryError> {
    if url.is_empty()
        || url.starts_with('-')
        || url
            .chars()
            .any(|c| c.is_control() || c.is_ascii_whitespace())
    {
        return Err(RegistryError::InvalidUrl(format!(
            "invalid registry URL '{url}'"
        )));
    }
    if url.starts_with("http://") {
        let _ = parse_http_host_and_path(url)?;
        Ok(())
    } else if let Some(rest) = url.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty() {
            return Err(RegistryError::InvalidUrl(format!(
                "missing host in registry URL '{url}'"
            )));
        }
        Ok(())
    } else {
        Err(RegistryError::InvalidUrl(format!(
            "registry URL '{url}' must start with http:// or https://"
        )))
    }
}

#[allow(clippy::result_large_err)]
fn parse_http_host_and_path(url: &str) -> Result<(String, String, String), RegistryError> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| RegistryError::InvalidUrl(format!("expected http:// URL, got '{url}'")))?;
    let (authority, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(RegistryError::InvalidUrl(format!(
            "missing host in URL '{url}'"
        )));
    }
    let connect_addr = if authority.starts_with('[') {
        if authority.contains("]:") {
            authority.to_string()
        } else {
            format!("{authority}:80")
        }
    } else if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let req_path = if path_part.is_empty() {
        "/".to_string()
    } else {
        path_part.to_string()
    };
    Ok((connect_addr, authority.to_string(), req_path))
}

#[allow(clippy::result_large_err)]
fn http_get(url: &str, if_none_match: Option<&str>) -> Result<HttpResponse, RegistryError> {
    if url.starts_with("http://") {
        http_get_plain(url, if_none_match)
    } else if url.starts_with("https://") {
        http_get_curl(url, if_none_match)
    } else {
        Err(RegistryError::InvalidUrl(format!(
            "unsupported URL scheme '{url}'"
        )))
    }
}

const MAX_HTTP_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ETAG_BYTES: usize = 256;
const MAX_AUTH_TOKEN_BYTES: usize = 4096;

fn sanitize_header_value(raw: &str, max_len: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return None;
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(trimmed.to_string())
}

fn sanitize_etag(raw: &str) -> Option<String> {
    sanitize_header_value(raw, MAX_ETAG_BYTES)
}

#[allow(clippy::result_large_err)]
fn send_http_plain_request(
    url: &str,
    req_bytes: &[u8],
    timeout_secs: u64,
) -> Result<HttpResponse, RegistryError> {
    let (connect_addr, _host, _path) = parse_http_host_and_path(url)?;
    let mut stream = TcpStream::connect(&connect_addr).map_err(|e| RegistryError::Http {
        url: url.to_string(),
        status: None,
        message: e.to_string(),
    })?;
    let timeout = Some(Duration::from_secs(timeout_secs));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    stream
        .write_all(req_bytes)
        .map_err(|e| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: e.to_string(),
        })?;
    let mut raw = Vec::new();
    stream
        .take((MAX_HTTP_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: e.to_string(),
        })?;
    if raw.len() > MAX_HTTP_RESPONSE_BYTES {
        return Err(RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: format!("HTTP response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"),
        });
    }
    parse_http_response(&raw, url)
}

#[allow(clippy::result_large_err)]
fn http_get_plain(url: &str, if_none_match: Option<&str>) -> Result<HttpResponse, RegistryError> {
    let (_connect_addr, host_header, req_path) = parse_http_host_and_path(url)?;
    let mut req = format!(
        "GET {req_path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: rush-pkg/0.2\r\n"
    );
    if let Some(etag) = if_none_match.and_then(sanitize_etag) {
        req.push_str(&format!("If-None-Match: {etag}\r\n"));
    }
    req.push_str("\r\n");
    send_http_plain_request(url, req.as_bytes(), 15)
}

#[allow(clippy::result_large_err)]
fn http_post_bytes(
    url: &str,
    body: &[u8],
    extra_headers: &[(&str, String)],
    auth_token: Option<&str>,
) -> Result<HttpResponse, RegistryError> {
    if url.starts_with("http://") {
        http_post_plain(url, body, extra_headers, auth_token)
    } else if url.starts_with("https://") {
        http_post_curl(url, body, extra_headers, auth_token)
    } else {
        Err(RegistryError::InvalidUrl(format!(
            "unsupported URL scheme '{url}'"
        )))
    }
}

#[allow(clippy::result_large_err)]
fn prepare_auth_token(
    url: &str,
    auth_token: Option<&str>,
) -> Result<Option<String>, RegistryError> {
    match auth_token {
        None => Ok(None),
        Some(raw) => match sanitize_header_value(raw, MAX_AUTH_TOKEN_BYTES) {
            Some(tok) => Ok(Some(tok)),
            None => Err(RegistryError::Unauthorized {
                url: url.to_string(),
                status: 401,
                message: "invalid or oversized registry auth token".to_string(),
            }),
        },
    }
}

#[allow(clippy::result_large_err)]
fn http_post_plain(
    url: &str,
    body: &[u8],
    extra_headers: &[(&str, String)],
    auth_token: Option<&str>,
) -> Result<HttpResponse, RegistryError> {
    let (_connect_addr, host_header, req_path) = parse_http_host_and_path(url)?;
    let token = prepare_auth_token(url, auth_token)?;
    let mut head = format!(
        "POST {req_path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: rush-pkg/0.2\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(tok) = token {
        head.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    for (k, v) in extra_headers {
        if let Some(clean_v) = sanitize_header_value(v, MAX_AUTH_TOKEN_BYTES) {
            head.push_str(&format!("{k}: {clean_v}\r\n"));
        }
    }
    head.push_str("\r\n");

    let mut req = Vec::with_capacity(head.len() + body.len());
    req.extend_from_slice(head.as_bytes());
    req.extend_from_slice(body);
    send_http_plain_request(url, &req, 30)
}

#[allow(clippy::result_large_err)]
fn http_post_curl(
    url: &str,
    body: &[u8],
    extra_headers: &[(&str, String)],
    auth_token: Option<&str>,
) -> Result<HttpResponse, RegistryError> {
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU64, Ordering};

    static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(0);
    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    validate_http_url(url)?;
    let token = prepare_auth_token(url, auth_token)?;

    let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path =
        std::env::temp_dir().join(format!("rush_pkg_upload_{}_{seq}.rpkg", std::process::id()));
    let _guard = TempFileGuard(tmp_path.clone());
    fs::write(&tmp_path, body).map_err(|e| RegistryError::io(&tmp_path, &e))?;

    let mut cfg = String::from("header = \"Content-Type: application/octet-stream\"\n");
    if let Some(tok) = token {
        let escaped = tok.replace('\\', "\\\\").replace('"', "\\\"");
        cfg.push_str(&format!("header = \"Authorization: Bearer {escaped}\"\n"));
    }
    for (k, v) in extra_headers {
        if let Some(clean_v) = sanitize_header_value(v, MAX_AUTH_TOKEN_BYTES) {
            let escaped = clean_v.replace('\\', "\\\\").replace('"', "\\\"");
            cfg.push_str(&format!("header = \"{k}: {escaped}\"\n"));
        }
    }

    let mut child = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "60",
            "-i",
            "-X",
            "POST",
            "--config",
            "-",
            "--data-binary",
        ])
        .arg(format!("@{}", tmp_path.display()))
        .args(["--", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: format!("failed to invoke curl: {e}"),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(cfg.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| RegistryError::Http {
        url: url.to_string(),
        status: None,
        message: format!("curl upload wait failed: {e}"),
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: if stderr.is_empty() {
                format!("curl exited with status {}", out.status)
            } else {
                stderr
            },
        });
    }
    parse_http_response(&out.stdout, url)
}

#[allow(clippy::result_large_err)]
fn http_get_curl(url: &str, if_none_match: Option<&str>) -> Result<HttpResponse, RegistryError> {
    validate_http_url(url)?;
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "30", "-i"]);
    if let Some(etag) = if_none_match.and_then(sanitize_etag) {
        cmd.args(["-H", &format!("If-None-Match: {etag}")]);
    }
    cmd.args(["--", url]);
    let out = cmd.output().map_err(|e| RegistryError::Http {
        url: url.to_string(),
        status: None,
        message: format!("failed to invoke curl: {e}"),
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: if stderr.is_empty() {
                format!("curl exited with status {}", out.status)
            } else {
                stderr
            },
        });
    }
    parse_http_response(&out.stdout, url)
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        if buf[i..].starts_with(b"\r\n\r\n") {
            return Some((i, 4));
        }
        if buf[i..].starts_with(b"\n\n") {
            return Some((i, 2));
        }
    }
    None
}

#[allow(clippy::result_large_err)]
fn parse_http_response(raw: &[u8], url: &str) -> Result<HttpResponse, RegistryError> {
    let mut offset = 0usize;
    loop {
        let slice = &raw[offset..];
        let (hdr_end, sep_len) = find_header_end(slice).ok_or_else(|| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: "malformed HTTP response (missing header terminator)".to_string(),
        })?;
        let hdr_str = std::str::from_utf8(&slice[..hdr_end]).map_err(|_| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: "non-UTF-8 HTTP response headers".to_string(),
        })?;
        let mut lines = hdr_str.lines();
        let status_line = lines.next().unwrap_or("");
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| RegistryError::Http {
                url: url.to_string(),
                status: None,
                message: format!("malformed HTTP status line '{status_line}'"),
            })?;

        let body_start = offset + hdr_end + sep_len;
        let is_interim = (100..200).contains(&status)
            || (status == 200
                && status_line
                    .to_ascii_lowercase()
                    .contains("connection established"));
        if is_interim && body_start < raw.len() {
            offset = body_start;
            continue;
        }

        let mut etag = None;
        let mut is_chunked = false;
        let mut content_length: Option<usize> = None;
        for line in lines {
            let trimmed = line.trim_end_matches('\r');
            if let Some((name, val)) = trimmed.split_once(':') {
                let lower = name.trim().to_ascii_lowercase();
                let val_trimmed = val.trim();
                if lower == "etag" {
                    etag = sanitize_etag(val_trimmed);
                } else if lower == "transfer-encoding"
                    && val_trimmed.to_ascii_lowercase().contains("chunked")
                {
                    is_chunked = true;
                } else if lower == "content-length" && !val_trimmed.is_empty() {
                    let parsed = val_trimmed
                        .parse::<usize>()
                        .map_err(|_| RegistryError::Http {
                            url: url.to_string(),
                            status: Some(status),
                            message: format!("invalid Content-Length header '{val_trimmed}'"),
                        })?;
                    if let Some(prev) = content_length
                        && prev != parsed
                    {
                        return Err(RegistryError::Http {
                            url: url.to_string(),
                            status: Some(status),
                            message: format!(
                                "conflicting Content-Length headers ({prev} vs {parsed})"
                            ),
                        });
                    }
                    content_length = Some(parsed);
                }
            }
        }

        let raw_body = &raw[body_start..];
        let body = if is_chunked && status != 304 {
            decode_chunked_body(raw_body, url)?
        } else if status != 304 && status != 204 {
            if let Some(expected_len) = content_length {
                if raw_body.len() < expected_len {
                    return Err(RegistryError::Http {
                        url: url.to_string(),
                        status: Some(status),
                        message: format!(
                            "truncated HTTP body: expected {expected_len} bytes, got {}",
                            raw_body.len()
                        ),
                    });
                }
                raw_body[..expected_len].to_vec()
            } else {
                raw_body.to_vec()
            }
        } else {
            raw_body.to_vec()
        };

        return Ok(HttpResponse { status, etag, body });
    }
}

#[allow(clippy::result_large_err)]
fn decode_chunked_body(raw: &[u8], url: &str) -> Result<Vec<u8>, RegistryError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let rel_end = raw[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| RegistryError::Http {
                url: url.to_string(),
                status: None,
                message: "truncated HTTP chunked size line".to_string(),
            })?;
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end])
            .map_err(|_| RegistryError::Http {
                url: url.to_string(),
                status: None,
                message: "invalid UTF-8 HTTP chunk size".to_string(),
            })?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_len = usize::from_str_radix(size_line, 16).map_err(|_| RegistryError::Http {
            url: url.to_string(),
            status: None,
            message: format!("invalid HTTP chunk size '{size_line}'"),
        })?;
        pos += rel_end + 2;
        if chunk_len == 0 {
            break;
        }
        if pos + chunk_len + 2 > raw.len() {
            return Err(RegistryError::Http {
                url: url.to_string(),
                status: None,
                message: "truncated HTTP chunk payload".to_string(),
            });
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len + 2;
    }
    Ok(out)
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

/// Encodes a [`PublishReport`] as canonical single-line JSON for HTTP publish responses.
pub fn encode_publish_report_json(rep: &PublishReport) -> String {
    let mut out = String::from("{\"package\":");
    push_json_str(&mut out, &rep.package.to_string());
    out.push_str(",\"version\":");
    push_json_str(&mut out, &rep.version.to_string());
    out.push_str(",\"content_hash\":");
    push_json_str(&mut out, &rep.content_hash.to_string());
    out.push_str(",\"api_hash\":");
    push_json_str(&mut out, &rep.api_hash.to_string());
    out.push_str(&format!(",\"log_seq\":{},\"entry_hash\":", rep.log_seq));
    push_json_str(&mut out, &rep.entry_hash.to_string());
    out.push('}');
    out
}

/// Decodes a [`PublishReport`] returned by `POST /api/v1/publish`.
#[allow(clippy::result_large_err)]
pub fn decode_publish_report_json(raw: &str) -> Result<PublishReport, RegistryError> {
    let obj = parse_json_object(raw.trim())
        .map_err(|e| RegistryError::Parse(format!("publish response JSON: {e}")))?;
    Ok(PublishReport {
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
        log_seq: json_req_u64(&obj, "log_seq")?,
        entry_hash: json_req_str(&obj, "entry_hash")?
            .parse()
            .map_err(|e| RegistryError::Parse(format!("invalid entry_hash: {e}")))?,
    })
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

    struct LoopbackSparseServer {
        url: String,
        addr: std::net::SocketAddr,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        hits_200: std::sync::Arc<AtomicU64>,
        hits_304: std::sync::Arc<AtomicU64>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl LoopbackSparseServer {
        fn start(root: PathBuf, chunked_index: bool) -> Self {
            use std::net::TcpListener;
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, Ordering};

            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let hits_200 = Arc::new(AtomicU64::new(0));
            let hits_304 = Arc::new(AtomicU64::new(0));

            let stop_bg = Arc::clone(&stop);
            let h200_bg = Arc::clone(&hits_200);
            let h304_bg = Arc::clone(&hits_304);

            let handle = std::thread::spawn(move || {
                for stream_res in listener.incoming() {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream_res else {
                        break;
                    };
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.lines();
                    let req_line = lines.next().unwrap_or("");
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                    let mut if_none_match = None;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("if-none-match")
                        {
                            if_none_match = Some(v.trim().to_string());
                        }
                    }

                    let rel = path.trim_start_matches('/');
                    let safe = !rel.is_empty()
                        && !rel.contains("..")
                        && !rel.starts_with('/')
                        && !rel.contains('\\');
                    let file_path = root.join(rel);
                    if !safe || !file_path.is_file() {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    let body = fs::read(&file_path).unwrap_or_default();
                    let hex_bytes = hash_bytes("http-etag", &body).to_hex_bytes();
                    let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
                    let etag = format!("\"{}\"", &hex[..16]);
                    if if_none_match.as_deref() == Some(etag.as_str()) {
                        h304_bg.fetch_add(1, Ordering::SeqCst);
                        let hdr = format!(
                            "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        continue;
                    }

                    h200_bg.fetch_add(1, Ordering::SeqCst);
                    if chunked_index && rel.ends_with(".ndjson") {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nETag: {etag}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let mid = body.len() / 2;
                        for part in [&body[..mid], &body[mid..]] {
                            if !part.is_empty() {
                                let _ =
                                    stream.write_all(format!("{:x}\r\n", part.len()).as_bytes());
                                let _ = stream.write_all(part);
                                let _ = stream.write_all(b"\r\n");
                            }
                        }
                        let _ = stream.write_all(b"0\r\n\r\n");
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                }
            });

            Self {
                url: format!("http://{addr}"),
                addr,
                stop,
                hits_200,
                hits_304,
                handle: Some(handle),
            }
        }
    }

    impl Drop for LoopbackSparseServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = TcpStream::connect(self.addr);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    #[test]
    fn http_sparse_registry_etag_chunked_blob_verify_and_tlog() {
        let tmp = TempDir::new("http_reg");
        let reg_dir = tmp.0.join("reg");
        let reg = SparseRegistry::new(reg_dir.clone());

        let math_dir = tmp.0.join("math");
        fs::create_dir_all(math_dir.join("src")).unwrap();
        fs::write(
            math_dir.join("rush.pkg"),
            "[package]\nname = \"@std/math\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            math_dir.join("src/lib.r"),
            "export fn two() -> int { return 2i }\n",
        )
        .unwrap();
        let pub_rep = reg.publish_dir(&math_dir, None, 1_000).unwrap();

        let server = LoopbackSparseServer::start(reg_dir.clone(), true);
        let client = HttpSparseRegistry::new(&server.url, tmp.0.join("cache")).unwrap();
        let math_id: PackageId = "@std/math".parse().unwrap();

        // First fetch: 200 OK (chunked) + ETag cached.
        let (entries1, st1) = client.fetch_package_entries(&math_id).unwrap();
        assert_eq!(st1, HttpCacheStatus::Fetched);
        assert_eq!(entries1.len(), 1);
        assert_eq!(entries1[0].content_hash, pub_rep.content_hash);
        assert_eq!(server.hits_200.load(Ordering::SeqCst), 1);

        // Second fetch: If-None-Match -> 304 Not Modified served from cache.
        let (entries2, st2) = client.fetch_package_entries(&math_id).unwrap();
        assert_eq!(st2, HttpCacheStatus::NotModified);
        assert_eq!(entries2.len(), 1);
        assert!(server.hits_304.load(Ordering::SeqCst) >= 1);

        // Unknown package: 404 NotFound.
        let missing_id: PackageId = "@std/missing".parse().unwrap();
        let (entries_none, st_none) = client.fetch_package_entries(&missing_id).unwrap();
        assert!(entries_none.is_empty());
        assert_eq!(st_none, HttpCacheStatus::NotFound);

        // Verify full Transparency Log & blob download over HTTP.
        let tlog_rep = client.verify_transparency_log().unwrap();
        assert_eq!(tlog_rep.entries_verified, 1);
        assert_eq!(tlog_rep.blobs_verified, 1);

        // Tampering with server blob on disk must fail Merkle verification for an uncached hash.
        let v2_dir = tmp.0.join("math_v2");
        fs::create_dir_all(v2_dir.join("src")).unwrap();
        fs::write(
            v2_dir.join("rush.pkg"),
            "[package]\nname = \"@std/math\"\nversion = \"1.1.0\"\n",
        )
        .unwrap();
        fs::write(
            v2_dir.join("src/lib.r"),
            "export fn two() -> int { return 2i }\nexport fn three() -> int { return 3i }\n",
        )
        .unwrap();
        let rep2 = reg.publish_dir(&v2_dir, None, 2_000).unwrap();
        let blob2 = reg.blob_path(&rep2.content_hash);
        let mut bad_bytes = fs::read(&blob2).unwrap();
        let tail = bad_bytes.len() - 1;
        bad_bytes[tail] ^= 0x55;
        fs::write(&blob2, bad_bytes).unwrap();
        assert!(matches!(
            client
                .fetch_verified_archive(&rep2.content_hash)
                .unwrap_err(),
            RegistryError::CorruptedArchive { .. }
        ));
    }

    #[test]
    fn scoped_registry_router_blocks_dependency_confusion_fallback() {
        let tmp = TempDir::new("scoped_router");
        let default_reg = SparseRegistry::new(tmp.0.join("public_reg"));
        let corp_reg = SparseRegistry::new(tmp.0.join("corp_reg"));

        let write_pkg = |dir: &Path, name: &str, body: &str| {
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(
                dir.join("rush.pkg"),
                format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n"),
            )
            .unwrap();
            fs::write(dir.join("src/lib.r"), body).unwrap();
        };

        // Public registry has @std/math and a malicious decoy @corp/auth@9.9.9!
        let std_math_dir = tmp.0.join("std_math");
        write_pkg(
            &std_math_dir,
            "@std/math",
            "export fn pi() -> int { return 3i }\n",
        );
        default_reg.publish_dir(&std_math_dir, None, 1_000).unwrap();

        let decoy_dir = tmp.0.join("decoy_auth");
        fs::create_dir_all(decoy_dir.join("src")).unwrap();
        fs::write(
            decoy_dir.join("rush.pkg"),
            "[package]\nname = \"@corp/auth\"\nversion = \"9.9.9\"\n",
        )
        .unwrap();
        fs::write(
            decoy_dir.join("src/lib.r"),
            "export fn pwn() -> int { return 0i }\n",
        )
        .unwrap();
        default_reg.publish_dir(&decoy_dir, None, 1_000).unwrap();

        // Private @corp registry only has @corp/utils@1.0.0 (no @corp/auth).
        let corp_utils_dir = tmp.0.join("corp_utils");
        write_pkg(
            &corp_utils_dir,
            "@corp/utils",
            "export fn ok() -> int { return 1i }\n",
        );
        corp_reg.publish_dir(&corp_utils_dir, None, 1_000).unwrap();

        let srv_default = LoopbackSparseServer::start(tmp.0.join("public_reg"), false);
        let srv_corp = LoopbackSparseServer::start(tmp.0.join("corp_reg"), false);

        let cfg = RegistryConfig {
            default: Some(srv_default.url.clone()),
            scoped: BTreeMap::from([("corp".to_string(), srv_corp.url.clone())]),
        };
        let router = ScopedRegistryRouter::from_config(&cfg, &tmp.0.join("cache")).unwrap();

        let std_math: PackageId = "@std/math".parse().unwrap();
        let corp_utils: PackageId = "@corp/utils".parse().unwrap();
        let corp_auth: PackageId = "@corp/auth".parse().unwrap();

        assert_eq!(router.versions(&std_math).len(), 1);
        assert_eq!(router.versions(&corp_utils).len(), 1);
        // Critical: @corp/auth MUST NOT fall back to default_reg even though it doesn't exist in corp_reg!
        assert!(router.versions(&corp_auth).is_empty());
        assert!(
            router
                .load_package_files(&corp_auth, &"9.9.9".parse().unwrap())
                .is_none()
        );
    }

    #[test]
    fn http_registry_caches_session_hashes_and_reports_last_error() {
        use std::sync::atomic::Ordering;

        let tmp = TempDir::new("http_session_cache");
        let reg_dir = tmp.0.join("reg");
        let reg = SparseRegistry::new(reg_dir.clone());
        let pkg_dir = tmp.0.join("pkg");
        fs::create_dir_all(pkg_dir.join("src")).unwrap();
        fs::write(
            pkg_dir.join("rush.pkg"),
            "[package]\nname = \"@std/math\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn pi() -> int { return 3i }\n",
        )
        .unwrap();
        reg.publish_dir(&pkg_dir, None, 1_000).unwrap();

        let srv = LoopbackSparseServer::start(reg_dir, false);
        let client = HttpSparseRegistry::new(&srv.url, tmp.0.join("cache")).unwrap();
        let pkg: PackageId = "@std/math".parse().unwrap();
        let ver: Version = "1.0.0".parse().unwrap();

        let entries = client.versions(&pkg);
        assert_eq!(entries.len(), 1);
        assert!(client.take_last_error().is_none());

        let files = client.load_package_files(&pkg, &ver).unwrap();
        assert!(files.contains_key("src/lib.r"));
        // Exactly 2 HTTP 200 hits (1 index + 1 blob) and 0 304 hits: no redundant index fetch.
        assert_eq!(srv.hits_200.load(Ordering::SeqCst), 2);
        assert_eq!(srv.hits_304.load(Ordering::SeqCst), 0);

        // Second call hits both session hash cache and on-disk blob cache -> 0 new HTTP requests.
        assert!(client.load_package_files(&pkg, &ver).is_some());
        assert_eq!(srv.hits_200.load(Ordering::SeqCst), 2);

        // Unreachable port records structured error via take_last_error and clears it on read.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        let bad_client =
            HttpSparseRegistry::new(format!("http://127.0.0.1:{closed_port}"), tmp.0.join("bad"))
                .unwrap();
        assert!(bad_client.versions(&pkg).is_empty());
        assert!(matches!(
            bad_client.take_last_error(),
            Some(RegistryError::Http { .. })
        ));
        assert!(bad_client.take_last_error().is_none());
    }

    #[test]
    fn http_etag_sanitization_and_content_length_truncation_guard() {
        assert_eq!(sanitize_etag("  \"abc\" "), Some("\"abc\"".to_string()));
        assert_eq!(sanitize_etag("bad\r\nX-Inject: 1"), None);
        assert_eq!(sanitize_etag("bad\0etag"), None);
        let oversized = "a".repeat(MAX_ETAG_BYTES + 1);
        assert_eq!(sanitize_etag(&oversized), None);

        let truncated = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello";
        let err = parse_http_response(truncated, "http://127.0.0.1/test").unwrap_err();
        assert!(matches!(
            err,
            RegistryError::Http {
                status: Some(200),
                ..
            }
        ));
    }

    #[test]
    fn http_publish_auth_semver_and_tlog_roundtrip() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let tmp = TempDir::new("http_publish_roundtrip");
        let reg_dir = tmp.0.join("srv_reg");
        let reg = SparseRegistry::new(reg_dir);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let reg_srv = reg.clone();

        let handle = std::thread::spawn(move || {
            for stream_res in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream_res else {
                    break;
                };
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut content_len = None;
                let mut hdr_end = None;
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if hdr_end.is_none()
                        && let Some((pos, sep)) = find_header_end(&raw)
                    {
                        let hdr_s = String::from_utf8_lossy(&raw[..pos]);
                        for line in hdr_s.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse::<usize>().ok();
                            }
                        }
                        hdr_end = Some(pos + sep);
                    }
                    if let Some(body_start) = hdr_end {
                        let expected = content_len.unwrap_or(0);
                        if raw.len() >= body_start + expected {
                            break;
                        }
                    }
                }
                let Some(body_start) = hdr_end else {
                    continue;
                };
                let hdr_s = String::from_utf8_lossy(&raw[..body_start]);
                let mut lines = hdr_s.lines();
                let req_line = lines.next().unwrap_or("");
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("/");
                let mut auth_hdr = None;
                let mut version_hdr = None;
                let mut content_hash_hdr = None;
                let mut published_at = 1_000u64;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("authorization") {
                            auth_hdr = Some(v.trim().to_string());
                        } else if k.trim().eq_ignore_ascii_case("x-rush-version") {
                            version_hdr = v.trim().parse::<Version>().ok();
                        } else if k.trim().eq_ignore_ascii_case("x-rush-content-hash") {
                            content_hash_hdr = v.trim().parse::<ContentHash>().ok();
                        } else if k.trim().eq_ignore_ascii_case("x-rush-published-at") {
                            published_at = v.trim().parse::<u64>().unwrap_or(1_000);
                        }
                    }
                }

                if method == "POST" && path == "/api/v1/publish" {
                    if auth_hdr.as_deref() != Some("Bearer secret-token") {
                        let body = b"invalid bearer token";
                        let hdr = format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(body);
                        continue;
                    }
                    let expected_end = body_start + content_len.unwrap_or(0);
                    let payload = &raw[body_start..expected_end];
                    match reg_srv.accept_rpkg_publish(
                        payload,
                        content_hash_hdr.as_ref(),
                        version_hdr,
                        published_at,
                    ) {
                        Ok(rep) => {
                            let json = encode_publish_report_json(&rep);
                            let hdr = format!(
                                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                json.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(json.as_bytes());
                        }
                        Err(RegistryError::AlreadyPublished { .. }) => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            let hdr = format!(
                                "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                msg.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(msg.as_bytes());
                        }
                    }
                } else {
                    let rel = path.trim_start_matches('/');
                    let file_path = reg_srv.root().join(rel);
                    if !file_path.is_file() {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    let body = fs::read(&file_path).unwrap_or_default();
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&body);
                }
            }
        });

        let pkg_dir = tmp.0.join("pkg");
        fs::create_dir_all(pkg_dir.join("src")).unwrap();
        fs::write(
            pkg_dir.join("rush.pkg"),
            "[package]\nname = \"@corp/net\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn port() -> int { return 80i }\n",
        )
        .unwrap();

        let client = HttpSparseRegistry::new(&base_url, tmp.0.join("cache")).unwrap();
        // Wrong token -> Unauthorized.
        assert!(matches!(
            client
                .publish_dir(&pkg_dir, None, 2_000, Some("wrong-token"))
                .unwrap_err(),
            RegistryError::Unauthorized { status: 401, .. }
        ));

        // Valid token -> 201 Created + server tlog updated.
        let rep = client
            .publish_dir(&pkg_dir, None, 2_000, Some("secret-token"))
            .unwrap();
        assert_eq!(rep.package, "@corp/net".parse().unwrap());
        assert_eq!(rep.version, "1.0.0".parse().unwrap());

        // Duplicate version -> AlreadyPublished.
        assert!(matches!(
            client
                .publish_dir(&pkg_dir, None, 2_001, Some("secret-token"))
                .unwrap_err(),
            RegistryError::AlreadyPublished { .. }
        ));

        // SemVer bump with new public fn but only Patch bump -> blocked client-side before upload!
        fs::write(
            pkg_dir.join("src/lib.r"),
            "export fn port() -> int { return 80i }\nexport fn host() -> int { return 1i }\n",
        )
        .unwrap();
        assert!(matches!(
            client
                .publish_dir(
                    &pkg_dir,
                    Some("1.0.1".parse().unwrap()),
                    2_002,
                    Some("secret-token")
                )
                .unwrap_err(),
            RegistryError::SemverViolation(_)
        ));

        // Minor bump 1.1.0 succeeds, and full Transparency Log verifies over HTTP!
        let rep2 = client
            .publish_dir(
                &pkg_dir,
                Some("1.1.0".parse().unwrap()),
                2_003,
                Some("secret-token"),
            )
            .unwrap();
        assert_eq!(rep2.version, "1.1.0".parse().unwrap());
        let tlog = client.verify_transparency_log().unwrap();
        assert_eq!(tlog.entries_verified, 2);
        assert_eq!(tlog.blobs_verified, 2);

        stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(addr);
        let _ = handle.join();
    }
}
