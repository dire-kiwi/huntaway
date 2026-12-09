//! A parsed document made into the boxes it's drawn as ([`crate::block`]), with prose-chat's sizes, margins and colours.

use std::rc::Rc;

use gpui::{FontWeight, Hsla, TextAlign};

use crate::block::{BoxStyle, Cell, Marker, Node, Row, TextRole};
use crate::highlight::{self, fence_lang};
use crate::inline::{Atom, Paragraph, RunStyle};
use crate::links::{board_doc_link, shows_url};
use crate::parse::{self, Align, Block, Doc, Inline, List, Table};
use crate::style::{self, BODY, BODY_LH, MONO, SANS, em};
use crate::view::{BlockText, LinkTarget, Options, TaskLink};

/// A key in the text, and the task it named when the document was built.
pub(crate) type FoundTask = (String, String, Option<TaskLink>);

/// What a document is drawn from.
pub(crate) struct Made {
    pub root: Node,
    pub blocks: Vec<BlockText>,
    pub links: Vec<LinkTarget>,
    pub tasks: Vec<FoundTask>,
}

/// Builds `doc` with `options`.
pub(crate) fn build(doc: &Doc, options: &Options) -> Made {
    let (body, lh) = if options.guide {
        (14.5, (1.7_f64 * 14.5) as f32)
    } else {
        (BODY, BODY_LH)
    };
    let mut b = Build {
        body,
        lh,
        options,
        notes: &doc.notes,
        blocks: Vec::new(),
        links: Vec::new(),
        tasks: Vec::new(),
    };
    let children = b.blocks(&doc.blocks, Cx::root());
    // The document's own first and last margins show inside it, as they do inside the padded box the page puts it in
    // (a hair of padding stops them collapsing through).
    let root = Node::Box {
        margin: (0., 0.),
        style: BoxStyle {
            padding: [0.001, 0., 0.001, 0.],
            ..BoxStyle::default()
        },
        marker: None,
        children,
    };
    Made {
        root,
        blocks: b.blocks,
        links: b.links,
        tasks: b.tasks,
    }
}

