//! Command-line interface for `rush-pkg`.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use rush_pkg::{
    AddDepSpec, BuildKeyConfig, BumpKind, CompilerOptions, GitOid, GitRef, GitUrl,
    PackageBuildAction, PackageId, ProjectPaths, RegistryEndpoint, ScopedRegistryRouter,
    SemverCheckReport, SyncOptions, UpdateOptions, VerifyOptions, Version, VersionReq,
    add_dependency, build_plan_project, build_project, bundle_project, check_project,
    check_semver_against_git_tag, check_semver_dirs, check_workspace, format_bundle_manifest,
    gc_project, init_project, list_workspace_packages, load_manifest_from_dir,
    plan_or_apply_release, resolve_project_graph, run_project, sync_project, update_project,
    vendor_project, verify_project_with_options,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

struct GlobalOpts {
    project_dir: PathBuf,
    cache_dir: Option<PathBuf>,
    vendor_dir: Option<PathBuf>,
    lang: Version,
    now_secs: u64,
}

fn default_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() {
        print_help();
        return Ok(());
    }

    let mut globals = GlobalOpts {
        project_dir: env::current_dir().map_err(|e| e.to_string())?,
        cache_dir: None,
        vendor_dir: None,
        lang: Version::new(1, 2, 0),
        now_secs: default_now_secs(),
    };

    let mut rest = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--" => {
                rest.extend(raw_args[i..].iter().cloned());
                break;
            }
            "--manifest-dir" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "--manifest-dir requires a path".to_string())?;
                globals.project_dir = PathBuf::from(val);
            }
            "--rush-home" | "--cache-dir" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "--rush-home/--cache-dir requires a path".to_string())?;
                globals.cache_dir = Some(PathBuf::from(val));
            }
            "--vendor-dir" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "--vendor-dir requires a path".to_string())?;
                globals.vendor_dir = Some(PathBuf::from(val));
            }
            "--lang" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "--lang requires a version".to_string())?;
                globals.lang = val
                    .parse()
                    .map_err(|e| format!("invalid --lang '{val}': {e}"))?;
            }
            "--now" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "--now requires unix seconds".to_string())?;
                globals.now_secs = val
                    .parse()
                    .map_err(|_| format!("invalid --now timestamp '{val}'"))?;
            }
            other => rest.push(other.to_string()),
        }
        i += 1;
    }

    if rest.is_empty() {
        print_help();
        return Ok(());
    }

    let mut paths = ProjectPaths::with_defaults(globals.project_dir.clone());
    if let Some(cache) = globals.cache_dir {
        paths.cache_dir = cache;
    }
    if let Some(vendor) = globals.vendor_dir {
        paths.vendor_dir = Some(vendor);
    }

    let cmd = rest[0].as_str();
    let args = &rest[1..];
    match cmd {
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        "init" => cmd_init(&paths, args),
        "add" => cmd_add(&paths, args),
        "sync" => cmd_sync(&paths, &globals.lang, globals.now_secs, args),
        "update" => cmd_update(&paths, &globals.lang, globals.now_secs, args),
        "why" => cmd_why(&paths, &globals.lang, globals.now_secs, args),
        "caps" => cmd_caps(&paths, &globals.lang, globals.now_secs, args),
        "verify" => cmd_verify(&paths, args),
        "check-semver" => cmd_check_semver(&paths, args),
        "workspace" => cmd_workspace(&paths, args),
        "release" => cmd_release(&paths, args),
        "build-plan" => cmd_build_plan(&paths, &globals.lang, globals.now_secs, args),
        "publish" => cmd_publish(&paths, globals.now_secs, args),
        "registry" => cmd_registry(&paths, args),
        "vendor" => cmd_vendor(&paths, args),
        "gc" => cmd_gc(&paths, args),
        "bundle" => cmd_bundle(&paths, &globals.lang, globals.now_secs, args),
        "check" => cmd_check(&paths, &globals.lang, globals.now_secs, args),
        "build" => cmd_build(&paths, &globals.lang, globals.now_secs, args),
        "run" => cmd_run(&paths, &globals.lang, globals.now_secs, args),
        other => Err(format!(
            "unknown subcommand '{other}' (run `rush-pkg help`)"
        )),
    }
}

