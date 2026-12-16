use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::bundle::SourceProvider;
use crate::core::{PackageId, Version};
use crate::manifest::DependencySpec;
use crate::resolver::{InMemoryIndex, IndexEntry, PackageIndex};

use super::store::{
    GitStore, PackageFileMap, TagCommitRecord, TreeBlobEntry, WS_FLAG_MEMBER,
    WorkspaceManifestEntry, run_git, select_subdir_from_ws_entries,
};
use super::types::{
    GitError, GitOid, GitRef, GitUrl, parse_channel_epoch, parse_git_version_tag,
    parse_git_version_tag_for_package,
};

type FileTreeCache = BTreeMap<(PackageId, Version), PackageFileMap>;
type LazyLocationCache = BTreeMap<(PackageId, Version), (PathBuf, Option<String>, GitOid)>;
type SyncedRepoCache = BTreeMap<String, PathBuf>;
type RepoTagCache = BTreeMap<PathBuf, Vec<TagCommitRecord>>;
type HeadWorkspaceCache = BTreeMap<PathBuf, Option<Vec<WorkspaceManifestEntry>>>;
type CommitEntryCache = BTreeMap<(PathBuf, GitOid), Vec<TreeBlobEntry>>;
type VersionedTagRecord = (Version, String, GitOid, Option<u64>);

/// Unified [`PackageIndex`] and [`SourceProvider`] backed by local/remote Git repositories
/// and an optional fallback [`InMemoryIndex`] for registry packages.
#[derive(Debug)]
pub struct GitPackageIndex {
    store: GitStore,
    fallback: InMemoryIndex,
    cached_trees: Mutex<FileTreeCache>,
    lazy_locations: Mutex<LazyLocationCache>,
    synced_repos: Mutex<SyncedRepoCache>,
    repo_tags: Mutex<RepoTagCache>,
    head_workspaces: Mutex<HeadWorkspaceCache>,
    commit_entries: Mutex<CommitEntryCache>,
    sync_count: AtomicU64,
    last_error: Mutex<Option<GitError>>,
}

impl GitPackageIndex {
    /// Creates a `GitPackageIndex` using `cache_dir` for bare mirrors.
    pub fn new(cache_dir: PathBuf) -> Self {
        Self::with_store(GitStore::new(cache_dir))
    }

    /// Creates a `GitPackageIndex` backed by an explicit [`GitStore`].
    pub fn with_store(store: GitStore) -> Self {
        Self {
            store,
            fallback: InMemoryIndex::new(),
            cached_trees: Mutex::new(BTreeMap::new()),
            lazy_locations: Mutex::new(BTreeMap::new()),
            synced_repos: Mutex::new(BTreeMap::new()),
            repo_tags: Mutex::new(BTreeMap::new()),
            head_workspaces: Mutex::new(BTreeMap::new()),
            commit_entries: Mutex::new(BTreeMap::new()),
            sync_count: AtomicU64::new(0),
            last_error: Mutex::new(None),
        }
    }

    /// Creates a `GitPackageIndex` with an additional fallback [`InMemoryIndex`].
    pub fn with_fallback(cache_dir: PathBuf, fallback: InMemoryIndex) -> Self {
        Self {
            store: GitStore::new(cache_dir),
            fallback,
            cached_trees: Mutex::new(BTreeMap::new()),
            lazy_locations: Mutex::new(BTreeMap::new()),
            synced_repos: Mutex::new(BTreeMap::new()),
            repo_tags: Mutex::new(BTreeMap::new()),
            head_workspaces: Mutex::new(BTreeMap::new()),
            commit_entries: Mutex::new(BTreeMap::new()),
            sync_count: AtomicU64::new(0),
            last_error: Mutex::new(None),
        }
    }

    /// Returns the underlying [`GitStore`].
    pub fn store(&self) -> &GitStore {
        &self.store
    }

    /// Returns the number of distinct repository sync operations performed by this index instance.
    pub fn repo_sync_count(&self) -> u64 {
        self.sync_count.load(Ordering::Relaxed)
    }

    /// Returns the last [`GitError`] encountered during index lookup, if any.
    pub fn take_last_error(&self) -> Option<GitError> {
        self.last_error.lock().expect("mutex").take()
    }

    fn record_error(&self, err: GitError) {
        *self.last_error.lock().expect("mutex") = Some(err);
    }

    #[allow(clippy::result_large_err)]
    fn sync_repo_once(&self, url: &GitUrl) -> Result<PathBuf, GitError> {
        let key = url.canonical();
        if let Some(mirror) = self.synced_repos.lock().expect("mutex").get(&key).cloned() {
            return Ok(mirror);
        }
        let mirror = self.store.sync_repo(url)?;
        self.sync_count.fetch_add(1, Ordering::Relaxed);
        self.synced_repos
            .lock()
            .expect("mutex")
            .insert(key, mirror.clone());
        Ok(mirror)
    }

