//! Hybrid MVS dependency resolver with PubGrub-style conflict proof trees,
//! cooldown/yank/advisory filtering, cycle checks, transactionality closure, and capability auditing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::core::{ApiEpoch, CapabilitySet, PackageId, Version, VersionReq};
use crate::git::{GitRef, canonical_source_origin_cow};
use crate::hash::ContentHash;
use crate::manifest::{
    DependencySpec, LockedDep, LockedPackage, Lockfile, ManifestError, PackageManifest,
};

/// Security advisory attached to an index entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advisory {
    /// Advisory identifier (e.g. `"RUSH-SA-2026-004"` or CVE).
    pub id: String,
    /// Severity label (`"low"`, `"medium"`, `"high"`, `"critical"`).
    pub severity: String,
    /// Short summary.
    pub summary: String,
}

/// Metadata for a single published package version in the Sparse Index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    /// Package identifier.
    pub package: PackageId,
    /// Exact version of this release.
    pub version: Version,
    /// Registry source descriptor.
    pub source: String,
    /// Canonical source tree hash.
    pub content_hash: ContentHash,
    /// Public API snapshot hash.
    pub api_hash: ContentHash,
    /// `StateValue` schema epoch.
    pub state_epoch: u32,
    /// Minimum Rush language version required by this release.
    pub lang_min: Option<Version>,
    /// Unix timestamp (seconds) when published.
    pub published_at_secs: u64,
    /// Transactional contract flag.
    pub transactional: bool,
    /// Whether only one `ApiEpoch` of this package may appear in a graph.
    pub singleton: bool,
    /// Entry module path inside the package (default `"src/lib.r"`).
    pub entry: String,
    /// Required host capabilities.
    pub capabilities: CapabilitySet,
    /// Public dependencies.
    pub public_deps: Vec<DependencySpec>,
    /// Private dependencies.
    pub deps: Vec<DependencySpec>,
    /// Yank reason if yanked.
    pub yanked: Option<String>,
    /// Known security advisories affecting this version.
    pub advisories: Vec<Advisory>,
}

/// Read-only index interface queried by the resolver.
pub trait PackageIndex {
    /// Returns all known published versions for `package`.
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry>;

    /// Returns candidate versions for a specific dependency edge (e.g. a Git repository).
    fn versions_for_dep(&self, dep: &DependencySpec) -> Vec<IndexEntry> {
        self.versions(&dep.package)
    }
}

/// Simple in-memory [`PackageIndex`] implementation for tests and offline resolution.
#[derive(Clone, Debug, Default)]
pub struct InMemoryIndex {
    entries: BTreeMap<PackageId, Vec<IndexEntry>>,
}

impl InMemoryIndex {
    /// Creates an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a release entry into the index.
    pub fn insert(&mut self, entry: IndexEntry) {
        self.entries
            .entry(entry.package.clone())
            .or_default()
            .push(entry);
    }
}

impl PackageIndex for InMemoryIndex {
    fn versions(&self, package: &PackageId) -> Vec<IndexEntry> {
        self.entries.get(package).cloned().unwrap_or_default()
    }
}

/// Version selection policy inside each `(PackageId, ApiEpoch)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveMode {
    /// Conservative Minimal Version Selection (MVS): picks the lowest safe compatible version.
    Minimal,
    /// Update mode: picks the highest safe compatible version within the allowed epoch.
    Latest,
}

/// Options controlling resolution, cooldown, and capability enforcement.
#[derive(Clone, Debug)]
pub struct ResolveOptions {
    /// Current wall-clock Unix timestamp (seconds) used for `cooldown` checks.
    pub now_secs: u64,
    /// Minimum release age in seconds (`0` disables cooldown).
    pub cooldown_secs: u64,
    /// Active Rush compiler/runtime language version.
    pub current_lang: Version,
    /// Allow pre-release versions even when not opted-in.
    pub allow_prerelease: bool,
    /// Reject yanked versions.
    pub deny_yanked: bool,
    /// Reject versions with known advisories.
    pub deny_advisories: bool,
    /// Selection mode (`Minimal` vs `Latest`).
    pub mode: ResolveMode,
    /// Root capability grants (`[grants]`).
    pub grants: BTreeMap<PackageId, CapabilitySet>,
    /// If `true`, fail resolution when any dependency requires ungranted capabilities.
    pub enforce_grants: bool,
}

