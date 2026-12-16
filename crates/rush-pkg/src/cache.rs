//! Two-level content-addressed build cache (L2 Interface IR + L3 Bytecode) with
//! early cutoff via `api_hash` and topological layering for pipelined parallel builds.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::core::{ApiEpoch, PackageId};
use crate::hash::{ContentHash, Sha256};
use crate::resolver::{ResolvedGraph, ResolvedPackage};
use crate::store::{StoreError, write_atomic_file};

/// Compiler and VM parameters included in L2/L3 build cache keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildKeyConfig {
    /// Rush compiler/analyzer version string.
    pub compiler_version: String,
    /// Rush bytecode VM ABI/opcode version string.
    pub vm_version: String,
    /// Strict contract compilation mode (`Program::compile_strict` / `validate_strict_modules`).
    pub strict: bool,
}

impl Default for BuildKeyConfig {
    fn default() -> Self {
        Self {
            compiler_version: "1.2.0".to_string(),
            vm_version: "1.0.0".to_string(),
            strict: true,
        }
    }
}

/// Computes the L2 interface cache key (`InterfaceIR` / `ApiSnapshot`) for a package.
///
/// Depends only on compiler config, the package's own `content_hash`, and each direct
/// dependency's `api_hash` (so internal patch changes in dependencies preserve downstream hits).
pub fn interface_cache_key(
    cfg: &BuildKeyConfig,
    pkg_content_hash: &ContentHash,
    dep_api_hashes: &BTreeMap<String, ContentHash>,
) -> ContentHash {
    compute_build_key(
        b"rush-build-iface-v1\0",
        cfg,
        None,
        pkg_content_hash,
        dep_api_hashes,
    )
}

/// Computes the L3 bytecode artifact cache key for a package.
///
/// Includes `vm_version` in addition to L2 inputs, still isolating downstream consumers
/// from dependency implementation changes via `dep_api_hashes` (early cutoff).
pub fn bytecode_cache_key(
    cfg: &BuildKeyConfig,
    pkg_content_hash: &ContentHash,
    dep_api_hashes: &BTreeMap<String, ContentHash>,
) -> ContentHash {
    compute_build_key(
        b"rush-build-bc-v1\0",
        cfg,
        Some(&cfg.vm_version),
        pkg_content_hash,
        dep_api_hashes,
    )
}

fn compute_build_key(
    domain: &[u8],
    cfg: &BuildKeyConfig,
    vm_version: Option<&str>,
    pkg_content_hash: &ContentHash,
    dep_api_hashes: &BTreeMap<String, ContentHash>,
) -> ContentHash {
    compute_build_key_iter(
        domain,
        cfg,
        vm_version,
        pkg_content_hash,
        dep_api_hashes.len(),
        dep_api_hashes.iter().map(|(a, h)| (a.as_str(), h)),
    )
}

fn compute_build_key_iter<'a>(
    domain: &[u8],
    cfg: &BuildKeyConfig,
    vm_version: Option<&str>,
    pkg_content_hash: &ContentHash,
    dep_count: usize,
    dep_api_hashes: impl Iterator<Item = (&'a str, &'a ContentHash)>,
) -> ContentHash {
    let mut h = Sha256::new();
    h.update(domain);
    encode_str(&mut h, &cfg.compiler_version);
    if let Some(vm) = vm_version {
        h.update(&[1]);
        encode_str(&mut h, vm);
    } else {
        h.update(&[0]);
    }
    h.update(&[u8::from(cfg.strict)]);
    h.update(pkg_content_hash.as_bytes());
    h.update(&(dep_count as u64).to_le_bytes());
    for (alias, api_hash) in dep_api_hashes {
        encode_str(&mut h, alias);
        h.update(api_hash.as_bytes());
    }
    ContentHash::from_bytes(h.finalize())
}

