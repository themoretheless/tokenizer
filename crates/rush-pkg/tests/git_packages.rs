use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use rush_pkg::{
    ApiEpoch, ApiSnapshot, CapabilitySet, ExportedItem, GitError, GitOid, GitPackageIndex,
    GitStore, GitUrl, Lockfile, ModuleBundle, PackageId, PackageManifest, ParamSpec, ResolveError,
    ResolveMode, ResolveOptions, TypeRef, Version, parse_locked_git_source, resolve,
    validate_subdir, verify_channel_update,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rush-pkg-git-test-{prefix}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn run_git(cwd: &Path, args: &[&str], ts: Option<u64>) -> String {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(epoch) = ts {
        let date = format!("@{epoch} +0000");
        cmd.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
    }
    cmd.args(args);
    let out = cmd.output().expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-b", "main"], None);
    run_git(dir, &["config", "user.name", "Rush Test"], None);
    run_git(dir, &["config", "user.email", "test@rush.dev"], None);
    run_git(dir, &["config", "commit.gpgsign", "false"], None);
    run_git(dir, &["config", "tag.gpgsign", "false"], None);
}

fn commit_files(dir: &Path, files: &[(&str, &str)], msg: &str, ts: u64) -> GitOid {
    for (rel, content) in files {
        let full = dir.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&full, content).unwrap();
    }
    run_git(dir, &["add", "-A"], Some(ts));
    run_git(dir, &["commit", "-m", msg], Some(ts));
    run_git(dir, &["rev-parse", "HEAD"], None)
        .parse()
        .expect("valid commit oid")
}

fn tag_annotated(dir: &Path, tag: &str, ts: u64) {
    run_git(dir, &["tag", "-a", tag, "-m", tag], Some(ts));
}

fn pkg(s: &str) -> PackageId {
    s.parse().unwrap()
}

fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

#[test]
fn git_semver_tags_mvs_and_latest_and_bundle() {
    let tmp = TempDir::new("semver");
    let math_repo = tmp.path().join("math");
    let geom_repo = tmp.path().join("geom");
    let cache = tmp.path().join("cache");
    init_repo(&math_repo);
    init_repo(&geom_repo);

    commit_files(
        &math_repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/math"
version = "1.0.0"
"#,
            ),
            ("src/lib.r", "export fn pi() -> number { return 3.1 }"),
        ],
        "v1.0.0",
        1_000,
    );
    tag_annotated(&math_repo, "v1.0.0", 1_000);

    let oid_12 = commit_files(
        &math_repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/math"
version = "1.2.0"
"#,
            ),
            ("src/lib.r", "export fn pi() -> number { return 3.14 }"),
        ],
        "v1.2.0",
        2_000,
    );
    tag_annotated(&math_repo, "v1.2.0", 2_000);

    let oid_15 = commit_files(
        &math_repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/math"
version = "1.5.0"
"#,
            ),
            ("src/lib.r", "export fn pi() -> number { return 3.14159 }"),
        ],
        "v1.5.0",
        3_000,
    );
    tag_annotated(&math_repo, "v1.5.0", 3_000);

    // Major 2.0.0 exists in the same git repo and must NOT be selected by 1.x constraints.
    commit_files(
        &math_repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/math"
version = "2.0.0"
"#,
            ),
            ("src/lib.r", "export fn tau() -> number { return 6.28 }"),
        ],
        "v2.0.0",
        4_000,
    );
    tag_annotated(&math_repo, "v2.0.0", 4_000);

    let geom_manifest = format!(
        r#"
[package]
name = "@std/geom"
version = "1.0.0"

[public_dependencies]
"@std/math" = {{ git = "{}", version = "1.2.0" }}
"#,
        math_repo.display()
    );
    commit_files(
        &geom_repo,
        &[
            ("rush.pkg", &geom_manifest),
            (
                "src/lib.r",
                "import math\nexport fn area(r: number) -> number { return math.pi() * r * r }",
            ),
        ],
        "geom v1.0.0",
        5_000,
    );
    tag_annotated(&geom_repo, "v1.0.0", 5_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/cad"
version = "0.1.0"

[dependencies]
"@std/math" = {{ git = "{}", version = "1.0.0" }}
"@std/geom" = {{ git = "{}", version = "1.0.0" }}

[policy]
cooldown = "0s"
"#,
        math_repo.display(),
        geom_repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);

    // MVS selects 1.2.0 (lowest version satisfying >=1.0.0 and >=1.2.0).
    let opts = ResolveOptions::from_root(&root, 100_000, ver("1.2.0"));
    let mvs_graph = resolve(&root, &index, &opts).expect("git MVS resolves");
    let math_mvs = &mvs_graph.packages[&(pkg("@std/math"), ApiEpoch::Major(1))];
    assert_eq!(math_mvs.version, ver("1.2.0"));
    let parsed_src = parse_locked_git_source(&math_mvs.source).expect("git lock source");
    assert_eq!(parsed_src.commit, oid_12);

    // Lockfile round-trip preserves exact commit OID.
    let lock_text = mvs_graph.to_lockfile(ver("1.2.0")).to_toml_string();
    let lock = Lockfile::parse(&lock_text).unwrap();
    let locked_math = lock
        .packages
        .iter()
        .find(|p| p.id == pkg("@std/math"))
        .unwrap();
    assert_eq!(
        parse_locked_git_source(&locked_math.source).unwrap().commit,
        oid_12
    );

    // Latest selects 1.5.0 within epoch 1.
    let mut latest_opts = opts;
    latest_opts.mode = ResolveMode::Latest;
    let latest_graph = resolve(&root, &index, &latest_opts).expect("git Latest resolves");
    let math_latest = &latest_graph.packages[&(pkg("@std/math"), ApiEpoch::Major(1))];
    assert_eq!(math_latest.version, ver("1.5.0"));
    assert_eq!(
        parse_locked_git_source(&math_latest.source).unwrap().commit,
        oid_15
    );

    // ModuleBundle builds and verifies git tree hashes.
    let mut root_files = BTreeMap::new();
    root_files.insert("src/lib.r".to_string(), b"import geom".to_vec());
    let bundle = ModuleBundle::build(&latest_graph, &root_files, &index).expect("bundle builds");
    let geom_mod = &bundle.modules[&bundle.packages[&(pkg("@std/geom"), ApiEpoch::Major(1))].entry];
    assert!(geom_mod.source.contains("math.pi()"));
}

