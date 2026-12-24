//! What a task's agent made to be read: its plan, its artifact or its diagram, in each of its versions
//! (apps/web/src/components/task/Document.tsx). Rune draws no HTML, so a page's text and the parts that a plan is made of
//! are drawn here, and the browser shows what is more than that.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use huntaway_client::ThreadView;
use huntaway_client::logic::details::label_id;
use huntaway_client::logic::html::{self, Block, Choice, Page, Tone};
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::query::Kind as Label;
use huntaway_client::logic::thread::last_reply;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Tx, col, el, row, spacer, text};
use rune_kit::mermaid::{self, Drawing, MermaidError};
use rune_kit::{Menu, MenuItem};
use serde::Deserialize;
use serde_json::json;

use crate::composer::{menu, select};
use crate::frame::{self, Ground};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::task::Tab;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{attach, icons, markdown};

/// How often it is asked for: while its agent works it may write more of it.
const WORKING: Duration = Duration::from_secs(5);
const RESTING: Duration = Duration::from_secs(30);
/// How wide the text of a page is at most, and what is around it.
const TEXT: f32 = 860.0;
const SIDE: f32 = 24.0;
/// From which width on the cards beside each other are.
const CARD: f32 = 220.0;
const ZOOMS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];
/// The look of a plan where a browser shows it.
const THEME: &str = include_str!("../../../../web/src/components/task/planTheme.css");
/// Says what each question of a plan asks, and shows each `<ia-html>` in a frame as tall as what it holds (`iaForm` and
/// `iaHtml` in planTheme.ts).
const PARTS: &str = r#"for(const q of document.querySelectorAll("ia-question")){const d=document.createElement("div");d.className="ia-ask";d.textContent=q.getAttribute("title")??q.getAttribute("label")??"";q.removeAttribute("title");q.prepend(d)}
const fit='const p=()=>parent.postMessage({iaHtmlHeight:document.body.scrollHeight},"*");addEventListener("load",p);new ResizeObserver(p).observe(document.documentElement)';
const look=getComputedStyle(document.documentElement),vars="bg panel panel-2 raised line line-strong fg heading muted faint accent accent-bg ok ok-bg warn warn-bg danger danger-bg info info-bg font-sans font-mono".split(" ").map(v=>`--${v}:${look.getPropertyValue("--"+v).trim()}`).join(";");
for(const t of document.querySelectorAll("ia-html > template")){const f=document.createElement("iframe");f.sandbox.add("allow-scripts","allow-forms");f.title=t.parentElement.getAttribute("title")??"";
f.srcdoc=`<!doctype html><meta charset="utf-8"><style>:root{color-scheme:dark;${vars}}html,body{margin:0;background:transparent}body{display:flow-root;color:var(--fg);font:16px/1.6 var(--font-sans)}</style>${t.innerHTML}<script>${fit}<\/script>`;t.replaceWith(f)}
addEventListener("message",e=>{if(typeof e.data?.iaHtmlHeight==="number")for(const f of document.querySelectorAll("ia-html > iframe"))if(f.contentWindow===e.source)f.style.height=e.data.iaHtmlHeight+"px"})"#;

/// The answer of `tasks.document`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Document {
    file: String,
    versions: Vec<Version>,
    version: Option<u64>,
    content: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Version {
    version: u64,
    /// The turn that writes it hasn't ended.
    open: bool,
    updated_at: String,
}

/// How the open task's document is looked at.
#[derive(Default)]
pub struct Ui {
    /// The version that was picked, in place of the latest.
    version: Option<(Label, u64)>,
    source: bool,
    /// How large its diagram is drawn; as fits without it.
    zoom: Option<f32>,
    /// The agent's last reply is shown.
    reply: bool,
    page: Paged<Document>,
}

/// The page of a document, once it was read.
pub struct Paged<T>(RefCell<Option<(Rc<T>, Rc<Page>)>>);

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T> Paged<T> {
    pub fn of(&self, doc: &Rc<T>, content: &str) -> Rc<Page> {
        let mut had = self.0.borrow_mut();
        if let Some((_, page)) = had.as_ref().filter(|(of, _)| Rc::ptr_eq(of, doc)) {
            return page.clone();
        }
        let page = Rc::new(html::read(content));
        *had = Some((doc.clone(), page.clone()));
        page
    }
}

