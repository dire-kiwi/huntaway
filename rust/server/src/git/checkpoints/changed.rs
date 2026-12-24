//! What a turn changed. Commits that weren't made in this worktree (a merge or rebase brought them in) aren't its work.

use std::collections::{BTreeSet, HashSet};

use super::Checkpoint;
use super::snapshot::{Snap, lossy, ok, ok_with, split_nul};
use crate::contract::types::TurnStats;
use crate::git::run::{Git, Tried};

type Paths = BTreeSet<Vec<u8>>;

const MAX_COMMITS: usize = 5000;

/// Whether a line of the reflog is a commit made here.
fn creates_commit(subject: &str) -> bool {
    let action = subject.split(':').next().unwrap_or_default();
    ["commit", "cherry-pick", "revert"].iter().any(|a| action.starts_with(a))
        || action == "am"
        || ["(pick)", "(reword)", "(edit)", "(squash)", "(fixup)", "(continue)"].iter().any(|a| action.ends_with(a))
        || subject.contains(": Merge made by")
}
async fn made_here(g: Git<'_>) -> Option<HashSet<String>> {
    let said = g.says(&["log", "-g", "-n", "20000", "--format=%H%x1f%gs", "HEAD", "--"]).await?;
    Some(said.lines().filter_map(|l| l.split_once('\x1f')).filter(|(_, s)| creates_commit(s)).map(|(sha, _)| sha.to_owned()).collect())
}

fn paths(out: &[u8]) -> Paths {
    split_nul(out).map(<[u8]>::to_vec).collect()
}
/// The files commits changed, each compared with its first parent.
async fn changed_by(g: Git<'_>, commits: &[&Vec<String>]) -> Tried<Paths> {
    if commits.is_empty() {
        return Ok(Paths::new());
    }
    let list: String = commits.iter().map(|c| format!("{}\n", c[..c.len().min(2)].join(" "))).collect();
    let args = ["diff-tree", "--stdin", "-r", "--root", "--name-only", "-z", "--no-commit-id", "--no-renames"];
    Ok(paths(&ok_with(g, &args, None, list.into_bytes()).await?))
}
pub async fn names(g: Git<'_>, from: &str, to: &str) -> Tried<Paths> {
    Ok(paths(&ok(g, &["diff-tree", "-r", "-z", "--name-only", "--no-renames", from, to]).await?))
}

/// The files that differ between two heads only by commits brought in from elsewhere.
pub async fn brought_in(g: Git<'_>, from: Option<&str>, to: Option<&str>, to_tree: &str) -> Tried<Paths> {
    let (Some(from), Some(to)) = (from, to.filter(|to| Some(*to) != from)) else { return Ok(Paths::new()) };
    let listed = ok(g, &["rev-list", "--parents", &format!("--max-count={}", MAX_COMMITS + 1), to, &format!("^{from}"), "--"]).await?;
    let listed = lossy(&listed);
    let commits: Vec<Vec<String>> = listed.lines().map(|l| l.split_whitespace().map(str::to_owned).collect()).filter(|c: &Vec<_>| !c.is_empty()).collect();
    if commits.is_empty() || commits.len() > MAX_COMMITS {
        return Ok(Paths::new());
    }
    let Some(made) = made_here(g).await else { return Ok(Paths::new()) };
    let (own, other): (Vec<&Vec<String>>, Vec<_>) = commits.iter().partition(|c| made.contains(&c[0]));
    let (merges, plain): (Vec<&Vec<String>>, Vec<_>) = own.into_iter().partition(|c| c.len() > 2);
    if other.is_empty() && merges.is_empty() {
        return Ok(Paths::new());
    }
    let mut touched = changed_by(g, &plain).await?;
    for merge in &merges {
        let by_hand = ok(g, &["show", "--remerge-diff", "--format=", "--name-only", "-z", &merge[0], "--"]).await;
        touched.extend(match by_hand {
            Ok(out) => paths(&out),
            Err(_) => changed_by(g, &[merge]).await?,
        });
    }
    touched.extend(names(g, to, to_tree).await?);
    let brought = changed_by(g, &[other, merges].concat()).await?;
    Ok(brought.difference(&touched).cloned().collect())
}

