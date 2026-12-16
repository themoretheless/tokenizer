//! Public interface snapshots (`ApiSnapshot`), `api_hash`, private-dependency leak checks,
//! and Machine-Checked SemVer verification for Rush packages.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::core::{ApiEpoch, CapabilitySet, PackageId, Version};
use crate::hash::{ContentHash, Sha256};

/// Unique nominal identity of a user-defined `struct` or `enum` across packages and epochs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NominalTypeId {
    /// Owning package identifier.
    pub package: PackageId,
    /// Compatibility epoch of the owning package.
    pub epoch: ApiEpoch,
    /// Relative module path inside the owning package (e.g. `"src/lib.r"`).
    pub module: String,
    /// Type name within the module.
    pub name: String,
}

impl fmt::Display for NominalTypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}@{}:{}:{}",
            self.package, self.epoch, self.module, self.name
        )
    }
}

/// Type reference appearing in exported Rush signatures and data definitions.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeRef {
    /// `number` / `f64`
    Number,
    /// `int` / `i64`
    Int,
    /// `str` / `string`
    Str,
    /// `bool`
    Bool,
    /// `null`
    Null,
    /// `angle`
    Angle,
    /// `vec2`
    Vec2,
    /// `vec3`
    Vec3,
    /// `vec4`
    Vec4,
    /// `mat4`
    Mat4,
    /// `quat`
    Quat,
    /// `polygon`
    Polygon,
    /// `mesh`
    Mesh,
    /// `sequence`
    Sequence,
    /// `list[T]`
    List(Box<TypeRef>),
    /// `tuple[T1, ..., Tn]`
    Tuple(Vec<TypeRef>),
    /// `Option[T]`
    Option(Box<TypeRef>),
    /// `Result[T, E]`
    Result(Box<TypeRef>, Box<TypeRef>),
    /// `Fn[tuple[P1, ...], R]`
    Fn {
        /// Parameter types.
        params: Vec<TypeRef>,
        /// Return type.
        ret: Box<TypeRef>,
    },
    /// Nominal `struct` or `enum` type.
    Nominal(NominalTypeId),
}

impl TypeRef {
    /// Collects all `(PackageId, ApiEpoch)` references inside this type expression.
    pub fn collect_referenced_packages(&self, out: &mut BTreeSet<(PackageId, ApiEpoch)>) {
        match self {
            Self::List(inner) | Self::Option(inner) => inner.collect_referenced_packages(out),
            Self::Result(ok, err) => {
                ok.collect_referenced_packages(out);
                err.collect_referenced_packages(out);
            }
            Self::Tuple(elems) => {
                for elem in elems {
                    elem.collect_referenced_packages(out);
                }
            }
            Self::Fn { params, ret } => {
                for p in params {
                    p.collect_referenced_packages(out);
                }
                ret.collect_referenced_packages(out);
            }
            Self::Nominal(id) => {
                out.insert((id.package.clone(), id.epoch));
            }
            Self::Number
            | Self::Int
            | Self::Str
            | Self::Bool
            | Self::Null
            | Self::Angle
            | Self::Vec2
            | Self::Vec3
            | Self::Vec4
            | Self::Mat4
            | Self::Quat
            | Self::Polygon
            | Self::Mesh
            | Self::Sequence => {}
        }
    }

    fn encode_canonical(&self, out: &mut Vec<u8>) {
        match self {
            Self::Number => out.push(0x01),
            Self::Int => out.push(0x02),
            Self::Str => out.push(0x03),
            Self::Bool => out.push(0x04),
            Self::Null => out.push(0x05),
            Self::Angle => out.push(0x06),
            Self::Vec2 => out.push(0x07),
            Self::Vec3 => out.push(0x08),
            Self::Vec4 => out.push(0x09),
            Self::Mat4 => out.push(0x0a),
            Self::Quat => out.push(0x0b),
            Self::Polygon => out.push(0x0c),
            Self::Mesh => out.push(0x0d),
            Self::Sequence => out.push(0x0e),
            Self::List(inner) => {
                out.push(0x10);
                inner.encode_canonical(out);
            }
            Self::Tuple(items) => {
                out.push(0x11);
                encode_u64(items.len() as u64, out);
                for item in items {
                    item.encode_canonical(out);
                }
            }
            Self::Option(inner) => {
                out.push(0x12);
                inner.encode_canonical(out);
            }
            Self::Result(ok, err) => {
                out.push(0x13);
                ok.encode_canonical(out);
                err.encode_canonical(out);
            }
            Self::Fn { params, ret } => {
                out.push(0x14);
                encode_u64(params.len() as u64, out);
                for p in params {
                    p.encode_canonical(out);
                }
                ret.encode_canonical(out);
            }
            Self::Nominal(id) => {
                out.push(0x15);
                encode_str(&id.package.to_string(), out);
                encode_epoch(id.epoch, out);
                encode_str(&id.module, out);
                encode_str(&id.name, out);
            }
        }
    }
}

