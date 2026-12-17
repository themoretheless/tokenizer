//! On-disk Content-Addressed Store (CAS), local directory tree reader,
//! offline vendoring, and garbage collection.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::hash::{ContentHash, hash_source_tree};
use crate::manifest::Lockfile;

static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically writes `bytes` to `dest` via a unique staging temp file and rename.
pub(crate) fn write_atomic_file(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Some(parent) = dest.parent() else {
        return fs::write(dest, bytes);
    };
    fs::create_dir_all(parent)?;
    let seq = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".tmp-{}-{seq}", std::process::id()));
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Errors returned by [`CasStore`] and [`read_dir_tree`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Filesystem I/O failure.
    Io {
        /// Path involved in the failing operation.
        path: PathBuf,
        /// Human-readable OS error message.
        message: String,
    },
    /// Invalid or unsafe relative path inside a package tree.
    InvalidPath(String),
    /// Symbolic link encountered when reading a package tree.
    UnsafeSymlink(PathBuf),
    /// Expected CAS entry was not found on disk.
    MissingEntry(ContentHash),
    /// CAS entry on disk failed cryptographic integrity verification.
    CorruptedEntry {
        /// Expected digest from `rush.lock`.
        expected: ContentHash,
        /// Actual digest computed from on-disk files.
        actual: ContentHash,
    },
}

impl StoreError {
    fn io(path: impl Into<PathBuf>, err: &std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            message: err.to_string(),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "I/O error at '{}': {message}", path.display()),
            Self::InvalidPath(p) => write!(f, "invalid relative package path '{p}'"),
            Self::UnsafeSymlink(p) => write!(
                f,
                "unsafe symlink '{}' encountered (symlinks are forbidden in packages)",
                p.display()
            ),
            Self::MissingEntry(h) => write!(f, "missing CAS entry for {h}"),
            Self::CorruptedEntry { expected, actual } => {
                write!(f, "corrupted CAS entry: expected {expected}, got {actual}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

/// Summary of a [`CasStore::vendor`] export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VendorReport {
    /// Number of locked packages verified and exported.
    pub exported: usize,
    /// Target vendor directory.
    pub dir: PathBuf,
}

/// Summary of a [`CasStore::gc`] sweep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GcReport {
    /// Number of unreferenced CAS entries removed.
    pub removed: usize,
    /// Number of referenced CAS entries preserved.
    pub kept: usize,
}

/// Recursively reads a local package directory into normalized `(posix_rel_path -> bytes)`.
///
/// Skips `.git`, `target`, `vendor`, and `.DS_Store`. Rejects symbolic links.
pub fn read_dir_tree(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
    let mut out = BTreeMap::new();
    collect_dir(root, "", &mut out)?;
    Ok(out)
}

fn collect_dir(
    dir: &Path,
    rel_prefix: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), StoreError> {
    let entries = fs::read_dir(dir).map_err(|e| StoreError::io(dir, &e))?;
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| StoreError::io(dir, &e))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if matches!(
            name.as_str(),
            ".git" | ".rush" | "target" | "vendor" | ".DS_Store"
        ) {
            continue;
        }
        let ftype = entry
            .file_type()
            .map_err(|e| StoreError::io(entry.path(), &e))?;
        items.push((name, entry.path(), ftype));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path, ftype) in items {
        let (is_symlink, is_dir, is_file) =
            if ftype.is_symlink() || ftype.is_dir() || ftype.is_file() {
                (ftype.is_symlink(), ftype.is_dir(), ftype.is_file())
            } else {
                let meta = fs::symlink_metadata(&path).map_err(|e| StoreError::io(&path, &e))?;
                (meta.file_type().is_symlink(), meta.is_dir(), meta.is_file())
            };
        if is_symlink {
            return Err(StoreError::UnsafeSymlink(path));
        }
        let rel_posix = if rel_prefix.is_empty() {
            name
        } else {
            format!("{rel_prefix}/{name}")
        };
        if is_dir {
            collect_dir(&path, &rel_posix, out)?;
        } else if is_file {
            validate_rel_path(&rel_posix)?;
            let bytes = fs::read(&path).map_err(|e| StoreError::io(&path, &e))?;
            out.insert(rel_posix, bytes);
        }
    }
    Ok(())
}

fn validate_rel_path(rel: &str) -> Result<(), StoreError> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') {
        return Err(StoreError::InvalidPath(rel.to_string()));
    }
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(StoreError::InvalidPath(rel.to_string()));
        }
    }
    Ok(())
}

/// Content-addressed on-disk storage layout:
/// `<root>/sha256/<first-2-hex>/<full-64-hex>/`.
#[derive(Clone, Debug)]
pub struct CasStore {
    root: PathBuf,
}

impl CasStore {
    /// Creates a [`CasStore`] rooted at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Returns the store root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Computes the directory path for `hash`.
    pub fn entry_path(&self, hash: &ContentHash) -> PathBuf {
        let hex_bytes = hash.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.root.join("sha256").join(&hex[..2]).join(hex)
    }