    #[allow(clippy::result_large_err)]
    fn ensure_repo_tags(&self, mirror: &Path) -> Result<Vec<TagCommitRecord>, GitError> {
        if let Some(existing) = self.repo_tags.lock().expect("mutex").get(mirror).cloned() {
            return Ok(existing);
        }
        let loaded = self.store.list_all_tag_commits(mirror)?;
        self.repo_tags
            .lock()
            .expect("mutex")
            .insert(mirror.to_path_buf(), loaded.clone());
        Ok(loaded)
    }

    #[allow(clippy::result_large_err)]
    fn cached_version_tags(
        &self,
        mirror: &Path,
        subdir: Option<&str>,
        tag_prefix: Option<&str>,
        fallback_pkg_name: Option<&str>,
    ) -> Result<Vec<VersionedTagRecord>, GitError> {
        let raw_tags = self.ensure_repo_tags(mirror)?;

        let mut results = Vec::new();
        for (tag_name, oid, ts) in raw_tags {
            let parsed = if subdir.is_none() && tag_prefix.is_none() {
                match fallback_pkg_name {
                    Some(pkg_name) => parse_git_version_tag_for_package(&tag_name, pkg_name),
                    None => parse_git_version_tag(&tag_name, None, None),
                }
            } else {
                parse_git_version_tag(&tag_name, subdir, tag_prefix)
            };
            if let Some(ver) = parsed {
                results.push((ver, tag_name, oid, ts));
            }
        }
        results.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(results)
    }

    #[allow(clippy::result_large_err)]
    fn commit_entries_once(
        &self,
        mirror: &Path,
        oid: &GitOid,
    ) -> Result<Vec<TreeBlobEntry>, GitError> {
        let key = (mirror.to_path_buf(), oid.clone());
        if let Some(existing) = self
            .commit_entries
            .lock()
            .expect("mutex")
            .get(&key)
            .cloned()
        {
            return Ok(existing);
        }
        let loaded = self.store.list_commit_entries(mirror, oid)?;
        self.commit_entries
            .lock()
            .expect("mutex")
            .insert(key, loaded.clone());
        Ok(loaded)
    }

    #[allow(clippy::result_large_err)]
    fn discover_package_subdir_cached(
        &self,
        mirror: &Path,
        url: &GitUrl,
        oid: &GitOid,
        target_pkg: &PackageId,
        tag_version: Option<&Version>,
    ) -> Result<Option<String>, GitError> {
        let ws_entries = match self.store.try_read_workspace_index_cache_only(oid) {
            Some(hit) => hit,
            None => {
                let commit_entries = self.commit_entries_once(mirror, oid)?;
                self.store
                    .build_workspace_index_cached(mirror, oid, &commit_entries)?
            }
        };
        select_subdir_from_ws_entries(&ws_entries, url, oid, target_pkg, tag_version)
    }

    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    fn load_entry_cached(
        &self,
        mirror: &Path,
        url: &GitUrl,
        subdir: Option<&str>,
        oid: &GitOid,
        tag_info: Option<(&str, &Version)>,
        channel: Option<&str>,
        tag_prefix: Option<&str>,
        known_commit_ts: Option<u64>,
    ) -> Result<(IndexEntry, Option<PackageFileMap>), GitError> {
        let epoch_hint = tag_info
            .map(|(_, v)| v.api_epoch())
            .or_else(|| channel.and_then(parse_channel_epoch));
        if self
            .store
            .try_read_commit_meta_cache_only(oid, subdir, epoch_hint)
            .is_some()
        {
            return self.store.load_index_entry_meta_only(
                mirror,
                url,
                subdir,
                oid,
                tag_info,
                channel,
                tag_prefix,
                known_commit_ts,
                None,
            );
        }
        let commit_entries = self.commit_entries_once(mirror, oid)?;
        self.store.load_index_entry_meta_only(
            mirror,
            url,
            subdir,
            oid,
            tag_info,
            channel,
            tag_prefix,
            known_commit_ts,
            Some(&commit_entries),
        )
    }

