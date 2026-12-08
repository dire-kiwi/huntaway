//! The Markdown view: a parsed document drawn as the web's MarkdownView draws it (`prose-chat`), with its text
//! selectable across blocks and copied as text ([`crate::select`]), and its links calling back.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, HitboxBehavior, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, SharedString, StatefulInteractiveElement, Styled, Window, actions, canvas, div,
};

use crate::block::{Document, LayoutCache, LinkAttrs, Node};
use crate::build::{self, FoundTask};
use crate::inline::Geometry;
use crate::links::DocPath;
use crate::parse::{self, Doc};
use crate::select::{self, Lines, Mouse, Pos, Shape};
use crate::style;

actions!(markdown, [Copy, SelectAll]);

/// Binds the keys of selected text (copy, select all), as a browser has them: in a Markdown text with the keys, and on
/// the page (`Shell`) with none of its own under them, where its root answers with [`select::on_copy`] and
/// [`select::on_select_all`].
pub fn init(cx: &mut App) {
    cx.bind_keys(
        ["Markdown", "Shell && !Terminal"]
            .into_iter()
            .flat_map(|on| {
                [
                    KeyBinding::new("ctrl-c", Copy, Some(on)),
                    KeyBinding::new("cmd-c", Copy, Some(on)),
                    KeyBinding::new("ctrl-a", SelectAll, Some(on)),
                    KeyBinding::new("cmd-a", SelectAll, Some(on)),
                ]
            }),
    );
}

