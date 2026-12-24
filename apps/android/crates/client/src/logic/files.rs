//! The files of a folder as a tree, and finding one by what is typed (apps/web/src/components/code/tree.ts), with where
//! the reader of one is and was (`codeState` in FileTree.tsx).

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

/// How many places can be gone back to.
const BACK: usize = 50;

#[derive(Clone, Debug, Default)]
struct Folder {
    /// The part of its path that is its own.
    name: String,
    path: String,
    folders: Vec<Folder>,
    files: Vec<String>,
    /// Git doesn't look at it.
    ignored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub folder: bool,
    pub path: String,
    /// What it is called: folders with nothing but another in them are one.
    pub name: String,
    pub depth: usize,
    pub open: bool,
    pub ignored: bool,
}

/// As names are read: upper and lower case alike, and numbers by their size.
fn by_name(a: &str, b: &str) -> Ordering {
    let (mut a_left, mut b_left) = (a, b);
    loop {
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let (n, m) = (digits(a_left), digits(b_left));
        if n > 0 && m > 0 {
            let (x, y) = (a_left[..n].trim_start_matches('0'), b_left[..m].trim_start_matches('0'));
            match x.len().cmp(&y.len()).then_with(|| x.cmp(y)) {
                Ordering::Equal => (a_left, b_left) = (&a_left[n..], &b_left[m..]),
                other => return other,
            }
            continue;
        }
        let (mut xs, mut ys) = (a_left.chars(), b_left.chars());
        match (xs.next(), ys.next()) {
            (None, None) => return a.cmp(b),
            (x, y) => {
                let low = |c: Option<char>| c.map(|c| c.to_lowercase().next().unwrap_or(c));
                // What isn't a letter or a number comes first.
                let key = |c: Option<char>| c.map(|c| (c.is_alphanumeric(), c));
                match key(low(x)).cmp(&key(low(y))) {
                    Ordering::Equal => (a_left, b_left) = (xs.as_str(), ys.as_str()),
                    other => return other,
                }
            }
        }
    }
}

pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folders that `path` is in, from the top.
pub fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
}

/// The files of a folder, by their folders.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    top: Folder,
    ignored: HashSet<String>,
}

impl Tree {
    /// `ignored` are files, and folders with a `/` at their end. With a `root`, only what is in that folder.
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>, ignored: &[String], root: Option<&str>) -> Self {
        // Sorted, a folder's files come one after another, so its folder is always the last that was added.
        let mut all: Vec<(&str, bool)> = paths.into_iter().map(|p| (p, false)).chain(ignored.iter().map(|p| (p.as_str(), true))).collect();
        all.sort_by(|a, b| a.0.split('/').cmp(b.0.split('/')).then(a.1.cmp(&b.1)));
        let mut top = Folder::default();
        for (path, ignored) in all {
            let folder = path.ends_with('/');
            let whole = path.trim_end_matches('/');
            let mut at = &mut top;
            for dir in ancestors(whole).chain(folder.then_some(whole)) {
                if at.folders.last().is_none_or(|f| f.path != dir) {
                    at.folders.push(Folder { name: base_name(dir).to_owned(), path: dir.to_owned(), ignored, ..Folder::default() });
                }
                let last = at.folders.len() - 1;
                at = &mut at.folders[last];
                at.ignored &= ignored;
            }
            if !folder {
                at.files.push(path.to_owned());
            }
        }
        if let Some(root) = root {
            for name in root.trim_end_matches('/').split('/').filter(|name| !name.is_empty()) {
                let inside = top.folders.iter().position(|f| f.name == name);
                top = inside.map(|i| top.folders.swap_remove(i)).unwrap_or_default();
            }
        }
        sort(&mut top);
        Self { top, ignored: ignored.iter().filter(|p| !p.ends_with('/')).cloned().collect() }
    }

    /// What is shown while the folders for which `open` says so are open.
    pub fn rows(&self, open: impl Fn(&str) -> bool) -> Vec<Row> {
        let mut out = Vec::new();
        self.walk(&self.top, 0, &open, &mut out);
        out
    }

    fn walk(&self, folder: &Folder, depth: usize, open: &impl Fn(&str) -> bool, out: &mut Vec<Row>) {
        for f in &folder.folders {
            let (mut f, mut name) = (f, f.name.clone());
            while let ([only], true) = (f.folders.as_slice(), f.files.is_empty() && !f.ignored) {
                name = format!("{name}/{}", only.name);
                f = only;
            }
            let is_open = open(&f.path);
            out.push(Row { folder: true, path: f.path.clone(), name, depth, open: is_open, ignored: f.ignored });
            if is_open {
                self.walk(f, depth + 1, open, out);
            }
        }
        out.extend(folder.files.iter().map(|p| {
            let ignored = self.ignored.contains(p);
            Row { folder: false, path: p.clone(), name: base_name(p).to_owned(), depth, open: false, ignored }
        }));
    }
}

fn sort(folder: &mut Folder) {
    folder.folders.sort_by(|a, b| by_name(&a.name, &b.name));
    folder.files.sort_by(|a, b| by_name(base_name(a), base_name(b)));
    folder.folders.iter_mut().for_each(sort);
}

