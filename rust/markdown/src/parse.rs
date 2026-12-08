//! Markdown to a document of blocks and inlines, as react-markdown with remark-gfm and the board's task keys
//! (apps/web/src/components/task/thread/MarkdownView.tsx, taskRefs.ts) turn it into elements: comrak (cmark-gfm's port)
//! parses it; this keeps what the page shows. Raw HTML is shown as its text, as react-markdown shows it without
//! rehype-raw; images are links to them (an agent's `![](https://…?k=<secret>)` would otherwise send the secret out);
//! footnotes are numbered in the order they are first referred to and listed at the end under "Footnotes".

use std::collections::HashMap;

use comrak::nodes::{AstNode, ListType, NodeValue, TableAlignment};
use comrak::{Arena, Options, parse_document};

/// A parsed Markdown text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Doc {
    pub blocks: Vec<Block>,
    /// The footnotes' names, by number (from 1).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Quote(Vec<Block>),
    List(List),
    /// A fenced or indented code block: its info string's first word, and its text without the last newline.
    Code {
        lang: Option<String>,
        text: String,
    },
    Table(Table),
    Rule,
    /// Raw HTML between blocks: shown as its text, in no block of its own (no margins).
    Html(String),
    /// The footnotes, after everything else: `Footnotes` and a numbered list of them.
    Footnotes(Vec<Vec<Block>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct List {
    /// `Some(start)` for an ordered list.
    pub ordered: Option<u64>,
    /// A tight list's items show their paragraphs' text without paragraphs (no margins).
    pub tight: bool,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// A task list item's checkbox: done or not.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub aligns: Vec<Align>,
    pub head: Vec<Vec<Inline>>,
    pub rows: Vec<Vec<Vec<Inline>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Text as written: line breaks in it (soft breaks) and runs of spaces show as one space.
    Text(String),
    Code(String),
    Emph(Vec<Inline>),
    Strong(Vec<Inline>),
    Strike(Vec<Inline>),
    /// A link; `href` is empty where react-markdown drops an unsafe URL (`javascript:` and the like).
    Link {
        href: String,
        children: Vec<Inline>,
    },
    /// A word shaped like a task's key (`HE-12`, `work:SD-3`): `key`, the profile before it (or empty), and the text.
    TaskRef {
        key: String,
        profile: String,
        text: String,
    },
    /// A footnote reference: its number, shown raised.
    FootnoteRef(usize),
    /// A link back from footnote `.0` to where it was referred to the `.1`th time (`↩`, and from the second on its
    /// number raised).
    FootnoteBack(usize, usize),
    /// A hard line break (two spaces or a backslash at a line's end).
    Break,
    /// A task list item's checkbox.
    Checkbox(bool),
}

/// The options react-markdown's remark-gfm amounts to.
fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o
}

/// Parses `text`, marking task keys in its text when `task_refs` (as the thread's Markdown does).
pub fn parse(text: &str, task_refs: bool) -> Doc {
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    let mut cx = Cx {
        task_refs,
        notes: HashMap::new(),
        order: Vec::new(),
        refs: HashMap::new(),
        depth: 0,
    };
    // Footnote definitions first, by name, so references number them as they come.
    for node in root.descendants() {
        if let NodeValue::FootnoteDefinition(def) = &node.data().value {
            cx.notes.insert(def.name.clone(), node);
        }
    }
    let mut blocks = cx.blocks(root);
    let names = std::mem::take(&mut cx.order);
    if !names.is_empty() {
        let notes = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let def = cx.notes[name];
                let mut body = cx.blocks(def);
                // A link back for each reference, at the end of its last paragraph after a space, or in a paragraph
                // of its own.
                let back: Vec<Inline> = (1..=cx.refs.get(name).copied().unwrap_or(1))
                    .flat_map(|k| [Inline::Text(" ".into()), Inline::FootnoteBack(i + 1, k)])
                    .collect();
                match body.last_mut() {
                    Some(Block::Paragraph(inlines)) => {
                        inlines.extend(back);
                        *inlines = merge_text(std::mem::take(inlines));
                    }
                    _ => body.push(Block::Paragraph(back[1..].to_vec())),
                }
                body
            })
            .collect();
        blocks.push(Block::Footnotes(notes));
    }
    Doc {
        blocks,
        notes: names,
    }
}

