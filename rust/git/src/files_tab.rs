//! HE-79: the Code tab (apps/server/src/git/FilesTab.ts; docs/plan/06-server.md, "As built in HE-79: FilesTab"): a
//! task's files as they are in its working tree, a file's contents, and where a symbol is defined and used. In the
//! folder the Changes tab is of ([`TaskBase::changes_dir`]: the task's worktree once it's ready, else its project's
//! repository), from the top of the repository, and only in the project's folder when that's part of a repository.
//! Reads only, with no optional locks.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use huntaway_protocol::rpc::git::{GitFileContent, GitSymbol, GitSymbolHit, GitTree};
use huntaway_shared::symbols::{defines_name, is_name, occurrences};

use crate::changes::parse::{bad_path, outside_folder};
use crate::changes::{ChangesError, js_trim, utf16_len, utf16_offset, utf16_slice};
use crate::git::{Git, GitBytes, GitOptions, clear_location, text};
use crate::paths::lines;
use crate::task_base::TaskBase;

/// Files listed at most.
pub const MAX_FILES: usize = 50_000;
/// Files read whole at most (bytes).
pub const MAX_FILE: u64 = 2 * 1024 * 1024;
/// How much of a file is looked at for a NUL, which makes it binary (as git does).
const SNIFF: usize = 8000;
/// Lines a symbol's search returns at most, and how much of a line's text.
pub const MAX_HITS: usize = 1000;
const MAX_HIT_TEXT: usize = 400;
/// HE-90: ignored folders opened at most in one listing, and what's listed of each.
pub const MAX_OPEN: usize = 200;
pub const MAX_IN_FOLDER: usize = 5000;
/// What of `git grep`'s output is read (it's cut there).
const MAX_GREP: usize = 4 * 1024 * 1024;

/// JavaScript's default sort order: by UTF-16 code units.
pub fn js_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Strings without repeats, in the order they first came (a JavaScript `Set`'s).
fn unique(all: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    all.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

/// Bytes as text, strictly: (the text, whether it was UTF-8). JavaScript's decoders drop a leading BOM.
fn decode(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.strip_prefix('\u{feff}').unwrap_or(s).to_owned(), true),
        Err(_) => (text(bytes), false),
    }
}

/// The end of a git command's arguments: the project's folder, when it's part of the repository.
fn scope(folder: Option<&str>) -> Vec<&str> {
    let mut s = vec!["--"];
    s.extend(folder);
    s
}

/// Why `p` (from the top) isn't a file of the view: in `.git` (in any case: a file system may ignore it), or outside
/// the project's folder.
fn outside_view(p: &str, folder: Option<&str>) -> Option<String> {
    if p.split('/').any(|c| c.to_lowercase() == ".git") {
        return Some(format!("not a file of the working tree: {p}"));
    }
    folder.and_then(|f| outside_folder(p, f))
}

/// `ls-files -z`'s entries; the last one may have been cut short.
fn entries(o: &GitBytes) -> Vec<String> {
    let mut list: Vec<String> = text(&o.stdout).split('\0').map(str::to_owned).collect();
    if o.truncated {
        list.pop();
    }
    list
}

/// `Number(s)` for a line number: an integer, or None.
fn js_integer(s: &str) -> Option<i64> {
    let t = js_trim(s);
    if t.is_empty() {
        return Some(0);
    }
    let n: f64 = t.parse().ok()?;
    (n.is_finite() && n.fract() == 0.0 && !t.starts_with(['i', 'I', 'n', 'N'])).then_some(n as i64)
}

/// `git grep -n -z`'s lines: the path, the line's number and its text, NUL apart.
pub fn parse_grep(out: &str, name: &str) -> Vec<GitSymbolHit> {
    let mut hits = Vec::new();
    for row in out.split('\n') {
        let Some(a) = row.find('\0') else { continue };
        let Some(b) = row[a + 1..].find('\0').map(|k| a + 1 + k) else {
            continue;
        };
        let path = &row[..a];
        let Some(line) = js_integer(&row[a + 1..b]) else {
            continue;
        };
        let full = &row[b + 1..];
        let full_len = utf16_len(full);
        let looked: String = if full_len > 4 * MAX_HIT_TEXT {
            utf16_slice(full, 0, 4 * MAX_HIT_TEXT)
        } else {
            full.to_owned()
        };
        let column: i64 = occurrences(&looked, name)
            .first()
            .map(|&byte| utf16_offset(&looked, byte) as i64)
            .unwrap_or(-1);
        // A long line (minified code) is cut around the name, so the name is still in it.
        let from = if column > (MAX_HIT_TEXT / 2) as i64 {
            column as usize - MAX_HIT_TEXT / 4
        } else {
            0
        };
        let text = utf16_slice(full, from, from + MAX_HIT_TEXT);
        hits.push(GitSymbolHit {
            path: path.to_owned(),
            line,
            column: if column < 0 { -1 } else { column - from as i64 },
            text,
            definition: full_len <= 1000 && defines_name(full, name, path),
        });
    }
    hits
}