/// Function parameter descriptor in an [`ApiSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamSpec {
    /// Parameter name (used for diagnostic clarity; callers pass positional args).
    pub name: String,
    /// Annotated parameter type.
    pub ty: TypeRef,
    /// Whether this trailing parameter has a default expression.
    pub has_default: bool,
}

/// Struct field descriptor in an [`ApiSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldSpec {
    /// Field type.
    pub ty: TypeRef,
    /// Whether this field has a default value (safe for `import_state` and constructors).
    pub has_default: bool,
}

/// Exported item inside a package's public interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportedItem {
    /// Exported `fn` or `async fn`.
    Function {
        /// Ordered parameter list.
        params: Vec<ParamSpec>,
        /// Annotated return type.
        ret: TypeRef,
        /// `true` if declared `async fn`.
        is_async: bool,
        /// `true` if safe inside `try { ... }` and `call_transactional`.
        is_transactional: bool,
    },
    /// Exported `struct` definition.
    Struct {
        /// Named fields in canonical order.
        fields: BTreeMap<String, FieldSpec>,
        /// Canonical `where` invariant expressions.
        invariants: Vec<String>,
    },
    /// Exported `enum` definition.
    Enum {
        /// Variant names mapped to payload field types.
        variants: BTreeMap<String, Vec<TypeRef>>,
    },
    /// Exported module-level constant.
    Const {
        /// Constant type.
        ty: TypeRef,
    },
}

impl ExportedItem {
    fn collect_referenced_packages(&self, out: &mut BTreeSet<(PackageId, ApiEpoch)>) {
        match self {
            Self::Function { params, ret, .. } => {
                for p in params {
                    p.ty.collect_referenced_packages(out);
                }
                ret.collect_referenced_packages(out);
            }
            Self::Struct { fields, .. } => {
                for field in fields.values() {
                    field.ty.collect_referenced_packages(out);
                }
            }
            Self::Enum { variants } => {
                for payloads in variants.values() {
                    for ty in payloads {
                        ty.collect_referenced_packages(out);
                    }
                }
            }
            Self::Const { ty } => ty.collect_referenced_packages(out),
        }
    }

    fn encode_canonical(&self, out: &mut Vec<u8>) {
        match self {
            Self::Function {
                params,
                ret,
                is_async,
                is_transactional,
            } => {
                out.push(0x01);
                out.push(u8::from(*is_async));
                out.push(u8::from(*is_transactional));
                encode_u64(params.len() as u64, out);
                for p in params {
                    encode_str(&p.name, out);
                    p.ty.encode_canonical(out);
                    out.push(u8::from(p.has_default));
                }
                ret.encode_canonical(out);
            }
            Self::Struct { fields, invariants } => {
                out.push(0x02);
                encode_u64(fields.len() as u64, out);
                for (name, spec) in fields {
                    encode_str(name, out);
                    spec.ty.encode_canonical(out);
                    out.push(u8::from(spec.has_default));
                }
                encode_u64(invariants.len() as u64, out);
                for inv in invariants {
                    encode_str(inv, out);
                }
            }
            Self::Enum { variants } => {
                out.push(0x03);
                encode_u64(variants.len() as u64, out);
                for (name, payloads) in variants {
                    encode_str(name, out);
                    encode_u64(payloads.len() as u64, out);
                    for ty in payloads {
                        ty.encode_canonical(out);
                    }
                }
            }
            Self::Const { ty } => {
                out.push(0x04);
                ty.encode_canonical(out);
            }
        }
    }
}

