//! The Code tab's file tree from `git.files`' paths (apps/web/src/components/code/tree.ts): folders first, each
//! folder's contents in name order, a folder of one folder shown with it on one row (`src/components`); what git
//! ignores, when shown; the finder's matches. And a line of a file in pieces (lines.ts).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Clone, Debug, Default)]
pub struct Folder {
    pub name: String,
    /// From the top of the repository, without a slash at the end; "" for the top.
    pub path: String,
    pub folders: BTreeMap<String, Folder>,
    pub files: Vec<String>,
    /// Only what git ignores is in it.
    pub ignored: bool,
}

fn new_folder(name: &str, path: &str, ignored: bool) -> Folder {
    Folder {
        name: name.into(),
        path: path.into(),
        ignored,
        ..Default::default()
    }
}

/// The tree of `paths` from `root` (the project's folder, `web/`, or None for the top), with what git ignores
/// (files, and folders ending in `/`).
pub fn build_tree(paths: &[String], root: Option<&str>, ignored: &[String]) -> Folder {
    let mut top = new_folder("", "", false);
    let mut add = |p: &str, is_ignored: bool| {
        let folder = p.ends_with('/');
        let trimmed = if folder { &p[..p.len() - 1] } else { p };
        let parts: Vec<&str> = trimmed.split('/').collect();
        let mut at = &mut top;
        let upto = parts.len() - usize::from(!folder);
        for i in 0..upto {
            let name = parts[i];
            at = at
                .folders
                .entry(name.to_string())
                .or_insert_with(|| new_folder(name, &parts[..=i].join("/"), is_ignored));
        }
        if !folder {
            at.files.push(p.to_string());
        }
    };
    for p in paths {
        add(p, false);
    }
    for p in ignored {
        add(p, true);
    }
    let Some(root) = root else { return top };
    let root = root.trim_end_matches('/');
    let mut at = Some(&top);
    for name in root.split('/') {
        at = at.and_then(|f| f.folders.get(name));
    }
    match at {
        Some(f) => Folder {
            name: String::new(),
            ..f.clone()
        },
        None => new_folder("", root, false),
    }
}

/// What `git.files` is asked besides the task: with what git ignores, every open folder (sorted). Made from the tab's
/// state alone, never from an answer.
pub fn files_asked(show_ignored: bool, open: &BTreeSet<String>) -> serde_json::Value {
    if show_ignored {
        serde_json::json!({ "ignored": true, "open": open.iter().collect::<Vec<_>>() })
    } else {
        serde_json::json!({})
    }
}

/// A row of the tree as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub folder: bool,
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub open: bool,
    pub ignored: bool,
}

/// `localeCompare(b, undefined, { sensitivity: "base", numeric: true })`, near enough: case and accents aside, runs
/// of digits by their value.
pub fn by_name(a: &str, b: &str) -> Ordering {
    let key = |s: &str| -> Vec<(u8, String, u64)> {
        let mut out = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                let mut n = String::new();
                while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                    n.push(d);
                    chars.next();
                }
                out.push((1, String::new(), n.parse().unwrap_or(u64::MAX)));
            } else {
                chars.next();
                // ICU puts punctuation before digits before letters.
                let class = if c.is_alphabetic() { 2 } else { 0 };
                out.push((class, fold(c), 0));
            }
        }
        out
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

fn fold(c: char) -> String {
    let base = match c {
        'à'..='å' | 'À'..='Å' => 'a',
        'è'..='ë' | 'È'..='Ë' => 'e',
        'ì'..='ï' | 'Ì'..='Ï' => 'i',
        'ò'..='ö' | 'Ò'..='Ö' => 'o',
        'ù'..='ü' | 'Ù'..='Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        _ => c,
    };
    base.to_lowercase().collect()
}

pub fn base_name(path: &str) -> &str {
    &path[path.rfind('/').map_or(0, |i| i + 1)..]
}