/// The hits in the order they're shown: definitions first, and in each, `from`'s before the rest (in the order git
/// gave).
pub fn order_hits(hits: Vec<GitSymbolHit>, from: Option<&str>) -> Vec<GitSymbolHit> {
    let rank = |h: &GitSymbolHit| {
        (if h.definition { 0 } else { 2 }) + (if Some(h.path.as_str()) == from { 0 } else { 1 })
    };
    let mut hits = hits;
    // A stable sort: in each rank, the order git gave.
    hits.sort_by_key(rank);
    hits
}

pub struct FilesTab {
    git: Git,
    base: Arc<TaskBase>,
}

impl FilesTab {
    pub fn new(base: Arc<TaskBase>) -> FilesTab {
        FilesTab {
            git: base.git.clone(),
            base,
        }
    }

    /// Runs git in `dir`, paths unquoted, keeping at most `max` bytes of its output.
    async fn run(
        &self,
        dir: &str,
        args: &[&str],
        max: Option<usize>,
    ) -> Result<GitBytes, ChangesError> {
        let mut all = vec!["-c", "core.quotePath=false"];
        all.extend_from_slice(args);
        Ok(self
            .git
            .bytes(
                dir,
                &all,
                GitOptions {
                    no_locks: true,
                    env: clear_location(),
                    max_bytes: max,
                    ..Default::default()
                },
            )
            .await?)
    }

    /// The top of the task's working tree and where the project's folder is in it (`web/`), or None when it's no
    /// repository.
    async fn repo_of(&self, task: &str) -> Result<Option<(String, Option<String>)>, ChangesError> {
        let dir = self.base.changes_dir(task)?.dir;
        let o = self
            .run(
                &dir,
                &["rev-parse", "--show-toplevel", "--show-prefix"],
                None,
            )
            .await?;
        if !o.ok {
            return Ok(None);
        }
        let out = text(&o.stdout);
        let ls = lines(&out);
        let top = ls.first().copied().unwrap_or("").to_owned();
        let prefix = ls.get(1).copied().unwrap_or("");
        Ok(Some((top, (!prefix.is_empty()).then(|| prefix.to_owned()))))
    }

    async fn need(&self, task: &str) -> Result<(String, Option<String>), ChangesError> {
        self.repo_of(task)
            .await?
            .ok_or_else(|| ChangesError::invalid("repository", "not a git repository"))
    }

    /// What's in `path` (an ignored folder, from the top), one level: its folders end in `/`. None through a link out
    /// of the view.
    fn list_folder(top: &str, folder: Option<&str>, path: &str) -> Vec<String> {
        let real_top = crate::git::real(top);
        let Some(real) = crate::git::canonicalize(&format!("{top}/{path}")) else {
            return vec![];
        };
        let inside = real
            .strip_prefix(&format!("{real_top}/"))
            .is_some_and(|rel| outside_view(rel, folder).is_none());
        if !inside {
            return vec![];
        }
        let names: Vec<String> = match std::fs::read_dir(&real) {
            Ok(rd) => rd
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => vec![],
        };
        names
            .into_iter()
            .filter(|n| n.to_lowercase() != ".git")
            .take(MAX_IN_FOLDER)
            .filter_map(|name| match std::fs::metadata(format!("{real}/{name}")) {
                Ok(m) if m.is_dir() => Some(format!("{path}/{name}/")),
                Ok(m) if m.is_file() => Some(format!("{path}/{name}")),
                Ok(_) => None,
                Err(_) => Some(format!("{path}/{name}")),
            })
            .collect()
    }

