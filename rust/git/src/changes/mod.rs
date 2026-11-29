//! The Changes and Code tabs' shared parts: what they read of git's output ([`parse`]), their errors
//! ([`ChangesError`], the TypeScript's `ChangesRefused`, `ChangesInvalid`, `TaskNotFound` and `GitFailed`), and the
//! JavaScript string rules their answers keep (lengths and slices in UTF-16 code units, `trim`'s whitespace).

pub mod parse;

use huntaway_protocol::errors::{ConflictReason, RpcError};

use crate::board::TaskNotFound;
use crate::git::GitFailed;

/// Why a Changes or Code tab call failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ChangesError {
    #[error(transparent)]
    TaskNotFound(#[from] TaskNotFound),
    /// Git refused (its own message, the old 409), the action would act on the whole repository, or the stashes
    /// changed (`ChangesRefused`).
    #[error("{detail}")]
    Refused {
        reason: ConflictReason,
        detail: String,
    },
    /// A request that is wrong (the old 400): a path outside the repository or the project's folder, a revision that
    /// isn't a hash (`ChangesInvalid`).
    #[error("{field}: {reason}")]
    Invalid { field: String, reason: String },
    #[error(transparent)]
    GitFailed(#[from] GitFailed),
}

impl ChangesError {
    pub fn invalid(field: &str, reason: impl Into<String>) -> ChangesError {
        ChangesError::Invalid {
            field: field.to_owned(),
            reason: reason.into(),
        }
    }

    pub fn refused(reason: ConflictReason, detail: impl Into<String>) -> ChangesError {
        ChangesError::Refused {
            reason,
            detail: detail.into(),
        }
    }

    /// The error on the wire (rpc/git.ts `changes`): git's refusal the old 409, a wrong request the old 400.
    pub fn to_rpc(&self) -> RpcError {
        match self {
            ChangesError::TaskNotFound(e) => RpcError::not_found("task", e.id.clone()),
            ChangesError::Refused { reason, detail } => RpcError::Conflict {
                reason: *reason,
                detail: detail.clone(),
            },
            ChangesError::Invalid { field, reason } => RpcError::invalid(field, reason.clone()),
            ChangesError::GitFailed(e) => RpcError::Unavailable {
                what: "git".into(),
                reason: e.reason.clone(),
            },
        }
    }
}

/// JavaScript's whitespace (`String.prototype.trim`'s): its WhiteSpace and LineTerminator characters.
pub fn js_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `s.trim()` as JavaScript trims.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(js_ws)
}

/// A string's `length` in JavaScript: its UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `s.slice(from, to)` in UTF-16 code units, as JavaScript slices (a cut surrogate pair becomes U+FFFD, where
/// JavaScript would keep the lone half).
pub fn utf16_slice(s: &str, from: usize, to: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    let to = to.min(units.len());
    let from = from.min(to);
    String::from_utf16_lossy(&units[from..to])
}

/// A byte offset in `s` as UTF-16 code units.
pub fn utf16_offset(s: &str, byte: usize) -> usize {
    utf16_len(&s[..byte])
}
