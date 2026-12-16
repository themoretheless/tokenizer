//! Decentralized Git-repository package support:
//! - Git tags as the single source of truth for versions (`vX.Y.Z`, `<subdir>/vX.Y.Z`, `<leaf>-vX.Y.Z`, `<prefix>vX.Y.Z`);
//! - Git branches as update channels (`channel = "v1"`, `channel = "main"`) with pseudo-versions
//!   and epoch API-break guards (`verify_channel_update`);
//! - Monorepo auto-discovery (`[workspace] members`, `v<MAJOR>/` folders, intra-repo `path` deps, `RWS1` cache);
//! - Bare mirror caching (`--filter=blob:none`), `RGM1` metadata cache, unsafe tree entry rejection, and force-push tag verification.

mod index;
mod store;
mod types;

pub use index::GitPackageIndex;
pub use store::GitStore;
pub(crate) use store::match_workspace_member;
pub(crate) use types::canonical_source_origin_cow;
pub use types::{
    GitDependencySpec, GitError, GitOid, GitRef, GitUrl, LockedGitSource, canonical_source_origin,
    format_locked_git_source, format_locked_git_source_with_channel, parse_channel_epoch,
    parse_git_version_tag, parse_locked_git_source, resolve_relative_subdir,
    synthesize_pseudo_version, validate_subdir, verify_channel_update,
};