impl Ui {
    fn version(&self, label: Label) -> Option<u64> {
        self.version.filter(|(of, _)| *of == label).map(|(_, version)| version)
    }
}

pub fn icon(label: Label) -> &'static rune::Icon {
    match label {
        Label::Plan => &icons::CLIPBOARD_LIST,
        Label::Artifact => &icons::SPARKLES,
        _ => &icons::WORKFLOW,
    }
}

fn read(s: &State, t: &TaskRef, label: Label, running: bool) -> Got<Document> {
    let mut payload = json!({ "id": t.id, "label": label_id(label) });
    if let Some(version) = s.task.document.version(label) {
        payload["version"] = version.into();
    }
    s.read_as(&t.host, "tasks.document", payload, Some(if running { WORKING } else { RESTING }))
}

/// The document called `label` in `width` points.
pub fn tab(s: &State, t: &TaskRef, task: &Task, label: Label, width: f32) -> El {
    let got = read(s, t, label, task.running);
    let body = |e: El| col().key("document/body").w_full().grow(1.0).min_h(0.0).child(e);
    let middle = |e: El| body(col().w_full().h_full().center().px(32.0).child(e));
    let shell = |bar: El, body: El| col().key(format!("document/{}", label_id(label))).w_full().h_full().child(bar).child(body).child(strip(s, t, task, width));
    let doc = match &got {
        Got::Asking => return shell(bar(s, t, task, label, None), middle(ui::spinner(16.0, theme::faint()))),
        Got::Refused(why) => return shell(bar(s, t, task, label, None), middle(ui::error_text(why).w(360.0))),
        Got::Is(doc) => doc,
    };
    let head = bar(s, t, task, label, Some(doc));
    let Some(content) = &doc.content else {
        let said = format!("This task has no {} here: its agent publishes it with docs, and gives you the link in the thread.", label_id(label));
        return shell(head, middle(ui::prose(said).align(rune::Align::Center).w(420.0)));
    };
    if s.task.document.source {
        let said = text(content.clone()).font(type_::CODE).color(theme::pre()).w_full().wrap().selectable(true);
        return shell(head, body(ui::scroller("document/source").grow(1.0).fill(theme::code_bg()).child(col().w_full().padding(16.0).child(said))));
    }
    if label == Label::Diagram {
        return shell(head, body(diagram_view(s, content, width)));
    }
    let page = s.task.document.page.of(doc, content);
    let whole = label == Label::Artifact || html::is_whole(content);
    let more = (whole || page.partial).then(|| in_browser(t, task, label, whole));
    let inner = width.min(TEXT + 2.0 * SIDE) - 2.0 * SIDE;
    let said = blocks(s, &page.blocks, &format!("document/{}", label_id(label)), inner);
    let empty = page.blocks.is_empty().then(|| ui::prose("There is no text in this page."));
    let column = col().key("page").w(inner).gap(10.0).children(said).children(empty);
    let page = ui::scroller("document/page").grow(1.0).role("document").label(label.label()).selection_group(true).items_center();
    shell(head, body(col().w_full().h_full().children(more).child(page.child(column.py(24.0)))))
}

