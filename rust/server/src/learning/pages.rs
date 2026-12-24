//! A guide's pages as text: their fences, titles and names, what is wrong with one, and where a passage of one went.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::contract::types::{GuideAnchor, GuideFileRef, GuideRoot};

pub const DIR: &str = "guide";
pub const MAX_PAGES: usize = 40;
const PAGE_WORDS: usize = 2_000;
const PAGE_MAX: usize = 200_000;
const EDITOR_FENCE: &str = "editor";
const ANSWER_FENCE: &str = "answer";
const EDITOR_LINES: std::ops::RangeInclusive<usize> = 3..=40;

pub fn file_ref(r: &GuideFileRef) -> String {
    format!("{}:{}", r.root, r.path)
}

/// Text between fences, with what follows the first one's ticks and the line it is on.
#[derive(Clone, Debug, PartialEq)]
struct Fence {
    lang: String,
    meta: String,
    line: usize,
    body: Vec<String>,
}

/// The ticks a line opens with, if it is a fence, and what follows them.
fn ticks(line: &str) -> Option<(&str, &str)> {
    let inside = line.trim_start_matches(' ');
    let first = inside.chars().next().filter(|c| matches!(c, '`' | '~') && line.len() - inside.len() <= 3)?;
    let after = inside.trim_start_matches(first);
    let ticks = &inside[..inside.len() - after.len()];
    (ticks.len() >= 3).then_some((ticks, after))
}
fn fences(markdown: &str) -> Vec<Fence> {
    let mut all = vec![];
    let mut open: Option<(&str, Fence)> = None;
    for (i, line) in markdown.split('\n').enumerate() {
        match (&mut open, ticks(line)) {
            (None, Some((marker, after))) => {
                let after = after.trim();
                let lang = &after[..after.find(|c: char| c.is_whitespace() || c == '`').unwrap_or(after.len())];
                let meta = after[lang.len()..].trim().to_owned();
                open = Some((marker, Fence { lang: lang.to_owned(), meta, line: i + 1, body: vec![] }));
            }
            (None, None) => {}
            (Some((marker, _)), Some((t, after))) if after.trim().is_empty() && t[..1] == marker[..1] && t.len() >= marker.len() => {
                all.extend(open.take().map(|(_, fence)| fence));
            }
            (Some((_, fence)), _) => fence.body.push(line.to_owned()),
        }
    }
    all.extend(open.map(|(_, fence)| fence));
    all
}
/// The page without its fences.
fn prose(markdown: &str) -> String {
    let inside: HashSet<usize> = fences(markdown).iter().flat_map(|f| f.line..=f.line + f.body.len() + 1).collect();
    markdown.split('\n').enumerate().filter(|(i, _)| !inside.contains(&(i + 1))).map(|(_, l)| l).collect::<Vec<_>>().join("\n")
}

pub fn title(markdown: &str) -> Option<String> {
    prose(markdown).lines().find_map(|line| {
        let inside = line.trim_start_matches(' ');
        let rest = inside.strip_prefix('#').filter(|r| line.len() - inside.len() <= 3 && r.starts_with([' ', '\t']))?.trim();
        let bare = rest.trim_end_matches('#').trim();
        (!bare.is_empty()).then(|| bare.to_owned())
    })
}
pub fn words(markdown: &str) -> usize {
    markdown.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// The page that a file under `guide/` is, if its name can be one.
pub fn path_of(file: &str) -> Option<String> {
    let path = file.strip_suffix(".md")?;
    let is_part = |p: &str| p.starts_with(|c: char| c.is_ascii_alphanumeric()) && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    path.split('/').all(is_part).then(|| path.to_owned())
}
/// The pages in the order they are given, and those left out: index first and then by name, when none is given.
pub fn order(found: &[String], given: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    if given.is_empty() {
        let mut pages = found.to_vec();
        pages.sort_by_key(|p| (p != "index", p.to_lowercase(), p.clone()));
        return Ok((pages, vec![]));
    }
    let mut pages: Vec<String> = vec![];
    for raw in given {
        let path = raw.trim();
        let path = path.strip_suffix(".md").unwrap_or(path);
        if !found.iter().any(|p| p == path) {
            let there = if found.is_empty() { "no pages".into() } else { found.join(", ") };
            return Err(format!("pages lists \"{raw}\", and {DIR}/{path}.md isn't there (it has {there})"));
        }
        if pages.iter().any(|p| p == path) {
            return Err(format!("pages lists \"{path}\" twice"));
        }
        pages.push(path.to_owned());
    }
    let left = found.iter().filter(|p| !pages.contains(p)).cloned().collect();
    Ok((pages, left))
}

/// An editor on a page: its file, and the lines of it that are shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Editor {
    pub file: GuideFileRef,
    pub lines: Option<(usize, usize)>,
}