    /// Returns `true` if a directory exists for `hash`.
    pub fn contains(&self, hash: &ContentHash) -> bool {
        self.entry_path(hash).is_dir()
    }

    /// Atomically writes `files` into a read-only CAS entry and returns its [`ContentHash`].
    pub fn put_tree(&self, files: &BTreeMap<String, Vec<u8>>) -> Result<ContentHash, StoreError> {
        for rel in files.keys() {
            validate_rel_path(rel)?;
        }
        let hash = hash_source_tree(files);
        let dest = self.entry_path(&hash);
        if dest.is_dir() && self.get_tree(&hash).is_ok() {
            return Ok(hash);
        }

        let tmp_root = self.root.join("tmp");
        fs::create_dir_all(&tmp_root).map_err(|e| StoreError::io(&tmp_root, &e))?;
        let seq = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let stage = tmp_root.join(format!("stage-{}-{seq}", std::process::id()));
        if stage.exists() {
            remove_tree_writable(&stage)?;
        }
        fs::create_dir_all(&stage).map_err(|e| StoreError::io(&stage, &e))?;

        let write_result = (|| -> Result<(), StoreError> {
            let mut created_dirs: BTreeSet<&Path> = BTreeSet::new();
            for (rel, bytes) in files {
                if let Some(rel_parent) = Path::new(rel.as_str()).parent()
                    && !rel_parent.as_os_str().is_empty()
                    && created_dirs.insert(rel_parent)
                {
                    let dir = stage.join(rel_parent);
                    fs::create_dir_all(&dir).map_err(|e| StoreError::io(&dir, &e))?;
                }
                let full = stage.join(rel);
                #[cfg(unix)]
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut f = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o444)
                        .open(&full)
                        .map_err(|e| StoreError::io(&full, &e))?;
                    f.write_all(bytes).map_err(|e| StoreError::io(&full, &e))?;
                }
                #[cfg(not(unix))]
                {
                    fs::write(&full, bytes).map_err(|e| StoreError::io(&full, &e))?;
                    let mut perms = fs::metadata(&full)
                        .map_err(|e| StoreError::io(&full, &e))?
                        .permissions();
                    perms.set_readonly(true);
                    fs::set_permissions(&full, perms).map_err(|e| StoreError::io(&full, &e))?;
                }
            }
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = remove_tree_writable(&stage);
            return Err(err);
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::io(parent, &e))?;
        }
        if dest.exists() {
            if self.get_tree(&hash).is_ok() {
                let _ = remove_tree_writable(&stage);
                return Ok(hash);
            }
            remove_tree_writable(&dest)?;
        }
        if let Err(err) = fs::rename(&stage, &dest) {
            if dest.exists() && self.get_tree(&hash).is_ok() {
                let _ = remove_tree_writable(&stage);
                return Ok(hash);
            }
            let _ = remove_tree_writable(&stage);
            return Err(StoreError::io(&dest, &err));
        }

        Ok(hash)
    }

    /// Loads and cryptographically verifies all files for `expected`.
    pub fn get_tree(
        &self,
        expected: &ContentHash,
    ) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
        let dir = self.entry_path(expected);
        if !dir.is_dir() {
            return Err(StoreError::MissingEntry(*expected));
        }
        let files = read_dir_tree(&dir)?;
        let actual = hash_source_tree(&files);
        if &actual != expected {
            return Err(StoreError::CorruptedEntry {
                expected: *expected,
                actual,
            });
        }
        Ok(files)
    }

    /// Exports all packages from `lockfile` into a self-contained CAS under `vendor_root`.
    pub fn vendor(
        &self,
        lockfile: &Lockfile,
        vendor_root: &Path,
    ) -> Result<VendorReport, StoreError> {
        let target = Self::new(vendor_root.to_path_buf());
        let mut exported = 0usize;
        for pkg in &lockfile.packages {
            if pkg.source.starts_with("override+") {
                continue;
            }
            let files = self.get_tree(&pkg.content_hash)?;
            target.put_tree(&files)?;
            exported += 1;
        }
        Ok(VendorReport {
            exported,
            dir: vendor_root.to_path_buf(),
        })
    }

    /// Removes all CAS entries whose [`ContentHash`] is not in `keep`.
    pub fn gc(&self, keep: &BTreeSet<ContentHash>) -> Result<GcReport, StoreError> {
        let sha_root = self.root.join("sha256");
        if !sha_root.is_dir() {
            return Ok(GcReport {
                removed: 0,
                kept: 0,
            });
        }
        let mut removed = 0usize;
        let mut kept = 0usize;
        let shards = fs::read_dir(&sha_root).map_err(|e| StoreError::io(&sha_root, &e))?;
        for shard_entry in shards {
            let shard_entry = shard_entry.map_err(|e| StoreError::io(&sha_root, &e))?;
            let shard_path = shard_entry.path();
            if !shard_path.is_dir() {
                continue;
            }
            let digests = fs::read_dir(&shard_path).map_err(|e| StoreError::io(&shard_path, &e))?;
            for digest_entry in digests {
                let digest_entry = digest_entry.map_err(|e| StoreError::io(&shard_path, &e))?;
                let digest_path = digest_entry.path();
                if !digest_path.is_dir() {
                    continue;
                }
                let Some(hex) = digest_path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let parsed = format!("sha256:{hex}").parse::<ContentHash>();
                match parsed {
                    Ok(hash) if keep.contains(&hash) => {
                        kept += 1;
                    }
                    _ => {
                        remove_tree_writable(&digest_path)?;
                        removed += 1;
                    }
                }
            }
            if fs::read_dir(&shard_path)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false)
            {
                let _ = fs::remove_dir(&shard_path);
            }
        }
        Ok(GcReport { removed, kept })
    }
}