fn bar(s: &State, t: &TaskRef, task: &Task, label: Label, doc: Option<&Rc<Document>>) -> El {
    let picked = s.task.document.version(label);
    let latest = doc.and_then(|d| d.versions.last());
    let shown = doc.and_then(|d| d.versions.iter().find(|v| Some(v.version) == d.version));
    let versions = shown.or(latest).map(|v| {
        let now = said(v, latest, task.running, s.now);
        let to = t.clone();
        select("document/versions-trigger".into(), "Version", &now, Some(&icons::HISTORY))
            .help("Versions: one from each turn that changed it")
            .on_press(move |s: &mut State| s.over = Some(Over::Versions(to.clone(), label)))
    });
    let writing = shown.is_some_and(|v| v.open && task.running).then(|| {
        row().key("writing").items_center().gap(5.0).child(ui::spinner(11.0, theme::sky())).child(text("Writing…").font(type_::SMALL).color(theme::sky()))
    });
    let back = picked.map(|_| {
        ui::button("document/latest", "Back to the latest", Kind::Ghost, Look::default())
            .h(24.0)
            .px(8.0)
            .on_press(|s: &mut State| s.task.document.version = None)
    });
    let content = doc.and_then(|d| d.content.as_ref().map(|c| (d, c)));
    let side = |key: &str, name: &'static str, glyph, source: bool| {
        let on = s.task.document.source == source;
        let ink = if on { theme::fg() } else { theme::muted() };
        ui::tap(key, name)
            .a11y_selected(on)
            .h(20.0)
            .px(6.0)
            .gap(4.0)
            .radius(4.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(ui::icon(glyph, 12.0, ink))
            .child(text(name).font(TextStyle::new(11.5, 400.0)).color(ink))
            .on_press(move |s: &mut State| s.task.document.source = source)
    };
    let does = content.map(|(doc, content)| {
        let sides = row().key("sides").items_center().padding(1.0).radius(6.0).border(1.0, theme::line());
        let sides = sides.child(side("document/preview", "Preview", &icons::EYE, false)).child(side("document/raw", "Source", &icons::CODE, true));
        let copied = content.clone();
        let copy = ui::icon_button("document/copy", "Copy the source", &icons::COPY, 26.0);
        let copy = copy.on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copied.clone()));
        let of = doc.clone();
        let down = ui::icon_button("document/download", &format!("Download {}", doc.file), &icons::DOWNLOAD, 26.0)
            .on_press(move |_: &mut State, tx: &mut Tx| attach::save(&of.file, file_of(&of, label).into_bytes().into(), tx));
        let of = doc.clone();
        let svg = (label == Label::Diagram && drawn(content, TEXT).is_ok()).then(|| {
            ui::button("document/svg", "SVG", Kind::Ghost, Look::default()).h(24.0).px(8.0).help("Download the rendered diagram").on_press(
                move |_: &mut State, tx: &mut Tx| {
                    if let Ok(it) = drawn(of.content.as_deref().unwrap_or_default(), TEXT) {
                        attach::save("diagram.svg", it.to_svg().into_bytes().into(), tx);
                    }
                },
            )
        });
        row().key("does").items_center().gap(4.0).child(sides).child(copy).child(down).children(svg)
    });
    row()
        .key("document/bar")
        .w_full()
        .h(40.0)
        .px(16.0)
        .items_center()
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(ui::icon(icon(label), 12.0, theme::accent()))
        .child(text(label.label()).font(type_::BUTTON).color(theme::accent()))
        .children(versions)
        .children(writing)
        .children(back)
        .child(spacer().key("space"))
        .children(does)
}

fn said(v: &Version, latest: Option<&Version>, running: bool, now: i64) -> String {
    let state = match latest.is_some_and(|l| l.version == v.version) {
        true if v.open && running => " (being written)",
        true => " (latest)",
        false => "",
    };
    format!("v{} · {}{state}", v.version, time_ago(&v.updated_at, now))
}

/// Its versions, the newest first.
pub fn versions_menu(s: &State, t: &TaskRef, label: Label, layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let got = read(s, t, label, task.running);
    let Some(doc) = got.is() else { return };
    let latest = doc.versions.last();
    let line = |v: &Version| {
        let to = latest.is_none_or(|l| l.version != v.version).then_some((label, v.version));
        MenuItem::new(said(v, latest, task.running, s.now)).key(format!("version/{}", v.version)).radio(Some(v.version) == doc.version).on_select_tx(
            move |s: &mut State, _: &mut Tx| {
                s.over = None;
                s.task.document.version = to;
            },
        )
    };
    let list = Menu::new("document/versions").label("Versions").min_width(220.0);
    menu(doc.versions.iter().rev().map(line).fold(list, Menu::item), layer);
}

/// Says that the browser shows more of it than is drawn here.
fn in_browser(t: &TaskRef, task: &Task, label: Label, whole: bool) -> El {
    let said = if whole { "This page has a look of its own: here is its text." } else { "Some of this plan is only drawn in a browser." };
    let (id, title) = (t.clone(), format!("{}: {}", label.label(), task.title));
    let open = ui::button("document/open", "Open in the browser", Kind::Secondary, Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() });
    let open = open.h(26.0).on_press(move |s: &mut State| {
        let running = s.task(&id).is_some_and(|t| t.running);
        if let Some(doc) = read(s, &id, label, running).is() {
            let name = format!("{}-{}-{}", id.id, label_id(label), doc.version.unwrap_or_default());
            frame::open(s, &name, &title, &file_of(doc, label), Ground::Own);
        }
    });
    row()
        .key("document/more")
        .w_full()
        .items_center()
        .gap(12.0)
        .px(16.0)
        .py(6.0)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(text(said).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).wrap())
        .child(open)
}

