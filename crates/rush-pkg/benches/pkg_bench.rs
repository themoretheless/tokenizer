//! Benchmarks for `rush-pkg` build/cache pipeline, CAS, Git batch/meta cache,
//! and CLI startup/execution latency.
//!
//! Run with:
//! `cargo build --locked --release -p rush-pkg && cargo bench --locked -p rush-pkg --bench pkg_bench`

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rush_pkg::{
    ApiEpoch, ApiSnapshot, BuildCache, BuildKeyConfig, CapabilitySet, CasStore, DependencySpec,
    ExportedItem, GitPackageIndex, InMemoryIndex, InMemorySourceProvider, IndexEntry, ModuleBundle,
    PackageBuildAction, PackageId, PackageManifest, ParamSpec, ResolveOptions, ResolvedGraph,
    ResolvedPackage, TypeRef, Version, diff_api, hash_bytes, hash_source_tree, resolve,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "rush-pkg-bench-{prefix}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        make_writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_writable(dir: &Path) {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.permissions().readonly() {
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
            let _ = fs::set_permissions(dir, perms);
        }
        if meta.is_dir()
            && !meta.file_type().is_symlink()
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                make_writable(&entry.path());
            }
        }
    }
}

fn main() {
    if cfg!(debug_assertions) {
        println!("pkg_bench skipped outside optimized release/bench profile");
        return;
    }

    let iters_override = env::var("RUSH_PKG_BENCH_ITERS")
        .ok()
        .map(|s| {
            s.parse::<usize>()
                .expect("RUSH_PKG_BENCH_ITERS must be > 0")
        })
        .inspect(|n| assert!(*n > 0, "RUSH_PKG_BENCH_ITERS must be > 0"));

    println!("rush-pkg build, cache, git & CLI benchmarks (lower is better)");
    println!(
        "{:<38} {:>6} {:>12} {:>12} {:>12} {:>12}",
        "benchmark", "iters", "min", "p50", "p95", "mean"
    );
    println!("{}", "-".repeat(96));

    bench_group_a(iters_override);
    bench_group_b(iters_override);
    bench_group_c(iters_override);
}

fn measure<T>(
    name: &str,
    warmup: usize,
    default_iters: usize,
    override_iters: Option<usize>,
    mut f: impl FnMut() -> T,
) {
    let iters = override_iters.unwrap_or(default_iters);
    for _ in 0..warmup.min(iters) {
        black_box(f());
    }
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let start = Instant::now();
        black_box(f());
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    let min = samples[0];
    let p50 = samples[samples.len() / 2];
    let p95_idx = ((samples.len() - 1) * 95) / 100;
    let p95 = samples[p95_idx];
    let total: Duration = samples.iter().copied().sum();
    let mean = total / (samples.len() as u32);

    println!(
        "{:<38} {:>6} {:>12} {:>12} {:>12} {:>12}",
        name,
        iters,
        fmt_dur(min),
        fmt_dur(p50),
        fmt_dur(p95),
        fmt_dur(mean)
    );
}

fn fmt_dur(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns < 1_000 {
        format!("{ns} ns")
    } else if ns < 1_000_000 {
        format!("{:.1} us", ns as f64 / 1_000.0)
    } else {
        format!("{:.2} ms", ns as f64 / 1_000_000.0)
    }
}

fn pkg(s: &str) -> PackageId {
    s.parse().expect("valid pkg")
}

fn ver(s: &str) -> Version {
    s.parse().expect("valid ver")
}

