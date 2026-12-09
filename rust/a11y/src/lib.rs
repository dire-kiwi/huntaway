//! The semantic layer of Huntaway's GPUI views (HE-141, G0.3; docs/plan/rust/02-ui.md, Accessibility).
//!
//! GPUI at the pinned revision builds an AccessKit tree, but only natively: on wasm32 its adapter is never set up, so
//! nothing is recorded, and its tree has no hooks for us. This crate is the views' own: an element says what it is
//! (a [`Node`]: its [`Role`], name, text, value and states) by being wrapped with [`A11yExt::a11y`], and when GPUI lays
//! the frame out the wrapper records the node with the bounds it was laid out at (window pixels, the CSS pixels of the
//! page) and the part of it that shows, under the nearest wrapped ancestor. [`root`] round the window's view starts a
//! frame's tree. [`with_tree`] reads the last frame's, which rust/web's mirror puts in the page as a DOM of the same
//! roles over the canvas, for screen readers and for the Playwright checks of `apps/web/tests/ui`.
//!
//! Recording is off until [`set_enabled`] (the web build turns it on); natively it costs nothing.

pub mod clipboard;
pub mod drafts;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, SharedString, Window,
};
use smallvec::SmallVec;

/// What an element is, as ARIA says (and the tag the mirror makes for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Role {
    /// A box with no role of its own: a `<div>` that holds others (a card's body).
    #[default]
    Generic,
    /// A run of text: a `<span>`.
    Text,
    Paragraph,
    Heading(u8),
    /// A field's label, round its text and its control (`<label>`).
    Label,
    Button,
    Link,
    /// A one-line text field.
    TextBox,
    /// A text area.
    TextArea,
    /// `<input type="file">`: files given to it are handed to its handler ([`Request::File`]).
    FileInput,
    /// `<input type="color">`: its value `#rrggbb`, the browser's own colour picker over it, and what's picked there (or
    /// put into it) a [`Request::SetValue`].
    ColorInput,
    Checkbox,
    Switch,
    Radio,
    /// A `Select`'s trigger.
    ComboBox,
    ListBox,
    Option,
    Menu,
    MenuItem,
    MenuItemCheckbox,
    MenuItemRadio,
    Tab,
    TabList,
    TabPanel,
    Dialog,
    AlertDialog,
    Alert,
    Status,
    Tooltip,
    Group,
    Toolbar,
    /// `<section>`.
    Region,
    /// `<aside>`.
    Complementary,
    /// `<nav>`.
    Navigation,
    /// `<main>`.
    Main,
    /// `<header>`.
    Banner,
    /// `<article>`.
    Article,
    List,
    ListItem,
    Image,
    /// A picture as React draws one: an `<img>` (its `alt` an attribute).
    Img,
    /// An icon as React draws one (a lucide `<svg>`, its class an attribute).
    Svg,
    /// An HTML table's parts, as React's are (`<tr>`, `<td>`, `<th>`, `<thead>`): the mirror gives a row (and a head)
    /// its cells' text, a tab between each, as a page's `innerText` reads a table row, and makes no elements for what's
    /// in a cell but icons.
    TableRow,
    TableCell,
    TableHeaderCell,
    TableHead,
    Separator,
    ProgressBar,
    Table,
    Row,
    Cell,
    ColumnHeader,
    /// `<pre>`.
    Pre,
    /// `<code>`.
    Code,
    /// An icon (`<svg>`), with the class React's lucide icon has (`lucide lucide-square`), for checks that find a
    /// button by its icon.
    Icon,
    /// An SVG `<path>` (a line drawn between two things, as the graph's arrows are): a box of no role, found by its
    /// tag and attributes (`marker-end`).
    Path,
    /// `<strong>`: bold words in a paragraph (a release's notes).
    Strong,
}

