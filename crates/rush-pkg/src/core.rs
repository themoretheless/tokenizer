//! Core package identity, SemVer, API epochs, version requirements, and capabilities.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

/// Error returned when parsing core package identifiers, versions, requirements, or capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreParseError {
    /// Human-readable parse error explanation.
    pub message: String,
}

impl CoreParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CoreParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CoreParseError {}

/// Scoped package identifier `@scope/name`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId {
    scope: String,
    name: String,
}

impl PackageId {
    /// Parses and validates a scoped package identifier (`@scope/name`).
    pub fn parse(raw: &str) -> Result<Self, CoreParseError> {
        raw.parse()
    }

    /// Returns the package scope without `@`.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Returns the package name without scope.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the default Rush import alias (replacing `-` with `_`).
    pub fn default_alias(&self) -> String {
        self.name.replace('-', "_")
    }
}

impl fmt::Debug for PackageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PackageId(@{}/{})", self.scope, self.name)
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@{}/{}", self.scope, self.name)
    }
}

impl FromStr for PackageId {
    type Err = CoreParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let rest = s.strip_prefix('@').ok_or_else(|| {
            CoreParseError::new(format!("package id '{s}' must start with '@scope/'"))
        })?;
        let (scope, name) = rest.split_once('/').ok_or_else(|| {
            CoreParseError::new(format!("package id '{s}' must have form '@scope/name'"))
        })?;
        if name.contains('/') {
            return Err(CoreParseError::new(format!(
                "package id '{s}' cannot contain more than one '/'"
            )));
        }
        validate_ident_segment(scope, "scope", s)?;
        validate_ident_segment(name, "name", s)?;
        Ok(Self {
            scope: scope.to_string(),
            name: name.to_string(),
        })
    }
}

fn validate_ident_segment(seg: &str, role: &str, full: &str) -> Result<(), CoreParseError> {
    if seg.is_empty() {
        return Err(CoreParseError::new(format!(
            "package id '{full}' has empty {role}"
        )));
    }
    let bytes = seg.as_bytes();
    if !bytes[0].is_ascii_lowercase() {
        return Err(CoreParseError::new(format!(
            "package {role} '{seg}' in '{full}' must start with [a-z]"
        )));
    }
    if seg.ends_with('-') || seg.contains("--") {
        return Err(CoreParseError::new(format!(
            "package {role} '{seg}' in '{full}' cannot end with '-' or contain '--'"
        )));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return Err(CoreParseError::new(format!(
            "package {role} '{seg}' in '{full}' may only contain [a-z0-9-]"
        )));
    }
    Ok(())
}

/// SemVer pre-release tag (`alpha.1`, `rc.2`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreRelease {
    identifiers: Vec<PreId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PreId {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNum(_)) => Ordering::Less,
            (Self::AlphaNum(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNum(a), Self::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PreRelease {
    fn cmp(&self, other: &Self) -> Ordering {
        for (a, b) in self.identifiers.iter().zip(other.identifiers.iter()) {
            let ord = a.cmp(b);
            if ord != Ordering::Equal {
                return ord;
            }
        }
        self.identifiers.len().cmp(&other.identifiers.len())
    }
}

impl PartialOrd for PreRelease {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PreRelease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (idx, id) in self.identifiers.iter().enumerate() {
            if idx > 0 {
                f.write_str(".")?;
            }
            match id {
                PreId::Numeric(n) => write!(f, "{n}")?,
                PreId::AlphaNum(s) => f.write_str(s)?,
            }
        }
        Ok(())
    }
}

impl FromStr for PreRelease {
    type Err = CoreParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(CoreParseError::new("empty prerelease identifier"));
        }
        let mut identifiers = Vec::new();
        for part in s.split('.') {
            if part.is_empty() {
                return Err(CoreParseError::new(format!(
                    "empty segment in prerelease '{s}'"
                )));
            }
            if !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(CoreParseError::new(format!(
                    "invalid prerelease character in '{s}'"
                )));
            }
            if part.bytes().all(|b| b.is_ascii_digit()) {
                if part.len() > 1 && part.starts_with('0') {
                    return Err(CoreParseError::new(format!(
                        "leading zero in numeric prerelease segment '{part}'"
                    )));
                }
                let n = part.parse::<u64>().map_err(|_| {
                    CoreParseError::new(format!("prerelease number overflow in '{part}'"))
                })?;
                identifiers.push(PreId::Numeric(n));
            } else {
                identifiers.push(PreId::AlphaNum(part.to_string()));
            }
        }
        Ok(Self { identifiers })
    }
}

