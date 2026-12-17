//! Sealed, content-verified `ModuleBundle` builder for Rush hosts and editors.

use std::collections::BTreeMap;
use std::fmt;

use crate::core::{ApiEpoch, Capability, CapabilitySet, PackageId, Version};
use crate::hash::{ContentHash, hash_source_tree};
use crate::resolver::ResolvedGraph;
use crate::surface::{SubmoduleError as SurfaceSubmoduleError, discover_package_modules};

/// Globally unique key identifying a module inside a [`ModuleBundle`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleKey {
    /// Owning package identifier.
    pub package: PackageId,
    /// Owning package compatibility epoch.
    pub epoch: ApiEpoch,
    /// Normalized relative path inside the package (e.g. `"src/lib.r"`).
    pub rel_path: String,
}

impl fmt::Display for ModuleKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}:{}", self.package, self.epoch, self.rel_path)
    }
}

/// Source and strict per-module import map inside a [`ModuleBundle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledModule {
    /// Unique module key.
    pub key: ModuleKey,
    /// Validated UTF-8 Rush source code.
    pub source: String,
    /// Strictly isolated direct imports (`local_alias -> target ModuleKey`).
    pub imports: BTreeMap<String, ModuleKey>,
}

/// Metadata for a package sealed inside a [`ModuleBundle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledPackage {
    /// Package identifier.
    pub id: PackageId,
    /// Resolved exact version.
    pub version: Version,
    /// Compatibility epoch.
    pub epoch: ApiEpoch,
    /// Verified canonical Merkle root of the package files.
    pub content_hash: ContentHash,
    /// Public interface digest.
    pub api_hash: ContentHash,
    /// `StateValue` schema epoch.
    pub state_epoch: u32,
    /// Transactional contract guarantee.
    pub transactional: bool,
    /// Granted capabilities allowed for this package during `Program::instantiate`.
    pub capabilities: CapabilitySet,
    /// Entry module key.
    pub entry: ModuleKey,
    /// Publicly exported submodule namespaces (`"scope"` / `"lazy.sync"` -> `ModuleKey`).
    pub public_submodules: BTreeMap<String, ModuleKey>,
}

/// Self-contained, tamper-verified module graph ready for Rush `Program::instantiate`
/// and `analyze_editor_project`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBundle {
    /// Root package identifier.
    pub root_package: PackageId,
    /// Root entry module key.
    pub root_entry: ModuleKey,
    /// Sealed package metadata keyed by `(PackageId, ApiEpoch)`.
    pub packages: BTreeMap<(PackageId, ApiEpoch), BundledPackage>,
    /// All modules in the bundle keyed by [`ModuleKey`].
    pub modules: BTreeMap<ModuleKey, BundledModule>,
}

/// Provides raw source file trees for resolved external packages (typically from CAS).
pub trait SourceProvider {
    /// Loads normalized `(relative_path -> bytes)` files for `(pkg, version)`.
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>>;
}

/// In-memory [`SourceProvider`] useful for tests and embedded bundles.
#[derive(Clone, Debug, Default)]
pub struct InMemorySourceProvider {
    trees: BTreeMap<(PackageId, Version), BTreeMap<String, Vec<u8>>>,
}

impl InMemorySourceProvider {
    /// Creates an empty source provider.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers files for `(pkg, version)`.
    pub fn insert(&mut self, pkg: PackageId, version: Version, files: BTreeMap<String, Vec<u8>>) {
        self.trees.insert((pkg, version), files);
    }
}

impl SourceProvider for InMemorySourceProvider {
    fn load_package_files(
        &self,
        pkg: &PackageId,
        version: &Version,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        self.trees.get(&(pkg.clone(), version.clone())).cloned()
    }
}