struct Cx<'a> {
    task_refs: bool,
    notes: HashMap<String, &'a AstNode<'a>>,
    /// The footnotes' names, in the order they're first referred to.
    order: Vec<String>,
    /// How many times each footnote is referred to.
    refs: HashMap<String, usize>,
    /// How many blocks and inlines the one being read is in.
    depth: usize,
}

/// The most levels blocks and inlines nest: what's deeper is its text, with no more structure. Every walk of a [`Doc`]
/// recurses, its drawing most of all, and a stack that runs out ends the app.
const MAX_DEPTH: usize = 50;

impl<'a> Cx<'a> {
    fn blocks(&mut self, parent: &'a AstNode<'a>) -> Vec<Block> {
        if self.depth >= MAX_DEPTH {
            return vec![Block::Paragraph(vec![Inline::Text(plain_text(parent))])];
        }
        self.depth += 1;
        let out = parent.children().filter_map(|n| self.block(n)).collect();
        self.depth -= 1;
        out
    }

    fn block(&mut self, node: &'a AstNode<'a>) -> Option<Block> {
        let value = node.data().value.clone();
        Some(match value {
            NodeValue::Paragraph => Block::Paragraph(self.inlines(node)),
            NodeValue::Heading(h) => Block::Heading {
                level: h.level,
                content: self.inlines(node),
            },
            NodeValue::BlockQuote => Block::Quote(self.blocks(node)),
            NodeValue::List(list) => Block::List(List {
                ordered: (list.list_type == ListType::Ordered).then_some(list.start as u64),
                tight: list.tight,
                items: node
                    .children()
                    .map(|item| {
                        let task = match &item.data().value {
                            NodeValue::TaskItem(t) => Some(t.symbol.is_some()),
                            _ => None,
                        };
                        let mut blocks = self.blocks(item);
                        if let Some(done) = task {
                            // react-markdown puts the checkbox and a space before the item's first text.
                            let check = [Inline::Checkbox(done), Inline::Text(" ".into())];
                            match blocks.first_mut() {
                                Some(Block::Paragraph(inlines)) => {
                                    inlines.splice(0..0, check);
                                    *inlines = merge_text(std::mem::take(inlines));
                                }
                                _ => blocks.insert(0, Block::Paragraph(check[..1].to_vec())),
                            }
                        }
                        Item { task, blocks }
                    })
                    .collect(),
            }),
            NodeValue::CodeBlock(code) => {
                let lang = code
                    .info
                    .split_whitespace()
                    .next()
                    .filter(|l| !l.is_empty())
                    .map(str::to_string);
                let text = code
                    .literal
                    .strip_suffix('\n')
                    .unwrap_or(&code.literal)
                    .to_string();
                Block::Code { lang, text }
            }
            NodeValue::HtmlBlock(html) => {
                Block::Html(html.literal.trim_end_matches('\n').to_string())
            }
            NodeValue::ThematicBreak(_) => Block::Rule,
            NodeValue::Table(table) => {
                let aligns = table
                    .alignments
                    .iter()
                    .map(|a| match a {
                        TableAlignment::None => Align::None,
                        TableAlignment::Left => Align::Left,
                        TableAlignment::Center => Align::Center,
                        TableAlignment::Right => Align::Right,
                    })
                    .collect();
                let mut rows = node.children().map(|row| {
                    row.children()
                        .map(|cell| self.inlines(cell))
                        .collect::<Vec<_>>()
                });
                let head = rows.next().unwrap_or_default();
                Block::Table(Table {
                    aligns,
                    head,
                    rows: rows.collect(),
                })
            }
            // Listed at the end, in the order they're referred to.
            NodeValue::FootnoteDefinition(_) => return None,
            _ => {
                // Anything else the options don't produce: its text, if it has any.
                let inlines = self.inlines(node);
                if inlines.is_empty() {
                    return None;
                }
                Block::Paragraph(inlines)
            }
        })
    }

    /// A block's inlines, with adjacent text merged (as mdast has it) and task keys marked.
    fn inlines(&mut self, parent: &'a AstNode<'a>) -> Vec<Inline> {
        let mut out = Vec::new();
        if self.depth >= MAX_DEPTH {
            out.push(Inline::Text(plain_text(parent)));
        } else {
            self.depth += 1;
            for node in parent.children() {
                self.inline(node, &mut out);
            }
            self.depth -= 1;
        }
        let out = merge_text(out);
        if self.task_refs && !matches!(parent.data().value, NodeValue::Link(_)) {
            mark_task_refs(out)
        } else {
            out
        }
    }