fn bench_group_a(iters_override: Option<usize>) {
    // 1. MVS resolution over 50 packages across multiple epochs.
    let (root_manifest, index_50) = build_synthetic_dag(50);
    let opts_50 = ResolveOptions::from_root(&root_manifest, 10_000, ver("1.2.0"));
    measure("a/mvs_resolve_50_pkgs", 10, 200, iters_override, || {
        resolve(&root_manifest, &index_50, &opts_50).expect("50-pkg DAG resolves")
    });

    // 2. SHA-256 Merkle hash across 50 files (~100 KiB).
    let mut tree_100k = BTreeMap::new();
    for i in 0..50 {
        let content = format!("// module {i}\n{}\n", "let x = 1 + 2 * 3\n".repeat(110));
        tree_100k.insert(format!("src/mod_{i:02}.r"), content.into_bytes());
    }
    measure(
        "a/sha256_tree_50_files_100k",
        10,
        200,
        iters_override,
        || hash_source_tree(&tree_100k),
    );

    // 3. Machine-Checked SemVer diff + api_hash on 100 exports.
    let snap_a = build_snapshot_100();
    let mut snap_b = snap_a.clone();
    snap_b.exports.insert(
        "fn_extra".to_string(),
        ExportedItem::Function {
            params: vec![ParamSpec {
                name: "x".to_string(),
                ty: TypeRef::Number,
                has_default: false,
            }],
            ret: TypeRef::Number,
            is_async: false,
            is_transactional: true,
        },
    );
    measure(
        "a/semver_api_diff_100_exports",
        10,
        300,
        iters_override,
        || diff_api(&snap_a, &snap_b),
    );

    // 4. Parallel ModuleBundle verification across 24 external packages * 5 .r files (120 modules).
    let (bundle_graph, bundle_root_files, bundle_sources) = build_bundle_fixture(24, 5);
    measure(
        "a/bundle_build_parallel_24_pkgs",
        5,
        50,
        iters_override,
        || {
            ModuleBundle::build(&bundle_graph, &bundle_root_files, &bundle_sources)
                .expect("bundle builds")
        },
    );

    // 5 & 6. BuildCache L2/L3 plan & early cutoff across 50 packages.
    let tmp = TempDir::new("build-cache");
    let build_cache = BuildCache::new(tmp.path().join("cache"));
    let cfg = BuildKeyConfig::default();
    let warm_graph = resolve(&root_manifest, &index_50, &opts_50).unwrap();
    let initial_plan = build_cache.plan_build(&warm_graph, &cfg);
    for layer in &initial_plan.layers {
        for item in layer {
            build_cache
                .put_interface(&item.iface_key, b"iface-ir")
                .unwrap();
            build_cache
                .put_bytecode(&item.bytecode_key, b"bc-chunk")
                .unwrap();
        }
    }

    measure(
        "a/build_cache_plan_50_pkgs_hit",
        10,
        300,
        iters_override,
        || {
            let plan = build_cache.plan_build(&warm_graph, &cfg);
            assert!(
                plan.layers
                    .iter()
                    .flatten()
                    .all(|p| p.bytecode_action == PackageBuildAction::Hit)
            );
            plan
        },
    );

    // Mutate only leaf package content_hash while keeping api_hash identical -> 1 rebuild + 49 hits.
    let mut patched_graph = warm_graph;
    let leaf_key = (pkg("@std/pkg-00"), ApiEpoch::Major(1));
    if let Some(leaf) = patched_graph.packages.get_mut(&leaf_key) {
        leaf.content_hash = hash_bytes("patch", b"leaf-patch-1");
    }
    measure(
        "a/build_cache_early_cutoff_patch",
        10,
        300,
        iters_override,
        || {
            let plan = build_cache.plan_build(&patched_graph, &cfg);
            let rebuilds: usize = plan
                .layers
                .iter()
                .flatten()
                .filter(|p| p.bytecode_action == PackageBuildAction::Rebuild)
                .count();
            assert_eq!(rebuilds, 1);
            plan
        },
    );
}

