//! Diffs read into files, hunks and lines (apps/web/src/components/changes/diffs.ts), and what of them is highlighted
//! (highlight.ts's `sidesOf`, `highlightable`).

/// A line of a hunk: unchanged (context, `' '`), removed (`'-'`) or added (`'+'`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: char,
    pub text: String,
    /// Followed by `\ No newline at end of file`.
    pub no_eol: bool,
    /// Its number in the old file (context and removed lines) and the new one (context and added lines).
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// What git puts after the second `@@`, with its leading space.
    pub heading: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// `@@ -a,b +c,d @@` (without the heading).
    pub fn header(&self) -> String {
        format!(
            "@@ -{},{} +{},{} @@",
            self.old_start, self.old_count, self.new_start, self.new_count
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FileDiff {
    /// The lines before the first hunk, as they are.
    pub header: Vec<String>,
    /// None on the side the file isn't (added or deleted).
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    /// Where it is now, or was for a deleted file.
    pub path: String,
    pub binary: bool,
    /// A combined diff (a conflicted file's): shown as it is, in `raw`.
    pub combined: bool,
    pub raw: Vec<String>,
    pub hunks: Vec<Hunk>,
    pub adds: u32,
    pub dels: u32,
}

/// A path as git writes it in a header, quoted (C-style) when it has odd characters in it.
pub fn unquote(s: &str) -> String {
    let Some(rest) = s.strip_prefix('"') else {
        return s.to_string();
    };
    let mut bytes = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            break;
        }
        if c != '\\' {
            let mut buf = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        let Some(n) = chars.next() else { break };
        if ('0'..='7').contains(&n) {
            let mut v = n.to_digit(8).unwrap_or(0);
            for _ in 0..2 {
                if let Some(d) = chars.peek().and_then(|c| c.to_digit(8)) {
                    v = v * 8 + d;
                    chars.next();
                }
            }
            bytes.push(v as u8);
        } else {
            bytes.push(match n {
                'a' => 7,
                'b' => 8,
                't' => 9,
                'n' => 10,
                'v' => 11,
                'f' => 12,
                'r' => 13,
                '"' => 34,
                '\\' => 92,
                other => other as u8,
            });
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The path in a `---`/`+++` line (after its `a/` or `b/`), or None for /dev/null.
fn header_path(rest: &str) -> Option<String> {
    let rest = rest.split('\t').next().unwrap_or(rest);
    let p = unquote(rest);
    if p == "/dev/null" {
        return None;
    }
    Some(
        p.strip_prefix("a/")
            .or_else(|| p.strip_prefix("b/"))
            .unwrap_or(&p)
            .to_string(),
    )
}

/// The path in `diff --git a/P b/P` when it's the same on both sides.
fn git_line_path(rest: &str) -> Option<String> {
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find("\" ")? + 1;
        return header_path(&rest[..=end]);
    }
    if rest.len() < 5 || (rest.len() - 5) % 2 != 0 {
        return None;
    }
    let n = (rest.len() - 5) / 2;
    if rest.get(n + 2..n + 5) != Some(" b/") {
        return None;
    }
    rest.get(2..n + 2).map(str::to_string)
}

/// `@@ -a[,b] +c[,d] @@heading`.
fn hunk_header(line: &str) -> Option<(u32, u32, u32, u32, String)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, heading) = rest.split_once(" @@")?;
    let nums = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let (os, oc) = nums(old)?;
    let (ns, nc) = nums(new)?;
    Some((os, oc, ns, nc, heading.to_string()))
}

/// Reads a patch (`git diff`, several files or none) into its files.
pub fn parse_diff(patch: &str) -> Vec<FileDiff> {
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut files: Vec<FileDiff> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.is_empty() && i == lines.len() {
            break;
        }
        if line.starts_with("diff ") {
            let combined = line.starts_with("diff --cc ") || line.starts_with("diff --combined ");
            let p = if combined {
                Some(
                    line.strip_prefix("diff --cc ")
                        .or_else(|| line.strip_prefix("diff --combined "))
                        .unwrap_or("")
                        .to_string(),
                )
            } else {
                git_line_path(line.strip_prefix("diff --git ").unwrap_or(""))
            };
            files.push(FileDiff {
                header: vec![line.to_string()],
                old_path: p.clone(),
                new_path: p.clone(),
                path: p.unwrap_or_default(),
                combined,
                ..Default::default()
            });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if f.combined {
            if f.raw.is_empty() && !line.starts_with("@@@") {
                f.header.push(line.to_string());
            } else {
                f.raw.push(line.to_string());
                let b = line.as_bytes();
                if b.len() >= 2 && (b[0] == b' ' || b[0] == b'+') && b[1] == b'+' {
                    f.adds += 1;
                } else if b.len() >= 2 && (b[0] == b' ' || b[0] == b'-') && b[1] == b'-' {
                    f.dels += 1;
                }
            }
            continue;
        }
        let Some((os, oc, ns, nc, heading)) = hunk_header(line) else {
            if !f.hunks.is_empty() {
                continue;
            }
            f.header.push(line.to_string());
            if let Some(r) = line.strip_prefix("--- ") {
                f.old_path = header_path(r);
            } else if let Some(r) = line.strip_prefix("+++ ") {
                f.new_path = header_path(r);
            } else if let Some(r) = line.strip_prefix("rename from ") {
                f.old_path = Some(unquote(r));
            } else if let Some(r) = line.strip_prefix("rename to ") {
                f.new_path = Some(unquote(r));
            } else if line.starts_with("new file mode") {
                f.old_path = None;
            } else if line.starts_with("deleted file mode") {
                f.new_path = None;
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                f.binary = true;
            }
            if let Some(p) = f.new_path.clone().or_else(|| f.old_path.clone()) {
                f.path = p;
            }
            continue;
        };
        let mut h = Hunk {
            old_start: os,
            old_count: oc,
            new_start: ns,
            new_count: nc,
            heading,
            lines: Vec::new(),
        };
        let (mut o, mut n) = (0, 0);
        while i < lines.len() && (o < h.old_count || n < h.new_count || lines[i].starts_with('\\'))
        {
            let l = lines[i];
            i += 1;
            if l.is_empty() && i == lines.len() {
                break;
            }
            if l.starts_with('\\') {
                if let Some(last) = h.lines.last_mut() {
                    last.no_eol = true;
                }
                continue;
            }
            let kind = match l.as_bytes().first() {
                Some(b'-') => '-',
                Some(b'+') => '+',
                _ => ' ',
            };
            let text = l.get(1..).unwrap_or("").to_string();
            let mut d = DiffLine {
                kind,
                text,
                no_eol: false,
                old: None,
                new: None,
            };
            if kind != '+' {
                d.old = Some(h.old_start + o);
                o += 1;
            }
            if kind != '-' {
                d.new = Some(h.new_start + n);
                n += 1;
            }
            match kind {
                '+' => f.adds += 1,
                '-' => f.dels += 1,
                _ => {}
            }
            h.lines.push(d);
        }
        f.hunks.push(h);
    }
    files
}

/// Files with more lines than this in their diff aren't highlighted (highlight.ts's MAX_LINES).
pub const MAX_LINES: usize = 5000;

/// What's highlighted for a file: each hunk's old side and new side, and where each line is in them.
#[derive(Debug, PartialEq)]
pub struct Sides {
    pub texts: Vec<String>,
    /// For each hunk's lines: which text (old sides even, new ones odd) and which line of it.
    pub at: Vec<Vec<(usize, usize)>>,
}

pub fn sides_of(file: &FileDiff) -> Sides {
    let mut texts = Vec::new();
    let mut at = Vec::new();
    for (hi, h) in file.hunks.iter().enumerate() {
        let mut old: Vec<&str> = Vec::new();
        let mut neu: Vec<&str> = Vec::new();
        at.push(
            h.lines
                .iter()
                .map(|l| {
                    if l.kind == '-' {
                        old.push(&l.text);
                        return (2 * hi, old.len() - 1);
                    }
                    // Context is on both sides: the new one's colours are used.
                    if l.kind == ' ' {
                        old.push(&l.text);
                    }
                    neu.push(&l.text);
                    (2 * hi + 1, neu.len() - 1)
                })
                .collect(),
        );
        texts.push(old.join("\n"));
        texts.push(neu.join("\n"));
    }
    Sides { texts, at }
}

/// The language a file's diff is highlighted in: one it's in, and not too big.
pub fn highlightable(file: &FileDiff) -> Option<String> {
    if file.binary || file.combined || file.hunks.is_empty() {
        return None;
    }
    let lang = huntaway_markdown::highlight::lang_for_path(&file.path)?;
    let n: usize = file.hunks.iter().map(|h| h.lines.len()).sum();
    (n <= MAX_LINES).then_some(lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    // diffs.test.ts's cases.
    #[test]
    fn reads_files_hunks_and_line_numbers() {
        let patch = [
            "diff --git a/src/a.ts b/src/a.ts",
            "index 1111111..2222222 100644",
            "--- a/src/a.ts",
            "+++ b/src/a.ts",
            "@@ -1,3 +1,3 @@ function f() {",
            " one",
            "-two",
            "+TWO",
            " three",
            "@@ -10 +10,2 @@",
            " ten",
            "+eleven",
            "\\ No newline at end of file",
            "diff --git a/new file b/new file",
            "new file mode 100644",
            "index 0000000..3333333",
            "--- /dev/null",
            "+++ b/new file",
            "@@ -0,0 +1 @@",
            "+x",
            "diff --git a/old b/renamed",
            "similarity index 90%",
            "rename from old",
            "rename to renamed",
            "diff --git a/img.png b/img.png",
            "deleted file mode 100644",
            "index 4444444..0000000",
            "Binary files a/img.png and /dev/null differ",
            "",
        ]
        .join("\n");
        let all = parse_diff(&patch);
        let (a, n, r, img) = (&all[0], &all[1], &all[2], &all[3]);
        assert_eq!(a.path, "src/a.ts");
        assert_eq!((a.adds, a.dels, a.hunks.len()), (2, 1, 2));
        assert_eq!(a.hunks[0].heading, " function f() {");
        let got: Vec<_> = a.hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.text.as_str(), l.old, l.new))
            .collect();
        assert_eq!(
            got,
            [
                (' ', "one", Some(1), Some(1)),
                ('-', "two", Some(2), None),
                ('+', "TWO", None, Some(2)),
                (' ', "three", Some(3), Some(3)),
            ]
        );
        let eol: Vec<_> = a.hunks[1]
            .lines
            .iter()
            .map(|l| (l.kind, l.no_eol))
            .collect();
        assert_eq!(eol, [(' ', false), ('+', true)]);
        assert_eq!(
            (
                n.path.as_str(),
                n.old_path.as_deref(),
                n.new_path.as_deref(),
                n.hunks[0].old_count,
                n.hunks[0].new_count
            ),
            ("new file", None, Some("new file"), 0, 1)
        );
        assert_eq!(
            (r.path.as_str(), r.old_path.as_deref(), r.hunks.len()),
            ("renamed", Some("old"), 0)
        );
        assert_eq!(
            (img.path.as_str(), img.new_path.as_deref(), img.binary),
            ("img.png", None, true)
        );
        // A truncated patch stops where it stops.
        let cut = parse_diff(&patch[..patch.find("+TWO").unwrap()]);
        assert_eq!(cut[0].hunks[0].lines.len(), 2);
    }

    #[test]
    fn reads_quoted_paths_and_conflicts() {
        assert_eq!(unquote(r#""a/caf\303\251 \"x\"\ty""#), "a/café \"x\"\ty");
        let q = &parse_diff(
            "diff --git \"a/caf\\303\\251\" \"b/caf\\303\\251\"\n--- \"a/caf\\303\\251\"\n+++ \"b/caf\\303\\251\"\n@@ -1 +1 @@\n-a\n+b\n",
        )[0];
        assert_eq!(q.path, "café");
        let c = &parse_diff(
            "diff --cc both\nindex 1,2..3\n--- a/both\n+++ b/both\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< ours\n +a\n++=======\n+ b\n++>>>>>>> theirs\n",
        )[0];
        assert!(c.combined);
        assert_eq!(c.path, "both");
        assert_eq!(c.raw.len(), 6);
    }

    // highlight.test.ts's `sidesOf` case.
    #[test]
    fn each_hunks_sides_and_where_each_line_is() {
        let f = &parse_diff(
            "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n@@ -9,1 +9,2 @@\n nine\n+ten\n",
        )[0];
        let s = sides_of(f);
        assert_eq!(
            s.texts,
            ["one\ntwo\nthree", "one\nTWO\nthree", "nine", "nine\nten"]
        );
        assert_eq!(
            s.at,
            vec![vec![(1, 0), (0, 1), (1, 1), (1, 2)], vec![(3, 0), (3, 1)]]
        );
        assert_eq!(highlightable(f).as_deref(), Some("typescript"));
        let plain = &parse_diff("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n")[0];
        assert_eq!(highlightable(plain), None);
    }
}
