//! Zero-dependency prototype of the Rush package versioning system,
//! Machine-Checked SemVer analyzer, MVS + PubGrub resolver, and sealed `ModuleBundle` builder.
//!
//! Design specification: `docs/rush-package-manager-design.md`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod api;
pub mod bundle;
pub mod cache;
pub mod core;
pub mod git;
pub mod hash;
pub mod manifest;
pub mod ops;
pub mod registry;
pub mod resolver;
pub mod store;
pub mod surface;

pub use api::{
    ApiChange, ApiDiffReport, ApiLeakError, ApiSnapshot, BumpKind, ExportedItem, FieldSpec,
    NominalTypeId, ParamSpec, SemverCheckError, TypeRef, check_private_dependency_leaks, diff_api,
    verify_version_bump,
};
pub use bundle::{
    BundleError, BundledModule, BundledPackage, HotReloadStatus, InMemorySourceProvider,
    ModuleBundle, ModuleKey, SourceProvider, check_hot_reload_compat,
};
pub use cache::{
    BuildCache, BuildKeyConfig, BuildPlan, PackageBuildAction, PlannedPackageBuild,
    bytecode_cache_key, interface_cache_key,
};
pub use core::{
    ApiEpoch, Capability, CapabilitySet, CoreParseError, PackageId, PreRelease, Version, VersionReq,
};
pub use git::{
    GitDependencySpec, GitError, GitOid, GitPackageIndex, GitRef, GitStore, GitUrl,
    LockedGitSource, canonical_source_origin, format_locked_git_source,
    format_locked_git_source_with_channel, parse_channel_epoch, parse_git_version_tag,
    parse_locked_git_source, resolve_relative_subdir, synthesize_pseudo_version, validate_subdir,
    verify_channel_update,
};
pub use hash::{ContentHash, HashParseError, Sha256, hash_bytes, hash_source_tree};
pub use manifest::{
    DependencySpec, LockedDep, LockedPackage, Lockfile, ManifestError, PackageManifest, ParseError,
    PolicyConfig, RegistryConfig, parse_duration_secs, parse_workspace_members,
};
pub use ops::{
    AddDepSpec, CompileReport, CompilerOptions, LocalAndCasIndex, OpsError, ProjectPaths,
    ReleasePlanEntry, ReleasePlanReport, RunReport, SemverCheckReport, SyncOptions, SyncReport,
    UpdateChange, UpdateOptions, UpdateReport, VerifyOptions, VerifyReport, WorkspaceCheckReport,
    WorkspaceMemberInfo, add_dependency, build_plan_project, build_project, bundle_project,
    check_project, check_semver_against_git_tag, check_semver_dirs, check_workspace,
    discover_rush_compiler, format_bundle_manifest, gc_project, init_project,
    list_workspace_packages, load_manifest_from_dir, plan_or_apply_release, resolve_project_graph,
    run_project, sync_project, update_project, vendor_project, verify_project,
    verify_project_with_options,
};
pub use registry::{
    HttpCacheStatus, HttpSparseRegistry, PublishReport, RegistryEndpoint, RegistryError,
    ScopedRegistryRouter, SparseRegistry, TransparencyLogEntry, TransparencyLogReport,
    decode_publish_report_json, encode_publish_report_json,
};
pub use resolver::{
    Advisory, CapabilityAuditEntry, DependencyPath, InMemoryIndex, IndexEntry, PackageIndex,
    ResolveError, ResolveMode, ResolveOptions, ResolvedGraph, ResolvedPackage, resolve,
};
pub use store::{CasStore, GcReport, StoreError, VendorReport, read_dir_tree};
pub use surface::{
    DiscoveredModule, SubmoduleDecl, SubmoduleError, discover_package_modules,
    extract_api_snapshot, extract_api_snapshot_from_source, parse_submodule_decls,
};