    fn head_subdir_hint(&self, mirror: &Path, target_pkg: &PackageId) -> Option<String> {
        let entries_opt = {
            let existing = self
                .head_workspaces
                .lock()
                .expect("mutex")
                .get(mirror)
                .cloned();
            if let Some(cached) = existing {
                cached
            } else {
                let loaded = run_git(
                    None,
                    [
                        "--git-dir",
                        mirror.to_string_lossy().as_ref(),
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "HEAD^{commit}",
                    ],
                )
                .ok()
                .and_then(|s| s.trim().parse::<GitOid>().ok())
                .and_then(|oid| {
                    match self.store.try_read_workspace_index_cache_only(&oid) {
                        Some(hit) => Some(hit),
                        None => {
                            let commit_entries = self.commit_entries_once(mirror, &oid).ok()?;
                            self.store
                                .build_workspace_index_cached(mirror, &oid, &commit_entries)
                                .ok()
                        }
                    }
                });
                self.head_workspaces
                    .lock()
                    .expect("mutex")
                    .insert(mirror.to_path_buf(), loaded.clone());
                loaded
            }
        };

        let entries = entries_opt?;
        entries
            .into_iter()
            .find(|e| e.flags & WS_FLAG_MEMBER != 0 && &e.package == target_pkg)
            .and_then(|e| e.subdir)
    }

    #[allow(clippy::result_large_err)]
    fn load_git_candidates(&self, dep: &DependencySpec) -> Result<Vec<IndexEntry>, GitError> {
        let Some(git) = &dep.git else {
            return Ok(self.fallback.versions(&dep.package));
        };
        let mirror = self.sync_repo_once(&git.url)?;
        let explicit_subdir = git.subdir.as_deref();
        let pkg_name = dep.package.name();

        let mut entries = Vec::new();
        let mut cache = self.cached_trees.lock().expect("mutex");
        let mut lazy = self.lazy_locations.lock().expect("mutex");

        let mut record_entry = |entry: IndexEntry,
                                maybe_files: Option<BTreeMap<String, Vec<u8>>>,
                                mirror_path: &Path,
                                sub: Option<String>,
                                commit_oid: GitOid| {
            let k = (entry.package.clone(), entry.version.clone());
            if let Some(files) = maybe_files {
                cache.insert(k, files);
            } else {
                lazy.insert(k, (mirror_path.to_path_buf(), sub, commit_oid));
            }
            entries.push(entry);
        };

        match &git.reference {
            GitRef::Version(req) => {
                let raw_tags = self.ensure_repo_tags(&mirror)?;
                let has_slash_tag = raw_tags.iter().any(|(name, _, _)| name.contains('/'));
                let head_hint = if explicit_subdir.is_none() && has_slash_tag {
                    self.head_subdir_hint(&mirror, &dep.package)
                } else {
                    None
                };
                let all_tags = if let Some(sub) = explicit_subdir {
                    self.cached_version_tags(&mirror, Some(sub), git.tag_prefix.as_deref(), None)?
                } else if let Some(hsub) = head_hint.as_deref() {
                    let mut list = self.cached_version_tags(
                        &mirror,
                        Some(hsub),
                        git.tag_prefix.as_deref(),
                        None,
                    )?;
                    let leaf = hsub.rsplit('/').next().unwrap_or(hsub);
                    if leaf != pkg_name && git.tag_prefix.is_none() {
                        let extra =
                            self.cached_version_tags(&mirror, Some(pkg_name), None, None)?;
                        let mut seen: BTreeSet<(String, GitOid)> = list
                            .iter()
                            .map(|(_, name, oid, _)| (name.clone(), oid.clone()))
                            .collect();
                        for item in extra {
                            if seen.insert((item.1.clone(), item.2.clone())) {
                                list.push(item);
                            }
                        }
                        list.sort_by(|a, b| a.0.cmp(&b.0));
                    }
                    list
                } else {
                    self.cached_version_tags(
                        &mirror,
                        None,
                        git.tag_prefix.as_deref(),
                        Some(pkg_name),
                    )?
                };

                // Pre-filter to tags satisfying `req` unless none match (preserve rejection reasons).
                let matching: Vec<_> = all_tags
                    .iter()
                    .filter(|(ver, _, _, _)| req.matches(ver))
                    .cloned()
                    .collect();
                let tags = if matching.is_empty() {
                    all_tags
                } else {
                    matching
                };

                for (tag_ver, tag_name, oid, known_ts) in tags {
                    let discovered_sub = match explicit_subdir {
                        Some(sub) => Some(sub.to_string()),
                        None => match self.discover_package_subdir_cached(
                            &mirror,
                            &git.url,
                            &oid,
                            &dep.package,
                            Some(&tag_ver),
                        ) {
                            Ok(sub) => sub,
                            Err(GitError::ManifestMissing { .. }) => continue,
                            Err(err) => return Err(err),
                        },
                    };

                    let res = self.load_entry_cached(
                        &mirror,
                        &git.url,
                        discovered_sub.as_deref(),
                        &oid,
                        Some((&tag_name, &tag_ver)),
                        None,
                        git.tag_prefix.as_deref(),
                        known_ts,
                    );
                    match res {
                        Ok((entry, maybe_files)) => {
                            if entry.package != dep.package {
                                continue;
                            }
                            record_entry(entry, maybe_files, &mirror, discovered_sub, oid);
                        }
                        Err(GitError::ManifestMissing { .. }) => {
                            // Tag predates this subdirectory in the monorepo: skip cleanly.
                            continue;
                        }
                        Err(GitError::CommandFailed { .. }) if explicit_subdir.is_some() => {
                            // Subdir didn't exist yet at this historical tag: skip cleanly.
                            continue;
                        }
                        Err(err @ GitError::TagVersionMismatch { .. }) => {
                            self.record_error(err);
                            continue;
                        }
                        Err(err) => return Err(err),
                    }
                }
            }
            GitRef::Channel(ch) => {
                let oid = self.store.resolve_ref(&mirror, &git.url, &git.reference)?;
                let discovered_sub = match explicit_subdir {
                    Some(sub) => Some(sub.to_string()),
                    None => self.discover_package_subdir_cached(
                        &mirror,
                        &git.url,
                        &oid,
                        &dep.package,
                        None,
                    )?,
                };
                let (entry, maybe_files) = self.load_entry_cached(
                    &mirror,
                    &git.url,
                    discovered_sub.as_deref(),
                    &oid,
                    None,
                    Some(ch.as_str()),
                    git.tag_prefix.as_deref(),
                    None,
                )?;
                if entry.package == dep.package {
                    record_entry(entry, maybe_files, &mirror, discovered_sub, oid);
                }
            }
            GitRef::Tag(_) | GitRef::Rev(_) => {
                let oid = self.store.resolve_ref(&mirror, &git.url, &git.reference)?;
                let tag_info = if let GitRef::Tag(tag_name) = &git.reference {
                    let parsed_ver = if explicit_subdir.is_none() && git.tag_prefix.is_none() {
                        parse_git_version_tag_for_package(tag_name, pkg_name)
                    } else {
                        parse_git_version_tag(
                            tag_name,
                            explicit_subdir.or(Some(pkg_name)),
                            git.tag_prefix.as_deref(),
                        )
                    };
                    parsed_ver.map(|v| (tag_name.as_str(), v))
                } else {
                    None
                };
                let discovered_sub = match explicit_subdir {
                    Some(sub) => Some(sub.to_string()),
                    None => self.discover_package_subdir_cached(
                        &mirror,
                        &git.url,
                        &oid,
                        &dep.package,
                        tag_info.as_ref().map(|(_, v)| v),
                    )?,
                };
                let (entry, maybe_files) = self.load_entry_cached(
                    &mirror,
                    &git.url,
                    discovered_sub.as_deref(),
                    &oid,
                    tag_info.as_ref().map(|(n, v)| (*n, v)),
                    None,
                    git.tag_prefix.as_deref(),
                    None,
                )?;
                if entry.package == dep.package {
                    record_entry(entry, maybe_files, &mirror, discovered_sub, oid);
                }
            }
        }
        Ok(entries)
    }
}

