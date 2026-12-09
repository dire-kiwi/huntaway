//! What turns changed (apps/server/src/git/checkpoints/changed.ts): the files between two checkpoints, without those
//! git brought in, and their stats and patches. Paths are bytes (see `tools`).

use std::collections::{BTreeSet, HashSet};

use huntaway_store::rows::checkpoint::{CheckpointRow, TurnStats};

use super::model::{CheckpointError, MAX_COMMITS, Snap};
use super::tools::{Tools, lossy, split_nul};
use crate::paths::lines;

/// What the reflog says about how HEAD got to each commit: whether it was made in this worktree (committed, amended,
/// picked, merged) rather than moved to (a fast-forward, reset or checkout).
pub fn creates_commit(subject: &str) -> bool {
    let action = subject.split(':').next().unwrap_or("");
    action.starts_with("commit")
        || action.starts_with("cherry-pick")
        || action.starts_with("revert")
        || action == "am"
        || [
            "(pick)",
            "(reword)",
            "(edit)",
            "(squash)",
            "(fixup)",
            "(continue)",
        ]
        .iter()
        .any(|a| action.ends_with(a))
        || subject.contains(": Merge made by")
}

/// The commits made in the worktree at `top`, from its HEAD's reflog (None if it has none).
async fn made_here(t: &Tools, top: &str) -> Option<HashSet<String>> {
    let o = t
        .run0(
            top,
            &[
                "log",
                "-g",
                "-n",
                "20000",
                "--format=%H%x1f%gs",
                "HEAD",
                "--",
            ],
        )
        .await
        .ok()?;
    if !o.ok {
        return None;
    }
    let out = crate::git::text(&o.stdout);
    let mut made = HashSet::new();
    for l in lines(&out) {
        let Some((sha, subject)) = l.split_once('\x1f') else {
            continue;
        };
        if creates_commit(subject) {
            made.insert(sha.to_owned());
        }
    }
    (!crate::changes::js_trim(&out).is_empty()).then_some(made)
}

/// A commit and its first parent, from a `rev-list --parents` line.
type Pair = (String, Option<String>);

fn pair(c: &[String]) -> Pair {
    (c.first().cloned().unwrap_or_default(), c.get(1).cloned())
}

/// The paths each commit changed against the parent given with it.
async fn changed_by(
    t: &Tools,
    top: &str,
    pairs: &[Pair],
) -> Result<HashSet<Vec<u8>>, CheckpointError> {
    if pairs.is_empty() {
        return Ok(HashSet::new());
    }
    let input: String = pairs
        .iter()
        .map(|(c, p)| match p {
            Some(p) => format!("{c} {p}\n"),
            None => format!("{c}\n"),
        })
        .collect();
    let o = t
        .ok(
            top,
            &[
                "diff-tree",
                "--stdin",
                "-r",
                "--root",
                "--name-only",
                "-z",
                "--no-commit-id",
                "--no-renames",
            ],
            &vec![],
            Some(input.into_bytes()),
        )
        .await?;
    Ok(split_nul(&o).into_iter().collect())
}

/// The paths that differ between two trees or commits.
pub async fn names(
    t: &Tools,
    top: &str,
    from: &str,
    to: &str,
) -> Result<HashSet<Vec<u8>>, CheckpointError> {
    Ok(split_nul(
        &t.ok0(
            top,
            &[
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--no-renames",
                from,
                to,
            ],
        )
        .await?,
    )
    .into_iter()
    .collect())
}

