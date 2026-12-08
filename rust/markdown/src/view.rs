//! The Markdown view: a parsed document drawn as the web's MarkdownView draws it (`prose-chat`), with its text
//! selectable across blocks and copied as text, and its links calling back.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, ClipboardItem, Context, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, SharedString, Styled, TextAlign, Window, actions, canvas,
    div, px,
};

use crate::block::{BoxStyle, Cell, Document, LayoutCache, LinkAttrs, Marker, Node, Row, TextRole};
use crate::highlight::{self, fence_lang};
use crate::inline::{Atom, Geometry, Paragraph, RunStyle};
use crate::links::{DocPath, board_doc_link, shows_url};
use crate::parse::{self, Align, Block, Doc, Inline, List, Table};
use crate::style::{self, BODY, BODY_LH, MONO, SANS, em};

actions!(markdown, [Copy, SelectAll]);

/// Binds the Markdown view's keys (copy, select all), as a browser has them.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-c", Copy, Some("Markdown")),
        KeyBinding::new("cmd-c", Copy, Some("Markdown")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Markdown")),
        KeyBinding::new("cmd-a", SelectAll, Some("Markdown")),
    ]);
}

/// The task a key names, as the page resolves it from the tasks it has loaded (taskRefs.ts's `resolveTaskRef`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLink {
    pub id: String,
    pub title: String,
    /// Found in the profile written before the key, so the whole `profile:KEY` is the link.
    pub qualified: bool,
}

/// What a link opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// Another page (a new tab, in the web app).
    Url(String),
    /// A task, by id (its dialog over the page).
    Task(String),
    /// A document of the board (its page in the board).
    Doc(DocPath),
    /// A footnote, by number, and the place it was referred to.
    Footnote(usize),
    FootnoteBack(usize, usize),
}

/// [`Markdown::on_select`].
pub type OnSelect = Rc<dyn Fn(&mut Window, &mut App)>;

pub type ResolveTask = Rc<dyn Fn(&str, &str) -> Option<TaskLink>>;
pub type OnLink = Rc<dyn Fn(&LinkTarget, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Options {
    /// MarkdownView's `code`: code blocks highlighted (HighlightedCode) rather than prose's plain `<pre>`.
    pub highlight_code: bool,
    /// Task keys found in the text, linked when `resolve_task` knows them.
    pub task_refs: bool,
    pub resolve_task: Option<ResolveTask>,
    /// The page's origin, which with the host's own addresses makes a link a board document's.
    pub origin: String,
    /// A guide's page (index.css's `.guide-prose`): 14.5px text on lines of 1.7, its headings smaller (h1 1.7em, h2
    /// 1.3em with 1.8em above, h3 1.1em), everything else in proportion.
    pub guide: bool,
    /// The attributes a link's element has on the React page (`href`, `target`), for the accessibility tree; without
    /// it, [`default_link_attrs`].
    pub link_attrs: Option<LinkAttrsOf>,
}

/// [`Options::link_attrs`].
pub type LinkAttrsOf = Rc<dyn Fn(&LinkTarget) -> Vec<(SharedString, SharedString)>>;

/// A link's attributes as MarkdownView's `<a>` has them: an address opens in a new tab, a board document in the board.
pub fn default_link_attrs(target: &LinkTarget) -> Vec<(SharedString, SharedString)> {
    match target {
        LinkTarget::Url(href) => vec![
            ("href".into(), href.clone().into()),
            ("target".into(), "_blank".into()),
            ("rel".into(), "noreferrer".into()),
        ],
        LinkTarget::Doc(doc) => vec![("href".into(), doc.path.clone().into())],
        LinkTarget::Task(_) | LinkTarget::Footnote(_) | LinkTarget::FootnoteBack(..) => vec![],
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            highlight_code: false,
            task_refs: true,
            resolve_task: None,
            origin: "http://localhost".into(),
            guide: false,
            link_attrs: None,
        }
    }
}

/// A place in the document's text: a block (its index in document order) and a byte in its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub block: usize,
    pub offset: usize,
}

/// A block's text as copied, and what goes before it after another block.
#[derive(Debug, Clone)]
struct BlockText {
    text: String,
    sep: &'static str,
}

/// The document built for drawing: its boxes, its blocks' texts and its links.
struct Built {
    root: Rc<Node>,
    blocks: Vec<BlockText>,
    links: Vec<LinkTarget>,
    /// The links' attributes, for the accessibility tree.
    link_attrs: LinkAttrs,
    cache: LayoutCache,
    /// The colours it was built with.
    palette: style::Palette,
}

