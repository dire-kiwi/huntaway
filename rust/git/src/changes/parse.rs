//! What the Changes tab reads of git's output, and the checks of what it is given (apps/server/src/git/changes/
//! parse.ts; inventory 04, section 2.8). Plain functions: the service running git is [`crate::changes_tab`].

use std::collections::HashSet;

use huntaway_protocol::rpc::git::{GitCommit, GitFile, GitStash, RepoState};

use crate::paths::lines;

/// Past this a file's diff isn't sent, and only the whole file can be staged; a commit's or stash's is cut here.
pub const MAX_DIFF: usize = 4 * 1024 * 1024;
/// Files listed at most (an untracked folder that should have been ignored can hold many).
pub const MAX_FILES: usize = 5000;
/// Commits listed on the branch, and from its base before it.
pub const MAX_COMMITS: usize = 300;
pub const BASE_COMMITS: usize = 30;

/// `str::splitn`, as the TypeScript's `splitn`: at most `n` parts, the last holding the rest.
pub fn splitn<'a>(s: &'a str, n: usize, sep: &str) -> Vec<&'a str> {
    s.splitn(n, sep).collect()
}

/// `str::parse::<i64>()` as the TypeScript does it (`/^[+-]?\d+$/`, then `Number`), or 0.
pub fn to_int(s: &str) -> f64 {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 0.0;
    }
    s.parse::<f64>().unwrap_or(0.0)
}

fn parse_u32(s: &str) -> i64 {
    let digits = s.strip_prefix('+').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    match digits.parse::<f64>() {
        Ok(n) if n <= 4_294_967_295.0 => n as i64,
        _ => 0,
    }
}

/// One side of a porcelain v2 `XY`, as `--short` shows it.
fn side(c: Option<char>) -> String {
    match c {
        Some('.') => " ".into(),
        Some(c) => c.to_string(),
        None => " ".into(),
    }
}

/// `git status --porcelain=v2 -z --branch`, read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: i64,
    pub behind: i64,
    pub files: Vec<GitFile>,
    pub truncated: bool,
}