/// The files git brought in between two checkpoints of the worktree at `top` (from HEAD `from_head` to HEAD `to_head`
/// and the files `to_tree`) that weren't changed in the worktree itself: those changed by commits HEAD moved to rather
/// than made here (a pull, a fast-forward merge, the commits a rebase went onto) and by merges made here, except where
/// a merge's result isn't git's own (conflicts resolved), where a commit made here changed them too, or where they're
/// changed and not committed. Sorted by bytes.
pub async fn brought_in(
    t: &Tools,
    top: &str,
    from_head: Option<&str>,
    to_head: Option<&str>,
    to_tree: &str,
) -> Result<BTreeSet<Vec<u8>>, CheckpointError> {
    let (Some(from_head), Some(to_head)) = (from_head, to_head) else {
        return Ok(BTreeSet::new());
    };
    if from_head == to_head {
        return Ok(BTreeSet::new());
    }
    let max = format!("--max-count={}", MAX_COMMITS + 1);
    let not = format!("^{from_head}");
    let list = t
        .ok0(top, &["rev-list", "--parents", &max, to_head, &not, "--"])
        .await?;
    let commits: Vec<Vec<String>> = lines(&crate::git::text(&list))
        .into_iter()
        .map(|l| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .filter(|c| !c.is_empty())
        .collect();
    if commits.is_empty() || commits.len() > MAX_COMMITS {
        return Ok(BTreeSet::new());
    }
    // Without a reflog it can't tell: nothing is left out.
    let Some(made) = made_here(t, top).await else {
        return Ok(BTreeSet::new());
    };
    let (own, other): (Vec<&Vec<String>>, Vec<&Vec<String>>) =
        commits.iter().partition(|c| made.contains(&c[0]));
    let merges: Vec<&Vec<String>> = own.iter().copied().filter(|c| c.len() > 2).collect();
    if other.is_empty() && merges.is_empty() {
        return Ok(BTreeSet::new());
    }
    let singles: Vec<Pair> = own
        .iter()
        .filter(|c| c.len() <= 2)
        .map(|c| pair(c))
        .collect();
    let mut touched = changed_by(t, top, &singles).await?;
    for m in &merges {
        let o = t
            .run0(
                top,
                &[
                    "show",
                    "--remerge-diff",
                    "--format=",
                    "--name-only",
                    "-z",
                    &m[0],
                    "--",
                ],
            )
            .await
            .ok();
        match o {
            Some(o) if o.ok => touched.extend(split_nul(&o.stdout)),
            // A git from before remerge diffs (2.36): all of the merge counts as the turn's.
            _ => touched.extend(changed_by(t, top, &[pair(m)]).await?),
        }
    }
    touched.extend(names(t, top, to_head, to_tree).await?);
    let brought_pairs: Vec<Pair> = other.iter().chain(merges.iter()).map(|c| pair(c)).collect();
    let brought = changed_by(t, top, &brought_pairs).await?;
    Ok(brought
        .into_iter()
        .filter(|p| !touched.contains(p))
        .collect())
}

/// `git diff --numstat` from `from` to `to` (commits), without `excluded`.
pub struct Numstat {
    pub files: i64,
    pub additions: i64,
    pub deletions: i64,
    /// The paths left out, as text, in git's order.
    pub left_out: Vec<String>,
}

fn count(s: &[u8]) -> i64 {
    let d = s.strip_prefix(b"+").unwrap_or(s);
    if d.is_empty() || !d.iter().all(u8::is_ascii_digit) {
        return 0;
    }
    std::str::from_utf8(d)
        .ok()
        .and_then(|d| d.parse::<f64>().ok())
        .map(|n| n as i64)
        .unwrap_or(0)
}

pub async fn numstat(
    t: &Tools,
    top: &str,
    from: &str,
    to: &str,
    excluded: &BTreeSet<Vec<u8>>,
) -> Result<Numstat, CheckpointError> {
    let o = t
        .ok0(
            top,
            &[
                "diff",
                "--numstat",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                from,
                to,
                "--",
            ],
        )
        .await?;
    let mut s = Numstat {
        files: 0,
        additions: 0,
        deletions: 0,
        left_out: vec![],
    };
    for entry in o.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let mut parts = entry.splitn(3, |&b| b == b'\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if excluded.contains(path) {
            s.left_out.push(lossy(path));
            continue;
        }
        s.files += 1;
        s.additions += count(a);
        s.deletions += count(d);
    }
    Ok(s)
}

/// What a turn changed, from checkpoint `before` to `after`.
pub async fn turn_stats(
    t: &Tools,
    top: &str,
    before: &CheckpointRow,
    after: &Snap,
) -> Result<TurnStats, CheckpointError> {
    let excluded = brought_in(
        t,
        top,
        before.head.as_deref(),
        after.head.as_deref(),
        &after.tree,
    )
    .await?;
    let s = numstat(t, top, &before.sha, &after.sha, &excluded).await?;
    Ok(TurnStats {
        files: s.files,
        additions: s.additions,
        deletions: s.deletions,
        excluded: s.left_out.iter().take(200).cloned().collect(),
        excluded_count: s.left_out.len() as i64,
    })
}

