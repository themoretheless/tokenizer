use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::core::{ApiEpoch, PackageId, Version, VersionReq};
use crate::hash::{ContentHash, hash_bytes, hash_source_tree};
use crate::manifest::{LockedPackage, PackageManifest, parse_workspace_members};
use crate::resolver::IndexEntry;
use crate::store::write_atomic_file;

use super::types::{
    GitDependencySpec, GitError, GitOid, GitRef, GitUrl, format_locked_git_source_with_channel,
    parse_channel_epoch, parse_git_version_tag, parse_locked_git_source, resolve_relative_subdir,
    synthesize_pseudo_version, validate_subdir,
};

pub(super) const WS_FLAG_ROOT: u8 = 1;
pub(super) const WS_FLAG_MAJOR_DIR: u8 = 2;
pub(super) const WS_FLAG_MEMBER: u8 = 4;

pub(super) type PackageFileMap = BTreeMap<String, Vec<u8>>;
pub(super) type TagCommitRecord = (String, GitOid, Option<u64>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkspaceManifestEntry {
    pub(super) subdir: Option<String>,
    pub(super) package: PackageId,
    pub(super) explicit_major: Option<u64>,
    pub(super) flags: u8,
}

#[derive(Clone, Debug)]
pub(super) struct TreeBlobEntry {
    pub(super) mode: String,
    pub(super) is_blob: bool,
    pub(super) path: String,
    pub(super) blob_oid: String,
}

pub(super) struct CachedCommitMeta {
    pub(super) content_hash: ContentHash,
    pub(super) api_hash: ContentHash,
    pub(super) commit_ts: u64,
    pub(super) manifest_bytes: Vec<u8>,
    pub(super) files: Option<PackageFileMap>,
}

/// Bare Git mirror store backed by a local cache directory.
#[derive(Clone, Debug)]
pub struct GitStore {
    cache_dir: PathBuf,
    partial_clone: bool,
}

pub(super) fn supports_partial_clone_url(url: &GitUrl) -> bool {
    let raw = url.as_str();
    if raw.starts_with("https://")
        || raw.starts_with("http://")
        || raw.starts_with("ssh://")
        || raw.starts_with("git://")
        || raw.starts_with("file://")
    {
        return true;
    }
    // SCP-style `user@host:path`: contains `@` and a `:` before any `/`.
    if let Some(at_pos) = raw.find('@') {
        let after_at = &raw[at_pos + 1..];
        if let Some(colon_pos) = after_at.find(':') {
            return !after_at[..colon_pos].contains('/');
        }
    }
    false
}

impl GitStore {
    /// Creates a [`GitStore`] storing bare mirrors under `cache_dir` with partial clones enabled.
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            partial_clone: true,
        }
    }

    /// Creates a [`GitStore`] with explicit `--filter=blob:none` partial clone configuration.
    pub fn with_partial_clone(cache_dir: PathBuf, partial_clone: bool) -> Self {
        Self {
            cache_dir,
            partial_clone,
        }
    }

    /// Returns whether `--filter=blob:none` partial clones are enabled for supported URLs.
    pub fn partial_clone(&self) -> bool {
        self.partial_clone
    }

    /// Returns the deterministic bare mirror path for `url`.
    pub fn mirror_path(&self, url: &GitUrl) -> PathBuf {
        let digest = hash_bytes("rush-git-mirror-v1", url.canonical().as_bytes());
        let hex_bytes = digest.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.cache_dir.join(format!("{hex}.git"))
    }

    /// Clones a bare mirror on first access or fetches updates (`--prune --tags`) if present.
    #[allow(clippy::result_large_err)]
    pub fn sync_repo(&self, url: &GitUrl) -> Result<PathBuf, GitError> {
        let mirror = self.mirror_path(url);
        if mirror.exists() {
            run_git(
                None,
                [
                    "--git-dir",
                    mirror.to_string_lossy().as_ref(),
                    "fetch",
                    "--prune",
                    "--tags",
                    "--",
                    "origin",
                    "+refs/heads/*:refs/heads/*",
                    "+refs/tags/*:refs/tags/*",
                ],
            )?;
        } else {
            if let Some(parent) = mirror.parent() {
                std::fs::create_dir_all(parent).map_err(|e| GitError::CommandFailed {
                    args: "create_dir_all".to_string(),
                    stderr: e.to_string(),
                })?;
            }
            let mirror_str = mirror.to_string_lossy();
            let cloned_partial = self.partial_clone
                && supports_partial_clone_url(url)
                && run_git(
                    None,
                    [
                        "clone",
                        "--bare",
                        "--filter=blob:none",
                        "--",
                        url.as_str(),
                        mirror_str.as_ref(),
                    ],
                )
                .is_ok();
            if !cloned_partial {
                let _ = fs::remove_dir_all(&mirror);
                run_git(
                    None,
                    ["clone", "--bare", "--", url.as_str(), mirror_str.as_ref()],
                )?;
            }
        }
        Ok(mirror)
    }

    #[allow(clippy::result_large_err)]
    fn list_tag_commits_with_patterns(
        &self,
        mirror_dir: &Path,
        patterns: &[&str],
    ) -> Result<Vec<TagCommitRecord>, GitError> {
        let mirror_str = mirror_dir.to_string_lossy();
        let mut args = vec![
            "--git-dir",
            mirror_str.as_ref(),
            "for-each-ref",
            "--format=%(refname:short)\t%(objecttype)\t%(objectname)\t%(*objectname)\t%(committerdate:unix)\t%(*committerdate:unix)",
        ];
        args.extend_from_slice(patterns);
        let out = run_git_bytes(None, args)?;
        let text = String::from_utf8_lossy(&out);
        let mut results = Vec::new();
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 4 {
                continue;
            }
            let tag_name = parts[0];
            let obj_type = parts[1];
            let obj_oid = parts[2];
            let peeled_oid = parts[3];

            let (commit_str, ts_str) = if obj_type == "tag" && !peeled_oid.is_empty() {
                (peeled_oid, parts.get(5).copied().unwrap_or(""))
            } else {
                (obj_oid, parts.get(4).copied().unwrap_or(""))
            };
            let oid: GitOid = commit_str.parse()?;
            let commit_ts = ts_str.trim().parse::<u64>().ok();
            results.push((tag_name.to_string(), oid, commit_ts));
        }
        Ok(results)
    }

    #[allow(clippy::result_large_err)]
    pub(super) fn list_all_tag_commits(
        &self,
        mirror_dir: &Path,
    ) -> Result<Vec<TagCommitRecord>, GitError> {
        self.list_tag_commits_with_patterns(mirror_dir, &["refs/tags"])
    }

    /// Lists all tags in `mirror_dir` matching SemVer tag conventions for `subdir`/`tag_prefix`.
    #[allow(clippy::result_large_err)]
    pub fn list_version_tags(
        &self,
        mirror_dir: &Path,
        subdir: Option<&str>,
        tag_prefix: Option<&str>,
    ) -> Result<Vec<(Version, String, GitOid)>, GitError> {
        let patterns_owned: Vec<String> = if let Some(prefix) = tag_prefix {
            vec![format!("refs/tags/{prefix}v*")]
        } else if let Some(sub) = subdir {
            let leaf = sub.rsplit('/').next().unwrap_or(sub);
            let mut pats = vec![format!("refs/tags/{sub}/v*")];
            let leaf_pat = format!("refs/tags/{leaf}-v*");
            if !pats.contains(&leaf_pat) {
                pats.push(leaf_pat);
            }
            pats.push("refs/tags/v*".to_string());
            pats
        } else {
            vec!["refs/tags/v*".to_string()]
        };
        let pattern_refs: Vec<&str> = patterns_owned.iter().map(String::as_str).collect();
        let raw_tags = self.list_tag_commits_with_patterns(mirror_dir, &pattern_refs)?;
        let mut results = Vec::new();
        for (tag_name, oid, _ts) in raw_tags {
            let Some(ver) = parse_git_version_tag(&tag_name, subdir, tag_prefix) else {
                continue;
            };
            results.push((ver, tag_name, oid));
        }
        results.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(results)
    }

    /// Finds the highest SemVer tag reachable as an ancestor of (or pointing directly to) `oid`.
    #[allow(clippy::result_large_err)]
    pub fn nearest_ancestor_version_tag(
        &self,
        mirror_dir: &Path,
        oid: &GitOid,
        subdir: Option<&str>,
        tag_prefix: Option<&str>,
    ) -> Result<Option<(Version, GitOid)>, GitError> {
        let merged = run_git(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "tag",
                "--merged",
                oid.as_str(),
            ],
        )?;
        let merged_set: BTreeSet<&str> = merged.lines().map(str::trim).collect();
        let tags = self.list_version_tags(mirror_dir, subdir, tag_prefix)?;
        let best = tags
            .into_iter()
            .filter(|(_, name, _)| merged_set.contains(name.as_str()))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(ver, _, tag_oid)| (ver, tag_oid));
        Ok(best)
    }

    /// Resolves a specific `Tag`, `Rev`, or `Channel` reference in `mirror_dir` to a commit OID.
    #[allow(clippy::result_large_err)]
    pub fn resolve_ref(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        reference: &GitRef,
    ) -> Result<GitOid, GitError> {
        let rev_expr = match reference {
            GitRef::Rev(oid) => format!("{oid}^{{commit}}"),
            GitRef::Tag(tag) => format!("refs/tags/{tag}^{{commit}}"),
            GitRef::Channel(ch) => format!("refs/heads/{ch}^{{commit}}"),
            GitRef::Version(req) => {
                return Err(GitError::RefNotFound {
                    url: url.to_string(),
                    reference: req.to_string(),
                });
            }
        };
        let out = run_git(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "rev-parse",
                "--verify",
                "--quiet",
                &rev_expr,
            ],
        )
        .map_err(|_| GitError::RefNotFound {
            url: url.to_string(),
            reference: reference.to_string(),
        })?;
        out.trim().parse()
    }

    /// Returns the Unix commit timestamp (`%ct`) for `oid`.
    #[allow(clippy::result_large_err)]
    pub fn commit_timestamp(&self, mirror_dir: &Path, oid: &GitOid) -> Result<u64, GitError> {
        let out = run_git(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "show",
                "-s",
                "--format=%ct",
                oid.as_str(),
            ],
        )?;
        out.trim()
            .parse::<u64>()
            .map_err(|_| GitError::CommandFailed {
                args: format!("show -s --format=%ct {oid}"),
                stderr: format!("invalid commit timestamp '{}'", out.trim()),
            })
    }

    #[allow(clippy::result_large_err)]
    pub(super) fn list_commit_entries(
        &self,
        mirror_dir: &Path,
        oid: &GitOid,
    ) -> Result<Vec<TreeBlobEntry>, GitError> {
        let raw = run_git_bytes(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "ls-tree",
                "-r",
                "-z",
                "--",
                oid.as_str(),
            ],
        )?;
        parse_ls_tree_entries(&raw, oid.as_str())
    }

    #[allow(clippy::result_large_err)]
    pub(super) fn read_tree_files_from_entries(
        &self,
        mirror_dir: &Path,
        entries: &[TreeBlobEntry],
        subdir: Option<&str>,
    ) -> Result<PackageFileMap, GitError> {
        if let Some(sub) = subdir {
            validate_subdir(sub).map_err(GitError::InvalidSubdir)?;
        }
        let prefix_slash = subdir.map(|s| format!("{s}/"));
        let mut blobs = Vec::new();
        for e in entries {
            let rel_path = match &prefix_slash {
                Some(pfx) => {
                    let Some(stripped) = e.path.strip_prefix(pfx.as_str()) else {
                        continue;
                    };
                    stripped
                }
                None => e.path.as_str(),
            };
            if e.mode == "120000" || e.mode == "160000" {
                return Err(GitError::UnsafeTreeEntry {
                    path: rel_path.to_string(),
                    mode: e.mode.clone(),
                });
            }
            if !e.is_blob {
                continue;
            }
            blobs.push((rel_path.to_string(), e.blob_oid.clone()));
        }
        if blobs.is_empty() {
            return Ok(BTreeMap::new());
        }
        read_blobs_batch(mirror_dir, &blobs)
    }

    /// Reads all regular files under `oid` (or `oid:subdir`) safely without touching the working tree.
    ///
    /// Rejects symlinks (`120000`) and gitlinks/submodules (`160000`).
    #[allow(clippy::result_large_err)]
    pub fn read_tree_files(
        &self,
        mirror_dir: &Path,
        oid: &GitOid,
        subdir: Option<&str>,
    ) -> Result<BTreeMap<String, Vec<u8>>, GitError> {
        if let Some(sub) = subdir {
            validate_subdir(sub).map_err(GitError::InvalidSubdir)?;
        }
        let tree_spec = match subdir {
            Some(sub) => format!("{oid}:{sub}"),
            None => oid.to_string(),
        };
        let raw = run_git_bytes(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "ls-tree",
                "-r",
                "-z",
                "--",
                &tree_spec,
            ],
        )?;
        let entries = parse_ls_tree_entries(&raw, &tree_spec)?;
        let mut blobs = Vec::new();
        for e in entries {
            if e.mode == "120000" || e.mode == "160000" {
                return Err(GitError::UnsafeTreeEntry {
                    path: e.path,
                    mode: e.mode,
                });
            }
            if !e.is_blob {
                continue;
            }
            blobs.push((e.path, e.blob_oid));
        }

        if blobs.is_empty() {
            return Ok(BTreeMap::new());
        }
        read_blobs_batch(mirror_dir, &blobs)
    }

    fn meta_cache_path(
        &self,
        oid: &GitOid,
        subdir: Option<&str>,
        epoch_hint: Option<ApiEpoch>,
    ) -> PathBuf {
        let key_input = format!(
            "{oid}:{}:{}",
            subdir.unwrap_or(""),
            epoch_hint.map(|e| e.to_string()).unwrap_or_default()
        );
        let digest = hash_bytes("rush-git-meta-v2", key_input.as_bytes());
        let hex_bytes = digest.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.cache_dir
            .join("meta")
            .join(&hex[..2])
            .join(format!("{hex}.meta"))
    }

    pub(super) fn try_read_commit_meta_cache_only(
        &self,
        oid: &GitOid,
        subdir: Option<&str>,
        epoch_hint: Option<ApiEpoch>,
    ) -> Option<CachedCommitMeta> {
        let meta_path = self.meta_cache_path(oid, subdir, epoch_hint);
        let raw = fs::read(&meta_path).ok()?;
        let (content_hash, api_hash, commit_ts, manifest_bytes) = decode_commit_meta(&raw)?;
        Some(CachedCommitMeta {
            content_hash,
            api_hash,
            commit_ts,
            manifest_bytes,
            files: None,
        })
    }

    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    fn build_commit_meta_cached(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        oid: &GitOid,
        subdir: Option<&str>,
        epoch_hint: Option<ApiEpoch>,
        known_commit_ts: Option<u64>,
        commit_entries: Option<&[TreeBlobEntry]>,
    ) -> Result<CachedCommitMeta, GitError> {
        let files = match commit_entries {
            Some(entries) => self.read_tree_files_from_entries(mirror_dir, entries, subdir)?,
            None => self.read_tree_files(mirror_dir, oid, subdir)?,
        };
        let manifest_bytes = files
            .get("rush.pkg")
            .ok_or_else(|| GitError::ManifestMissing {
                url: url.to_string(),
                commit: oid.clone(),
                subdir: subdir.map(str::to_string),
            })?
            .clone();
        let content_hash = hash_source_tree(&files);
        let api_hash = std::str::from_utf8(&manifest_bytes)
            .ok()
            .and_then(|s| PackageManifest::parse(s).ok())
            .map(|parsed_manifest| {
                let epoch = epoch_hint.unwrap_or_else(|| parsed_manifest.version.api_epoch());
                crate::surface::extract_api_snapshot(&parsed_manifest, epoch, &files).api_hash()
            })
            .unwrap_or_else(|| hash_bytes("rush-git-manifest-api-v1", &manifest_bytes));
        let commit_ts = match known_commit_ts {
            Some(ts) => ts,
            None => self.commit_timestamp(mirror_dir, oid)?,
        };

        let meta_path = self.meta_cache_path(oid, subdir, epoch_hint);
        let encoded = encode_commit_meta(&content_hash, &api_hash, commit_ts, &manifest_bytes);
        let _ = write_atomic_file(&meta_path, &encoded);

        Ok(CachedCommitMeta {
            content_hash,
            api_hash,
            commit_ts,
            manifest_bytes,
            files: Some(files),
        })
    }

    fn workspace_index_cache_path(&self, oid: &GitOid) -> PathBuf {
        let digest = hash_bytes("rush-git-ws-v1", oid.as_str().as_bytes());
        let hex_bytes = digest.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.cache_dir
            .join("ws")
            .join(&hex[..2])
            .join(format!("{hex}.ws"))
    }

    pub(super) fn try_read_workspace_index_cache_only(
        &self,
        oid: &GitOid,
    ) -> Option<Vec<WorkspaceManifestEntry>> {
        let ws_path = self.workspace_index_cache_path(oid);
        let raw = fs::read(&ws_path).ok()?;
        decode_workspace_index(&raw)
    }

    #[allow(clippy::result_large_err)]
    pub(super) fn build_workspace_index_cached(
        &self,
        mirror_dir: &Path,
        oid: &GitOid,
        commit_entries: &[TreeBlobEntry],
    ) -> Result<Vec<WorkspaceManifestEntry>, GitError> {
        let mut root_blob: Option<String> = None;
        let mut candidate_manifests: Vec<(String, String, String)> = Vec::new();
        for e in commit_entries {
            if !e.is_blob || e.mode == "120000" || e.mode == "160000" {
                continue;
            }
            if e.path == "rush.pkg" {
                root_blob = Some(e.blob_oid.clone());
            } else if let Some(dir) = e.path.strip_suffix("/rush.pkg") {
                candidate_manifests.push((dir.to_string(), e.path.clone(), e.blob_oid.clone()));
            }
        }

        let mut entries = Vec::new();
        let mut workspace_members: Vec<String> = Vec::new();
        if let Some(root_oid) = root_blob {
            let fetched = read_blobs_batch(mirror_dir, &[("rush.pkg".to_string(), root_oid)])?;
            if let Some(root_bytes) = fetched.get("rush.pkg")
                && let Ok(root_str) = std::str::from_utf8(root_bytes)
            {
                if let Ok(members) = parse_workspace_members(root_str) {
                    workspace_members = members;
                }
                if let Ok(root_pkg) = PackageManifest::parse(root_str) {
                    entries.push(WorkspaceManifestEntry {
                        subdir: None,
                        package: root_pkg.name,
                        explicit_major: root_pkg.version_explicit.then_some(root_pkg.version.major),
                        flags: WS_FLAG_ROOT,
                    });
                }
            }
        }

        let mut to_fetch: Vec<(String, String)> = Vec::new();
        let mut selected_flags: BTreeMap<String, (String, u8)> = BTreeMap::new();
        for (dir, rel_path, blob_oid) in candidate_manifests {
            let mut flags = 0u8;
            if is_major_epoch_dir(&dir) {
                flags |= WS_FLAG_MAJOR_DIR;
            }
            if workspace_members
                .iter()
                .any(|pat| match_workspace_member(pat, &dir))
            {
                flags |= WS_FLAG_MEMBER;
            }
            if flags != 0 {
                selected_flags.insert(rel_path.clone(), (dir, flags));
                to_fetch.push((rel_path, blob_oid));
            }
        }

        if !to_fetch.is_empty() {
            let blobs = read_blobs_batch(mirror_dir, &to_fetch)?;
            for (rel_path, raw_manifest) in blobs {
                let Some((dir, flags)) = selected_flags.get(&rel_path) else {
                    continue;
                };
                if let Ok(src) = std::str::from_utf8(&raw_manifest)
                    && let Ok(member_pkg) = PackageManifest::parse(src)
                {
                    entries.push(WorkspaceManifestEntry {
                        subdir: Some(dir.clone()),
                        package: member_pkg.name,
                        explicit_major: member_pkg
                            .version_explicit
                            .then_some(member_pkg.version.major),
                        flags: *flags,
                    });
                }
            }
        }

        let ws_path = self.workspace_index_cache_path(oid);
        let encoded = encode_workspace_index(&entries);
        let _ = write_atomic_file(&ws_path, &encoded);

        Ok(entries)
    }

    #[allow(clippy::result_large_err)]
    fn read_workspace_index_cached(
        &self,
        mirror_dir: &Path,
        oid: &GitOid,
    ) -> Result<Vec<WorkspaceManifestEntry>, GitError> {
        if let Some(entries) = self.try_read_workspace_index_cache_only(oid) {
            return Ok(entries);
        }
        let commit_entries = self.list_commit_entries(mirror_dir, oid)?;
        self.build_workspace_index_cached(mirror_dir, oid, &commit_entries)
    }

    /// Discovers which subdirectory (or `None` for repo root) holds `target_pkg` at commit `oid`.
    ///
    /// Supports Go-style `v<MAJOR>/` folders for major epochs `>= 2` and monorepo
    /// `[workspace] members` discovery (backed by the batched `RWS1` workspace index cache).
    #[allow(clippy::result_large_err)]
    pub fn discover_package_subdir(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        oid: &GitOid,
        target_pkg: &PackageId,
        tag_version: Option<&Version>,
    ) -> Result<Option<String>, GitError> {
        let entries = self.read_workspace_index_cached(mirror_dir, oid)?;
        select_subdir_from_ws_entries(&entries, url, oid, target_pkg, tag_version)
    }

    /// Loads and validates `rush.pkg` and package files at `(url, subdir, oid)` using
    /// explicit version in `rush.pkg`.
    #[allow(clippy::result_large_err)]
    pub fn load_index_entry(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        subdir: Option<&str>,
        oid: &GitOid,
    ) -> Result<(IndexEntry, BTreeMap<String, Vec<u8>>), GitError> {
        self.load_index_entry_ex(mirror_dir, url, subdir, oid, None, None, None)
    }

    /// Full Git package loader supporting tag-derived versions, channel pseudo-versions,
    /// channel epoch validation, and intra-monorepo `path` dependency rewriting.
    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    pub fn load_index_entry_ex(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        subdir: Option<&str>,
        oid: &GitOid,
        tag_info: Option<(&str, &Version)>,
        channel: Option<&str>,
        tag_prefix: Option<&str>,
    ) -> Result<(IndexEntry, BTreeMap<String, Vec<u8>>), GitError> {
        let (entry, maybe_files) = self.load_index_entry_meta_only(
            mirror_dir, url, subdir, oid, tag_info, channel, tag_prefix, None, None,
        )?;
        let files = match maybe_files {
            Some(f) => f,
            None => self.read_tree_files(mirror_dir, oid, subdir)?,
        };
        Ok((entry, files))
    }

    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    pub(super) fn load_index_entry_meta_only(
        &self,
        mirror_dir: &Path,
        url: &GitUrl,
        subdir: Option<&str>,
        oid: &GitOid,
        tag_info: Option<(&str, &Version)>,
        channel: Option<&str>,
        tag_prefix: Option<&str>,
        known_commit_ts: Option<u64>,
        commit_entries: Option<&[TreeBlobEntry]>,
    ) -> Result<(IndexEntry, Option<PackageFileMap>), GitError> {
        let epoch_hint = tag_info
            .map(|(_, v)| v.api_epoch())
            .or_else(|| channel.and_then(parse_channel_epoch));
        let cached_meta = match self.try_read_commit_meta_cache_only(oid, subdir, epoch_hint) {
            Some(hit) => hit,
            None => self.build_commit_meta_cached(
                mirror_dir,
                url,
                oid,
                subdir,
                epoch_hint,
                known_commit_ts,
                commit_entries,
            )?,
        };
        let manifest_str = std::str::from_utf8(&cached_meta.manifest_bytes).map_err(|_| {
            GitError::ManifestInvalid {
                url: url.to_string(),
                commit: oid.clone(),
                message: "rush.pkg is not valid UTF-8".to_string(),
            }
        })?;
        let mut manifest =
            PackageManifest::parse(manifest_str).map_err(|e| GitError::ManifestInvalid {
                url: url.to_string(),
                commit: oid.clone(),
                message: e.to_string(),
            })?;
        manifest
            .validate_for_git_repo()
            .map_err(|errs| GitError::ManifestInvalid {
                url: url.to_string(),
                commit: oid.clone(),
                message: errs
                    .into_iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; "),
            })?;

        let published_at_secs = cached_meta.commit_ts;
        let resolved_version = if let Some((tag_name, tag_ver)) = tag_info {
            if manifest.version_explicit && &manifest.version != tag_ver {
                return Err(GitError::TagVersionMismatch {
                    package: manifest.name,
                    tag: tag_name.to_string(),
                    tag_version: tag_ver.clone(),
                    manifest_version: manifest.version,
                });
            }
            tag_ver.clone()
        } else if manifest.version_explicit {
            manifest.version.clone()
        } else {
            let base = self.nearest_ancestor_version_tag(mirror_dir, oid, subdir, tag_prefix)?;
            let base_ref = base.as_ref().map(|(v, o)| (v, o));
            synthesize_pseudo_version(base_ref, channel, oid, published_at_secs)
        };

        if let Some(ch) = channel
            && let Some(expected_epoch) = parse_channel_epoch(ch)
            && resolved_version.api_epoch() != expected_epoch
        {
            return Err(GitError::ChannelEpochMismatch {
                package: manifest.name,
                channel: ch.to_string(),
                expected_epoch,
                actual_version: resolved_version,
            });
        }

        // Re-check 0.x public dependency rule when version came from a tag.
        if !manifest.version_explicit && resolved_version.major >= 1 {
            for dep in &manifest.public_dependencies {
                for ep in dep.req.epochs() {
                    if matches!(ep, ApiEpoch::Zero(_)) {
                        return Err(GitError::ManifestInvalid {
                            url: url.to_string(),
                            commit: oid.clone(),
                            message: format!(
                                "stable package {} ({}) cannot expose pre-1.0 public dependency {} (epoch {})",
                                manifest.name, resolved_version, dep.package, ep
                            ),
                        });
                    }
                }
            }
        }

        // Rewrite intra-monorepo relative `path` dependencies to the same Git repository.
        let sentinel = Version::new(0, 0, 0);
        for dep in manifest
            .public_dependencies
            .iter_mut()
            .chain(manifest.dependencies.iter_mut())
        {
            if dep.git.is_none()
                && let Some(rel_path) = dep.path.take()
            {
                let dep_subdir = resolve_relative_subdir(subdir, &rel_path).map_err(|msg| {
                    GitError::ManifestInvalid {
                        url: url.to_string(),
                        commit: oid.clone(),
                        message: msg,
                    }
                })?;
                let uses_sentinel = matches!(&dep.req, VersionReq::Compatible(v) if v == &sentinel);
                let reference = if uses_sentinel {
                    GitRef::Rev(oid.clone())
                } else {
                    GitRef::Version(dep.req.clone())
                };
                dep.git = Some(GitDependencySpec {
                    url: url.clone(),
                    subdir: dep_subdir,
                    tag_prefix: None,
                    reference,
                });
            }
        }

        let api_hash = cached_meta.api_hash;
        let source = format_locked_git_source_with_channel(url, subdir, channel, oid);

        let entry = IndexEntry {
            package: manifest.name,
            version: resolved_version,
            source,
            content_hash: cached_meta.content_hash,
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
        Ok((entry, cached_meta.files))
    }

    /// Verifies that a locked Git package's `tag_name` still points to the locked commit
    /// (detecting force-pushed tag rewrites) and that its tree digest matches `content_hash`.
    #[allow(clippy::result_large_err)]
    pub fn verify_locked_tag(
        &self,
        locked: &LockedPackage,
        tag_name: &str,
    ) -> Result<(), GitError> {
        let parsed = parse_locked_git_source(&locked.source).ok_or_else(|| {
            GitError::InvalidUrl(format!("not a locked git source: '{}'", locked.source))
        })?;
        let url: GitUrl = parsed.url.parse()?;
        let mirror = self.sync_repo(&url)?;
        let remote_commit = self.resolve_ref(&mirror, &url, &GitRef::Tag(tag_name.to_string()))?;
        if remote_commit != parsed.commit {
            return Err(GitError::TagMoved {
                package: locked.id.clone(),
                tag: tag_name.to_string(),
                locked_commit: parsed.commit,
                remote_commit,
            });
        }
        let files = self.read_tree_files(&mirror, &parsed.commit, parsed.subdir.as_deref())?;
        let actual = hash_source_tree(&files);
        if actual != locked.content_hash {
            return Err(GitError::ContentMismatch {
                package: locked.id.clone(),
                commit: parsed.commit,
                expected: locked.content_hash,
                actual,
            });
        }
        Ok(())
    }

    /// Verifies the cryptographic signature (`git verify-tag`) on `tag_name` in `mirror_dir`.
    #[allow(clippy::result_large_err)]
    pub fn verify_tag_signature(&self, mirror_dir: &Path, tag_name: &str) -> Result<(), GitError> {
        run_git(
            None,
            [
                "--git-dir",
                mirror_dir.to_string_lossy().as_ref(),
                "verify-tag",
                "--",
                tag_name,
            ],
        )?;
        Ok(())
    }
}