fn whole(text: &str) -> Option<usize> {
    (text.len() <= 7 && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}
fn file_of(text: &str) -> Option<GuideFileRef> {
    let (root, path) = text.split_once(':')?;
    (!path.is_empty()).then_some(GuideFileRef { root: GuideRoot::read(root)?, path: path.to_owned() })
}
fn editor(meta: &str) -> Result<Editor, String> {
    let mut quoted = false;
    let is_space = |c: char| {
        quoted ^= c == '"';
        c.is_whitespace() && !quoted
    };
    let mut given = meta.trim().split(is_space).filter(|w| !w.is_empty()).map(|w| w.replace('"', ""));
    let named = "an editor names its file first, as repo:<path> (the project's repository) or work:<path> (your folder)";
    let file = given.next().and_then(|w| file_of(&w)).ok_or_else(|| format!("{named}: \"{}\"", meta.trim()))?;
    if file.path.split('/').any(|part| part.is_empty() || part == "..") {
        let inside = if file.root == GuideRoot::Repo { "the repository" } else { "your folder" };
        return Err(format!("\"{}\" isn't a path inside {inside}: no leading /, no ..", file.path));
    }
    let mut lines = None;
    for word in given {
        match word.split_once('=') {
            None if word == "readonly" => {}
            Some(("title", title)) if !title.is_empty() => {}
            Some(("height", n)) => {
                whole(n)
                    .filter(|n| EDITOR_LINES.contains(n))
                    .ok_or_else(|| format!("height is a number of lines from {} to {}: \"{word}\"", EDITOR_LINES.start(), EDITOR_LINES.end()))?;
            }
            Some(("lines", range)) => {
                let (from, to) = range.split_once('-').unwrap_or((range, range));
                let read = whole(from).zip(whole(to)).filter(|(from, to)| *from >= 1 && to >= from);
                lines = Some(read.ok_or_else(|| format!("lines is one line (lines=12) or a range (lines=12-30), from 1: \"{word}\""))?);
            }
            _ => return Err(format!("an editor takes lines=, height=, title=\"…\" and readonly, not \"{word}\"")),
        }
    }
    Ok(Editor { file, lines })
}

/// What a page has and what is wrong with it: an error stops the guide from being published.
#[derive(Debug, Default)]
pub struct Checked {
    /// Each with the line it is on.
    pub editors: Vec<(usize, Editor)>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}
pub fn check(path: &str, markdown: &str) -> Checked {
    static COMPONENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?(Details|Callout|Tabs|Tab|Steps|Approval)\b").expect("a pattern"));
    let Checked { mut editors, mut errors, mut warnings } = Checked::default();
    if markdown.trim().is_empty() {
        errors.push(format!("{path}.md is empty"));
    }
    let long = markdown.chars().count();
    if long > PAGE_MAX {
        errors.push(format!("{path}.md is {long} characters: a page is {PAGE_MAX} at most, so split it"));
    }
    for fence in fences(markdown) {
        let at = format!("{path}.md:{}", fence.line);
        let is_blank = fence.body.iter().all(|l| l.trim().is_empty());
        match fence.lang.as_str() {
            EDITOR_FENCE => match editor(&fence.meta) {
                Err(why) => errors.push(format!("{at}: {why}")),
                Ok(read) => {
                    editors.push((fence.line, read));
                    if !is_blank {
                        warnings.push(format!("{at}: an editor shows its file, so what is written inside its fence isn't shown"));
                    }
                }
            },
            ANSWER_FENCE if is_blank => warnings.push(format!("{at}: an answer fence with nothing in it")),
            _ => {}
        }
    }
    if title(markdown).is_none() {
        warnings.push(format!("{path}.md has no \"# Title\" heading: it's listed as \"{path}\""));
    }
    if let Some(tag) = COMPONENT.captures(&prose(markdown)) {
        warnings.push(format!("{path}.md has <{}>, a Docs component, which isn't drawn here: fold an answer with an {ANSWER_FENCE} fence", &tag[1]));
    }
    let words = words(markdown);
    if words > PAGE_WORDS {
        warnings.push(format!("{path}.md is {words} words: a page reads in ten minutes at about 1,500, so think of splitting it"));
    }
    Checked { editors, errors, warnings }
}

/// A page as a question's passage is looked for on it.
pub struct PageText<'a> {
    pub path: &'a str,
    pub content: &'a str,
    pub files: &'a [String],
}
/// The page that has a question's passage now, or the first when none does.
pub fn home<'a>(quote: &str, anchor: &GuideAnchor, pages: &[PageText<'a>]) -> Option<&'a str> {
    let bare = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace() && !"*_`~".contains(*c)).collect() };
    let first = pages.first()?.path;
    if let Some(file) = anchor.file.as_ref().map(file_ref) {
        return Some(pages.iter().find(|p| p.files.contains(&file)).map_or(first, |p| p.path));
    }
    let quote = bare(quote);
    if quote.is_empty() {
        return Some(first);
    }
    let texts: Vec<String> = pages.iter().map(|p| bare(p.content)).collect();
    let having = |text: &str| texts.iter().position(|t| t.contains(text));
    let before = bare(anchor.before.as_deref().unwrap_or_default());
    let exact = if before.is_empty() { None } else { having(&(before + &quote)) };
    Some(exact.or_else(|| having(&quote)).map_or(first, |i| pages[i].path))
}