/// Complete machine-checkable public interface snapshot of a package release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiSnapshot {
    /// Package identifier.
    pub package: PackageId,
    /// `StateValue` hot-reload schema epoch.
    pub state_epoch: u32,
    /// Package-level transactional contract guarantee.
    pub transactional: bool,
    /// Required host capabilities.
    pub capabilities: CapabilitySet,
    /// Declared `public_dependencies` and their compatibility epochs.
    pub public_deps: BTreeMap<PackageId, ApiEpoch>,
    /// Exported items keyed by canonical exported symbol path.
    pub exports: BTreeMap<String, ExportedItem>,
}

impl ApiSnapshot {
    /// Computes the canonical SHA-256 digest of this public API snapshot for early-cutoff caching.
    pub fn api_hash(&self) -> ContentHash {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"rush-pkg-api-v1\0");
        encode_str(&self.package.to_string(), &mut buf);
        buf.extend_from_slice(&self.state_epoch.to_le_bytes());
        buf.push(u8::from(self.transactional));

        encode_u64(self.capabilities.len() as u64, &mut buf);
        for cap in self.capabilities.iter() {
            encode_str(cap.as_str(), &mut buf);
        }

        encode_u64(self.public_deps.len() as u64, &mut buf);
        for (dep, epoch) in &self.public_deps {
            encode_str(&dep.to_string(), &mut buf);
            encode_epoch(*epoch, &mut buf);
        }

        encode_u64(self.exports.len() as u64, &mut buf);
        for (name, item) in &self.exports {
            encode_str(name, &mut buf);
            item.encode_canonical(&mut buf);
        }

        ContentHash::from_bytes(Sha256::digest(&buf))
    }
}

fn encode_u64(n: u64, out: &mut Vec<u8>) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn encode_str(s: &str, out: &mut Vec<u8>) {
    encode_u64(s.len() as u64, out);
    out.extend_from_slice(s.as_bytes());
}

fn encode_epoch(epoch: ApiEpoch, out: &mut Vec<u8>) {
    match epoch {
        ApiEpoch::Zero(minor) => {
            out.push(0);
            encode_u64(minor, out);
        }
        ApiEpoch::Major(major) => {
            out.push(1);
            encode_u64(major, out);
        }
    }
}

/// Error reported when a private dependency's nominal type leaks into an exported API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiLeakError {
    /// Exported symbol where the leak occurred.
    pub export_name: String,
    /// Leaked package identifier.
    pub referenced_package: PackageId,
    /// Referenced compatibility epoch.
    pub referenced_epoch: ApiEpoch,
    /// Human-readable reason.
    pub reason: String,
}

impl fmt::Display for ApiLeakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "leaked-private-dependency in export '{}': references {}@{}: {}",
            self.export_name, self.referenced_package, self.referenced_epoch, self.reason
        )
    }
}

/// Verifies that every external nominal type reachable from `snapshot.exports`
/// belongs to `snapshot.public_deps` with a matching `ApiEpoch` and never to `private_deps`.
pub fn check_private_dependency_leaks(
    snapshot: &ApiSnapshot,
    private_deps: &BTreeSet<PackageId>,
) -> Vec<ApiLeakError> {
    let mut errors = Vec::new();
    for (export_name, item) in &snapshot.exports {
        let mut refs = BTreeSet::new();
        item.collect_referenced_packages(&mut refs);
        for (pkg, epoch) in refs {
            if pkg == snapshot.package {
                continue;
            }
            if let Some(declared_epoch) = snapshot.public_deps.get(&pkg) {
                if *declared_epoch != epoch {
                    errors.push(ApiLeakError {
                        export_name: export_name.clone(),
                        referenced_package: pkg,
                        referenced_epoch: epoch,
                        reason: format!(
                            "public_dependencies declares epoch {declared_epoch}, but signature uses {epoch}"
                        ),
                    });
                }
            } else if private_deps.contains(&pkg) {
                errors.push(ApiLeakError {
                    export_name: export_name.clone(),
                    referenced_package: pkg,
                    referenced_epoch: epoch,
                    reason:
                        "package is listed only in [dependencies], move it to [public_dependencies]"
                            .to_string(),
                });
            } else {
                errors.push(ApiLeakError {
                    export_name: export_name.clone(),
                    referenced_package: pkg,
                    referenced_epoch: epoch,
                    reason: "external type package is not declared in [public_dependencies]"
                        .to_string(),
                });
            }
        }
    }
    errors
}

/// Required SemVer bump classification computed by [`diff_api`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BumpKind {
    /// Identical public API snapshot.
    None,
    /// Byte-equivalent public API (or purely non-contract change).
    Patch,
    /// Backwards-compatible API addition or capability reduction.
    Minor,
    /// Breaking API, capability escalation, or transactionality regression.
    Major,
}

