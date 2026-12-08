//! A task's document for one of its labels (HE-141, G3.5's documents; apps/web/src/components/task/Document.tsx): a
//! plan, artifact or diagram its agent wrote, with the versions from earlier turns, read only (HE-122), and the
//! composer to talk to the agent. Read with `tasks.document` (huntaway-client reads it again as the task's
//! `document_at` changes).
//!
//! An HTML page (a plan in the board's theme, an artifact) is in the frames layer (`HtmlFrame`): [`scripts`] makes the
//! same page `frameDoc` and `themedPlan` do, under the same policy; what floats over its bottom (the reply, Summary,
//! Thread, the composer) is cut out of the frame, which is told the room it leaves (`iaInset`), and a link it asks to
//! open after the user's input asks in the bar (`OpenLinkBar`). A Mermaid diagram, a plan's `<ia-diagram>` too, is
//! drawn by the page's mermaid.js ([`set_mermaid`], rust/web's); natively there's neither, and the preview says so.
//! The agent's last reply (`Summary`, from the thread's items, [`last_reply`]) opens over the composer (G3.5), in the
//! Markdown's own 14px rather than the React one's 12.5px. Not as React: the gradient over the frame's foot (GPUI draws
//! under the frames layer).

pub mod scripts;

use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, AnyView, App, Bounds, ClipboardItem, Context, IntoElement, ParentElement, Pixels,
    Render, SharedString, Styled, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_widgets::controls::{Button, open_link_bar};

use crate::frames::{self, FrameDoc, FrameEvent, FrameScope};
use huntaway_client::Client;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::contracts::DocumentLabel;
use huntaway_protocol::domain::Task;
use huntaway_protocol::rpc::task_documents::TaskDocument;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::code::held::Held;
use huntaway_widgets::loading::Loaded;

/// What a label's document is called, its icon and its file (`documentInfo`).
pub fn info(label: DocumentLabel) -> (&'static str, Icon, &'static str) {
    match label {
        DocumentLabel::Plan => ("Plan", Icon::ClipboardList, "plan.html"),
        DocumentLabel::Artifact => ("Artifact", Icon::Sparkles, "artifact.html"),
        DocumentLabel::Diagram => ("Diagram", Icon::Workflow, "diagram.mmd"),
    }
}