fn encode_str(h: &mut Sha256, s: &str) {
    h.update(&(s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

/// Cache action scheduled for a single package artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageBuildAction {
    /// Artifact already exists in [`BuildCache`].
    Hit,
    /// Artifact is missing and must be compiled.
    Rebuild,
}

/// Scheduled L2/L3 build plan entry for one `(PackageId, ApiEpoch)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedPackageBuild {
    /// Package identifier.
    pub package: PackageId,
    /// Compatibility epoch.
    pub epoch: ApiEpoch,
    /// L2 interface cache key.
    pub iface_key: ContentHash,
    /// L3 bytecode cache key.
    pub bytecode_key: ContentHash,
    /// Whether L2 interface analysis is a hit or needs rebuild.
    pub iface_action: PackageBuildAction,
    /// Whether L3 bytecode compilation is a hit or needs rebuild.
    pub bytecode_action: PackageBuildAction,
}

/// Topologically layered build plan for pipelined parallel execution.
///
/// Layer `0` contains leaf packages with no dependencies; layer `k` depends only on
/// packages in layers `< k`, so every package within a layer can be built concurrently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildPlan {
    /// Dependency-ordered build layers.
    pub layers: Vec<Vec<PlannedPackageBuild>>,
}

/// Persistent two-level artifact cache rooted at `<rush_home>/cache/`.
#[derive(Clone, Debug)]
pub struct BuildCache {
    root: PathBuf,
}

impl BuildCache {
    /// Creates a [`BuildCache`] rooted at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Returns the root cache directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Stores serialized L2 interface IR bytes under `key`.
    pub fn put_interface(&self, key: &ContentHash, bytes: &[u8]) -> Result<(), StoreError> {
        self.put_blob("iface", key, bytes)
    }

    /// Reads cached L2 interface IR bytes for `key`, if present.
    pub fn get_interface(&self, key: &ContentHash) -> Result<Option<Vec<u8>>, StoreError> {
        self.get_blob("iface", key)
    }

    /// Returns `true` if L2 interface IR exists for `key`.
    pub fn has_interface(&self, key: &ContentHash) -> bool {
        self.blob_path("iface", key).is_file()
    }

    /// Stores serialized L3 bytecode bytes under `key`.
    pub fn put_bytecode(&self, key: &ContentHash, bytes: &[u8]) -> Result<(), StoreError> {
        self.put_blob("bc", key, bytes)
    }

    /// Reads cached L3 bytecode bytes for `key`, if present.
    pub fn get_bytecode(&self, key: &ContentHash) -> Result<Option<Vec<u8>>, StoreError> {
        self.get_blob("bc", key)
    }

    /// Returns `true` if L3 bytecode exists for `key`.
    pub fn has_bytecode(&self, key: &ContentHash) -> bool {
        self.blob_path("bc", key).is_file()
    }