fn print_help() {
    println!(
        "\
rush-pkg — decentralized package manager for Rush

USAGE:
  rush-pkg [GLOBAL OPTIONS] <COMMAND> [ARGS]

GLOBAL OPTIONS:
  --manifest-dir <dir>   Project directory containing rush.pkg or Rush.toml (default: cwd)
  --rush-home <dir>      Global Rush home (default: $RUSH_HOME or ~/.rush; packages in <home>/packages)
  --cache-dir <dir>      Alias for --rush-home
  --vendor-dir <dir>     Read-only vendored CAS directory
  --lang <ver>           Active Rush language version (default: 1.2.0)
  --now <unix_secs>      Override current timestamp for cooldown checks

COMMANDS:
  init <@scope/name>     Create rush.pkg and src/lib.r
  add <@scope/name> --git <url> (--version <req> | --channel <ch> | --branch <ch> | --rev <oid> | --tag <tag>)
                         [--alias <a>] [--subdir <s>] [--tag-prefix <p>] [--public]
  sync [--frozen] [--offline]
  update [--dry-run]
  why <@scope/name> [--offline]
  caps [--offline]
  verify [--check-tags] [--verify-signatures]
  check-semver (--old <dir> | --base-tag <tag>) [--subdir <path>] [--next <ver>]
  workspace [list | check]
  release [--subdir <path>] [--apply] [--sign]
  build-plan [--offline]
  publish [--registry <dir|url>] [--version <ver>] [--token <tok> | --token-env <VAR>]
  registry verify --registry <dir|url>
  vendor [--out <dir>]   Default output: <manifest-dir>/vendor
  gc
  bundle [--offline] [-o <path>] [--emit-program <path>]
  check [--offline] [--rush-bin <path>]
  build [--offline] [--rush-bin <path>] [--emit-asm] [-o <path>]
  run [--offline] [--rush-bin <path>] [-- ARGS...]"
    );
}

fn cmd_init(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let raw_name = args
        .first()
        .ok_or_else(|| "usage: rush-pkg init <@scope/name>".to_string())?;
    let name: PackageId = raw_name.parse().map_err(|e| format!("{e}"))?;
    let created = init_project(&paths.project_dir, &name).map_err(|e| e.to_string())?;
    println!("initialized {name} at {}", created.display());
    Ok(())
}

fn cmd_add(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let raw_pkg = args
        .first()
        .ok_or_else(|| "usage: rush-pkg add <@scope/name> --git <url> ...".to_string())?;
    let package: PackageId = raw_pkg.parse().map_err(|e| format!("{e}"))?;

    let mut git_url: Option<GitUrl> = None;
    let mut version_req: Option<VersionReq> = None;
    let mut channel: Option<String> = None;
    let mut rev: Option<GitOid> = None;
    let mut tag: Option<String> = None;
    let mut alias: Option<String> = None;
    let mut subdir: Option<String> = None;
    let mut tag_prefix: Option<String> = None;
    let mut is_public = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--git" => {
                i += 1;
                let v = args.get(i).ok_or("--git requires a URL")?;
                git_url = Some(v.parse().map_err(|e: rush_pkg::GitError| e.to_string())?);
            }
            "--version" => {
                i += 1;
                let v = args.get(i).ok_or("--version requires a constraint")?;
                version_req = Some(v.parse().map_err(|e| format!("{e}"))?);
            }
            "--channel" | "--branch" => {
                i += 1;
                let v = args.get(i).ok_or("--channel requires a branch name")?;
                channel = Some(v.clone());
            }
            "--rev" => {
                i += 1;
                let v = args.get(i).ok_or("--rev requires a commit OID")?;
                rev = Some(v.parse().map_err(|e: rush_pkg::GitError| e.to_string())?);
            }
            "--tag" => {
                i += 1;
                let v = args.get(i).ok_or("--tag requires a tag name")?;
                tag = Some(v.clone());
            }
            "--alias" => {
                i += 1;
                let v = args.get(i).ok_or("--alias requires an identifier")?;
                alias = Some(v.clone());
            }
            "--subdir" => {
                i += 1;
                let v = args.get(i).ok_or("--subdir requires a path")?;
                subdir = Some(v.clone());
            }
            "--tag-prefix" => {
                i += 1;
                let v = args.get(i).ok_or("--tag-prefix requires a string")?;
                tag_prefix = Some(v.clone());
            }
            "--public" => is_public = true,
            other => return Err(format!("unknown option '{other}' for `add`")),
        }
        i += 1;
    }

    let git_url = git_url.ok_or("`add` requires --git <url>")?;
    let selector_count = usize::from(version_req.is_some())
        + usize::from(channel.is_some())
        + usize::from(rev.is_some())
        + usize::from(tag.is_some());
    if selector_count != 1 {
        return Err(
            "`add` requires exactly one of --version, --channel/--branch, --rev, or --tag"
                .to_string(),
        );
    }

    let reference = if let Some(req) = version_req {
        GitRef::Version(req)
    } else if let Some(ch) = channel {
        GitRef::Channel(ch)
    } else if let Some(r) = rev {
        GitRef::Rev(r)
    } else {
        GitRef::Tag(tag.expect("selector_count == 1"))
    };

    let spec = AddDepSpec {
        package: package.clone(),
        alias,
        git_url,
        reference,
        subdir,
        tag_prefix,
        is_public,
    };
    add_dependency(&paths.project_dir, &spec).map_err(|e| e.to_string())?;
    println!("added {package} to {}", paths.manifest_path().display());
    Ok(())
}