/// `git status --porcelain=v2 -z --branch`. Each file has its index (`x`) and working tree (`y`) state as `git status
/// --short` shows them: `M`, `A`, `D`, `R`, `C`, `T`, a space for unchanged, `??` for untracked, and the two sides of
/// a conflict (`UU`, `AA`, …).
pub fn parse_status(out: &str) -> Status {
    let mut st = Status::default();
    let recs: Vec<&str> = out.split('\0').collect();
    let mut i = 0;
    while i < recs.len() {
        let rec = recs[i];
        if let Some(h) = rec.strip_prefix("# ") {
            let (k, v) = h.split_once(' ').unwrap_or((h, ""));
            match k {
                "branch.oid" if v != "(initial)" => st.head = Some(v.to_owned()),
                "branch.head" if v != "(detached)" => st.branch = Some(v.to_owned()),
                "branch.upstream" => st.upstream = Some(v.to_owned()),
                "branch.ab" => {
                    for n in v.split(' ') {
                        if let Some(a) = n.strip_prefix('+') {
                            st.ahead = parse_u32(a);
                        } else if let Some(b) = n.strip_prefix('-') {
                            st.behind = parse_u32(b);
                        }
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        // Ordinary (1), renamed or copied (2, followed by the path it came from), unmerged (u), untracked (?).
        let first = rec.chars().next();
        let (xy, path, orig) = match first {
            Some(c @ ('1' | '2' | 'u')) => {
                let n = match c {
                    '1' => 9,
                    '2' => 10,
                    _ => 11,
                };
                let parts = splitn(rec, n, " ");
                if parts.len() < 3 {
                    i += 1;
                    continue;
                }
                let mut orig = None;
                if c == '2' {
                    orig = recs.get(i + 1).map(|s| (*s).to_owned());
                    i += 1;
                }
                (parts[1].to_owned(), parts[parts.len() - 1].to_owned(), orig)
            }
            Some('?') => ("??".to_owned(), rec.get(2..).unwrap_or("").to_owned(), None),
            _ => {
                i += 1;
                continue;
            }
        };
        i += 1;
        if st.files.len() >= MAX_FILES {
            st.truncated = true;
            continue;
        }
        let mut c = xy.chars();
        st.files.push(GitFile {
            path,
            orig_path: orig,
            x: side(c.next()),
            y: side(c.next()),
        });
    }
    st
}

pub const LOG_FORMAT: &str = "--format=%H%x1f%an%x1f%at%x1f%s";
pub const STASH_FORMAT: &str = "--format=%H%x1f%ct%x1f%gs";
pub const SHOW_FORMAT: &str = "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%B";

/// `git log` with [`LOG_FORMAT`]'s lines.
pub fn parse_log(out: &str, on_branch: bool, unpushed: &HashSet<String>) -> Vec<GitCommit> {
    lines(out)
        .into_iter()
        .filter_map(|l| {
            let parts = splitn(l, 4, "\x1f");
            if parts.len() != 4 {
                return None;
            }
            Some(GitCommit {
                sha: parts[0].to_owned(),
                author: parts[1].to_owned(),
                time: to_int(parts[2]),
                subject: parts[3].to_owned(),
                on_branch,
                unpushed: unpushed.contains(parts[0]),
            })
        })
        .collect()
}

/// `git stash list` with [`STASH_FORMAT`]'s lines, numbered as git numbers them.
pub fn parse_stashes(out: &str) -> Vec<GitStash> {
    lines(out)
        .into_iter()
        .enumerate()
        .filter_map(|(index, l)| {
            let parts = splitn(l, 3, "\x1f");
            if parts.len() != 3 {
                return None;
            }
            Some(GitStash {
                index: index as i64,
                sha: parts[0].to_owned(),
                time: to_int(parts[1]),
                subject: parts[2].to_owned(),
            })
        })
        .collect()
}

/// A commit's metadata ([`SHOW_FORMAT`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub sha: String,
    pub author: String,
    pub email: String,
    pub time: f64,
    pub message: String,
}

/// A commit's metadata, or None when it isn't that.
pub fn parse_shown(out: &str) -> Option<Shown> {
    let parts = splitn(out, 5, "\x1f");
    if parts.len() != 5 {
        return None;
    }
    Some(Shown {
        sha: parts[0].to_owned(),
        author: parts[1].to_owned(),
        email: parts[2].to_owned(),
        time: to_int(parts[3]),
        message: parts[4].trim_end_matches(crate::changes::js_ws).to_owned(),
    })
}

/// The paths in `git apply --numstat -z`: `added\tdeleted\tpath`, or for a rename an empty path followed by where it's
/// from and to.
pub fn numstat_paths(out: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let records: Vec<&str> = out.split('\0').collect();
    let mut i = 0;
    while i < records.len() {
        let p = splitn(records[i], 3, "\t").get(2).copied();
        match p {
            Some("") => {
                paths.extend(records.iter().skip(i + 1).take(2).map(|s| (*s).to_owned()));
                i += 2.min(records.len() - i - 1);
            }
            Some(p) => paths.push(p.to_owned()),
            None => {}
        }
        i += 1;
    }
    paths
}

/// Which of `paths` are in `out`, a NUL-separated list of paths.
pub fn listed(out: &str, paths: &[String]) -> Vec<String> {
    let have: HashSet<&str> = out.split('\0').collect();
    paths
        .iter()
        .filter(|p| have.contains(p.as_str()))
        .cloned()
        .collect()
}

/// Why `p` isn't a path in the repository from its top (empty, absolute, or leaving it), or None when it is.
pub fn bad_path(p: &str) -> Option<String> {
    (p.is_empty() || p.starts_with('/') || p.split('/').any(|c| c == ".."))
        .then(|| format!("not a path in the repository: {p}"))
}

/// Why `rev` isn't a commit given by its hash (so never taken for an option or a path), or None when it is.
pub fn bad_rev(rev: &str) -> Option<String> {
    let n = crate::changes::utf16_len(rev);
    (!(4..=64).contains(&n) || !rev.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("not a commit hash: {rev}"))
}

/// Why `p` (a path from the repository's top) isn't in the project's `folder` (`web/`, with its slash), or None when
/// it is.
pub fn outside_folder(p: &str, folder: &str) -> Option<String> {
    (!(p.starts_with(folder) || p == folder.trim_end_matches('/')))
        .then(|| format!("{p} isn't in the project's folder ({folder})"))
}

/// A git command on `paths`, taken literally (not for commands that run others, as `stash`'s `git clean -- :/` would be
/// taken literally too).
pub fn with_paths(args: &[&str], paths: &[String]) -> Vec<String> {
    let mut out = vec!["--literal-pathspecs".to_owned()];
    out.extend(args.iter().map(|a| (*a).to_owned()));
    out.push("--".into());
    out.extend(paths.iter().cloned());
    out
}

/// The files git says the repository is in the middle of something with, in its git folder, and what.
pub const REPO_STATES: [(&str, RepoState); 5] = [
    ("rebase-merge", RepoState::Rebasing),
    ("rebase-apply", RepoState::Rebasing),
    ("MERGE_HEAD", RepoState::Merging),
    ("CHERRY_PICK_HEAD", RepoState::CherryPicking),
    ("REVERT_HEAD", RepoState::Reverting),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, orig: Option<&str>, x: &str, y: &str) -> GitFile {
        GitFile {
            path: path.into(),
            orig_path: orig.map(str::to_owned),
            x: x.into(),
            y: y.into(),
        }
    }

    #[test]
    fn reads_the_porcelain_status() {
        let text = "# branch.oid 0123abcd\0# branch.head ia/x-1\0# branch.upstream origin/ia/x-1\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aa aa src/a b.rs\0\
            2 R. N... 100644 100644 100644 aa aa R100 new name\0old name\0\
            u UU N... 100644 100644 100644 100644 aa bb cc both\0\
            ? new dir/x\0";
        let st = parse_status(text);
        assert_eq!(
            (
                st.head.as_deref(),
                st.branch.as_deref(),
                st.upstream.as_deref()
            ),
            (Some("0123abcd"), Some("ia/x-1"), Some("origin/ia/x-1"))
        );
        assert_eq!((st.ahead, st.behind, st.truncated), (2, 1, false));
        assert_eq!(
            st.files,
            vec![
                file("src/a b.rs", None, " ", "M"),
                file("new name", Some("old name"), "R", " "),
                file("both", None, "U", "U"),
                file("new dir/x", None, "?", "?"),
            ]
        );
        // Before the first commit, and detached.
        let st2 = parse_status("# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!((st2.head, st2.branch, st2.files.len()), (None, None, 0));
        // No more than 5,000 files.
        let many: String = (0..5001).map(|i| format!("? f{i}\0")).collect();
        let many = parse_status(&many);
        assert_eq!((many.files.len(), many.truncated), (5000, true));
    }

    #[test]
    fn checks_paths_and_hashes() {
        for ok in ["a", "a/b c", "./a", ".hidden/x"] {
            assert_eq!(bad_path(ok), None, "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x", "a/../../x"] {
            assert!(bad_path(bad).is_some(), "{bad}");
        }
        assert_eq!(bad_rev("0123abcdef"), None);
        let long = "a".repeat(65);
        for bad in ["--hard", "HEAD", "abc", "0123abcz", long.as_str()] {
            assert!(bad_rev(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn reads_the_paths_of_a_patch_renames_both() {
        assert_eq!(
            numstat_paths("1\t0\ta.txt\x000\t0\t\0old\0new\0-\t-\tbin\0"),
            ["a.txt", "old", "new", "bin"]
        );
    }

    #[test]
    fn numbers_as_javascript_reads_them() {
        assert_eq!(to_int("+12"), 12.0);
        assert_eq!(to_int("-3"), -3.0);
        assert_eq!(to_int("1.5"), 0.0);
        assert_eq!(to_int(""), 0.0);
        assert_eq!(parse_u32("4294967296"), 0);
    }
}