impl ResolveOptions {
    /// Builds `ResolveOptions` seeded from a root manifest's `[policy]` and `[grants]`.
    pub fn from_root(root: &PackageManifest, now_secs: u64, current_lang: Version) -> Self {
        Self {
            now_secs,
            cooldown_secs: root.policy.cooldown_secs,
            current_lang,
            allow_prerelease: root.policy.allow_prerelease,
            deny_yanked: root.policy.deny_yanked,
            deny_advisories: root.policy.deny_advisories,
            mode: ResolveMode::Minimal,
            grants: root.grants.clone(),
            enforce_grants: true,
        }
    }
}

/// Provenance chain from the root package to a dependency requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencyPath(pub Vec<String>);

impl fmt::Display for DependencyPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (idx, step) in self.0.iter().enumerate() {
            if idx > 0 {
                f.write_str(" -> ")?;
            }
            f.write_str(step)?;
        }
        Ok(())
    }
}

/// PubGrub-style conflict proof and resolution error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// Root or transitive manifest failed validation.
    InvalidManifest(Vec<ManifestError>),
    /// No version satisfied a constraint after policy filtering.
    NoMatchingVersion {
        /// Target package.
        package: PackageId,
        /// Target epoch if fixed to a single epoch.
        epoch: Option<ApiEpoch>,
        /// Required version constraint.
        requirement: String,
        /// Derivation path from root.
        path: DependencyPath,
        /// Candidate versions considered and why each was rejected.
        rejected: Vec<(Version, String)>,
    },
    /// Two incompatible epochs of a `singleton = true` package were required.
    SingletonConflict {
        /// Conflicting singleton package.
        package: PackageId,
        /// First selected epoch.
        first_epoch: ApiEpoch,
        /// Derivation path that introduced `first_epoch`.
        first_path: DependencyPath,
        /// Second conflicting epoch.
        second_epoch: ApiEpoch,
        /// Derivation path that introduced `second_epoch`.
        second_path: DependencyPath,
    },
    /// Same `(PackageId, ApiEpoch)` resolved from two different source origins (e.g. two Git repos).
    SourceOriginConflict {
        /// Package identifier.
        package: PackageId,
        /// Compatibility epoch.
        epoch: ApiEpoch,
        /// Canonical origin of the first branch.
        first_source: String,
        /// Derivation path of the first branch.
        first_path: DependencyPath,
        /// Canonical origin of the second branch.
        second_source: String,
        /// Derivation path of the second branch.
        second_path: DependencyPath,
    },
    /// Package dependency graph contains a cycle.
    CyclicDependency {
        /// Cycle path of `(pkg@epoch)` nodes.
        cycle: Vec<String>,
    },
    /// A `transactional = true` package depends on a non-transactional dependency.
    TransactionalViolation {
        /// Consumer package.
        consumer: String,
        /// Path from root to consumer.
        consumer_path: DependencyPath,
        /// Non-transactional dependency.
        dependency: PackageId,
        /// Version of the non-transactional dependency.
        dep_version: Version,
    },
    /// A dependency requires host capabilities not present in `[grants]`.
    CapabilityEscalation {
        /// Package requesting ungranted capabilities.
        package: PackageId,
        /// Version of that package.
        version: Version,
        /// Missing capabilities.
        missing_capabilities: CapabilitySet,
        /// Path from root to this package.
        path: DependencyPath,
    },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidManifest(errs) => {
                writeln!(f, "manifest validation failed:")?;
                for e in errs {
                    writeln!(f, "  - {e}")?;
                }
                Ok(())
            }
            Self::NoMatchingVersion {
                package,
                epoch,
                requirement,
                path,
                rejected,
            } => {
                writeln!(f, "failed to resolve {package}:")?;
                if let Some(ep) = epoch {
                    writeln!(f, "  epoch: {ep}")?;
                }
                writeln!(f, "  required: {requirement}")?;
                writeln!(f, "  via: {path}")?;
                if rejected.is_empty() {
                    writeln!(f, "  no versions found in index")?;
                } else {
                    writeln!(f, "  rejected candidates:")?;
                    for (ver, reason) in rejected {
                        writeln!(f, "    - {ver}: {reason}")?;
                    }
                }
                Ok(())
            }
            Self::SingletonConflict {
                package,
                first_epoch,
                first_path,
                second_epoch,
                second_path,
            } => {
                writeln!(f, "singleton conflict for {package}:")?;
                writeln!(f, "  branch 1: {first_path} requires epoch {first_epoch}")?;
                writeln!(f, "  branch 2: {second_path} requires epoch {second_epoch}")?;
                writeln!(
                    f,
                    "  hint: {package} is marked singleton = true, so distinct ApiEpochs cannot coexist"
                )
            }
            Self::SourceOriginConflict {
                package,
                epoch,
                first_source,
                first_path,
                second_source,
                second_path,
            } => {
                writeln!(f, "source origin conflict for {package} (epoch {epoch}):")?;
                writeln!(f, "  branch 1: {first_path} -> {first_source}")?;
                writeln!(f, "  branch 2: {second_path} -> {second_source}")?;
                writeln!(
                    f,
                    "  hint: same ApiEpoch cannot be fetched from two different repositories/origins; use [overrides] in root rush.pkg if intentional"
                )
            }
            Self::CyclicDependency { cycle } => {
                write!(
                    f,
                    "cyclic package dependency detected: {}",
                    cycle.join(" -> ")
                )
            }
            Self::TransactionalViolation {
                consumer,
                consumer_path,
                dependency,
                dep_version,
            } => {
                writeln!(
                    f,
                    "transactional contract violation: {consumer} declares transactional = true,"
                )?;
                writeln!(
                    f,
                    "  but depends on non-transactional {dependency}@{dep_version}"
                )?;
                write!(f, "  via: {consumer_path}")
            }
            Self::CapabilityEscalation {
                package,
                version,
                missing_capabilities,
                path,
            } => {
                writeln!(
                    f,
                    "capability-escalation: {package}@{version} requires ungranted capabilities:"
                )?;
                for cap in missing_capabilities.iter() {
                    writeln!(f, "  - {cap}")?;
                }
                write!(f, "  via: {path}")
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Resolved package node in [`ResolvedGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPackage {
    /// Package identifier.
    pub id: PackageId,
    /// Exact resolved version.
    pub version: Version,
    /// Compatibility epoch.
    pub epoch: ApiEpoch,
    /// Origin string.
    pub source: String,
    /// Source tree hash.
    pub content_hash: ContentHash,
    /// Public API hash.
    pub api_hash: ContentHash,
    /// `StateValue` schema epoch.
    pub state_epoch: u32,
    /// Transactional contract flag.
    pub transactional: bool,
    /// Singleton flag.
    pub singleton: bool,
    /// Entry module path (default `"src/lib.r"`).
    pub entry: String,
    /// Required capabilities.
    pub capabilities: CapabilitySet,
    /// Resolved direct dependencies keyed by local alias: `(alias -> (PackageId, ApiEpoch, is_public))`.
    pub direct_deps: BTreeMap<String, (PackageId, ApiEpoch, bool)>,
}

/// Audit record of capabilities required by a package and how it entered the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityAuditEntry {
    /// Package requiring capabilities.
    pub package: PackageId,
    /// Resolved version.
    pub version: Version,
    /// Required capabilities.
    pub capabilities: CapabilitySet,
    /// Derivation path from the root package.
    pub path: DependencyPath,
}

/// Fully resolved, cycle-free, capability-audited dependency graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedGraph {
    /// Root package identifier.
    pub root_id: PackageId,
    /// Root package epoch.
    pub root_epoch: ApiEpoch,
    /// All resolved packages (including root) keyed by `(PackageId, ApiEpoch)`.
    pub packages: BTreeMap<(PackageId, ApiEpoch), ResolvedPackage>,
    /// Derivation paths from root to each `(PackageId, ApiEpoch)`.
    pub paths: BTreeMap<(PackageId, ApiEpoch), DependencyPath>,
    /// All packages in the graph that require non-empty capabilities.
    pub capability_audit: Vec<CapabilityAuditEntry>,
}

impl ResolvedGraph {
    /// Returns all derivation chains explaining why `package` is present in the graph.
    pub fn why(&self, package: &PackageId) -> Vec<DependencyPath> {
        self.paths
            .iter()
            .filter(|((id, _), _)| id == package)
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// Exports the resolved graph (excluding the workspace root itself or including external packages)
    /// into a deterministic [`Lockfile`].
    pub fn to_lockfile(&self, lang_version: Version) -> Lockfile {
        let mut locked = Vec::new();
        for ((id, epoch), pkg) in &self.packages {
            if *id == self.root_id && *epoch == self.root_epoch {
                continue;
            }
            let mut public_deps = Vec::new();
            let mut deps = Vec::new();
            for (alias, (dep_id, dep_epoch, is_pub)) in &pkg.direct_deps {
                let target = &self.packages[&(dep_id.clone(), *dep_epoch)];
                let item = LockedDep {
                    alias: alias.clone(),
                    id: dep_id.clone(),
                    version: target.version.clone(),
                };
                if *is_pub {
                    public_deps.push(item);
                } else {
                    deps.push(item);
                }
            }
            locked.push(LockedPackage {
                id: pkg.id.clone(),
                version: pkg.version.clone(),
                source: pkg.source.clone(),
                content_hash: pkg.content_hash,
                api_hash: pkg.api_hash,
                state_epoch: pkg.state_epoch,
                transactional: pkg.transactional,
                singleton: pkg.singleton,
                capabilities: pkg.capabilities.clone(),
                public_deps,
                deps,
            });
        }
        Lockfile {
            lockfile_version: 1,
            lang_version,
            packages: locked,
        }
    }
}

#[derive(Clone, Debug)]
struct SelectedState {
    entry: IndexEntry,
    min_bound: Version,
}

type DirectDepMap = BTreeMap<(PackageId, ApiEpoch), BTreeMap<String, (PackageId, ApiEpoch, bool)>>;

/// Resolves the dependency graph of `root` using `index` and `options`.
#[allow(clippy::result_large_err)]
pub fn resolve(
    root: &PackageManifest,
    index: &dyn PackageIndex,
    options: &ResolveOptions,
) -> Result<ResolvedGraph, ResolveError> {
    root.validate(true).map_err(ResolveError::InvalidManifest)?;

    let root_key = (root.name.clone(), root.version.api_epoch());
    let root_label = format!("{}@{}", root.name, root.version);
    let mut selected: BTreeMap<(PackageId, ApiEpoch), SelectedState> = BTreeMap::new();
    let mut paths: BTreeMap<(PackageId, ApiEpoch), DependencyPath> = BTreeMap::new();
    let mut origins: BTreeMap<(PackageId, ApiEpoch), (String, DependencyPath)> = BTreeMap::new();
    paths.insert(root_key.clone(), DependencyPath(vec![root_label.clone()]));

    let mut queue: Vec<((PackageId, ApiEpoch), DependencySpec, DependencyPath)> = Vec::new();
    for dep in root
        .public_dependencies
        .iter()
        .chain(root.dependencies.iter())
    {
        queue.push((
            root_key.clone(),
            dep.clone(),
            DependencyPath(vec![root_label.clone()]),
        ));
    }

    // Iterative fixed-point MVS / Latest resolution.
    let mut visited_edges: BTreeSet<EdgeSigKey> = BTreeSet::new();
    let mut candidate_cache: BTreeMap<(PackageId, EdgeReqOrd), Vec<IndexEntry>> = BTreeMap::new();
    let mut direct_dep_map: DirectDepMap = BTreeMap::new();
    direct_dep_map.insert(root_key.clone(), BTreeMap::new());

    while let Some((parent_key, dep_spec, parent_path)) = queue.pop() {
        let fetched_dep: Vec<IndexEntry>;
        let candidates: &[IndexEntry] = if dep_spec.git.is_some() || dep_spec.path.is_some() {
            fetched_dep = index.versions_for_dep(&dep_spec);
            &fetched_dep
        } else {
            let cache_key = (dep_spec.package.clone(), EdgeReqOrd(dep_spec.req.clone()));
            candidate_cache
                .entry(cache_key)
                .or_insert_with(|| index.versions_for_dep(&dep_spec))
                .as_slice()
        };
        let is_exact_ref = dep_spec
            .git
            .as_ref()
            .is_some_and(|g| !matches!(g.reference, GitRef::Version(_)))
            || (dep_spec.path.is_some()
                && dep_spec.req == VersionReq::Compatible(Version::new(0, 0, 0)));

        let (target_epoch, combined_min, chosen) = if is_exact_ref {
            let entry = pick_exact_git_candidate(&dep_spec, &parent_path, candidates, options)?;
            let ep = entry.version.api_epoch();
            let min_v = entry.version.clone();
            (ep, min_v, entry)
        } else {
            let target_epoch = choose_epoch_from_candidates(
                &dep_spec,
                &selected,
                candidates,
                options,
                &parent_path,
            )?;
            let target_key = (dep_spec.package.clone(), target_epoch);
            let req_min = dep_spec
                .req
                .min_for_epoch(target_epoch)
                .expect("chosen epoch exists in VersionReq")
                .clone();

            let combined_min = match selected.get(&target_key) {
                Some(cur) if cur.min_bound > req_min => cur.min_bound.clone(),
                _ => req_min,
            };

            let exact_pin = match &dep_spec.req {
                VersionReq::Exact(v) => Some(v),
                _ => None,
            };

            let chosen = pick_candidate_from_list(
                &dep_spec.package,
                target_epoch,
                &combined_min,
                exact_pin,
                &dep_spec.req,
                &parent_path,
                candidates,
                options,
            )?;
            (target_epoch, combined_min, chosen)
        };

        let target_key = (dep_spec.package.clone(), target_epoch);
        direct_dep_map.entry(parent_key).or_default().insert(
            dep_spec.alias.clone(),
            (dep_spec.package.clone(), target_epoch, dep_spec.is_public),
        );

        let build_new_path = || {
            let mut v = Vec::with_capacity(parent_path.0.len() + 1);
            v.extend(parent_path.0.iter().cloned());
            v.push(format!("{}@{}", chosen.package, chosen.version));
            DependencyPath(v)
        };

        let origin = canonical_source_origin_cow(&chosen.source);
        if let Some((first_origin, first_path)) = origins.get(&target_key) {
            if first_origin.as_str() != origin.as_ref()
                && !root.overrides.contains_key(&dep_spec.package)
            {
                return Err(ResolveError::SourceOriginConflict {
                    package: dep_spec.package.clone(),
                    epoch: target_epoch,
                    first_source: first_origin.clone(),
                    first_path: first_path.clone(),
                    second_source: origin.into_owned(),
                    second_path: build_new_path(),
                });
            }
        } else {
            origins.insert(target_key.clone(), (origin.into_owned(), build_new_path()));
        }

        let git_tag = dep_spec
            .git
            .as_ref()
            .map(|g| format!("{}:{:?}:{}", g.url.canonical(), g.subdir, g.reference));
        let edge_sig = EdgeSigKey {
            target: target_key.clone(),
            alias: dep_spec.alias.clone(),
            req: EdgeReqOrd(dep_spec.req.clone()),
            git_tag,
        };

        let needs_update = match selected.get(&target_key) {
            None => true,
            Some(cur) => {
                (!is_exact_ref && !dep_spec.req.matches(&cur.entry.version))
                    || combined_min > cur.min_bound
                    || chosen.version != cur.entry.version
                    || !visited_edges.contains(&edge_sig)
            }
        };

        if !needs_update {
            continue;
        }
        visited_edges.insert(edge_sig);

        let new_path = build_new_path();
        paths
            .entry(target_key.clone())
            .or_insert_with(|| new_path.clone());

        let version_changed = selected
            .get(&target_key)
            .is_none_or(|prev| prev.entry.version != chosen.version);

        selected.insert(
            target_key.clone(),
            SelectedState {
                entry: chosen.clone(),
                min_bound: combined_min,
            },
        );

        if version_changed {
            direct_dep_map.entry(target_key.clone()).or_default();
            for sub in chosen.public_deps.iter().chain(chosen.deps.iter()) {
                queue.push((target_key.clone(), sub.clone(), new_path.clone()));
            }
        }
    }

    // Build ResolvedPackage map.
    let mut packages = BTreeMap::new();
    packages.insert(
        root_key.clone(),
        ResolvedPackage {
            id: root.name.clone(),
            version: root.version.clone(),
            epoch: root.version.api_epoch(),
            source: "workspace".to_string(),
            content_hash: ContentHash::from_bytes([0u8; 32]),
            api_hash: ContentHash::from_bytes([0u8; 32]),
            state_epoch: root.state_epoch,
            transactional: root.transactional,
            singleton: root.singleton,
            entry: root.entry.clone(),
            capabilities: root.capabilities_required.clone(),
            direct_deps: direct_dep_map.remove(&root_key).unwrap_or_default(),
        },
    );

    for (key, state) in &selected {
        packages.insert(
            key.clone(),
            ResolvedPackage {
                id: state.entry.package.clone(),
                version: state.entry.version.clone(),
                epoch: key.1,
                source: state.entry.source.clone(),
                content_hash: state.entry.content_hash,
                api_hash: state.entry.api_hash,
                state_epoch: state.entry.state_epoch,
                transactional: state.entry.transactional,
                singleton: state.entry.singleton,
                entry: state.entry.entry.clone(),
                capabilities: state.entry.capabilities.clone(),
                direct_deps: direct_dep_map.remove(key).unwrap_or_default(),
            },
        );
    }

    // 1. Cycle detection (DFS).
    detect_cycles(&root_key, &packages)?;

    // 2. Singleton enforcement across epochs.
    let mut seen_singletons: BTreeMap<PackageId, (ApiEpoch, DependencyPath)> = BTreeMap::new();
    for ((pkg_id, epoch), pkg) in &packages {
        if !pkg.singleton {
            continue;
        }
        let path = paths
            .get(&(pkg_id.clone(), *epoch))
            .cloned()
            .unwrap_or_else(|| DependencyPath(vec![pkg_id.to_string()]));
        if let Some((first_epoch, first_path)) = seen_singletons.get(pkg_id) {
            if first_epoch != epoch {
                return Err(ResolveError::SingletonConflict {
                    package: pkg_id.clone(),
                    first_epoch: *first_epoch,
                    first_path: first_path.clone(),
                    second_epoch: *epoch,
                    second_path: path,
                });
            }
        } else {
            seen_singletons.insert(pkg_id.clone(), (*epoch, path));
        }
    }

    // 3. Transactional closure enforcement.
    for (key, pkg) in &packages {
        if !pkg.transactional {
            continue;
        }
        for (dep_id, dep_epoch, _) in pkg.direct_deps.values() {
            let dep_pkg = &packages[&(dep_id.clone(), *dep_epoch)];
            if !dep_pkg.transactional {
                let consumer_path = paths
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| DependencyPath(vec![pkg.id.to_string()]));
                return Err(ResolveError::TransactionalViolation {
                    consumer: format!("{}@{}", pkg.id, pkg.version),
                    consumer_path,
                    dependency: dep_pkg.id.clone(),
                    dep_version: dep_pkg.version.clone(),
                });
            }
        }
    }

    // 4. Capability audit & [grants] enforcement.
    let mut capability_audit = Vec::new();
    for (key, pkg) in &packages {
        if key == &root_key || pkg.capabilities.is_empty() {
            continue;
        }
        let path = paths
            .get(key)
            .cloned()
            .unwrap_or_else(|| DependencyPath(vec![pkg.id.to_string()]));
        if options.enforce_grants {
            let granted = options.grants.get(&pkg.id).cloned().unwrap_or_default();
            let missing = pkg.capabilities.difference(&granted);
            if !missing.is_empty() {
                return Err(ResolveError::CapabilityEscalation {
                    package: pkg.id.clone(),
                    version: pkg.version.clone(),
                    missing_capabilities: missing,
                    path,
                });
            }
        }
        capability_audit.push(CapabilityAuditEntry {
            package: pkg.id.clone(),
            version: pkg.version.clone(),
            capabilities: pkg.capabilities.clone(),
            path,
        });
    }

    Ok(ResolvedGraph {
        root_id: root.name.clone(),
        root_epoch: root.version.api_epoch(),
        packages,
        paths,
        capability_audit,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EdgeReqOrd(VersionReq);

impl Ord for EdgeReqOrd {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |r: &VersionReq| -> u8 {
            match r {
                VersionReq::Compatible(_) => 0,
                VersionReq::MultiEpoch(_) => 1,
                VersionReq::Exact(_) => 2,
            }
        };
        match (&self.0, &other.0) {
            (VersionReq::Compatible(a), VersionReq::Compatible(b))
            | (VersionReq::Exact(a), VersionReq::Exact(b)) => a.cmp(b),
            (VersionReq::MultiEpoch(a), VersionReq::MultiEpoch(b)) => a.cmp(b),
            _ => rank(&self.0).cmp(&rank(&other.0)),
        }
    }
}

impl PartialOrd for EdgeReqOrd {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct EdgeSigKey {
    target: (PackageId, ApiEpoch),
    alias: String,
    req: EdgeReqOrd,
    git_tag: Option<String>,
}

#[allow(clippy::result_large_err)]
fn choose_epoch_from_candidates(
    dep: &DependencySpec,
    selected: &BTreeMap<(PackageId, ApiEpoch), SelectedState>,
    candidates: &[IndexEntry],
    options: &ResolveOptions,
    parent_path: &DependencyPath,
) -> Result<ApiEpoch, ResolveError> {
    let epochs = dep.req.epochs();
    if epochs.len() == 1 {
        return Ok(epochs[0]);
    }
    // Prefer an already-selected epoch if it can satisfy the requirement.
    for ep in &epochs {
        if let Some(cur) = selected.get(&(dep.package.clone(), *ep))
            && dep.req.matches(&cur.entry.version)
        {
            return Ok(*ep);
        }
    }
    let ordered: Vec<ApiEpoch> = match options.mode {
        ResolveMode::Minimal => epochs,
        ResolveMode::Latest => epochs.into_iter().rev().collect(),
    };
    let mut last_rejected = Vec::new();
    for ep in ordered {
        let min_v = dep
            .req
            .min_for_epoch(ep)
            .expect("epoch came from VersionReq");
        match pick_candidate_from_list(
            &dep.package,
            ep,
            min_v,
            None,
            &dep.req,
            parent_path,
            candidates,
            options,
        ) {
            Ok(_) => return Ok(ep),
            Err(ResolveError::NoMatchingVersion { rejected, .. }) => {
                last_rejected.extend(rejected);
            }
            Err(other) => return Err(other),
        }
    }
    Err(ResolveError::NoMatchingVersion {
        package: dep.package.clone(),
        epoch: None,
        requirement: dep.req.to_string(),
        path: parent_path.clone(),
        rejected: last_rejected,
    })
}

#[allow(clippy::result_large_err)]
fn pick_exact_git_candidate<'a>(
    dep: &DependencySpec,
    parent_path: &DependencyPath,
    candidates: &'a [IndexEntry],
    options: &ResolveOptions,
) -> Result<&'a IndexEntry, ResolveError> {
    let mut rejected = Vec::new();
    for entry in candidates {
        if let Some(reason) = policy_rejection_reason(entry, options) {
            rejected.push((entry.version.clone(), reason));
            continue;
        }
        return Ok(entry);
    }
    let req_display = dep
        .git
        .as_ref()
        .map(|g| format!("{} ({})", g.url, g.reference))
        .or_else(|| dep.path.as_ref().map(|p| format!("path {p}")))
        .unwrap_or_else(|| dep.req.to_string());
    Err(ResolveError::NoMatchingVersion {
        package: dep.package.clone(),
        epoch: None,
        requirement: req_display,
        path: parent_path.clone(),
        rejected,
    })
}

#[allow(clippy::too_many_arguments, clippy::result_large_err)]
fn pick_candidate_from_list<'a>(
    package: &PackageId,
    epoch: ApiEpoch,
    min_bound: &Version,
    exact_pin: Option<&Version>,
    req: &VersionReq,
    parent_path: &DependencyPath,
    candidates: &'a [IndexEntry],
    options: &ResolveOptions,
) -> Result<&'a IndexEntry, ResolveError> {
    // Fast single-pass scan without allocating or sorting on the happy path.
    let mut best: Option<&'a IndexEntry> = None;
    for entry in candidates {
        if entry.version.api_epoch() != epoch {
            continue;
        }
        if let Some(exact) = exact_pin
            && &entry.version != exact
        {
            continue;
        }
        if &entry.version < min_bound {
            continue;
        }
        if entry.version.is_prerelease() && !options.allow_prerelease && !min_bound.is_prerelease()
        {
            continue;
        }
        if is_policy_rejected(entry, options) {
            continue;
        }
        let replace = match (best, options.mode) {
            (None, _) => true,
            (Some(cur), ResolveMode::Minimal) => entry.version < cur.version,
            (Some(cur), ResolveMode::Latest) => entry.version > cur.version,
        };
        if replace {
            best = Some(entry);
        }
    }
    if let Some(chosen) = best {
        return Ok(chosen);
    }

    // Slow error path: collect sorted rejection diagnostics.
    let mut sorted: Vec<&IndexEntry> = candidates.iter().collect();
    sorted.sort_by(|a, b| a.version.cmp(&b.version));
    let mut rejected = Vec::new();
    for entry in sorted {
        if entry.version.api_epoch() != epoch {
            continue;
        }
        if let Some(exact) = exact_pin
            && &entry.version != exact
        {
            rejected.push((
                entry.version.clone(),
                format!("does not match exact pin ={exact}"),
            ));
            continue;
        }
        if &entry.version < min_bound {
            rejected.push((
                entry.version.clone(),
                format!("below minimum required version {min_bound}"),
            ));
            continue;
        }
        if entry.version.is_prerelease() && !options.allow_prerelease && !min_bound.is_prerelease()
        {
            rejected.push((
                entry.version.clone(),
                "pre-release not enabled by policy".to_string(),
            ));
            continue;
        }
        if let Some(reason) = policy_rejection_reason(entry, options) {
            rejected.push((entry.version.clone(), reason));
        }
    }

    Err(ResolveError::NoMatchingVersion {
        package: package.clone(),
        epoch: Some(epoch),
        requirement: req.to_string(),
        path: parent_path.clone(),
        rejected,
    })
}

fn is_policy_rejected(entry: &IndexEntry, options: &ResolveOptions) -> bool {
    (options.deny_yanked && entry.yanked.is_some())
        || (options.deny_advisories && !entry.advisories.is_empty())
        || entry
            .lang_min
            .as_ref()
            .is_some_and(|lang_min| lang_min > &options.current_lang)
        || (options.cooldown_secs > 0
            && entry
                .published_at_secs
                .saturating_add(options.cooldown_secs)
                > options.now_secs)
}

fn policy_rejection_reason(entry: &IndexEntry, options: &ResolveOptions) -> Option<String> {
    if options.deny_yanked
        && let Some(reason) = &entry.yanked
    {
        return Some(format!("yanked: {reason}"));
    }
    if options.deny_advisories && !entry.advisories.is_empty() {
        let ids: Vec<&str> = entry.advisories.iter().map(|a| a.id.as_str()).collect();
        return Some(format!("blocked by advisory: {}", ids.join(", ")));
    }
    if let Some(lang_min) = &entry.lang_min
        && lang_min > &options.current_lang
    {
        return Some(format!(
            "requires Rush >= {lang_min}, current is {}",
            options.current_lang
        ));
    }
    if options.cooldown_secs > 0
        && entry
            .published_at_secs
            .saturating_add(options.cooldown_secs)
            > options.now_secs
    {
        return Some(format!(
            "within cooldown window ({}s remaining)",
            entry
                .published_at_secs
                .saturating_add(options.cooldown_secs)
                .saturating_sub(options.now_secs)
        ));
    }
    None
}

#[allow(clippy::result_large_err)]
fn detect_cycles(
    root_key: &(PackageId, ApiEpoch),
    packages: &BTreeMap<(PackageId, ApiEpoch), ResolvedPackage>,
) -> Result<(), ResolveError> {
    let n = packages.len();
    let mut keys: Vec<(&PackageId, ApiEpoch)> = Vec::with_capacity(n);
    let mut pkgs: Vec<&ResolvedPackage> = Vec::with_capacity(n);
    for ((id, epoch), pkg) in packages {
        keys.push((id, *epoch));
        pkgs.push(pkg);
    }

    #[allow(clippy::result_large_err)]
    fn dfs(
        node_idx: usize,
        keys: &[(&PackageId, ApiEpoch)],
        pkgs: &[&ResolvedPackage],
        states: &mut [u8],
        stack: &mut Vec<usize>,
    ) -> Result<(), ResolveError> {
        states[node_idx] = 1;
        stack.push(node_idx);
        for (dep_id, dep_epoch, _) in pkgs[node_idx].direct_deps.values() {
            let Ok(next_idx) = keys.binary_search(&(dep_id, *dep_epoch)) else {
                continue;
            };
            match states[next_idx] {
                1 => {
                    let start = stack.iter().position(|&i| i == next_idx).unwrap_or(0);
                    let mut cycle: Vec<String> = stack[start..]
                        .iter()
                        .map(|&i| format!("{}@{}", keys[i].0, keys[i].1))
                        .collect();
                    cycle.push(format!("{}@{}", keys[next_idx].0, keys[next_idx].1));
                    return Err(ResolveError::CyclicDependency { cycle });
                }
                2 => {}
                _ => dfs(next_idx, keys, pkgs, states, stack)?,
            }
        }
        stack.pop();
        states[node_idx] = 2;
        Ok(())
    }

    let Ok(root_idx) = keys.binary_search(&(&root_key.0, root_key.1)) else {
        return Ok(());
    };
    let mut states = vec![0u8; n];
    let mut stack = Vec::new();
    dfs(root_idx, &keys, &pkgs, &mut states, &mut stack)
}