impl PackageIndex for GitPackageIndex {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        self.fallback.versions(package)
    }

    fn versions_for_dep(&self, dep: &DependencySpec) -> Vec<IndexEntry> {
        match self.load_git_candidates(dep) {
            Ok(list) => list,
            Err(err) => {
                self.record_error(err);
                Vec::new()
            }
        }
    }
}

impl SourceProvider for GitPackageIndex {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        let key = (pkg.clone(), version.clone());
        if let Some(files) = self.cached_trees.lock().expect("mutex").get(&key).cloned() {
            return Some(files);
        }
        let loc = self
            .lazy_locations
            .lock()
            .expect("mutex")
            .get(&key)
            .cloned();
        if let Some((mirror, sub, oid)) = loc {
            let cached_entries = self
                .commit_entries
                .lock()
                .expect("mutex")
                .get(&(mirror.clone(), oid.clone()))
                .cloned();
            let res = match cached_entries {
                Some(entries) => {
                    self.store
                        .read_tree_files_from_entries(&mirror, &entries, sub.as_deref())
                }
                None => self.store.read_tree_files(&mirror, &oid, sub.as_deref()),
            };
            match res {
                Ok(files) => {
                    self.cached_trees
                        .lock()
                        .expect("mutex")
                        .insert(key, files.clone());
                    return Some(files);
                }
                Err(err) => {
                    self.record_error(err);
                }
            }
        }
        None
    }
}
