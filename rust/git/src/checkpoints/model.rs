//! What checkpoints are made of (apps/server/src/git/checkpoints/model.ts; docs/plan/06-server.md, Git; inventory 04,
//! sections 2.9 and 3.3): the limits, the refs, and the errors the service adds. The row is
//! `huntaway_store::rows::checkpoint::CheckpointRow`.

use huntaway_protocol::errors::{ConflictReason, RpcError};

use crate::board::TaskNotFound;

/// Checkpoints a task keeps; the oldest go first.
pub const MAX_CHECKPOINTS: i64 = 200;
/// Untracked files bigger than this are left out of checkpoints.
pub const MAX_UNTRACKED_FILE: u64 = 50 * 1024 * 1024;
/// With more untracked files than this (a folder that should be ignored, say), no checkpoint is taken.
pub const MAX_UNTRACKED: usize = 20_000;
/// Commits a turn can bring in before its changes are shown without leaving any out.
pub const MAX_COMMITS: usize = 5000;
/// Past this a diff isn't sent.
pub const MAX_DIFF: usize = 4 * 1024 * 1024;

/// `refs/huntaway/checkpoints/<task>/`: where a task's checkpoints are kept, the same refs as the TypeScript's.
pub fn ref_prefix(task: &str) -> String {
    format!("refs/huntaway/checkpoints/{task}/")
}

pub fn ref_name(task: &str, n: i64) -> String {
    format!("{}{n}", ref_prefix(task))
}

/// A snapshot of a worktree's files: the commit, its tree and the HEAD it was taken on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    pub sha: String,
    pub tree: String,
    pub head: Option<String>,
}

/// Why a checkpoint call failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CheckpointError {
    #[error(transparent)]
    TaskNotFound(#[from] TaskNotFound),
    /// Taking or reading a checkpoint failed: a git command, the file system, or the worktree's state
    /// (`CheckpointFailed`).
    #[error("{0}")]
    Failed(String),
    /// A rewind (or a diff) the task's state refuses: `reason` is what the client keys on (`RewindRefused`).
    #[error("{detail}")]
    Refused {
        reason: ConflictReason,
        detail: String,
    },
    /// A request that names what the task doesn't have to rewind or show (`CheckpointInvalid`).
    #[error("{field}: {reason}")]
    Invalid { field: String, reason: String },
    /// No such checkpoint (`CheckpointNotFound`).
    #[error("checkpoint {0} not found")]
    NotFound(i64),
}

impl CheckpointError {
    pub fn failed(reason: impl Into<String>) -> CheckpointError {
        CheckpointError::Failed(reason.into())
    }

    pub fn refused(reason: ConflictReason, detail: impl Into<String>) -> CheckpointError {
        CheckpointError::Refused {
            reason,
            detail: detail.into(),
        }
    }

    pub fn invalid(field: &str, reason: impl Into<String>) -> CheckpointError {
        CheckpointError::Invalid {
            field: field.to_owned(),
            reason: reason.into(),
        }
    }

    /// The error on the wire (rpc/checkpoints.ts).
    pub fn to_rpc(&self) -> RpcError {
        match self {
            CheckpointError::TaskNotFound(e) => RpcError::not_found("task", e.id.clone()),
            CheckpointError::Failed(reason) => RpcError::Unavailable {
                what: "git".into(),
                reason: reason.clone(),
            },
            CheckpointError::Refused { reason, detail } => RpcError::Conflict {
                reason: *reason,
                detail: detail.clone(),
            },
            CheckpointError::Invalid { field, reason } => RpcError::invalid(field, reason.clone()),
            CheckpointError::NotFound(n) => RpcError::not_found("checkpoint", n.to_string()),
        }
    }
}