#[allow(clippy::result_large_err)]
fn parse_ls_tree_entries(raw: &[u8], tree_spec: &str) -> Result<Vec<TreeBlobEntry>, GitError> {
    let mut entries = Vec::new();
    for entry in raw.split(|b| *b == 0) {
        if entry.is_empty() {
            continue;
        }
        let tab_pos =
            entry
                .iter()
                .position(|b| *b == b'\t')
                .ok_or_else(|| GitError::CommandFailed {
                    args: format!("ls-tree {tree_spec}"),
                    stderr: "malformed ls-tree record missing tab".to_string(),
                })?;
        let meta = std::str::from_utf8(&entry[..tab_pos]).map_err(|_| GitError::CommandFailed {
            args: format!("ls-tree {tree_spec}"),
            stderr: "non-UTF-8 ls-tree metadata".to_string(),
        })?;
        let rel_path =
            std::str::from_utf8(&entry[tab_pos + 1..]).map_err(|_| GitError::CommandFailed {
                args: format!("ls-tree {tree_spec}"),
                stderr: "non-UTF-8 file path in git tree".to_string(),
            })?;
        let mut parts = meta.split_whitespace();
        let mode = parts.next().unwrap_or("");
        let obj_type = parts.next().unwrap_or("");
        let blob_oid = parts.next().unwrap_or("");
        entries.push(TreeBlobEntry {
            mode: mode.to_string(),
            is_blob: obj_type == "blob",
            path: rel_path.to_string(),
            blob_oid: blob_oid.to_string(),
        });
    }
    Ok(entries)
}