/// A document as the file that shows it anywhere: a plan with its look and its diagrams drawn.
fn file_of(doc: &Document, label: Label) -> String {
    let content = doc.content.clone().unwrap_or_default();
    if label != Label::Plan || html::is_whole(&content) {
        return content;
    }
    let svg = |source: &str| drawn(source, TEXT).ok().map(|it| it.to_svg_bare());
    format!("<!doctype html><meta charset=\"utf-8\"><style>{THEME}</style>\n{}\n<script>{PARTS}</script>", html::with_diagrams(&content, svg))
}

fn drawn(source: &str, width: f32) -> Result<Drawing, MermaidError> {
    mermaid::try_drawing(source, &markdown::look(width), width)
}

/// Why a diagram isn't drawn, over what is written of it.
fn undrawn(why: &MermaidError, source: &str) -> El {
    let source = text(source.to_owned()).font(type_::CODE).color(theme::pre()).w_full().wrap().selectable(true);
    col().w_full().gap(8.0).child(ui::error_text(&format!("This diagram can't be drawn here: {why}"))).child(source)
}

/// A drawing `by` times its size.
fn sized(it: Drawing, by: f32) -> (El, f32, f32) {
    let (w, h) = (it.size[0], it.size[1]);
    let (wide, high) = (w * by, h * by);
    let at = |full: f32, size: f32| Some((full - size) / 2.0);
    let inside = el().w(w).h(h).pin(at(wide, w), at(high, h), None, None).scale(by).child(it.el);
    (el().w(wide).h(high).child(inside), wide, high)
}

fn fits(room: f32, size: f32) -> f32 {
    (room / size.max(1.0)).min(1.0)
}

fn diagram_view(s: &State, source: &str, width: f32) -> El {
    let room = width - 2.0 * SIDE;
    let it = match drawn(source, room) {
        Ok(it) => it,
        Err(why) => return ui::scroller("document/diagram").h_full().child(col().w_full().padding(SIDE).child(undrawn(&why, source))),
    };
    let fit = fits(room, it.size[0]);
    let by = s.task.document.zoom.unwrap_or(fit);
    let (picture, wide, _) = sized(it, by);
    let step = move |key: &str, name: &'static str, glyph, out: bool| {
        let next = if out { ZOOMS.iter().rev().find(|z| **z < by - 0.01) } else { ZOOMS.iter().find(|z| **z > by + 0.01) };
        let next = next.copied();
        ui::icon_button(key, name, glyph, 26.0).disabled(next.is_none()).on_press(move |s: &mut State| {
            if next.is_some() {
                s.task.document.zoom = next;
            }
        })
    };
    let now = s.task.document.zoom.map_or_else(|| "Fit".into(), |z| format!("{}%", (z * 100.0).round()));
    let fit = ui::tap("document/fit", "Fit to the width")
        .center()
        .w(44.0)
        .h(26.0)
        .radius(6.0)
        .hover(theme::hover())
        .help("Fit to the width")
        .child(text(now).font(type_::FAINT).color(theme::muted()))
        .on_press(|s: &mut State| s.task.document.zoom = None);
    let tools = row()
        .key("document/zoom")
        .pin(None, None, Some(16.0), Some(12.0))
        .items_center()
        .padding(2.0)
        .radius(8.0)
        .fill(theme::panel())
        .border(1.0, theme::line_strong())
        .child(step("document/zoom-out", "Zoom out", &icons::ZOOM_OUT, true))
        .child(fit)
        .child(step("document/zoom-in", "Zoom in", &icons::ZOOM_IN, false));
    let canvas = col().w((wide + 2.0 * SIDE).max(width)).items_center().padding(SIDE).child(picture);
    let page = col().key("document/diagram").w_full().h_full().scroll_xy().child(canvas);
    el().w_full().h_full().child(page).child(tools)
}

