//! What a guide's pages are read for when they're published (apps/server/src/learning/guideText.ts; HE-137): their
//! names, their titles, their fences. Pure.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use huntaway_protocol::contracts::{ANSWER_FENCE, EDITOR_FENCE, GuideAnchor};
use huntaway_protocol::domain::learning_guide::{EditorBlock, file_ref_text, parse_editor_fence};
use regex::Regex;

use crate::js;

/// The folder of a learning thread's own folder its guide's pages are written in, one `.md` file each.
pub const GUIDE_DIR: &str = "guide";

/// The longest a page reads comfortably, in words (code included): a longer one is published with a warning.
pub const PAGE_WORDS: usize = 2_000;

/// The most pages a guide has, and the longest one may be, in characters (UTF-16 units).
pub const MAX_PAGES: usize = 40;
pub const PAGE_MAX: usize = 200_000;

/// A fenced block of a page: what follows its ticks (`editor`), the rest of that line, the line it starts on (from 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Fence {
    pub lang: String,
    pub meta: String,
    pub line: usize,
    pub body: String,
}

// JavaScript's `.` is anything but a line terminator (\n, \r, U+2028, U+2029).
static OPEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)\s*([^\n\r\u{2028}\u{2029}]*)$").unwrap()
});
static CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})\s*$").unwrap());
static TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?mR)^ {0,3}#[ \t]+([^\n\r\u{2028}\u{2029}]+?)[ \t]*#*[ \t]*$").unwrap()
});
static WORDY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]").unwrap());
static SEGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());
static DOCS_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"</?(Details|Callout|Tabs|Tab|Steps|Approval)\b").unwrap());
static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s*_`~]+").unwrap());

/// A page's fenced blocks, in order. One left open runs to the page's end, as Markdown has it.
pub fn fences_of(markdown: &str) -> Vec<Fence> {
    struct Open {
        marker: String,
        lang: String,
        meta: String,
        line: usize,
        body: Vec<String>,
    }
    let mut fences = vec![];
    let mut open: Option<Open> = None;
    for (i, line) in markdown.split('\n').enumerate() {
        let Some(o) = &mut open else {
            if let Some(m) = OPEN.captures(line) {
                open = Some(Open {
                    marker: m[1].to_owned(),
                    lang: m.get(2).map_or("", |x| x.as_str()).to_owned(),
                    meta: js::trim(m.get(3).map_or("", |x| x.as_str())).to_owned(),
                    line: i + 1,
                    body: vec![],
                });
            }
            continue;
        };
        let closes = CLOSE.captures(line).is_some_and(|c| {
            let m = &c[1];
            m.as_bytes()[0] == o.marker.as_bytes()[0] && m.len() >= o.marker.len()
        });
        if closes {
            let o = open.take().expect("open");
            fences.push(Fence {
                lang: o.lang,
                meta: o.meta,
                line: o.line,
                body: o.body.join("\n"),
            });
        } else {
            o.body.push(line.to_owned());
        }
    }
    if let Some(o) = open {
        fences.push(Fence {
            lang: o.lang,
            meta: o.meta,
            line: o.line,
            body: o.body.join("\n"),
        });
    }
    fences
}

/// A page without its fenced blocks: its prose.
fn prose_of(markdown: &str) -> String {
    let mut in_fence = HashSet::new();
    for f in fences_of(markdown) {
        let length = if f.body.is_empty() {
            0
        } else {
            f.body.split('\n').count()
        };
        for n in f.line..=f.line + length + 1 {
            in_fence.insert(n);
        }
    }
    markdown
        .split('\n')
        .enumerate()
        .filter(|(i, _)| !in_fence.contains(&(i + 1)))
        .map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A page's title: its first `# heading` outside a fence; None when it has none.
pub fn title_of(markdown: &str) -> Option<String> {
    let prose = prose_of(markdown);
    let title = TITLE
        .captures(&prose)
        .and_then(|c| c.get(1).map(|m| js::trim(m.as_str()).to_owned()))
        .unwrap_or_default();
    (!title.is_empty()).then_some(title)
}

/// How many words a page has, its code included.
pub fn words_in(markdown: &str) -> usize {
    markdown
        .split(js::is_space)
        .filter(|w| WORDY.is_match(w))
        .count()
}

/// A page's path from its file under the guide's folder (`ideas/charts.md` → `ideas/charts`); None for one that is
/// no page.
pub fn page_path_of(file: &str) -> Option<String> {
    let path = file.strip_suffix(".md")?;
    path.split('/')
        .all(|part| SEGMENT.is_match(part))
        .then(|| path.to_owned())
}

