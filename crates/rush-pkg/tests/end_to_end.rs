use std::collections::{BTreeMap, BTreeSet};

use rush_pkg::{
    Advisory, ApiEpoch, ApiSnapshot, BumpKind, BundleError, CapabilitySet, DependencySpec,
    ExportedItem, FieldSpec, HotReloadStatus, InMemoryIndex, InMemorySourceProvider, IndexEntry,
    Lockfile, ModuleBundle, NominalTypeId, PackageId, PackageManifest, ParamSpec, ResolveError,
    ResolveMode, ResolveOptions, TypeRef, Version, check_hot_reload_compat,
    check_private_dependency_leaks, diff_api, hash_bytes, hash_source_tree, resolve,
    verify_version_bump,
};

fn pkg(s: &str) -> PackageId {
    s.parse().expect("valid package id")
}

fn ver(s: &str) -> Version {
    s.parse().expect("valid version")
}

fn files(entries: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.as_bytes().to_vec()))
        .collect()
}

fn make_entry(
    id: &str,
    version: &str,
    published_at_secs: u64,
    tree: &BTreeMap<String, Vec<u8>>,
) -> IndexEntry {
    IndexEntry {
        package: pkg(id),
        version: ver(version),
        source: "registry+https://registry.rush.dev".to_string(),
        content_hash: hash_source_tree(tree),
        api_hash: hash_bytes("api", format!("{id}@{version}").as_bytes()),
        state_epoch: 1,
        lang_min: Some(ver("1.0.0")),
        published_at_secs,
        transactional: true,
        singleton: false,
        entry: "src/lib.r".to_string(),
        capabilities: CapabilitySet::new(),
        public_deps: vec![],
        deps: vec![],
        yanked: None,
        advisories: vec![],
    }
}

fn dep(alias: &str, id: &str, req: &str, is_public: bool) -> DependencySpec {
    DependencySpec {
        alias: alias.to_string(),
        package: pkg(id),
        req: req.parse().unwrap(),
        is_public,
        path: None,
        git: None,
    }
}

#[test]
fn diamond_mvs_unifies_within_epoch_and_latest_picks_newest() {
    let mut index = InMemoryIndex::new();
    let math_12 = files(&[("src/lib.r", "export fn pi() -> number { return 3.14 }")]);
    let math_15 = files(&[("src/lib.r", "export fn pi() -> number { return 3.1415 }")]);
    let math_18 = files(&[("src/lib.r", "export fn pi() -> number { return 3.14159 }")]);

    index.insert(make_entry("@std/math", "1.2.0", 100, &math_12));
    index.insert(make_entry("@std/math", "1.5.0", 200, &math_15));
    index.insert(make_entry("@std/math", "1.8.0", 300, &math_18));

    let mut geom = make_entry(
        "@std/geom",
        "1.0.0",
        250,
        &files(&[("src/lib.r", "import math")]),
    );
    geom.public_deps = vec![dep("math", "@std/math", "1.5.0", true)];
    index.insert(geom);

    let root = PackageManifest::parse(
        r#"
[package]
name = "@app/scene"
version = "0.1.0"

[dependencies]
"@std/math" = "1.2.0"
"@std/geom" = "1.0.0"

[policy]
cooldown = "0s"
"#,
    )
    .unwrap();

    let mut opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let mvs_graph = resolve(&root, &index, &opts).expect("MVS resolution succeeds");
    assert_eq!(
        mvs_graph.packages[&(pkg("@std/math"), ApiEpoch::Major(1))].version,
        ver("1.5.0")
    );

    opts.mode = ResolveMode::Latest;
    let latest_graph = resolve(&root, &index, &opts).expect("Latest resolution succeeds");
    assert_eq!(
        latest_graph.packages[&(pkg("@std/math"), ApiEpoch::Major(1))].version,
        ver("1.8.0")
    );
}