/// Under the document: whether its agent works, what it said last, and the way to the whole thread.
fn strip(s: &State, t: &TaskRef, task: &Task, width: f32) -> El {
    let reply = s.threads.get(t).filter(|_| !task.running).and_then(|v: &std::sync::Arc<ThreadView>| last_reply(&v.items));
    let open = s.task.document.reply && reply.is_some();
    let going = task.running.then(|| {
        let what = if task.agent_wait.is_some() { "Waiting…" } else { "Working…" };
        row().key("going").items_center().gap(6.0).child(ui::spinner(11.0, theme::sky())).child(text(what).font(type_::SMALL).color(theme::sky()))
    });
    let link = |key: &str, name: &str, help: &str, glyph| {
        let ink = theme::muted();
        ui::tap(key, name)
            .gap(4.0)
            .h(24.0)
            .px(6.0)
            .radius(6.0)
            .hover(theme::hover())
            .help(help.to_owned())
            .child(ui::icon(glyph, 12.0, ink))
            .child(text(name.to_owned()).font(type_::SMALL).color(ink))
    };
    let inner = width.min(TEXT) - 2.0 * SIDE;
    let words = reply.as_ref().filter(|_| open).map(|said| {
        let said = markdown::view(said, inner - 24.0, false);
        ui::scroller("document/reply").w(inner).max_h(280.0).padding(12.0).radius(10.0).fill(theme::panel()).border(1.0, theme::line()).child(said)
    });
    let summary = reply.is_some().then(|| {
        let help = if open { "Hide the agent's last reply" } else { "Show the agent's last reply" };
        let glyph = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_UP };
        link("document/summary", "Summary", help, glyph).expanded(open).on_press(|s: &mut State| s.task.document.reply = !s.task.document.reply)
    });
    let thread = link("document/thread", "Thread", "The whole conversation with its agent", &icons::MESSAGES_SQUARE);
    let thread = thread.on_press(|s: &mut State| s.task.tab = Some(Tab::Thread));
    let line = row().w(inner).items_center().gap(4.0).children(going).child(spacer().key("space")).children(summary).child(thread);
    col().key("document/strip").w_full().items_center().gap(4.0).pt(6.0).children(words).child(line)
}

/// The blocks of a page, `at` being the one's name that they are in.
pub fn blocks(s: &State, all: &[Block], at: &str, width: f32) -> Vec<El> {
    all.iter().enumerate().map(|(i, it)| block(s, it, &format!("{at}/{i}"), width).key(format!("block/{i}"))).collect()
}