/// Compatibility epoch of a package version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiEpoch {
    /// Pre-1.0 epoch (`0.y.z`): each `y` is an isolated incompatible epoch.
    Zero(u64),
    /// Stable epoch (`MAJOR >= 1`).
    Major(u64),
}

impl Ord for ApiEpoch {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Zero(a), Self::Zero(b)) => a.cmp(b),
            (Self::Zero(_), Self::Major(_)) => Ordering::Less,
            (Self::Major(_), Self::Zero(_)) => Ordering::Greater,
            (Self::Major(a), Self::Major(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for ApiEpoch {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for ApiEpoch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero(minor) => write!(f, "0.{minor}"),
            Self::Major(major) => write!(f, "{major}"),
        }
    }
}

/// Semantic version (`MAJOR.MINOR.PATCH[-pre]`). Build metadata (`+...`) is disallowed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    /// Major version component.
    pub major: u64,
    /// Minor version component.
    pub minor: u64,
    /// Patch version component.
    pub patch: u64,
    /// Optional pre-release identifier.
    pub pre: Option<PreRelease>,
}

impl Version {
    /// Constructs a stable or pre-1.0 version without a prerelease tag.
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: None,
        }
    }

    /// Returns `true` when `major >= 1` and there is no prerelease tag.
    pub const fn is_stable(&self) -> bool {
        self.major >= 1 && self.pre.is_none()
    }

    /// Returns `true` if the version has a prerelease tag.
    pub const fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }

    /// Returns the compatibility epoch (`Zero(minor)` for `0.y.z`, `Major(major)` for `>= 1.0.0`).
    pub const fn api_epoch(&self) -> ApiEpoch {
        if self.major == 0 {
            ApiEpoch::Zero(self.minor)
        } else {
            ApiEpoch::Major(self.major)
        }
    }

    /// Returns the next patch version.
    pub const fn bump_patch(&self) -> Self {
        Self::new(self.major, self.minor, self.patch + 1)
    }

    /// Returns the next minor version (`0` patch).
    pub const fn bump_minor(&self) -> Self {
        Self::new(self.major, self.minor + 1, 0)
    }

    /// Returns the next major version (`0` minor, `0` patch).
    pub const fn bump_major(&self) -> Self {
        Self::new(self.major + 1, 0, 0)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl FromStr for Version {
    type Err = CoreParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.contains('+') {
            return Err(CoreParseError::new(format!(
                "build metadata (+...) is not allowed in package version '{s}'"
            )));
        }
        let (core_part, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p.parse::<PreRelease>()?)),
            None => (s, None),
        };
        let parts: Vec<&str> = core_part.split('.').collect();
        if parts.len() != 3 {
            return Err(CoreParseError::new(format!(
                "version '{s}' must have three numeric components MAJOR.MINOR.PATCH"
            )));
        }
        let major = parse_numeric_component(parts[0], s)?;
        let minor = parse_numeric_component(parts[1], s)?;
        let patch = parse_numeric_component(parts[2], s)?;
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

fn parse_numeric_component(part: &str, full: &str) -> Result<u64, CoreParseError> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CoreParseError::new(format!(
            "invalid numeric version component '{part}' in '{full}'"
        )));
    }
    if part.len() > 1 && part.starts_with('0') {
        return Err(CoreParseError::new(format!(
            "leading zero in version component '{part}' of '{full}'"
        )));
    }
    part.parse::<u64>()
        .map_err(|_| CoreParseError::new(format!("version component overflow in '{full}'")))
}

fn parse_shorthand_version(raw: &str) -> Result<Version, CoreParseError> {
    let trimmed = raw.trim();
    if trimmed.contains('+') {
        return Err(CoreParseError::new(format!(
            "build metadata is not allowed in requirement '{raw}'"
        )));
    }
    if !trimmed.contains('-') && trimmed.split('.').count() == 2 {
        let mut parts = trimmed.split('.');
        let major = parse_numeric_component(parts.next().unwrap_or(""), raw)?;
        let minor = parse_numeric_component(parts.next().unwrap_or(""), raw)?;
        return Ok(Version::new(major, minor, 0));
    }
    trimmed.parse()
}

/// Strictly constrained dependency version requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionReq {
    /// Minimum version within a single [`ApiEpoch`], e.g. `"1.4.2"` or `"^1.4.2"`.
    Compatible(Version),
    /// Disjunction of multiple epochs for private dependencies, e.g. `"1.2 | 2.0"`.
    MultiEpoch(Vec<Version>),
    /// Exact pin `=1.4.2` (allowed only in root application manifests).
    Exact(Version),
}

impl VersionReq {
    /// Returns `true` if this requirement pins an exact version (`=`).
    pub const fn is_exact(&self) -> bool {
        matches!(self, Self::Exact(_))
    }