#[test]
fn git_monorepo_subdir_and_tag_prefix() {
    let tmp = TempDir::new("monorepo");
    let mono = tmp.path().join("mono");
    let cache = tmp.path().join("cache");
    init_repo(&mono);

    commit_files(
        &mono,
        &[
            (
                "packages/noise/rush.pkg",
                r#"
[package]
name = "@studio/noise"
version = "1.0.0"
"#,
            ),
            (
                "packages/noise/src/lib.r",
                "export fn seed() -> int { return 7i }",
            ),
        ],
        "noise v1.0.0",
        1_000,
    );
    tag_annotated(&mono, "noise-v1.0.0", 1_000);

    commit_files(
        &mono,
        &[
            (
                "packages/geom/rush.pkg",
                r#"
[package]
name = "@studio/geom"
version = "1.0.0"
entry = "src/geom.r"
"#,
            ),
            (
                "packages/geom/src/geom.r",
                "export fn unit() -> int { return 1i }",
            ),
        ],
        "geom v1.0.0",
        2_000,
    );
    tag_annotated(&mono, "geom-v1.0.0", 2_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/mono-consumer"
version = "0.1.0"

[dependencies]
"@studio/noise" = {{ git = "{}", subdir = "packages/noise", tag_prefix = "noise-", version = "1.0.0" }}
"@studio/geom" = {{ git = "{}", subdir = "packages/geom", version = "1.0.0" }}

[policy]
cooldown = "0s"
"#,
        mono.display(),
        mono.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let graph = resolve(&root, &index, &opts).expect("monorepo resolves");

    let geom_pkg = &graph.packages[&(pkg("@studio/geom"), ApiEpoch::Major(1))];
    assert_eq!(geom_pkg.entry, "src/geom.r");
    let parsed_src = parse_locked_git_source(&geom_pkg.source).unwrap();
    assert_eq!(parsed_src.subdir.as_deref(), Some("packages/geom"));

    let mut root_files = BTreeMap::new();
    root_files.insert(
        "src/lib.r".to_string(),
        b"import geom\nimport noise".to_vec(),
    );
    let bundle = ModuleBundle::build(&graph, &root_files, &index).expect("monorepo bundle");
    let geom_target = bundle.resolve_import(&bundle.root_entry, "geom").unwrap();
    assert_eq!(geom_target.rel_path, "src/geom.r");
    assert!(bundle.modules[geom_target].source.contains("return 1i"));
}

#[test]
fn git_branch_and_rev_pinning_and_library_validation() {
    let tmp = TempDir::new("refs");
    let repo = tmp.path().join("ui");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    let oid1 = commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@studio/ui"
version = "0.4.0"
"#,
            ),
            ("src/lib.r", "export fn title() -> str { return \"v1\" }"),
        ],
        "first",
        1_000,
    );
    let oid2 = commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@studio/ui"