pub struct Markdown {
    source: SharedString,
    doc: Doc,
    options: Options,
    focus: FocusHandle,
    built: Option<Built>,
    /// Anchor and head.
    selection: Option<(Pos, Pos)>,
    dragging: bool,
    down_at: Option<Point<Pixels>>,
    geometry: Geometry,
    on_link: Option<OnLink>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// Called once text is selected from the accessibility mirror (the page's own selection).
    on_select: Option<OnSelect>,
    /// The passages marked in the text.
    marks: Rc<Vec<crate::block::PassageMark>>,
}

impl Markdown {
    pub fn new(source: impl Into<SharedString>, options: Options, cx: &mut Context<Self>) -> Self {
        let source = source.into();
        Markdown {
            doc: parse::parse(&source, options.task_refs),
            source,
            options,
            focus: cx.focus_handle(),
            built: None,
            selection: None,
            dragging: false,
            down_at: None,
            geometry: Geometry::default(),
            on_link: None,
            on_drawn: None,
            on_select: None,
            marks: Rc::default(),
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Shows another text (a message that grows as it streams).
    pub fn set_source(&mut self, source: impl Into<SharedString>, cx: &mut Context<Self>) {
        let source = source.into();
        if source != self.source {
            self.doc = parse::parse(&source, self.options.task_refs);
            self.source = source;
            self.built = None;
            self.selection = None;
            cx.notify();
        }
    }

    pub fn on_link(&mut self, f: impl Fn(&LinkTarget, &mut Window, &mut App) + 'static) {
        self.on_link = Some(Rc::new(f));
    }

    /// Marks passages of the text (a guide's passages asked about).
    pub fn set_marks(&mut self, marks: Vec<crate::block::PassageMark>, cx: &mut Context<Self>) {
        if *self.marks != marks {
            self.marks = Rc::new(marks);
            cx.notify();
        }
    }

    /// Where `quote` is in the text: the block and its bytes, the one after `before` first (a guide's question's
    /// passage, `rangeOf`).
    pub fn find_passage(
        &mut self,
        quote: &str,
        before: Option<&str>,
    ) -> Option<(usize, Range<usize>)> {
        let quote = quote.trim();
        if quote.is_empty() {
            return None;
        }
        self.built();
        let blocks = self.blocks();
        let find = |with: Option<&str>| {
            blocks.iter().enumerate().find_map(|(i, b)| {
                let at = match with {
                    Some(before) => b
                        .text
                        .find(&format!("{before}{quote}"))
                        .map(|a| a + before.len()),
                    None => b.text.find(quote),
                }?;
                Some((i, at..at + quote.len()))
            })
        };
        before
            .filter(|b| !b.is_empty())
            .and_then(|b| find(Some(b)))
            .or_else(|| find(None))
    }

    /// Called after text is selected from the accessibility mirror (a selection the page made), as a mouse's
    /// release after selecting is.
    pub fn on_select(&mut self, f: impl Fn(&mut Window, &mut App) + 'static) {
        self.on_select = Some(Rc::new(f));
    }

    /// Called once the document has been drawn (for screenshots).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    fn built(&mut self) -> &Built {
        if self
            .built
            .as_ref()
            .is_none_or(|b| b.palette != style::palette())
        {
            let (body, lh) = if self.options.guide {
                (14.5, (1.7_f64 * 14.5) as f32)
            } else {
                (BODY, BODY_LH)
            };
            let mut b = Build {
                body,
                lh,
                options: &self.options,
                blocks: Vec::new(),
                links: Vec::new(),
            };
            let children = b.blocks(&self.doc.blocks, Cx::root());
            // The document's own first and last margins show inside it, as they do inside the padded box the page
            // puts it in (a hair of padding stops them collapsing through).
            let root = Node::Box {
                margin: (0., 0.),
                style: BoxStyle {
                    padding: [0.001, 0., 0.001, 0.],
                    ..BoxStyle::default()
                },
                marker: None,
                children,
            };
            let attrs = self.options.link_attrs.clone();
            let link_attrs = Rc::new(
                b.links
                    .iter()
                    .map(|l| match &attrs {
                        Some(f) => f(l),
                        None => default_link_attrs(l),
                    })
                    .collect(),
            );
            self.built = Some(Built {
                root: Rc::new(root),
                blocks: b.blocks,
                links: b.links,
                link_attrs,
                cache: LayoutCache::default(),
                palette: style::palette(),
            });
        }
        self.built.as_ref().unwrap()
    }

    fn blocks(&self) -> &[BlockText] {
        self.built.as_ref().map_or(&[], |b| &b.blocks)
    }

    /// The selected text, as copying gives it.
    /// The selection's anchor and head, if there is one.
    pub fn selection_range(&self) -> Option<(Pos, Pos)> {
        self.selection
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return None;
        }
        let blocks = self.blocks();
        let mut out = String::new();
        let last = end.block.min(blocks.len().saturating_sub(1));
        for (i, block) in blocks.iter().enumerate().take(last + 1).skip(start.block) {
            let t = &block.text;
            let s = if i == start.block {
                start.offset.min(t.len())
            } else {
                0
            };
            let e = if i == end.block {
                end.offset.min(t.len())
            } else {
                t.len()
            };
            if i > start.block {
                // As a browser copies: a tab between a row's cells, else the most line breaks either block asks for
                // (a paragraph two, a list item or a table row one).
                let breaks = |sep: &str| sep.matches('\n').count();
                if block.sep == "\t" {
                    out.push('\t');
                } else {
                    let n = breaks(block.sep).max(breaks(blocks[i - 1].sep)).max(1);
                    out.push_str(&"\n".repeat(n));
                }
            }
            out.push_str(t.get(s..e).unwrap_or(""));
        }
        Some(out)
    }

