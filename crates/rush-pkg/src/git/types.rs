use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use crate::api::{ApiDiffReport, ApiSnapshot, BumpKind, diff_api};
use crate::core::{ApiEpoch, PackageId, PreRelease, Version, VersionReq};
use crate::hash::ContentHash;

/// Validated Git repository URL or local path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitUrl(String);

impl GitUrl {
    /// Returns the raw validated URL string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns a canonicalized form for lockfile sources and origin equality
    /// (strips trailing `/` and `.git` suffix).
    pub fn canonical(&self) -> String {
        let mut s = self.0.trim_end_matches('/').to_string();
        if let Some(stripped) = s.strip_suffix(".git") {
            s = stripped.trim_end_matches('/').to_string();
        }
        s
    }
}

impl fmt::Display for GitUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for GitUrl {
    type Err = GitError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(GitError::InvalidUrl("empty git URL".to_string()));
        }
        if trimmed.starts_with('-') {
            return Err(GitError::InvalidUrl(format!(
                "git URL '{trimmed}' cannot start with '-' (option injection guard)"
            )));
        }
        if trimmed
            .chars()
            .any(|c| c.is_ascii_control() || c.is_ascii_whitespace())
        {
            return Err(GitError::InvalidUrl(format!(
                "git URL '{trimmed}' cannot contain whitespace or control characters"
            )));
        }
        Ok(Self(trimmed.to_string()))
    }
}

/// Validated full Git commit object ID (40-char SHA-1 or 64-char SHA-256 hex).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitOid(String);

impl GitOid {
    /// Returns the lowercase hexadecimal commit SHA string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for GitOid {
    type Err = GitError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let len = trimmed.len();
        if len != 40 && len != 64 {
            return Err(GitError::InvalidOid(format!(
                "git commit OID '{trimmed}' must be 40 or 64 hex characters, got {len}"
            )));
        }
        if !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(GitError::InvalidOid(format!(
                "git commit OID '{trimmed}' must be lowercase hexadecimal"
            )));
        }
        Ok(Self(trimmed.to_string()))
    }
}

/// Selector for resolving a Git-hosted package dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRef {
    /// Resolve matching SemVer tags (`vX.Y.Z`, `<subdir>/vX.Y.Z`, `<leaf>-vX.Y.Z`, or `<prefix>vX.Y.Z`).
    Version(VersionReq),
    /// Pin to a specific Git tag name.
    Tag(String),
    /// Pin to an exact commit SHA.
    Rev(GitOid),
    /// Track a branch as an update channel (`channel = "v1"` or `branch = "main"`).
    /// Allowed only in root manifests, never in published libraries.
    Channel(String),
}

impl fmt::Display for GitRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(req) => write!(f, "version={req}"),
            Self::Tag(t) => write!(f, "tag={t}"),
            Self::Rev(r) => write!(f, "rev={r}"),
            Self::Channel(ch) => write!(f, "channel={ch}"),
        }
    }
}

/// Git repository location and selector attached to a [`crate::manifest::DependencySpec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDependencySpec {
    /// Repository URL or local path.
    pub url: GitUrl,
    /// Optional subdirectory inside a monorepo (e.g. `"packages/geom"`).
    pub subdir: Option<String>,
    /// Optional prefix for SemVer tags in a monorepo (e.g. `"geom-"` for `geom-v1.0.0`).
    pub tag_prefix: Option<String>,
    /// Version or ref/channel selector.
    pub reference: GitRef,
}

/// Validates a monorepo `subdir` path (must be a safe relative POSIX path).
pub fn validate_subdir(subdir: &str) -> Result<(), String> {
    if subdir.is_empty() {
        return Err("subdir cannot be empty".to_string());
    }
    if subdir.starts_with('/') || subdir.contains('\\') {
        return Err(format!(
            "subdir '{subdir}' must be a relative POSIX path without leading '/'"
        ));
    }
    for segment in subdir.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!(
                "subdir '{subdir}' cannot contain empty, '.', or '..' path segments"
            ));
        }
    }
    Ok(())
}