version = "0.4.1"
"#,
            ),
            ("src/lib.r", "export fn title() -> str { return \"v2\" }"),
        ],
        "second",
        2_000,
    );

    let rev_manifest = format!(
        r#"
[package]
name = "@app/rev-pin"
version = "1.0.0"
[dependencies]
"@studio/ui" = {{ git = "{}", rev = "{oid1}" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root_rev = PackageManifest::parse(&rev_manifest).unwrap();
    let index = GitPackageIndex::new(cache.clone());
    let g1 = resolve(
        &root_rev,
        &index,
        &ResolveOptions::from_root(&root_rev, 10_000, ver("1.2.0")),
    )
    .unwrap();
    assert_eq!(
        g1.packages[&(pkg("@studio/ui"), ApiEpoch::Zero(4))].version,
        ver("0.4.0")
    );

    let branch_manifest = format!(
        r#"
[package]
name = "@app/branch-track"
version = "1.0.0"
[dependencies]
"@studio/ui" = {{ git = "{}", branch = "main" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root_branch = PackageManifest::parse(&branch_manifest).unwrap();
    let index2 = GitPackageIndex::new(cache);
    let g2 = resolve(
        &root_branch,
        &index2,
        &ResolveOptions::from_root(&root_branch, 10_000, ver("1.2.0")),
    )
    .unwrap();
    let locked = &g2.packages[&(pkg("@studio/ui"), ApiEpoch::Zero(4))];
    assert_eq!(locked.version, ver("0.4.1"));
    assert_eq!(
        parse_locked_git_source(&locked.source).unwrap().commit,
        oid2
    );
    assert!(root_branch.validate(false).is_err());
}

#[test]
fn git_force_push_tag_move_is_detected() {
    let tmp = TempDir::new("tag-move");
    let repo = tmp.path().join("pkg");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/color"
version = "1.0.0"
"#,
            ),
            ("src/lib.r", "export fn red() -> int { return 1i }"),
        ],
        "original",
        1_000,
    );
    tag_annotated(&repo, "v1.0.0", 1_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/check"
version = "1.0.0"
[dependencies]
"@std/color" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache.clone());
    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .unwrap();
    let lock = graph.to_lockfile(ver("1.2.0"));
    let locked_color = &lock.packages[0];

    let store = GitStore::new(cache);
    assert!(store.verify_locked_tag(locked_color, "v1.0.0").is_ok());

    // Simulate attacker force-pushing v1.0.0 to a new commit.
    commit_files(
        &repo,
        &[("src/lib.r", "export fn red() -> int { return 666i }")],
        "tampered",
        2_000,
    );
    run_git(
        &repo,
        &["tag", "-f", "-a", "v1.0.0", "-m", "moved"],
        Some(2_000),
    );

    let err = store.verify_locked_tag(locked_color, "v1.0.0").unwrap_err();
    assert!(matches!(err, GitError::TagMoved { .. }));
}

#[test]
fn git_commit_timestamp_cooldown() {
    let tmp = TempDir::new("cooldown");
    let repo = tmp.path().join("net");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/clock"
version = "1.0.0"
"#,
            ),
            ("src/lib.r", "export fn zero() -> int { return 0i }"),
        ],
        "v1.0.0",
        100_000,
    );
    tag_annotated(&repo, "v1.0.0", 100_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/cd"
version = "1.0.0"
[dependencies]
"@std/clock" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "72h"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);

    // 1 hour after commit -> blocked by 72h cooldown.
    let err = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 103_600, ver("1.2.0")),
    )
    .unwrap_err();
    assert!(err.to_string().contains("within cooldown window"));

    // 73 hours after commit -> accepted.
    let ok = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 100_000 + 73 * 3600, ver("1.2.0")),
    );
    assert!(ok.is_ok());
}