#[allow(clippy::result_large_err)]
pub(super) fn select_subdir_from_ws_entries(
    entries: &[WorkspaceManifestEntry],
    url: &GitUrl,
    oid: &GitOid,
    target_pkg: &PackageId,
    tag_version: Option<&Version>,
) -> Result<Option<String>, GitError> {
    let root_entry = entries.iter().find(|e| e.flags & WS_FLAG_ROOT != 0);

    // 1. Go-style v<MAJOR>/ subdirectory if requested tag has major >= 2.
    if let Some(tv) = tag_version
        && tv.major >= 2
    {
        let major_sub = format!("v{}", tv.major);
        if let Some(major_entry) = entries.iter().find(|e| {
            e.flags & WS_FLAG_MAJOR_DIR != 0
                && e.subdir.as_deref() == Some(major_sub.as_str())
                && &e.package == target_pkg
        }) {
            let root_already_matches_major = root_entry.is_some_and(|rp| {
                &rp.package == target_pkg && rp.explicit_major.is_some_and(|m| m >= tv.major)
            });
            if !root_already_matches_major {
                return Ok(major_entry.subdir.clone());
            }
        }
    }

    // 2. Root package matches target_pkg directly.
    if let Some(rp) = root_entry
        && &rp.package == target_pkg
    {
        return Ok(None);
    }

    // 3. Monorepo [workspace] members discovery.
    if let Some(member) = entries
        .iter()
        .find(|e| e.flags & WS_FLAG_MEMBER != 0 && &e.package == target_pkg)
    {
        return Ok(member.subdir.clone());
    }

    Err(GitError::ManifestMissing {
        url: url.to_string(),
        commit: oid.clone(),
        subdir: None,
    })
}