    /// HE-90: what git ignores, its folders as one entry each, and what's in the ignored folders `open` names.
    async fn ignored_of(
        &self,
        top: &str,
        folder: Option<&str>,
        open: &[String],
    ) -> Result<(Vec<String>, bool), ChangesError> {
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ];
        args.extend(scope(folder));
        let o = self.run(top, &args, Some(8 * 1024 * 1024)).await?;
        if !o.ok {
            return Err(ls_files_failed(&o));
        }
        let listed: Vec<String> = entries(&o).into_iter().filter(|p| !p.is_empty()).collect();
        let folders: Vec<&String> = listed.iter().filter(|p| p.ends_with('/')).collect();
        let in_ignored = |p: &str| {
            let p = format!("{p}/");
            folders.iter().any(|f| p.starts_with(f.as_str()))
        };
        let opened: Vec<&String> = open
            .iter()
            .filter(|p| bad_path(p).is_none() && outside_view(p, folder).is_none() && in_ignored(p))
            .take(MAX_OPEN)
            .collect();
        let mut more = Vec::new();
        for p in opened {
            more.extend(Self::list_folder(top, folder, p));
        }
        let mut all = unique(listed.iter().cloned().chain(more));
        all.sort_by(|a, b| js_cmp(a, b));
        let truncated = o.truncated || all.len() > MAX_FILES;
        all.truncate(MAX_FILES);
        Ok((all, truncated))
    }

    /// The working tree's files (but what git ignores), from the top of the repository; `available: false` when it
    /// isn't one. With `ignored`, what git ignores too (its folders as one entry each), and what's in the ignored
    /// folders `open` names.
    pub async fn files(
        &self,
        id: &str,
        ignored: bool,
        open: &[String],
    ) -> Result<GitTree, ChangesError> {
        let Some((top, folder)) = self.repo_of(id).await? else {
            return Ok(GitTree {
                available: false,
                reason: Some("not a git repository".into()),
                folder: None,
                files: vec![],
                truncated: false,
                ignored: None,
            });
        };
        let f = folder.as_deref();
        // What git tracks, with each file's mode: a submodule (a gitlink, mode 160000) is a folder of another
        // repository.
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--cached",
            "--stage",
        ];
        args.extend(scope(f));
        let tracked = self.run(&top, &args, Some(32 * 1024 * 1024)).await?;
        if !tracked.ok {
            return Err(ls_files_failed(&tracked));
        }
        // And what it would: an untracked repository of its own is listed as its folder (`nested/`), which isn't a
        // file.
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
        ];
        args.extend(scope(f));
        let others = self.run(&top, &args, Some(32 * 1024 * 1024)).await?;
        if !others.ok {
            return Err(ls_files_failed(&others));
        }
        // Files deleted from the working tree are still in the index: they aren't there to read.
        let mut args = vec!["--literal-pathspecs", "ls-files", "-z", "--deleted"];
        args.extend(scope(f));
        let deleted = self.run(&top, &args, None).await?;
        let deleted = text(&deleted.stdout);
        let gone: HashSet<&str> = deleted.split('\0').collect();
        let cached = entries(&tracked).into_iter().filter_map(|e| {
            let tab = e.find('\t')?;
            (!e.starts_with("160000 ")).then(|| e[tab + 1..].to_owned())
        });
        let mut all: Vec<String> = unique(cached.chain(entries(&others)))
            .into_iter()
            .filter(|p| !p.is_empty() && !p.ends_with('/') && !gone.contains(p.as_str()))
            .collect();
        all.sort_by(|a, b| js_cmp(a, b));
        let truncated = tracked.truncated || others.truncated || all.len() > MAX_FILES;
        all.truncate(MAX_FILES);
        if !ignored {
            return Ok(GitTree {
                available: true,
                reason: None,
                folder: Some(folder.clone()),
                files: all,
                truncated,
                ignored: None,
            });
        }
        let (list, more) = self.ignored_of(&top, f, open).await?;
        Ok(GitTree {
            available: true,
            reason: None,
            folder: Some(folder.clone()),
            files: all,
            truncated: truncated || more,
            ignored: Some(list),
        })
    }

    /// A file's contents, from the top of the repository: none in `.git`, outside the project's folder or through a
    /// link out of it.
    pub async fn read(&self, id: &str, path: &str) -> Result<GitFileContent, ChangesError> {
        let (top, folder) = self.need(id).await?;
        let f = folder.as_deref();
        if let Some(bad) = bad_path(path).or_else(|| outside_view(path, f)) {
            return Err(ChangesError::invalid("path", bad));
        }
        let missing = || ChangesError::invalid("path", format!("no such file: {path}"));
        // A link is followed only to a file in the repository.
        let real_top = crate::git::canonicalize(&top).ok_or_else(missing)?;
        let real = crate::git::canonicalize(&format!("{top}/{path}")).ok_or_else(missing)?;
        let Some(rel) = real.strip_prefix(&format!("{real_top}/")) else {
            return Err(ChangesError::invalid(
                "path",
                format!("{path} is a link out of the repository"),
            ));
        };
        // Nor through a link into `.git` or out of the project's folder.
        if outside_view(rel, f).is_some() {
            return Err(ChangesError::invalid(
                "path",
                format!("{path} is a link out of the project's files"),
            ));
        }
        let info = std::fs::metadata(&real).map_err(|_| missing())?;
        if !info.is_file() {
            return Err(ChangesError::invalid(
                "path",
                format!("{path} isn't a file"),
            ));
        }
        let size = info.len();
        let content = |text: Option<String>, binary, too_large, not_utf8| GitFileContent {
            path: path.to_owned(),
            size: size as i64,
            text,
            binary,
            too_large,
            not_utf8,
        };
        if size > MAX_FILE {
            return Ok(content(None, None, Some(true), None));
        }
        let bytes = std::fs::read(&real).map_err(|_| missing())?;
        if bytes[..bytes.len().min(SNIFF)].contains(&0) {
            return Ok(content(None, Some(true), None, None));
        }
        let (text, utf8) = decode(&bytes);
        Ok(content(Some(text), None, None, (!utf8).then_some(true)))
    }

    /// The lines `name` is on as a word, the ones defining it first, and `from`'s (the file it was looked up in) before
    /// others'.
    pub async fn symbol(
        &self,
        id: &str,
        name: &str,
        from: Option<&str>,
    ) -> Result<GitSymbol, ChangesError> {
        if !is_name(name) {
            return Err(ChangesError::invalid(
                "name",
                format!("not a symbol's name: {}", utf16_slice(name, 0, 100)),
            ));
        }
        let (top, folder) = self.need(id).await?;
        // A word (`-w`), as given (`-F`), in text files (`-I`), untracked ones too; `-e` so the name is never an
        // option. Not as the user's settings would have it: `submodule.recurse` refuses `--untracked`, `grep.column`
        // adds a field.
        let mut args = vec![
            "--literal-pathspecs",
            "grep",
            "-n",
            "-z",
            "-I",
            "-w",
            "-F",
            "--untracked",
            "--no-color",
            "--no-recurse-submodules",
            "--no-column",
            "-e",
            name,
        ];
        args.extend(scope(folder.as_deref()));
        let o = self.run(&top, &args, Some(MAX_GREP)).await?;
        // `git grep` exits 1 when nothing matches.
        if !o.ok && o.code != 1 {
            let why = js_trim(&o.stderr);
            return Err(ChangesError::invalid(
                "repository",
                if why.is_empty() {
                    "git grep failed"
                } else {
                    why
                },
            ));
        }
        let mut hits = parse_grep(&text(&o.stdout), name);
        if o.truncated {
            hits.pop();
        }
        let truncated = o.truncated || hits.len() > MAX_HITS;
        let mut hits = order_hits(hits, from);
        hits.truncate(MAX_HITS);
        Ok(GitSymbol {
            name: name.to_owned(),
            hits,
            truncated,
        })
    }
}

