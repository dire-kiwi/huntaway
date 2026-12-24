//! A subject's guide: its pages in blocks, and where what was asked of them belongs
//! (apps/web/src/components/learning/guide: GuideView.tsx, anchors.ts).

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::editors::FileRef;

pub const QUOTE_MOST: usize = 2000;
/// As much of what is before a quote as says where it is.
const BEFORE: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Page {
    pub path: String,
    pub title: String,
    pub content: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Message {
    /// `user` or `agent`.
    pub by: String,
    pub text: String,
    pub at: String,
}

/// Where on its page a question was asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Anchor {
    pub before: Option<String>,
    pub file: Option<FileRef>,
    pub start: Option<usize>,
    pub end: Option<usize>,
}

impl Anchor {
    pub fn payload(&self) -> Value {
        let mut all = Map::new();
        if let Some(before) = self.before.as_ref().filter(|b| !b.is_empty()) {
            all.insert("before".into(), before.as_str().into());
        }
        if let Some(file) = &self.file {
            all.insert("file".into(), file.payload());
        }
        for (name, line) in [("start", self.start), ("end", self.end)] {
            if let Some(line) = line {
                all.insert(name.into(), json!(line));
            }
        }
        Value::Object(all)
    }

    /// The file and the lines of it: `repo:src/a.ts:3-9`.
    pub fn said(&self) -> Option<String> {
        let lines = match (self.start, self.end) {
            (None, _) => String::new(),
            (Some(from), Some(to)) if to != from => format!(":{from}-{to}"),
            (Some(from), _) => format!(":{from}"),
        };
        Some(format!("{}{lines}", self.file.as_ref()?.said()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Comment {
    pub id: String,
    pub number: u32,
    pub page: String,
    pub quote: String,
    pub anchor: Anchor,
    pub messages: Vec<Message>,
    pub resolved: bool,
}

impl Comment {
    pub fn awaits_answer(&self) -> bool {
        !self.resolved && self.messages.last().is_some_and(|m| m.by == "user")
    }
}

/// `learning.guide`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Guide {
    pub pages: Vec<Page>,
    pub comments: Vec<Comment>,
}

impl Guide {
    /// The page at `path`, or the first when there is none.
    pub fn at(&self, path: &str) -> Option<usize> {
        self.pages.iter().position(|p| p.path == path).or_else(|| (!self.pages.is_empty()).then_some(0))
    }

    /// What was asked on a page. The first has what was asked on those that are gone.
    pub fn asked(&self, page: usize) -> Vec<&Comment> {
        let of = |c: &&Comment| self.pages.iter().position(|p| p.path == c.page).unwrap_or(0) == page;
        self.comments.iter().filter(of).collect()
    }

    pub fn waits(&self, path: &str) -> bool {
        self.comments.iter().any(|c| c.page == path && c.awaits_answer())
    }
}

/// `text` on one line, `most` characters of it.
pub fn brief(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).chain(['…']).collect()
}

/// A part of a page that stands by itself, with where its text is in the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block<'a> {
    Text(&'a str),
    /// What its fence says of the editor.
    Editor(&'a str),
    /// What is shown once it is asked for.
    Answer(String),
    Diagram(&'a str),
}

/// A fence that a line opens: its mark, how long it is, how far in it is, and what it says after it.
fn fence(line: &str) -> Option<(u8, usize, usize, &str)> {
    let bare = line.trim_start_matches(' ');
    let deep = line.len() - bare.len();
    let mark = bare.bytes().next().filter(|b| matches!(b, b'`' | b'~'))?;
    let long = bare.bytes().take_while(|b| *b == mark).count();
    let info = bare[long..].trim();
    (long >= 3 && deep <= 3 && !(mark == b'`' && info.contains('`'))).then_some((mark, long, deep, info))
}

fn is_rule(line: &str) -> bool {
    let bare: String = line.split_whitespace().collect();
    line.len() - line.trim_start().len() <= 3 && bare.len() >= 3 && ["-", "*", "_"].iter().any(|mark| bare.replace(mark, "").is_empty())
}

fn is_heading(line: &str) -> bool {
    let bare = line.trim_start();
    let level = bare.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&level) && line.len() - bare.len() <= 3 && bare[level..].chars().next().is_none_or(char::is_whitespace)
}

/// Whether a line begins an item of a list, and whether that may come right after a paragraph.
fn item(line: &str) -> Option<bool> {
    let bare = line.trim_start();
    if line.len() - bare.len() > 3 {
        return None;
    }
    let digits = bare.bytes().take_while(u8::is_ascii_digit).count();
    let after = if (1..=9).contains(&digits) { bare[digits..].strip_prefix(['.', ')'])? } else { bare.strip_prefix(['-', '*', '+'])? };
    let said = after.starts_with([' ', '\t']) && !after.trim().is_empty();
    (after.trim().is_empty() || said).then(|| said && (digits == 0 || &bare[..digits] == "1"))
}

/// A link that is defined for others by its name: `[name]: address`.
fn is_definition(line: &str) -> bool {
    let bare = line.trim_start();
    line.len() - bare.len() <= 3 && bare.starts_with('[') && !bare.starts_with("[^") && bare.split_once("]:").is_some_and(|(_, to)| !to.trim().is_empty())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum In {
    Nothing,
    Paragraph,
    Quote,
    /// A list, and whether the line before was empty.
    List(bool),
}

/// The blocks of a page, as Markdown has them at its top. Definitions of links aren't any.
pub fn blocks<'a>(text: &'a str) -> Vec<Block<'a>> {
    let mut all = Vec::new();
    let (mut at, mut from, mut inside) = (0, 0, In::Nothing);
    let mut lines = text.split_inclusive('\n');
    let end = |all: &mut Vec<Block<'a>>, from: usize, at: usize| {
        let said = text[from..at].trim_end();
        if !said.trim().is_empty() {
            all.push(Block::Text(&text[from..from + said.len()]));
        }
    };
    while let Some(whole) = lines.next() {
        let (start, line) = (at, whole.trim_end_matches(['\n', '\r']));
        at += whole.len();
        let blank = line.trim().is_empty();
        let deep = line.starts_with("  ") || line.starts_with('\t');
        let goes_on = match inside {
            In::Nothing => false,
            In::List(gap) => blank || deep || item(line).is_some() && !is_rule(line) || !gap && fence(line).is_none() && !is_heading(line) && !is_rule(line),
            _ if blank => false,
            In::Quote => line.trim_start().starts_with('>') || fence(line).is_none() && !is_heading(line) && !is_rule(line) && item(line).is_none(),
            // A line under a paragraph makes a heading of it.
            In::Paragraph if b"-=".iter().any(|mark| line.trim().bytes().all(|b| b == *mark)) => {
                end(&mut all, from, at);
                (from, inside) = (at, In::Nothing);
                continue;
            }
            In::Paragraph => fence(line).is_none() && !is_heading(line) && !is_rule(line) && !line.trim_start().starts_with('>') && item(line) != Some(true),
        };
        if goes_on {
            if let In::List(gap) = &mut inside {
                *gap = blank;
            }
            continue;
        }
        end(&mut all, from, start);
        (from, inside) = (at, In::Nothing);
        if blank || is_definition(line) {
            continue;
        }
        if let Some((mark, long, in_by, info)) = fence(line) {
            let (body, mut to) = (at, at);
            for whole in lines.by_ref() {
                at += whole.len();
                let line = whole.trim_end();
                if fence(line).is_some_and(|(m, l, _, info)| m == mark && l >= long && info.is_empty()) {
                    break;
                }
                to = at;
            }
            from = at;
            let said = &text[body..to];
            let (lang, meta) = info.split_once(char::is_whitespace).unwrap_or((info, ""));
            all.push(match lang {
                "editor" => Block::Editor(meta.trim()),
                "answer" => {
                    let bare = |l: &str| l[l.bytes().take(in_by).take_while(|b| *b == b' ').count()..].to_owned();
                    Block::Answer(said.split_inclusive('\n').map(bare).collect::<String>().trim_end().to_owned())
                }
                "mermaid" => Block::Diagram(&text[start..at]),
                _ => Block::Text(text[start..at].trim_end()),
            });
            continue;
        }
        from = start;
        inside = match () {
            () if is_heading(line) || is_rule(line) => {
                end(&mut all, start, at);
                from = at;
                In::Nothing
            }
            () if line.trim_start().starts_with('>') => In::Quote,
            () if item(line).is_some() => In::List(false),
            () => In::Paragraph,
        };
    }
    end(&mut all, from, at);
    all
}

/// The links that a page defines by name, for each of its blocks to know.
pub fn definitions(text: &str) -> String {
    let mut fenced: Option<(u8, usize)> = None;
    let mut all = String::new();
    for line in text.lines() {
        match (fence(line), fenced) {
            (Some((mark, long, ..)), None) => fenced = Some((mark, long)),
            (Some((mark, long, _, "")), Some((of, least))) if mark == of && long >= least => fenced = None,
            _ if fenced.is_none() && is_definition(line) => {
                all.push('\n');
                all.push_str(line);
            }
            _ => {}
        }
    }
    all
}

/// `text` without its spaces: how a passage is matched, whatever it was wrapped to.
pub fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// What a block shows, for what was asked of it to be found: its text, or the file of its editor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    pub file: Option<FileRef>,
}