    fn inline(&mut self, node: &'a AstNode<'a>, out: &mut Vec<Inline>) {
        let value = node.data().value.clone();
        match value {
            NodeValue::Text(t) => out.push(Inline::Text(t.to_string())),
            NodeValue::SoftBreak => out.push(Inline::Text("\n".into())),
            NodeValue::LineBreak => out.push(Inline::Break),
            NodeValue::Code(c) => out.push(Inline::Code(c.literal)),
            NodeValue::HtmlInline(h) => out.push(Inline::Text(h)),
            NodeValue::Emph(_) => out.push(Inline::Emph(self.inlines(node))),
            NodeValue::Strong(_) => out.push(Inline::Strong(self.inlines(node))),
            NodeValue::Strikethrough(_) => out.push(Inline::Strike(self.inlines(node))),
            NodeValue::Link(link) => {
                let children = self.link_inlines(node);
                out.push(Inline::Link {
                    href: safe_url(&link.url),
                    children,
                });
            }
            NodeValue::Image(link) => {
                let alt = plain_text(node);
                let href = safe_url(&link.url);
                let text = if alt.is_empty() { href.clone() } else { alt };
                out.push(Inline::Link {
                    href,
                    children: vec![Inline::Text(text)],
                });
            }
            NodeValue::FootnoteReference(r) => {
                if !self.notes.contains_key(&r.name) {
                    // No such footnote: its text as written.
                    out.push(Inline::Text(format!("[^{}]", r.name)));
                    return;
                }
                *self.refs.entry(r.name.clone()).or_default() += 1;
                let n = match self.order.iter().position(|n| *n == r.name) {
                    Some(i) => i + 1,
                    None => {
                        self.order.push(r.name.clone());
                        self.order.len()
                    }
                };
                out.push(Inline::FootnoteRef(n));
            }
            _ => {
                for child in node.children() {
                    self.inline(child, out);
                }
            }
        }
    }

    /// A link's own inlines: task keys aren't marked in them.
    fn link_inlines(&mut self, node: &'a AstNode<'a>) -> Vec<Inline> {
        let refs = std::mem::replace(&mut self.task_refs, false);
        let out = self.inlines(node);
        self.task_refs = refs;
        out
    }
}

fn plain_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut s = String::new();
    for n in node.descendants() {
        match &n.data().value {
            NodeValue::Text(t) => s.push_str(t),
            NodeValue::Code(c) => s.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => s.push('\n'),
            _ => {}
        }
    }
    s
}

fn merge_text(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for i in inlines {
        match (out.last_mut(), i) {
            (Some(Inline::Text(last)), Inline::Text(t)) => last.push_str(&t),
            (_, i) => out.push(i),
        }
    }
    out
}

/// react-markdown's `defaultUrlTransform`: a URL with a protocol other than http(s), mailto, irc(s) and xmpp is dropped.
pub fn safe_url(url: &str) -> String {
    let colon = url.find(':');
    let question = url.find('?');
    let hash = url.find('#');
    let slash = url.find('/');
    let Some(colon) = colon else {
        return url.to_string();
    };
    // A colon after a `/`, `?` or `#` isn't a protocol's.
    if [slash, question, hash]
        .into_iter()
        .flatten()
        .any(|at| at < colon)
    {
        return url.to_string();
    }
    let protocol = &url[..colon];
    if ["http", "https", "irc", "ircs", "mailto", "xmpp"]
        .iter()
        .any(|p| p.eq_ignore_ascii_case(protocol))
    {
        url.to_string()
    } else {
        String::new()
    }
}