/// Error returned while constructing or verifying a [`ModuleBundle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleError {
    /// External package source tree was not found in the provider / CAS.
    MissingPackageSources {
        /// Missing package identifier.
        package: PackageId,
        /// Missing version.
        version: Version,
    },
    /// Computed Merkle root did not match the expected `content_hash`.
    HashMismatch {
        /// Tampered or corrupted package identifier.
        package: PackageId,
        /// Package version.
        version: Version,
        /// Expected digest from `ResolvedGraph` / `rush.lock`.
        expected: ContentHash,
        /// Actual digest computed from loaded bytes.
        actual: ContentHash,
    },
    /// Expected entry file was missing from the package tree.
    MissingEntrypoint {
        /// Package identifier.
        package: PackageId,
        /// Entry path declared by the package.
        entry: String,
    },
    /// Source file was not valid UTF-8.
    InvalidUtf8 {
        /// Package identifier.
        package: PackageId,
        /// Relative path inside the package.
        path: String,
    },
    /// Submodule discovery failed (`MissingFile`, `AmbiguousFile`, `InvalidName`, or `Cycle`).
    SubmoduleError {
        /// Package identifier.
        package: PackageId,
        /// Underlying submodule discovery failure.
        error: SurfaceSubmoduleError,
    },
    /// A direct `mod <name>` declaration collided with an external dependency alias in the same module.
    ImportNameCollision {
        /// Package identifier.
        package: PackageId,
        /// Relative path of the module declaring the submodule.
        module: String,
        /// Colliding identifier.
        name: String,
    },
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPackageSources { package, version } => {
                write!(f, "missing source files for {package}@{version}")
            }
            Self::HashMismatch {
                package,
                version,
                expected,
                actual,
            } => write!(
                f,
                "content hash mismatch for {package}@{version}: expected {expected}, got {actual}"
            ),
            Self::MissingEntrypoint { package, entry } => {
                write!(f, "missing entrypoint '{entry}' in {package}")
            }
            Self::InvalidUtf8 { package, path } => {
                write!(f, "non-UTF-8 source file '{path}' in {package}")
            }
            Self::SubmoduleError { package, error } => {
                write!(f, "submodule error in {package}: {error}")
            }
            Self::ImportNameCollision {
                package,
                module,
                name,
            } => write!(
                f,
                "submodule '{name}' in {package}:{module} collides with an external dependency alias"
            ),
        }
    }
}

impl std::error::Error for BundleError {}

/// Hot-reload compatibility status for a package between two [`ModuleBundle`] builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotReloadStatus {
    /// Package kept the same `state_epoch` (safe for `import_state` without reset).
    Compatible {
        /// Package identifier.
        package: PackageId,
        /// Compatibility epoch.
        epoch: ApiEpoch,
        /// Preserved `state_epoch`.
        state_epoch: u32,
    },
    /// `state_epoch` changed; host must run state migration or reset state.
    MigrationRequired {
        /// Package identifier.
        package: PackageId,
        /// Compatibility epoch.
        epoch: ApiEpoch,
        /// Previous `state_epoch`.
        old_state_epoch: u32,
        /// New `state_epoch`.
        new_state_epoch: u32,
    },
    /// Package epoch was newly added in the new bundle.
    Added {
        /// Package identifier.
        package: PackageId,
        /// Compatibility epoch.
        epoch: ApiEpoch,
    },
    /// Package epoch was removed in the new bundle.
    Removed {
        /// Package identifier.
        package: PackageId,
        /// Compatibility epoch.
        epoch: ApiEpoch,
    },
}