/// Resolves a relative `path` dependency (`"../math"`) within a Git repository
/// starting from `base_subdir` (`Some("packages/geom")` -> `Some("packages/math")`).
///
/// Rejects paths that escape above the repository root.
pub fn resolve_relative_subdir(
    base_subdir: Option<&str>,
    rel_path: &str,
) -> Result<Option<String>, String> {
    if rel_path.is_empty() || rel_path.starts_with('/') || rel_path.contains('\\') {
        return Err(format!(
            "intra-repo path '{rel_path}' must be a relative POSIX path"
        ));
    }
    let mut stack: Vec<&str> = match base_subdir {
        Some(base) => {
            validate_subdir(base)?;
            base.split('/').collect()
        }
        None => Vec::new(),
    };
    for seg in rel_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return Err(format!(
                        "intra-repo path '{rel_path}' escapes repository root"
                    ));
                }
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        Ok(None)
    } else {
        Ok(Some(stack.join("/")))
    }
}

/// Extracts the target [`ApiEpoch`] if `channel` names an epoch channel
/// (such as `"v1"`, `"release/1"`, `"release/1.x"`, `"1.x"`, `"v0.3"`, or `"0.3.x"`).
///
/// Rolling channels like `"main"`, `"master"`, or `"beta"` return `None`.
pub fn parse_channel_epoch(channel: &str) -> Option<ApiEpoch> {
    let trimmed = channel.trim();
    let core = trimmed
        .strip_prefix("release/")
        .unwrap_or(trimmed)
        .strip_prefix('v')
        .unwrap_or_else(|| trimmed.strip_prefix("release/").unwrap_or(trimmed));
    let base = core.strip_suffix(".x").unwrap_or(core);
    if let Some(minor_str) = base.strip_prefix("0.") {
        if minor_str.is_empty() || !minor_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let minor = minor_str.parse::<u64>().ok()?;
        return Some(ApiEpoch::Zero(minor));
    }
    if base.is_empty() || !base.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let major = base.parse::<u64>().ok()?;
    if major >= 1 {
        Some(ApiEpoch::Major(major))
    } else {
        None
    }
}

/// Parsed Git origin stored in `rush.lock` (`git+<url>[?subdir=...][&channel=...]#<oid>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedGitSource {
    /// Canonical repository URL.
    pub url: String,
    /// Optional subdirectory inside the repository.
    pub subdir: Option<String>,
    /// Optional channel name when resolved from a branch channel.
    pub channel: Option<String>,
    /// Exact locked commit OID.
    pub commit: GitOid,
}

/// Formats a canonical locked Git source string: `git+<canonical>[?subdir=<s>]#<oid>`.
pub fn format_locked_git_source(url: &GitUrl, subdir: Option<&str>, oid: &GitOid) -> String {
    format_locked_git_source_with_channel(url, subdir, None, oid)
}

/// Formats a canonical locked Git source string including an optional `channel` parameter.
pub fn format_locked_git_source_with_channel(
    url: &GitUrl,
    subdir: Option<&str>,
    channel: Option<&str>,
    oid: &GitOid,
) -> String {
    let mut params = Vec::new();
    if let Some(sub) = subdir {
        params.push(format!("subdir={sub}"));
    }
    if let Some(ch) = channel {
        params.push(format!("channel={ch}"));
    }
    if params.is_empty() {
        format!("git+{}#{oid}", url.canonical())
    } else {
        format!("git+{}?{}#{oid}", url.canonical(), params.join("&"))
    }
}

/// Parses a `rush.lock` `source` string if it uses the `git+...#<oid>` scheme.
pub fn parse_locked_git_source(source: &str) -> Option<LockedGitSource> {
    let rest = source.strip_prefix("git+")?;
    let (base, commit_str) = rest.rsplit_once('#')?;
    let commit: GitOid = commit_str.parse().ok()?;
    let (url, query) = match base.split_once('?') {
        Some((u, q)) => (u.to_string(), Some(q)),
        None => (base.to_string(), None),
    };
    let mut subdir = None;
    let mut channel = None;
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some(v) = pair.strip_prefix("subdir=") {
                subdir = Some(v.to_string());
            } else if let Some(v) = pair.strip_prefix("channel=") {
                channel = Some(v.to_string());
            }
        }
    }
    Some(LockedGitSource {
        url,
        subdir,
        channel,
        commit,
    })
}