/// The block that a question is about, or none that is there.
pub fn block_of(blocks: &[Shown], quote: &str, anchor: &Anchor) -> Option<usize> {
    if let Some(file) = &anchor.file {
        return blocks.iter().position(|b| b.file.as_ref() == Some(file));
    }
    let quote = squash(quote);
    if quote.is_empty() {
        return None;
    }
    let texts: Vec<String> = blocks.iter().map(|b| if b.file.is_none() { squash(&b.text) } else { String::new() }).collect();
    let before = squash(anchor.before.as_deref().unwrap_or_default());
    let exact = || texts.iter().position(|t| t.contains(&format!("{before}{quote}")));
    (!before.is_empty()).then(exact).flatten().or_else(|| texts.iter().position(|t| t.contains(&quote)))
}

/// Where `quote` is in `text`, whatever spaces either has: after `before` if it is there.
pub fn find(text: &str, quote: &str, before: &str) -> Option<std::ops::Range<usize>> {
    let wanted = squash(quote);
    if wanted.is_empty() {
        return None;
    }
    // Where each byte of the text without its spaces is in the text.
    let mut places = Vec::new();
    let mut squashed = String::new();
    for (at, c) in text.char_indices().filter(|(_, c)| !c.is_whitespace()) {
        squashed.push(c);
        places.extend((0..c.len_utf8()).map(|i| at + i));
    }
    let lead = squash(before);
    let exact = (!lead.is_empty()).then(|| squashed.find(&format!("{lead}{wanted}")).map(|at| at + lead.len())).flatten();
    let at = exact.or_else(|| squashed.find(&wanted))?;
    Some(places[at]..places[at + wanted.len() - 1] + 1)
}