#[test]
fn side_by_side_major_epochs_coexist_with_strict_import_isolation() {
    let mut index = InMemoryIndex::new();
    let math_v1 = files(&[("src/lib.r", "export fn ver() -> int { return 1i }")]);
    let math_v2 = files(&[("src/lib.r", "export fn ver() -> int { return 2i }")]);
    let helper_src = files(&[(
        "src/lib.r",
        "import math\nexport fn h() -> int { return math.ver() }",
    )]);
    let root_src = files(&[("src/lib.r", "import math\nimport helper")]);

    index.insert(make_entry("@std/math", "1.4.0", 100, &math_v1));
    index.insert(make_entry("@std/math", "2.1.0", 100, &math_v2));

    let mut helper = make_entry("@studio/helper", "1.0.0", 100, &helper_src);
    helper.deps = vec![dep("math", "@std/math", "1.4.0", false)];
    index.insert(helper);

    let root = PackageManifest::parse(
        r#"
[package]
name = "@app/demo"
version = "1.0.0"

[dependencies]
"@std/math" = "2.0.0"
"@studio/helper" = "1.0.0"

[policy]
cooldown = "0s"
"#,
    )
    .unwrap();

    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let graph = resolve(&root, &index, &opts).expect("side-by-side epochs succeed");
    assert!(
        graph
            .packages
            .contains_key(&(pkg("@std/math"), ApiEpoch::Major(1)))
    );
    assert!(
        graph
            .packages
            .contains_key(&(pkg("@std/math"), ApiEpoch::Major(2)))
    );

    let mut sources = InMemorySourceProvider::new();
    sources.insert(pkg("@std/math"), ver("1.4.0"), math_v1);
    sources.insert(pkg("@std/math"), ver("2.1.0"), math_v2);
    sources.insert(pkg("@studio/helper"), ver("1.0.0"), helper_src);

    let bundle = ModuleBundle::build(&graph, &root_src, &sources).expect("bundle builds");
    let root_math = bundle
        .resolve_import(&bundle.root_entry, "math")
        .expect("root imports math");
    assert_eq!(root_math.epoch, ApiEpoch::Major(2));

    let helper_entry = &bundle.packages[&(pkg("@studio/helper"), ApiEpoch::Major(1))].entry;
    let helper_math = bundle
        .resolve_import(helper_entry, "math")
        .expect("helper imports math");
    assert_eq!(helper_math.epoch, ApiEpoch::Major(1));

    // Zero phantom dependencies: @app/demo cannot import transitive dependencies unless declared.
    assert!(
        bundle
            .resolve_import(&bundle.root_entry, "nonexistent")
            .is_none()
    );
}

#[test]
fn singleton_conflict_produces_pubgrub_derivation_report() {
    let mut index = InMemoryIndex::new();
    let mut drv1 = make_entry("@host/physics", "1.0.0", 100, &files(&[("src/lib.r", "")]));
    drv1.singleton = true;
    let mut drv2 = make_entry("@host/physics", "2.0.0", 100, &files(&[("src/lib.r", "")]));
    drv2.singleton = true;
    index.insert(drv1);
    index.insert(drv2);

    let mut ui = make_entry("@studio/ui", "1.0.0", 100, &files(&[("src/lib.r", "")]));
    ui.deps = vec![dep("physics", "@host/physics", "1.0.0", false)];
    index.insert(ui);

    let root = PackageManifest::parse(
        r#"
[package]
name = "@app/game"
version = "1.0.0"

[dependencies]
"@host/physics" = "2.0.0"
"@studio/ui" = "1.0.0"

[policy]
cooldown = "0s"
"#,
    )
    .unwrap();

    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let err = resolve(&root, &index, &opts).unwrap_err();
    assert!(matches!(err, ResolveError::SingletonConflict { .. }));
    let rendered = err.to_string();
    assert!(rendered.contains("singleton conflict for @host/physics"));
    assert!(rendered.contains("branch 1:"));
    assert!(rendered.contains("branch 2:"));
}