impl fmt::Display for BumpKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::None => "NONE",
            Self::Patch => "PATCH",
            Self::Minor => "MINOR",
            Self::Major => "MAJOR",
        };
        f.write_str(label)
    }
}

/// Single API difference detected between two snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiChange {
    /// SemVer impact of this change.
    pub severity: BumpKind,
    /// Subject of change (export name, `capabilities`, `public_deps`, `transactional`).
    pub item: String,
    /// Explanation of why this severity is required.
    pub reason: String,
}

/// Full comparison report returned by [`diff_api`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiDiffReport {
    /// Minimum required SemVer bump across all detected changes.
    pub required_bump: BumpKind,
    /// Detailed list of detected differences.
    pub changes: Vec<ApiChange>,
    /// Whether serialized `StateValue` hot-reload compatibility broke (requires `state_epoch` bump).
    pub state_epoch_bump_required: bool,
    /// `api_hash` of the old snapshot.
    pub old_hash: ContentHash,
    /// `api_hash` of the new snapshot.
    pub new_hash: ContentHash,
}

/// Compares two [`ApiSnapshot`]s and computes the required Machine-Checked SemVer bump.
pub fn diff_api(old: &ApiSnapshot, new: &ApiSnapshot) -> ApiDiffReport {
    let old_hash = old.api_hash();
    let new_hash = new.api_hash();
    let mut changes = Vec::new();
    let mut required_bump = BumpKind::Patch;
    let mut state_epoch_bump_required = false;

    let mut record = |severity: BumpKind, item: String, reason: String| {
        if severity > required_bump {
            required_bump = severity;
        }
        changes.push(ApiChange {
            severity,
            item,
            reason,
        });
    };

    if old.transactional && !new.transactional {
        record(
            BumpKind::Major,
            "transactional".to_string(),
            "package ceased to be transactional".to_string(),
        );
    } else if !old.transactional && new.transactional {
        record(
            BumpKind::Minor,
            "transactional".to_string(),
            "package became transactional".to_string(),
        );
    }

    for added_cap in new.capabilities.difference(&old.capabilities).iter() {
        record(
            BumpKind::Major,
            format!("capabilities.{added_cap}"),
            format!("added required capability '{added_cap}' (capability escalation)"),
        );
    }
    for removed_cap in old.capabilities.difference(&new.capabilities).iter() {
        record(
            BumpKind::Minor,
            format!("capabilities.{removed_cap}"),
            format!("removed required capability '{removed_cap}'"),
        );
    }

    for (dep, old_epoch) in &old.public_deps {
        match new.public_deps.get(dep) {
            None => record(
                BumpKind::Major,
                format!("public_dependencies.{dep}"),
                format!("removed public dependency '{dep}@{old_epoch}'"),
            ),
            Some(new_epoch) if new_epoch != old_epoch => record(
                BumpKind::Major,
                format!("public_dependencies.{dep}"),
                format!("changed public dependency epoch from {old_epoch} to {new_epoch}"),
            ),
            Some(_) => {}
        }
    }
    for (dep, new_epoch) in &new.public_deps {
        if !old.public_deps.contains_key(dep) {
            record(
                BumpKind::Minor,
                format!("public_dependencies.{dep}"),
                format!("added public dependency '{dep}@{new_epoch}'"),
            );
        }
    }

    for (name, old_item) in &old.exports {
        match new.exports.get(name) {
            None => {
                if matches!(
                    old_item,
                    ExportedItem::Struct { .. } | ExportedItem::Enum { .. }
                ) {
                    state_epoch_bump_required = true;
                }
                record(
                    BumpKind::Major,
                    name.clone(),
                    "exported symbol was removed".to_string(),
                );
            }
            Some(new_item) => {
                let broke_state = diff_exported_item(name, old_item, new_item, &mut record);
                if broke_state {
                    state_epoch_bump_required = true;
                }
            }
        }
    }

    for name in new.exports.keys() {
        if !old.exports.contains_key(name) {
            record(
                BumpKind::Minor,
                name.clone(),
                "new exported symbol added".to_string(),
            );
        }
    }

    if old.state_epoch != new.state_epoch && changes.is_empty() {
        required_bump = required_bump.max(BumpKind::Minor);
        changes.push(ApiChange {
            severity: BumpKind::Minor,
            item: "state_epoch".to_string(),
            reason: format!(
                "state_epoch bumped from {} to {}",
                old.state_epoch, new.state_epoch
            ),
        });
    }

    if old_hash == new_hash {
        required_bump = BumpKind::Patch;
    }

    ApiDiffReport {
        required_bump,
        changes,
        state_epoch_bump_required,
        old_hash,
        new_hash,
    }
}