/// Returns the canonical origin key of a `source` string, borrowing without
/// allocation when `source` is not a `git+...` source.
pub(crate) fn canonical_source_origin_cow(source: &str) -> Cow<'_, str> {
    if !source.starts_with("git+") {
        return Cow::Borrowed(source);
    }
    if let Some(parsed) = parse_locked_git_source(source) {
        return Cow::Owned(match parsed.subdir {
            Some(sub) => format!("git+{}?subdir={sub}", parsed.url),
            None => format!("git+{}", parsed.url),
        });
    }
    if let Some(rest) = source.strip_prefix("git+")
        && let Some((base, _commit)) = rest.rsplit_once('#')
    {
        return Cow::Owned(format!("git+{base}"));
    }
    Cow::Borrowed(source)
}

/// Returns the canonical origin key of a `source` string
/// (stripping `#<commit>` and `channel=...` so tags and channels in the same repo/subdir unify).
pub fn canonical_source_origin(source: &str) -> String {
    canonical_source_origin_cow(source).into_owned()
}

/// Parses a SemVer version from a Git tag name using optional `tag_prefix` or `subdir`.
pub fn parse_git_version_tag(
    tag: &str,
    subdir: Option<&str>,
    tag_prefix: Option<&str>,
) -> Option<Version> {
    if let Some(prefix) = tag_prefix {
        let rest = tag.strip_prefix(prefix)?;
        let ver_str = rest.strip_prefix('v')?;
        return ver_str.parse().ok();
    }
    if let Some(sub) = subdir {
        let path_prefix = format!("{sub}/v");
        if let Some(ver_str) = tag.strip_prefix(&path_prefix) {
            return ver_str.parse().ok();
        }
        let leaf = sub.rsplit('/').next().unwrap_or(sub);
        let dash_prefix = format!("{leaf}-v");
        if let Some(ver_str) = tag.strip_prefix(&dash_prefix) {
            return ver_str.parse().ok();
        }
    }
    tag.strip_prefix('v')?.parse().ok()
}

pub(super) fn parse_git_version_tag_for_package(tag: &str, pkg_name: &str) -> Option<Version> {
    let direct_path_prefix = format!("{pkg_name}/v");
    if let Some(ver_str) = tag.strip_prefix(&direct_path_prefix)
        && let Ok(ver) = ver_str.parse()
    {
        return Some(ver);
    }
    let nested_needle = format!("/{pkg_name}/v");
    if let Some((prefix, ver_str)) = tag.rsplit_once(&nested_needle)
        && validate_subdir(prefix).is_ok()
        && let Ok(ver) = ver_str.parse()
    {
        return Some(ver);
    }
    let dash_prefix = format!("{pkg_name}-v");
    if let Some(ver_str) = tag.strip_prefix(&dash_prefix)
        && let Ok(ver) = ver_str.parse()
    {
        return Some(ver);
    }
    tag.strip_prefix('v')?.parse().ok()
}