impl ModuleBundle {
    /// Builds and cryptographically verifies a [`ModuleBundle`] from a [`ResolvedGraph`].
    #[allow(clippy::result_large_err)]
    pub fn build(
        graph: &ResolvedGraph,
        root_files: &BTreeMap<String, Vec<u8>>,
        sources: &dyn SourceProvider,
    ) -> Result<Self, BundleError> {
        let mut packages = BTreeMap::new();
        let mut modules = BTreeMap::new();

        let root_key = (graph.root_id.clone(), graph.root_epoch);
        let mut root_entry = None;

        // 1. Load external package file trees (root comes borrowed from caller).
        let mut loaded_trees: BTreeMap<(PackageId, ApiEpoch), BTreeMap<String, Vec<u8>>> =
            BTreeMap::new();
        let mut external_keys = Vec::new();
        let mut total_external_bytes = 0usize;

        for (pkg_key, resolved) in &graph.packages {
            if pkg_key == &root_key {
                continue;
            }
            let loaded = sources
                .load_package_files(&resolved.id, &resolved.version)
                .ok_or_else(|| BundleError::MissingPackageSources {
                    package: resolved.id.clone(),
                    version: resolved.version.clone(),
                })?;
            total_external_bytes += loaded.values().map(Vec::len).sum::<usize>();
            loaded_trees.insert(pkg_key.clone(), loaded);
            external_keys.push(pkg_key);
        }

        // 2. Cryptographically verify external package trees (parallelize only above 64 KiB).
        const PARALLEL_VERIFY_MIN_BYTES: usize = 64 * 1024;
        const BYTES_PER_WORKER: usize = 32 * 1024;
        if external_keys.len() > 1 && total_external_bytes >= PARALLEL_VERIFY_MIN_BYTES {
            let max_workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1);
            let worker_count = (total_external_bytes / BYTES_PER_WORKER)
                .max(1)
                .min(max_workers)
                .min(external_keys.len());
            if worker_count > 1 {
                let chunk_size = external_keys.len().div_ceil(worker_count);
                let failures: Vec<Option<BundleError>> = std::thread::scope(|scope| {
                    let mut handles = Vec::new();
                    for chunk in external_keys.chunks(chunk_size) {
                        let trees_ref = &loaded_trees;
                        handles.push(scope.spawn(move || {
                            for pkg_key in chunk {
                                let resolved = &graph.packages[*pkg_key];
                                let files = &trees_ref[*pkg_key];
                                let actual = hash_source_tree(files);
                                if actual != resolved.content_hash {
                                    return Some(BundleError::HashMismatch {
                                        package: resolved.id.clone(),
                                        version: resolved.version.clone(),
                                        expected: resolved.content_hash,
                                        actual,
                                    });
                                }
                            }
                            None
                        }));
                    }
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("hash verification thread panicked"))
                        .collect()
                });
                if let Some(err) = failures.into_iter().flatten().next() {
                    return Err(err);
                }
            } else {
                verify_external_trees_seq(&external_keys, graph, &loaded_trees)?;
            }
        } else {
            verify_external_trees_seq(&external_keys, graph, &loaded_trees)?;
        }

        // 3. Discover submodules & build sealed package metadata first so dependents see `public_submodules`.
        struct PkgSubmoduleMaps {
            all_submodules: BTreeMap<String, ModuleKey>,
            children_by_rel_path: BTreeMap<String, Vec<(String, ModuleKey)>>,
        }
        let mut sub_maps_by_pkg: BTreeMap<(PackageId, ApiEpoch), PkgSubmoduleMaps> =
            BTreeMap::new();

        for (pkg_key, resolved) in &graph.packages {
            let is_root = pkg_key == &root_key;
            let files_ref = if is_root {
                root_files
            } else {
                loaded_trees.get(pkg_key).expect("loaded above")
            };

            if !files_ref.contains_key(&resolved.entry) {
                return Err(BundleError::MissingEntrypoint {
                    package: resolved.id.clone(),
                    entry: resolved.entry.clone(),
                });
            }

            let entry_key = ModuleKey {
                package: resolved.id.clone(),
                epoch: resolved.epoch,
                rel_path: resolved.entry.clone(),
            };
            if is_root {
                root_entry = Some(entry_key.clone());
            }

            let discovered = discover_package_modules(&resolved.entry, files_ref).map_err(|e| {
                BundleError::SubmoduleError {
                    package: resolved.id.clone(),
                    error: e,
                }
            })?;

            let mut all_submodules = BTreeMap::new();
            let mut public_submodules = BTreeMap::new();
            for m in &discovered {
                if m.module_path.is_empty() {
                    continue;
                }
                let mod_key = ModuleKey {
                    package: resolved.id.clone(),
                    epoch: resolved.epoch,
                    rel_path: m.rel_path.clone(),
                };
                if m.is_public {
                    public_submodules.insert(m.module_path.clone(), mod_key.clone());
                }
                all_submodules.insert(m.module_path.clone(), mod_key);
            }

            let mut children_by_rel_path = BTreeMap::new();
            for m in &discovered {
                let mut direct_children = Vec::with_capacity(m.children.len());
                for c in &m.children {
                    let full_child_path = if m.module_path.is_empty() {
                        c.name.clone()
                    } else {
                        format!("{}.{}", m.module_path, c.name)
                    };
                    if let Some(target_key) = all_submodules.get(&full_child_path) {
                        direct_children.push((c.name.clone(), target_key.clone()));
                    }
                }
                children_by_rel_path.insert(m.rel_path.clone(), direct_children);
            }

            let computed_hash = if is_root {
                hash_source_tree(root_files)
            } else {
                resolved.content_hash
            };

            packages.insert(
                pkg_key.clone(),
                BundledPackage {
                    id: resolved.id.clone(),
                    version: resolved.version.clone(),
                    epoch: resolved.epoch,
                    content_hash: computed_hash,
                    api_hash: resolved.api_hash,
                    state_epoch: resolved.state_epoch,
                    transactional: resolved.transactional,
                    capabilities: resolved.capabilities.clone(),
                    entry: entry_key,
                    public_submodules,
                },
            );
            sub_maps_by_pkg.insert(
                pkg_key.clone(),
                PkgSubmoduleMaps {
                    all_submodules,
                    children_by_rel_path,
                },
            );
        }

        // 4. Populate strictly isolated per-module import maps (`alias`, `alias.submod`, `self.submod`, direct `mod` child).
        for (pkg_key, resolved) in &graph.packages {
            let is_root = pkg_key == &root_key;
            let owned_ext_files = if is_root {
                None
            } else {
                Some(loaded_trees.remove(pkg_key).expect("loaded above"))
            };
            let files_ref = owned_ext_files.as_ref().unwrap_or(root_files);
            let sub_maps = &sub_maps_by_pkg[pkg_key];

            let mut base_imports = BTreeMap::new();
            for (alias, (dep_id, dep_epoch, _)) in &resolved.direct_deps {
                let dep_pkg = &packages[&(dep_id.clone(), *dep_epoch)];
                base_imports.insert(alias.clone(), dep_pkg.entry.clone());
                for (sub_path, sub_key) in &dep_pkg.public_submodules {
                    base_imports.insert(format!("{alias}.{sub_path}"), sub_key.clone());
                }
            }
            for (sub_path, sub_key) in &sub_maps.all_submodules {
                base_imports.insert(format!("self.{sub_path}"), sub_key.clone());
            }

            for (rel_path, bytes) in files_ref {
                if !rel_path.ends_with(".r") {
                    continue;
                }
                let source = std::str::from_utf8(bytes)
                    .map_err(|_| BundleError::InvalidUtf8 {
                        package: resolved.id.clone(),
                        path: rel_path.clone(),
                    })?
                    .to_string();

                let mut mod_imports = base_imports.clone();
                if let Some(direct_children) = sub_maps.children_by_rel_path.get(rel_path) {
                    for (child_name, child_key) in direct_children {
                        if mod_imports.contains_key(child_name) {
                            return Err(BundleError::ImportNameCollision {
                                package: resolved.id.clone(),
                                module: rel_path.clone(),
                                name: child_name.clone(),
                            });
                        }
                        mod_imports.insert(child_name.clone(), child_key.clone());
                    }
                }

                let mod_key = ModuleKey {
                    package: resolved.id.clone(),
                    epoch: resolved.epoch,
                    rel_path: rel_path.clone(),
                };
                modules.insert(
                    mod_key.clone(),
                    BundledModule {
                        key: mod_key,
                        source,
                        imports: mod_imports,
                    },
                );
            }
        }

        Ok(Self {
            root_package: graph.root_id.clone(),
            root_entry: root_entry.expect("root package is always in ResolvedGraph"),
            packages,
            modules,
        })
    }

    /// Resolves `alias` strictly within the direct import map of module `from`.
    pub fn resolve_import(&self, from: &ModuleKey, alias: &str) -> Option<&ModuleKey> {
        self.modules.get(from)?.imports.get(alias)
    }

    /// Returns the public submodule map (`submodule_path -> ModuleKey`) for `(pkg, epoch)`.
    pub fn public_submodules(
        &self,
        pkg: &PackageId,
        epoch: ApiEpoch,
    ) -> Option<&BTreeMap<String, ModuleKey>> {
        self.packages
            .get(&(pkg.clone(), epoch))
            .map(|p| &p.public_submodules)
    }

    /// Resolves a public submodule path (e.g. `"scope"` or `"lazy.sync"`) inside `(pkg, epoch)`.
    pub fn resolve_submodule(
        &self,
        pkg: &PackageId,
        epoch: ApiEpoch,
        submodule_path: &str,
    ) -> Option<&ModuleKey> {
        self.public_submodules(pkg, epoch)?.get(submodule_path)
    }

    /// Returns the granted capability set for `(pkg, epoch)` to filter host registrations.
    pub fn allowed_capabilities(&self, pkg: &PackageId, epoch: ApiEpoch) -> Option<&CapabilitySet> {
        self.packages
            .get(&(pkg.clone(), epoch))
            .map(|p| &p.capabilities)
    }

    /// Returns `true` if `cap` is declared/allowed for `(pkg, epoch)` in this bundle.
    pub fn is_capability_allowed(
        &self,
        pkg: &PackageId,
        epoch: ApiEpoch,
        cap: &Capability,
    ) -> bool {
        self.allowed_capabilities(pkg, epoch)
            .is_some_and(|set| set.contains(cap))
    }

    /// Filters host API registrations so `(pkg, epoch)` only receives capabilities it was granted.
    pub fn filter_host_capabilities<'a, T>(
        &self,
        pkg: &PackageId,
        epoch: ApiEpoch,
        registrations: &'a [(Capability, T)],
    ) -> Vec<&'a T> {
        let Some(allowed) = self.allowed_capabilities(pkg, epoch) else {
            return Vec::new();
        };
        registrations
            .iter()
            .filter_map(|(cap, item)| allowed.contains(cap).then_some(item))
            .collect()
    }
}