thread_local! {
    /// A link is being opened by the middle button.
    static MIDDLE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the link being opened is for a new tab: pressed with a key held, or the middle button.
pub fn opens_new_tab(window: &Window) -> bool {
    let m = window.modifiers();
    MIDDLE.get() || m.control || m.platform || m.shift || m.alt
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
    /// Another page (a new tab, in the web app), or a footnote of this one (`#user-content-fn-1`).
    Url(String),
    /// A task, by id, and its title (its dialog over the page).
    Task(String, String),
    /// A document of the board (its page in the board).
    Doc(DocPath),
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

/// A link's attributes as MarkdownView's `<a>` has them: an address opens in a new tab, a board document in the board,
/// a task's key says the task's title.
pub fn default_link_attrs(target: &LinkTarget) -> Vec<(SharedString, SharedString)> {
    match target {
        LinkTarget::Url(href) => vec![
            ("href".into(), href.clone().into()),
            ("target".into(), "_blank".into()),
            ("rel".into(), "noreferrer".into()),
        ],
        LinkTarget::Doc(doc) => vec![("href".into(), doc.path.clone().into())],
        LinkTarget::Task(id, title) => vec![
            ("href".into(), format!("/t/{id}").into()),
            ("title".into(), title.clone().into()),
        ],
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

/// A block's text as copied, and what goes before it after another block.
#[derive(Debug, Clone)]
pub(crate) struct BlockText {
    pub text: String,
    pub sep: &'static str,
}

impl Lines for Vec<BlockText> {
    fn count(&self) -> usize {
        self.len()
    }
    fn text(&self, block: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.get(block).map_or("", |b| &b.text))
    }
    /// As a browser copies: a tab between a row's cells, else the most line breaks either block asks for (a paragraph
    /// two, a list item or a table row one).
    fn sep(&self, block: usize) -> &'static str {
        let before = block.checked_sub(1).map_or("\n", |b| self[b].sep);
        match self[block].sep {
            "\n" if before == "\n\n" => before,
            sep => sep,
        }
    }
}

/// The document built for drawing: its boxes, its blocks' texts and its links.
struct Built {
    root: Rc<Node>,
    blocks: Rc<Vec<BlockText>>,
    links: Vec<LinkTarget>,
    /// The tasks its keys named when it was built.
    tasks: Vec<FoundTask>,
    /// The links' attributes, for the accessibility tree.
    link_attrs: LinkAttrs,
    cache: LayoutCache,
}

pub struct Markdown {
    source: SharedString,
    doc: Doc,
    options: Options,
    focus: FocusHandle,
    built: Option<Built>,
    /// Its name in the page's selection.
    area: SharedString,
    /// The link under the mouse that has a title (a task's key), and where the part of it there is in the document.
    hovered: Option<(usize, Bounds<Pixels>)>,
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
            area: format!("md:{}", cx.entity_id()).into(),
            hovered: None,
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

    /// Shows another text (a message that grows as it streams). What's selected stays so where the text still has it.
    pub fn set_source(&mut self, source: impl Into<SharedString>, cx: &mut Context<Self>) {
        let source = source.into();
        if source != self.source {
            self.doc = parse::parse(&source, self.options.task_refs);
            self.source = source;
            self.built = None;
            self.hovered = None;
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
        if self.built.is_none() {
            let made = build::build(&self.doc, &self.options);
            let attrs = self.options.link_attrs.clone();
            let link_attrs = Rc::new(
                made.links
                    .iter()
                    .map(|l| match &attrs {
                        Some(f) => f(l),
                        None => default_link_attrs(l),
                    })
                    .collect(),
            );
            let blocks = Rc::new(made.blocks);
            select::set_lines(&self.area, blocks.clone());
            self.built = Some(Built {
                root: Rc::new(made.root),
                blocks,
                links: made.links,
                tasks: made.tasks,
                link_attrs,
                cache: LayoutCache::default(),
            });
        }
        self.built.as_ref().unwrap()
    }

    /// Whether the tasks its keys name have changed since it was built (one loaded, renamed or gone).
    fn tasks_changed(&self) -> bool {
        let (Some(built), Some(resolve)) = (&self.built, &self.options.resolve_task) else {
            return false;
        };
        built
            .tasks
            .iter()
            .any(|(key, profile, found)| resolve(key, profile) != *found)
    }

    fn blocks(&self) -> &[BlockText] {
        self.built.as_ref().map_or(&[], |b| &b.blocks)
    }

    /// What's selected of it, from and to in reading order.
    pub fn selection_range(&self) -> Option<(Pos, Pos)> {
        select::range_in(&self.area)
    }

    /// The selected text, as copying gives it.
    pub fn selected_text(&self) -> Option<String> {
        select::text_in(&self.area)
    }

    /// Selects the whole document.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let blocks = self.built().blocks.clone();
        select::select_all(&self.area, blocks);
        cx.notify();
    }

    /// Selects from `anchor` to `head`.
    pub fn select(&mut self, anchor: Pos, head: Pos, cx: &mut Context<Self>) {
        let blocks = self.built().blocks.clone();
        select::select(&self.area, blocks, anchor, head);
        cx.notify();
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
        pos_at(&self.geometry, p)
    }

    /// The link at `p`, as an index into the document's.
    fn link_at(&self, p: Point<Pixels>) -> Option<usize> {
        self.geometry
            .borrow()
            .iter()
            .flatten()
            .find(|g| g.bounds.contains(&p))
            .and_then(|g| g.link_at(p))
    }

    fn open_link_at(&mut self, p: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .link_at(p)
            .and_then(|l| self.built.as_ref()?.links.get(l).cloned());
        if let (Some(target), Some(on_link)) = (target, self.on_link.clone()) {
            on_link(&target, window, cx);
        }
    }

    /// The link's title, if it says one.
    fn link_title(&self, link: usize) -> Option<SharedString> {
        let attrs = self.built.as_ref()?.link_attrs.get(link)?;
        let (_, title) = attrs.iter().find(|(k, _)| k == "title")?;
        Some(title.clone()).filter(|t| !t.is_empty())
    }

    /// The mouse moved, over the document at `origin` or (`None`) elsewhere.
    fn mouse_moved(
        &mut self,
        e: &MouseMoveEvent,
        origin: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let hovered = origin.filter(|_| e.pressed_button.is_none()).and_then(|o| {
            let geometry = self.geometry.borrow();
            let placed = geometry
                .iter()
                .flatten()
                .find(|g| g.bounds.contains(&e.position))?;
            let link = placed.link_at(e.position)?;
            self.link_title(link)?;
            let at = e.position - placed.bounds.origin;
            let (b, _) = crate::inline::link_boxes(&placed.layout)
                .into_iter()
                .find(|(b, l)| *l == link && b.contains(&at))?;
            Some((link, b + (placed.bounds.origin - o)))
        });
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    /// What of each block is selected.
    fn selections(&self) -> Vec<Option<Range<usize>>> {
        let blocks = self.blocks();
        let Some(range) = self.selection_range() else {
            return vec![None; blocks.len()];
        };
        blocks
            .iter()
            .enumerate()
            .map(|(i, block)| select::of_block(range, i, block.text.len()))
            .collect()
    }
}

fn pos_at(geometry: &Geometry, p: Point<Pixels>) -> Option<Pos> {
    let shapes: Vec<_> = geometry
        .borrow()
        .iter()
        .enumerate()
        .filter_map(|(i, g)| Some((i, g.as_ref()?.bounds, Shape::Inline(g.clone()?))))
        .collect();
    select::pos_at(shapes.iter().map(|(i, b, s)| (*i, *b, s)), p)
}

impl Focusable for Markdown {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Markdown {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.tasks_changed() {
            self.built = None;
            self.hovered = None;
        }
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
        let (area, geometry) = (self.area.clone(), self.geometry.clone());
        let (focus, blocks) = (self.focus.clone(), self.built().blocks.clone());
        // Over the document: its mouse. Every move and release, so a selection follows the mouse out of it.
        let mouse = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window: &mut Window, _: &mut App| {
                let t = this.clone();
                let over = hitbox.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Bubble {
                        let at = over.is_hovered(window).then_some(bounds.origin);
                        let _ = t.update(cx, |v, cx| v.mouse_moved(e, at, cx));
                    }
                });
                let press = {
                    let (area, geometry) = (area.clone(), geometry.clone());
                    move |e: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                        if !hitbox.is_hovered(window) {
                            return false;
                        }
                        window.focus(&focus, cx);
                        let Some(pos) = pos_at(&geometry, e.position) else {
                            return false;
                        };
                        select::press(&area, blocks.clone(), pos, e, window);
                        true
                    }
                };
                let find = move |p| pos_at(&geometry, p);
                // Each click of a double-click opens a link, as a browser's.
                let click = move |e: &MouseUpEvent, _: bool, window: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |v, cx| v.open_link_at(e.position, window, cx));
                };
                let mouse = Mouse {
                    area,
                    bounds,
                    scroller: false,
                };
                select::follow_mouse(mouse, press, find, click, window);
            },
        )
        .absolute()
        .inset_0();
        // The title of the link under the mouse, shown as it rests there.
        let titled = self.hovered.and_then(|(link, at)| {
            Some(
                div()
                    .id(("link", link))
                    .absolute()
                    .left(at.left())
                    .top(at.top())
                    .w(at.size.width)
                    .h(at.size.height)
                    .tooltip(huntaway_widgets::tooltip::text(self.link_title(link)?)),
            )
        });
        div()
            .key_context("Markdown")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, e: &Copy, window, cx| select::on_copy(e, window, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            // The middle button opens a link in a new tab, as a browser's.
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    MIDDLE.set(true);
                    this.open_link_at(e.position, window, cx);
                    MIDDLE.set(false);
                }),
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
            .child(mouse)
            .child(doc)
            .children(titled)
            .child(huntaway_a11y::close())
    }
}