fn is_major_epoch_dir(dir: &str) -> bool {
    let Some(num_str) = dir.strip_prefix('v') else {
        return false;
    };
    !num_str.is_empty()
        && num_str.bytes().all(|b| b.is_ascii_digit())
        && num_str.parse::<u64>().is_ok_and(|n| n >= 2)
}

pub(crate) fn match_workspace_member(pattern: &str, dir: &str) -> bool {
    let pat = pattern.trim_end_matches('/');
    if pat == "**" {
        return !dir.is_empty();
    }
    if let Some(prefix) = pat.strip_suffix("/**") {
        return dir
            .strip_prefix(prefix)
            .and_then(|r| r.strip_prefix('/'))
            .is_some_and(|rest| !rest.is_empty());
    }
    if let Some(prefix) = pat.strip_suffix("/*") {
        let Some(rest) = dir.strip_prefix(prefix) else {
            return false;
        };
        let Some(leaf) = rest.strip_prefix('/') else {
            return false;
        };
        !leaf.is_empty() && !leaf.contains('/')
    } else {
        pat == dir
    }
}

#[allow(clippy::result_large_err)]
fn read_blobs_batch(
    mirror_dir: &Path,
    blobs: &[(String, String)],
) -> Result<BTreeMap<String, Vec<u8>>, GitError> {
    let mut child = Command::new(git_binary())
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--git-dir",
            mirror_dir.to_string_lossy().as_ref(),
            "cat-file",
            "--batch",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| GitError::CommandFailed {
            args: "cat-file --batch".to_string(),
            stderr: e.to_string(),
        })?;

    let mut stdin = child.stdin.take().ok_or_else(|| GitError::CommandFailed {
        args: "cat-file --batch".to_string(),
        stderr: "missing stdin pipe".to_string(),
    })?;
    let stdout = child.stdout.take().ok_or_else(|| GitError::CommandFailed {
        args: "cat-file --batch".to_string(),
        stderr: "missing stdout pipe".to_string(),
    })?;
    let mut stderr = child.stderr.take();

    let files_result: Result<BTreeMap<String, Vec<u8>>, GitError> = std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for (_, oid) in blobs {
                writeln!(stdin, "{oid}")?;
            }
            stdin.flush()?;
            drop(stdin);
            Ok(())
        });

        let mut reader = BufReader::new(stdout);
        let mut files = BTreeMap::new();
        for (rel_path, expected_oid) in blobs {
            let mut header = String::new();
            let read_n = reader
                .read_line(&mut header)
                .map_err(|e| GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: e.to_string(),
                })?;
            if read_n == 0 {
                return Err(GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: format!("unexpected EOF reading blob {expected_oid}"),
                });
            }
            let header_trimmed = header.trim_end_matches(['\r', '\n']);
            let parts: Vec<&str> = header_trimmed.split_whitespace().collect();
            if parts.len() != 3 || parts[1] != "blob" {
                return Err(GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: format!("unexpected cat-file header '{header_trimmed}'"),
                });
            }
            let size: usize = parts[2].parse().map_err(|_| GitError::CommandFailed {
                args: "cat-file --batch".to_string(),
                stderr: format!("invalid blob size in '{header_trimmed}'"),
            })?;
            let mut buf = vec![0u8; size];
            reader
                .read_exact(&mut buf)
                .map_err(|e| GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: e.to_string(),
                })?;
            let mut nl = [0u8; 1];
            reader
                .read_exact(&mut nl)
                .map_err(|e| GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: e.to_string(),
                })?;
            files.insert(rel_path.clone(), buf);
        }

        match writer.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                return Err(GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: format!("stdin write error: {e}"),
                });
            }
            Err(_) => {
                return Err(GitError::CommandFailed {
                    args: "cat-file --batch".to_string(),
                    stderr: "cat-file writer thread panicked".to_string(),
                });
            }
        }
        Ok(files)
    });

    let mut err_buf = String::new();
    if let Some(mut se) = stderr.take() {
        let _ = se.read_to_string(&mut err_buf);
    }
    let status = child.wait().map_err(|e| GitError::CommandFailed {
        args: "cat-file --batch".to_string(),
        stderr: e.to_string(),
    })?;
    if !status.success() {
        return Err(GitError::CommandFailed {
            args: "cat-file --batch".to_string(),
            stderr: err_buf.trim().to_string(),
        });
    }
    files_result
}