fn cmd_sync(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let mut frozen = false;
    let mut offline = false;
    for arg in args {
        match arg.as_str() {
            "--frozen" => frozen = true,
            "--offline" => offline = true,
            other => return Err(format!("unknown option '{other}' for `sync`")),
        }
    }

    let report = sync_project(
        paths,
        &SyncOptions {
            frozen,
            offline,
            now_secs,
            current_lang: lang.clone(),
        },
    )
    .map_err(|e| e.to_string())?;

    println!(
        "synced {} package(s), {} verified module(s) (lock_updated={})",
        report.lockfile.packages.len(),
        report.bundle_modules,
        report.lock_updated
    );
    Ok(())
}

fn cmd_update(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let mut dry_run = false;
    for arg in args {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown option '{other}' for `update`")),
        }
    }

    let report = update_project(
        paths,
        &UpdateOptions {
            dry_run,
            now_secs,
            current_lang: lang.clone(),
        },
    )
    .map_err(|e| e.to_string())?;

    if report.changes.is_empty() && report.removed.is_empty() {
        println!("all packages are up to date");
        return Ok(());
    }
    for ch in &report.changes {
        let old = ch
            .old_version
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<new>".to_string());
        let api_note = match ch.api_changed {
            Some(true) => "api=changed",
            Some(false) => "api=unchanged",
            None => "api=new",
        };
        let caps_note = if ch.added_capabilities.is_empty() {
            String::new()
        } else {
            format!(" +caps=[{}]", ch.added_capabilities.join(","))
        };
        println!(
            "  {} {} -> {} ({api_note}){caps_note}",
            ch.package, old, ch.new_version
        );
    }
    for (id, ver) in &report.removed {
        println!("  - {id} {ver} (removed)");
    }
    if dry_run {
        println!("dry-run: rush.lock not modified");
    } else {
        println!("updated {}", paths.lockfile_path().display());
    }
    Ok(())
}

fn cmd_why(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let raw_pkg = args
        .first()
        .ok_or_else(|| "usage: rush-pkg why <@scope/name> [--offline]".to_string())?;
    let target: PackageId = raw_pkg.parse().map_err(|e| format!("{e}"))?;
    let mut offline = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--offline" => offline = true,
            other => return Err(format!("unknown option '{other}' for `why`")),
        }
    }
    let graph = resolve_project_graph(paths, lang, now_secs, offline).map_err(|e| e.to_string())?;
    let chains = graph.why(&target);
    if chains.is_empty() {
        return Err(format!("package {target} is not in the dependency graph"));
    }
    for chain in chains {
        println!("{chain}");
    }
    Ok(())
}