fn block(s: &State, it: &Block, at: &str, width: f32) -> El {
    let inside = |all: &[Block], width: f32| blocks(s, all, at, width);
    let strong = |said: &str, ink| text(said.to_owned()).font(TextStyle::new(14.0, 600.0).lh(20.0)).color(ink).w_full().wrap().selectable(true);
    match it {
        Block::Markdown(said) => markdown::view(said, width, false),
        Block::Diagram(source) => {
            let card = col().w_full().padding(16.0).radius(10.0).fill(theme::panel()).border(1.0, theme::line());
            let room = width - 34.0;
            match drawn(source, room) {
                Ok(it) => {
                    let by = fits(room, it.size[0]);
                    card.items_center().child(sized(it, by).0)
                }
                Err(why) => card.child(undrawn(&why, source)),
            }
        }
        Block::Callout { tone, title, inside: all } => {
            let ink = tone_ink(*tone);
            let words = col().w(0.0).grow(1.0).px(14.0).py(12.0).gap(4.0).children(title.as_deref().map(|t| strong(t, ink)));
            let bar = el().w(4.0).h_full().fill(ink);
            row().w_full().radius(6.0).clip_rounded(6.0).fill(ink.alpha(0.1)).child(bar).child(words.children(inside(all, width - 32.0)))
        }
        Block::Card { chosen, inside: all } => {
            let mark = chosen.map(|chosen| {
                let (said, ink) = if chosen { ("Chosen", theme::green()) } else { ("Not chosen", theme::muted()) };
                row().key("mark").child(ui::tag(said, ink, ink.alpha(0.12)))
            });
            let line = if *chosen == Some(true) { theme::green().alpha(0.6) } else { theme::line() };
            col().w_full().padding(14.0).gap(8.0).radius(10.0).fill(theme::panel()).border(1.0, line).children(mark).children(inside(all, width - 30.0))
        }
        Block::Columns(all) => {
            let beside = ((width / CARD) as usize).clamp(1, 3).min(all.len().max(1));
            let each = (width - 12.0 * (beside - 1) as f32) / beside as f32;
            let one =
                |(i, column): (usize, &Vec<Block>)| col().key(format!("column/{i}")).w(each).gap(8.0).children(blocks(s, column, &format!("{at}/{i}"), each));
            let mut cells = all.iter().enumerate().map(one);
            let rows = (0..all.len().div_ceil(beside)).map(|r| row().key(format!("row/{r}")).w_full().gap(12.0).children(cells.by_ref().take(beside)));
            col().w_full().gap(12.0).children(rows.collect::<Vec<_>>())
        }
        Block::Steps(steps) => {
            let one = |(i, step): (usize, &html::Step)| {
                let number = text(format!("{}.", i + 1)).font(TextStyle::new(14.0, 600.0).lh(22.4)).color(theme::heading()).w(28.0);
                let size = step.size.as_deref().filter(|s| !s.is_empty()).map(|size| ui::tag(size, theme::muted(), theme::raised()));
                let room = width - 28.0 - if size.is_some() { 48.0 } else { 0.0 };
                let words = col().w(0.0).grow(1.0).gap(4.0).children(blocks(s, &step.inside, &format!("{at}/{i}"), room));
                row().key(format!("step/{i}")).w_full().child(number).child(words).children(size)
            };
            col().w_full().gap(10.0).children(steps.iter().enumerate().map(one))
        }
        Block::Fold { title, open, inside: all } => {
            let shown = *open != s.task.toggled.contains(at);
            let to = at.to_owned();
            let glyph = if shown { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
            let head = ui::tap(at, title.clone())
                .expanded(shown)
                .w_full()
                .gap(8.0)
                .px(14.0)
                .py(9.0)
                .hover(theme::hover())
                .child(ui::icon(glyph, 13.0, theme::muted()))
                .child(text(title.clone()).font(TextStyle::new(14.0, 600.0).lh(20.0)).color(theme::heading()).w(0.0).grow(1.0).wrap())
                .on_press(move |s: &mut State| s.task.toggle(&to));
            let body = shown.then(|| col().key("inside").w_full().px(16.0).pb(14.0).gap(8.0).children(inside(all, width - 34.0)));
            col().w_full().radius(10.0).clip_rounded(10.0).fill(theme::panel()).border(1.0, theme::line()).child(row().w_full().child(head)).children(body)
        }
        Block::Question { asked, options, many, inside: all } => {
            let one = |(i, c): (usize, &Choice)| {
                let round = if *many { 4.0 } else { 7.5 };
                let mark = el().size(15.0, 15.0).radius(round).border(1.0, theme::line_strong());
                let mark = if c.picked { mark.fill(theme::accent()) } else { mark };
                let said = text(c.text.clone()).font(type_::MESSAGE).color(theme::fg()).w(0.0).grow(1.0).wrap().selectable(true);
                row().key(format!("choice/{i}")).w_full().gap(8.0).child(col().pt(4.0).child(mark)).child(said)
            };
            col()
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(10.0)
                .fill(theme::panel())
                .border(1.0, theme::accent().alpha(0.4))
                .children((!asked.is_empty()).then(|| strong(asked, theme::heading())))
                .children(inside(all, width - 30.0))
                .children(options.iter().enumerate().map(one))
        }
    }
}

fn tone_ink(tone: Tone) -> Color {
    match tone {
        Tone::Accent => theme::accent(),
        Tone::Good => theme::green(),
        Tone::Warn => theme::amber(),
        Tone::Bad => theme::red(),
        Tone::Info => theme::sky(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_saved_as_a_page_of_its_own() {
        let doc = |content: &str| Document { content: Some(content.into()), ..Document::default() };
        let plan = file_of(&doc("<ia-lede>Hi</ia-lede><ia-diagram><pre>flowchart LR\n A --&gt; B</pre></ia-diagram>"), Label::Plan);
        assert!(plan.starts_with("<!doctype html>") && plan.contains("ia-callout") && plan.contains("<ia-lede>Hi"));
        assert!(plan.contains("<ia-diagram><svg") && !plan.contains("<pre>flowchart"), "its diagrams are drawn");
        for (whole, label) in [("<!DOCTYPE html><p>x", Label::Plan), ("<p>x", Label::Artifact), ("pie", Label::Diagram)] {
            assert_eq!(file_of(&doc(whole), label), whole);
        }
    }
}