/// A plan that is a whole page of its own (`isWholePage`): after any comments, a doctype or an `<html>`.
pub fn is_whole_page(html: &str) -> bool {
    let mut rest = html.trim_start();
    while let Some(after) = rest.strip_prefix("<!--") {
        match after.find("-->") {
            Some(end) => rest = after[end + 3..].trim_start(),
            None => return false,
        }
    }
    let lower = rest.get(..9).unwrap_or(rest).to_ascii_lowercase();
    let word_ends = |n: usize| {
        rest[n..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    };
    (lower.starts_with("<!doctype") && word_ends(9)) || (lower.starts_with("<html") && word_ends(5))
}

/// A version's line in the list: `v2 · 3d ago (latest)`.
pub fn version_line(
    version: i64,
    updated_at: &str,
    latest: bool,
    open: bool,
    running: bool,
) -> String {
    let at = crate::settings::parts::time_ago(updated_at);
    let tail = if !latest {
        ""
    } else if open && running {
        " (being written)"
    } else {
        " (latest)"
    };
    format!("v{version} · {at}{tail}")
}

/// `text` as `white-space: pre-wrap` lays it out in `cols` columns of a mono font: its lines, each wrapped after a run
/// of spaces where the next word wouldn't fit (the spaces hang past the edge); a word longer than a row overflows it.
pub fn wrap_pre(text: &str, cols: usize) -> Vec<String> {
    let mut out = vec![];
    for line in text.split('\n') {
        let mut row = String::new();
        let mut row_len = 0;
        let mut rest = line;
        if rest.is_empty() {
            out.push(String::new());
            continue;
        }
        while !rest.is_empty() {
            // The next word and the spaces after it.
            let word_end = rest.find(' ').unwrap_or(rest.len());
            let spaces_end = rest[word_end..]
                .find(|c| c != ' ')
                .map_or(rest.len(), |i| word_end + i);
            let (word, spaces) = (&rest[..word_end], &rest[word_end..spaces_end]);
            let word_len = word.chars().count();
            if row_len > 0 && row_len + word_len > cols {
                out.push(std::mem::take(&mut row));
                row_len = 0;
            }
            row.push_str(word);
            row.push_str(spaces);
            row_len += word_len + spaces.chars().count();
            rest = &rest[spaces_end..];
        }
        out.push(row);
    }
    out
}

/// What the agent last said, as the server's `last_assistant_text` finds it, from the thread's items (`lastReply`): its
/// latest assistant message in the main conversation, its text blocks (items of their own, `legacy:<message>:<block>`)
/// joined, or a turn's result text no message said.
pub fn last_reply(items: &[std::sync::Arc<serde_json::Value>]) -> Option<String> {
    let said: Vec<&serde_json::Value> = items
        .iter()
        .map(|i| &**i)
        .filter(|i| {
            i["type"] == "assistant_message"
                && i.get("parent_id").is_none_or(|p| p.is_null() || p == "")
        })
        .collect();
    let last = said.last()?;
    let id = |i: &serde_json::Value| i["id"].as_str().unwrap_or("").to_owned();
    let text = |i: &serde_json::Value| i["text"].as_str().unwrap_or("").to_owned();
    let joined = match message_of(&id(last)) {
        None => text(last),
        Some(of) => said
            .iter()
            .filter(|i| message_of(&id(i)).as_deref() == Some(of.as_str()))
            .map(|i| text(i))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    (!joined.is_empty()).then_some(joined)
}

/// The message a thread item's id (`legacy:<message>[:<block>]`) is of.
fn message_of(id: &str) -> Option<String> {
    let rest = id.strip_prefix("legacy:")?;
    let n = rest.split(':').next()?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| n.to_owned())
}

/// Where the document view goes: the thread, for the whole conversation.
pub type ShowThread = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct DocumentView {
    client: Client,
    host: String,
    task_id: String,
    label: DocumentLabel,
    /// The version picked; None follows the latest.
    picked: Option<i64>,
    /// The source shown in place of the preview.
    source: bool,
    doc: Held<TaskDocument>,
    /// The version `doc` reads (`picked` when it was made).
    reading: Option<i64>,
    composer: AnyView,
    show_thread: ShowThread,
    /// The width the source is laid out in, as last drawn.
    source_width: Rc<std::cell::Cell<f32>>,
    /// G3.5: the task's thread, for the agent's last reply (`Summary`), whether it's shown, and its Markdown.
    thread: Option<huntaway_client::client::ThreadHandle>,
    show_reply: bool,
    reply: Option<gpui::Entity<huntaway_markdown::Markdown>>,
    /// The document's page in its frame (`HtmlFrame`): the scope, the page as it was made for the content it shows
    /// (made again only when that changes, as React sets `srcdoc` then), how many frames have been made (a new one
    /// each time the preview is shown again, as React mounts one), and where the page was scrolled to (`iaScroll`).
    frames: Rc<FrameScope>,
    page: Option<(Rc<str>, SharedString)>,
    frame_gen: u64,
    framed: bool,
    scroll: f32,
    /// A link the page asked to open that didn't follow the user's own click in it: the user decides (`OpenLinkBar`).
    asked: Option<String>,
    /// How tall what floats over the bottom is (the reply, the row of buttons, the composer), as last drawn, and what
    /// the frame was last told of it (`iaInset`).
    overlay: Rc<std::cell::Cell<f32>>,
    overlay_at: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// The overlay's parts that take the pointer, and which of them the last render drew.
    parts: Places,
    parts_drawn: [bool; PARTS],
    inset_sent: f32,
    /// A diagram as Mermaid drew it (`MermaidView`): for the source it's of, its SVG, the image of it, and why the
    /// latest source didn't draw.
    diagram: Diagram,
    _follow: Vec<gpui::Task<()>>,
}

/// Where the parts of what floats over the document that take the pointer were last laid out (window pixels): what
/// React's overlay has `pointer-events-auto` (the reply, Summary, Thread, the composer), cut out of the frame.
#[derive(Clone, Default)]
struct Places(Rc<std::cell::RefCell<Vec<Option<Bounds<Pixels>>>>>);

impl Places {
    /// An element over the whole of its parent that records the parent's bounds as part `i`, drawing the view again
    /// when they change.
    fn mark<V: 'static>(&self, i: usize, view: gpui::WeakEntity<V>) -> impl IntoElement {
        let places = self.0.clone();
        gpui::canvas(
            move |bounds, window, cx| {
                let mut p = places.borrow_mut();
                if p.len() <= i {
                    p.resize(i + 1, None);
                }
                if p[i] != Some(bounds) {
                    p[i] = Some(bounds);
                    let view = view.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The parts drawn in the last frame; `drawn` says which are drawn now (the rest are forgotten).
    fn all(&self, drawn: &[bool]) -> Vec<Bounds<Pixels>> {
        let mut p = self.0.borrow_mut();
        for (i, on) in drawn.iter().enumerate() {
            if !on && let Some(slot) = p.get_mut(i) {
                *slot = None;
            }
        }
        p.iter().flatten().copied().collect()
    }
}

/// The overlay's parts that take the pointer: the reply, Summary, Thread, the composer.
const PARTS: usize = 4;
const PART_REPLY: usize = 0;
const PART_SUMMARY: usize = 1;
const PART_THREAD: usize = 2;
const PART_COMPOSER: usize = 3;

/// [`DocumentView`]'s Mermaid diagram.
#[derive(Default)]
struct Diagram {
    source: Option<String>,
    svg: Option<String>,
    /// The SVG's size, from its viewBox.
    size: Option<(f32, f32)>,
    image: Option<std::sync::Arc<gpui::Image>>,
    error: Option<String>,
    /// None fits it to the width (no wider than its own size).
    zoom: Option<f32>,
    /// The width of the box it's drawn in, as last drawn.
    width: Rc<std::cell::Cell<f32>>,
}

/// Work the page does for a string, answered later: what it made, or why it couldn't.
pub type AsyncFn<T> = Rc<dyn Fn(String) -> LocalBoxFuture<'static, Result<T, String>>>;

/// What draws Mermaid in the page (rust/web's mermaid.js glue, `renderMermaid` and `withPlanDiagrams`): a diagram's
/// SVG, an SVG's image (a PNG and its size in CSS pixels), and a plan with its diagrams baked in for its download.
/// Without it (natively) a diagram shows its source.
#[derive(Clone)]
pub struct Mermaid {
    pub svg: AsyncFn<String>,
    pub raster: AsyncFn<(Vec<u8>, f32, f32)>,
    pub bake: AsyncFn<String>,
}

thread_local! {
    static MERMAID: std::cell::RefCell<Option<Mermaid>> = const { std::cell::RefCell::new(None) };
}

/// Sets what draws Mermaid in the page (rust/web).
pub fn set_mermaid(m: Mermaid) {
    MERMAID.with(|x| *x.borrow_mut() = Some(m));
}

fn mermaid() -> Option<Mermaid> {
    MERMAID.with(|x| x.borrow().clone())
}

/// An SVG as an image's address (`diagramImage`): an image, so it can't run scripts.
pub fn diagram_image(svg: &str) -> String {
    format!(
        "data:image/svg+xml;charset=utf-8,{}",
        huntaway_client::route::encode_component(svg)
    )
}

/// The width a Mermaid SVG is drawn at, from its viewBox (`svgWidth`).
pub fn svg_width(svg: &str) -> Option<f32> {
    svg_size(svg).map(|(w, _)| w)
}

/// The width and height of an SVG's viewBox.
pub fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let at = svg.find("viewBox=\"")? + 9;
    let rest = &svg[at..];
    let nums: Vec<f32> = rest[..rest.find('"')?]
        .split([' ', ','])
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    match nums[..] {
        [_, _, w, h] if w > 0. && h > 0. => Some((w, h)),
        _ => None,
    }
}

/// The zooms a diagram steps through (`ZOOMS`).
const ZOOMS: [f32; 8] = [0.25, 0.5, 0.75, 1., 1.5, 2., 3., 4.];

/// The zoom after `now`, up (`dir` 1) or down (-1), if there's one.
pub fn zoom_step(now: f32, dir: i32) -> Option<f32> {
    if dir > 0 {
        ZOOMS.iter().copied().find(|z| *z > now + 0.01)
    } else {
        ZOOMS.iter().rev().copied().find(|z| *z < now - 0.01)
    }
}

impl DocumentView {
    pub fn new(
        client: Client,
        host: String,
        task: &Task,
        label: DocumentLabel,
        show_thread: ShowThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let doc = Self::read(&client, &host, &task.id, label, None, cx);
        let composer = crate::task::composer_view(&client, &host, task, None, None, window, cx);
        // The thread's items, for the agent's last reply; and the board, for whether it's running.
        let thread = client.thread(&host, &task.id);
        let mut follow = vec![];
        if let Some(t) = &thread {
            let view = t.view.clone();
            follow.push(cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = view.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        let board = client.board().clone();
        follow.push(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        let (frames, mut events) = FrameScope::new(cx);
        follow.push(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some((_, event)) = events.next().await {
                if this.update(cx, |d, cx| d.frame_event(event, cx)).is_err() {
                    return;
                }
            }
        }));
        DocumentView {
            client,
            host,
            task_id: task.id.clone(),
            label,
            picked: None,
            source: false,
            doc,
            reading: None,
            composer,
            show_thread,
            source_width: Rc::new(std::cell::Cell::new(1200.)),
            thread,
            show_reply: false,
            reply: None,
            frames,
            page: None,
            frame_gen: 0,
            framed: false,
            scroll: 0.,
            asked: None,
            overlay: Rc::new(std::cell::Cell::new(0.)),
            overlay_at: Rc::new(std::cell::Cell::new(None)),
            parts: Places::default(),
            parts_drawn: [false; PARTS],
            inset_sent: 0.,
            diagram: Diagram::default(),
            _follow: follow,
        }
    }

    /// The id of the document's frame now.
    fn frame_id(&self) -> SharedString {
        SharedString::from(format!("doc-{}-{}", self.task_id, self.frame_gen))
    }

    /// What the document's page says (`HtmlFrame`'s `onMessage`): where it's scrolled to, a link it asks to open (after
    /// some input of the user's), a diagram for the board to draw.
    fn frame_event(&mut self, event: FrameEvent, cx: &mut Context<Self>) {
        match event {
            FrameEvent::Scroll(y) => self.scroll = y,
            // Told the room at its bottom as it loads (`onLoad={sendInset}`): it may have grown since the page was made.
            FrameEvent::Loaded => {
                let frame = self.frame_id();
                self.frames
                    .post(&frame, &json!({ "iaInset": self.inset_sent }));
            }
            FrameEvent::Open { url, .. } => {
                self.asked = Some(url);
                cx.notify();
            }
            FrameEvent::Diagram { id, source } => {
                let Some(m) = mermaid() else { return };
                let (frames, frame) = (self.frames.clone(), self.frame_id());
                let drawing = (m.svg)(source);
                cx.spawn(async move |_, _| {
                    let answer = match drawing.await {
                        Ok(svg) => json!({
                            "iaDiagram": id,
                            "image": diagram_image(&svg),
                            "width": svg_width(&svg),
                        }),
                        Err(error) => json!({ "iaDiagram": id, "error": error }),
                    };
                    frames.post(&frame, &answer);
                })
                .detach();
            }
            _ => {}
        }
    }

    /// The page in the frame for `content` (`frameDoc` of the plan in its theme, or of the page as it is): made once for
    /// each content, with where it was scrolled to and the room at its bottom as they were then.
    fn page_for(&mut self, content: &str, themed: bool, inset: f32) -> SharedString {
        if let Some((c, page)) = &self.page
            && &**c == content
        {
            return page.clone();
        }
        let html = if themed {
            scripts::themed_plan(content, true, true)
        } else {
            content.to_owned()
        };
        let page = SharedString::from(scripts::frame_doc(&html, self.scroll, inset));
        self.page = Some((Rc::from(content), page.clone()));
        page
    }

    /// Draws the diagram of `source` (once for each source); the last one that drew stays under the error of a source
    /// that doesn't.
    fn draw_diagram(&mut self, source: &str, cx: &mut Context<Self>) {
        if self.diagram.source.as_deref() == Some(source) {
            return;
        }
        self.diagram.source = Some(source.to_owned());
        let Some(m) = mermaid() else {
            self.diagram.error = Some("Mermaid isn't in this build of the board".into());
            return;
        };
        let (drawing, key) = ((m.svg)(source.to_owned()), source.to_owned());
        cx.spawn(async move |this, cx| {
            // The SVG first (the page's image of it, laid out at its size), then GPUI's picture of it.
            let svg = match drawing.await {
                Ok(svg) => svg,
                Err(e) => {
                    let _ = this.update(cx, |d, cx| {
                        if d.diagram.source.as_deref() == Some(key.as_str()) {
                            d.diagram.error = Some(e);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let Some(size) = svg_size(&svg) else {
                return;
            };
            let current = this
                .update(cx, |d, cx| {
                    let current = d.diagram.source.as_deref() == Some(key.as_str());
                    if current {
                        d.diagram.svg = Some(svg.clone());
                        d.diagram.size = Some(size);
                        d.diagram.image = None;
                        d.diagram.error = None;
                        cx.notify();
                    }
                    current
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let picture = (m.raster)(svg).await;
            let _ = this.update(cx, |d, cx| {
                if d.diagram.source.as_deref() != Some(key.as_str()) {
                    return;
                }
                match picture {
                    Ok((png, _, _)) => {
                        d.diagram.image = Some(std::sync::Arc::new(gpui::Image::from_bytes(
                            gpui::ImageFormat::Png,
                            png,
                        )))
                    }
                    Err(e) => d.diagram.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads the document (`downloadDocument`): a plan in its theme with its diagrams baked in, else as it is.
    fn download(&self, content: String, themed: bool, cx: &mut Context<Self>) {
        let (_, _, file) = info(self.label);
        let mime = if self.label == DocumentLabel::Diagram {
            "text/plain"
        } else {
            "text/html"
        };
        match mermaid().filter(|_| themed) {
            Some(m) => {
                let baking = (m.bake)(scripts::themed_plan(&content, false, false));
                cx.spawn(async move |_, cx| {
                    if let Ok(html) = baking.await {
                        let _ = cx.update(|cx| frames::download(cx, file, mime, &html));
                    }
                })
                .detach();
            }
            None => {
                let page = if themed {
                    scripts::themed_plan(&content, false, false)
                } else {
                    content
                };
                frames::download(cx, file, mime, &page);
            }
        }
    }

    fn read(
        client: &Client,
        host: &str,
        task: &str,
        label: DocumentLabel,
        version: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Held<TaskDocument> {
        let mut payload = json!({"id": task, "label": label.as_str()});
        if let Some(v) = version {
            payload["version"] = v.into();
        }
        Held::new(
            client,
            host,
            "tasks.document",
            payload,
            QueryOptions::default(),
            cx,
        )
    }

    fn pick(&mut self, version: Option<i64>, cx: &mut Context<Self>) {
        self.picked = version;
        cx.notify();
    }

    fn header(
        &self,
        doc: Option<&TaskDocument>,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (name, glyph, _) = info(self.label);
        let this = cx.entity().downgrade();
        let themed = self.label == DocumentLabel::Plan
            && doc
                .and_then(|d| d.content.as_deref())
                .is_some_and(|c| !is_whole_page(c));
        let svg = (self.label == DocumentLabel::Diagram)
            .then(|| self.diagram.svg.clone())
            .flatten();
        let versions = doc.map(|d| d.versions.clone()).unwrap_or_default();
        let latest = versions.last().map(|v| v.version);
        let current = doc.and_then(|d| d.version);
        let writing = running
            && versions
                .iter()
                .find(|v| Some(v.version) == current)
                .is_some_and(|v| v.open);
        let content = doc.and_then(|d| d.content.clone());
        let select = (!versions.is_empty()).then(|| {
            let options: Vec<SelectOption> = versions
                .iter()
                .rev()
                .map(|v| {
                    SelectOption::new(
                        v.version.to_string(),
                        version_line(
                            v.version,
                            &v.updated_at,
                            Some(v.version) == latest,
                            v.open,
                            running,
                        ),
                    )
                })
                .collect();
            let pick = this.clone();
            Select::new(
                SharedString::from(format!("doc-versions-{}", self.task_id)),
                current.map(|v| v.to_string()).unwrap_or_default(),
                options,
            )
            .aria_label("Versions: one from each turn that changed it")
            .h(px(24.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .px(px(4.))
            .text_size(px(12.))
            .text_color(theme::fg())
            .on_change(move |v, _, cx| {
                let v: Option<i64> = v.parse().ok();
                let _ = pick.update(cx, |d, cx| {
                    let to = if v == latest { None } else { v };
                    d.pick(to, cx)
                });
            })
        });
        let mode = |on: bool, glyph: Icon, label: &'static str| {
            let lit = self.source == on;
            let this = this.clone();
            div()
                .id(SharedString::from(format!("doc-mode-{label}")))
                .aria_label(label)
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(20.))
                .rounded(px(4.))
                .px(px(6.))
                .text_px(11.5)
                .map(|d| {
                    if lit {
                        d.bg(theme::raised()).text_color(theme::fg())
                    } else {
                        d.text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button).name(label),
                ))
                .child(icon(
                    glyph,
                    12.,
                    if lit { theme::fg() } else { theme::muted() },
                ))
                .child(huntaway_a11y::text(label))
                .child(huntaway_a11y::close())
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |d, cx| {
                        d.source = on;
                        cx.notify();
                    });
                })
        };
        let file = info(self.label).2;
        div()
            .flex()
            .flex_none()
            .h(px(40.))
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .text_px(12.)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .child(icon(glyph, 12., theme::muted()))
                    .child(huntaway_a11y::text(name)),
            )
            .children(select)
            .when(writing, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(theme::muted())
                        .child(huntaway_widgets::status::running_dot())
                        .child(huntaway_a11y::text("Writing…")),
                )
            })
            .when(self.picked.is_some(), |d| {
                let this = this.clone();
                d.child(
                    div()
                        .id("doc-latest")
                        .text_color(theme::accent())
                        .hover(|s| s.underline())
                        .child(huntaway_a11y::text("Back to the latest"))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |d, cx| d.pick(None, cx));
                        }),
                )
            })
            .children(content.map(|content| {
                let copy = content.clone();
                let download = content;
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::line())
                            .p(px(2.))
                            .child(mode(false, Icon::Eye, "Preview"))
                            .child(mode(true, Icon::Code, "Source")),
                    )
                    .child(
                        IconButton::new("doc-copy", Icon::Copy, 13.)
                            .title("Copy the source")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                    .child({
                        let this = this.clone();
                        IconButton::new("doc-download", Icon::Download, 13.)
                            .title(format!("Download {file}"))
                            .on_click(move |_, _, cx| {
                                let _ = this
                                    .update(cx, |d, cx| d.download(download.clone(), themed, cx));
                            })
                    })
                    .children(svg.clone().map(|svg| {
                        Button::new("doc-svg")
                            .small()
                            .ghost()
                            .label("SVG")
                            .title("Download the rendered diagram")
                            .on_click(move |_, _, cx| {
                                frames::download(cx, "diagram.svg", "image/svg+xml", &svg);
                            })
                    }))
            }))
            .into_any_element()
    }

    /// The document's body: loading, none yet, its source, or what GPUI can't draw of it yet.
    fn body(
        &mut self,
        loaded: Loaded<Rc<TaskDocument>>,
        inset: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let doc = match loaded {
            Loaded::Waiting => {
                return div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(spinner(16., theme::muted()))
                    .into_any_element();
            }
            Loaded::Failed(_) => return div().into_any_element(),
            Loaded::Done(d) => d,
        };
        let label = self.label.as_str();
        let Some(content) = doc.content.clone() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(32.))
                .pb(px(inset + 32.))
                .child(
                    div()
                        .max_w(px(448.))
                        .rounded(px(12.))
                        .border_1()
                        .border_dashed()
                        .border_color(theme::line())
                        .p(px(24.))
                        .text_center()
                        .text_px(13.)
                        .line_height(px(19.5))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "This task has no {label} here: its agent publishes it with docs, and gives you the link in the thread."
                        ))),
                )
                .into_any_element();
        };
        if self.source {
            // The preview's frame goes, as React unmounts it.
            if self.framed {
                self.frames.remove(&self.frame_id());
                self.framed = false;
            }
            // `whitespace-pre-wrap leading-relaxed`, wrapped here and laid out a row at a time on Chromium's pixels:
            // GPUI rounds a 19.5px line to 19, which drifts a long source up half a pixel a line.
            let advance = f32::from(huntaway_widgets::text::text_width(
                window,
                "0000000000",
                theme::MONO,
                12.,
                gpui::FontWeight::NORMAL,
            )) / 10.;
            let cols = ((self.source_width.get() - 32.) / advance).floor().max(1.) as usize;
            let rows = wrap_pre(&content, cols);
            let boxes = huntaway_widgets::text::chromium_rows(rows.len(), 0., 19.5, 0., 12., 1.625);
            let width = self.source_width.clone();
            let me = cx.entity().downgrade();
            let measure = gpui::canvas(
                move |bounds, window, cx| {
                    let w = f32::from(bounds.size.width);
                    if (w - width.get()).abs() > 0.5 {
                        width.set(w);
                        let me = me.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = me.update(cx, |_, cx| cx.notify());
                            window.refresh();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            return div()
                .relative()
                .size_full()
                .child(measure)
                .child(
                    div()
                        .id("doc-source")
                        .size_full()
                        .overflow_y_scroll()
                        .p(px(16.))
                        .pb(px(inset + 16.))
                        .mono()
                        .text_px(12.)
                        .text_color(alpha(theme::fg(), 0.9))
                        // The React page's `<pre>` of the source.
                        .child(huntaway_a11y::open(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Pre)
                                .text(content.clone()),
                        ))
                        .child(huntaway_a11y::close())
                        .children(rows.into_iter().zip(boxes).map(|(row, (h, top))| {
                            div()
                                .h(px(h))
                                .pt(px(top))
                                .line_height(px(h - top))
                                .whitespace_nowrap()
                                .child(row)
                        })),
                )
                .into_any_element();
        }
        if self.label == DocumentLabel::Diagram {
            return self.diagram_view(&content, inset, cx);
        }
        // A plan in the board's theme, with its components, unless it's a whole page of its own.
        let themed = self.label == DocumentLabel::Plan && !is_whole_page(&content);
        if !frames::available(cx) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(32.))
                .pb(px(inset + 32.))
                .text_px(13.)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(
                    "This page is shown in a frame, which only the board in a browser has.",
                ))
                .into_any_element();
        }
        if !self.framed {
            // Shown again (after the source): a new frame, as React mounts one.
            self.frames.remove(&self.frame_id());
            self.frame_gen += 1;
            self.framed = true;
        }
        let (name, ..) = info(self.label);
        let title = match self.task_title(cx) {
            Some(t) => format!("{name}: {t}"),
            None => name.to_owned(),
        };
        let floating = themed;
        let page = self.page_for(&content, themed, inset);
        let mut doc = FrameDoc::sandboxed(page, title);
        doc.color_scheme = "".into();
        let mut frame = frames::frame(self.frame_id(), doc).size_full();
        // What floats over it and takes the pointer is cut out of it (React's overlay is `pointer-events-none` but for
        // those), so the canvas draws it and takes the pointer there.
        if floating {
            for part in self.parts.all(&self.parts_drawn) {
                frame = frame.cutout(part);
            }
        }
        div()
            .size_full()
            .bg(if themed {
                theme::bg()
            } else {
                gpui::white().into()
            })
            .child(frame)
            .into_any_element()
    }

    fn task_title(&self, cx: &App) -> Option<String> {
        let _ = cx;
        self.client
            .board()
            .get()
            .tasks
            .get(&self.task_id)
            .map(|t| t.item.title.clone())
    }

    /// A Mermaid diagram (`MermaidView`): drawn by Mermaid and shown as an image (which can't run scripts), fitted to
    /// the width or zoomed; while its source doesn't parse, the last one that did stays, faded, under the error.
    fn diagram_view(&mut self, source: &str, inset: f32, cx: &mut Context<Self>) -> AnyElement {
        self.draw_diagram(source, cx);
        let d = &self.diagram;
        let this = cx.entity().downgrade();
        let error = d.error.clone().map(|e| {
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap(px(12.))
                .bg(alpha(theme::tw::red_500(), 0.1))
                .px(px(12.))
                .py(px(8.))
                .text_px(12.)
                .text_color(theme::tw::red_300())
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .mono()
                        .text_px(11.5)
                        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                            huntaway_a11y::Role::Pre,
                        )))
                        .child(huntaway_a11y::text(e))
                        .child(huntaway_a11y::close()),
                )
        });
        let box_w = d.width.get();
        let fit = |w: f32| if box_w > 0. { w.min(box_w - 48.) } else { w };
        // At the SVG's size (fitted or zoomed) as soon as Mermaid has drawn it; GPUI's picture of it once it's made.
        let image = d.size.map(|(w, h)| {
            let shown = match d.zoom {
                None => fit(w),
                Some(z) => w * z,
            }
            .max(1.);
            let src = d.svg.as_deref().map(diagram_image).unwrap_or_default();
            div()
                .flex_none()
                .mx_auto()
                .w(px(shown))
                .h(px(shown * h / w))
                .when(d.error.is_some(), |i| i.opacity(0.4))
                .children(
                    d.image
                        .clone()
                        .map(|i| gpui::img(gpui::ImageSource::Image(i)).size_full()),
                )
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Img)
                        .name("Diagram")
                        .attr("src", src),
                )
        });
        let drawing = d.size.is_none() && d.error.is_none();
        let width = d.width.clone();
        let me = this.clone();
        let measure = gpui::canvas(
            move |bounds, window, cx| {
                let w = f32::from(bounds.size.width);
                if (w - width.get()).abs() > 0.5 {
                    width.set(w);
                    let me = me.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let zoom_label = match d.zoom {
            None => "Fit".to_owned(),
            Some(z) => format!("{}%", (z * 100.).round() as i32),
        };
        let svg_w = d.size.map(|(w, _)| w);
        let step = move |dir: i32| {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |d, cx| {
                    let now = d.diagram.zoom.unwrap_or_else(|| {
                        let bw = d.diagram.width.get() - 48.;
                        match svg_w {
                            Some(w) if w > 0. && bw > 0. => (bw / w).min(1.),
                            _ => 1.,
                        }
                    });
                    if let Some(next) = zoom_step(now, dir) {
                        d.diagram.zoom = Some(next);
                        cx.notify();
                    }
                });
            }
        };
        let fit_this = cx.entity().downgrade();
        let controls = d.size.is_some().then(|| {
            div()
                .absolute()
                .right(px(12.))
                .bottom(px(inset + 12.))
                .flex()
                .items_center()
                .gap(px(2.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.9))
                .p(px(2.))
                .text_px(11.5)
                .text_color(theme::muted())
                .child(
                    IconButton::new("diagram-zoom-out", Icon::ZoomOut, 13.)
                        .title("Zoom out")
                        .on_click(step(-1)),
                )
                .child(
                    div()
                        .id("diagram-fit")
                        .h(px(24.))
                        .min_w(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .px(px(4.))
                        .hover(|s| s.text_color(theme::fg()))
                        .child(huntaway_a11y::open(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .title("Fit to the width"),
                        ))
                        .child(huntaway_a11y::text(zoom_label))
                        .child(huntaway_a11y::close())
                        .on_click(move |_, _, cx| {
                            let _ = fit_this.update(cx, |d, cx| {
                                d.diagram.zoom = None;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    IconButton::new("diagram-zoom-in", Icon::ZoomIn, 13.)
                        .title("Zoom in")
                        .on_click(step(1)),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(error)
            .child(
                div()
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .child(measure)
                    .child(
                        div()
                            .id("diagram-box")
                            .size_full()
                            .overflow_scroll()
                            .p(px(24.))
                            .pb(px(inset + 24.))
                            .flex()
                            .flex_col()
                            .children(image)
                            .when(drawing, |d| {
                                d.items_center()
                                    .justify_center()
                                    .child(spinner(16., theme::muted()))
                            }),
                    )
                    .children(controls),
            )
            .into_any_element()
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reading != self.picked {
            self.doc = Self::read(
                &self.client,
                &self.host,
                &self.task_id,
                self.label,
                self.picked,
                cx,
            );
            self.reading = self.picked;
        }
        let task = self
            .client
            .board()
            .get()
            .tasks
            .get(&self.task_id)
            .filter(|t| *t.host_id == *self.host)
            .map(|t| t.item.clone());
        let running = task.as_ref().is_some_and(|t| t.running);
        let waiting = task.as_ref().is_some_and(|t| t.agent_wait.is_some());
        let loaded = self.doc.loaded();
        let doc = self.doc.value();
        let error = match &loaded {
            Loaded::Failed(e) => Some(e.clone()),
            _ => None,
        };
        let content = doc.as_ref().and_then(|d| d.content.clone());
        // A plan or diagram runs to the bottom, under the composer; a page of its own design stops above it.
        let own_page = content.as_ref().is_some_and(|c| {
            self.label == DocumentLabel::Artifact
                || (self.label == DocumentLabel::Plan && is_whole_page(c))
        });
        let floating = !own_page;
        // Room to scroll clear of what floats over the bottom: the row of buttons and the composer.
        let inset = if floating {
            self.overlay.get().round()
        } else {
            0.
        };
        // The page is told as that grows (`iaInset`); it was made with it.
        if self.page.is_some() && (inset - self.inset_sent).abs() > 0.5 {
            self.frames
                .post(&self.frame_id(), &json!({ "iaInset": inset }));
        }
        self.inset_sent = inset;
        let header = self.header(doc.as_deref(), running, cx);
        let body = self.body(loaded, inset, window, cx);
        let show = self.show_thread.clone();
        // The agent's last reply covers the bottom of the document, so it's closed until asked for.
        let reply = (!running)
            .then(|| {
                self.thread
                    .as_ref()
                    .and_then(|t| t.view.get().snap.map(|s| s.items.clone()))
            })
            .flatten()
            .and_then(|items| last_reply(&items));
        let show_reply = self.show_reply;
        let reply_box = reply.as_ref().filter(|_| show_reply).map(|text| {
            let md = match &self.reply {
                Some(md) => {
                    if md.read(cx).source() != text.as_str() {
                        let t = SharedString::from(text.clone());
                        md.update(cx, |md, cx| md.set_source(t, cx));
                    }
                    md.clone()
                }
                None => {
                    let t = SharedString::from(text.clone());
                    let md = cx.new(|cx| {
                        huntaway_markdown::Markdown::new(
                            t,
                            huntaway_markdown::Options::default(),
                            cx,
                        )
                    });
                    self.reply = Some(md.clone());
                    md
                }
            };
            div().mx_auto().w_full().max_w(px(768.)).px(px(20.)).child(
                div()
                    .id("doc-reply")
                    .max_h(px(112.))
                    .overflow_y_scroll()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .px(px(12.))
                    .py(px(8.))
                    .child(md),
            )
        });
        let toggle = cx.entity().downgrade();
        let summary_mark = self.parts.mark(PART_SUMMARY, toggle.clone());
        let row = div()
            .mx_auto()
            .w_full()
            .max_w(px(768.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(8.))
            .text_px(12.)
            .text_color(theme::muted())
            .when(running, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(huntaway_widgets::status::running_dot())
                        .child(if waiting { "Waiting…" } else { "Working…" }),
                )
            })
            .when(reply.is_some(), |d| {
                d.child(
                    div()
                        .id("doc-summary")
                        .ml_auto()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .hover(|s| s.text_color(theme::fg()))
                        .tooltip(huntaway_widgets::tooltip::text(if show_reply {
                            "Hide the agent's last reply"
                        } else {
                            "Show the agent's last reply"
                        }))
                        .child(huntaway_a11y::open(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .expanded(show_reply)
                                .title(if show_reply {
                                    "Hide the agent's last reply"
                                } else {
                                    "Show the agent's last reply"
                                }),
                        ))
                        .child(icon(
                            if show_reply {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronUp
                            },
                            12.,
                            theme::muted(),
                        ))
                        .child(huntaway_a11y::text("Summary"))
                        .child(huntaway_a11y::close())
                        .on_click(move |_, _, cx| {
                            let _ = toggle.update(cx, |d, cx| {
                                d.show_reply = !d.show_reply;
                                cx.notify();
                            });
                        })
                        .relative()
                        .child(summary_mark),
                )
            })
            .child(
                div()
                    .id("doc-thread")
                    .when(reply.is_none(), |d| d.ml_auto())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .hover(|s| s.text_color(theme::fg()))
                    .child(icon(Icon::MessagesSquare, 12., theme::muted()))
                    .child(huntaway_a11y::text("Thread"))
                    .on_click(move |_, w, cx| show(w, cx))
                    .relative()
                    .child(self.parts.mark(PART_THREAD, cx.entity().downgrade())),
            );
        self.parts_drawn = [reply_box.is_some(), reply.is_some(), true, true];
        let parts = self.parts.clone();
        let weak = cx.entity().downgrade();
        let overlay = div()
            .flex_none()
            .children(reply_box.map(|b| b.relative().child(parts.mark(PART_REPLY, weak.clone()))))
            .child(row)
            .child(
                div()
                    .relative()
                    .child(self.composer.clone())
                    .child(parts.mark(PART_COMPOSER, weak.clone())),
            );
        // What floats over the bottom, as it's laid out: its height (the frame's room at its bottom) and where its
        // column is (cut out of the frame, as React's overlay takes the pointer only there).
        let (height, at, me) = (
            self.overlay.clone(),
            self.overlay_at.clone(),
            cx.entity().downgrade(),
        );
        let measure = gpui::canvas(
            move |bounds, window, cx| {
                let h = f32::from(bounds.size.height);
                let moved = at.get() != Some(bounds);
                at.set(Some(bounds));
                if (h - height.get()).abs() > 0.5 || moved {
                    height.set(h);
                    let me = me.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let asked = self.asked.clone().map(|url| {
            let (open, done) = (url.clone(), cx.entity().downgrade());
            let close = done.clone();
            open_link_bar(
                self.label.as_str(),
                url,
                move |_, _, cx| {
                    huntaway_widgets::links::open_url(cx, &open);
                    let _ = done.update(cx, |d, cx| {
                        d.asked = None;
                        cx.notify();
                    });
                },
                move |_, _, cx| {
                    let _ = close.update(cx, |d, cx| {
                        d.asked = None;
                        cx.notify();
                    });
                },
            )
        });
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(error.map(|e| {
                div()
                    .flex_none()
                    .bg(alpha(theme::tw::red_500(), 0.1))
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.)
                    .text_color(theme::tw::red_300())
                    .child(e)
            }))
            .children(asked)
            .child(div().relative().min_h_0().flex_1().child(body))
            .map(|d| {
                if floating {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .pt(px(24.))
                            .bg(linear_gradient(
                                0.,
                                linear_color_stop(theme::bg(), 0.6),
                                linear_color_stop(alpha(theme::bg(), 0.), 1.),
                            ))
                            .child(measure)
                            .child(overlay),
                    )
                } else {
                    d.child(
                        div()
                            .relative()
                            .flex_none()
                            .pt(px(8.))
                            .child(measure)
                            .child(overlay),
                    )
                }
            });
        self.frames.wrap(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_wraps_as_pre_wrap() {
        assert_eq!(wrap_pre("ab cd ef", 5), ["ab cd ", "ef"]);
        assert_eq!(
            wrap_pre("  ab\n\nlongword x", 4),
            ["  ab", "", "longword ", "x"]
        );
        assert_eq!(wrap_pre("abc   def", 3), ["abc   ", "def"]);
        let line = "  <div class=\"card\"><h4>A second stylesheet <span class=\"pill grey\">not chosen</span></h4>Swapping whole stylesheets doubles what has to be kept in step, and flashes on load.</div>";
        assert_eq!(wrap_pre(line, 188).len(), 1);
    }

    #[test]
    fn the_last_reply_is_the_latest_messages_blocks_joined() {
        let item = |v: serde_json::Value| std::sync::Arc::new(v);
        let items = vec![
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:3:0", "text": "old"}),
            ),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:5:0", "text": "one"}),
            ),
            item(serde_json::json!({"type": "tool_call", "id": "legacy:5:1"})),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:5:2", "text": "two"}),
            ),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:6:0", "text": "sub", "parent_id": "t1"}),
            ),
        ];
        assert_eq!(last_reply(&items).as_deref(), Some("one\ntwo"));
        let items = vec![item(
            serde_json::json!({"type": "assistant_message", "id": "a1", "text": "plain"}),
        )];
        assert_eq!(last_reply(&items).as_deref(), Some("plain"));
        assert_eq!(last_reply(&[]), None);
    }

    #[test]
    fn a_whole_page_is_told_from_a_plan() {
        assert!(is_whole_page("  <!DOCTYPE html><html>"));
        assert!(is_whole_page(
            "<!-- made by -->\n<html><body>x</body></html>"
        ));
        assert!(!is_whole_page("<h1>Plan</h1><p>Steps</p>"));
        assert!(!is_whole_page("<htmlx>"));
    }
}