fn bench_group_b(iters_override: Option<usize>) {
    // 1 & 2. CasStore put_tree & verified get_tree on 20 files.
    let tmp = TempDir::new("cas-bench");
    let cas = CasStore::new(tmp.path().join("packages"));
    let mut base_files = BTreeMap::new();
    base_files.insert(
        "rush.pkg".to_string(),
        b"[package]\nname=\"@std/cas\"".to_vec(),
    );
    for i in 0..19 {
        base_files.insert(
            format!("src/mod_{i:02}.r"),
            format!("export fn f_{i}() -> int {{ return {i}i }}").into_bytes(),
        );
    }
    let stable_hash = cas.put_tree(&base_files).unwrap();

    let mut put_seq = 0u64;
    measure("b/cas_put_tree_20_files", 2, 25, iters_override, || {
        put_seq += 1;
        let mut files = base_files.clone();
        files.insert(
            "src/mod_00.r".to_string(),
            format!("export fn f_0() -> int {{ return {put_seq}i }}").into_bytes(),
        );
        cas.put_tree(&files).unwrap()
    });

    measure(
        "b/cas_get_tree_verified_20_files",
        5,
        100,
        iters_override,
        || cas.get_tree(&stable_hash).unwrap(),
    );

    // 3 & 4. Real Git repository with 10 tags x 20 files: cold vs warm (.meta cache + lazy tree).
    let git_repo = tmp.path().join("git_repo");
    init_git_repo(&git_repo);
    for t in 0..10 {
        let mut files = vec![(
            "rush.pkg".to_string(),
            "[package]\nname = \"@std/benchlib\"\n".to_string(),
        )];
        files.push((
            "src/lib.r".to_string(),
            format!("export fn ver_num() -> int {{ return {t}i }}"),
        ));
        for f in 0..18 {
            files.push((
                format!("src/sub/f_{f:02}.r"),
                format!("fn h_{f}() -> int {{ return {}i }}", t * 100 + f),
            ));
        }
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        commit_and_tag(
            &git_repo,
            &refs,
            &format!("v1.{t}.0"),
            1_000 + t as u64 * 100,
        );
    }

    let root_src = format!(
        "[package]\nname = \"@app/git-bench\"\nversion = \"1.0.0\"\n[dependencies]\n\"@std/benchlib\" = {{ git = \"{}\", version = \"1.5.0\" }}\n[policy]\ncooldown = \"0s\"\n",
        git_repo.display()
    );
    let root = PackageManifest::parse(&root_src).unwrap();
    let opts = ResolveOptions::from_root(&root, 100_000, ver("1.2.0"));
    let root_files = BTreeMap::from([("src/lib.r".to_string(), b"import benchlib".to_vec())]);

    let mut cold_seq = 0u64;
    measure(
        "b/git_cold_resolve_10_tags_20_files",
        1,
        5,
        iters_override,
        || {
            cold_seq += 1;
            let cold_cache = tmp.path().join(format!("cold-{cold_seq}"));
            let idx = GitPackageIndex::new(cold_cache);
            let g = resolve(&root, &idx, &opts).unwrap();
            ModuleBundle::build(&g, &root_files, &idx).unwrap()
        },
    );

    let warm_cache = tmp.path().join("warm-git");
    let warm_idx = GitPackageIndex::new(warm_cache.clone());
    let warm_g = resolve(&root, &warm_idx, &opts).unwrap();
    ModuleBundle::build(&warm_g, &root_files, &warm_idx).unwrap();

    measure(
        "b/git_warm_resolve_10_tags_meta_hit",
        1,
        10,
        iters_override,
        || {
            let idx = GitPackageIndex::new(warm_cache.clone());
            let g = resolve(&root, &idx, &opts).unwrap();
            ModuleBundle::build(&g, &root_files, &idx).unwrap()
        },
    );
}