fn diff_exported_item(
    name: &str,
    old_item: &ExportedItem,
    new_item: &ExportedItem,
    record: &mut impl FnMut(BumpKind, String, String),
) -> bool {
    match (old_item, new_item) {
        (
            ExportedItem::Function {
                params: old_params,
                ret: old_ret,
                is_async: old_async,
                is_transactional: old_tx,
            },
            ExportedItem::Function {
                params: new_params,
                ret: new_ret,
                is_async: new_async,
                is_transactional: new_tx,
            },
        ) => {
            if old_async != new_async {
                record(
                    BumpKind::Major,
                    name.to_string(),
                    "changed between sync fn and async fn".to_string(),
                );
            }
            if *old_tx && !*new_tx {
                record(
                    BumpKind::Major,
                    name.to_string(),
                    "exported function is no longer transactional".to_string(),
                );
            } else if !*old_tx && *new_tx {
                record(
                    BumpKind::Minor,
                    name.to_string(),
                    "exported function became transactional".to_string(),
                );
            }
            if old_ret != new_ret {
                record(
                    BumpKind::Major,
                    name.to_string(),
                    format!("return type changed from {:?} to {:?}", old_ret, new_ret),
                );
            }
            if new_params.len() < old_params.len() {
                record(
                    BumpKind::Major,
                    name.to_string(),
                    format!(
                        "parameter count decreased from {} to {}",
                        old_params.len(),
                        new_params.len()
                    ),
                );
            }
            for (idx, old_p) in old_params.iter().enumerate() {
                let Some(new_p) = new_params.get(idx) else {
                    break;
                };
                if old_p.ty != new_p.ty {
                    record(
                        BumpKind::Major,
                        format!("{name}.{}", old_p.name),
                        format!(
                            "parameter {} type changed from {:?} to {:?}",
                            idx, old_p.ty, new_p.ty
                        ),
                    );
                }
                if old_p.has_default && !new_p.has_default {
                    record(
                        BumpKind::Major,
                        format!("{name}.{}", old_p.name),
                        "parameter default was removed".to_string(),
                    );
                } else if !old_p.has_default && new_p.has_default {
                    record(
                        BumpKind::Minor,
                        format!("{name}.{}", new_p.name),
                        "parameter gained a default value".to_string(),
                    );
                }
            }
            for new_p in new_params.iter().skip(old_params.len()) {
                if new_p.has_default {
                    record(
                        BumpKind::Minor,
                        format!("{name}.{}", new_p.name),
                        "added trailing optional parameter with default".to_string(),
                    );
                } else {
                    record(
                        BumpKind::Major,
                        format!("{name}.{}", new_p.name),
                        "added required parameter without default".to_string(),
                    );
                }
            }
            false
        }
        (
            ExportedItem::Struct {
                fields: old_fields,
                invariants: old_inv,
            },
            ExportedItem::Struct {
                fields: new_fields,
                invariants: new_inv,
            },
        ) => {
            let mut broke_state = false;
            if old_inv != new_inv {
                broke_state = true;
                record(
                    BumpKind::Major,
                    name.to_string(),
                    "struct `where` invariants changed".to_string(),
                );
            }
            for (field, old_spec) in old_fields {
                match new_fields.get(field) {
                    None => {
                        broke_state = true;
                        record(
                            BumpKind::Major,
                            format!("{name}.{field}"),
                            "struct field removed".to_string(),
                        );
                    }
                    Some(new_spec) => {
                        if old_spec.ty != new_spec.ty {
                            broke_state = true;
                            record(
                                BumpKind::Major,
                                format!("{name}.{field}"),
                                format!(
                                    "field type changed from {:?} to {:?}",
                                    old_spec.ty, new_spec.ty
                                ),
                            );
                        } else if old_spec.has_default && !new_spec.has_default {
                            record(
                                BumpKind::Major,
                                format!("{name}.{field}"),
                                "struct field default removed".to_string(),
                            );
                        } else if !old_spec.has_default && new_spec.has_default {
                            record(
                                BumpKind::Minor,
                                format!("{name}.{field}"),
                                "struct field gained default value".to_string(),
                            );
                        }
                    }
                }
            }
            for (field, new_spec) in new_fields {
                if !old_fields.contains_key(field) {
                    if new_spec.has_default {
                        record(
                            BumpKind::Minor,
                            format!("{name}.{field}"),
                            "added struct field with default value".to_string(),
                        );
                    } else {
                        broke_state = true;
                        record(
                            BumpKind::Major,
                            format!("{name}.{field}"),
                            "added required struct field without default".to_string(),
                        );
                    }
                }
            }
            broke_state
        }
        (ExportedItem::Enum { variants: old_vars }, ExportedItem::Enum { variants: new_vars }) => {
            let mut broke_state = false;
            for (var, old_payload) in old_vars {
                match new_vars.get(var) {
                    None => {
                        broke_state = true;
                        record(
                            BumpKind::Major,
                            format!("{name}.{var}"),
                            "enum variant removed".to_string(),
                        );
                    }
                    Some(new_payload) if new_payload != old_payload => {
                        broke_state = true;
                        record(
                            BumpKind::Major,
                            format!("{name}.{var}"),
                            "enum variant payload types changed".to_string(),
                        );
                    }
                    Some(_) => {}
                }
            }
            for var in new_vars.keys() {
                if !old_vars.contains_key(var) {
                    record(
                        BumpKind::Major,
                        format!("{name}.{var}"),
                        "added enum variant (breaks exhaustive match)".to_string(),
                    );
                }
            }
            broke_state
        }
        (ExportedItem::Const { ty: old_ty }, ExportedItem::Const { ty: new_ty }) => {
            if old_ty != new_ty {
                record(
                    BumpKind::Major,
                    name.to_string(),
                    format!("constant type changed from {:?} to {:?}", old_ty, new_ty),
                );
            }
            false
        }
        _ => {
            record(
                BumpKind::Major,
                name.to_string(),
                "exported symbol changed kind (fn/struct/enum/const)".to_string(),
            );
            matches!(
                old_item,
                ExportedItem::Struct { .. } | ExportedItem::Enum { .. }
            )
        }
    }
}

