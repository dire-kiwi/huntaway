//! A subject's guide (packages/contracts/src/learningGuide.ts; HE-137, docs/plan/16-learning.md, "The guide"): what is
//! worked out of its files, its `editor` fences and its questions. The types (`GuideFileRef`, `GuideComment`…) and the
//! number and string constants (`GUIDE_FILE_MAX`, `EDITOR_FENCE`…) are generated.

use serde::{Deserialize, Serialize};

use crate::contracts::{GuideComment, GuideFileRef, GuideMessageBy, GuideRoot};

/// JavaScript's whitespace (`\s`, and what `String.prototype.trim` strips): Unicode's White_Space without U+0085, and
/// with U+FEFF. Rust's `char::is_whitespace` is White_Space.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JavaScript's `text.trim()`.
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

// ---- files -----------------------------------------------------------------------------------------------------

/// `repo:packages/a2ui/src/check.ts`: a file as a guide names it.
pub fn file_ref_text(r: &GuideFileRef) -> String {
    format!("{}:{}", r.root.as_str(), r.path)
}

/// `repo:<path>` or `work:<path>` as a file; `None` for anything else.
pub fn file_ref_of(text: &str) -> Option<GuideFileRef> {
    let (root, path) = text.split_once(':')?;
    let root = GuideRoot::parse(root)?;
    (!path.is_empty()).then(|| GuideFileRef {
        root,
        path: path.to_owned(),
    })
}

/// By extension: the language ids of the Language Server Protocol (which Monaco shares, but for the React dialects).
const LANGUAGES: &[(&str, &str)] = &[
    ("ts", "typescript"),
    ("mts", "typescript"),
    ("cts", "typescript"),
    ("tsx", "typescriptreact"),
    ("js", "javascript"),
    ("mjs", "javascript"),
    ("cjs", "javascript"),
    ("jsx", "javascriptreact"),
    ("rs", "rust"),
    ("go", "go"),
    ("py", "python"),
    ("c", "c"),
    ("h", "c"),
    ("cc", "cpp"),
    ("cpp", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("java", "java"),
    ("kt", "kotlin"),
    ("rb", "ruby"),
    ("php", "php"),
    ("cs", "csharp"),
    ("swift", "swift"),
    ("lua", "lua"),
    ("zig", "zig"),
    ("json", "json"),
    ("jsonc", "json"),
    ("md", "markdown"),
    ("mdx", "markdown"),
    ("yaml", "yaml"),
    ("yml", "yaml"),
    ("toml", "toml"),
    ("html", "html"),
    ("css", "css"),
    ("scss", "scss"),
    ("sql", "sql"),
    ("sh", "shellscript"),
    ("bash", "shellscript"),
    ("zsh", "shellscript"),
    ("xml", "xml"),
    ("dockerfile", "dockerfile"),
];

/// A file's language from its name, as a language server names it; `None` when it isn't known.
pub fn language_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    if name == "dockerfile" {
        return Some("dockerfile");
    }
    let (_, ext) = name.rsplit_once('.')?;
    LANGUAGES.iter().find(|(e, _)| *e == ext).map(|(_, l)| *l)
}

// ---- the fences ------------------------------------------------------------------------------------------------

/// The fewest and the most lines an editor shows at once, and how many when the guide doesn't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorLineLimits {
    pub min: i64,
    pub max: i64,
    pub default: i64,
}

/// The fewest and the most lines an editor shows at once.
pub const EDITOR_LINES: EditorLineLimits = EditorLineLimits {
    min: 3,
    max: 40,
    default: 18,
};

/// The lines a guide's editor is about (from 1, both shown): the editor opens on them, marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorLines {
    pub start: i64,
    pub end: i64,
}

/// An `editor` fence, read: the file, the lines it opens on, how tall it is, and its caption. (TypeScript's
/// `EditorBlock`, an interface rather than a schema.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditorBlock {
    pub file: GuideFileRef,
    /// The lines the guide is about: the editor opens on them, marked.
    pub lines: Option<EditorLines>,
    /// How many lines tall, when the guide says.
    pub height: Option<i64>,
    pub title: Option<String>,
    /// The guide only shows it: the reader can't type in it.
    pub readonly: bool,
}

