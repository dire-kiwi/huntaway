//! What a set of tasks across repositories reads of each project's repository (apps/server/src/git/branchNames.ts,
//! HE-117): which repository it is, so two projects on one aren't in a set together, and its branch names, for the
//! set's one name to keep clear of (tasks/sets.ts `freeBranchName`): its local branches and its remote-tracking ones,
//! without their remote's name. The tasks area registers [`read_branches`] as its `RepoBranches` reader.

use crate::board::Reads;
use crate::git::{Git, canonicalize};
use crate::paths::{expand_home, lines};

/// The branch names in `refs` (full ref names, as `git for-each-ref` prints them) of a repository with remotes
/// `remotes`: `refs/heads/<name>`, and `refs/remotes/<remote>/<name>` (the longest remote that fits; its `HEAD` left
/// out). In the order first seen.
pub fn branch_names_of(refs: &[&str], remotes: &[&str]) -> Vec<String> {
    let mut by_length: Vec<&str> = remotes.to_vec();
    // A stable sort, longest first, as `toSorted((a, b) => b.length - a.length)`.
    by_length.sort_by_key(|r| std::cmp::Reverse(r.encode_utf16().count()));
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    };
    for r in refs {
        if let Some(name) = r.strip_prefix("refs/heads/") {
            add(name);
        } else if let Some(rest) = r.strip_prefix("refs/remotes/") {
            let remote = by_length
                .iter()
                .find(|remote| rest.starts_with(&format!("{remote}/")));
            let name = match remote {
                // `rest.slice(rest.indexOf("/") + 1)`: the whole of it when it has no slash.
                None => rest.find('/').map(|i| &rest[i + 1..]).unwrap_or(rest),
                Some(remote) => &rest[remote.len() + 1..],
            };
            if !name.is_empty() && name != "HEAD" && name != rest {
                add(name);
            }
        }
    }
    out
}

/// A project's repository, and its branch names (`RepoBranches`' reading).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBranches {
    /// The repository's common git folder, resolved: the same for its own folder, a worktree of it and a folder
    /// inside it.
    pub repository: String,
    pub branches: Vec<String>,
}

/// The contract's `Invalid` on `also_in`: why a project can't be in the set.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct Invalid {
    pub field: String,
    pub reason: String,
}

/// Reads project `id`'s repository and branch names.
pub async fn read_branches(
    g: &Git,
    reads: &Reads,
    home: &str,
    id: &str,
) -> Result<RepoBranches, Invalid> {
    let invalid = |reason: String| Invalid {
        field: "also_in".into(),
        reason,
    };
    let Some(project) = reads.project(id) else {
        return Err(invalid(format!("project {id} isn't there")));
    };
    let dir = expand_home(&project.repo_path, home);
    let cant = |why: &str| {
        invalid(format!(
            "can't read the branches of {} ({}): {why}",
            project.name, project.repo_path
        ))
    };
    if !g.is_repo(&dir).await {
        return Err(cant("it isn't a git repository"));
    }
    let read = |args: &'static [&'static str]| {
        let dir = dir.clone();
        async move { g.ok(&dir, args).await }
    };
    let refs = read(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ])
    .await
    .map_err(|e| cant(&e.reason))?;
    // The same for the repository's own folder, a worktree of it and a folder inside it.
    let common = read(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .await
        .map_err(|e| cant(&e.reason))?;
    let common = common.trim();
    let remotes = read(&["remote"]).await.map_err(|e| cant(&e.reason))?;
    Ok(RepoBranches {
        repository: canonicalize(common).unwrap_or_else(|| common.to_owned()),
        branches: branch_names_of(&lines(&refs), &lines(&remotes)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // branchNames.test.ts: a repository's branch names are its local and remote branches, without the remote (the
    // longest that fits) and its HEAD.
    #[test]
    fn are_its_local_and_remote_branches() {
        let refs = [
            "refs/heads/main",
            "refs/heads/ia/he-1-x",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            "refs/remotes/origin/ia/he-2-y/z",
            "refs/remotes/my/fork/feature",
            "refs/remotes/gone/old",
            "refs/tags/v1",
        ];
        assert_eq!(
            branch_names_of(&refs, &["origin", "my", "my/fork"]),
            vec!["main", "ia/he-1-x", "ia/he-2-y/z", "feature", "old"]
        );
        assert_eq!(branch_names_of(&[], &[]), Vec::<String>::new());
    }
}