/// A character's place in ICU's root collation, roughly: punctuation and symbols, then digits, then letters (which
/// compare without their case first).
fn collation_key(c: char) -> (u8, u32) {
    const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    if let Some(i) = PUNCTUATION.find(c) {
        (0, i as u32)
    } else if c.is_ascii_digit() {
        (1, c as u32)
    } else {
        (2, c.to_lowercase().next().unwrap_or(c) as u32)
    }
}

/// `a.localeCompare(b)` for page names, as ICU's root collation orders them: by the characters' primary order, then
/// lower case before upper.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    let primary = |s: &str| s.chars().map(collation_key).collect::<Vec<_>>();
    primary(a).cmp(&primary(b)).then_with(|| {
        // Lower case first, as ICU's tertiary level has it.
        let flip = |s: &str| {
            s.chars()
                .map(|c| if c.is_uppercase() { 1u8 } else { 0 })
                .collect::<Vec<_>>()
        };
        flip(a).cmp(&flip(b))
    })
}

/// A guide's pages in reading order, and those left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Ordered {
    pub pages: Vec<String>,
    pub left: Vec<String>,
}

/// The guide's pages in reading order: as `given` lists them (each must be there; those it leaves out aren't
/// published), else `index` first and the rest by name.
pub fn order_pages(found: &[String], given: Option<&[String]>) -> Result<Ordered, String> {
    let given = given.unwrap_or(&[]);
    if given.is_empty() {
        let mut rest: Vec<String> = found.iter().filter(|p| *p != "index").cloned().collect();
        rest.sort_by(|a, b| locale_compare(a, b));
        let mut pages = vec![];
        if found.iter().any(|p| p == "index") {
            pages.push("index".to_owned());
        }
        pages.extend(rest);
        return Ok(Ordered {
            pages,
            left: vec![],
        });
    }
    let mut pages: Vec<String> = vec![];
    for raw in given {
        let trimmed = js::trim(raw);
        let path = trimmed.strip_suffix(".md").unwrap_or(trimmed).to_owned();
        if !found.contains(&path) {
            let has = if found.is_empty() {
                "no pages".to_owned()
            } else {
                found.join(", ")
            };
            return Err(format!(
                "pages lists \"{raw}\", and {GUIDE_DIR}/{path}.md isn't there (it has {has})"
            ));
        }
        if pages.contains(&path) {
            return Err(format!("pages lists \"{path}\" twice"));
        }
        pages.push(path);
    }
    let left = found
        .iter()
        .filter(|p| !pages.contains(p))
        .cloned()
        .collect();
    Ok(Ordered { pages, left })
}

/// An `editor` fence of a page, read, with the line it's on.
#[derive(Debug, Clone, PartialEq)]
pub struct PageEditor {
    pub line: usize,
    pub block: EditorBlock,
}

/// What a page's text says of itself: its editors, what stops it being published, and what to look at again.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageCheck {
    pub editors: Vec<PageEditor>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// A page's own checks (its files are the service's to look for). `path` names it in what is said.
pub fn check_page(path: &str, markdown: &str) -> PageCheck {
    let mut out = PageCheck::default();
    let at = |line: usize| format!("{path}.md:{line}");
    if js::trim(markdown).is_empty() {
        out.errors.push(format!("{path}.md is empty"));
    }
    let length = js::len(markdown);
    if length > PAGE_MAX {
        out.errors.push(format!(
            "{path}.md is {length} characters: a page is {PAGE_MAX} at most, so split it"
        ));
    }
    for fence in fences_of(markdown) {
        if fence.lang == EDITOR_FENCE {
            match parse_editor_fence(&fence.meta) {
                Err(why) => out.errors.push(format!("{}: {why}", at(fence.line))),
                Ok(block) => {
                    out.editors.push(PageEditor {
                        line: fence.line,
                        block,
                    });
                    if !js::trim(&fence.body).is_empty() {
                        out.warnings.push(format!(
                            "{}: an editor shows its file, so what is written inside its fence isn't shown",
                            at(fence.line)
                        ));
                    }
                }
            }
        } else if fence.lang == ANSWER_FENCE && js::trim(&fence.body).is_empty() {
            out.warnings.push(format!(
                "{}: an answer fence with nothing in it",
                at(fence.line)
            ));
        }
    }
    let prose = prose_of(markdown);
    if title_of(markdown).is_none() {
        out.warnings.push(format!(
            "{path}.md has no \"# Title\" heading: it's listed as \"{path}\""
        ));
    }
    // Docs' components, which a guide had while it was a Docs document: not drawn here.
    if let Some(tag) = DOCS_TAG.captures(&prose) {
        out.warnings.push(format!(
            "{path}.md has <{}>, a Docs component, which isn't drawn here: fold an answer with an {ANSWER_FENCE} fence",
            &tag[1]
        ));
    }
    let words = words_in(markdown);
    if words > PAGE_WORDS {
        out.warnings.push(format!(
            "{path}.md is {words} words: a page reads in ten minutes at about 1,500, so think of splitting it"
        ));
    }
    out
}