#[test]
fn cooldown_yank_advisory_and_lang_filters_explain_rejections() {
    let mut index = InMemoryIndex::new();
    let tree = files(&[("src/lib.r", "")]);

    let mut yanked = make_entry("@std/fmt", "1.0.0", 100, &tree);
    yanked.yanked = Some("broken utf8 escape".to_string());

    let mut vuln = make_entry("@std/fmt", "1.1.0", 100, &tree);
    vuln.advisories.push(Advisory {
        id: "RUSH-SA-2026-001".to_string(),
        severity: "high".to_string(),
        summary: "overflow".to_string(),
    });

    let mut too_new_lang = make_entry("@std/fmt", "1.2.0", 100, &tree);
    too_new_lang.lang_min = Some(ver("2.0.0"));

    // Published 1 hour ago, while cooldown is 72h.
    let fresh = make_entry("@std/fmt", "1.3.0", 96_400, &tree);

    index.insert(yanked);
    index.insert(vuln);
    index.insert(too_new_lang);
    index.insert(fresh);

    let root = PackageManifest::parse(
        r#"
[package]
name = "@app/cli"
version = "0.1.0"

[dependencies]
"@std/fmt" = "1.0.0"

[policy]
cooldown = "72h"
"#,
    )
    .unwrap();

    let now = 100_000;
    let opts = ResolveOptions::from_root(&root, now, ver("1.2.0"));
    let err = resolve(&root, &index, &opts).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("yanked: broken utf8 escape"));
    assert!(msg.contains("RUSH-SA-2026-001"));
    assert!(msg.contains("requires Rush >= 2.0.0"));
    assert!(msg.contains("within cooldown window"));

    // Ignoring cooldown picks 1.3.0.
    let mut no_cooldown = opts;
    no_cooldown.cooldown_secs = 0;
    let ok = resolve(&root, &index, &no_cooldown).expect("resolves without cooldown");
    assert_eq!(
        ok.packages[&(pkg("@std/fmt"), ApiEpoch::Major(1))].version,
        ver("1.3.0")
    );
}

#[test]
fn capability_escalation_and_transactional_closure_are_enforced() {
    let mut index = InMemoryIndex::new();
    let tree = files(&[("src/lib.r", "")]);

    let mut net = make_entry("@std/net", "1.0.0", 100, &tree);
    net.capabilities.insert("host:net.http".parse().unwrap());
    net.transactional = false;
    index.insert(net);

    let mut helper = make_entry("@studio/rpc", "1.0.0", 100, &tree);
    helper.transactional = false;
    helper.deps = vec![dep("net", "@std/net", "1.0.0", false)];
    index.insert(helper);

    let mut root = PackageManifest::parse(
        r#"
[package]
name = "@app/tool"
version = "1.0.0"
transactional = true

[dependencies]
"@studio/rpc" = "1.0.0"

[policy]
cooldown = "0s"
"#,
    )
    .unwrap();

    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let tx_err = resolve(&root, &index, &opts).unwrap_err();
    assert!(matches!(
        tx_err,
        ResolveError::TransactionalViolation { .. }
    ));

    // Relax root transactionality -> now capability escalation triggers until granted.
    root.transactional = false;
    let cap_err = resolve(&root, &index, &opts).unwrap_err();
    assert!(matches!(cap_err, ResolveError::CapabilityEscalation { .. }));

    let mut granted_caps = CapabilitySet::new();
    granted_caps.insert("host:net.http".parse().unwrap());
    root.grants.insert(pkg("@std/net"), granted_caps);
    let opts_with_grant = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let graph = resolve(&root, &index, &opts_with_grant).expect("granted capability succeeds");
    assert_eq!(graph.capability_audit.len(), 1);
}