/// Error returned when a candidate release version violates Machine-Checked SemVer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemverCheckError {
    /// Human-readable reason.
    pub message: String,
}

impl fmt::Display for SemverCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SemverCheckError {}

/// Verifies that `(old_ver -> new_ver)` and `(old_state_epoch -> new_state_epoch)`
/// satisfy the requirements computed by [`diff_api`].
pub fn verify_version_bump(
    old_ver: &Version,
    new_ver: &Version,
    old_state_epoch: u32,
    new_state_epoch: u32,
    report: &ApiDiffReport,
) -> Result<(), SemverCheckError> {
    if new_ver <= old_ver {
        return Err(SemverCheckError {
            message: format!("new version {new_ver} must be strictly greater than {old_ver}"),
        });
    }
    if report.state_epoch_bump_required && new_state_epoch <= old_state_epoch {
        return Err(SemverCheckError {
            message: format!(
                "state_epoch must increase above {old_state_epoch} because exported struct/enum layout broke hot-reload compatibility"
            ),
        });
    }

    match report.required_bump {
        BumpKind::None | BumpKind::Patch => Ok(()),
        BumpKind::Minor => {
            if old_ver.major == 0
                || new_ver.api_epoch() > old_ver.api_epoch()
                || new_ver.minor > old_ver.minor
            {
                Ok(())
            } else {
                Err(SemverCheckError {
                    message: format!(
                        "API diff requires at least MINOR bump from {old_ver}, but {new_ver} only bumped PATCH"
                    ),
                })
            }
        }
        BumpKind::Major => {
            if new_ver.api_epoch() > old_ver.api_epoch() {
                Ok(())
            } else {
                Err(SemverCheckError {
                    message: format!(
                        "API diff requires an ApiEpoch (MAJOR) bump from {old_ver} (epoch {}), got {new_ver} (epoch {})",
                        old_ver.api_epoch(),
                        new_ver.api_epoch()
                    ),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_snapshot() -> ApiSnapshot {
        let pkg: PackageId = "@std/geom".parse().unwrap();
        let mut exports = BTreeMap::new();
        exports.insert(
            "scale".to_string(),
            ExportedItem::Function {
                params: vec![
                    ParamSpec {
                        name: "v".to_string(),
                        ty: TypeRef::Vec3,
                        has_default: false,
                    },
                    ParamSpec {
                        name: "k".to_string(),
                        ty: TypeRef::Number,
                        has_default: false,
                    },
                ],
                ret: TypeRef::Vec3,
                is_async: false,
                is_transactional: true,
            },
        );
        exports.insert(
            "Shape".to_string(),
            ExportedItem::Enum {
                variants: BTreeMap::from([
                    ("Circle".to_string(), vec![TypeRef::Number]),
                    ("Box".to_string(), vec![TypeRef::Vec2]),
                ]),
            },
        );
        ApiSnapshot {
            package: pkg,
            state_epoch: 1,
            transactional: true,
            capabilities: CapabilitySet::new(),
            public_deps: BTreeMap::new(),
            exports,
        }
    }

    #[test]
    fn identical_snapshot_needs_only_patch_and_keeps_api_hash() {
        let old = base_snapshot();
        let new = base_snapshot();
        let report = diff_api(&old, &new);
        assert_eq!(report.required_bump, BumpKind::Patch);
        assert_eq!(report.old_hash, report.new_hash);
        assert!(
            verify_version_bump(
                &"1.2.0".parse().unwrap(),
                &"1.2.1".parse().unwrap(),
                1,
                1,
                &report
            )
            .is_ok()
        );
    }

    #[test]
    fn trailing_default_param_and_new_export_require_minor() {
        let old = base_snapshot();
        let mut new = base_snapshot();
        if let Some(ExportedItem::Function { params, .. }) = new.exports.get_mut("scale") {
            params.push(ParamSpec {
                name: "bias".to_string(),
                ty: TypeRef::Number,
                has_default: true,
            });
        }
        let report = diff_api(&old, &new);
        assert_eq!(report.required_bump, BumpKind::Minor);
        assert_ne!(report.old_hash, report.new_hash);
        assert!(
            verify_version_bump(
                &"1.2.0".parse().unwrap(),
                &"1.2.1".parse().unwrap(),
                1,
                1,
                &report
            )
            .is_err()
        );
        assert!(
            verify_version_bump(
                &"1.2.0".parse().unwrap(),
                &"1.3.0".parse().unwrap(),
                1,
                1,
                &report
            )
            .is_ok()
        );
    }

    #[test]
    fn capability_escalation_and_enum_variant_addition_require_major() {
        let old = base_snapshot();
        let mut new = base_snapshot();
        new.capabilities.insert("host:net.http".parse().unwrap());
        let report = diff_api(&old, &new);
        assert_eq!(report.required_bump, BumpKind::Major);
        assert!(
            verify_version_bump(
                &"1.2.0".parse().unwrap(),
                &"1.3.0".parse().unwrap(),
                1,
                1,
                &report
            )
            .is_err()
        );
        assert!(
            verify_version_bump(
                &"1.2.0".parse().unwrap(),
                &"2.0.0".parse().unwrap(),
                1,
                1,
                &report
            )
            .is_ok()
        );

        let mut enum_new = base_snapshot();
        if let Some(ExportedItem::Enum { variants }) = enum_new.exports.get_mut("Shape") {
            variants.insert("Polygon".to_string(), vec![TypeRef::Polygon]);
        }
        let enum_report = diff_api(&old, &enum_new);
        assert_eq!(enum_report.required_bump, BumpKind::Major);
    }

    #[test]
    fn private_dependency_leak_is_detected() {
        let mut snap = base_snapshot();
        let private_pkg: PackageId = "@std/noise".parse().unwrap();
        snap.exports.insert(
            "make_field".to_string(),
            ExportedItem::Function {
                params: vec![],
                ret: TypeRef::Nominal(NominalTypeId {
                    package: private_pkg.clone(),
                    epoch: ApiEpoch::Major(1),
                    module: "src/lib.r".to_string(),
                    name: "NoiseSeed".to_string(),
                }),
                is_async: false,
                is_transactional: true,
            },
        );
        let private_deps = BTreeSet::from([private_pkg]);
        let leaks = check_private_dependency_leaks(&snap, &private_deps);
        assert_eq!(leaks.len(), 1);
        assert!(leaks[0].to_string().contains("leaked-private-dependency"));
    }
}