/// The end of what is before a passage, as much as goes with a question.
pub fn before_of(text: &str) -> String {
    text[text.char_indices().rev().nth(BEFORE - 1).map_or(0, |(at, _)| at)..].to_owned()
}

/// A passage, as much of it as goes with a question.
pub fn quote_of(text: &str) -> String {
    text.trim().chars().take(QUOTE_MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_comes_apart_into_its_blocks() {
        let page = "# Top\nIntro on\ntwo lines\n- one\n  more\n\n  still one\n- two\n\nAfter\n> said\nlazily\n\n```rust\nfn a() {}\n\n# no\n```\n| a |\n|---|\n| b |\n\n---\nUnder\n---\n[x]: http://a\n1. first\n\n   ```sh\n   ls\n   ```\n2. second\n## End";
        let said: Vec<&str> = blocks(page).into_iter().map(|b| if let Block::Text(t) = b { t } else { panic!("{b:?}") }).collect();
        assert_eq!(
            said,
            [
                "# Top",
                "Intro on\ntwo lines",
                "- one\n  more\n\n  still one\n- two",
                "After",
                "> said\nlazily",
                "```rust\nfn a() {}\n\n# no\n```",
                "| a |\n|---|\n| b |",
                "---",
                "Under\n---",
                "1. first\n\n   ```sh\n   ls\n   ```\n2. second",
                "## End",
            ]
        );
        assert_eq!(definitions(page), "\n[x]: http://a");
        assert_eq!(definitions("```\n[no]: x\n```\n[yes]: y"), "\n[yes]: y");
    }

    #[test]
    fn what_isnt_text_is_a_block_of_its_own() {
        let page = "a\n```editor repo:x.ts lines=1-2\n```\n  ````answer\n  It is **this**\n  ```\n  code\n  ```\n  ````\n```mermaid\ngraph TD\n```\n~~~\nnever closed\n";
        assert_eq!(
            blocks(page),
            [
                Block::Text("a"),
                Block::Editor("repo:x.ts lines=1-2"),
                Block::Answer("It is **this**\n```\ncode\n```".into()),
                Block::Diagram("```mermaid\ngraph TD\n```\n"),
                Block::Text("~~~\nnever closed"),
            ]
        );
        assert_eq!(blocks(""), []);
        assert_eq!(blocks("1986. A year\nnot a list"), [Block::Text("1986. A year\nnot a list")]);
        assert_eq!(blocks("It was in\n1986. A year"), [Block::Text("It was in\n1986. A year")], "only a 1 breaks a paragraph");
    }

    #[test]
    fn a_question_is_found_by_its_passage_or_its_file() {
        let text = |t: &str| Shown { text: t.into(), file: None };
        let file = FileRef { root: "repo".into(), path: "a.ts".into() };
        let blocks = [text("The loop runs. The loop ends."), Shown { text: "The loop".into(), file: Some(file.clone()) }, text("Then the loop\nends here")];
        let at = |quote: &str, before: Option<&str>| block_of(&blocks, quote, &Anchor { before: before.map(Into::into), ..Anchor::default() });
        assert_eq!([at("loop ends", None), at("loop\n ends", Some("Then the ")), at("nowhere", None), at("", None)], [Some(0), Some(2), None, None]);
        let of = |file| block_of(&blocks, "", &Anchor { file: Some(file), ..Anchor::default() });
        assert_eq!([of(file), of(FileRef::default())], [Some(1), None]);
    }

    #[test]
    fn a_passage_is_found_whatever_its_spaces() {
        let text = "Één loop, an\u{a0}other  loop\nends";
        assert_eq!(find(text, "loop", "").map(|r| &text[r]), Some("loop"));
        assert_eq!(find(text, "loop ends", "").map(|r| &text[r]), Some("loop\nends"));
        assert_eq!(find(text, "loop", "another").map(|r| r.start), Some(text.rfind("loop").unwrap()));
        assert_eq!(find(text, "Één", "gone").map(|r| &text[r]), Some("Één"));
        assert_eq!([find(text, "nothing", ""), find(text, "  ", "")], [None, None]);
    }

    #[test]
    fn a_question_says_where_it_was_asked() {
        let file = FileRef { root: "work".into(), path: "a.rs".into() };
        let at = |start, end| Anchor { file: Some(file.clone()), start, end, ..Anchor::default() }.said().unwrap();
        assert_eq!(
            [at(None, None), at(Some(3), None), at(Some(3), Some(3)), at(Some(3), Some(9))],
            ["work:a.rs", "work:a.rs:3", "work:a.rs:3", "work:a.rs:3-9"]
        );
        assert_eq!(Anchor::default().said(), None);
        let anchor = Anchor { before: Some("x".into()), file: Some(file), start: Some(1), end: None };
        assert_eq!(anchor.payload(), json!({ "before": "x", "file": { "root": "work", "path": "a.rs" }, "start": 1 }));
    }

    #[test]
    fn the_first_page_has_what_was_asked_on_those_that_are_gone() {
        let page = |path: &str| Page { path: path.into(), ..Page::default() };
        let ask = |id: &str, page: &str, by: &str| Comment {
            id: id.into(),
            page: page.into(),
            messages: vec![Message { by: by.into(), ..Message::default() }],
            ..Comment::default()
        };
        let guide = Guide { pages: vec![page("a"), page("b")], comments: vec![ask("1", "b", "user"), ask("2", "gone", "user"), ask("3", "a", "agent")] };
        let ids = |n: usize| guide.asked(n).into_iter().map(|c| c.id.as_str()).collect::<Vec<_>>();
        assert_eq!([ids(0), ids(1)], [vec!["2", "3"], vec!["1"]]);
        assert_eq!([guide.waits("a"), guide.waits("b")], [false, true]);
        assert_eq!([guide.at("b"), guide.at(""), Guide::default().at("a")], [Some(1), Some(0), None]);
    }

    #[test]
    fn long_text_is_cut_by_letters() {
        assert_eq!(brief("a  b\nc", 10), "a b c");
        assert_eq!(brief("ééééé", 4), "ééé…");
        assert_eq!(before_of(&"é".repeat(70)).chars().count(), 60);
        assert_eq!(quote_of(&format!("  {}", "é".repeat(2100))).chars().count(), 2000);
    }
}