/// Synthesizes a deterministic SemVer pseudo-version for an untagged Git commit
/// (`rev` or `channel`).
///
/// If `base` matches `oid` directly, returns that tag's exact version. Otherwise creates
/// `<base.major>.<base.minor>.<base.patch+1>-dev.<commit_ts>.<sha7>`, or falls back to
/// the channel epoch (`<epoch>.0.0-dev...`) or `0.0.0-dev.<commit_ts>.<sha7>`.
pub fn synthesize_pseudo_version(
    base: Option<(&Version, &GitOid)>,
    channel: Option<&str>,
    oid: &GitOid,
    commit_ts: u64,
) -> Version {
    if let Some((ver, tag_oid)) = base
        && tag_oid == oid
    {
        return ver.clone();
    }
    let short_sha = &oid.as_str()[..7.min(oid.as_str().len())];
    let pre: PreRelease = format!("dev.{commit_ts}.{short_sha}")
        .parse()
        .expect("valid pseudo-version prerelease");

    if let Some((ver, _)) = base {
        return Version {
            major: ver.major,
            minor: ver.minor,
            patch: ver.patch + 1,
            pre: Some(pre),
        };
    }

    match channel.and_then(parse_channel_epoch) {
        Some(ApiEpoch::Major(m)) => Version {
            major: m,
            minor: 0,
            patch: 0,
            pre: Some(pre),
        },
        Some(ApiEpoch::Zero(y)) => Version {
            major: 0,
            minor: y,
            patch: 0,
            pre: Some(pre),
        },
        None => Version {
            major: 0,
            minor: 0,
            patch: 0,
            pre: Some(pre),
        },
    }
}

/// Errors produced by Git mirror, tag/channel inspection, or verification operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    /// Invalid or unsafe Git URL.
    InvalidUrl(String),
    /// Invalid Git commit hash.
    InvalidOid(String),
    /// Invalid monorepo subdirectory path.
    InvalidSubdir(String),
    /// Underlying `git` CLI invocation failed.
    CommandFailed {
        /// Command arguments summary.
        args: String,
        /// Captured stderr output.
        stderr: String,
    },
    /// `rush.pkg` manifest was not present at the resolved commit/subdir.
    ManifestMissing {
        /// Repository URL.
        url: String,
        /// Commit OID.
        commit: GitOid,
        /// Subdirectory if any.
        subdir: Option<String>,
    },
    /// Embedded `rush.pkg` manifest failed parsing or validation.
    ManifestInvalid {
        /// Repository URL.
        url: String,
        /// Commit OID.
        commit: GitOid,
        /// Validation or parse failure details.
        message: String,
    },
    /// Tree contained a disallowed Git entry mode (e.g. symlink `120000` or submodule `160000`).
    UnsafeTreeEntry {
        /// Entry path.
        path: String,
        /// Git tree mode string.
        mode: String,
    },
    /// Requested tag, channel, or commit OID was not found in the repository.
    RefNotFound {
        /// Repository URL.
        url: String,
        /// Requested ref description.
        reference: String,
    },
    /// Remote tag now points to a different commit than recorded in `rush.lock` (force-push / tamper).
    TagMoved {
        /// Package identifier.
        package: PackageId,
        /// Tag name checked.
        tag: String,
        /// Commit recorded in `rush.lock`.
        locked_commit: GitOid,
        /// Current commit on the remote tag.
        remote_commit: GitOid,
    },
    /// Explicit `version` in `rush.pkg` disagreed with the SemVer Git tag.
    TagVersionMismatch {
        /// Package identifier.
        package: PackageId,
        /// Git tag name.
        tag: String,
        /// Version parsed from the Git tag.
        tag_version: Version,
        /// Explicit version declared inside `rush.pkg`.
        manifest_version: Version,
    },
    /// Version on an epoch channel (`v1`, `release/1.x`) did not match the channel's `ApiEpoch`.
    ChannelEpochMismatch {
        /// Package identifier.
        package: PackageId,
        /// Channel name.
        channel: String,
        /// Epoch implied by the channel name.
        expected_epoch: ApiEpoch,
        /// Actual resolved version at channel HEAD.
        actual_version: Version,
    },
    /// Advancing an epoch channel introduced a `MAJOR` (breaking or capability-escalating) API change.
    ChannelApiBreak {
        /// Package identifier.
        package: PackageId,
        /// Epoch channel name (`v1`, `release/1.x`).
        channel: String,
        /// Previous locked commit.
        old_commit: GitOid,
        /// Candidate new commit on the channel.
        new_commit: GitOid,
        /// Human-readable breaking change reasons from `diff_api`.
        reasons: Vec<String>,
    },
    /// Computed Merkle tree digest at the locked commit did not match `rush.lock`.
    ContentMismatch {
        /// Package identifier.
        package: PackageId,
        /// Commit OID.
        commit: GitOid,
        /// Expected digest.
        expected: ContentHash,
        /// Computed digest.
        actual: ContentHash,
    },
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg) => write!(f, "invalid git URL: {msg}"),
            Self::InvalidOid(msg) => write!(f, "invalid git commit OID: {msg}"),
            Self::InvalidSubdir(msg) => write!(f, "invalid git subdir: {msg}"),
            Self::CommandFailed { args, stderr } => {
                write!(f, "git command ({args}) failed: {stderr}")
            }
            Self::ManifestMissing {
                url,
                commit,
                subdir,
            } => write!(
                f,
                "rush.pkg missing in git repo '{url}' at {commit}{}",
                subdir
                    .as_deref()
                    .map(|s| format!(" (subdir '{s}')"))
                    .unwrap_or_default()
            ),
            Self::ManifestInvalid {
                url,
                commit,
                message,
            } => write!(
                f,
                "invalid rush.pkg in git repo '{url}' at {commit}: {message}"
            ),
            Self::UnsafeTreeEntry { path, mode } => write!(
                f,
                "unsafe git tree entry '{path}' with mode {mode} (symlinks and submodules are forbidden)"
            ),
            Self::RefNotFound { url, reference } => {
                write!(f, "git ref '{reference}' not found in '{url}'")
            }
            Self::TagMoved {
                package,
                tag,
                locked_commit,
                remote_commit,
            } => write!(
                f,
                "git tag '{tag}' for {package} moved from locked commit {locked_commit} to {remote_commit} (possible force-push)"
            ),
            Self::TagVersionMismatch {
                package,
                tag,
                tag_version,
                manifest_version,
            } => write!(
                f,
                "git tag '{tag}' ({tag_version}) for {package} disagrees with explicit version '{manifest_version}' in rush.pkg"
            ),
            Self::ChannelEpochMismatch {
                package,
                channel,
                expected_epoch,
                actual_version,
            } => write!(
                f,
                "git channel '{channel}' for {package} requires epoch {expected_epoch}, but HEAD resolved to {actual_version}"
            ),
            Self::ChannelApiBreak {
                package,
                channel,
                old_commit,
                new_commit,
                reasons,
            } => write!(
                f,
                "channel '{channel}' update for {package} ({old_commit} -> {new_commit}) introduces breaking MAJOR changes: {}",
                reasons.join("; ")
            ),
            Self::ContentMismatch {
                package,
                commit,
                expected,
                actual,
            } => write!(
                f,
                "content hash mismatch for {package} at git commit {commit}: expected {expected}, got {actual}"
            ),
        }
    }
}