fn cmd_caps(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let mut offline = false;
    for arg in args {
        match arg.as_str() {
            "--offline" => offline = true,
            other => return Err(format!("unknown option '{other}' for `caps`")),
        }
    }
    let graph = resolve_project_graph(paths, lang, now_secs, offline).map_err(|e| e.to_string())?;
    if graph.capability_audit.is_empty() {
        println!("all dependencies are 100% pure (no host capabilities requested)");
        return Ok(());
    }
    for entry in &graph.capability_audit {
        let caps: Vec<String> = entry.capabilities.iter().map(ToString::to_string).collect();
        println!(
            "{}@{} [{}] via {}",
            entry.package,
            entry.version,
            caps.join(", "),
            entry.path
        );
    }
    Ok(())
}

fn cmd_verify(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let mut check_remote_tags = false;
    let mut verify_signatures = false;
    for arg in args {
        match arg.as_str() {
            "--check-tags" => check_remote_tags = true,
            "--verify-signatures" => verify_signatures = true,
            other => return Err(format!("unknown option '{other}' for `verify`")),
        }
    }
    let rep = verify_project_with_options(
        paths,
        &VerifyOptions {
            check_remote_tags,
            verify_signatures,
        },
    )
    .map_err(|e| e.to_string())?;
    let sig_note = if verify_signatures {
        format!(", verified_signatures={}", rep.verified_signatures)
    } else {
        String::new()
    };
    println!(
        "verified {} locked package(s) (checked_tags={}{sig_note})",
        rep.verified_packages, rep.checked_tags
    );
    Ok(())
}

fn cmd_check_semver(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let mut old_dir: Option<PathBuf> = None;
    let mut base_tag: Option<String> = None;
    let mut subdir: Option<String> = None;
    let mut next_ver: Option<Version> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--old" => {
                i += 1;
                let v = args.get(i).ok_or("--old requires a directory path")?;
                old_dir = Some(PathBuf::from(v));
            }
            "--base-tag" => {
                i += 1;
                let v = args.get(i).ok_or("--base-tag requires a Git tag name")?;
                base_tag = Some(v.clone());
            }
            "--subdir" => {
                i += 1;
                let v = args.get(i).ok_or("--subdir requires a relative path")?;
                subdir = Some(v.clone());
            }
            "--next" => {
                i += 1;
                let v = args.get(i).ok_or("--next requires a SemVer version")?;
                next_ver = Some(
                    v.parse()
                        .map_err(|e| format!("invalid --next version '{v}': {e}"))?,
                );
            }
            other => return Err(format!("unknown option '{other}' for `check-semver`")),
        }
        i += 1;
    }

    let rep: SemverCheckReport = match (old_dir, base_tag) {
        (Some(old), None) => check_semver_dirs(&old, &paths.project_dir, None, next_ver)
            .map_err(|e| e.to_string())?,
        (None, Some(tag)) => {
            check_semver_against_git_tag(&paths.project_dir, subdir.as_deref(), &tag, next_ver)
                .map_err(|e| e.to_string())?
        }
        (Some(_), Some(_)) => {
            return Err("`check-semver` accepts either `--old` or `--base-tag`, not both".into());
        }
        (None, None) => {
            return Err(
                "usage: rush-pkg check-semver (--old <dir> | --base-tag <tag>) [--subdir <path>] [--next <ver>]"
                    .into(),
            );
        }
    };

    let bump_label = severity_label(rep.required_bump);
    println!("package: {}", rep.package);
    if let Some(old_v) = &rep.old_version {
        println!("baseline_version: {old_v}");
    }
    if let Some(new_v) = &rep.new_version {
        println!("candidate_version: {new_v}");
    }
    println!("required_bump: {bump_label}");
    if let Some(suggested) = &rep.suggested_next_version {
        println!("suggested_next_version: {suggested}");
    }
    for change in &rep.diff.changes {
        println!(
            "  [{}] {}: {}",
            severity_label(change.severity),
            change.item,
            change.reason
        );
    }
    for leak in &rep.leaks {
        println!("  leak: {leak}");
    }

    if !rep.leaks.is_empty() {
        return Err(format!(
            "check-semver failed: {} private-dependency leak(s) detected in {}",
            rep.leaks.len(),
            rep.package
        ));
    }
    if let Some(err) = rep.bump_error {
        return Err(err.to_string());
    }
    Ok(())
}

fn severity_label(kind: BumpKind) -> &'static str {
    match kind {
        BumpKind::None => "NONE",
        BumpKind::Patch => "PATCH",
        BumpKind::Minor => "MINOR",
        BumpKind::Major => "MAJOR",
    }
}