impl Role {
    /// The tag the mirror makes, and the `role` attribute it gives it (where the tag doesn't say it).
    pub fn tag(self) -> (&'static str, Option<&'static str>) {
        use Role::*;
        match self {
            Generic => ("div", None),
            Text => ("span", None),
            Paragraph => ("p", None),
            Heading(1) => ("h1", None),
            Heading(2) => ("h2", None),
            Heading(3) => ("h3", None),
            Heading(4) => ("h4", None),
            Heading(5) => ("h5", None),
            Heading(_) => ("h6", None),
            Label => ("label", None),
            Button => ("button", None),
            Link => ("a", None),
            TextBox => ("input", None),
            TextArea => ("textarea", None),
            FileInput => ("input", None),
            ColorInput => ("input", None),
            Checkbox => ("input", None),
            Radio => ("input", None),
            Switch => ("button", Some("switch")),
            ComboBox => ("button", Some("combobox")),
            ListBox => ("div", Some("listbox")),
            Option => ("div", Some("option")),
            Menu => ("div", Some("menu")),
            MenuItem => ("div", Some("menuitem")),
            MenuItemCheckbox => ("div", Some("menuitemcheckbox")),
            MenuItemRadio => ("div", Some("menuitemradio")),
            Tab => ("button", Some("tab")),
            TabList => ("div", Some("tablist")),
            TabPanel => ("div", Some("tabpanel")),
            Dialog => ("div", Some("dialog")),
            AlertDialog => ("div", Some("alertdialog")),
            Alert => ("div", Some("alert")),
            Status => ("div", Some("status")),
            Tooltip => ("div", Some("tooltip")),
            Group => ("div", Some("group")),
            Toolbar => ("div", Some("toolbar")),
            Region => ("section", None),
            Complementary => ("aside", None),
            Navigation => ("nav", None),
            Main => ("main", None),
            Banner => ("header", None),
            Article => ("article", None),
            List => ("ul", None),
            ListItem => ("li", None),
            Image => ("div", Some("img")),
            Img => ("img", None),
            Svg => ("svg", None),
            TableRow => ("tr", Some("row")),
            TableCell => ("td", Some("cell")),
            TableHeaderCell => ("th", Some("columnheader")),
            TableHead => ("thead", Some("rowgroup")),
            Separator => ("div", Some("separator")),
            ProgressBar => ("div", Some("progressbar")),
            Table => ("div", Some("table")),
            Row => ("div", Some("row")),
            Cell => ("div", Some("cell")),
            ColumnHeader => ("div", Some("columnheader")),
            Pre => ("pre", None),
            Code => ("code", None),
            Icon => ("svg", None),
            Path => ("path", None),
            Strong => ("strong", None),
        }
    }

    /// Whether the mirror's element is a text field.
    pub fn is_text_field(self) -> bool {
        matches!(self, Role::TextBox | Role::TextArea)
    }
}

/// What the page asks of an element: the mirror's side of the user's actions that don't go through the canvas.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Give it the keyboard (its mirror was focused).
    Focus,
    /// A text field's text is now `text`, with the selection at `selection` (UTF-16 offsets, as the DOM counts): its
    /// mirror was typed in or filled.
    SetValue {
        text: String,
        selection: Range<usize>,
    },
    /// A file input's mirror was given a file (a script's `setInputFiles`, a file dropped on it): its name and bytes.
    File { name: String, data: Vec<u8> },
    /// A [`Node::scroller`]'s content is to be scrolled to `x`, `y` (CSS pixels from its start): its mirror was
    /// scrolled from the page (a script's `scrollTo`, `scrollTop`, `scrollIntoView`).
    Scroll { x: f32, y: f32 },
    /// Part of its text is selected (UTF-16 offsets): the page selected it in its mirror (a check's `Range`).
    Select { selection: Range<usize> },
}

/// What a scroller shows of its content (see [`Node::scroller`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    /// How far its content is scrolled, from its start (positive).
    pub x: f32,
    pub y: f32,
    /// Its content's size.
    pub width: f32,
    pub height: f32,
    /// Whether the mirror moves to a new offset smoothly (`behavior: "smooth"`), as the React element it stands for
    /// does, rather than at once.
    pub smooth: bool,
}

/// What an element does with a [`Request`].
pub type Handler = Rc<dyn Fn(&Request, &mut Window, &mut App)>;

