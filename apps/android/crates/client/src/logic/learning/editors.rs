//! The editors in a subject's guide: which file each shows, and how (packages/contracts/src/learningGuide.ts).

use serde::Deserialize;
use serde_json::{Value, json};

/// A file of the project's repository (`repo`), or of the subject's own folder (`work`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
pub struct FileRef {
    pub root: String,
    pub path: String,
}

impl FileRef {
    pub fn said(&self) -> String {
        format!("{}:{}", self.root, self.path)
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn payload(&self) -> Value {
        json!({ "root": self.root, "path": self.path })
    }
}

/// `learning.file`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct File {
    pub root: String,
    pub path: String,
    pub content: String,
    /// It is the person's own copy.
    pub edited: bool,
    pub language: Option<String>,
    pub uri: String,
}

const LEAST: usize = 3;
const MOST: usize = 40;
const USUAL: usize = 18;

/// What an `editor` block asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Editor {
    pub file: FileRef,
    /// The first and the last line it is about, from 1.
    pub lines: Option<(usize, usize)>,
    pub height: Option<usize>,
    pub title: Option<String>,
    pub read_only: bool,
}

/// `meta` in words, what is in quotes being one without them.
fn words(meta: &str) -> Vec<String> {
    let mut all = Vec::new();
    let (mut word, mut quoted, mut began) = (String::new(), false, false);
    for c in meta.chars() {
        match c {
            '"' => (quoted, began) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if began {
                    all.push(std::mem::take(&mut word));
                }
                began = false;
            }
            c => {
                word.push(c);
                began = true;
            }
        }
    }
    if began {
        all.push(word);
    }
    all
}

fn whole(text: &str) -> Option<usize> {
    text.parse().ok().filter(|_| (1..=7).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
}

impl Editor {
    /// Reads what follows `editor` on its fence, or says what is wrong with it.
    pub fn parse(meta: &str) -> Result<Self, String> {
        let mut words = words(meta).into_iter();
        let first = words.next().unwrap_or_default();
        let file = first.split_once(':').filter(|(root, path)| matches!(*root, "repo" | "work") && !path.is_empty());
        let Some((root, path)) = file else {
            return Err(format!("an editor names its file first, as repo:<path> (the project's repository) or work:<path> (your folder): \"{}\"", meta.trim()));
        };
        if path.split('/').any(|part| part.is_empty() || part == "..") {
            let of = if root == "repo" { "the repository" } else { "your folder" };
            return Err(format!("\"{path}\" isn't a path inside {of}: no leading /, no .."));
        }
        let mut made = Self { file: FileRef { root: root.to_owned(), path: path.to_owned() }, ..Self::default() };
        for word in words {
            match word.split_once('=') {
                None if word == "readonly" => made.read_only = true,
                Some(("title", title)) if !title.is_empty() => made.title = Some(title.to_owned()),
                Some(("height", n)) => {
                    let n = whole(n).filter(|n| (LEAST..=MOST).contains(n));
                    made.height = Some(n.ok_or_else(|| format!("height is a number of lines from {LEAST} to {MOST}: \"{word}\""))?);
                }
                Some(("lines", range)) => {
                    let (from, to) = range.split_once('-').unwrap_or((range, range));
                    let lines = whole(from).zip(whole(to)).filter(|(from, to)| *from >= 1 && to >= from);
                    made.lines = Some(lines.ok_or_else(|| format!("lines is one line (lines=12) or a range (lines=12-30), from 1: \"{word}\""))?);
                }
                _ => return Err(format!("an editor takes lines=, height=, title=\"…\" and readonly, not \"{word}\"")),
            }
        }
        Ok(made)
    }

    /// How many rows are seen of a file of `lines` lines.
    pub fn rows(&self, lines: usize, tall: bool) -> usize {
        if tall {
            return lines.clamp(USUAL, MOST);
        }
        self.height.unwrap_or_else(|| self.lines.map_or(lines, |(from, to)| to - from + 3).clamp(LEAST, USUAL))
    }
}

/// The language servers that a host can have, and what each reads (`LANGUAGE_SERVERS`).
const SERVERS: [(&str, &[&str]); 5] = [
    ("typescript", &["typescript", "typescriptreact", "javascript", "javascriptreact"]),
    ("rust", &["rust"]),
    ("go", &["go"]),
    ("python", &["python"]),
    ("clangd", &["c", "cpp"]),
];

/// The server for a language, by its id.
pub fn server_for(language: &str) -> Option<&'static str> {
    SERVERS.iter().find(|(_, reads)| reads.contains(&language)).map(|(id, _)| *id)
}

/// The language of a file by its name, for those that a server reads (`languageOf`).
pub fn language_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    Some(match name.rsplit_once('.')?.1 {
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "rs" => "rust",
        "go" => "go",
        "py" => "python",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_says_its_file_and_how_it_is_shown() {
        let it = Editor::parse(r#" work:src/a b.ts "#).unwrap_err();
        assert!(it.contains("not \"b.ts\""), "{it}");
        let it = Editor::parse(r#"repo:src/main.rs lines=12-30 height=9 title="How it starts" readonly"#).unwrap();
        let file = FileRef { root: "repo".into(), path: "src/main.rs".into() };
        assert_eq!(it, Editor { file, lines: Some((12, 30)), height: Some(9), title: Some("How it starts".into()), read_only: true });
        assert_eq!((it.file.said().as_str(), it.file.name()), ("repo:src/main.rs", "main.rs"));
        assert_eq!(Editor::parse("work:x lines=4").unwrap().lines, Some((4, 4)));
        assert_eq!(Editor::parse(r#"work:"a b.ts""#).unwrap().file.path, "a b.ts");
    }

    #[test]
    fn what_is_wrong_with_an_editor_is_said() {
        for (meta, why) in [
            ("", "names its file first"),
            ("other:x", "names its file first"),
            ("repo:/etc/passwd", "no leading /"),
            ("work:a/../b", "isn't a path inside your folder"),
            ("repo:x height=2", "from 3 to 40"),
            ("repo:x lines=5-2", "a range (lines=12-30)"),
            ("repo:x lines=1-2-3", "a range (lines=12-30)"),
            ("repo:x title=", "not \"title=\""),
            ("repo:x readonly=1", "not \"readonly=1\""),
        ] {
            let said = Editor::parse(meta).unwrap_err();
            assert!(said.contains(why), "{meta}: {said}");
        }
    }

    #[test]
    fn an_editor_is_as_high_as_what_it_is_about() {
        let of = |meta: &str| Editor::parse(&format!("repo:x {meta}")).unwrap();
        assert_eq!([of("").rows(1, false), of("").rows(10, false), of("").rows(900, false)], [3, 10, 18]);
        assert_eq!([of("lines=5-6").rows(900, false), of("height=30").rows(2, false)], [4, 30]);
        assert_eq!([of("height=5").rows(900, true), of("").rows(2, true)], [40, 18]);
    }

    #[test]
    fn a_language_has_the_server_that_reads_it() {
        assert_eq!([server_for("javascriptreact"), server_for("cpp"), server_for("markdown")], [Some("typescript"), Some("clangd"), None]);
        assert_eq!([language_of("a/B.TSX"), language_of("Makefile"), language_of("x.md")], [Some("typescriptreact"), None, None]);
    }
}