    /// Computes a topologically layered [`BuildPlan`] with early-cutoff cache keys.
    pub fn plan_build(&self, graph: &ResolvedGraph, cfg: &BuildKeyConfig) -> BuildPlan {
        if graph.packages.is_empty() {
            return BuildPlan { layers: Vec::new() };
        }
        let n = graph.packages.len();
        let mut keys: Vec<(&PackageId, ApiEpoch)> = Vec::with_capacity(n);
        let mut pkgs: Vec<&ResolvedPackage> = Vec::with_capacity(n);
        for ((id, epoch), pkg) in &graph.packages {
            keys.push((id, *epoch));
            pkgs.push(pkg);
        }

        let mut depths = vec![None; n];
        let mut visiting = vec![false; n];
        let mut max_depth = 0usize;
        for i in 0..n {
            let d = compute_depth_idx(i, &keys, &pkgs, &mut depths, &mut visiting);
            if d > max_depth {
                max_depth = d;
            }
        }

        let mut layers = vec![Vec::new(); max_depth + 1];
        for (idx, pkg) in pkgs.iter().enumerate() {
            let depth = depths[idx].unwrap_or(0);
            let dep_count = pkg
                .direct_deps
                .values()
                .filter(|(dep_id, dep_epoch, _)| keys.binary_search(&(dep_id, *dep_epoch)).is_ok())
                .count();
            let dep_iter = || {
                pkg.direct_deps
                    .iter()
                    .filter_map(|(alias, (dep_id, dep_epoch, _))| {
                        keys.binary_search(&(dep_id, *dep_epoch))
                            .ok()
                            .map(|dep_idx| (alias.as_str(), &pkgs[dep_idx].api_hash))
                    })
            };
            let iface_key = compute_build_key_iter(
                b"rush-build-iface-v1\0",
                cfg,
                None,
                &pkg.content_hash,
                dep_count,
                dep_iter(),
            );
            let bytecode_key = compute_build_key_iter(
                b"rush-build-bc-v1\0",
                cfg,
                Some(&cfg.vm_version),
                &pkg.content_hash,
                dep_count,
                dep_iter(),
            );
            let iface_action = if self.has_interface(&iface_key) {
                PackageBuildAction::Hit
            } else {
                PackageBuildAction::Rebuild
            };
            let bytecode_action = if self.has_bytecode(&bytecode_key) {
                PackageBuildAction::Hit
            } else {
                PackageBuildAction::Rebuild
            };
            layers[depth].push(PlannedPackageBuild {
                package: pkg.id.clone(),
                epoch: pkg.epoch,
                iface_key,
                bytecode_key,
                iface_action,
                bytecode_action,
            });
        }

        BuildPlan { layers }
    }

    fn blob_path(&self, tier: &str, key: &ContentHash) -> PathBuf {
        let hex_bytes = key.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        self.root
            .join(tier)
            .join(&hex[..2])
            .join(format!("{hex}.bin"))
    }

    fn put_blob(&self, tier: &str, key: &ContentHash, bytes: &[u8]) -> Result<(), StoreError> {
        let dest = self.blob_path(tier, key);
        if dest.is_file() {
            return Ok(());
        }
        if let Err(err) = write_atomic_file(&dest, bytes) {
            if dest.is_file() {
                return Ok(());
            }
            return Err(StoreError::Io {
                path: dest,
                message: err.to_string(),
            });
        }
        Ok(())
    }

    fn get_blob(&self, tier: &str, key: &ContentHash) -> Result<Option<Vec<u8>>, StoreError> {
        let path = self.blob_path(tier, key);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::Io {
                path,
                message: e.to_string(),
            }),
        }
    }
}