/// What an element is: see the module. Built with [`Node::new`] (or [`button`], [`text`]…) and its setters.
#[derive(Clone, Default)]
pub struct Node {
    pub role: Role,
    /// Its accessible name, where its text doesn't say it (`aria-label`).
    pub name: Option<SharedString>,
    /// The text it shows, inside it.
    pub text: Option<SharedString>,
    /// `title`: its tooltip.
    pub title: Option<SharedString>,
    pub placeholder: Option<SharedString>,
    /// A field's text.
    pub value: Option<SharedString>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub pressed: Option<bool>,
    pub disabled: bool,
    pub password: bool,
    /// Other attributes, as the React app's element has them: `data-task`, `data-value`, `id`, `aria-controls`, `href`.
    pub attrs: SmallVec<[(SharedString, SharedString); 2]>,
    /// What keeps it the same element from frame to frame among its siblings (else its role and place).
    pub key: Option<SharedString>,
    /// What takes the keyboard for it: whether it has it is read as it's laid out.
    pub focus: Option<FocusHandle>,
    /// Whether it has the keyboard, for an element that keeps that itself (a menu's item): the mirror puts the page's
    /// focus on it, as the React page's `focus()` does.
    pub has_focus: bool,
    /// The key of the node it belongs in, where it's drawn elsewhere (a submenu, floated over the page, is in its
    /// menu, as the React menu's is).
    pub within: Option<SharedString>,
    pub handler: Option<Handler>,
    /// It scrolls its content: the mirror's element is a scroll container whose scroll position follows this, and
    /// whose scrolling from the page comes back as [`Request::Scroll`].
    pub scroll: Option<Scroll>,
    /// It scrolls as this GPUI scroll handle has it, read once the frame is laid out ([`Node::scroll_handle`]).
    pub scroll_handle: Option<gpui::ScrollHandle>,
    /// It's this GPUI list's scroller ([`list_scroller`]): its [`Node::scroll`] is read again once the list is laid out.
    pub list: Option<gpui::ListState>,
    /// A run of text inside its parent's (a span of a paragraph): its mirror flows inline in its parent's, unplaced,
    /// so the parent's `innerText` reads as the text does.
    pub inline: bool,
    /// A text field's selection (UTF-16 offsets, as the DOM counts), which its mirror's follows as GPUI's changes.
    pub selection: Option<Range<usize>>,
    /// The box its siblings of the same group share (see [`Node::in_group`]).
    pub group: Option<Box<Node>>,
}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Node")
            .field("role", &self.role)
            .field("name", &self.name)
            .field("text", &self.text)
            .field("value", &self.value)
            .field("attrs", &self.attrs)
            .finish_non_exhaustive()
    }
}

impl Node {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            ..Default::default()
        }
    }
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = Some(text.into());
        self
    }
    /// Its text, where it has some.
    pub fn map_text(mut self, text: Option<SharedString>) -> Self {
        if text.is_some() {
            self.text = text;
        }
        self
    }
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = Some(pressed);
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }
    /// An attribute of the React app's element (`data-task`, `id`, `href`…).
    pub fn attr(mut self, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.attrs.push((name.into(), value.into()));
        self
    }
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
    /// It has the keyboard (see [`Node::has_focus`]).
    pub fn focused(mut self, on: bool) -> Self {
        self.has_focus = on;
        self
    }
    /// It belongs in the node keyed `key` (see [`Node::within`]).
    pub fn within(mut self, key: impl Into<SharedString>) -> Self {
        self.within = Some(key.into());
        self
    }
    pub fn handler(mut self, f: impl Fn(&Request, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Rc::new(f));
        self
    }
    /// Puts it in `group`, a node with a key that has no element of its own: the nodes recorded one after another
    /// under the same parent with the same group's key are its children, and its box is theirs together. For the
    /// React element round a run of rows that GPUI lays out as its parent's items (a virtual list's rows, which share
    /// the list with a loader above them).
    pub fn in_group(mut self, group: Node) -> Self {
        self.group = Some(Box::new(group));
        self
    }
    /// A text field's selection (UTF-16 offsets).
    pub fn selection(mut self, selection: Range<usize>) -> Self {
        self.selection = Some(selection);
        self
    }
    /// It's a scroller of content `width` by `height`, scrolled to `x`, `y`: its descendants are placed in its content
    /// (where they are, though scrolled out of its box), and the page's scrolling of it is a [`Request::Scroll`] to
    /// its handler.
    pub fn scroller(mut self, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.scroll = Some(Scroll {
            x,
            y,
            width,
            height,
            smooth: false,
        });
        self
    }
    /// A scroller whose mirror moves to a new offset smoothly.
    pub fn smooth(mut self) -> Self {
        if let Some(s) = &mut self.scroll {
            s.smooth = true;
        }
        self
    }
    /// A scroller of a GPUI scroll `handle` (the element's `track_scroll`): its offset and content as the handle has
    /// them once the frame is laid out, and the page's scrolling of it sets the handle's offset. As an [`open`] node,
    /// end it with a [`close_scroller`]: what it holds can start outside its box (scrolled out of it).
    pub fn scroll_handle(mut self, handle: &gpui::ScrollHandle) -> Self {
        self.scroll_handle = Some(handle.clone());
        let h = handle.clone();
        self.handler(move |r, window, _| {
            if let Request::Scroll { x, y } = r {
                h.set_offset(gpui::point(gpui::px(-x), gpui::px(-y)));
                window.refresh();
            }
        })
    }

    /// What it shows of its content, if it's a scroller: as set, or as its scroll handle has it now.
    pub fn scrolled(&self) -> Option<Scroll> {
        self.scroll.or_else(|| {
            let h = self.scroll_handle.as_ref()?;
            let (offset, max, bounds) = (h.offset(), h.max_offset(), h.bounds());
            Some(Scroll {
                x: -f32::from(offset.x),
                y: -f32::from(offset.y),
                width: f32::from(bounds.size.width + max.x),
                height: f32::from(bounds.size.height + max.y),
                smooth: false,
            })
        })
    }
    /// A run of text in its parent's: see [`Node::inline`].
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }
    /// The name a check finds it by: its name, else its text, else its title.
    pub fn label(&self) -> Option<&SharedString> {
        self.name
            .as_ref()
            .or(self.text.as_ref())
            .or(self.title.as_ref())
    }
}