/// A page as a question is looked for in it: its path, its Markdown, and the files its editors are on.
#[derive(Debug, Clone, PartialEq)]
pub struct PageText {
    pub path: String,
    pub content: String,
    pub files: Vec<String>,
}

/// Text as a passage is compared: without white space, and without the marks Markdown puts around words.
fn bare(text: &str) -> String {
    BARE.replace_all(text, "").into_owned()
}

/// The page a question goes to when its own is taken out of the guide (renamed, merged into another, left out): the
/// one that has its editor's file, or its passage (after the words that came before it, else anywhere); else the
/// guide's first page. None for a guide with no pages.
pub fn home_of(quote: &str, anchor: &GuideAnchor, pages: &[PageText]) -> Option<String> {
    let first = pages.first()?;
    if let Some(file) = &anchor.file {
        let name = file_ref_text(file);
        return Some(
            pages
                .iter()
                .find(|p| p.files.contains(&name))
                .unwrap_or(first)
                .path
                .clone(),
        );
    }
    let quote = bare(quote);
    if quote.is_empty() {
        return Some(first.path.clone());
    }
    let before = bare(anchor.before.as_deref().unwrap_or(""));
    let texts: Vec<String> = pages.iter().map(|p| bare(&p.content)).collect();
    let exact = if before.is_empty() {
        None
    } else {
        let whole = format!("{before}{quote}");
        texts.iter().position(|t| t.contains(&whole))
    };
    let at = exact.or_else(|| texts.iter().position(|t| t.contains(&quote)));
    Some(at.map_or(first, |i| &pages[i]).path.clone())
}

#[cfg(test)]
mod tests {
    //! guideText.test.ts.
    use super::*;
    use huntaway_protocol::contracts::{GuideFileRef, GuideRoot};
    use huntaway_protocol::domain::learning_guide::EditorLines;