fn ls_files_failed(o: &GitBytes) -> ChangesError {
    let why = js_trim(&o.stderr);
    ChangesError::invalid(
        "repository",
        if why.is_empty() {
            "git ls-files failed"
        } else {
            why
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, line: i64, definition: bool) -> GitSymbolHit {
        GitSymbolHit {
            path: path.into(),
            line,
            column: 0,
            text: String::new(),
            definition,
        }
    }

    #[test]
    fn reads_git_greps_lines_cutting_long_ones_around_the_name() {
        let long = format!("{} parse({}", "x".repeat(1000), "y".repeat(1000));
        let hits = parse_grep(
            &format!(
                "a.ts\x003\x00export function parse() {{\nb c.ts\x0010\x00  parse()\nmin.js\x001\x00{long}\nbroken\n"
            ),
            "parse",
        );
        assert_eq!(
            hits.iter()
                .map(|h| (h.path.as_str(), h.line, h.column, h.definition))
                .collect::<Vec<_>>(),
            [
                ("a.ts", 3, 16, true),
                ("b c.ts", 10, 2, false),
                ("min.js", 1, 100, false)
            ]
        );
        assert_eq!(&hits[2].text[100..105], "parse");
        assert_eq!(hits[2].text.len(), 400);
        // Definitions first, the file it was looked up from first in each.
        let order = order_hits(
            vec![
                hit("b", 1, false),
                hit("a", 1, true),
                hit("c", 2, false),
                hit("c", 1, true),
            ],
            Some("c"),
        );
        assert_eq!(
            order
                .iter()
                .map(|h| format!("{}{}", h.path, h.line))
                .collect::<Vec<_>>(),
            ["c1", "a1", "c2", "b1"]
        );
    }

    #[test]
    fn sorts_as_javascript_sorts() {
        let mut v = vec![
            "\u{ff61}".to_owned(),
            "\u{1f600}".to_owned(),
            "a".to_owned(),
        ];
        v.sort_by(|a, b| js_cmp(a, b));
        assert_eq!(v, ["a", "\u{1f600}", "\u{ff61}"]);
    }
}