    /// Selects the whole document.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let blocks = self.blocks();
        if let Some(last) = blocks.len().checked_sub(1) {
            let end = blocks[last].text.len();
            self.selection = Some((
                Pos {
                    block: 0,
                    offset: 0,
                },
                Pos {
                    block: last,
                    offset: end,
                },
            ));
        }
        cx.notify();
    }

    /// Selects from `anchor` to `head` (for tests, and a thread selecting across messages).
    pub fn select(&mut self, anchor: Pos, head: Pos, cx: &mut Context<Self>) {
        self.selection = Some((anchor, head));
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// The document's height as last laid out, unrounded (GPUI gives its box the next whole pixel): a list of
    /// documents (a thread) adds up what the boxes leave out, as Chromium places each one where the last ended.
    pub fn laid_height(&self) -> Option<f32> {
        let built = self.built.as_ref()?;
        let cache = built.cache.borrow();
        cache.as_ref().map(|(_, laid)| laid.height)
    }

    /// Where block `index`'s text was last painted, and its text.
    pub fn block(&self, index: usize) -> Option<(gpui::Bounds<Pixels>, &str)> {
        let bounds = self.geometry.borrow().get(index)?.as_ref()?.bounds;
        Some((bounds, &self.blocks().get(index)?.text))
    }

    /// The place in the text nearest to `p`, as last painted.
    pub fn pos_at(&self, p: Point<Pixels>) -> Option<Pos> {
        let geometry = self.geometry.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (i, placed) in geometry.iter().enumerate() {
            let Some(placed) = placed else { continue };
            let b = placed.bounds;
            let away = |v: Pixels, lo: Pixels, hi: Pixels| {
                if v < lo {
                    (lo - v).as_f32()
                } else if v > hi {
                    (v - hi).as_f32()
                } else {
                    0.
                }
            };
            // Nearest by height first, then sideways (table cells on one row).
            let d = away(p.y, b.top(), b.bottom()) * 10_000. + away(p.x, b.left(), b.right());
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, i));
            }
        }
        let (_, i) = best?;
        let placed = geometry[i].as_ref()?;
        Some(Pos {
            block: i,
            offset: placed.index_at(p),
        })
    }

    fn link_at(&self, p: Point<Pixels>) -> Option<LinkTarget> {
        let link = self
            .geometry
            .borrow()
            .iter()
            .flatten()
            .find(|g| g.bounds.contains(&p))
            .and_then(|g| g.link_at(p))?;
        self.built.as_ref()?.links.get(link).cloned()
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(pos) = self.pos_at(e.position) else {
            self.selection = None;
            cx.notify();
            return;
        };
        self.down_at = Some(e.position);
        let text = self
            .blocks()
            .get(pos.block)
            .map(|b| b.text.clone())
            .unwrap_or_default();
        let at = |offset| Pos {
            block: pos.block,
            offset,
        };
        match e.click_count {
            2 => {
                let r = word_at(&text, pos.offset);
                self.selection = Some((at(r.start), at(r.end)));
            }
            n if n >= 3 => self.selection = Some((at(0), at(text.len()))),
            _ => {
                self.selection = match self.selection {
                    Some((anchor, _)) if e.modifiers.shift => Some((anchor, pos)),
                    _ => Some((pos, pos)),
                };
                self.dragging = true;
            }
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let (Some((anchor, _)), Some(pos)) = (self.selection, self.pos_at(e.position)) {
            self.selection = Some((anchor, pos));
            cx.notify();
        }
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        let clicked = self.down_at.take().is_some_and(|d| {
            (d.x - e.position.x).abs() < px(3.) && (d.y - e.position.y).abs() < px(3.)
        });
        if clicked
            && e.click_count == 1
            && let Some(target) = self.link_at(e.position)
            && let Some(on_link) = self.on_link.clone()
        {
            self.selection = None;
            cx.notify();
            on_link(&target, window, cx);
        }
    }

    /// What of each block is selected.
    fn selections(&self) -> Vec<Option<Range<usize>>> {
        let blocks = self.blocks();
        let Some((a, b)) = self.selection else {
            return vec![None; blocks.len()];
        };
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        blocks
            .iter()
            .enumerate()
            .map(|(i, block)| {
                if i < s.block || i > e.block || s == e {
                    return None;
                }
                let start = if i == s.block { s.offset } else { 0 };
                // A block selected past its end shows its line break selected.
                let end = if i == e.block {
                    e.offset
                } else {
                    block.text.len() + 1
                };
                Some(start..end)
            })
            .collect()
    }
}