fn cmd_workspace(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    if args.len() > 1 {
        return Err(format!("unexpected argument '{}' for `workspace`", args[1]));
    }
    match sub {
        "list" => {
            let members = list_workspace_packages(&paths.project_dir).map_err(|e| e.to_string())?;
            if members.is_empty() {
                println!("no [workspace] members declared");
                return Ok(());
            }
            for m in members {
                let ver_s = m
                    .version
                    .as_ref()
                    .map_or_else(|| "(tag)".to_string(), ToString::to_string);
                let deps_s = if m.workspace_deps.is_empty() {
                    String::new()
                } else {
                    let list: Vec<String> =
                        m.workspace_deps.iter().map(ToString::to_string).collect();
                    format!("  deps=[{}]", list.join(", "))
                };
                println!("{}  {}  {}{deps_s}", m.subdir, m.package, ver_s);
            }
            Ok(())
        }
        "check" => {
            let rep = check_workspace(&paths.project_dir).map_err(|e| e.to_string())?;
            println!(
                "checked {} workspace member(s), {} leak(s)",
                rep.checked,
                rep.leaks.len()
            );
            for (pkg_id, leak) in &rep.leaks {
                println!("  {pkg_id}: {leak}");
            }
            if !rep.leaks.is_empty() {
                return Err(format!(
                    "workspace check failed: {} private-dependency leak(s)",
                    rep.leaks.len()
                ));
            }
            Ok(())
        }
        other => Err(format!(
            "unknown `workspace` subcommand '{other}' (expected `list` or `check`)"
        )),
    }
}

fn cmd_vendor(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let mut out_dir = paths.project_dir.join("vendor");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                let v = args.get(i).ok_or("--out requires a directory path")?;
                out_dir = PathBuf::from(v);
            }
            other => return Err(format!("unknown option '{other}' for `vendor`")),
        }
        i += 1;
    }
    let rep = vendor_project(paths, &out_dir).map_err(|e| e.to_string())?;
    println!(
        "vendored {} package(s) into {}",
        rep.exported,
        rep.dir.display()
    );
    Ok(())
}

fn cmd_gc(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err(format!("unexpected arguments for `gc`: {}", args.join(" ")));
    }
    let rep = gc_project(paths).map_err(|e| e.to_string())?;
    println!("gc complete: removed={}, kept={}", rep.removed, rep.kept);
    Ok(())
}

fn cmd_bundle(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let mut offline = false;
    let mut out_path: Option<PathBuf> = None;
    let mut emit_program: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--offline" => offline = true,
            "-o" | "--out" => {
                i += 1;
                let v = args.get(i).ok_or("-o requires an output file path")?;
                out_path = Some(PathBuf::from(v));
            }
            "--emit-program" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--emit-program requires an output file path")?;
                emit_program = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown option '{other}' for `bundle`")),
        }
        i += 1;
    }

    let bundle =
        bundle_project(paths, offline, now_secs, lang.clone()).map_err(|e| e.to_string())?;
    if let Some(prog_path) = emit_program {
        let program_src = bundle.emit_rush_program().map_err(|e| e.to_string())?;
        if let Some(parent) = prog_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&prog_path, program_src).map_err(|e| e.to_string())?;
    }
    let summary = format_bundle_manifest(&bundle);
    if let Some(path) = out_path {
        fs::write(&path, &summary).map_err(|e| e.to_string())?;
        println!(
            "wrote sealed ModuleBundle ({} packages, {} modules) to {}",
            bundle.packages.len(),
            bundle.modules.len(),
            path.display()
        );
    } else {
        print!("{summary}");
    }
    Ok(())
}