fn encode_commit_meta(
    content_hash: &ContentHash,
    api_hash: &ContentHash,
    commit_ts: u64,
    manifest: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 32 + 32 + 8 + 8 + manifest.len());
    out.extend_from_slice(b"RGM2");
    out.extend_from_slice(content_hash.as_bytes());
    out.extend_from_slice(api_hash.as_bytes());
    out.extend_from_slice(&commit_ts.to_le_bytes());
    out.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
    out.extend_from_slice(manifest);
    out
}

fn decode_commit_meta(raw: &[u8]) -> Option<(ContentHash, ContentHash, u64, Vec<u8>)> {
    if raw.len() < 84 || &raw[..4] != b"RGM2" {
        return None;
    }
    let mut content_bytes = [0u8; 32];
    content_bytes.copy_from_slice(&raw[4..36]);
    let mut api_bytes = [0u8; 32];
    api_bytes.copy_from_slice(&raw[36..68]);
    let ts = u64::from_le_bytes(raw[68..76].try_into().ok()?);
    let len = usize::try_from(u64::from_le_bytes(raw[76..84].try_into().ok()?)).ok()?;
    if raw.len() != 84 + len {
        return None;
    }
    Some((
        ContentHash::from_bytes(content_bytes),
        ContentHash::from_bytes(api_bytes),
        ts,
        raw[84..].to_vec(),
    ))
}