/// A fence's words: split on spaces, a quoted part (`title="How it runs"`) kept whole, the quotes dropped.
/// JavaScript's `meta.match(/(?:[^\s"]+|"[^"]*")+/g)`, each with its `"`s removed.
fn words(meta: &str) -> Vec<String> {
    // The end of the one part (a run of neither space nor quote, or a closed quoted part) at byte `at`, if one starts
    // there.
    let part = |at: usize| -> Option<usize> {
        let rest = &meta[at..];
        let c = rest.chars().next()?;
        if c == '"' {
            rest[1..].find('"').map(|close| at + 1 + close + 1)
        } else if is_js_whitespace(c) {
            None
        } else {
            let len = rest
                .find(|c: char| c == '"' || is_js_whitespace(c))
                .unwrap_or(rest.len());
            Some(at + len)
        }
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < meta.len() {
        match part(at) {
            Some(mut end) => {
                while let Some(next) = part(end) {
                    end = next;
                }
                out.push(meta[at..end].replace('"', ""));
                at = end;
            }
            None => at += meta[at..].chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

/// `^\d{1,7}$`, as a number.
fn whole_number(text: &str) -> Option<i64> {
    if !text.is_empty() && text.len() <= 7 && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

/// What follows `editor` on a fence's first line, as the editor it asks for, or why it can't be read.
pub fn parse_editor_fence(meta: &str) -> Result<EditorBlock, String> {
    let meta = js_trim(meta);
    let words = words(meta);
    let file = words.first().and_then(|first| file_ref_of(first));
    let Some(file) = file else {
        return Err(format!(
            "an editor names its file first, as repo:<path> (the project's repository) or work:<path> (your folder): \"{meta}\""
        ));
    };
    if file.path.starts_with('/')
        || file
            .path
            .split('/')
            .any(|part| part == ".." || part.is_empty())
    {
        let inside = match file.root {
            GuideRoot::Repo => "the repository",
            GuideRoot::Work => "your folder",
        };
        return Err(format!(
            "\"{}\" isn't a path inside {inside}: no leading /, no ..",
            file.path
        ));
    }
    let mut lines = None;
    let mut height = None;
    let mut title = None;
    let mut readonly = false;
    for word in &words[1..] {
        let (key, value, has_eq) = match word.split_once('=') {
            Some((key, value)) => (key, value, true),
            None => (word.as_str(), "", false),
        };
        if key == "readonly" && !has_eq {
            readonly = true;
        } else if key == "title" && !value.is_empty() {
            title = Some(value.to_owned());
        } else if key == "height" {
            match whole_number(value) {
                Some(n) if (EDITOR_LINES.min..=EDITOR_LINES.max).contains(&n) => height = Some(n),
                _ => {
                    return Err(format!(
                        "height is a number of lines from {} to {}: \"{word}\"",
                        EDITOR_LINES.min, EDITOR_LINES.max
                    ));
                }
            }
        } else if key == "lines" {
            let mut parts = value.split('-');
            let from = parts.next().unwrap_or("");
            let to = parts.next();
            let more = parts.next();
            let start = whole_number(from);
            let end = match to {
                None => start,
                Some(to) => whole_number(to),
            };
            match (start, end, more) {
                (Some(start), Some(end), None) if start >= 1 && end >= start => {
                    lines = Some(EditorLines { start, end });
                }
                _ => {
                    return Err(format!(
                        "lines is one line (lines=12) or a range (lines=12-30), from 1: \"{word}\""
                    ));
                }
            }
        } else {
            return Err(format!(
                "an editor takes lines=, height=, title=\"…\" and readonly, not \"{word}\""
            ));
        }
    }
    Ok(EditorBlock {
        file,
        lines,
        height,
        title,
        readonly,
    })
}

// ---- questions on the guide --------------------------------------------------------------------------------------

/// Whether a question still waits for the agent: the last thing said under it is the user's.
pub fn awaits_answer(c: &GuideComment) -> bool {
    !c.resolved
        && c.messages
            .last()
            .is_some_and(|m| m.by == GuideMessageBy::User)
}

// ---- language servers ------------------------------------------------------------------------------------------

/// A language server the board knows how to run on a host, with the languages it serves (as the protocol names them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageServerSpec {
    /// `typescript`, `rust`, `go`, `python` or `clangd`.
    pub id: &'static str,
    /// As shown: "TypeScript".
    pub name: &'static str,
    pub languages: &'static [&'static str],
}

/// The language servers the board knows how to run on a host, each with the languages it serves. What a host runs for
/// each is its own to find; a client keeps one connection to a server for all its languages.
pub const LANGUAGE_SERVERS: [LanguageServerSpec; 5] = [
    LanguageServerSpec {
        id: "typescript",
        name: "TypeScript",
        languages: &[
            "typescript",
            "typescriptreact",
            "javascript",
            "javascriptreact",
        ],
    },
    LanguageServerSpec {
        id: "rust",
        name: "rust-analyzer",
        languages: &["rust"],
    },
    LanguageServerSpec {
        id: "go",
        name: "gopls",
        languages: &["go"],
    },
    LanguageServerSpec {
        id: "python",
        name: "Pyright",
        languages: &["python"],
    },
    LanguageServerSpec {
        id: "clangd",
        name: "clangd",
        languages: &["c", "cpp"],
    },
];

/// The server for a language; `None` when the board knows none.
pub fn language_server_for(language: &str) -> Option<&'static LanguageServerSpec> {
    LANGUAGE_SERVERS
        .iter()
        .find(|s| s.languages.contains(&language))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{GuideAnchor, GuideMessage};

    fn file(root: GuideRoot, path: &str) -> GuideFileRef {
        GuideFileRef {
            root,
            path: path.into(),
        }
    }

    #[test]
    fn file_refs() {
        let r = file(GuideRoot::Repo, "packages/a2ui/src/check.ts");
        assert_eq!(file_ref_text(&r), "repo:packages/a2ui/src/check.ts");
        assert_eq!(file_ref_of("repo:packages/a2ui/src/check.ts"), Some(r));
        assert_eq!(file_ref_of("work:a:b"), Some(file(GuideRoot::Work, "a:b")));
        for bad in ["repo:", "docs:x.md", ":x", "repo", "", "Repo:x", " repo:x"] {
            assert_eq!(file_ref_of(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn languages() {
        assert_eq!(language_of("src/x.ts"), Some("typescript"));
        assert_eq!(language_of("src/App.TSX"), Some("typescriptreact"));
        assert_eq!(language_of("a.b/Dockerfile"), Some("dockerfile"));
        assert_eq!(language_of("deploy/x.dockerfile"), Some("dockerfile"));
        assert_eq!(language_of("lib.rs"), Some("rust"));
        assert_eq!(language_of(".bashrc"), None);
        assert_eq!(language_of("x.sh"), Some("shellscript"));
        assert_eq!(language_of("a.ts/Makefile"), None);
        assert_eq!(language_of("README"), None);
        assert_eq!(language_of("x."), None);
        assert_eq!(language_of(""), None);
    }

    #[test]
    fn language_servers() {
        assert_eq!(
            language_server_for("javascriptreact").map(|s| s.id),
            Some("typescript")
        );
        assert_eq!(language_server_for("cpp").map(|s| s.name), Some("clangd"));
        assert_eq!(
            language_server_for("rust").map(|s| s.name),
            Some("rust-analyzer")
        );
        assert_eq!(language_server_for("markdown"), None);
    }

    fn read(meta: &str) -> EditorBlock {
        parse_editor_fence(meta).unwrap_or_else(|e| panic!("{meta:?} refused: {e}"))
    }

    fn refused(meta: &str) -> String {
        parse_editor_fence(meta).expect_err(meta)
    }

    // apps/server/src/learning/guideText.test.ts, "an editor fence".
    #[test]
    fn an_editor_fence_names_its_file_and_may_say_its_lines_height_title_and_readonly() {
        assert_eq!(
            read("repo:packages/a/src/x.ts"),
            EditorBlock {
                file: file(GuideRoot::Repo, "packages/a/src/x.ts"),
                lines: None,
                height: None,
                title: None,
                readonly: false,
            }
        );
        assert_eq!(
            read(r#"work:exercises/one.rs lines=4 height=12 readonly title="Try it""#),
            EditorBlock {
                file: file(GuideRoot::Work, "exercises/one.rs"),
                lines: Some(EditorLines { start: 4, end: 4 }),
                height: Some(12),
                title: Some("Try it".into()),
                readonly: true,
            }
        );
        let b = read(" \u{a0}repo:x.ts   lines=12-30\theight=3 title=a\"b c\"d \u{feff}");
        assert_eq!(b.lines, Some(EditorLines { start: 12, end: 30 }));
        assert_eq!(b.height, Some(3));
        assert_eq!(b.title.as_deref(), Some("ab cd"));
        // An unclosed quote is no part of a word: its words are read on their own.
        assert!(refused(r#"repo:x.ts title="Try it"#).ends_with(r#"not "title=""#));
        assert!(refused(r#"repo:x.ts title=""#).ends_with(r#"not "title=""#));
    }

    #[test]
    fn an_editor_fence_is_refused_with_what_it_takes() {
        assert!(refused("").contains("names its file first"));
        assert!(refused("docs:x.md").contains("names its file first"));
        assert!(refused("repo:../secrets").contains("isn't a path inside the repository"));
        assert!(refused("work:/etc/passwd").contains("isn't a path inside your folder"));
        assert!(refused("repo:x.ts lines=0-3").contains("lines is one line"));
        assert!(refused("repo:x.ts height=400").contains("height is a number of lines"));
        assert!(refused("repo:x.ts wide").contains(r#"not "wide""#));
        // And exactly so.
        assert_eq!(
            refused("  docs:x.md lines=1 "),
            "an editor names its file first, as repo:<path> (the project's repository) or work:<path> (your folder): \"docs:x.md lines=1\""
        );
        assert_eq!(
            refused("repo:a//b"),
            "\"a//b\" isn't a path inside the repository: no leading /, no .."
        );
        assert!(refused("repo:a/").contains("isn't a path inside"));
        assert_eq!(
            refused("repo:x height=2"),
            "height is a number of lines from 3 to 40: \"height=2\""
        );
        for bad in [
            "lines=",
            "lines=5-4",
            "lines=1-2-3",
            "lines=a",
            "lines=12345678",
            "lines=-3",
            "lines=+3",
        ] {
            assert_eq!(
                refused(&format!("repo:x {bad}")),
                format!("lines is one line (lines=12) or a range (lines=12-30), from 1: \"{bad}\"")
            );
        }
        for bad in ["height", "height=040x", "height=41", "height=1e1"] {
            assert!(
                refused(&format!("repo:x {bad}")).starts_with("height is"),
                "{bad}"
            );
        }
        assert_eq!(read("repo:x height=040").height, Some(40));
        assert_eq!(
            read("repo:x lines=0012-1234567").lines,
            Some(EditorLines {
                start: 12,
                end: 1234567
            })
        );
        for bad in ["readonly=yes", "title=", "Lines=3"] {
            assert_eq!(
                refused(&format!("repo:x {bad}")),
                format!("an editor takes lines=, height=, title=\"…\" and readonly, not \"{bad}\"")
            );
        }
    }

    #[test]
    fn words_are_as_javascripts_regex_finds_them() {
        assert_eq!(
            words(r#"a "b c"d e"f"g "h i"#),
            ["a", "b cd", "efg", "h", "i"]
        );
        assert_eq!(words(r#""" x"#), ["", "x"]);
        assert_eq!(words("  "), Vec::<String>::new());
        assert_eq!(words("é\u{2003}ü\u{85}ß"), ["é", "ü\u{85}ß"]);
    }

    fn comment(resolved: bool, by: &[GuideMessageBy]) -> GuideComment {
        GuideComment {
            id: "c-1".into(),
            subject_id: "s-1".into(),
            number: 1,
            page: "index".into(),
            quote: String::new(),
            anchor: GuideAnchor {
                before: None,
                file: None,
                start: None,
                end: None,
            },
            messages: by
                .iter()
                .map(|by| GuideMessage {
                    by: *by,
                    text: "x".into(),
                    at: "2026-11-30T00:00:00.000Z".into(),
                })
                .collect(),
            resolved,
            created_at: "2026-11-30T00:00:00.000Z".into(),
            updated_at: "2026-11-30T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn a_question_awaits_its_answer_while_the_user_spoke_last() {
        use GuideMessageBy::{Agent, User};
        assert!(awaits_answer(&comment(false, &[User])));
        assert!(awaits_answer(&comment(false, &[User, Agent, User])));
        assert!(!awaits_answer(&comment(false, &[User, Agent])));
        assert!(!awaits_answer(&comment(true, &[User])));
        assert!(!awaits_answer(&comment(false, &[])));
    }

    #[test]
    fn whitespace_as_javascript_has_it() {
        assert_eq!(js_trim("\u{feff} a \u{a0}\u{3000}"), "a");
        assert_eq!(js_trim("\u{85}a"), "\u{85}a");
    }
}