fn parse_compiler_opts(
    lang: &Version,
    now_secs: u64,
    args: &[String],
    allow_emit_asm: bool,
    allow_trailing: bool,
    cmd_name: &str,
) -> Result<CompilerOptions, String> {
    let mut offline = false;
    let mut rush_bin: Option<PathBuf> = None;
    let mut emit_asm = false;
    let mut out_path: Option<PathBuf> = None;
    let mut extra_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" if allow_trailing => {
                extra_args.extend(args[i + 1..].iter().cloned());
                break;
            }
            "--offline" => offline = true,
            "--rush-bin" => {
                i += 1;
                let v = args.get(i).ok_or("--rush-bin requires a compiler path")?;
                rush_bin = Some(PathBuf::from(v));
            }
            "--emit-asm" if allow_emit_asm => emit_asm = true,
            "-o" | "--out" if allow_emit_asm => {
                i += 1;
                let v = args.get(i).ok_or("-o requires an output path")?;
                out_path = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown option '{other}' for `{cmd_name}`")),
        }
        i += 1;
    }
    Ok(CompilerOptions {
        offline,
        now_secs,
        current_lang: lang.clone(),
        rush_bin,
        emit_asm,
        out_path,
        extra_args,
    })
}

fn cmd_check(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let opts = parse_compiler_opts(lang, now_secs, args, false, false, "check")?;
    let rep = check_project(paths, &opts).map_err(|e| e.to_string())?;
    println!(
        "checked {} module(s) with {} (io={}, program={})",
        rep.modules_count,
        rep.compiler.display(),
        rep.io_enabled,
        rep.program_path.display()
    );
    Ok(())
}

fn cmd_build(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let opts = parse_compiler_opts(lang, now_secs, args, true, false, "build")?;
    let rep = build_project(paths, &opts).map_err(|e| e.to_string())?;
    let out = rep.output_path.as_ref().map_or_else(
        || rep.program_path.display().to_string(),
        |p| p.display().to_string(),
    );
    println!(
        "built {} module(s) -> {} (io={})",
        rep.modules_count, out, rep.io_enabled
    );
    Ok(())
}

fn cmd_run(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let opts = parse_compiler_opts(lang, now_secs, args, false, true, "run")?;
    let rep = run_project(paths, &opts).map_err(|e| e.to_string())?;
    if !rep.stdout.is_empty() {
        print!("{}", rep.stdout);
    }
    if !rep.stderr.is_empty() {
        eprint!("{}", rep.stderr);
    }
    if rep.exit_code != 0 {
        return Err(format!("program exited with status {}", rep.exit_code));
    }
    Ok(())
}

fn cmd_release(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let mut subdir: Option<String> = None;
    let mut apply = false;
    let mut sign = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--subdir" => {
                i += 1;
                let v = args.get(i).ok_or("--subdir requires a relative path")?;
                subdir = Some(v.clone());
            }
            "--apply" => apply = true,
            "--sign" => sign = true,
            other => return Err(format!("unknown option '{other}' for `release`")),
        }
        i += 1;
    }

    let rep = plan_or_apply_release(&paths.project_dir, subdir.as_deref(), apply, sign)
        .map_err(|e| e.to_string())?;
    for entry in &rep.entries {
        if !entry.changed {
            println!("  UNCHANGED  {}  ({})", entry.package, entry.next_tag);
            continue;
        }
        let prev = entry.previous_tag.as_deref().unwrap_or("<initial>");
        let mut notes = Vec::new();
        if !entry.leaks.is_empty() {
            notes.push(format!("{} leak(s)", entry.leaks.len()));
        }
        if entry.state_epoch_bump_required {
            notes.push("state_epoch bump required".to_string());
        }
        let note_str = if notes.is_empty() {
            String::new()
        } else {
            format!("  [BLOCKED: {}]", notes.join(", "))
        };
        println!(
            "  {}  {}  {} -> {}{note_str}",
            severity_label(entry.required_bump),
            entry.package,
            prev,
            entry.next_tag
        );
    }
    if apply {
        println!(
            "created {} tag(s): {}",
            rep.created_tags.len(),
            rep.created_tags.join(", ")
        );
    }
    Ok(())
}