/// The files that `query` may mean, the likeliest first.
pub fn find<'a>(paths: impl IntoIterator<Item = &'a str>, query: &str, limit: usize) -> Vec<&'a str> {
    let q: String = query.to_lowercase().split_whitespace().collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(f64, &str)> = paths.into_iter().filter_map(|path| Some((score(path, &q)? + path.len() as f64 / 10_000.0, path))).collect();
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    scored.truncate(limit);
    scored.into_iter().map(|(_, path)| path).collect()
}

fn score(path: &str, q: &str) -> Option<f64> {
    let lower = path.to_lowercase();
    let name = base_name(&lower);
    if name.contains(q) {
        return Some(if name.starts_with(q) { 0.0 } else { 1.0 });
    }
    if lower.contains(q) {
        return Some(2.0);
    }
    // Its letters one after another, the closer the better.
    let (mut end, mut spread) = (0, 0);
    for (i, letter) in q.chars().enumerate() {
        let next = end + lower[end..].find(letter)?;
        spread += if i > 0 { next - end } else { 0 };
        end = next + letter.len_utf8();
    }
    Some(3.0 + spread as f64 / 100.0)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// Counted from 1.
    pub line: Option<usize>,
}

/// A name that was looked up, and the file it was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Looked {
    pub name: String,
    pub from: String,
}

/// Where someone reads a task's files.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    pub at: Option<Place>,
    pub back: Vec<Place>,
    pub open: BTreeSet<String>,
    pub symbol: Option<Looked>,
    pub outline: bool,
}

impl Reader {
    pub fn go(&mut self, to: Place) {
        if self.at.as_ref() == Some(&to) {
            return;
        }
        self.open.extend(ancestors(&to.path).map(str::to_owned));
        self.back.extend(self.at.replace(to));
        if self.back.len() > BACK {
            self.back.remove(0);
        }
    }

    pub fn go_back(&mut self) {
        if let Some(at) = self.back.pop() {
            self.open.extend(ancestors(&at.path).map(str::to_owned));
            self.at = Some(at);
        }
    }

    pub fn toggle(&mut self, folder: &str) {
        if !self.open.remove(folder) {
            self.open.insert(folder.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATHS: [&str; 7] = ["README.md", "apps/web/src/b10.ts", "apps/web/src/B2.ts", "apps/web/index.html", "docs/plan/a.md", "Zed", "alpha"];

    #[test]
    fn folders_come_first_and_a_lone_one_joins_its_only_folder() {
        let tree = Tree::new(PATHS, &[], None);
        let said = |rows: Vec<Row>| rows.iter().map(|r| format!("{}{}{}", " ".repeat(r.depth), r.name, if r.folder { "/" } else { "" })).collect::<Vec<_>>();
        assert_eq!(said(tree.rows(|_| false)), ["apps/web/", "docs/plan/", "alpha", "README.md", "Zed"]);
        assert_eq!(
            said(tree.rows(|p| p.starts_with("apps"))),
            ["apps/web/", " src/", "  B2.ts", "  b10.ts", " index.html", "docs/plan/", "alpha", "README.md", "Zed"]
        );
        let inside = Tree::new(PATHS, &[], Some("apps/web/"));
        assert_eq!(said(inside.rows(|_| false)), ["src/", "index.html"]);
        assert_eq!(inside.rows(|_| false)[0].path, "apps/web/src");
        assert!(Tree::new(PATHS, &[], Some("gone/")).rows(|_| true).is_empty());
    }

    #[test]
    fn what_git_ignores_is_marked_and_a_folder_of_it_is_not_joined() {
        let ignored = ["node_modules/".to_owned(), "apps/web/.env".to_owned()];
        let rows = Tree::new(["apps/web/a.ts"], &ignored, None).rows(|_| true);
        let marks: Vec<_> = rows.iter().map(|r| (r.path.as_str(), r.folder, r.ignored)).collect();
        assert_eq!(marks, [("apps/web", true, false), ("apps/web/.env", false, true), ("apps/web/a.ts", false, false), ("node_modules", true, true)]);
    }

    #[test]
    fn a_file_is_found_by_its_name_then_its_path_then_its_letters() {
        assert_eq!(find(PATHS, "b", 9), ["apps/web/src/B2.ts", "apps/web/src/b10.ts", "apps/web/index.html"]);
        assert_eq!(find(PATHS, "plan a", 9), ["docs/plan/a.md"]);
        assert_eq!(find(PATHS, "web2", 9), ["apps/web/src/B2.ts"]);
        assert_eq!(find(PATHS, "apps", 1), ["apps/web/src/B2.ts"]);
        assert!(find(PATHS, " ", 9).is_empty() && find(PATHS, "xyz", 9).is_empty());
        assert_eq!(find(["ü/é.ts", "é/ü.ts"], "éü", 9), ["é/ü.ts"]);
    }

    #[test]
    fn a_reader_goes_back_to_where_they_were() {
        let mut r = Reader::default();
        let place = |path: &str, line| Place { path: path.into(), line };
        r.go(place("a/b/c.ts", None));
        r.go(place("a/b/c.ts", None));
        assert!(r.back.is_empty() && r.open.contains("a/b"));
        r.go(place("d.ts", Some(4)));
        r.toggle("a");
        r.go_back();
        assert_eq!((r.at.clone(), r.back.len(), r.open.contains("a")), (Some(place("a/b/c.ts", None)), 0, true));
        r.go_back();
        assert!(r.at.is_some(), "with nothing to go back to it stays");
        for i in 0..60 {
            r.go(place("e.ts", Some(i)));
        }
        assert_eq!(r.back.len(), BACK);
    }
}