/// A C-quoted path from a diff header (`"a/x\ty"`), unquoted: the path, or None.
fn unquote(s: &str) -> Option<String> {
    let rest = s.strip_prefix('"')?;
    let mut out: Vec<u8> = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Some(String::from_utf8_lossy(&out).into_owned());
        }
        if c != '\\' {
            let mut buf = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        let e = chars.next()?;
        let simple = match e {
            'n' => Some(10),
            't' => Some(9),
            'r' => Some(13),
            'a' => Some(7),
            'b' => Some(8),
            'f' => Some(12),
            'v' => Some(11),
            _ => None,
        };
        if let Some(b) = simple {
            out.push(b);
        } else if ('0'..='7').contains(&e) {
            let mut v = e as u32 - '0' as u32;
            for _ in 0..2 {
                let d = *chars.peek()?;
                if !('0'..='7').contains(&d) {
                    return None;
                }
                chars.next();
                v = v * 8 + (d as u32 - '0' as u32);
            }
            out.push((v & 0xff) as u8);
        } else {
            let mut buf = [0; 4];
            out.extend_from_slice(e.encode_utf8(&mut buf).as_bytes());
        }
    }
    None
}

/// The path a `diff --git a/<path> b/<path>` line (without renames, so both are the same) is for.
pub fn header_path(line: &str) -> Option<String> {
    let rest = line.strip_prefix("diff --git ")?;
    if rest.starts_with('"') {
        let u = unquote(rest)?;
        return u.strip_prefix("a/").map(str::to_owned);
    }
    // `a/<p> b/<p>`: the same path twice (lengths in bytes).
    let b = rest.as_bytes();
    if b.len() < 5 {
        return None;
    }
    let len = (b.len() - 5) / 2;
    let boundary = |k: usize| k == b.len() || (b.get(k).copied().unwrap_or(0) & 0xc0) != 0x80;
    (boundary(2) && boundary(2 + len)).then(|| String::from_utf8_lossy(&b[2..2 + len]).into_owned())
}

/// `patch` without the files in `excluded`.
pub fn without_files(patch: &str, excluded: &HashSet<String>) -> String {
    if excluded.is_empty() {
        return patch.to_owned();
    }
    let mut out = String::new();
    let mut keep = true;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            keep = match header_path(line.trim_end_matches('\n')) {
                Some(p) => !excluded.contains(&p),
                None => true,
            };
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
    fn reads_diff_headers_leaves_files_out_of_a_patch_and_tells_commits_made_here() {
        assert_eq!(
            header_path("diff --git a/x y b/x y").as_deref(),
            Some("x y")
        );
        assert_eq!(
            header_path("diff --git a/a b/c b/a b/c").as_deref(),
            Some("a b/c")
        );
        assert_eq!(
            header_path(r#"diff --git "a/t\tab" "b/t\tab""#).as_deref(),
            Some("t\tab")
        );
        assert_eq!(
            header_path(r#"diff --git "a/\303\251" "b/\303\251""#).as_deref(),
            Some("é")
        );
        let patch = "diff --git a/k b/k\n+k\ndiff --git a/x b/x\n+x\ndiff --git a/k2 b/k2\n+k2\n";
        assert_eq!(
            without_files(patch, &HashSet::from(["x".to_owned()])),
            "diff --git a/k b/k\n+k\ndiff --git a/k2 b/k2\n+k2\n"
        );
        let cases = [
            ("commit: x", true),
            ("commit (amend): x", true),
            ("commit (merge): Merge branch 'master'", true),
            ("merge master: Merge made by the 'ort' strategy.", true),
            ("rebase (pick): x", true),
            ("pull --rebase (pick): x", true),
            ("cherry-pick: x", true),
            ("merge master: Fast-forward", false),
            ("pull: Fast-forward", false),
            ("rebase (finish): returning to refs/heads/x", false),
            ("rebase (start): checkout master", false),
            ("reset: moving to HEAD~1", false),
            ("checkout: moving from a to b", false),
        ];
        for (subject, made) in cases {
            assert_eq!(creates_commit(subject), made, "{subject}");
        }
    }
}