#[test]
fn machine_checked_semver_and_hot_reload_and_tamper_detection() {
    let math_id = pkg("@std/math");
    let vec_type = TypeRef::Nominal(NominalTypeId {
        package: math_id.clone(),
        epoch: ApiEpoch::Major(2),
        module: "src/lib.r".to_string(),
        name: "Pose".to_string(),
    });

    let snap_v1 = ApiSnapshot {
        package: pkg("@studio/rig"),
        state_epoch: 1,
        transactional: true,
        capabilities: CapabilitySet::new(),
        public_deps: BTreeMap::from([(math_id.clone(), ApiEpoch::Major(2))]),
        exports: BTreeMap::from([(
            "RigState".to_string(),
            ExportedItem::Struct {
                fields: BTreeMap::from([(
                    "pose".to_string(),
                    FieldSpec {
                        ty: vec_type.clone(),
                        has_default: false,
                    },
                )]),
                invariants: vec![],
            },
        )]),
    };

    assert!(check_private_dependency_leaks(&snap_v1, &BTreeSet::new()).is_empty());

    // Adding a defaulted field is MINOR and preserves state_epoch compatibility.
    let mut snap_v1_1 = snap_v1.clone();
    if let Some(ExportedItem::Struct { fields, .. }) = snap_v1_1.exports.get_mut("RigState") {
        fields.insert(
            "enabled".to_string(),
            FieldSpec {
                ty: TypeRef::Bool,
                has_default: true,
            },
        );
    }
    let minor_report = diff_api(&snap_v1, &snap_v1_1);
    assert_eq!(minor_report.required_bump, BumpKind::Minor);
    assert!(!minor_report.state_epoch_bump_required);
    assert!(verify_version_bump(&ver("1.0.0"), &ver("1.1.0"), 1, 1, &minor_report).is_ok());

    // Removing a field requires MAJOR and state_epoch bump.
    let mut snap_v2 = snap_v1_1.clone();
    if let Some(ExportedItem::Struct { fields, .. }) = snap_v2.exports.get_mut("RigState") {
        fields.remove("pose");
    }
    snap_v2.state_epoch = 2;
    let major_report = diff_api(&snap_v1_1, &snap_v2);
    assert_eq!(major_report.required_bump, BumpKind::Major);
    assert!(major_report.state_epoch_bump_required);
    assert!(verify_version_bump(&ver("1.1.0"), &ver("2.0.0"), 1, 1, &major_report).is_err());
    assert!(verify_version_bump(&ver("1.1.0"), &ver("2.0.0"), 1, 2, &major_report).is_ok());

    // Tamper detection & lockfile round-trip & hot-reload check.
    let lib_files_v1 = files(&[("src/lib.r", "export fn id() -> int { return 1i }")]);
    let mut index = InMemoryIndex::new();
    let mut entry_v1 = make_entry("@studio/rig", "1.0.0", 100, &lib_files_v1);
    entry_v1.state_epoch = 1;
    index.insert(entry_v1);

    let root = PackageManifest::parse(
        r#"
[package]
name = "@app/host"
version = "1.0.0"

[dependencies]
"@studio/rig" = "1.0.0"

[policy]
cooldown = "0s"
"#,
    )
    .unwrap();
    let opts = ResolveOptions::from_root(&root, 10_000, ver("1.2.0"));
    let graph1 = resolve(&root, &index, &opts).unwrap();

    // Lockfile round-trip.
    let lock_text = graph1.to_lockfile(ver("1.2.0")).to_toml_string();
    let parsed_lock = Lockfile::parse(&lock_text).unwrap();
    assert_eq!(parsed_lock.packages.len(), 1);

    // Tampered source fails BundleError::HashMismatch.
    let mut bad_sources = InMemorySourceProvider::new();
    bad_sources.insert(
        pkg("@studio/rig"),
        ver("1.0.0"),
        files(&[("src/lib.r", "export fn id() -> int { return 999i }")]),
    );
    let root_files = files(&[("src/lib.r", "import rig")]);
    let bundle_err = ModuleBundle::build(&graph1, &root_files, &bad_sources).unwrap_err();
    assert!(matches!(bundle_err, BundleError::HashMismatch { .. }));

    // Good sources succeed and hot-reload detects state_epoch bump.
    let mut good_sources = InMemorySourceProvider::new();
    good_sources.insert(pkg("@studio/rig"), ver("1.0.0"), lib_files_v1);
    let bundle1 = ModuleBundle::build(&graph1, &root_files, &good_sources).unwrap();

    let lib_files_v1_1 = files(&[("src/lib.r", "export fn id() -> int { return 2i }")]);
    let mut index2 = InMemoryIndex::new();
    let mut entry_v1_1 = make_entry("@studio/rig", "1.1.0", 200, &lib_files_v1_1);
    entry_v1_1.state_epoch = 2;
    index2.insert(entry_v1_1);
    let graph2 = resolve(&root, &index2, &opts).unwrap();
    good_sources.insert(pkg("@studio/rig"), ver("1.1.0"), lib_files_v1_1);
    let bundle2 = ModuleBundle::build(&graph2, &root_files, &good_sources).unwrap();

    let compat = check_hot_reload_compat(&bundle1, &bundle2);
    assert!(compat.iter().any(|s| matches!(
        s,
        HotReloadStatus::MigrationRequired {
            old_state_epoch: 1,
            new_state_epoch: 2,
            ..
        }
    )));

    // Unused ParamSpec sanity in test
    let _p = ParamSpec {
        name: "x".to_string(),
        ty: TypeRef::Int,
        has_default: false,
    };
}