#[allow(clippy::result_large_err)]
fn verify_external_trees_seq(
    external_keys: &[&(PackageId, ApiEpoch)],
    graph: &ResolvedGraph,
    loaded_trees: &BTreeMap<(PackageId, ApiEpoch), BTreeMap<String, Vec<u8>>>,
) -> Result<(), BundleError> {
    for pkg_key in external_keys {
        let resolved = &graph.packages[*pkg_key];
        let actual = hash_source_tree(&loaded_trees[*pkg_key]);
        if actual != resolved.content_hash {
            return Err(BundleError::HashMismatch {
                package: resolved.id.clone(),
                version: resolved.version.clone(),
                expected: resolved.content_hash,
                actual,
            });
        }
    }
    Ok(())
}

/// Checks `state_epoch` hot-reload compatibility between an old and a new [`ModuleBundle`].
pub fn check_hot_reload_compat(old: &ModuleBundle, new: &ModuleBundle) -> Vec<HotReloadStatus> {
    let mut out = Vec::new();
    for (key, old_pkg) in &old.packages {
        match new.packages.get(key) {
            None => out.push(HotReloadStatus::Removed {
                package: key.0.clone(),
                epoch: key.1,
            }),
            Some(new_pkg) if old_pkg.state_epoch == new_pkg.state_epoch => {
                out.push(HotReloadStatus::Compatible {
                    package: key.0.clone(),
                    epoch: key.1,
                    state_epoch: new_pkg.state_epoch,
                });
            }
            Some(new_pkg) => out.push(HotReloadStatus::MigrationRequired {
                package: key.0.clone(),
                epoch: key.1,
                old_state_epoch: old_pkg.state_epoch,
                new_state_epoch: new_pkg.state_epoch,
            }),
        }
    }
    for key in new.packages.keys() {
        if !old.packages.contains_key(key) {
            out.push(HotReloadStatus::Added {
                package: key.0.clone(),
                epoch: key.1,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::hash_bytes;
    use crate::resolver::ResolvedPackage;

    #[test]
    fn filters_host_capabilities_per_package_epoch() {
        let pure_id: PackageId = "@std/pure".parse().unwrap();
        let net_id: PackageId = "@std/net".parse().unwrap();
        let root_id: PackageId = "@app/host".parse().unwrap();
        let e1 = ApiEpoch::Major(1);
        let v1 = Version::new(1, 0, 0);

        let mut net_caps = CapabilitySet::new();
        net_caps.insert("host:net.http".parse().unwrap());
        net_caps.insert("host:clock".parse().unwrap());

        let mut pkgs = BTreeMap::new();
        for (id, caps) in [
            (pure_id.clone(), CapabilitySet::new()),
            (net_id.clone(), net_caps),
            (root_id.clone(), CapabilitySet::new()),
        ] {
            pkgs.insert(
                (id.clone(), e1),
                ResolvedPackage {
                    id,
                    version: v1.clone(),
                    epoch: e1,
                    source: "workspace".to_string(),
                    content_hash: hash_bytes("c", b"x"),
                    api_hash: hash_bytes("a", b"x"),
                    state_epoch: 1,
                    transactional: true,
                    singleton: false,
                    entry: "src/lib.r".to_string(),
                    capabilities: caps,
                    direct_deps: BTreeMap::new(),
                },
            );
        }

        let graph = ResolvedGraph {
            root_id: root_id.clone(),
            root_epoch: e1,
            packages: pkgs,
            paths: BTreeMap::new(),
            capability_audit: vec![],
        };
        let mut sources = InMemorySourceProvider::new();
        sources.insert(
            pure_id.clone(),
            v1.clone(),
            BTreeMap::from([("src/lib.r".to_string(), b"export fn p() {}".to_vec())]),
        );
        sources.insert(
            net_id.clone(),
            v1.clone(),
            BTreeMap::from([("src/lib.r".to_string(), b"export fn n() {}".to_vec())]),
        );
        // Align content_hash for external packages.
        let mut graph = graph;
        graph
            .packages
            .get_mut(&(pure_id.clone(), e1))
            .unwrap()
            .content_hash =
            crate::hash::hash_source_tree(&sources.load_package_files(&pure_id, &v1).unwrap());
        graph
            .packages
            .get_mut(&(net_id.clone(), e1))
            .unwrap()
            .content_hash =
            crate::hash::hash_source_tree(&sources.load_package_files(&net_id, &v1).unwrap());

        let root_files = BTreeMap::from([("src/lib.r".to_string(), b"fn main() {}".to_vec())]);
        let bundle = ModuleBundle::build(&graph, &root_files, &sources).unwrap();

        let regs = vec![
            ("host:net.http".parse().unwrap(), "http_get"),
            ("fs:write".parse().unwrap(), "fs_write"),
            ("host:clock".parse().unwrap(), "now_ms"),
        ];

        assert!(
            bundle
                .filter_host_capabilities(&pure_id, e1, &regs)
                .is_empty()
        );
        assert!(!bundle.is_capability_allowed(&pure_id, e1, &regs[0].0));

        let net_allowed = bundle.filter_host_capabilities(&net_id, e1, &regs);
        assert_eq!(net_allowed, vec![&"http_get", &"now_ms"]);
        assert!(bundle.is_capability_allowed(&net_id, e1, &regs[0].0));
        assert!(!bundle.is_capability_allowed(&net_id, e1, &regs[1].0));
    }

    #[test]
    fn resolves_public_submodules_and_isolates_private_submodules() {
        let lifecycle_id: PackageId = "@std/lifecycle".parse().unwrap();
        let root_id: PackageId = "@app/service".parse().unwrap();
        let e1 = ApiEpoch::Major(1);
        let v1 = Version::new(1, 0, 0);

        let lifecycle_files = BTreeMap::from([
            (
                "src/lib.r".to_string(),
                b"pub mod scope\npub mod lazy\nmod internal\nexport fn init() {}".to_vec(),
            ),
            ("src/scope.r".to_string(), b"pub fn create() {}".to_vec()),
            ("src/lazy/mod.r".to_string(), b"pub mod sync\n".to_vec()),
            ("src/lazy/sync.r".to_string(), b"pub fn once() {}".to_vec()),
            ("src/internal.r".to_string(), b"pub fn secret() {}".to_vec()),
        ]);
        let lifecycle_hash = crate::hash::hash_source_tree(&lifecycle_files);

        let mut sources = InMemorySourceProvider::new();
        sources.insert(lifecycle_id.clone(), v1.clone(), lifecycle_files);

        let mut pkgs = BTreeMap::new();
        pkgs.insert(
            (lifecycle_id.clone(), e1),
            ResolvedPackage {
                id: lifecycle_id.clone(),
                version: v1.clone(),
                epoch: e1,
                source: "workspace".to_string(),
                content_hash: lifecycle_hash,
                api_hash: hash_bytes("a", b"lc"),
                state_epoch: 1,
                transactional: true,
                singleton: false,
                entry: "src/lib.r".to_string(),
                capabilities: CapabilitySet::new(),
                direct_deps: BTreeMap::new(),
            },
        );
        pkgs.insert(
            (root_id.clone(), e1),
            ResolvedPackage {
                id: root_id.clone(),
                version: v1.clone(),
                epoch: e1,
                source: "workspace".to_string(),
                content_hash: hash_bytes("c", b"root"),
                api_hash: hash_bytes("a", b"root"),
                state_epoch: 1,
                transactional: true,
                singleton: false,
                entry: "src/main.r".to_string(),
                capabilities: CapabilitySet::new(),
                direct_deps: BTreeMap::from([(
                    "lifecycle".to_string(),
                    (lifecycle_id.clone(), e1, false),
                )]),
            },
        );

        let graph = ResolvedGraph {
            root_id: root_id.clone(),
            root_epoch: e1,
            packages: pkgs,
            paths: BTreeMap::new(),
            capability_audit: vec![],
        };
        let root_files = BTreeMap::from([(
            "src/main.r".to_string(),
            b"use lifecycle.scope\nfn main() {}".to_vec(),
        )]);

        let bundle = ModuleBundle::build(&graph, &root_files, &sources).unwrap();
        let root_mod = ModuleKey {
            package: root_id.clone(),
            epoch: e1,
            rel_path: "src/main.r".to_string(),
        };
        assert_eq!(
            bundle
                .resolve_import(&root_mod, "lifecycle")
                .map(|k| k.rel_path.as_str()),
            Some("src/lib.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&root_mod, "lifecycle.scope")
                .map(|k| k.rel_path.as_str()),
            Some("src/scope.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&root_mod, "lifecycle.lazy")
                .map(|k| k.rel_path.as_str()),
            Some("src/lazy/mod.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&root_mod, "lifecycle.lazy.sync")
                .map(|k| k.rel_path.as_str()),
            Some("src/lazy/sync.r")
        );
        // Private submodule must NOT be exposed externally.
        assert_eq!(bundle.resolve_import(&root_mod, "lifecycle.internal"), None);
        assert_eq!(
            bundle
                .resolve_submodule(&lifecycle_id, e1, "lazy.sync")
                .map(|k| k.rel_path.as_str()),
            Some("src/lazy/sync.r")
        );
        assert_eq!(
            bundle.resolve_submodule(&lifecycle_id, e1, "internal"),
            None
        );

        // Modules inside `@std/lifecycle` can access both public and private submodules via `self.*` and direct child names.
        let lc_entry = ModuleKey {
            package: lifecycle_id.clone(),
            epoch: e1,
            rel_path: "src/lib.r".to_string(),
        };
        let lc_lazy = ModuleKey {
            package: lifecycle_id,
            epoch: e1,
            rel_path: "src/lazy/mod.r".to_string(),
        };
        assert_eq!(
            bundle
                .resolve_import(&lc_entry, "self.internal")
                .map(|k| k.rel_path.as_str()),
            Some("src/internal.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&lc_entry, "scope")
                .map(|k| k.rel_path.as_str()),
            Some("src/scope.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&lc_lazy, "sync")
                .map(|k| k.rel_path.as_str()),
            Some("src/lazy/sync.r")
        );
        assert_eq!(
            bundle
                .resolve_import(&lc_lazy, "self.scope")
                .map(|k| k.rel_path.as_str()),
            Some("src/scope.r")
        );

        // Collision between `mod lifecycle` inside root and external dep alias `lifecycle`.
        let collision_files = BTreeMap::from([
            (
                "src/main.r".to_string(),
                b"mod lifecycle\nfn main() {}".to_vec(),
            ),
            ("src/lifecycle.r".to_string(), b"pub fn x() {}".to_vec()),
        ]);
        let err = ModuleBundle::build(&graph, &collision_files, &sources).unwrap_err();
        assert!(matches!(
            err,
            BundleError::ImportNameCollision { name, .. } if name == "lifecycle"
        ));

        // Ambiguous `<name>.r` and `<name>/mod.r` fails bundle build cleanly.
        let ambiguous_files = BTreeMap::from([
            ("src/main.r".to_string(), b"mod dup\nfn main() {}".to_vec()),
            ("src/dup.r".to_string(), b"".to_vec()),
            ("src/dup/mod.r".to_string(), b"".to_vec()),
        ]);
        let err = ModuleBundle::build(&graph, &ambiguous_files, &sources).unwrap_err();
        assert!(matches!(
            err,
            BundleError::SubmoduleError {
                error: SurfaceSubmoduleError::AmbiguousFile { .. },
                ..
            }
        ));
    }
}