fn encode_workspace_index(entries: &[WorkspaceManifestEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + entries.len() * 48);
    out.extend_from_slice(b"RWS1");
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for entry in entries {
        out.push(entry.flags);
        match entry.explicit_major {
            Some(major) => {
                out.push(1);
                out.extend_from_slice(&major.to_le_bytes());
            }
            None => {
                out.push(0);
                out.extend_from_slice(&0u64.to_le_bytes());
            }
        }
        match &entry.subdir {
            Some(sub) => {
                out.push(1);
                let bytes = sub.as_bytes();
                out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(bytes);
            }
            None => {
                out.push(0);
                out.extend_from_slice(&0u32.to_le_bytes());
            }
        }
        let pkg_str = entry.package.to_string();
        let pkg_bytes = pkg_str.as_bytes();
        out.extend_from_slice(&(pkg_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(pkg_bytes);
    }
    out
}

fn decode_workspace_index(raw: &[u8]) -> Option<Vec<WorkspaceManifestEntry>> {
    if raw.len() < 8 || &raw[..4] != b"RWS1" {
        return None;
    }
    let count = usize::try_from(u32::from_le_bytes(raw[4..8].try_into().ok()?)).ok()?;
    let mut pos = 8usize;
    let mut entries = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        if pos + 1 + 9 + 5 > raw.len() {
            return None;
        }
        let flags = raw[pos];
        pos += 1;
        let has_major = raw[pos];
        pos += 1;
        let major_val = u64::from_le_bytes(raw[pos..pos + 8].try_into().ok()?);
        pos += 8;
        let explicit_major = match has_major {
            0 => None,
            1 => Some(major_val),
            _ => return None,
        };
        let has_sub = raw[pos];
        pos += 1;
        let sub_len =
            usize::try_from(u32::from_le_bytes(raw[pos..pos + 4].try_into().ok()?)).ok()?;
        pos += 4;
        if pos + sub_len + 4 > raw.len() {
            return None;
        }
        let subdir = match has_sub {
            0 => {
                if sub_len != 0 {
                    return None;
                }
                None
            }
            1 => {
                let s = std::str::from_utf8(&raw[pos..pos + sub_len])
                    .ok()?
                    .to_string();
                pos += sub_len;
                Some(s)
            }
            _ => return None,
        };
        let pkg_len =
            usize::try_from(u32::from_le_bytes(raw[pos..pos + 4].try_into().ok()?)).ok()?;
        pos += 4;
        if pos + pkg_len > raw.len() {
            return None;
        }
        let pkg_str = std::str::from_utf8(&raw[pos..pos + pkg_len]).ok()?;
        pos += pkg_len;
        let package: PackageId = pkg_str.parse().ok()?;
        entries.push(WorkspaceManifestEntry {
            subdir,
            package,
            explicit_major,
            flags,
        });
    }
    if pos != raw.len() {
        return None;
    }
    Some(entries)
}

static GIT_BIN: OnceLock<PathBuf> = OnceLock::new();

fn git_binary() -> &'static Path {
    GIT_BIN
        .get_or_init(|| {
            let path_git = env::var_os("PATH").and_then(|paths| {
                env::split_paths(&paths)
                    .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
                    .find(|p| p.is_file())
            });
            #[cfg(target_os = "macos")]
            if path_git.as_deref() == Some(Path::new("/usr/bin/git"))
                && let Ok(out) = Command::new("xcrun").args(["--find", "git"]).output()
                && out.status.success()
            {
                let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !resolved.is_empty() {
                    let p = PathBuf::from(resolved);
                    if p.is_file() {
                        return p;
                    }
                }
            }
            path_git.unwrap_or_else(|| PathBuf::from("git"))
        })
        .as_path()
}