/// How many files and lines two commits differ by, without some of the files; and which of those were left out.
pub async fn numstat(g: Git<'_>, from: &str, to: &str, excluded: &Paths) -> Tried<(TurnStats, Vec<String>)> {
    let out = ok(g, &["diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", from, to, "--"]).await?;
    let (mut stats, mut left) = (TurnStats::default(), vec![]);
    for entry in split_nul(&out) {
        let [added, removed, path] = entry.splitn(3, |b| *b == b'\t').collect::<Vec<_>>()[..] else { continue };
        if excluded.contains(path) {
            left.push(lossy(path));
            continue;
        }
        let count = |n: &[u8]| lossy(n).parse::<i64>().unwrap_or(0);
        stats.files += 1;
        stats.additions += count(added);
        stats.deletions += count(removed);
    }
    stats.excluded = left.iter().take(200).cloned().collect();
    stats.excluded_count = left.len().try_into().unwrap_or(i64::MAX);
    Ok((stats, left))
}
pub async fn turn_stats(g: Git<'_>, before: &Checkpoint, after: &Snap) -> Tried<TurnStats> {
    let excluded = brought_in(g, before.head.as_deref(), after.head.as_deref(), &after.tree).await?;
    Ok(numstat(g, &before.sha, &after.sha, &excluded).await?.0)
}

/// A path as git quotes it in a diff's header.
fn unquote(s: &str) -> Option<String> {
    let mut rest = s.strip_prefix('"')?.bytes();
    let mut out = vec![];
    loop {
        match rest.next()? {
            b'"' => return Some(lossy(&out)),
            b'\\' => out.push(match rest.next()? {
                b'n' => 10,
                b't' => 9,
                b'r' => 13,
                b'a' => 7,
                b'b' => 8,
                b'f' => 12,
                b'v' => 11,
                d @ b'0'..=b'7' => {
                    let mut value = u32::from(d - b'0');
                    for _ in 0..2 {
                        let d = rest.next().filter(|d| (b'0'..=b'7').contains(d))?;
                        value = value * 8 + u32::from(d - b'0');
                    }
                    (value & 0xff) as u8
                }
                other => other,
            }),
            c => out.push(c),
        }
    }
}
/// The file a `diff --git a/x b/x` line is about: both halves are the same.
fn header_path(line: &str) -> Option<String> {
    let rest = line.strip_prefix("diff --git ")?;
    if rest.starts_with('"') {
        return unquote(rest)?.strip_prefix("a/").map(str::to_owned);
    }
    let half = rest.len().checked_sub(5)? / 2;
    rest.get(2..2 + half).map(str::to_owned)
}
pub fn without_files(patch: &str, excluded: &[String]) -> String {
    let mut keep = true;
    let mut out = String::with_capacity(patch.len());
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            keep = header_path(line.trim_end_matches('\n')).is_none_or(|p| !excluded.contains(&p));
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diffs_header_names_its_file() {
        assert_eq!(header_path("diff --git a/x y b/x y").as_deref(), Some("x y"));
        assert_eq!(header_path(r#"diff --git "a/\303\251\t.txt" "b/\303\251\t.txt""#).as_deref(), Some("é\t.txt"));
        assert_eq!(header_path("diff --git"), None);
        let patch = "diff --git a/a b/a\n+1\ndiff --git a/b b/b\n+2\n";
        assert_eq!(without_files(patch, &["a".into()]), "diff --git a/b b/b\n+2\n");
    }

    #[test]
    fn only_commits_made_here_count_as_a_turns() {
        for made in ["commit: x", "commit (amend): x", "cherry-pick: x", "revert: x", "rebase (pick): x", "merge main: Merge made by the 'ort' strategy."] {
            assert!(creates_commit(made), "{made}");
        }
        for not in ["merge main: Fast-forward", "reset: moving to HEAD~1", "checkout: moving from a to b", "rebase (finish): x"] {
            assert!(!creates_commit(not), "{not}");
        }
    }
}