/// The rows shown: the open folders' contents, folders first.
pub fn rows(tree: &Folder, open: &dyn Fn(&str) -> bool, ignored: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    fn walk(
        folder: &Folder,
        depth: usize,
        open: &dyn Fn(&str) -> bool,
        ignored: &HashSet<String>,
        out: &mut Vec<Row>,
    ) {
        let mut names: Vec<&String> = folder.folders.keys().collect();
        names.sort_by(|a, b| by_name(a, b));
        for name in names {
            let mut f = &folder.folders[name];
            let mut label = f.name.clone();
            while !f.ignored && f.files.is_empty() && f.folders.len() == 1 {
                let Some(next) = f.folders.values().next() else {
                    break;
                };
                label = format!("{label}/{}", next.name);
                f = next;
            }
            let is_open = open(&f.path);
            out.push(Row {
                folder: true,
                path: f.path.clone(),
                name: label,
                depth,
                open: is_open,
                ignored: f.ignored,
            });
            if is_open {
                walk(f, depth + 1, open, ignored, out);
            }
        }
        let mut files: Vec<&String> = folder.files.iter().collect();
        files.sort_by(|a, b| by_name(base_name(a), base_name(b)));
        for p in files {
            out.push(Row {
                folder: false,
                path: p.clone(),
                name: base_name(p).to_string(),
                depth,
                open: false,
                ignored: ignored.contains(p),
            });
        }
    }
    walk(tree, 0, open, ignored, &mut out);
    out
}

/// The folders a file is in, from the top.
pub fn ancestors(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    (1..parts.len()).map(|i| parts[..i].join("/")).collect()
}

/// The files `query` finds, best first, at most `limit` (tree.ts's `findFiles`).
pub fn find_files(paths: &[String], query: &str, limit: usize) -> Vec<String> {
    let q: String = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(f64, &String)> = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        let name = &lower[lower.rfind('/').map_or(0, |i| i + 1)..];
        let score = if name.contains(&q) {
            if name.starts_with(&q) { 0. } else { 1. }
        } else if lower.contains(&q) {
            2.
        } else {
            // In order, scattered: how spread out the characters are (in characters).
            let chars: Vec<char> = lower.chars().collect();
            let mut at: isize = -1;
            let mut spread = 0usize;
            let mut found = true;
            for ch in q.chars() {
                let from = (at + 1) as usize;
                match chars[from.min(chars.len())..].iter().position(|&c| c == ch) {
                    Some(k) => {
                        let next = from + k;
                        if at >= 0 {
                            spread += next - at as usize - 1;
                        }
                        at = next as isize;
                    }
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if !found {
                continue;
            }
            3. + spread as f64 / 100.
        };
        scored.push((score + path.encode_utf16().count() as f64 / 10_000., path));
    }
    scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, p)| p.clone())
        .collect()
}

/// A file's text as lines (its last newline ends the last line rather than starting another), `\r` taken off.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

/// Part of a line: its text (as a byte range), its run's index (None: the default style) and whether it's the symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub start: usize,
    pub end: usize,
    pub run: Option<usize>,
    pub mark: bool,
}