fn compute_depth_idx(
    idx: usize,
    keys: &[(&PackageId, ApiEpoch)],
    pkgs: &[&ResolvedPackage],
    memo: &mut [Option<usize>],
    visiting: &mut [bool],
) -> usize {
    if let Some(d) = memo[idx] {
        return d;
    }
    if visiting[idx] {
        return 0;
    }
    visiting[idx] = true;
    let mut max_child = None;
    for (dep_id, dep_epoch, _) in pkgs[idx].direct_deps.values() {
        if let Ok(dep_idx) = keys.binary_search(&(dep_id, *dep_epoch)) {
            let d = compute_depth_idx(dep_idx, keys, pkgs, memo, visiting);
            max_child = Some(max_child.map_or(d, |cur: usize| cur.max(d)));
        }
    }
    visiting[idx] = false;
    let depth = max_child.map_or(0, |d| d + 1);
    memo[idx] = Some(depth);
    depth
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::core::{CapabilitySet, Version};
    use crate::hash::hash_bytes;
    use crate::resolver::ResolvedPackage;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rush-pkg-cache-test-{name}-{}-{seq}",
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

    fn sample_graph(
        math_content: ContentHash,
        math_api: ContentHash,
        app_content: ContentHash,
    ) -> ResolvedGraph {
        let math_id: PackageId = "@std/math".parse().unwrap();
        let app_id: PackageId = "@app/main".parse().unwrap();
        let e1 = ApiEpoch::Major(1);
        let v1: Version = "1.0.0".parse().unwrap();

        let math_pkg = ResolvedPackage {
            id: math_id.clone(),
            version: v1.clone(),
            epoch: e1,
            source: "git+https://example.com/math#1111111111111111111111111111111111111111"
                .to_string(),
            content_hash: math_content,
            api_hash: math_api,
            state_epoch: 1,
            transactional: true,
            singleton: false,
            entry: "src/lib.r".to_string(),
            capabilities: CapabilitySet::new(),
            direct_deps: BTreeMap::new(),
        };
        let app_pkg = ResolvedPackage {
            id: app_id.clone(),
            version: v1,
            epoch: e1,
            source: "workspace".to_string(),
            content_hash: app_content,
            api_hash: hash_bytes("api", b"app"),
            state_epoch: 1,
            transactional: true,
            singleton: false,
            entry: "src/lib.r".to_string(),
            capabilities: CapabilitySet::new(),
            direct_deps: BTreeMap::from([("math".to_string(), (math_id.clone(), e1, false))]),
        };

        ResolvedGraph {
            root_id: app_id.clone(),
            root_epoch: e1,
            packages: BTreeMap::from([((math_id, e1), math_pkg), ((app_id, e1), app_pkg)]),
            paths: BTreeMap::new(),
            capability_audit: vec![],
        }
    }

    #[test]
    fn pipelined_layers_and_early_cutoff_preserve_downstream_hits() {
        let tmp = TempDir::new("early-cutoff");
        let cache = BuildCache::new(tmp.0.join("cache"));
        let cfg = BuildKeyConfig::default();

        let math_c1 = hash_bytes("c", b"math-v1");
        let math_api1 = hash_bytes("api", b"math-api-v1");
        let app_c = hash_bytes("c", b"app");

        let g1 = sample_graph(math_c1, math_api1, app_c);
        let plan1 = cache.plan_build(&g1, &cfg);
        assert_eq!(plan1.layers.len(), 2);
        assert_eq!(plan1.layers[0][0].package.to_string(), "@std/math");
        assert_eq!(plan1.layers[1][0].package.to_string(), "@app/main");
        assert_eq!(plan1.layers[0][0].iface_action, PackageBuildAction::Rebuild);
        assert_eq!(
            plan1.layers[1][0].bytecode_action,
            PackageBuildAction::Rebuild
        );

        // Populate L2 and L3 caches for both packages.
        for layer in &plan1.layers {
            for item in layer {
                cache.put_interface(&item.iface_key, b"iface-ir").unwrap();
                cache.put_bytecode(&item.bytecode_key, b"bc-chunk").unwrap();
            }
        }
        assert_eq!(
            cache
                .get_bytecode(&plan1.layers[1][0].bytecode_key)
                .unwrap(),
            Some(b"bc-chunk".to_vec())
        );

        // Patch @std/math implementation (`content_hash` changes, `api_hash` UNCHANGED).
        let math_c2 = hash_bytes("c", b"math-v1-patch");
        let g2 = sample_graph(math_c2, math_api1, app_c);
        let plan2 = cache.plan_build(&g2, &cfg);
        assert_eq!(plan2.layers[0][0].iface_action, PackageBuildAction::Rebuild);
        assert_eq!(
            plan2.layers[0][0].bytecode_action,
            PackageBuildAction::Rebuild
        );
        // Early cutoff: @app/main stays Hit for both L2 and L3!
        assert_eq!(plan2.layers[1][0].iface_action, PackageBuildAction::Hit);
        assert_eq!(plan2.layers[1][0].bytecode_action, PackageBuildAction::Hit);

        // Now change @std/math's public `api_hash` -> @app/main must rebuild.
        let math_api2 = hash_bytes("api", b"math-api-v2");
        let g3 = sample_graph(math_c2, math_api2, app_c);
        let plan3 = cache.plan_build(&g3, &cfg);
        assert_eq!(plan3.layers[1][0].iface_action, PackageBuildAction::Rebuild);
        assert_eq!(
            plan3.layers[1][0].bytecode_action,
            PackageBuildAction::Rebuild
        );
    }
}