    const PAGE: &str = "# How a chart runs\n\nA chart starts in its first state.\n\n```ts\n# not a title\nconst a = 1\n```\n\n```editor repo:src/run.ts lines=3-9 title=\"The loop\"\n```\n\n~~~answer\nThe **first** one.\n~~~";

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn fences_in_order() {
        let got: Vec<(String, String, usize, String)> = fences_of(PAGE)
            .into_iter()
            .map(|f| (f.lang, f.meta, f.line, f.body))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "ts".into(),
                    "".into(),
                    5,
                    "# not a title\nconst a = 1".into()
                ),
                (
                    "editor".into(),
                    "repo:src/run.ts lines=3-9 title=\"The loop\"".into(),
                    10,
                    "".into()
                ),
                ("answer".into(), "".into(), 13, "The **first** one.".into()),
            ]
        );
        let got: Vec<(String, String)> = fences_of("````md\n```ts\nx\n```\n````\n```js\nopen")
            .into_iter()
            .map(|f| (f.lang, f.body))
            .collect();
        assert_eq!(
            got,
            vec![
                ("md".into(), "```ts\nx\n```".into()),
                ("js".into(), "open".into())
            ]
        );
    }

    #[test]
    fn title_and_words() {
        assert_eq!(title_of(PAGE).as_deref(), Some("How a chart runs"));
        assert_eq!(title_of("```md\n# In a fence\n```\n\nNo heading."), None);
        assert_eq!(
            title_of("Intro\n\n#   Spaced   ##\n").as_deref(),
            Some("Spaced")
        );
        assert_eq!(words_in("One two, three — 4."), 4);
    }

    #[test]
    fn named_for_its_file() {
        assert_eq!(page_path_of("index.md").as_deref(), Some("index"));
        assert_eq!(
            page_path_of("ideas/how-it-runs.md").as_deref(),
            Some("ideas/how-it-runs")
        );
        assert_eq!(page_path_of("notes.txt"), None);
        assert_eq!(page_path_of("a page.md"), None);
        assert_eq!(page_path_of("../escape.md"), None);
    }

    #[test]
    fn ordered() {
        assert_eq!(
            order_pages(&s(&["walkthrough", "index", "idea"]), None).unwrap(),
            Ordered {
                pages: s(&["index", "idea", "walkthrough"]),
                left: vec![]
            }
        );
        assert_eq!(
            order_pages(&s(&["a", "index", "b"]), Some(&s(&["b", "index.md"]))).unwrap(),
            Ordered {
                pages: s(&["b", "index"]),
                left: s(&["a"])
            }
        );
        assert!(
            order_pages(&s(&["index"]), Some(&s(&["index", "gone"])))
                .unwrap_err()
                .contains("guide/gone.md isn't there")
        );
        assert!(
            order_pages(&s(&["index"]), Some(&s(&["index", "index"])))
                .unwrap_err()
                .contains("twice")
        );
        // ICU's order: punctuation before digits before letters, case after.
        let mut names = s(&["b", "a-b", "a_b", "A", "a", "a1", "ab"]);
        names.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(names, s(&["a", "A", "a_b", "a-b", "a1", "ab", "b"]));
    }

    #[test]
    fn checked() {
        let good = check_page("run", PAGE);
        assert!(
            good.errors.is_empty() && good.warnings.is_empty(),
            "{good:?}"
        );
        assert_eq!(good.editors.len(), 1);
        let e = &good.editors[0];
        assert_eq!(e.line, 10);
        assert_eq!(
            e.block.file,
            GuideFileRef {
                root: GuideRoot::Repo,
                path: "src/run.ts".into()
            }
        );
        assert_eq!(e.block.lines, Some(EditorLines { start: 3, end: 9 }));
        assert_eq!(e.block.title.as_deref(), Some("The loop"));
        let bad = check_page(
            "x",
            "No title.\n\n```editor src/run.ts\n```\n\n```editor repo:a.ts lines=9-3\n```\n\n<Details>old</Details>\n\n```editor work:e.ts\nbody\n```\n",
        );
        assert_eq!(bad.errors.len(), 2, "{bad:?}");
        assert!(bad.errors[0].contains("x.md:3: an editor names its file first"));
        assert!(bad.errors[1].contains("x.md:6: lines is one line"));
        let heads: Vec<String> = bad
            .warnings
            .iter()
            .map(|w| w.chars().take(24).collect())
            .collect();
        assert_eq!(
            heads,
            s(&[
                "x.md:11: an editor shows",
                "x.md has no \"# Title\" he",
                "x.md has <Details>, a Do"
            ])
        );
        assert_eq!(check_page("e", "  \n").errors, s(&["e.md is empty"]));
    }

    fn pages() -> Vec<PageText> {
        vec![
            PageText {
                path: "index".into(),
                content: "# The language\n\nA chart has states.".into(),
                files: vec![],
            },
            PageText {
                path: "running".into(),
                content: "# Running\n\nEvents move a chart from **state** to `state`.".into(),
                files: s(&["repo:src/run.ts"]),
            },
            PageText {
                path: "ending".into(),
                content: "# Ending\n\nA chart ends in its last state.".into(),
                files: s(&["work:exercises/end.ts"]),
            },
        ]
    }

    fn anchor(before: Option<&str>, file: Option<(GuideRoot, &str)>) -> GuideAnchor {
        GuideAnchor {
            before: before.map(str::to_owned),
            file: file.map(|(root, path)| GuideFileRef {
                root,
                path: path.into(),
            }),
            start: None,
            end: None,
        }
    }

    #[test]
    fn a_question_goes_where_its_passage_is() {
        let p = pages();
        assert_eq!(
            home_of("from state to state", &anchor(None, None), &p).as_deref(),
            Some("running")
        );
        assert_eq!(
            home_of("its last state", &anchor(None, None), &p).as_deref(),
            Some("ending")
        );
        assert_eq!(
            home_of("state", &anchor(Some("ends in its last "), None), &p).as_deref(),
            Some("ending")
        );
        assert_eq!(
            home_of("state", &anchor(None, None), &p).as_deref(),
            Some("index")
        );
    }

    #[test]
    fn a_question_goes_to_its_editors_page_or_the_first() {
        let p = pages();
        assert_eq!(
            home_of(
                "x",
                &anchor(None, Some((GuideRoot::Work, "exercises/end.ts"))),
                &p
            )
            .as_deref(),
            Some("ending")
        );
        assert_eq!(
            home_of(
                "x",
                &anchor(None, Some((GuideRoot::Repo, "src/gone.ts"))),
                &p
            )
            .as_deref(),
            Some("index")
        );
        assert_eq!(
            home_of("words that were rewritten", &anchor(None, None), &p).as_deref(),
            Some("index")
        );
        assert_eq!(
            home_of("", &anchor(None, None), &p).as_deref(),
            Some("index")
        );
        assert_eq!(home_of("x", &anchor(None, None), &[]), None);
    }
}