fn bench_group_c(iters_override: Option<usize>) {
    let bin_path = find_release_binary();
    if !bin_path.is_file() {
        println!(
            "skipping CLI benchmarks: release binary not found at {}",
            bin_path.display()
        );
        return;
    }

    let tmp = TempDir::new("cli-bench");
    let repo = tmp.path().join("math_repo");
    let proj = tmp.path().join("app");
    let rush_home = tmp.path().join("rush_home");
    let vendor_dir = proj.join("vendor");
    let bundle_out = proj.join("app.rbundle");
    fs::create_dir_all(&proj).unwrap();
    init_git_repo(&repo);
    commit_and_tag(
        &repo,
        &[
            ("rush.pkg", "[package]\nname = \"@std/math\"\n"),
            ("src/lib.r", "export fn pi() -> number { return 3.14 }"),
        ],
        "v1.0.0",
        1_000,
    );

    let bin_s = bin_path.to_string_lossy().to_string();
    let proj_s = proj.to_string_lossy().to_string();
    let home_s = rush_home.to_string_lossy().to_string();
    let repo_s = repo.to_string_lossy().to_string();
    let vendor_s = vendor_dir.to_string_lossy().to_string();
    let bundle_s = bundle_out.to_string_lossy().to_string();

    run_cli(
        &bin_s,
        &[
            "--manifest-dir",
            &proj_s,
            "--rush-home",
            &home_s,
            "init",
            "@app/cli",
        ],
    );
    run_cli(
        &bin_s,
        &[
            "--manifest-dir",
            &proj_s,
            "--rush-home",
            &home_s,
            "add",
            "@std/math",
            "--git",
            &repo_s,
            "--version",
            "1.0.0",
        ],
    );
    run_cli(
        &bin_s,
        &[
            "--manifest-dir",
            &proj_s,
            "--rush-home",
            &home_s,
            "--now",
            "500000",
            "sync",
        ],
    );
    run_cli(
        &bin_s,
        &[
            "--manifest-dir",
            &proj_s,
            "--rush-home",
            &home_s,
            "vendor",
            "--out",
            &vendor_s,
        ],
    );

    measure("c/cli_startup_help", 3, 25, iters_override, || {
        run_cli(&bin_s, &["--help"]);
    });

    measure("c/cli_sync_online_warm", 1, 10, iters_override, || {
        run_cli(
            &bin_s,
            &[
                "--manifest-dir",
                &proj_s,
                "--rush-home",
                &home_s,
                "--now",
                "500000",
                "sync",
            ],
        );
    });

    measure(
        "c/cli_sync_frozen_offline_vendor",
        3,
        25,
        iters_override,
        || {
            run_cli(
                &bin_s,
                &[
                    "--manifest-dir",
                    &proj_s,
                    "--rush-home",
                    &home_s,
                    "--vendor-dir",
                    &vendor_s,
                    "sync",
                    "--frozen",
                    "--offline",
                ],
            );
        },
    );

    measure("c/cli_bundle_offline_vendor", 3, 25, iters_override, || {
        run_cli(
            &bin_s,
            &[
                "--manifest-dir",
                &proj_s,
                "--rush-home",
                &home_s,
                "--vendor-dir",
                &vendor_s,
                "bundle",
                "--offline",
                "-o",
                &bundle_s,
            ],
        );
    });

    measure("c/cli_verify_cas", 3, 25, iters_override, || {
        run_cli(
            &bin_s,
            &["--manifest-dir", &proj_s, "--rush-home", &home_s, "verify"],
        );
    });

    measure("c/cli_why_offline", 3, 25, iters_override, || {
        run_cli(
            &bin_s,
            &[
                "--manifest-dir",
                &proj_s,
                "--rush-home",
                &home_s,
                "why",
                "@std/math",
                "--offline",
            ],
        );
    });

    // 30-package Git monorepo resolve (warm mirror + RWS1 + RGM1 caches, 20 root deps + transitive pkg00).
    let mono_repo = tmp.path().join("mono30");
    let mono_cache = tmp.path().join("mono_cache");
    init_git_repo(&mono_repo);
    let mut mono_files: Vec<(String, String)> = vec![
        (
            "rush.pkg".to_string(),
            "[package]\nname = \"@mono/hub\"\nversion = \"0.1.0\"\n[workspace]\nmembers = [\"packages/*\"]\n"
                .to_string(),
        ),
        (
            "packages/pkg00/rush.pkg".to_string(),
            "[package]\nname = \"@mono/pkg00\"\n".to_string(),
        ),
        (
            "packages/pkg00/src/lib.r".to_string(),
            "export fn base() -> int { return 0i }".to_string(),
        ),
    ];
    for i in 1..30 {
        mono_files.push((
            format!("packages/pkg{i:02}/rush.pkg"),
            format!(
                "[package]\nname = \"@mono/pkg{i:02}\"\n[dependencies]\npkg00 = {{ package = \"@mono/pkg00\", path = \"../pkg00\", version = \"1.0.0\" }}\n"
            ),
        ));
        mono_files.push((
            format!("packages/pkg{i:02}/src/lib.r"),
            format!("import pkg00\nexport fn f_{i:02}() -> int {{ return {i}i }}"),
        ));
    }
    let mono_refs: Vec<(&str, &str)> = mono_files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    commit_and_tag(&mono_repo, &mono_refs, "packages/pkg00/v1.0.0", 2_000);
    for i in 1..30 {
        run_git(
            &mono_repo,
            &[
                "tag",
                "-a",
                &format!("packages/pkg{i:02}/v1.0.0"),
                "-m",
                "tag",
            ],
            2_000,
        );
    }

    let mut mono_root_src = String::from(
        "[package]\nname = \"@app/mono-bench\"\nversion = \"1.0.0\"\n[dependencies]\n",
    );
    for i in 10..30 {
        mono_root_src.push_str(&format!(
            "p{i:02} = {{ package = \"@mono/pkg{i:02}\", git = \"{}\", version = \"1.0.0\" }}\n",
            mono_repo.display()
        ));
    }
    mono_root_src.push_str("[policy]\ncooldown = \"0s\"\n");
    let mono_root = PackageManifest::parse(&mono_root_src).unwrap();
    let mono_opts = ResolveOptions::from_root(&mono_root, 10_000, ver("1.2.0"));
    let mono_warm = GitPackageIndex::new(mono_cache.clone());
    resolve(&mono_root, &mono_warm, &mono_opts).unwrap();

    measure(
        "c/monorepo_30_pkgs_resolve_warm",
        1,
        5,
        iters_override,
        || {
            let idx = GitPackageIndex::new(mono_cache.clone());
            resolve(&mono_root, &idx, &mono_opts).unwrap()
        },
    );
}