impl std::error::Error for GitError {}

/// Verifies that advancing a Git channel from `old_commit` to `new_commit` obeys channel semantics.
///
/// Epoch channels (`v1`, `release/1.x`, `v0.3`) reject any `BumpKind::Major` API or capability change,
/// returning [`GitError::ChannelApiBreak`]. Rolling channels (`main`, `beta`) allow any bump.
#[allow(clippy::result_large_err)]
pub fn verify_channel_update(
    channel: &str,
    old_commit: &GitOid,
    new_commit: &GitOid,
    old_api: &ApiSnapshot,
    new_api: &ApiSnapshot,
) -> Result<ApiDiffReport, GitError> {
    let report = diff_api(old_api, new_api);
    if parse_channel_epoch(channel).is_some() && report.required_bump == BumpKind::Major {
        let reasons: Vec<String> = report
            .changes
            .iter()
            .filter(|c| c.severity == BumpKind::Major)
            .map(|c| format!("{}: {}", c.item, c.reason))
            .collect();
        return Err(GitError::ChannelApiBreak {
            package: new_api.package.clone(),
            channel: channel.to_string(),
            old_commit: old_commit.clone(),
            new_commit: new_commit.clone(),
            reasons,
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_git_urls_oids_and_subdirs() {
        assert!(
            "https://github.com/rush-lang/math.git"
                .parse::<GitUrl>()
                .is_ok()
        );
        assert!(
            "git@github.com:rush-lang/math.git"
                .parse::<GitUrl>()
                .is_ok()
        );
        assert!("--upload-pack=evil".parse::<GitUrl>().is_err());
        assert!("https://example.com/a b".parse::<GitUrl>().is_err());

        let oid: GitOid = "0123456789abcdef0123456789abcdef01234567".parse().unwrap();
        assert_eq!(oid.as_str().len(), 40);
        assert!("0123".parse::<GitOid>().is_err());
        assert!(
            "0123456789ABCDEF0123456789abcdef01234567"
                .parse::<GitOid>()
                .is_err()
        );

        assert!(validate_subdir("packages/geom").is_ok());
        assert!(validate_subdir("../escape").is_err());
        assert!(validate_subdir("/abs").is_err());

        assert_eq!(
            resolve_relative_subdir(Some("packages/geom"), "../math").unwrap(),
            Some("packages/math".to_string())
        );
        assert_eq!(
            resolve_relative_subdir(Some("packages/geom"), "../../escape").unwrap(),
            Some("escape".to_string())
        );
        assert!(resolve_relative_subdir(Some("packages/geom"), "../../../escape").is_err());
    }

    #[test]
    fn parses_channels_tags_pseudo_versions_and_locked_sources() {
        assert_eq!(parse_channel_epoch("v1"), Some(ApiEpoch::Major(1)));
        assert_eq!(parse_channel_epoch("release/2.x"), Some(ApiEpoch::Major(2)));
        assert_eq!(parse_channel_epoch("v0.3"), Some(ApiEpoch::Zero(3)));
        assert_eq!(parse_channel_epoch("main"), None);

        assert_eq!(
            parse_git_version_tag("v1.2.3", None, None),
            Some("1.2.3".parse().unwrap())
        );
        assert_eq!(
            parse_git_version_tag("packages/geom/v1.2.0", Some("packages/geom"), None),
            Some("1.2.0".parse().unwrap())
        );
        assert_eq!(
            parse_git_version_tag("crates/core/v1.0.0", Some("crates/core"), None),
            Some("1.0.0".parse().unwrap())
        );
        assert_eq!(
            parse_git_version_tag("plugins/core/v2.0.0", Some("crates/core"), None),
            None
        );
        assert_eq!(
            parse_git_version_tag("geom-v1.4.0", Some("packages/geom"), None),
            Some("1.4.0".parse().unwrap())
        );
        assert_eq!(
            parse_git_version_tag("custom/v2.0.0", None, Some("custom/")),
            Some("2.0.0".parse().unwrap())
        );
        assert_eq!(parse_git_version_tag("release-1.0", None, None), None);

        let url: GitUrl = "https://github.com/studio/repo.git/".parse().unwrap();
        let oid: GitOid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".parse().unwrap();
        let locked =
            format_locked_git_source_with_channel(&url, Some("packages/geom"), Some("v1"), &oid);
        assert_eq!(
            locked,
            "git+https://github.com/studio/repo?subdir=packages/geom&channel=v1#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        let parsed = parse_locked_git_source(&locked).unwrap();
        assert_eq!(parsed.url, "https://github.com/studio/repo");
        assert_eq!(parsed.subdir.as_deref(), Some("packages/geom"));
        assert_eq!(parsed.channel.as_deref(), Some("v1"));
        assert_eq!(parsed.commit, oid);
        assert_eq!(
            canonical_source_origin(&locked),
            "git+https://github.com/studio/repo?subdir=packages/geom"
        );

        let base_ver: Version = "1.2.0".parse().unwrap();
        let base_oid: GitOid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".parse().unwrap();
        let pseudo =
            synthesize_pseudo_version(Some((&base_ver, &base_oid)), Some("v1"), &oid, 5000);
        assert_eq!(pseudo.to_string(), "1.2.1-dev.5000.aaaaaaa");
        assert!(pseudo > base_ver);
        assert!(pseudo < "1.2.1".parse().unwrap());
    }
}