#[allow(clippy::result_large_err)]
pub(super) fn run_git<'a>(
    cwd: Option<&Path>,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<String, GitError> {
    let bytes = run_git_bytes(cwd, args)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[allow(clippy::result_large_err)]
fn run_git_bytes<'a>(
    cwd: Option<&Path>,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<u8>, GitError> {
    let args_vec: Vec<&str> = args.into_iter().collect();
    let mut cmd = Command::new(git_binary());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(&args_vec);
    let output = cmd.output().map_err(|e| GitError::CommandFailed {
        args: args_vec.join(" "),
        stderr: e.to_string(),
    })?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            args: args_vec.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_globs_codec_and_partial_clone_urls() {
        assert!(match_workspace_member("packages/geom", "packages/geom"));
        assert!(!match_workspace_member("packages/geom", "packages/math"));
        assert!(match_workspace_member("packages/*", "packages/geom"));
        assert!(!match_workspace_member(
            "packages/*",
            "packages/crates/core"
        ));
        assert!(match_workspace_member(
            "packages/**",
            "packages/crates/core"
        ));
        assert!(match_workspace_member("packages/**", "packages/geom"));
        assert!(!match_workspace_member("packages/**", "packages"));
        assert!(match_workspace_member("**", "a/b/c"));

        let ws_entries = vec![
            WorkspaceManifestEntry {
                subdir: None,
                package: "@mono/root".parse().unwrap(),
                explicit_major: Some(1),
                flags: WS_FLAG_ROOT,
            },
            WorkspaceManifestEntry {
                subdir: Some("packages/crates/core".to_string()),
                package: "@studio/core".parse().unwrap(),
                explicit_major: None,
                flags: WS_FLAG_MEMBER,
            },
        ];
        let encoded_ws = encode_workspace_index(&ws_entries);
        assert_eq!(decode_workspace_index(&encoded_ws), Some(ws_entries));

        assert!(supports_partial_clone_url(
            &"https://github.com/rush-lang/math.git".parse().unwrap()
        ));
        assert!(supports_partial_clone_url(
            &"file:///tmp/repo".parse().unwrap()
        ));
        assert!(supports_partial_clone_url(
            &"git@github.com:rush-lang/math.git".parse().unwrap()
        ));
        assert!(!supports_partial_clone_url(
            &"/tmp/local-repo".parse().unwrap()
        ));
    }
}