/// A button named by its text.
pub fn button(text: impl Into<SharedString>) -> Node {
    Node::new(Role::Button).text(text)
}

/// What `state`'s list shows of its rows: its scroll and their summed height, as its last layout left them.
fn list_scroll(state: &gpui::ListState) -> Scroll {
    let viewport = state.viewport_bounds().size;
    Scroll {
        x: 0.,
        y: -f32::from(state.scroll_px_offset_for_scrollbar().y),
        width: f32::from(viewport.width),
        height: f32::from(viewport.height) + f32::from(state.max_offset_for_scrollbar().y),
        smooth: false,
    }
}

/// A box scrolled by GPUI's `list` with `state`, as the page sees it (see [`Node::scroller`]): scrolled from the page,
/// it scrolls the list, and `then` runs (what the list's own scroll handler would do on a wheel, which this doesn't
/// call). Its scroll is read again once the list is laid out in the frame (see [`Node::list`]).
pub fn list_scroller(
    state: &gpui::ListState,
    then: impl Fn(&mut Window, &mut App) + 'static,
) -> Node {
    let mut node = Node::new(Role::Generic);
    node.scroll = Some(list_scroll(state));
    node.list = Some(state.clone());
    let state = state.clone();
    node.handler(move |request, window, cx| {
        if let Request::Scroll { y, .. } = request {
            state.set_offset_from_scrollbar(gpui::point(gpui::px(0.), gpui::px(-y)));
            then(window, cx);
            window.refresh();
        }
    })
}

/// A box scrolled with a `ScrollHandle` (`overflow_y_scroll().track_scroll(handle)`), as the page sees it (see
/// [`Node::scroll_handle`]), for an element it wraps ([`A11yExt::a11y`]).
pub fn handle_scroller(handle: &gpui::ScrollHandle) -> Node {
    Node::new(Role::Generic).scroll_handle(handle)
}

/// A run of text.
pub fn text_node(text: impl Into<SharedString>) -> Node {
    Node::new(Role::Text).text(text)
}

/// A node as it was laid out in a frame.
#[derive(Clone, Debug)]
pub struct Placed {
    pub node: Node,
    /// Where its element is, in window pixels.
    pub bounds: Bounds<Pixels>,
    /// The part of it that shows (inside its content masks); empty where none does.
    pub clip: Bounds<Pixels>,
    /// What it's drawn inside of (its content mask): the scroller it's in, for the mirror to scroll it into.
    pub mask: Bounds<Pixels>,
    /// Its nearest recorded ancestor's index in the frame's nodes.
    pub parent: Option<usize>,
    /// Whether it had the keyboard.
    pub focused: bool,
}