fn cmd_build_plan(
    paths: &ProjectPaths,
    lang: &Version,
    now_secs: u64,
    args: &[String],
) -> Result<(), String> {
    let mut offline = false;
    for arg in args {
        match arg.as_str() {
            "--offline" => offline = true,
            other => return Err(format!("unknown option '{other}' for `build-plan`")),
        }
    }
    let cfg = BuildKeyConfig {
        compiler_version: lang.to_string(),
        ..BuildKeyConfig::default()
    };
    let plan = build_plan_project(paths, offline, now_secs, lang.clone(), &cfg)
        .map_err(|e| e.to_string())?;
    let action_label = |a: PackageBuildAction| match a {
        PackageBuildAction::Hit => "HIT",
        PackageBuildAction::Rebuild => "REBUILD",
    };
    for (idx, layer) in plan.layers.iter().enumerate() {
        println!("Layer {idx} ({} package(s)):", layer.len());
        for item in layer {
            println!(
                "  {}@{}  L2={}  L3={}",
                item.package,
                item.epoch,
                action_label(item.iface_action),
                action_label(item.bytecode_action)
            );
        }
    }
    Ok(())
}

fn cmd_publish(paths: &ProjectPaths, now_secs: u64, args: &[String]) -> Result<(), String> {
    let mut reg_spec: Option<String> = None;
    let mut version_override: Option<Version> = None;
    let mut explicit_token: Option<String> = None;
    let mut token_env = "RUSH_REGISTRY_TOKEN".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--registry" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--registry requires a directory path or URL")?;
                reg_spec = Some(v.clone());
            }
            "--version" => {
                i += 1;
                let v = args.get(i).ok_or("--version requires a SemVer version")?;
                version_override = Some(
                    v.parse()
                        .map_err(|e| format!("invalid --version '{v}': {e}"))?,
                );
            }
            "--token" => {
                i += 1;
                let v = args.get(i).ok_or("--token requires a bearer token")?;
                explicit_token = Some(v.clone());
            }
            "--token-env" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--token-env requires an environment variable name")?;
                token_env = v.clone();
            }
            other => return Err(format!("unknown option '{other}' for `publish`")),
        }
        i += 1;
    }

    let reg_cache = paths.cache_dir.join("registry-cache");
    let endpoint = match reg_spec {
        Some(spec) => RegistryEndpoint::parse(&spec, reg_cache).map_err(|e| e.to_string())?,
        None => {
            let (_, manifest) =
                load_manifest_from_dir(&paths.project_dir).map_err(|e| e.to_string())?;
            let router = ScopedRegistryRouter::from_config(&manifest.registries, &reg_cache)
                .map_err(|e| e.to_string())?;
            router
                .route_for(&manifest.name)
                .cloned()
                .ok_or_else(|| {
                    "usage: rush-pkg publish --registry <dir|url> [--version <ver>] [--token <tok> | --token-env <VAR>]"
                        .to_string()
                })?
        }
    };

    let env_token = if explicit_token.is_none() {
        env::var(&token_env).ok().filter(|s| !s.is_empty())
    } else {
        None
    };
    let auth_token = explicit_token.or(env_token);

    let rep = endpoint
        .publish_dir(
            &paths.project_dir,
            version_override,
            now_secs,
            auth_token.as_deref(),
        )
        .map_err(|e| e.to_string())?;
    println!(
        "published {}@{} (content_hash={}, api_hash={}, log_seq={}, entry_hash={})",
        rep.package, rep.version, rep.content_hash, rep.api_hash, rep.log_seq, rep.entry_hash
    );
    Ok(())
}

fn cmd_registry(paths: &ProjectPaths, args: &[String]) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("usage: rush-pkg registry verify --registry <dir|url>".to_string());
    };
    if sub != "verify" {
        return Err(format!(
            "unknown `registry` subcommand '{sub}' (expected `verify`)"
        ));
    }
    let mut reg_spec: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--registry" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--registry requires a directory path or registry URL")?;
                reg_spec = Some(v.clone());
            }
            other => return Err(format!("unknown option '{other}' for `registry verify`")),
        }
        i += 1;
    }
    let reg_spec = reg_spec
        .ok_or_else(|| "usage: rush-pkg registry verify --registry <dir|url>".to_string())?;
    let endpoint = RegistryEndpoint::parse(&reg_spec, paths.cache_dir.join("registry-cache"))
        .map_err(|e| e.to_string())?;
    let rep = endpoint
        .verify_transparency_log()
        .map_err(|e| e.to_string())?;
    let head = rep
        .head_hash
        .map_or_else(|| "<empty>".to_string(), |h| h.to_string());
    println!(
        "transparency log OK: entries_verified={}, blobs_verified={}, head={head}",
        rep.entries_verified, rep.blobs_verified
    );
    Ok(())
}