/// The word around `at` (letters, digits and `_`; or the run of other characters there).
fn word_at(text: &str, at: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let at = at.min(text.len());
    let kind = text[at..]
        .chars()
        .next()
        .or_else(|| text[..at].chars().next_back())
        .map(is_word);
    let Some(kind) = kind else { return at..at };
    let same = |c: char| is_word(c) == kind && !c.is_whitespace();
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| same(*c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .take_while(|(_, c)| same(*c))
        .last()
        .map_or(at, |(i, c)| at + i + c.len_utf8());
    start..end
}

impl Focusable for Markdown {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Markdown {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let built = self.built();
        let (root, cache, links) = (
            built.root.clone(),
            built.cache.clone(),
            built.link_attrs.clone(),
        );
        let doc = Document {
            root,
            cache,
            geometry: self.geometry.clone(),
            selections: Rc::new(self.selections()),
            selection_color: style::selection(),
            links,
            marks: self.marks.clone(),
            on_select: Some({
                let me = cx.entity().downgrade();
                Rc::new(
                    move |block, range: Range<usize>, window: &mut Window, cx: &mut App| {
                        let then = me
                            .update(cx, |md, cx| {
                                md.select(
                                    Pos {
                                        block,
                                        offset: range.start,
                                    },
                                    Pos {
                                        block,
                                        offset: range.end,
                                    },
                                    cx,
                                );
                                md.on_select.clone()
                            })
                            .ok()
                            .flatten();
                        if let Some(f) = then {
                            f(window, cx);
                        }
                    },
                )
            }),
        };
        if let Some(drawn) = self.on_drawn.take() {
            drawn();
        }
        let this = cx.entity().downgrade();
        // Every move and release, so a selection follows the mouse out of the document.
        let watch = canvas(
            |_, _, _| {},
            move |_, _, window: &mut Window, _cx: &mut App| {
                let t = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _window, cx| {
                    if phase == gpui::DispatchPhase::Bubble
                        && let Some(t) = t.upgrade()
                    {
                        t.update(cx, |v, cx| v.mouse_move(e, cx));
                    }
                });
                let t = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Bubble
                        && e.button == MouseButton::Left
                        && let Some(t) = t.upgrade()
                    {
                        t.update(cx, |v, cx| v.mouse_up(e, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0();
        div()
            .key_context("Markdown")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| this.mouse_down(e, window, cx)),
            )
            .relative()
            .w_full()
            // MarkdownView's `<div className="prose-chat">` (GuideMarkdown's adds `guide-prose`), which checks find
            // a message's links in.
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr(
                    "class",
                    if self.options.guide {
                        "prose-chat guide-prose"
                    } else {
                        "prose-chat"
                    },
                ),
            ))
            .child(watch)
            .child(doc)
            .child(huntaway_a11y::close())
    }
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
    blocks: Vec<BlockText>,
    links: Vec<LinkTarget>,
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
                    match found {
                        None => out.push(Atom::Text(text.clone(), ix.base.clone())),
                        Some(task) => {
                            let link = self.link(LinkTarget::Task(task.id.clone()));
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
                    let link = self.link(LinkTarget::Footnote(*n));
                    let mut s = link_ix(ix, link).base;
                    s.size = ix.base.size * 0.75;
                    s.raise = s.size * 0.5;
                    out.push(Atom::Text(n.to_string(), s));
                }
                Inline::FootnoteBack(n, k) => {
                    let link = self.link(LinkTarget::FootnoteBack(*n, *k));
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

    #[test]
    fn words_for_double_click() {
        let t = "a paragraph, with HE-12 in it";
        assert_eq!(&t[word_at(t, 4)], "paragraph");
        assert_eq!(&t[word_at(t, 2)], "paragraph");
        assert_eq!(&t[word_at(t, 11)], ",");
        assert_eq!(&t[word_at(t, 19)], "HE");
        assert_eq!(word_at("", 0), 0..0);
    }
}