fn make_owner_writable(path: &Path) -> Result<(), StoreError> {
    let meta = fs::symlink_metadata(path).map_err(|e| StoreError::io(path, &e))?;
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(perms.mode() | 0o200);
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
    }
    fs::set_permissions(path, perms).map_err(|e| StoreError::io(path, &e))
}

fn remove_tree_writable(dir: &Path) -> Result<(), StoreError> {
    if !dir.exists() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(dir).map_err(|e| StoreError::io(dir, &e))?;
    if meta.permissions().readonly() {
        make_owner_writable(dir)?;
    }
    if meta.is_dir() && !meta.file_type().is_symlink() {
        for entry in fs::read_dir(dir).map_err(|e| StoreError::io(dir, &e))? {
            let entry = entry.map_err(|e| StoreError::io(dir, &e))?;
            remove_tree_writable(&entry.path())?;
        }
        fs::remove_dir(dir).map_err(|e| StoreError::io(dir, &e))?;
    } else {
        fs::remove_file(dir).map_err(|e| StoreError::io(dir, &e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::CapabilitySet;
    use crate::hash::hash_bytes;
    use crate::manifest::LockedPackage;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let seq = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rush-pkg-store-test-{name}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = remove_tree_writable(&self.0);
        }
    }

    #[test]
    fn put_get_tamper_vendor_and_gc() {
        let tmp = TempDir::new("cas");
        let cas = CasStore::new(tmp.0.join("store"));

        let files1 = BTreeMap::from([
            (
                "rush.pkg".to_string(),
                b"[package]\nname=\"@a/one\"".to_vec(),
            ),
            (
                "src/lib.r".to_string(),
                b"export fn a() -> int { return 1i }".to_vec(),
            ),
        ]);
        let files2 = BTreeMap::from([
            (
                "rush.pkg".to_string(),
                b"[package]\nname=\"@a/two\"".to_vec(),
            ),
            (
                "src/lib.r".to_string(),
                b"export fn b() -> int { return 2i }".to_vec(),
            ),
        ]);

        let h1 = cas.put_tree(&files1).unwrap();
        let h2 = cas.put_tree(&files2).unwrap();
        assert_eq!(cas.get_tree(&h1).unwrap(), files1);
        assert!(cas.contains(&h1));

        // Vendor only h1 via lockfile.
        let lock = Lockfile {
            lockfile_version: 1,
            lang_version: "1.2.0".parse().unwrap(),
            packages: vec![LockedPackage {
                id: "@a/one".parse().unwrap(),
                version: "1.0.0".parse().unwrap(),
                source: "git+https://example.com/one#0123456789abcdef0123456789abcdef01234567"
                    .to_string(),
                content_hash: h1,
                api_hash: hash_bytes("api", b"1"),
                state_epoch: 1,
                transactional: true,
                singleton: false,
                capabilities: CapabilitySet::new(),
                public_deps: vec![],
                deps: vec![],
            }],
        };
        let vendor_dir = tmp.0.join("vendor");
        let rep = cas.vendor(&lock, &vendor_dir).unwrap();
        assert_eq!(rep.exported, 1);
        let vendor_cas = CasStore::new(vendor_dir);
        assert_eq!(vendor_cas.get_tree(&h1).unwrap(), files1);
        assert!(!vendor_cas.contains(&h2));

        // GC removes h2 and keeps h1.
        let gc_rep = cas.gc(&BTreeSet::from([h1])).unwrap();
        assert_eq!(gc_rep.kept, 1);
        assert_eq!(gc_rep.removed, 1);
        assert!(!cas.contains(&h2));

        // Tampering with CAS triggers CorruptedEntry.
        let lib_file = cas.entry_path(&h1).join("src/lib.r");
        make_owner_writable(&lib_file).unwrap();
        fs::write(&lib_file, b"tampered").unwrap();
        assert!(matches!(
            cas.get_tree(&h1).unwrap_err(),
            StoreError::CorruptedEntry { .. }
        ));
    }
}