/// The name of a footnote as its links' addresses have it (micromark's `normalizeUri`).
fn note_id(name: &str) -> String {
    let mut out = String::new();
    for b in name.to_lowercase().bytes() {
        if b.is_ascii_alphanumeric() || b"!#$%&'()*+,-./:;=?@_~".contains(&b) {
            out.push(char::from(b));
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Where a block is, for the rules that depend on it.
#[derive(Clone, Copy)]
struct Cx {
    /// A child of the document itself (`.prose > …` rules).
    root: bool,
    /// In a list (`ul ul`…: nested lists' margins).
    in_list: bool,
    /// An item of a list that is a child of the document (`> ul > li p`).
    top_item: bool,
    /// In a blockquote: its text italic, medium and its own colour, code not coloured.
    quote: bool,
}

impl Cx {
    fn root() -> Self {
        Cx {
            root: true,
            in_list: false,
            top_item: false,
            quote: false,
        }
    }
    fn inner(self) -> Self {
        Cx {
            root: false,
            top_item: false,
            ..self
        }
    }
}

/// The inline context: the run style text starts from, and how code and links in it look.
#[derive(Clone)]
struct Ix {
    base: RunStyle,
    /// Inline code's size here (`em(12, 14)` of the text; 18px in an h2, 16px in an h3).
    code_size: f32,
    /// Inline code's colour: `None` inherits the text's (in links, headings, quotes, table heads).
    code_color: Option<Hsla>,
    /// Strong text's colour: `None` inherits (in links, quotes, table heads).
    bold_color: Option<Hsla>,
}

impl Ix {
    fn body() -> Self {
        Ix {
            base: RunStyle {
                family: SANS.into(),
                weight: FontWeight::NORMAL,
                italic: false,
                size: BODY,
                color: style::body(),
                underline: false,
                strike: false,
                code: None,
                raise: 0.,
                link: None,
            },
            code_size: 12.,
            code_color: Some(style::code()),
            bold_color: Some(style::bold()),
        }
    }
}

fn heavier(a: FontWeight, b: FontWeight) -> FontWeight {
    if a.0 >= b.0 { a } else { b }
}

struct Build<'a> {
    /// The body's size and line height (prose-chat's, or a guide's).
    body: f32,
    lh: f32,
    options: &'a Options,
    /// The footnotes' names, by number.
    notes: &'a [String],
    blocks: Vec<BlockText>,
    links: Vec<LinkTarget>,
    tasks: Vec<FoundTask>,
}

impl Build<'_> {
    fn blocks(&mut self, blocks: &[Block], cx: Cx) -> Vec<Node> {
        let n = blocks.len();
        let mut out = Vec::with_capacity(n);
        for (i, block) in blocks.iter().enumerate() {
            let Some(mut node) = self.block(block, cx) else {
                continue;
            };
            let (mut mt, mut mb) = node.margin();
            // `h2 + *`, `h3 + *`, `h4 + *`, `hr + *`: no top margin after a heading or a rule; `> :first-child`,
            // `> :last-child`: none at the document's ends.
            if (i > 0
                && matches!(
                    blocks[i - 1],
                    Block::Heading { level: 2..=4, .. } | Block::Rule
                ))
                || (cx.root && i == 0)
            {
                mt = 0.;
            }
            if cx.root && i + 1 == n {
                mb = 0.;
            }
            node.set_margin((mt, mb));
            out.push(node);
        }
        out
    }

    fn block(&mut self, block: &Block, cx: Cx) -> Option<Node> {
        Some(match block {
            Block::Paragraph(inlines) => {
                let ix = self.ix(cx);
                let atoms = self.atoms(inlines, &ix);
                self.text(
                    atoms,
                    &ix.base,
                    self.lh,
                    TextAlign::Left,
                    "\n\n",
                    (em(16., 14., self.body), em(16., 14., self.body)),
                )?
            }
            Block::Html(text) => {
                let ix = self.ix(cx);
                let atoms = vec![Atom::Text(text.clone(), ix.base.clone())];
                self.text(atoms, &ix.base, self.lh, TextAlign::Left, "\n\n", (0., 0.))?
            }
            Block::Heading { level, content } => {
                let (size, lh, weight, margin) =
                    heading(*level, self.body, self.lh, self.options.guide);
                let mut ix = self.ix(cx);
                ix.base.size = size;
                ix.base.weight = weight;
                ix.code_size = match level {
                    2 => em(18., 20., size),
                    3 => em(16., 18., size),
                    _ => em(12., 14., size),
                };
                if *level <= 4 {
                    ix.base.color = style::headings();
                    ix.code_color = None;
                    ix.bold_color = None;
                }
                let atoms = self.atoms(content, &ix);
                let mut node = self.text(atoms, &ix.base, lh, TextAlign::Left, "\n\n", margin)?;
                if let Node::Text { role, .. } = &mut node {
                    *role = TextRole::Heading(*level);
                }
                node
            }
            Block::Quote(blocks) => {
                let inner = Cx {
                    quote: true,
                    ..cx.inner()
                };
                // The quote marks: before its first paragraph's text and after its last's.
                let mut blocks = blocks.clone();
                let first_p = blocks.iter().position(|b| matches!(b, Block::Paragraph(_)));
                let last_p = blocks
                    .iter()
                    .rposition(|b| matches!(b, Block::Paragraph(_)));
                if let Some(i) = first_p
                    && let Block::Paragraph(p) = &mut blocks[i]
                {
                    p.insert(0, Inline::Text("\u{201c}".into()));
                }
                if let Some(i) = last_p
                    && let Block::Paragraph(p) = &mut blocks[i]
                {
                    p.push(Inline::Text("\u{201d}".into()));
                }
                Node::Box {
                    margin: (em(24., 18., self.body), em(24., 18., self.body)),
                    style: BoxStyle {
                        padding: [0., 0., 0., em(20., 18., self.body)],
                        border: [0., 0., 0., 4.],
                        border_color: Some(style::line_strong()),
                        ..BoxStyle::default()
                    },
                    marker: None,
                    children: self.blocks(&blocks, inner),
                }
            }
            Block::List(list) => self.list(list, cx),
            Block::Code { lang, text } => self.code(lang.as_deref(), text),
            Block::Table(table) => self.table(table),
            Block::Rule => Node::Box {
                margin: (em(40., 14., self.body), em(40., 14., self.body)),
                style: BoxStyle {
                    border: [1., 0., 0., 0.],
                    border_color: Some(style::line()),
                    ..BoxStyle::default()
                },
                marker: None,
                children: Vec::new(),
            },
            Block::Footnotes(notes) => {
                // react-markdown's section: `Footnotes` (its sr-only class has no style in the board's CSS, so it
                // shows) and the notes, numbered.
                let heading = Block::Heading {
                    level: 2,
                    content: vec![Inline::Text("Footnotes".into())],
                };
                let list = Block::List(List {
                    ordered: Some(1),
                    tight: false,
                    items: notes
                        .iter()
                        .map(|blocks| parse::Item {
                            task: None,
                            blocks: blocks.clone(),
                        })
                        .collect(),
                });
                Node::Box {
                    margin: (0., 0.),
                    style: BoxStyle::default(),
                    marker: None,
                    children: self.blocks(&[heading, list], cx.inner()),
                }
            }
        })
    }

    fn ix(&self, cx: Cx) -> Ix {
        let mut ix = Ix::body();
        ix.base.size = self.body;
        ix.code_size = em(12., 14., self.body);
        if cx.quote {
            ix.base.italic = true;
            ix.base.weight = FontWeight::MEDIUM;
            ix.base.color = style::quotes();
            ix.code_color = None;
            ix.bold_color = None;
        }
        ix
    }

    /// A paragraph of `atoms` (none when it has nothing to show), registered as a block of the text.
    fn text(
        &mut self,
        atoms: Vec<Atom>,
        base: &RunStyle,
        line_height: f32,
        align: TextAlign,
        sep: &'static str,
        margin: (f32, f32),
    ) -> Option<Node> {
        let para = Paragraph::new(atoms, base.font(), base.size, line_height, align, false);
        if para.is_empty() {
            return None;
        }
        Some(self.text_node(para, sep, margin, false))
    }

    fn text_node(
        &mut self,
        para: Paragraph,
        sep: &'static str,
        margin: (f32, f32),
        nowrap: bool,
    ) -> Node {
        let index = self.register(&para, sep);
        Node::Text {
            margin,
            para: Rc::new(para),
            index,
            nowrap,
            role: TextRole::Paragraph,
        }
    }

    fn register(&mut self, para: &Paragraph, sep: &'static str) -> usize {
        self.blocks.push(BlockText {
            text: para.text.clone(),
            sep,
        });
        self.blocks.len() - 1
    }

    fn note(&self, n: usize) -> String {
        note_id(self.notes.get(n - 1).map_or("", |n| n))
    }

    fn link(&mut self, target: LinkTarget) -> usize {
        self.links.push(target);
        self.links.len() - 1
    }

    fn atoms(&mut self, inlines: &[Inline], ix: &Ix) -> Vec<Atom> {
        let mut out = Vec::new();
        self.push_atoms(inlines, ix, &mut out);
        out
    }

    fn push_atoms(&mut self, inlines: &[Inline], ix: &Ix, out: &mut Vec<Atom>) {
        for i in inlines {
            match i {
                Inline::Text(t) => out.push(Atom::Text(t.clone(), ix.base.clone())),
                Inline::Break => out.push(Atom::Break),
                Inline::Checkbox(done) => out.push(Atom::Checkbox(*done)),
                Inline::Code(t) => {
                    let mut s = ix.base.clone();
                    s.family = MONO.into();
                    s.weight = FontWeight::NORMAL;
                    s.size = ix.code_size;
                    if let Some(c) = ix.code_color {
                        s.color = c;
                    }
                    s.code = Some(style::code_bg());
                    out.push(Atom::Text(t.clone(), s));
                }
                Inline::Emph(c) => {
                    let mut ix = ix.clone();
                    ix.base.italic = true;
                    self.push_atoms(c, &ix, out);
                }
                Inline::Strong(c) => {
                    let mut ix = ix.clone();
                    ix.base.weight = heavier(FontWeight::SEMIBOLD, ix.base.weight);
                    if let Some(color) = ix.bold_color {
                        ix.base.color = color;
                    }
                    self.push_atoms(c, &ix, out);
                }
                Inline::Strike(c) => {
                    let mut ix = ix.clone();
                    ix.base.strike = true;
                    self.push_atoms(c, &ix, out);
                }
                Inline::Link { href, children } => {
                    let doc = board_doc_link(href, &self.options.origin);
                    let target = match &doc {
                        Some(doc) => LinkTarget::Doc(doc.clone()),
                        None => LinkTarget::Url(href.clone()),
                    };
                    let link = self.link(target);
                    let ix = link_ix(ix, link);
                    let plain = children.iter().all(|c| matches!(c, Inline::Text(_)));
                    match doc {
                        // DocLink: a link shown as its URL shows the document's book and slug instead.
                        Some(doc) if plain && shows_url(&parse::inline_text(children)) => {
                            out.push(Atom::Icon {
                                path: "markdown/book-open.svg".into(),
                                size: 12.,
                                gap: 4.,
                                drop: 1.,
                                style: ix.base.clone(),
                            });
                            let label = match doc.version {
                                Some(v) => format!("{} (v{v})", doc.slug),
                                None => doc.slug.clone(),
                            };
                            out.push(Atom::Text(label, ix.base.clone()));
                        }
                        _ => self.push_atoms(children, &ix, out),
                    }
                }
                Inline::TaskRef { key, profile, text } => {
                    let found = self
                        .options
                        .resolve_task
                        .as_ref()
                        .and_then(|r| r(key, profile));
                    self.tasks
                        .push((key.clone(), profile.clone(), found.clone()));
                    match found {
                        None => out.push(Atom::Text(text.clone(), ix.base.clone())),
                        Some(task) => {
                            let link = self.link(LinkTarget::Task(task.id, task.title));
                            let lix = link_ix(ix, link);
                            if task.qualified || profile.is_empty() {
                                out.push(Atom::Text(text.clone(), lix.base));
                            } else {
                                // A word before the key that isn't a profile's name stays text before the link.
                                out.push(Atom::Text(format!("{profile}:"), ix.base.clone()));
                                out.push(Atom::Text(key.clone(), lix.base));
                            }
                        }
                    }
                }
                Inline::FootnoteRef(n) => {
                    // `<sup>`: three quarters of the size, raised half its own size (Tailwind's preflight).
                    let link = self.link(LinkTarget::Url(format!(
                        "#user-content-fn-{}",
                        self.note(*n)
                    )));
                    let mut s = link_ix(ix, link).base;
                    s.size = ix.base.size * 0.75;
                    s.raise = s.size * 0.5;
                    out.push(Atom::Text(n.to_string(), s));
                }
                Inline::FootnoteBack(n, k) => {
                    let mut at = format!("#user-content-fnref-{}", self.note(*n));
                    if *k > 1 {
                        at += &format!("-{k}");
                    }
                    let link = self.link(LinkTarget::Url(at));
                    let base = link_ix(ix, link).base;
                    out.push(Atom::Text("\u{21a9}".into(), base.clone()));
                    if *k > 1 {
                        let mut s = base;
                        s.size = ix.base.size * 0.75;
                        s.raise = s.size * 0.5;
                        out.push(Atom::Text(k.to_string(), s));
                    }
                }
            }
        }
    }

    fn list(&mut self, list: &List, cx: Cx) -> Node {
        let inner = Cx {
            in_list: true,
            top_item: cx.root,
            ..cx.inner()
        };
        let items = list
            .items
            .iter()
            .enumerate()
            .map(|(n, item)| {
                let count = item.blocks.len();
                let mut children = Vec::new();
                for (i, block) in item.blocks.iter().enumerate() {
                    let node = match block {
                        // A tight list's paragraphs are their text, with no margins.
                        Block::Paragraph(inlines) if list.tight => {
                            let ix = self.ix(inner);
                            let atoms = self.atoms(inlines, &ix);
                            self.text(atoms, &ix.base, self.lh, TextAlign::Left, "\n", (0., 0.))
                        }
                        Block::Paragraph(inlines) => {
                            let ix = self.ix(inner);
                            let atoms = self.atoms(inlines, &ix);
                            let sep = if i == 0 { "\n" } else { "\n\n" };
                            // `> ul > li p`: 8px (an `ol`'s are a paragraph's 16px); `> ul > li > p:first-child`
                            // and `> ol > li > p:first-child`: 16px above, the last's 16px below.
                            let (mut mt, mut mb) = if inner.top_item && list.ordered.is_none() {
                                (8., 8.)
                            } else {
                                (em(16., 14., self.body), em(16., 14., self.body))
                            };
                            if inner.top_item && i == 0 {
                                mt = em(16., 14., self.body);
                            }
                            if inner.top_item && i + 1 == count {
                                mb = em(16., 14., self.body);
                            }
                            self.text(atoms, &ix.base, self.lh, TextAlign::Left, sep, (mt, mb))
                        }
                        other => self.block(
                            other,
                            Cx {
                                root: false,
                                ..inner
                            },
                        ),
                    };
                    children.extend(node);
                }
                let marker = match list.ordered {
                    Some(start) => {
                        let mut s = Ix::body().base;
                        s.color = style::markers();
                        let para = Paragraph::new(
                            vec![Atom::Text(format!("{}.", start + n as u64), s.clone())],
                            s.font(),
                            self.body,
                            self.lh,
                            TextAlign::Left,
                            false,
                        );
                        // `3. `: the number and a space, ending at the item's box.
                        Marker::Number {
                            para: Rc::new(para),
                            gap: 3.89,
                        }
                    }
                    // Chromium's disc: about a third of the font's ascent, centred 13px before the item's box.
                    None => Marker::Disc {
                        diameter: 4.4,
                        dx: 13.,
                        dy: 4.35,
                        color: style::markers(),
                    },
                };
                Node::Box {
                    margin: (em(4., 14., self.body), em(4., 14., self.body)),
                    style: BoxStyle {
                        padding: [0., 0., 0., em(6., 14., self.body)],
                        ..BoxStyle::default()
                    },
                    marker: Some(marker),
                    children,
                }
            })
            .collect();
        Node::Box {
            margin: if cx.in_list {
                (em(8., 14., self.body), em(8., 14., self.body))
            } else {
                (em(16., 14., self.body), em(16., 14., self.body))
            },
            style: BoxStyle {
                padding: [0., 0., 0., em(22., 14., self.body)],
                ..BoxStyle::default()
            },
            marker: None,
            children: items,
        }
    }

    fn code(&mut self, lang: Option<&str>, text: &str) -> Node {
        let highlight = self.options.highlight_code;
        // HighlightedCode: 12.5px on 18.75px lines, 12px of padding; prose's `<pre>`: its 12.5px with the code in it
        // at `em(12, 14)` of that, on 20.83px lines.
        let (font_size, strut, lh, pad, color, bg, margin) = if highlight {
            (
                12.5,
                12.5,
                18.75,
                [12., 12., 12., 12.],
                style::hex(highlight::DEFAULT_FG),
                style::code_block_bg(),
                (12., 12.),
            )
        } else {
            (
                em(12., 14., 12.5),
                12.5,
                em(20., 12., 12.5),
                [
                    em(8., 12., 12.5),
                    em(12., 12., 12.5),
                    em(8., 12., 12.5),
                    em(12., 12., 12.5),
                ],
                style::pre_code(),
                style::pre_bg(),
                (em(20., 12., 12.5), em(20., 12., 12.5)),
            )
        };
        let base = RunStyle {
            family: MONO.into(),
            weight: FontWeight::NORMAL,
            italic: false,
            size: font_size,
            color,
            underline: false,
            strike: false,
            code: None,
            raise: 0.,
            link: None,
        };
        let runs = if highlight {
            fence_lang(lang).and_then(|l| highlight::highlight(&l, text))
        } else {
            None
        };
        let atoms = match runs {
            Some(lines) => {
                let mut atoms = Vec::new();
                for (n, (line, runs)) in text.split('\n').zip(lines).enumerate() {
                    if n > 0 {
                        atoms.push(Atom::Text("\n".into(), base.clone()));
                    }
                    let mut at = 0;
                    for r in runs {
                        let mut s = base.clone();
                        s.color = style::hex(r.color);
                        s.italic = r.italic;
                        if r.bold {
                            s.weight = FontWeight::SEMIBOLD;
                        }
                        atoms.push(Atom::Text(line[at..at + r.len].to_string(), s));
                        at += r.len;
                    }
                    if at < line.len() {
                        atoms.push(Atom::Text(line[at..].to_string(), base.clone()));
                    }
                }
                atoms
            }
            None => vec![Atom::Text(text.to_string(), base.clone())],
        };
        let para = Paragraph::new(atoms, base.font(), strut, lh, TextAlign::Left, true);
        let mut text = self.text_node(para, "\n\n", (0., 0.), true);
        if let Node::Text { role, .. } = &mut text {
            *role = TextRole::Code(if highlight { fence_lang(lang) } else { None });
        }
        Node::Box {
            margin,
            style: BoxStyle {
                padding: pad,
                border: [1., 1., 1., 1.],
                border_color: Some(style::line()),
                radius: 8.,
                background: Some(bg),
                clip: true,
                ..BoxStyle::default()
            },
            marker: None,
            children: vec![text],
        }
    }

    fn table(&mut self, table: &Table) -> Node {
        let cols = table.aligns.len().max(table.head.len());
        let mut head = Ix::body();
        head.base.size = 12.;
        head.base.weight = FontWeight::SEMIBOLD;
        head.base.color = style::headings();
        head.code_size = 12. * 12. / 14.;
        head.code_color = None;
        head.bold_color = None;
        let mut body = Ix::body();
        body.base.size = 12.;
        body.code_size = 12. * 12. / 14.;
        let n_rows = table.rows.len() + 1;
        let mut rows = Vec::with_capacity(n_rows);
        for (r, cells) in std::iter::once(&table.head).chain(&table.rows).enumerate() {
            let ix = if r == 0 { &head } else { &body };
            let cells = (0..cols)
                .map(|c| {
                    let inlines = cells.get(c).cloned().unwrap_or_default();
                    let atoms = self.atoms(&inlines, ix);
                    let align = match table.aligns.get(c) {
                        Some(Align::Center) => TextAlign::Center,
                        Some(Align::Right) => TextAlign::Right,
                        _ => TextAlign::Left,
                    };
                    let para = Paragraph::new(atoms, ix.base.font(), 12., 18., align, false);
                    let text = (!para.is_empty()).then(|| {
                        let index = self.register(&para, if c == 0 { "\n" } else { "\t" });
                        (Rc::new(para), index)
                    });
                    // `thead th`, `tbody td`: 12px either side, none at the table's edges.
                    let padding = (
                        if c == 0 { 0. } else { 12. },
                        if c + 1 == cols { 0. } else { 12. },
                    );
                    Cell { text, padding }
                })
                .collect();
            rows.push(Row {
                cells,
                padding: if r == 0 { (0., 8.) } else { (8., 8.) },
                border: if r == 0 {
                    Some(style::line_strong())
                } else if r + 1 < n_rows {
                    Some(style::line())
                } else {
                    None
                },
            });
        }
        Node::Table {
            margin: (24., 24.),
            rows,
        }
    }
}

/// A link's look: the links' colour, underlined, medium; code and strong text in it take its colour.
fn link_ix(ix: &Ix, link: usize) -> Ix {
    let mut ix = ix.clone();
    ix.base.color = style::links();
    ix.base.underline = true;
    ix.base.weight = heavier(FontWeight::MEDIUM, ix.base.weight);
    ix.base.link = Some(link);
    ix.code_color = None;
    ix.bold_color = None;
    ix
}

/// A heading's size, line height, weight and margins (prose-sm's; h5 and h6 have none of their own).
fn heading(level: u8, body: f32, body_lh: f32, guide: bool) -> (f32, f32, FontWeight, (f32, f32)) {
    if guide {
        // `.guide-prose :where(h1)`… over prose-sm's: the sizes and margins it sets, the line heights prose-sm's.
        let (size, lh, weight, margin) = match level {
            1 => {
                let size = (1.7_f64 * f64::from(body)) as f32;
                (
                    size,
                    em(36., 30., size),
                    FontWeight::EXTRA_BOLD,
                    (0., (0.6_f64 * f64::from(size)) as f32),
                )
            }
            2 => {
                let size = (1.3_f64 * f64::from(body)) as f32;
                (
                    size,
                    em(28., 20., size),
                    FontWeight::BOLD,
                    ((1.8_f64 * f64::from(size)) as f32, em(16., 20., size)),
                )
            }
            3 => {
                let size = (1.1_f64 * f64::from(body)) as f32;
                (
                    size,
                    em(28., 18., size),
                    FontWeight::SEMIBOLD,
                    (em(28., 18., size), em(8., 18., size)),
                )
            }
            4 => (
                body,
                em(20., 14., body),
                FontWeight::SEMIBOLD,
                (em(20., 14., body), em(8., 14., body)),
            ),
            _ => (body, body_lh, FontWeight::NORMAL, (0., 0.)),
        };
        return (size, lh, weight, margin);
    }
    let _ = body_lh;
    match level {
        1 => (
            30.,
            em(36., 30., 30.),
            FontWeight::EXTRA_BOLD,
            (0., em(24., 30., 30.)),
        ),
        2 => (
            20.,
            em(28., 20., 20.),
            FontWeight::BOLD,
            (em(32., 20., 20.), em(16., 20., 20.)),
        ),
        3 => (
            18.,
            em(28., 18., 18.),
            FontWeight::SEMIBOLD,
            (em(28., 18., 18.), em(8., 18., 18.)),
        ),
        4 => (
            BODY,
            em(20., 14., BODY),
            FontWeight::SEMIBOLD,
            (em(20., 14., BODY), em(8., 14., BODY)),
        ),
        _ => (BODY, BODY_LH, FontWeight::NORMAL, (0., 0.)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(text: &str) -> Vec<LinkTarget> {
        build(&parse::parse(text, true), &crate::demo::options(false)).links
    }

    // As react-markdown makes them (`remark-rehype`'s clobber prefix, its numbered back references).
    #[test]
    fn a_footnotes_links_are_addresses_in_the_page() {
        let at: Vec<String> = links("One[^Näme], two[^Näme].\n\n[^Näme]: The note.")
            .into_iter()
            .map(|l| match l {
                LinkTarget::Url(u) => u,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            at,
            [
                "#user-content-fn-n%C3%A4me",
                "#user-content-fn-n%C3%A4me",
                "#user-content-fnref-n%C3%A4me",
                "#user-content-fnref-n%C3%A4me-2",
            ]
        );
    }

    #[test]
    fn a_task_key_links_to_its_task_and_says_its_title() {
        let found = links("See HE-12 and fix:SD-3, not HE-99.");
        let task = |id: &str, title: &str| LinkTarget::Task(id.into(), title.into());
        assert_eq!(found, [task("t1", "Port the board"), task("t2", "Ship it")]);
        let attrs = crate::default_link_attrs(&found[0]);
        assert_eq!(
            attrs,
            [
                ("href".into(), "/t/t1".into()),
                ("title".into(), "Port the board".into())
            ]
        );
    }
}