/// The line's pieces (lines.ts's `pieces`): its runs (`lens`, in bytes), cut where `name`'s uses start and end.
pub fn pieces(text: &str, lens: &[usize], name: Option<&str>) -> Vec<Piece> {
    let marks: Vec<(usize, usize)> = name
        .map(|n| {
            huntaway_shared::symbols::occurrences(text, n)
                .into_iter()
                .map(|s| (s, s + n.len()))
                .collect()
        })
        .unwrap_or_default();
    let mut cuts: BTreeSet<usize> = BTreeSet::from([text.len()]);
    let mut end = 0;
    let mut starts = Vec::new();
    for &n in lens {
        starts.push(end);
        end += n;
        cuts.insert(end);
    }
    for &(s, e) in &marks {
        cuts.insert(s);
        cuts.insert(e);
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut r = 0;
    for e in cuts.into_iter().filter(|&c| c > 0 && c <= text.len()) {
        while r + 1 < starts.len() && starts[r + 1] <= start {
            r += 1;
        }
        let run = (start < end && !starts.is_empty()).then_some(r);
        out.push(Piece {
            start,
            end: e,
            run,
            mark: marks.iter().any(|&(s, me)| start >= s && e <= me),
        });
        start = e;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATHS: [&str; 8] = [
        "README.md",
        "src/a/b/deep.ts",
        "src/main.ts",
        "src/util/x.ts",
        "src/util/y.ts",
        "web/src/App.tsx",
        "web/package.json",
        "Cargo.toml",
    ];

    fn paths() -> Vec<String> {
        PATHS.iter().map(|s| s.to_string()).collect()
    }

    fn draw(rows: &[Row], marks: bool) -> Vec<String> {
        rows.iter()
            .map(|r| {
                format!(
                    "{}{}{}{}",
                    "  ".repeat(r.depth),
                    if r.folder {
                        if r.open { "v " } else { "> " }
                    } else {
                        ""
                    },
                    r.name,
                    if marks && r.ignored { " *" } else { "" }
                )
            })
            .collect()
    }

    fn shown(open: &[&str], root: Option<&str>) -> Vec<String> {
        let open: HashSet<String> = open.iter().map(|s| s.to_string()).collect();
        draw(
            &rows(
                &build_tree(&paths(), root, &[]),
                &|p| open.contains(p),
                &HashSet::new(),
            ),
            false,
        )
    }

    // code.test.ts's cases.
    #[test]
    fn folders_first_by_name_a_folder_of_one_folder_on_one_row() {
        assert_eq!(
            shown(&[], None),
            ["> src", "> web", "Cargo.toml", "README.md"]
        );
        assert_eq!(
            shown(&["src"], None),
            [
                "v src",
                "  > a/b",
                "  > util",
                "  main.ts",
                "> web",
                "Cargo.toml",
                "README.md"
            ]
        );
        assert_eq!(
            shown(&["src", "src/a/b"], None)[..3],
            ["v src", "  v a/b", "    deep.ts"]
        );
        assert_eq!(
            shown(&["web/src"], Some("web/")),
            ["v src", "  App.tsx", "package.json"]
        );
        assert_eq!(ancestors("src/a/b/deep.ts"), ["src", "src/a", "src/a/b"]);
        assert!(ancestors("README.md").is_empty());
    }

    #[test]
    fn what_git_ignores_when_shown() {
        let ignored: Vec<String> = [".env", "dist/", "dist/out.js", "dist/sub/", "src/gen.ts"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let tree = build_tree(&paths(), None, &ignored);
        let files: HashSet<String> = [".env", "dist/out.js", "src/gen.ts"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let with = |open: &[&str]| {
            let open: HashSet<String> = open.iter().map(|s| s.to_string()).collect();
            draw(&rows(&tree, &|p| open.contains(p), &files), true)
        };
        assert_eq!(
            with(&[]),
            [
                "> dist *",
                "> src",
                "> web",
                ".env *",
                "Cargo.toml",
                "README.md"
            ]
        );
        assert_eq!(
            with(&["dist"])[..3],
            ["v dist *", "  > sub *", "  out.js *"]
        );
        assert_eq!(
            with(&["src"])[1..6],
            ["v src", "  > a/b", "  > util", "  gen.ts *", "  main.ts"]
        );
        let nm = build_tree(
            &[],
            None,
            &["node_modules/".into(), "node_modules/pkg/".into()],
        );
        let names: Vec<String> = rows(&nm, &|p| p == "node_modules", &HashSet::new())
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, ["node_modules", "pkg"]);
        let open: BTreeSet<String> = ["src", "dist/sub", "dist"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            files_asked(true, &open),
            serde_json::json!({ "ignored": true, "open": ["dist", "dist/sub", "src"] })
        );
        assert_eq!(files_asked(false, &open), serde_json::json!({}));
    }

    #[test]
    fn the_finder() {
        let p = paths();
        assert_eq!(find_files(&p, "main", 100), ["src/main.ts"]);
        assert_eq!(find_files(&p, "x.ts", 100)[..1], ["src/util/x.ts"]);
        assert_eq!(find_files(&p, "utilx", 100), ["src/util/x.ts"]);
        assert_eq!(find_files(&p, "src app", 100), ["web/src/App.tsx"]);
        assert_eq!(
            find_files(&p, "TS", 100)[..2],
            ["src/main.ts", "src/util/x.ts"]
        );
        assert!(find_files(&p, "", 100).is_empty());
        assert!(find_files(&p, "zzz", 100).is_empty());
    }

    #[test]
    fn a_lines_pieces() {
        let text = "const foo = foo2(foo)";
        let p = pieces(text, &[6, 6, 9], Some("foo"));
        let got: Vec<_> = p
            .iter()
            .map(|x| (&text[x.start..x.end], x.run, x.mark))
            .collect();
        assert_eq!(
            got,
            [
                ("const ", Some(0), false),
                ("foo", Some(1), true),
                (" = ", Some(1), false),
                ("foo2(", Some(2), false),
                ("foo", Some(2), true),
                (")", Some(2), false),
            ]
        );
        assert_eq!(
            pieces("a b", &[], None),
            [Piece {
                start: 0,
                end: 3,
                run: None,
                mark: false
            }]
        );
        let short = pieces("abcdef", &[3], None);
        assert_eq!(
            short.iter().map(|x| x.run).collect::<Vec<_>>(),
            [Some(0), None]
        );
        assert!(pieces("", &[], Some("x")).is_empty());
        assert_eq!(split_lines("a\r\nb\n"), ["a", "b"]);
        assert_eq!(split_lines(""), [""]);
        assert_eq!(split_lines("a\n\n"), ["a", ""]);
    }
}