    /// Returns `true` if this requirement spans multiple `ApiEpoch`s (`|`).
    pub const fn is_multi_epoch(&self) -> bool {
        matches!(self, Self::MultiEpoch(_))
    }

    /// Returns all allowed compatibility epochs.
    pub fn epochs(&self) -> Vec<ApiEpoch> {
        match self {
            Self::Compatible(v) | Self::Exact(v) => vec![v.api_epoch()],
            Self::MultiEpoch(vs) => vs.iter().map(Version::api_epoch).collect(),
        }
    }

    /// Returns the minimum version required for the given `epoch`, if compatible.
    pub fn min_for_epoch(&self, epoch: ApiEpoch) -> Option<&Version> {
        match self {
            Self::Compatible(v) | Self::Exact(v) if v.api_epoch() == epoch => Some(v),
            Self::MultiEpoch(vs) => vs.iter().find(|v| v.api_epoch() == epoch),
            _ => None,
        }
    }

    /// Checks whether `version` satisfies this requirement.
    ///
    /// Pre-release candidates only match if the requirement itself specifies a
    /// pre-release on the exact same `major.minor.patch` tuple.
    pub fn matches(&self, version: &Version) -> bool {
        match self {
            Self::Exact(target) => version == target,
            Self::Compatible(min) => matches_epoch_bound(min, version),
            Self::MultiEpoch(mins) => mins.iter().any(|min| matches_epoch_bound(min, version)),
        }
    }
}

fn matches_epoch_bound(min: &Version, candidate: &Version) -> bool {
    if min.api_epoch() != candidate.api_epoch() {
        return false;
    }
    if candidate.is_prerelease() {
        let same_triple = min.major == candidate.major
            && min.minor == candidate.minor
            && min.patch == candidate.patch;
        if !min.is_prerelease() || !same_triple {
            return false;
        }
    }
    candidate >= min
}

impl fmt::Display for VersionReq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compatible(v) => write!(f, "{v}"),
            Self::Exact(v) => write!(f, "={v}"),
            Self::MultiEpoch(vs) => {
                for (idx, v) in vs.iter().enumerate() {
                    if idx > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{v}")?;
                }
                Ok(())
            }
        }
    }
}

impl FromStr for VersionReq {
    type Err = CoreParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(CoreParseError::new("empty version requirement"));
        }
        if trimmed.contains('<') || trimmed.contains(',') || trimmed.contains('*') {
            return Err(CoreParseError::new(format!(
                "unsupported arbitrary range '{s}': only lower bounds within an ApiEpoch, '=x.y.z', or 'a | b' are allowed"
            )));
        }
        if trimmed.contains('|') {
            let mut versions = Vec::new();
            let mut seen_epochs = BTreeSet::new();
            for branch in trimmed.split('|') {
                let branch = branch.trim();
                let cleaned = branch
                    .strip_prefix('^')
                    .or_else(|| branch.strip_prefix(">="))
                    .unwrap_or(branch)
                    .trim();
                if cleaned.starts_with('=') || cleaned.starts_with('>') {
                    return Err(CoreParseError::new(format!(
                        "invalid multi-epoch branch '{branch}' in '{s}'"
                    )));
                }
                let ver = parse_shorthand_version(cleaned)?;
                if !seen_epochs.insert(ver.api_epoch()) {
                    return Err(CoreParseError::new(format!(
                        "duplicate ApiEpoch {} in multi-epoch requirement '{s}'",
                        ver.api_epoch()
                    )));
                }
                versions.push(ver);
            }
            if versions.len() < 2 {
                return Err(CoreParseError::new(format!(
                    "multi-epoch requirement '{s}' needs at least two branches"
                )));
            }
            versions.sort();
            return Ok(Self::MultiEpoch(versions));
        }
        if let Some(exact) = trimmed.strip_prefix('=') {
            return Ok(Self::Exact(parse_shorthand_version(exact)?));
        }
        let compat = trimmed
            .strip_prefix('^')
            .or_else(|| trimmed.strip_prefix(">="))
            .unwrap_or(trimmed);
        if compat.trim_start().starts_with('>') {
            return Err(CoreParseError::new(format!(
                "unsupported operator in '{s}'"
            )));
        }
        Ok(Self::Compatible(parse_shorthand_version(compat)?))
    }
}

/// Host capability identifier such as `host:clock`, `host:scene.read`, or `host:net.http`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Capability(String);

