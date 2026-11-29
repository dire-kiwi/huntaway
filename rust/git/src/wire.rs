//! The git area's values that go on the wire, field for field as packages/contracts/src/rpc/git.ts and
//! rpc/projects.ts have them (their order is the schemas'). They move to `huntaway-protocol` with the RPC groups
//! (R1.3); until then they are here.

use serde::{Deserialize, Serialize};

/// A branch a task can start from: `feature` for a local one, `origin/feature` (`remote`) for one only on a remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
}

/// What removing merged worktrees did with a done task's worktree: removed, or kept and why (`detail`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedWorktreeResult {
    pub task_id: String,
    pub number: i64,
    pub title: String,
    pub removed: bool,
    pub detail: String,
}

/// `optional(NullOr(String))`: absent (None), null (Some(None)) or a value.
mod nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Option<String>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

/// A task's changes against where its work starts (`git.taskDiff`, the old `DiffResult`): `available: false` with
/// `reason` when there is nothing to show; `branch` when the task has no worktree and this is what its branch has.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiffResult {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The folder the changes are in: the task's worktree, or the project's repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The base branch it is compared with.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub base: Option<Option<String>>,
    /// Where its own work starts.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub merge_base: Option<Option<String>>,
    /// `git log --oneline` of its commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<String>,
    /// Cut at 2,000,000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl DiffResult {
    /// Nothing to show, and why.
    pub fn unavailable(reason: impl Into<String>) -> DiffResult {
        DiffResult {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

/// `ok`, `none` or `gone` (`MergeWork`'s `branch` and `worktree`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Ok,
    None,
    Gone,
}

/// HE-51: what a task has to merge, for the board's mark on a task in review (`git.mergeWork`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeWork {
    /// The branch its work goes to (`TaskBase::task_base`), if any.
    pub base: Option<String>,
    /// Its branch: there, none of its own (or no git repository), or gone (deleted, the task still naming it).
    pub branch: Presence,
    /// Its worktree: there, none (not set up, or removed by the board), or gone (ready on the board, its folder
    /// deleted).
    pub worktree: Presence,
    /// The commits on its branch that `base` doesn't have; None when they can't be counted (no branch, no base).
    pub commits: Option<i64>,
    /// The files in its worktree with uncommitted changes, untracked ones too; None with no worktree to look in.
    pub uncommitted: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_read_and_write_as_the_contract_has_them() {
        let none = DiffResult::unavailable("not a git repository");
        assert_eq!(
            serde_json::to_string(&none).unwrap(),
            r#"{"available":false,"reason":"not a git repository"}"#
        );
        let some = DiffResult {
            available: true,
            dir: Some("/r".into()),
            base: Some(None),
            merge_base: Some(Some("abc".into())),
            commits: Some(String::new()),
            stat: Some(String::new()),
            patch: Some(String::new()),
            untracked: Some(vec![]),
            ..Default::default()
        };
        let text = serde_json::to_string(&some).unwrap();
        assert_eq!(
            text,
            r#"{"available":true,"dir":"/r","base":null,"merge_base":"abc","commits":"","stat":"","patch":"","untracked":[]}"#
        );
        assert_eq!(serde_json::from_str::<DiffResult>(&text).unwrap(), some);
        let work = MergeWork {
            base: None,
            branch: Presence::None,
            worktree: Presence::Gone,
            commits: None,
            uncommitted: Some(2),
        };
        assert_eq!(
            serde_json::to_string(&work).unwrap(),
            r#"{"base":null,"branch":"none","worktree":"gone","commits":null,"uncommitted":2}"#
        );
    }
}