/// A frame's nodes, parents before their children.
#[derive(Default)]
pub struct Tree {
    /// Counts the frames laid out.
    pub frame: u64,
    pub nodes: Vec<Placed>,
    stack: Vec<usize>,
    /// The nodes [`open`] began that [`close`] hasn't ended.
    opened: Vec<usize>,
    /// The [`Node::within`] groups on the stack.
    groups: Vec<usize>,
}

thread_local! {
    static TREE: RefCell<Tree> = RefCell::new(Tree::default());
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// Turns recording on (the web build, for its mirror) or off.
pub fn set_enabled(on: bool) {
    ENABLED.with(|e| e.set(on));
}

/// Whether nodes are recorded.
pub fn enabled() -> bool {
    ENABLED.with(Cell::get)
}

/// Reads the last frame's tree (or the one being laid out, from inside a frame).
pub fn with_tree<R>(f: impl FnOnce(&Tree) -> R) -> R {
    TREE.with(|t| f(&t.borrow()))
}

fn begin_frame() {
    TREE.with(|t| {
        let mut t = t.borrow_mut();
        t.frame += 1;
        t.nodes.clear();
        t.stack.clear();
        t.opened.clear();
        t.groups.clear();
    });
}

/// Whether `inner` starts in `outer` (to a pixel): what's laid out in an element starts in it, though its text may run
/// past its end; what comes after the element starts at or past its end.
fn inside(inner: &Bounds<Pixels>, outer: &Bounds<Pixels>) -> bool {
    let slack = gpui::px(1.);
    let half = gpui::px(0.5);
    inner.origin.x >= outer.origin.x - slack
        && inner.origin.y >= outer.origin.y - slack
        && inner.origin.x < outer.origin.x + outer.size.width - half
        && inner.origin.y < outer.origin.y + outer.size.height - half
}

/// Records `node` under the innermost open node, and opens it; returns its index. An [`open`] node that `bounds`
/// isn't inside is closed first: its parent element ended without a [`close`].
fn push(mut node: Node, bounds: Bounds<Pixels>, window: &Window) -> usize {
    let mask = window.content_mask().bounds;
    let masked = bounds.intersect(&mask);
    let focused = node.has_focus || node.focus.as_ref().is_some_and(|f| f.is_focused(window));
    let group = node.group.take();
    TREE.with(|t| {
        let mut t = t.borrow_mut();
        if let Some(key) = node.within.clone() {
            let home = t
                .nodes
                .iter()
                .rposition(|p| p.node.key.as_ref() == Some(&key));
            if let Some(parent) = home {
                let index = t.nodes.len();
                t.nodes.push(Placed {
                    node,
                    bounds,
                    clip: masked,
                    mask,
                    parent: Some(parent),
                    focused,
                });
                t.stack.push(index);
                return index;
            }
        }
        while let Some(&top) = t.stack.last() {
            // A scroller's content can start outside it (scrolled out): it holds what's laid out in it until its
            // close.
            let scroller =
                t.nodes[top].node.scroll.is_some() || t.nodes[top].node.scroll_handle.is_some();
            let ends_open = t.opened.last() == Some(&top)
                && !scroller
                && !inside(&bounds, &t.nodes[top].bounds);
            // A group ends with the first node after it that isn't one of its own.
            let ends_group = t.groups.last() == Some(&top)
                && group
                    .as_ref()
                    .is_none_or(|g| g.key != t.nodes[top].node.key);
            if ends_open {
                t.opened.pop();
            } else if ends_group {
                t.groups.pop();
            } else {
                break;
            }
            t.stack.pop();
        }
        // In a scrolled box, what's scrolled out of it is where it is in its content (the mirror's box scrolls as far,
        // and clips it), as a DOM element scrolled out of view is: a check finds it, and scrolls it into view.
        let scrolled = t
            .stack
            .iter()
            .any(|&i| t.nodes[i].node.scroll.is_some() || t.nodes[i].node.scroll_handle.is_some());
        let clip = if scrolled && masked.size.width > gpui::px(0.) {
            Bounds::new(
                gpui::point(masked.origin.x, bounds.origin.y),
                gpui::size(masked.size.width, bounds.size.height),
            )
        } else {
            masked
        };
        if let Some(group) = group {
            match t.groups.last().copied() {
                Some(g) if t.stack.last() == Some(&g) => {
                    let placed = &mut t.nodes[g];
                    placed.bounds = placed.bounds.union(&bounds);
                    placed.clip = if placed.clip.size.width > gpui::px(0.)
                        && placed.clip.size.height > gpui::px(0.)
                    {
                        if clip.size.width > gpui::px(0.) && clip.size.height > gpui::px(0.) {
                            placed.clip.union(&clip)
                        } else {
                            placed.clip
                        }
                    } else {
                        clip
                    };
                }
                _ => {
                    let parent = t.stack.last().copied();
                    let index = t.nodes.len();
                    t.nodes.push(Placed {
                        node: *group,
                        bounds,
                        clip,
                        mask,
                        parent,
                        focused: false,
                    });
                    t.stack.push(index);
                    t.groups.push(index);
                }
            }
        }
        let parent = t.stack.last().copied();
        let index = t.nodes.len();
        t.nodes.push(Placed {
            node,
            bounds,
            clip,
            mask,
            parent,
            focused,
        });
        t.stack.push(index);
        index
    })
}

/// Closes node `index` (and the [`open`] ones inside it).
fn pop_to(index: usize) {
    TREE.with(|t| {
        let mut t = t.borrow_mut();
        while let Some(top) = t.stack.pop() {
            if t.opened.last() == Some(&top) {
                t.opened.pop();
            }
            if t.groups.last() == Some(&top) {
                t.groups.pop();
            }
            if top == index {
                break;
            }
        }
    });
}

/// Records `node` at `bounds` with no children, from an element's prepaint (one that lays its own parts out, as a
/// Markdown document does its paragraphs).
pub fn leaf(node: Node, bounds: Bounds<Pixels>, window: &Window) {
    if enabled() {
        let at = push(node, bounds, window);
        pop_to(at);
    }
}

/// An element that lays out as nothing over its parent and runs `f` as it's prepainted, in its place among its
/// siblings: for nodes recorded with [`leaf`] after what came before it (a virtual list's rows that aren't drawn).
pub fn hook(f: impl FnOnce(&mut Window, &mut App) + 'static) -> Hook {
    Hook {
        f: Some(Box::new(f)),
    }
}

/// What a [`hook`] runs.
type HookFn = Box<dyn FnOnce(&mut Window, &mut App)>;

/// [`hook`]'s element.
pub struct Hook {
    f: Option<HookFn>,
}

impl Element for Hook {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui::Style {
            position: gpui::Position::Absolute,
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if enabled()
            && let Some(f) = self.f.take()
        {
            f(window, cx);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

/// `child`, whose nodes aren't recorded while `muted` (what isn't ready to be read yet: a list still measuring its
/// rows, whose scroll isn't where it will be).
pub fn mute(child: impl IntoElement, muted: bool) -> Muted {
    Muted {
        child: Some(child.into_any_element()),
        muted,
    }
}

/// [`mute`]'s element.
pub struct Muted {
    child: Option<AnyElement>,
    muted: bool,
}

impl Element for Muted {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().expect("laid out once");
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        let was = enabled();
        if self.muted {
            set_enabled(false);
        }
        child.prepaint(window, cx);
        set_enabled(was);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

/// The keys of the nodes recorded so far in the frame being laid out.
pub fn recorded_keys() -> std::collections::HashSet<SharedString> {
    with_tree(|t| t.nodes.iter().filter_map(|p| p.node.key.clone()).collect())
}

/// [`leaf`] with `children` inside it, each at its bounds (the parts of a row drawn as one: its text runs, so its
/// `textContent` is what the drawn row's is).
pub fn leaf_with(node: Node, bounds: Bounds<Pixels>, children: Vec<Node>, window: &Window) {
    if enabled() {
        let at = push(node, bounds, window);
        for child in children {
            let c = push(child, bounds, window);
            pop_to(c);
        }
        pop_to(at);
    }
}

/// Records `node` at `bounds` from an element's prepaint, open for the nodes recorded until [`end`] with what this
/// returns (a Markdown paragraph and its links). `None` while recording is off.
pub fn begin(node: Node, bounds: Bounds<Pixels>, window: &Window) -> Option<usize> {
    enabled().then(|| push(node, bounds, window))
}

/// Ends the node [`begin`] recorded.
pub fn end(at: Option<usize>) {
    if let Some(at) = at {
        pop_to(at);
    }
}

/// The first child of an element (a `div` whose type its builder keeps, say) that makes the element a node: `open`
/// fills its parent (`absolute`, `inset-0`), so its bounds are the parent's, and the children laid out after it,
/// until [`close`], are the node's: `div().child(open(button("Go")))…​.child("Go").child(close())`. Without a
/// [`close`], the first node laid out after it that isn't inside its bounds ends it.
pub fn open(node: Node) -> Marker {
    Marker {
        node: Some(node),
        scroller: false,
    }
}

/// Ends the node of the [`open`] before it (the parent's last child).
pub fn close() -> Marker {
    Marker {
        node: None,
        scroller: false,
    }
}

/// Ends the innermost [`open`] scroller ([`Node::scroll_handle`], [`Node::scroller`]) and what's open in it: the last
/// child of a scroller that was opened, whose last item may still be open.
pub fn close_scroller() -> Marker {
    Marker {
        node: None,
        scroller: true,
    }
}

/// [`open`]'s and [`close`]'s element: lays out as nothing over its parent.
pub struct Marker {
    node: Option<Node>,
    scroller: bool,
}

impl Element for Marker {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = gpui::Style {
            position: gpui::Position::Absolute,
            ..Default::default()
        };
        if self.node.is_some() {
            style.inset = gpui::Edges::all(gpui::px(0.).into());
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        if !enabled() {
            return;
        }
        match self.node.take() {
            Some(node) => {
                // In a scrolling element the marker (absolute, inset 0) scrolls with the content: the element's own
                // box is where it would be unscrolled, and nothing of it is masked by its own clip.
                let bounds = match &node.scroll_handle {
                    Some(h) => {
                        let mut b = bounds;
                        b.origin -= h.offset();
                        b
                    }
                    None => bounds,
                };
                let at = push(node, bounds, window);
                TREE.with(|t| t.borrow_mut().opened.push(at));
            }
            None => {
                let at = TREE.with(|t| {
                    let t = t.borrow();
                    if self.scroller {
                        t.opened.iter().rev().copied().find(|&i| {
                            let n = &t.nodes[i].node;
                            n.scroll.is_some() || n.scroll_handle.is_some()
                        })
                    } else {
                        t.opened.last().copied()
                    }
                });
                if let Some(at) = at {
                    pop_to(at);
                }
            }
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

/// Wraps an element to say what it is: `div()…​.a11y(Node::new(Role::Region).name("To do"))`. Call it last: the
/// wrapper is an element of its own, not styled.
pub trait A11yExt: IntoElement + Sized {
    fn a11y(self, node: Node) -> Semantic {
        Semantic {
            node: Some(node),
            child: Some(self.into_any_element()),
            layout: None,
        }
    }
}

impl<E: IntoElement> A11yExt for E {}

/// A text element that is also a [`Role::Text`] node of its text.
pub fn text(text: impl Into<SharedString>) -> Semantic {
    let text = text.into();
    text.clone().a11y(text_node(text))
}

/// A `StyledText` that is also a [`Role::Text`] node of its text (read from its layout once it's laid out).
pub fn styled(text: gpui::StyledText) -> Semantic {
    let layout = text.layout().clone();
    Semantic {
        node: Some(text_node(SharedString::default())),
        child: Some(text.into_any_element()),
        layout: None,
    }
    .text_from(layout)
}

/// [`A11yExt::a11y`]'s element: lays its child out as it is, recording its node.
pub struct Semantic {
    node: Option<Node>,
    child: Option<AnyElement>,
    /// Where its node's text is read from as it's laid out ([`styled`]).
    layout: Option<gpui::TextLayout>,
}

impl Semantic {
    fn text_from(mut self, layout: gpui::TextLayout) -> Self {
        self.layout = Some(layout);
        self
    }
}

impl Element for Semantic {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().expect("laid out once");
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        let node = self.node.take().filter(|_| enabled());
        let at = node.map(|mut node| {
            if let Some(l) = &self.layout {
                node.text = Some(l.text().into());
            }
            push(node, bounds, window)
        });
        child.prepaint(window, cx);
        if let Some(at) = at {
            // A list's scroller: its rows were placed as the list's layout (in its prepaint, just now) scrolled them,
            // which can be past where it was before (following its tail as rows came in, or rows measured taller), so
            // its scroll is read again. Read before, the mirror placed the rows that far off, and took the last of them
            // for scrolled out of it while the frame was the last drawn.
            TREE.with(|t| {
                let mut t = t.borrow_mut();
                if let Some(placed) = t.nodes.get_mut(at)
                    && let Some(list) = &placed.node.list
                {
                    placed.node.scroll = Some(list_scroll(list));
                }
            });
            pop_to(at);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

thread_local! {
    /// The frames [`root`] has laid out, recorded or not.
    static FRAMES: Cell<u64> = const { Cell::new(0) };
}

/// How many frames have been laid out (the one being laid out, from inside one): for what a view notes it drew in a
/// frame (a dialog over the page) to be read between frames.
pub fn frame_number() -> u64 {
    FRAMES.with(Cell::get)
}

/// The element round a window's view that starts each frame's tree: what's laid out after it in the same frame
/// (deferred popovers) joins the tree at its top.
pub fn root(child: impl IntoElement) -> Root {
    Root {
        child: Some(child.into_any_element()),
    }
}

/// [`root`]'s element.
pub struct Root {
    child: Option<AnyElement>,
}

impl Element for Root {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        FRAMES.with(|f| f.set(f.get() + 1));
        let mut child = self.child.take().expect("laid out once");
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        if enabled() {
            begin_frame();
        }
        child.prepaint(window, cx);
        // What's laid out after it (deferred popovers) is at the top.
        TREE.with(|t| {
            let mut t = t.borrow_mut();
            t.stack.clear();
            t.opened.clear();
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, div, prelude::*, px};

    struct View;

    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            root(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(40.))
                            .child(text("To do"))
                            .a11y(Node::new(Role::Region).attr("data-column", "todo")),
                    )
                    .child(div().h(px(20.)).w(px(80.)).a11y(button("New task"))),
            )
        }
    }

    #[gpui::test]
    fn records_nodes_with_their_bounds_and_parents(cx: &mut TestAppContext) {
        set_enabled(true);
        let window = cx.add_window(|_, _| View);
        cx.run_until_parked();
        let _ = window.update(cx, |_, window, _| window.refresh());
        cx.run_until_parked();
        with_tree(|tree| {
            assert!(tree.frame >= 1);
            let roles: Vec<_> = tree.nodes.iter().map(|n| n.node.role).collect();
            assert_eq!(roles, [Role::Region, Role::Text, Role::Button]);
            assert_eq!(tree.nodes[1].parent, Some(0));
            assert_eq!(tree.nodes[2].parent, None);
            assert_eq!(tree.nodes[2].bounds.origin.y, px(40.));
            assert_eq!(tree.nodes[2].bounds.size.width, px(80.));
            assert_eq!(tree.nodes[1].node.text.as_deref(), Some("To do"));
        });
    }

    /// Rows made buttons by `open` (with no `close`): a row's text is its button's, the next row isn't.
    struct Rows;

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let row = |name: &'static str| {
                div()
                    .relative()
                    .h(px(30.))
                    .child(open(Node::new(Role::Button)))
                    .child(text(name))
            };
            root(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(row("First"))
                    .child(row("Second"))
                    .child(
                        div()
                            .h(px(20.))
                            .child(open(Node::new(Role::Region)))
                            .child(text("Third"))
                            .child(close()),
                    ),
            )
        }
    }

    #[gpui::test]
    fn an_open_node_takes_what_is_inside_it(cx: &mut TestAppContext) {
        set_enabled(true);
        let window = cx.add_window(|_, _| Rows);
        cx.run_until_parked();
        let _ = window.update(cx, |_, window, _| window.refresh());
        cx.run_until_parked();
        with_tree(|tree| {
            let shape: Vec<_> = tree
                .nodes
                .iter()
                .map(|n| (n.node.role, n.parent, n.node.text.clone()))
                .collect();
            assert_eq!(
                shape,
                [
                    (Role::Button, None, None),
                    (Role::Text, Some(0), Some("First".into())),
                    (Role::Button, None, None),
                    (Role::Text, Some(2), Some("Second".into())),
                    (Role::Region, None, None),
                    (Role::Text, Some(4), Some("Third".into())),
                ]
            );
            assert_eq!(tree.nodes[2].bounds.origin.y, px(30.));
            assert_eq!(tree.nodes[2].bounds.size.height, px(30.));
        });
    }
}