/// The language of a file, as editors and language servers name it.
pub fn language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or_default().to_lowercase();
    if name == "dockerfile" {
        return Some("dockerfile");
    }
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
        "java" => "java",
        "kt" => "kotlin",
        "rb" => "ruby",
        "php" => "php",
        "cs" => "csharp",
        "swift" => "swift",
        "lua" => "lua",
        "zig" => "zig",
        "json" | "jsonc" => "json",
        "md" | "mdx" => "markdown",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "html" => "html",
        "css" => "css",
        "scss" => "scss",
        "sql" => "sql",
        "sh" | "bash" | "zsh" => "shellscript",
        "xml" => "xml",
        "dockerfile" => "dockerfile",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "# How a chart runs\n\nA chart starts in its first state.\n\n```ts\n# not a title\nconst a = 1\n```\n\n\
        ```editor repo:src/run.ts lines=3-9 title=\"The loop\"\n```\n\n~~~answer\nThe **first** one.\n~~~";

    #[test]
    fn a_page_has_fences_a_title_and_words() {
        let of = |text: &str| -> Vec<String> { fences(text).iter().map(|f| format!("{}|{}|{}|{}", f.lang, f.meta, f.line, f.body.join("\n"))).collect() };
        let told = ["ts||5|# not a title\nconst a = 1", "editor|repo:src/run.ts lines=3-9 title=\"The loop\"|10|", "answer||13|The **first** one."];
        assert_eq!(of(PAGE), told);
        assert_eq!(of("````md\n```ts\nx\n```\n````\n```js\nopen"), ["md||1|```ts\nx\n```", "js||6|open"]);
        assert_eq!(title(PAGE).as_deref(), Some("How a chart runs"));
        assert_eq!(title("```md\n# In a fence\n```\n\nNo heading."), None);
        assert_eq!(title("Intro\n\n#   Spaced   ##\n").as_deref(), Some("Spaced"));
        assert_eq!(words("One two, three — 4."), 4);
        let paths = ["index.md", "ideas/how-it-runs.md", "notes.txt", "a page.md", "../escape.md"].map(path_of);
        assert_eq!(paths, [Some("index".into()), Some("ideas/how-it-runs".into()), None, None, None]);
    }

    #[test]
    fn pages_are_ordered() {
        let own = |all: &[&str]| -> Vec<String> { all.iter().map(|p| (*p).to_owned()).collect() };
        assert_eq!(order(&own(&["walkthrough", "index", "idea"]), &[]), Ok((own(&["index", "idea", "walkthrough"]), vec![])));
        assert_eq!(order(&own(&["a", "index", "b"]), &own(&["b", "index.md"])), Ok((own(&["b", "index"]), own(&["a"]))));
        assert!(order(&own(&["index"]), &own(&["index", "gone"])).unwrap_err().contains("guide/gone.md isn't there"));
        assert!(order(&own(&["index"]), &own(&["index", "index"])).unwrap_err().contains("twice"));
    }

    #[test]
    fn a_page_is_checked() {
        let good = check("run", PAGE);
        assert!(good.errors.is_empty() && good.warnings.is_empty());
        let file = GuideFileRef { root: GuideRoot::Repo, path: "src/run.ts".into() };
        assert_eq!(good.editors, [(10, Editor { file, lines: Some((3, 9)) })]);
        let page = "No title.\n\n```editor src/run.ts\n```\n\n```editor repo:a.ts lines=9-3\n```\n\n<Details>old</Details>\n\n```editor work:e.ts\nbody\n```\n";
        let bad = check("x", page);
        assert!(bad.errors[0].starts_with("x.md:3: an editor names its file first") && bad.errors[1].starts_with("x.md:6: lines is one line"));
        let starts = ["x.md:11: an editor shows", "x.md has no \"# Title\"", "x.md has <Details>, a Do"];
        assert!(bad.errors.len() == 2 && bad.warnings.len() == 3 && bad.warnings.iter().zip(starts).all(|(w, s)| w.starts_with(s)), "{bad:?}");
        assert_eq!(check("e", "  \n").errors, ["e.md is empty"]);
    }

    #[test]
    fn an_editor_says_what_it_shows() {
        let full = editor("work:exercises/one.rs lines=4 height=12 readonly title=\"Try it\"").unwrap();
        assert_eq!((file_ref(&full.file).as_str(), full.lines), ("work:exercises/one.rs", Some((4, 4))));
        let refused = [
            ("", "names its file first"),
            ("docs:x.md", "names its file first"),
            ("repo:../secrets", "isn't a path inside the repository"),
            ("work:/etc/passwd", "isn't a path inside your folder"),
            ("repo:x.ts lines=0-3", "lines is one line"),
            ("repo:x.ts lines=1-2-3", "lines is one line"),
            ("repo:x.ts height=400", "height is a number of lines"),
            ("repo:x.ts wide", "not \"wide\""),
        ];
        for (meta, why) in refused {
            assert!(editor(meta).unwrap_err().contains(why), "{meta}");
        }
    }

    #[test]
    fn a_passage_is_found_again() {
        let files = [vec![], vec!["repo:src/run.ts".to_owned()], vec!["work:exercises/end.ts".to_owned()]];
        let contents = [
            ("index", "# The language\n\nA chart has states."),
            ("running", "# Running\n\nEvents move a chart from **state** to `state`."),
            ("ending", "# Ending\n\nA chart ends in its last state."),
        ];
        let pages: Vec<PageText<'_>> = contents.iter().zip(&files).map(|((path, content), files)| PageText { path, content, files }).collect();
        let quoted = |quote: &str, before: Option<&str>| home(quote, &GuideAnchor { before: before.map(str::to_owned), ..GuideAnchor::default() }, &pages);
        assert_eq!([quoted("from state to state", None), quoted("its last state", None)], [Some("running"), Some("ending")]);
        assert_eq!([quoted("state", Some("ends in its last ")), quoted("state", None)], [Some("ending"), Some("index")]);
        assert_eq!([quoted("words that were rewritten", None), quoted("", None)], [Some("index"); 2]);
        let on = |file: &str| home("x", &GuideAnchor { file: file_of(file), ..GuideAnchor::default() }, &pages);
        assert_eq!([on("work:exercises/end.ts"), on("repo:src/gone.ts")], [Some("ending"), Some("index")]);
        assert_eq!(home("x", &GuideAnchor::default(), &[]), None);
    }

    #[test]
    fn files_have_languages() {
        assert_eq!(
            [language("a/b.TS"), language("x/Dockerfile"), language("Makefile"), language("a.b/none")],
            [Some("typescript"), Some("dockerfile"), None, None]
        );
    }
}