impl Capability {
    /// Returns the canonical string form of this capability.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Capability({})", self.0)
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Capability {
    type Err = CoreParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (ns, rest) = s.split_once(':').ok_or_else(|| {
            CoreParseError::new(format!(
                "capability '{s}' must have form '<namespace>:<name>'"
            ))
        })?;
        validate_ident_segment(ns, "capability namespace", s)?;
        if rest.is_empty() {
            return Err(CoreParseError::new(format!(
                "capability '{s}' has empty name"
            )));
        }
        for part in rest.split('.') {
            if part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
            {
                return Err(CoreParseError::new(format!(
                    "invalid capability segment '{part}' in '{s}'"
                )));
            }
        }
        Ok(Self(s.to_string()))
    }
}

/// Ordered set of required or granted host capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CapabilitySet {
    items: BTreeSet<Capability>,
}

impl CapabilitySet {
    /// Creates an empty capability set.
    pub const fn new() -> Self {
        Self {
            items: BTreeSet::new(),
        }
    }

    /// Returns `true` if no capabilities are present.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns the number of capabilities in the set.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Inserts a capability into the set.
    pub fn insert(&mut self, cap: Capability) -> bool {
        self.items.insert(cap)
    }

    /// Returns `true` if `cap` is contained in this set.
    pub fn contains(&self, cap: &Capability) -> bool {
        self.items.contains(cap)
    }

    /// Returns capabilities present in `self` but absent from `other`.
    pub fn difference(&self, other: &Self) -> Self {
        Self {
            items: self.items.difference(&other.items).cloned().collect(),
        }
    }

    /// Returns the union of `self` and `other`.
    pub fn union(&self, other: &Self) -> Self {
        Self {
            items: self.items.union(&other.items).cloned().collect(),
        }
    }

    /// Returns `true` if every capability in `self` is also in `other`.
    pub fn is_subset(&self, other: &Self) -> bool {
        self.items.is_subset(&other.items)
    }

    /// Iterates over capabilities in deterministic sorted order.
    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.items.iter()
    }
}

impl FromIterator<Capability> for CapabilitySet {
    fn from_iter<T: IntoIterator<Item = Capability>>(iter: T) -> Self {
        Self {
            items: iter.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_id_validation() {
        let id: PackageId = "@studio/camera-rig".parse().expect("valid package id");
        assert_eq!(id.scope(), "studio");
        assert_eq!(id.name(), "camera-rig");
        assert_eq!(id.default_alias(), "camera_rig");

        assert!("math".parse::<PackageId>().is_err());
        assert!("@Std/math".parse::<PackageId>().is_err());
        assert!("@std/a--b".parse::<PackageId>().is_err());
        assert!("@std/a/b".parse::<PackageId>().is_err());
    }

    #[test]
    fn version_ordering_and_epochs() {
        let v01: Version = "0.1.5".parse().unwrap();
        let v02: Version = "0.2.0".parse().unwrap();
        let v1_pre: Version = "1.0.0-alpha.1".parse().unwrap();
        let v1_beta: Version = "1.0.0-alpha.beta".parse().unwrap();
        let v1: Version = "1.0.0".parse().unwrap();

        assert!(v01 < v02);
        assert!(v1_pre < v1_beta);
        assert!(v1_beta < v1);
        assert_eq!(v01.api_epoch(), ApiEpoch::Zero(1));
        assert_eq!(v02.api_epoch(), ApiEpoch::Zero(2));
        assert_eq!(v1.api_epoch(), ApiEpoch::Major(1));
        assert!(!v1_pre.is_stable());
        assert!(v1.is_stable());
        assert!("1.0.0+build1".parse::<Version>().is_err());
    }

    #[test]
    fn version_req_epoch_isolation_and_multi_epoch() {
        let req: VersionReq = "1.4".parse().unwrap();
        assert!(req.matches(&"1.4.0".parse().unwrap()));
        assert!(req.matches(&"1.9.3".parse().unwrap()));
        assert!(!req.matches(&"1.3.9".parse().unwrap()));
        assert!(!req.matches(&"2.0.0".parse().unwrap()));
        assert!(!req.matches(&"1.5.0-alpha.1".parse().unwrap()));

        let zero_req: VersionReq = "^0.2.1".parse().unwrap();
        assert!(zero_req.matches(&"0.2.9".parse().unwrap()));
        assert!(!zero_req.matches(&"0.3.0".parse().unwrap()));

        let multi: VersionReq = "1.2 | 2.0".parse().unwrap();
        assert!(multi.is_multi_epoch());
        assert!(multi.matches(&"1.5.0".parse().unwrap()));
        assert!(multi.matches(&"2.1.0".parse().unwrap()));
        assert!(!multi.matches(&"3.0.0".parse().unwrap()));

        assert!(">=1.2, <1.8".parse::<VersionReq>().is_err());
        assert!("<2.0.0".parse::<VersionReq>().is_err());
    }
}