fn find_release_binary() -> PathBuf {
    if let Ok(p) = env::var("RUSH_PKG_BIN") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/rush-pkg")
}

fn run_cli(bin: &str, args: &[&str]) {
    let out = Command::new(bin)
        .args(args)
        .output()
        .expect("spawn rush-pkg");
    assert!(
        out.status.success(),
        "rush-pkg {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-b", "main"], 1_000);
    run_git(dir, &["config", "user.name", "Bench"], 1_000);
    run_git(dir, &["config", "user.email", "bench@rush.dev"], 1_000);
    run_git(dir, &["config", "commit.gpgsign", "false"], 1_000);
    run_git(dir, &["config", "tag.gpgsign", "false"], 1_000);
}

fn commit_and_tag(dir: &Path, files: &[(&str, &str)], tag: &str, ts: u64) {
    for (rel, content) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
    }
    run_git(dir, &["add", "-A"], ts);
    run_git(dir, &["commit", "-m", tag], ts);
    run_git(dir, &["tag", "-a", tag, "-m", tag], ts);
}

fn run_git(cwd: &Path, args: &[&str], ts: u64) {
    let date = format!("@{ts} +0000");
    let out = Command::new("git")
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn build_synthetic_dag(count: usize) -> (PackageManifest, InMemoryIndex) {
    let mut index = InMemoryIndex::new();
    for i in 0..count {
        let id = pkg(&format!("@std/pkg-{i:02}"));
        let mut deps = Vec::new();
        if i > 0 {
            let prev = format!("@std/pkg-{:02}", i - 1);
            deps.push(DependencySpec {
                alias: format!("p_{}", i - 1),
                package: pkg(&prev),
                req: "1.0.0".parse().unwrap(),
                is_public: false,
                path: None,
                git: None,
            });
        }
        if i >= 2 {
            let skip = format!("@std/pkg-{:02}", i / 2);
            if skip != format!("@std/pkg-{:02}", i - 1) {
                deps.push(DependencySpec {
                    alias: format!("s_{}", i / 2),
                    package: pkg(&skip),
                    req: "1.0.0".parse().unwrap(),
                    is_public: false,
                    path: None,
                    git: None,
                });
            }
        }
        for patch in 0..3 {
            let v = format!("1.{patch}.0");
            index.insert(IndexEntry {
                package: id.clone(),
                version: ver(&v),
                source: "registry+https://registry.rush.dev".to_string(),
                content_hash: hash_bytes("c", format!("{id}@{v}").as_bytes()),
                api_hash: hash_bytes("a", format!("{id}@1").as_bytes()),
                state_epoch: 1,
                lang_min: Some(ver("1.0.0")),
                published_at_secs: 100,
                transactional: true,
                singleton: false,
                entry: "src/lib.r".to_string(),
                capabilities: CapabilitySet::new(),
                public_deps: vec![],
                deps: deps.clone(),
                yanked: None,
                advisories: vec![],
            });
        }
    }

    let manifest_src = format!(
        "[package]\nname = \"@app/dag50\"\nversion = \"1.0.0\"\n[dependencies]\n\"@std/pkg-{:02}\" = \"1.0.0\"\n[policy]\ncooldown = \"0s\"\n",
        count - 1
    );
    (PackageManifest::parse(&manifest_src).unwrap(), index)
}

fn build_snapshot_100() -> ApiSnapshot {
    let mut exports = BTreeMap::new();
    for i in 0..100 {
        exports.insert(
            format!("fn_{i:03}"),
            ExportedItem::Function {
                params: vec![
                    ParamSpec {
                        name: "a".to_string(),
                        ty: TypeRef::Vec3,
                        has_default: false,
                    },
                    ParamSpec {
                        name: "b".to_string(),
                        ty: TypeRef::Number,
                        has_default: true,
                    },
                ],
                ret: TypeRef::Vec3,
                is_async: false,
                is_transactional: true,
            },
        );
    }
    ApiSnapshot {
        package: pkg("@std/api100"),
        state_epoch: 1,
        transactional: true,
        capabilities: CapabilitySet::new(),
        public_deps: BTreeMap::new(),
        exports,
    }
}

fn build_bundle_fixture(
    pkg_count: usize,
    files_per_pkg: usize,
) -> (
    ResolvedGraph,
    BTreeMap<String, Vec<u8>>,
    InMemorySourceProvider,
) {
    let mut packages = BTreeMap::new();
    let mut sources = InMemorySourceProvider::new();
    let mut root_deps = BTreeMap::new();
    let e1 = ApiEpoch::Major(1);
    let v1 = ver("1.0.0");

    for i in 0..pkg_count {
        let id = pkg(&format!("@std/mod-{i:02}"));
        let mut files = BTreeMap::new();
        files.insert(
            "src/lib.r".to_string(),
            format!("export fn f_{i}() -> int {{ return {i}i }}").into_bytes(),
        );
        for f in 1..files_per_pkg {
            files.insert(
                format!("src/sub_{f}.r"),
                format!("fn helper_{f}() -> int {{ return {f}i }}").into_bytes(),
            );
        }
        let hash = hash_source_tree(&files);
        sources.insert(id.clone(), v1.clone(), files);
        root_deps.insert(format!("m_{i:02}"), (id.clone(), e1, false));
        packages.insert(
            (id.clone(), e1),
            ResolvedPackage {
                id,
                version: v1.clone(),
                epoch: e1,
                source: "git+https://example.com/pkg#1111111111111111111111111111111111111111"
                    .to_string(),
                content_hash: hash,
                api_hash: hash_bytes("api", b"1"),
                state_epoch: 1,
                transactional: true,
                singleton: false,
                entry: "src/lib.r".to_string(),
                capabilities: CapabilitySet::new(),
                direct_deps: BTreeMap::new(),
            },
        );
    }

    let root_id = pkg("@app/bundle-bench");
    packages.insert(
        (root_id.clone(), e1),
        ResolvedPackage {
            id: root_id.clone(),
            version: v1,
            epoch: e1,
            source: "workspace".to_string(),
            content_hash: hash_bytes("root", b"0"),
            api_hash: hash_bytes("api", b"0"),
            state_epoch: 1,
            transactional: true,
            singleton: false,
            entry: "src/lib.r".to_string(),
            capabilities: CapabilitySet::new(),
            direct_deps: root_deps,
        },
    );

    let graph = ResolvedGraph {
        root_id,
        root_epoch: e1,
        packages,
        paths: BTreeMap::new(),
        capability_audit: vec![],
    };
    let root_files = BTreeMap::from([("src/lib.r".to_string(), b"export fn main() {}".to_vec())]);
    (graph, root_files, sources)
}