#[test]
fn git_source_origin_conflict_detected() {
    let tmp = TempDir::new("origin-conflict");
    let repo_a = tmp.path().join("math_a");
    let repo_b = tmp.path().join("math_b");
    let repo_ui = tmp.path().join("ui");
    let cache = tmp.path().join("cache");
    init_repo(&repo_a);
    init_repo(&repo_b);
    init_repo(&repo_ui);

    for repo in [&repo_a, &repo_b] {
        commit_files(
            repo,
            &[
                (
                    "rush.pkg",
                    r#"
[package]
name = "@std/math"
version = "1.0.0"
"#,
                ),
                ("src/lib.r", "export fn one() -> int { return 1i }"),
            ],
            "v1.0.0",
            1_000,
        );
        tag_annotated(repo, "v1.0.0", 1_000);
    }

    let ui_manifest = format!(
        r#"
[package]
name = "@studio/ui"
version = "1.0.0"
[dependencies]
"@std/math" = {{ git = "{}", version = "1.0.0" }}
"#,
        repo_b.display()
    );
    commit_files(
        &repo_ui,
        &[("rush.pkg", &ui_manifest), ("src/lib.r", "import math")],
        "ui v1.0.0",
        2_000,
    );
    tag_annotated(&repo_ui, "v1.0.0", 2_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/conflict"
version = "1.0.0"
[dependencies]
"@std/math" = {{ git = "{}", version = "1.0.0" }}
"@studio/ui" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "0s"
"#,
        repo_a.display(),
        repo_ui.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let err = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .unwrap_err();
    assert!(matches!(err, ResolveError::SourceOriginConflict { .. }));
    assert!(err.to_string().contains("source origin conflict"));
}

#[cfg(unix)]
#[test]
fn git_security_rejects_option_injection_and_symlinks() {
    use std::os::unix::fs::symlink;

    assert!("--upload-pack=evil".parse::<GitUrl>().is_err());
    assert!(validate_subdir("../etc").is_err());

    let tmp = TempDir::new("symlink");
    let repo = tmp.path().join("evil");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    std::fs::write(
        repo.join("rush.pkg"),
        r#"
[package]
name = "@evil/link"
version = "1.0.0"
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    symlink("/etc/passwd", repo.join("src/lib.r")).unwrap();
    run_git(&repo, &["add", "-A"], Some(1_000));
    run_git(&repo, &["commit", "-m", "symlink"], Some(1_000));
    let oid: GitOid = run_git(&repo, &["rev-parse", "HEAD"], None)
        .parse()
        .unwrap();

    let store = GitStore::new(cache);
    let url: GitUrl = repo.to_string_lossy().parse().unwrap();
    let mirror = store.sync_repo(&url).unwrap();
    let err = store.read_tree_files(&mirror, &oid, None).unwrap_err();
    assert!(matches!(err, GitError::UnsafeTreeEntry { mode, .. } if mode == "120000"));
}

#[test]
fn git_tag_is_single_source_of_truth_and_side_by_side_epochs() {
    let tmp = TempDir::new("tag-sot");
    let math_repo = tmp.path().join("math");
    let helper_repo = tmp.path().join("helper");
    let cache = tmp.path().join("cache");
    init_repo(&math_repo);
    init_repo(&helper_repo);

    // @std/math omits `version` in rush.pkg completely — tags define all versions.
    let math_manifest = r#"
[package]
name = "@std/math"
"#;
    commit_files(
        &math_repo,
        &[
            ("rush.pkg", math_manifest),
            ("src/lib.r", "export fn v() -> int { return 100i }"),
        ],
        "1.0.0",
        1_000,
    );
    tag_annotated(&math_repo, "v1.0.0", 1_000);

    commit_files(
        &math_repo,
        &[
            ("rush.pkg", math_manifest),
            ("src/lib.r", "export fn v() -> int { return 130i }"),
        ],
        "1.3.0",
        2_000,
    );
    tag_annotated(&math_repo, "v1.3.0", 2_000);

    commit_files(
        &math_repo,
        &[
            ("rush.pkg", math_manifest),
            ("src/lib.r", "export fn v2() -> int { return 200i }"),
        ],
        "2.0.0",
        3_000,
    );
    tag_annotated(&math_repo, "v2.0.0", 3_000);

    // @studio/helper uses @std/math 1.3.0 from the same Git repo.
    let helper_manifest = format!(
        r#"
[package]
name = "@studio/helper"
[dependencies]
"@std/math" = {{ git = "{}", version = "1.3.0" }}
"#,
        math_repo.display()
    );
    commit_files(
        &helper_repo,
        &[
            ("rush.pkg", &helper_manifest),
            (
                "src/lib.r",
                "import math\nexport fn h() -> int { return math.v() }",
            ),
        ],
        "helper 1.0.0",
        4_000,
    );
    tag_annotated(&helper_repo, "v1.0.0", 4_000);

    // Root uses @std/math 2.0.0 AND @studio/helper -> both 1.3.0 and 2.0.0 coexist!
    let root_manifest = format!(
        r#"
[package]
name = "@app/sot"
version = "1.0.0"
[dependencies]
"@std/math" = {{ git = "{}", version = "2.0.0" }}
"@studio/helper" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "0s"
"#,
        math_repo.display(),
        helper_repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let graph = resolve(&root, &index, &opts).expect("side-by-side epochs from same git repo");

    assert_eq!(
        graph.packages[&(pkg("@std/math"), ApiEpoch::Major(1))].version,
        ver("1.3.0")
    );
    assert_eq!(
        graph.packages[&(pkg("@std/math"), ApiEpoch::Major(2))].version,
        ver("2.0.0")
    );

    let mut root_files = BTreeMap::new();
    root_files.insert(
        "src/lib.r".to_string(),
        b"import math\nimport helper".to_vec(),
    );
    let bundle = ModuleBundle::build(&graph, &root_files, &index).expect("bundle builds");
    assert_eq!(
        bundle
            .resolve_import(&bundle.root_entry, "math")
            .unwrap()
            .epoch,
        ApiEpoch::Major(2)
    );
    let helper_entry = &bundle.packages[&(pkg("@studio/helper"), ApiEpoch::Major(1))].entry;
    assert_eq!(
        bundle.resolve_import(helper_entry, "math").unwrap().epoch,
        ApiEpoch::Major(1)
    );
}

#[test]
fn git_tag_version_mismatch_is_rejected() {
    let tmp = TempDir::new("tag-mismatch");
    let repo = tmp.path().join("bad");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/bad"
version = "1.5.0"
"#,
            ),
            ("src/lib.r", "export fn x() -> int { return 1i }"),
        ],
        "wrong tag",
        1_000,
    );
    tag_annotated(&repo, "v2.0.0", 1_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/check"
version = "1.0.0"
[dependencies]
"@std/bad" = {{ git = "{}", version = "2.0.0" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let err = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .unwrap_err();
    assert!(matches!(err, ResolveError::NoMatchingVersion { .. }));
    let git_err = index
        .take_last_error()
        .expect("recorded TagVersionMismatch");
    assert!(matches!(git_err, GitError::TagVersionMismatch { .. }));
}

#[test]
fn git_channel_branch_pseudo_version_and_epoch_api_guard() {
    let tmp = TempDir::new("channels");
    let repo = tmp.path().join("ui");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    // Base tagged v1.2.0 on main.
    commit_files(
        &repo,
        &[
            ("rush.pkg", "[package]\nname = \"@studio/ui\""),
            ("src/lib.r", "export fn draw() -> int { return 1i }"),
        ],
        "v1.2.0",
        1_000,
    );
    tag_annotated(&repo, "v1.2.0", 1_000);

    // Create epoch channel `v1` and advance one untagged commit on it.
    run_git(&repo, &["checkout", "-b", "v1"], Some(1_500));
    let oid_v1_head = commit_files(
        &repo,
        &[("src/lib.r", "export fn draw() -> int { return 2i }")],
        "fix on v1 channel",
        2_500,
    );

    let root_manifest = format!(
        r#"
[package]
name = "@app/channel-user"
version = "1.0.0"
[dependencies]
"@studio/ui" = {{ git = "{}", channel = "v1" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .expect("channel resolves");

    let ui_pkg = &graph.packages[&(pkg("@studio/ui"), ApiEpoch::Major(1))];
    let expected_ver = format!("1.2.1-dev.2500.{}", &oid_v1_head.as_str()[..7]);
    assert_eq!(ui_pkg.version.to_string(), expected_ver);

    let parsed_src = parse_locked_git_source(&ui_pkg.source).unwrap();
    assert_eq!(parsed_src.channel.as_deref(), Some("v1"));
    assert_eq!(parsed_src.commit, oid_v1_head);

    // Epoch channel API guard: allows Minor addition, blocks Major break on `v1`, allows Major on `main`.
    let old_api = ApiSnapshot {
        package: pkg("@studio/ui"),
        state_epoch: 1,
        transactional: true,
        capabilities: CapabilitySet::new(),
        public_deps: BTreeMap::new(),
        exports: BTreeMap::from([(
            "draw".to_string(),
            ExportedItem::Function {
                params: vec![],
                ret: TypeRef::Int,
                is_async: false,
                is_transactional: true,
            },
        )]),
    };
    let mut minor_api = old_api.clone();
    minor_api.exports.insert(
        "label".to_string(),
        ExportedItem::Function {
            params: vec![ParamSpec {
                name: "s".to_string(),
                ty: TypeRef::Str,
                has_default: false,
            }],
            ret: TypeRef::Null,
            is_async: false,
            is_transactional: true,
        },
    );
    let mut breaking_api = old_api.clone();
    breaking_api.exports.remove("draw");

    let fake_new: GitOid = "cccccccccccccccccccccccccccccccccccccccc".parse().unwrap();
    assert!(verify_channel_update("v1", &oid_v1_head, &fake_new, &old_api, &minor_api).is_ok());
    let break_err =
        verify_channel_update("v1", &oid_v1_head, &fake_new, &old_api, &breaking_api).unwrap_err();
    assert!(matches!(break_err, GitError::ChannelApiBreak { .. }));
    assert!(
        verify_channel_update("main", &oid_v1_head, &fake_new, &old_api, &breaking_api).is_ok()
    );
}

#[test]
fn git_major_subdir_v2_auto_discovery() {
    let tmp = TempDir::new("v2-subdir");
    let repo = tmp.path().join("math");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@std/math"
version = "1.0.0"
"#,
            ),
            ("src/lib.r", "export fn api() -> int { return 1i }"),
            (
                "v2/rush.pkg",
                r#"
[package]
name = "@std/math"
"#,
            ),
            ("v2/src/lib.r", "export fn api() -> int { return 2i }"),
        ],
        "v1 and v2 side-by-side in v2/ folder",
        1_000,
    );
    tag_annotated(&repo, "v1.0.0", 1_000);
    tag_annotated(&repo, "v2.0.0", 1_000);

    // Consumer requests version 2.0.0 WITHOUT specifying `subdir = "v2"`.
    let root_manifest = format!(
        r#"
[package]
name = "@app/v2-user"
version = "1.0.0"
[dependencies]
"@std/math" = {{ git = "{}", version = "2.0.0" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .expect("auto-discovers v2/ subdir");

    let math_v2 = &graph.packages[&(pkg("@std/math"), ApiEpoch::Major(2))];
    assert_eq!(
        parse_locked_git_source(&math_v2.source)
            .unwrap()
            .subdir
            .as_deref(),
        Some("v2")
    );

    let mut root_files = BTreeMap::new();
    root_files.insert("src/lib.r".to_string(), b"import math".to_vec());
    let bundle = ModuleBundle::build(&graph, &root_files, &index).unwrap();
    let target = bundle.resolve_import(&bundle.root_entry, "math").unwrap();
    assert!(bundle.modules[target].source.contains("return 2i"));
}

#[test]
fn git_monorepo_workspace_discovery_intra_paths_and_old_tags() {
    let tmp = TempDir::new("mono-auto");
    let mono = tmp.path().join("mono");
    let cache = tmp.path().join("cache");
    init_repo(&mono);

    // Old tag v0.1.0 before packages/geom or packages/math even existed.
    commit_files(
        &mono,
        &[
            (
                "rush.pkg",
                r#"
[workspace]
members = ["packages/*"]
"#,
            ),
            ("README.md", "monorepo"),
        ],
        "initial workspace",
        1_000,
    );
    tag_annotated(&mono, "v0.1.0", 1_000);

    // Add packages/math and packages/geom where geom uses relative path = "../math".
    commit_files(
        &mono,
        &[
            (
                "packages/math/rush.pkg",
                r#"
[package]
name = "@studio/math"
"#,
            ),
            (
                "packages/math/src/lib.r",
                "export fn two() -> int { return 2i }",
            ),
            (
                "packages/geom/rush.pkg",
                r#"
[package]
name = "@studio/geom"
[dependencies]
"@studio/math" = { path = "../math" }
"#,
            ),
            (
                "packages/geom/src/lib.r",
                "import math\nexport fn quad() -> int { return math.two() * 2i }",
            ),
        ],
        "add math and geom",
        2_000,
    );
    tag_annotated(&mono, "geom-v1.0.0", 2_000);
    tag_annotated(&mono, "math-v1.0.0", 2_000);

    // Root depends ONLY on @studio/geom WITHOUT specifying `subdir`!
    let root_manifest = format!(
        r#"
[package]
name = "@app/mono-auto"
version = "1.0.0"
[dependencies]
"@studio/geom" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "0s"
"#,
        mono.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let index = GitPackageIndex::new(cache);
    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .expect("workspace discovery + intra-repo path + skipping old tags succeeds");

    assert!(
        graph
            .packages
            .contains_key(&(pkg("@studio/geom"), ApiEpoch::Major(1)))
    );
    assert!(
        graph
            .packages
            .contains_key(&(pkg("@studio/math"), ApiEpoch::Major(1)))
    );

    let mut root_files = BTreeMap::new();
    root_files.insert("src/lib.r".to_string(), b"import geom".to_vec());
    let bundle = ModuleBundle::build(&graph, &root_files, &index).expect("bundle builds");
    let geom_entry = bundle.resolve_import(&bundle.root_entry, "geom").unwrap();
    let math_entry = bundle.resolve_import(geom_entry, "math").unwrap();
    assert!(bundle.modules[math_entry].source.contains("return 2i"));
}

#[test]
fn git_batch_tree_reading_and_commit_meta_cache_hit() {
    let tmp = TempDir::new("batch-meta");
    let repo = tmp.path().join("big");
    let cache = tmp.path().join("cache");
    init_repo(&repo);

    let mut owned_files = vec![(
        "rush.pkg".to_string(),
        "[package]\nname = \"@std/big\"\n".to_string(),
    )];
    owned_files.push((
        "src/lib.r".to_string(),
        "export fn count() -> int { return 15i }".to_string(),
    ));
    // Include nested files plus an empty file to exercise cat-file --batch framing.
    owned_files.push(("src/empty.r".to_string(), String::new()));
    for idx in 0..14 {
        owned_files.push((
            format!("src/sub/mod_{idx:02}.r"),
            format!("fn helper_{idx}() -> int {{ return {idx}i }}"),
        ));
    }
    let refs: Vec<(&str, &str)> = owned_files
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    commit_files(&repo, &refs, "v1.0.0", 1_000);
    tag_annotated(&repo, "v1.0.0", 1_000);

    let root_manifest = format!(
        r#"
[package]
name = "@app/big-consumer"
version = "1.0.0"
[dependencies]
"@std/big" = {{ git = "{}", version = "1.0.0" }}
[policy]
cooldown = "0s"
"#,
        repo.display()
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));

    // First run populates immutable commit `.meta` cache under `<cache>/meta`.
    let index1 = GitPackageIndex::new(cache.clone());
    let g1 = resolve(&root, &index1, &opts).unwrap();
    assert!(cache.join("meta").is_dir());

    // Second run uses `.meta` cache hit and lazily loads tree files in ModuleBundle::build.
    let index2 = GitPackageIndex::new(cache);
    let g2 = resolve(&root, &index2, &opts).unwrap();
    assert_eq!(g1, g2);

    let mut root_files = BTreeMap::new();
    root_files.insert("src/lib.r".to_string(), b"import big".to_vec());
    let bundle = ModuleBundle::build(&g2, &root_files, &index2).expect("lazy batch load works");
    assert_eq!(bundle.modules.len(), 17); // 1 root + 16 .r files in @std/big
}

#[test]
fn git_monorepo_path_scoped_tags_no_leaf_collision() {
    let tmp = TempDir::new("mono-path-tags");
    let mono = tmp.path().join("mono");
    let cache = tmp.path().join("cache");
    init_repo(&mono);

    commit_files(
        &mono,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@studio/mono-root"
version = "0.1.0"

[workspace]
members = ["packages/**"]
"#,
            ),
            (
                "packages/crates/core/rush.pkg",
                r#"
[package]
name = "@studio/core"
"#,
            ),
            (
                "packages/crates/core/src/lib.r",
                "export fn kind() -> int { return 1i }",
            ),
            (
                "packages/plugins/core/rush.pkg",
                r#"
[package]
name = "@studio/plugin-core"
"#,
            ),
            (
                "packages/plugins/core/src/lib.r",
                "export fn kind() -> int { return 2i }",
            ),
        ],
        "add nested core packages",
        1_000,
    );
    tag_annotated(&mono, "packages/crates/core/v1.2.0", 1_000);
    tag_annotated(&mono, "packages/plugins/core/v2.0.0", 1_000);

    // Explicit subdirs without tag_prefix: path-scoped tags resolve independently without leaf collision.
    let explicit_manifest = format!(
        r#"
[package]
name = "@app/explicit"
version = "1.0.0"
[dependencies]
core_pkg = {{ package = "@studio/core", git = "{}", version = "1.2.0", subdir = "packages/crates/core" }}
plugin_pkg = {{ package = "@studio/plugin-core", git = "{}", version = "2.0.0", subdir = "packages/plugins/core" }}
[policy]
cooldown = "0s"
"#,
        mono.display(),
        mono.display()
    );
    let explicit_root = PackageManifest::parse(&explicit_manifest).unwrap();
    let idx1 = GitPackageIndex::new(cache.clone());
    let g1 = resolve(
        &explicit_root,
        &idx1,
        &ResolveOptions::from_root(&explicit_root, 10_000, ver("1.2.0")),
    )
    .expect("explicit subdir path-scoped tags resolve");
    assert_eq!(
        g1.packages[&(pkg("@studio/core"), ApiEpoch::Major(1))].version,
        ver("1.2.0")
    );
    assert_eq!(
        g1.packages[&(pkg("@studio/plugin-core"), ApiEpoch::Major(2))].version,
        ver("2.0.0")
    );

    // Omitted subdirs: discovered via HEAD [workspace] members = ["packages/**"].
    let auto_manifest = format!(
        r#"
[package]
name = "@app/auto"
version = "1.0.0"
[dependencies]
core_pkg = {{ package = "@studio/core", git = "{}", version = "1.2.0" }}
plugin_pkg = {{ package = "@studio/plugin-core", git = "{}", version = "2.0.0" }}
[policy]
cooldown = "0s"
"#,
        mono.display(),
        mono.display()
    );
    let auto_root = PackageManifest::parse(&auto_manifest).unwrap();
    let idx2 = GitPackageIndex::new(cache);
    let g2 = resolve(
        &auto_root,
        &idx2,
        &ResolveOptions::from_root(&auto_root, 10_000, ver("1.2.0")),
    )
    .expect("HEAD workspace discovery resolves nested path-scoped tags");
    assert_eq!(
        g2.packages[&(pkg("@studio/core"), ApiEpoch::Major(1))].version,
        ver("1.2.0")
    );
    assert_eq!(
        g2.packages[&(pkg("@studio/plugin-core"), ApiEpoch::Major(2))].version,
        ver("2.0.0")
    );

    let root_files = BTreeMap::from([("src/lib.r".to_string(), b"import core_pkg".to_vec())]);
    let bundle = ModuleBundle::build(&g2, &root_files, &idx2).unwrap();
    let c_entry = bundle
        .resolve_import(&bundle.root_entry, "core_pkg")
        .unwrap();
    let p_entry = bundle
        .resolve_import(&bundle.root_entry, "plugin_pkg")
        .unwrap();
    assert!(bundle.modules[c_entry].source.contains("return 1i"));
    assert!(bundle.modules[p_entry].source.contains("return 2i"));
}

#[test]
fn git_monorepo_30_packages_dedup_fetch_and_workspace_cache() {
    let tmp = TempDir::new("mono-30");
    let mono = tmp.path().join("mono30");
    let cache = tmp.path().join("cache");
    init_repo(&mono);

    // Commit 1: workspace root + pkg00 tagged independently.
    commit_files(
        &mono,
        &[
            (
                "rush.pkg",
                r#"
[package]
name = "@mono/hub"
version = "0.1.0"

[workspace]
members = ["packages/*"]
"#,
            ),
            (
                "packages/pkg00/rush.pkg",
                "[package]\nname = \"@mono/pkg00\"\n",
            ),
            (
                "packages/pkg00/src/lib.r",
                "export fn base() -> int { return 0i }",
            ),
        ],
        "init pkg00",
        1_000,
    );
    tag_annotated(&mono, "packages/pkg00/v1.0.0", 1_000);

    // Commit 2: pkg01..pkg29 depending on ../pkg00 via intra-repo path + version.
    let mut owned: Vec<(String, String)> = Vec::new();
    for i in 1..30 {
        owned.push((
            format!("packages/pkg{i:02}/rush.pkg"),
            format!(
                "[package]\nname = \"@mono/pkg{i:02}\"\n[dependencies]\npkg00 = {{ package = \"@mono/pkg00\", path = \"../pkg00\", version = \"1.0.0\" }}\n"
            ),
        ));
        owned.push((
            format!("packages/pkg{i:02}/src/lib.r"),
            format!("import pkg00\nexport fn val_{i:02}() -> int {{ return {i}i }}"),
        ));
    }
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    commit_files(&mono, &refs, "add pkg01..pkg29", 2_000);
    for i in 1..30 {
        tag_annotated(&mono, &format!("packages/pkg{i:02}/v1.0.0"), 2_000);
    }

    let mut root_src =
        String::from("[package]\nname = \"@app/consumer\"\nversion = \"1.0.0\"\n[dependencies]\n");
    for i in 10..30 {
        root_src.push_str(&format!(
            "p{i:02} = {{ package = \"@mono/pkg{i:02}\", git = \"{}\", version = \"1.0.0\" }}\n",
            mono.display()
        ));
    }
    root_src.push_str("[policy]\ncooldown = \"0s\"\n");

    let root = PackageManifest::parse(&root_src).unwrap();
    let index = GitPackageIndex::new(cache.clone());
    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .expect("30-pkg monorepo resolves cleanly");

    assert_eq!(index.repo_sync_count(), 1);
    assert!(
        graph
            .packages
            .contains_key(&(pkg("@mono/pkg00"), ApiEpoch::Major(1)))
    );
    for i in 10..30 {
        assert!(
            graph
                .packages
                .contains_key(&(pkg(&format!("@mono/pkg{i:02}")), ApiEpoch::Major(1)))
        );
    }

    // Verify at least one .ws workspace index cache file was written under <cache>/ws.
    let ws_dir = cache.join("ws");
    assert!(ws_dir.is_dir());
    let has_ws_file = std::fs::read_dir(&ws_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .flat_map(|e| std::fs::read_dir(e.path()).ok().into_iter().flatten())
        .flatten()
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ws"));
    assert!(
        has_ws_file,
        "expected RWS1 .ws cache file under {}",
        ws_dir.display()
    );
}

#[test]
fn git_partial_clone_fetches_only_requested_subdir_blobs() {
    let tmp = TempDir::new("partial-clone");
    let repo = tmp.path().join("mono");
    let cache = tmp.path().join("cache");
    init_repo(&repo);
    run_git(&repo, &["config", "uploadpack.allowFilter", "true"], None);

    let heavy_payload = "0123456789abcdef".repeat(16 * 1024); // 256 KiB
    commit_files(
        &repo,
        &[
            (
                "rush.pkg",
                "[package]\nname = \"@mono/root\"\nversion = \"0.1.0\"\n[workspace]\nmembers = [\"packages/*\"]\n",
            ),
            (
                "packages/small/rush.pkg",
                "[package]\nname = \"@studio/small\"\n",
            ),
            (
                "packages/small/src/lib.r",
                "export fn ok() -> int { return 7i }",
            ),
            (
                "packages/heavy/rush.pkg",
                "[package]\nname = \"@studio/heavy\"\n",
            ),
            (
                "packages/heavy/src/lib.r",
                "export fn big() -> int { return 9i }",
            ),
            ("packages/heavy/blob.dat", &heavy_payload),
        ],
        "initial monorepo",
        1_000,
    );
    tag_annotated(&repo, "packages/small/v1.0.0", 1_000);
    tag_annotated(&repo, "packages/heavy/v1.0.0", 1_000);

    let heavy_blob_oid = run_git(&repo, &["rev-parse", "HEAD:packages/heavy/blob.dat"], None);
    let canonical_repo = std::fs::canonicalize(&repo).unwrap();
    let repo_url = format!("file://{}", canonical_repo.display());

    let root_manifest = format!(
        r#"
[package]
name = "@app/partial"
version = "1.0.0"
[dependencies]
"@studio/small" = {{ git = "{repo_url}", version = "1.0.0", subdir = "packages/small" }}
[policy]
cooldown = "0s"
"#
    );
    let root = PackageManifest::parse(&root_manifest).unwrap();
    let store = GitStore::with_partial_clone(cache.clone(), true);
    let parsed_url: GitUrl = repo_url.parse().unwrap();
    let mirror = store.mirror_path(&parsed_url);
    let index = GitPackageIndex::with_store(store);

    let graph = resolve(
        &root,
        &index,
        &ResolveOptions::from_root(&root, 10_000, ver("1.2.0")),
    )
    .expect("partial clone resolve succeeds");

    let root_files = BTreeMap::from([("src/lib.r".to_string(), b"import small".to_vec())]);
    let bundle = ModuleBundle::build(&graph, &root_files, &index).expect("bundle builds");
    let small_entry = bundle.resolve_import(&bundle.root_entry, "small").unwrap();
    assert!(bundle.modules[small_entry].source.contains("return 7i"));

    let filter_cfg = run_git(
        &mirror,
        &[
            "--git-dir",
            mirror.to_str().unwrap(),
            "config",
            "--get",
            "remote.origin.partialclonefilter",
        ],
        None,
    );
    assert_eq!(filter_cfg, "blob:none");

    let missing_objs = run_git(
        &mirror,
        &[
            "--git-dir",
            mirror.to_str().unwrap(),
            "rev-list",
            "--objects",
            "--all",
            "--missing=print",
        ],
        None,
    );
    assert!(
        missing_objs
            .lines()
            .any(|l| l.starts_with(&format!("?{heavy_blob_oid}"))),
        "expected unused heavy blob {heavy_blob_oid} to remain unfetched in partial clone; output:\n{missing_objs}"
    );
}