/// Marks the task keys in the text of `inlines` (not inside links or code), as taskRefs.ts's `remarkTaskRefs`.
fn mark_task_refs(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(inlines.len());
    for i in inlines {
        match i {
            Inline::Text(t) => {
                let mut last = 0;
                for m in find_task_refs(&t) {
                    if m.start > last {
                        out.push(Inline::Text(t[last..m.start].to_string()));
                    }
                    out.push(Inline::TaskRef {
                        key: t[m.key.clone()].to_string(),
                        profile: m
                            .profile
                            .clone()
                            .map_or(String::new(), |p| t[p].to_string()),
                        text: t[m.start..m.end].to_string(),
                    });
                    last = m.end;
                }
                if last < t.len() {
                    out.push(Inline::Text(t[last..].to_string()));
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// A task key found in a text: its whole match, the key, and the profile before it.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRefMatch {
    pub start: usize,
    pub end: usize,
    pub key: std::ops::Range<usize>,
    pub profile: Option<std::ops::Range<usize>>,
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// taskRefs.ts's `TASK_REF`, `/(?<![\w./:#@-])(?:([\w.-]*\w):)?([A-Z][A-Z0-9]*-\d+)(?![\w-]|\.\w)/g`, by hand: a key,
/// with a profile's name (or id) before it maybe, not in a word, path or URL. `\w` is ASCII, as in JavaScript.
pub fn find_task_refs(text: &str) -> Vec<TaskRefMatch> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut p = 0;
    while p < b.len() {
        if !text.is_char_boundary(p) || (p > 0 && (word(b[p - 1]) || b"./:#@-".contains(&b[p - 1])))
        {
            p += 1;
            continue;
        }
        // With a profile: `[\w.-]*\w` up to a colon, then the key.
        let mut q = p;
        while q < b.len() && (word(b[q]) || b[q] == b'.' || b[q] == b'-') {
            q += 1;
        }
        if q > p
            && q < b.len()
            && b[q] == b':'
            && word(b[q - 1])
            && let Some(end) = key_at(b, q + 1)
        {
            out.push(TaskRefMatch {
                start: p,
                end,
                key: q + 1..end,
                profile: Some(p..q),
            });
            p = end;
            continue;
        }
        if let Some(end) = key_at(b, p) {
            out.push(TaskRefMatch {
                start: p,
                end,
                key: p..end,
                profile: None,
            });
            p = end;
            continue;
        }
        p += 1;
    }
    out
}

/// The end of a key (`[A-Z][A-Z0-9]*-\d+`) at `at`, followed by neither a word character, `-`, nor `.` and a word
/// character.
fn key_at(b: &[u8], at: usize) -> Option<usize> {
    let mut i = at;
    if i >= b.len() || !b[i].is_ascii_uppercase() {
        return None;
    }
    i += 1;
    while i < b.len() && (b[i].is_ascii_uppercase() || b[i].is_ascii_digit()) {
        i += 1;
    }
    if i >= b.len() || b[i] != b'-' {
        return None;
    }
    i += 1;
    let digits = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits {
        return None;
    }
    // Fewer digits would leave a digit next, which the lookahead refuses too: only all of them can match.
    let next = b.get(i).copied();
    if next.is_some_and(|c| word(c) || c == b'-')
        || (next == Some(b'.') && b.get(i + 1).copied().is_some_and(word))
    {
        return None;
    }
    Some(i)
}

/// The text of inlines, as copied: what the page shows of them.
pub fn inline_text(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for i in inlines {
        match i {
            Inline::Text(t) | Inline::Code(t) => s.push_str(t),
            Inline::TaskRef { text, .. } => s.push_str(text),
            Inline::Emph(c) | Inline::Strong(c) | Inline::Strike(c) => s.push_str(&inline_text(c)),
            Inline::Link { children, .. } => s.push_str(&inline_text(children)),
            Inline::FootnoteRef(n) => s.push_str(&n.to_string()),
            Inline::FootnoteBack(_, k) => {
                s.push('↩');
                if *k > 1 {
                    s.push_str(&k.to_string());
                }
            }
            Inline::Break => s.push('\n'),
            Inline::Checkbox(_) => {}
        }
    }
    s
}

/// A code fence: its info string's first word, what follows it, and its text without the last newline.
#[derive(Debug, Clone, PartialEq)]
pub struct Fence {
    pub lang: Option<String>,
    pub meta: String,
    pub text: String,
}

/// A top-level block of a document as a guide's page reads it (GuideMarkdown.tsx's `withSlots`): where its source is,
/// its text as the page shows it (for finding the passage a question is about), and its fence if it's a code fence.
#[derive(Debug, Clone, PartialEq)]
pub struct TopBlock {
    pub range: std::ops::Range<usize>,
    pub text: String,
    pub fence: Option<Fence>,
}

/// The text a block shows (an element's `textContent`).
pub fn block_text(b: &Block) -> String {
    match b {
        Block::Paragraph(i) | Block::Heading { content: i, .. } => inline_text(i),
        Block::Quote(bs) => bs.iter().map(block_text).collect(),
        Block::List(l) => l
            .items
            .iter()
            .flat_map(|it| it.blocks.iter().map(block_text))
            .collect(),
        Block::Code { text, .. } => text.clone(),
        Block::Table(t) => t
            .head
            .iter()
            .chain(t.rows.iter().flatten())
            .map(|c| inline_text(c))
            .collect(),
        Block::Rule => String::new(),
        Block::Html(t) => t.clone(),
        Block::Footnotes(n) => n.iter().flatten().map(block_text).collect(),
    }
}

/// `text`'s top-level blocks, in order (footnote definitions left out).
pub fn top_blocks(text: &str) -> Vec<TopBlock> {
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    // Where each line starts.
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let at = |line: usize, col: usize| -> usize {
        let base = starts
            .get(line.saturating_sub(1))
            .copied()
            .unwrap_or(text.len());
        (base + col.saturating_sub(1)).min(text.len())
    };
    let mut cx = Cx {
        task_refs: false,
        notes: HashMap::new(),
        order: Vec::new(),
        refs: HashMap::new(),
        depth: 0,
    };
    let mut out = Vec::new();
    for node in root.children() {
        let data = node.data();
        if matches!(data.value, NodeValue::FootnoteDefinition(_)) {
            continue;
        }
        let pos = data.sourcepos;
        let start = at(pos.start.line, pos.start.column);
        // The end column is the last byte's, from 1.
        let end = (at(pos.end.line, pos.end.column) + 1)
            .min(text.len())
            .max(start);
        let fence = match &data.value {
            NodeValue::CodeBlock(code) if code.fenced => {
                let info = code.info.trim();
                let (lang, meta) = match info.split_once(char::is_whitespace) {
                    Some((l, m)) => (l, m.trim()),
                    None => (info, ""),
                };
                Some(Fence {
                    lang: (!lang.is_empty()).then(|| lang.to_string()),
                    meta: meta.to_string(),
                    text: code
                        .literal
                        .strip_suffix('\n')
                        .unwrap_or(&code.literal)
                        .to_string(),
                })
            }
            _ => None,
        };
        drop(data);
        let shown = cx.block(node).map(|b| block_text(&b)).unwrap_or_default();
        out.push(TopBlock {
            range: start..end,
            text: shown,
            fence,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_blocks_with_their_sources_and_fences() {
        let t =
            "# Title\n\nA *para*\ngraph.\n\n```editor repo:a.c lines=1-2\n```\n\n- one\n- two\n";
        let b = top_blocks(t);
        assert_eq!(b.len(), 4);
        assert_eq!(&t[b[0].range.clone()], "# Title");
        assert_eq!(b[1].text, "A para\ngraph.");
        assert_eq!(&t[b[1].range.clone()], "A *para*\ngraph.");
        let f = b[2].fence.as_ref().unwrap();
        assert_eq!(f.lang.as_deref(), Some("editor"));
        assert_eq!(f.meta, "repo:a.c lines=1-2");
        assert_eq!(f.text, "");
        assert!(t[b[3].range.clone()].starts_with("- one"));
    }

    /// The keys marked in `md`, as `[key, profile, text]` (taskRefs.test.ts's `refs`).
    fn refs(md: &str) -> Vec<[String; 3]> {
        fn visit(inlines: &[Inline], out: &mut Vec<[String; 3]>) {
            for i in inlines {
                match i {
                    Inline::TaskRef { key, profile, text } => {
                        out.push([key.clone(), profile.clone(), text.clone()])
                    }
                    Inline::Emph(c) | Inline::Strong(c) | Inline::Strike(c) => visit(c, out),
                    Inline::Link { children, .. } => visit(children, out),
                    _ => {}
                }
            }
        }
        fn blocks(bs: &[Block], out: &mut Vec<[String; 3]>) {
            for b in bs {
                match b {
                    Block::Paragraph(i) | Block::Heading { content: i, .. } => visit(i, out),
                    Block::Quote(b) => blocks(b, out),
                    Block::List(l) => l.items.iter().for_each(|i| blocks(&i.blocks, out)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        blocks(&parse(md, true).blocks, &mut out);
        out
    }

    fn r(key: &str, profile: &str, text: &str) -> [String; 3] {
        [key.into(), profile.into(), text.into()]
    }

    #[test]
    fn marks_task_keys_in_text_but_not_in_code_links_words_or_paths() {
        assert_eq!(
            refs("See HA-12, and work:SD-3."),
            [r("HA-12", "", "HA-12"), r("SD-3", "work", "work:SD-3")]
        );
        assert_eq!(
            refs("**HA-1** and _(HA-2)_\n\n- HA-3"),
            [
                r("HA-1", "", "HA-1"),
                r("HA-2", "", "HA-2"),
                r("HA-3", "", "HA-3")
            ]
        );
        assert_eq!(
            refs(
                "`HA-1` [HA-2](https://x) https://x.y/t/HA-3 /t/HA-4 a.HA-5 HA-6-x HA-7.ts AHA-8a\n\n```\nHA-9\n```"
            ),
            Vec::<[String; 3]>::new()
        );
        assert_eq!(refs("ends with HA-10."), [r("HA-10", "", "HA-10")]);
        assert_eq!(
            refs("0d290bc4-2c3e:SD-3"),
            [r("SD-3", "0d290bc4-2c3e", "0d290bc4-2c3e:SD-3")]
        );
    }

    #[test]
    fn task_refs_off_leaves_text() {
        let doc = parse("See HA-12.", false);
        assert_eq!(
            doc.blocks,
            [Block::Paragraph(vec![Inline::Text("See HA-12.".into())])]
        );
    }

    #[test]
    fn unsafe_urls_are_dropped() {
        assert_eq!(safe_url("https://a.b/c"), "https://a.b/c");
        assert_eq!(safe_url("MAILTO:x@y"), "MAILTO:x@y");
        assert_eq!(safe_url("/docs/a:b"), "/docs/a:b");
        assert_eq!(safe_url("javascript:alert(1)"), "");
        assert_eq!(safe_url("data:text/html,x"), "");
        assert_eq!(safe_url("#x:y"), "#x:y");
    }

    #[test]
    fn footnotes_are_numbered_as_referred_to_and_listed_last() {
        let doc = parse(
            "b[^b] a[^a] b again[^b]\n\n[^a]: A.\n[^b]: B.\n[^c]: unused",
            false,
        );
        let [Block::Paragraph(p), Block::Footnotes(notes)] = &doc.blocks[..] else {
            panic!("{doc:?}")
        };
        assert_eq!(p[1], Inline::FootnoteRef(1));
        assert_eq!(p[3], Inline::FootnoteRef(2));
        assert_eq!(p[5], Inline::FootnoteRef(1));
        assert_eq!(notes.len(), 2);
        assert_eq!(
            notes[0],
            [Block::Paragraph(vec![
                Inline::Text("B. ".into()),
                Inline::FootnoteBack(1, 1),
                Inline::Text(" ".into()),
                Inline::FootnoteBack(1, 2)
            ])]
        );
    }

    #[test]
    fn images_are_links_and_html_is_text() {
        let doc = parse(
            "![a picture](https://x/p.png) ![](https://x/q.png) <kbd>k</kbd>\n\n<div>x</div>",
            false,
        );
        assert_eq!(
            doc.blocks,
            [
                Block::Paragraph(vec![
                    Inline::Link {
                        href: "https://x/p.png".into(),
                        children: vec![Inline::Text("a picture".into())]
                    },
                    Inline::Text(" ".into()),
                    Inline::Link {
                        href: "https://x/q.png".into(),
                        children: vec![Inline::Text("https://x/q.png".into())]
                    },
                    Inline::Text(" <kbd>k</kbd>".into()),
                ]),
                Block::Html("<div>x</div>".into()),
            ]
        );
    }

    #[test]
    fn task_items_have_a_checkbox_before_their_text() {
        let doc = parse("- [x] done\n- [ ] not", false);
        let [Block::List(list)] = &doc.blocks[..] else {
            panic!()
        };
        assert!(list.tight);
        assert_eq!(list.items[0].task, Some(true));
        assert_eq!(
            list.items[0].blocks,
            [Block::Paragraph(vec![
                Inline::Checkbox(true),
                Inline::Text(" done".into())
            ])]
        );
    }

    use serde_json::{Value, json};

    /// An element as tools/hast.mjs writes one: `[tag, attributes, children]`.
    fn el(tag: &str, attrs: Value, children: Vec<Value>) -> Value {
        json!([tag, attrs, merge(children)])
    }

    /// Text beside text as one, and the line break after a `<br>` dropped (tools/hast.mjs does the same).
    fn merge(children: Vec<Value>) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for c in children {
            let after_br = out.last().is_some_and(|l| l[0] == "br");
            match (out.last_mut(), c) {
                (Some(Value::String(last)), Value::String(s)) => last.push_str(&s),
                (_, Value::String(s)) if after_br => out.push(Value::String(
                    s.strip_prefix('\n').unwrap_or(&s).to_string(),
                )),
                (_, c) => out.push(c),
            }
        }
        out.into_iter().filter(|c| c != "").collect()
    }

    fn inlines(i: &[Inline]) -> Vec<Value> {
        i.iter()
            .map(|i| match i {
                Inline::Text(t) => json!(t),
                Inline::TaskRef { text, .. } => json!(text),
                Inline::Code(t) => el("code", json!({}), vec![json!(t)]),
                Inline::Emph(c) => el("em", json!({}), inlines(c)),
                Inline::Strong(c) => el("strong", json!({}), inlines(c)),
                Inline::Strike(c) => el("del", json!({}), inlines(c)),
                Inline::Link { href, children } => {
                    el("a", json!({ "href": href }), inlines(children))
                }
                Inline::FootnoteRef(n) => el(
                    "sup",
                    json!({}),
                    vec![el("a", json!({}), vec![json!(n.to_string())])],
                ),
                Inline::FootnoteBack(_, k) => {
                    let mut c = vec![json!("\u{21a9}")];
                    if *k > 1 {
                        c.push(el("sup", json!({}), vec![json!(k.to_string())]));
                    }
                    el("a", json!({}), c)
                }
                Inline::Break => el("br", json!({}), vec![]),
                Inline::Checkbox(done) => {
                    let attrs = if *done {
                        json!({ "type": "checkbox", "checked": true })
                    } else {
                        json!({ "type": "checkbox" })
                    };
                    el("input", attrs, vec![])
                }
            })
            .collect()
    }

    fn blocks(b: &[Block]) -> Vec<Value> {
        b.iter().map(block).collect()
    }

    fn list(l: &List) -> Value {
        let tasks = l.items.iter().any(|i| i.task.is_some());
        let mut attrs = serde_json::Map::new();
        if tasks {
            attrs.insert("class".into(), json!("contains-task-list"));
        }
        if let Some(start) = l.ordered.filter(|s| *s != 1) {
            attrs.insert("start".into(), json!(start.to_string()));
        }
        let items = l
            .items
            .iter()
            .map(|item| {
                let attrs = if item.task.is_some() {
                    json!({ "class": "task-list-item" })
                } else {
                    json!({})
                };
                let content = item
                    .blocks
                    .iter()
                    .flat_map(|b| match b {
                        Block::Paragraph(i) if l.tight => inlines(i),
                        other => vec![block(other)],
                    })
                    .collect();
                el("li", attrs, content)
            })
            .collect();
        el(
            if l.ordered.is_some() { "ol" } else { "ul" },
            Value::Object(attrs),
            items,
        )
    }

    fn block(b: &Block) -> Value {
        match b {
            Block::Paragraph(i) => el("p", json!({}), inlines(i)),
            Block::Heading { level, content } => {
                el(&format!("h{level}"), json!({}), inlines(content))
            }
            Block::Quote(b) => el("blockquote", json!({}), blocks(b)),
            Block::List(l) => list(l),
            Block::Code { lang, text } => {
                let attrs = match lang {
                    Some(l) => json!({ "class": format!("language-{l}") }),
                    None => json!({}),
                };
                el(
                    "pre",
                    json!({}),
                    vec![el("code", attrs, vec![json!(format!("{text}\n"))])],
                )
            }
            Block::Table(t) => {
                let row = |tag: &str, cells: &[Vec<Inline>]| {
                    el(
                        "tr",
                        json!({}),
                        cells
                            .iter()
                            .map(|c| el(tag, json!({}), inlines(c)))
                            .collect(),
                    )
                };
                let mut parts = vec![el("thead", json!({}), vec![row("th", &t.head)])];
                if !t.rows.is_empty() {
                    parts.push(el(
                        "tbody",
                        json!({}),
                        t.rows.iter().map(|r| row("td", r)).collect(),
                    ));
                }
                el("table", json!({}), parts)
            }
            Block::Rule => el("hr", json!({}), vec![]),
            Block::Html(t) => json!(t.trim()),
            Block::Footnotes(notes) => {
                let items = notes
                    .iter()
                    .map(|b| el("li", json!({}), blocks(b)))
                    .collect();
                el(
                    "section",
                    json!({}),
                    vec![
                        el("h2", json!({}), vec![json!("Footnotes")]),
                        el("ol", json!({}), items),
                    ],
                )
            }
        }
    }

    /// Every fixture parses to the tree react-markdown makes of it (tools/hast.mjs).
    #[test]
    fn blocks_are_react_markdowns() {
        let fixture: Value = serde_json::from_str(include_str!("../fixtures/hast.json")).unwrap();
        let docs = [
            ("code.md", include_str!("../fixtures/code.md")),
            ("edge.md", include_str!("../fixtures/edge.md")),
            ("more.md", include_str!("../fixtures/more.md")),
            ("prose.md", include_str!("../fixtures/prose.md")),
        ];
        assert_eq!(docs.len(), fixture.as_object().unwrap().len());
        for (name, text) in docs {
            let got = Value::Array(blocks(&parse(text, false).blocks));
            let want = &fixture[name];
            if &got != want {
                let (g, w) = (got.as_array().unwrap(), want.as_array().unwrap());
                let at = g
                    .iter()
                    .zip(w)
                    .position(|(a, b)| a != b)
                    .unwrap_or(g.len().min(w.len()));
                panic!(
                    "{name}: block {at} differs\n  want {}\n  got  {}",
                    w.get(at).map_or("nothing".into(), |v| v.to_string()),
                    g.get(at).map_or("nothing".into(), |v| v.to_string())
                );
            }
        }
    }

    /// How many levels a document's blocks and inlines nest.
    fn depth(blocks: &[Block]) -> usize {
        fn inlines(i: &[Inline]) -> usize {
            let within = |i: &Inline| match i {
                Inline::Emph(c) | Inline::Strong(c) | Inline::Strike(c) => inlines(c),
                Inline::Link { children, .. } => inlines(children),
                _ => 0,
            };
            1 + i.iter().map(within).max().unwrap_or(0)
        }
        let within = |b: &Block| match b {
            Block::Paragraph(i) => inlines(i),
            Block::Quote(b) => depth(b),
            Block::List(l) => l.items.iter().map(|i| depth(&i.blocks)).max().unwrap_or(0),
            _ => 0,
        };
        1 + blocks.iter().map(within).max().unwrap_or(0)
    }

    #[test]
    fn what_nests_too_deep_is_its_text() {
        for n in [30, 200, 5_000] {
            for (md, says) in [
                (format!("{} a", ">".repeat(n)), "a"),
                (format!("{}a", "- ".repeat(n)), "a"),
                (
                    format!("{}a{}", "*b **c ".repeat(n), "** *".repeat(n)),
                    "b c",
                ),
                (format!("{}a{}", "![".repeat(n), "](x)".repeat(n)), "a"),
                (format!("{}a{}", "*".repeat(n), "*".repeat(n)), "a"),
            ] {
                let doc = parse(&md, true);
                // The last blocks read, and the text in place of what was in them.
                assert!(depth(&doc.blocks) <= MAX_DEPTH + 2);
                assert!(
                    doc.blocks
                        .iter()
                        .map(block_text)
                        .collect::<String>()
                        .contains(says)
                );
                assert!(top_blocks(&md)[0].text.contains(says));
            }
        }
        // As deep as anyone writes is as it was.
        let Block::Quote(b) = &parse("> > > > *a **b***", true).blocks[0] else {
            panic!("a quote");
        };
        assert_eq!(depth(b), 7);
    }
}
