//! A subject's guide: its pages, and what was asked of them where it was asked
//! (apps/web/src/components/learning/guide/{GuideView.tsx,anchors.ts}).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::learning::Subject;
use huntaway_client::logic::learning::editors::Editor;
use huntaway_client::logic::learning::guide::{
    Anchor, Block, Comment, Guide, Page as Lesson, Shown, before_of, block_of, blocks, brief, definitions, find, quote_of,
};
use rune::tok::TextStyle;
use rune::{Align, Color, Cx, El, Key, KeyEvent, SelectionChange, Side, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::markdown::Rendered;
use serde_json::json;

use super::editor;
use crate::page::Page;
use crate::reads::Got;
use crate::settings;
use crate::state::State;
use crate::task::{self, Tab};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons, markdown};

const LIST: f32 = 240.0;
/// Below this the list of pages is a menu.
const NARROW: f32 = 760.0;
const WIDEST: f32 = 816.0;
const ASK: &str = "lesson/ask";
const ASK_FIELD: &str = "lesson/ask/said";

/// A block of a page, as it is drawn.
enum Part {
    /// Its Markdown, and the text it shows, in pieces.
    Said {
        source: String,
        texts: Vec<String>,
    },
    Editor(Result<Editor, String>),
    Answer(String),
    Diagram(String),
}

struct Parsed {
    parts: Vec<Part>,
    shown: Vec<Shown>,
}

/// The page that was read last, of which answer, and which of its pages.
type Kept = RefCell<Option<(Rc<Guide>, usize, Rc<Parsed>)>>;

/// Text of a block that can be asked about.
struct Pick {
    page: String,
    block: usize,
    quote: String,
    before: String,
}

struct Draft {
    page: String,
    /// The block it is under; at the end of the page without one.
    block: Option<usize>,
    quote: String,
    anchor: Anchor,
    edit: TextEdit,
}

#[derive(Default)]
pub struct Ui {
    parsed: Kept,
    pick: Option<Pick>,
    draft: Option<Draft>,
    /// The question that the pointer is on.
    active: Option<String>,
    /// The resolved ones that were unfolded.
    unfolded: HashSet<String>,
    replies: HashMap<String, TextEdit>,
}

impl Ui {
    /// Has something of the page `views` asked about, for a scene.
    pub fn written(&mut self, block: Option<usize>, quote: &str, edit: TextEdit) {
        self.draft = Some(Draft { page: "views".into(), block, quote: quote.to_owned(), anchor: Anchor::default(), edit });
    }
}

impl Parsed {
    fn of(page: &str) -> Self {
        let links = definitions(page);
        let parts: Vec<Part> = blocks(page)
            .into_iter()
            .map(|b| match b {
                Block::Text(said) => {
                    let source = if links.is_empty() { said.to_owned() } else { format!("{said}\n{links}") };
                    let texts = Rendered::new(&source).texts().map(str::to_owned).collect();
                    Part::Said { source, texts }
                }
                Block::Editor(meta) => Part::Editor(Editor::parse(meta)),
                Block::Answer(said) => Part::Answer(said),
                Block::Diagram(source) => Part::Diagram(source.to_owned()),
            })
            .collect();
        let shown = parts.iter().map(|p| match p {
            Part::Said { texts, .. } => Shown { text: texts.join("\n"), file: None },
            Part::Editor(spec) => Shown { text: String::new(), file: spec.as_ref().ok().map(|e| e.file.clone()) },
            Part::Answer(_) | Part::Diagram(_) => Shown::default(),
        });
        Self { shown: shown.collect(), parts }
    }
}

fn parsed(s: &State, guide: &Rc<Guide>, page: usize) -> Rc<Parsed> {
    let mut kept = s.learn.guide.parsed.borrow_mut();
    if let Some((_, _, had)) = kept.as_ref().filter(|(of, at, _)| Rc::ptr_eq(of, guide) && *at == page) {
        return had.clone();
    }
    let made = Rc::new(Parsed::of(&guide.pages[page].content));
    *kept = Some((guide.clone(), page, made.clone()));
    made
}

/// Where in a block's Markdown a passage of it is.
fn sources(source: &str, texts: &[String], quote: &str, before: &str) -> Vec<Range<usize>> {
    let Some(at) = find(&texts.join("\n"), quote, before) else { return Vec::new() };
    let rendered = Rendered::new(source);
    let mut from = 0;
    let mut all = Vec::new();
    for (i, said) in texts.iter().enumerate() {
        let (start, end) = (at.start.max(from), at.end.min(from + said.len()));
        if start < end {
            all.extend(rendered.source_ranges(source, i, start - from..end - from));
        }
        from += said.len() + 1;
    }
    all
}

/// Whether the page of the window is one of a guide, unless a tab of its thread was picked.
pub fn is_open(s: &State) -> bool {
    matches!(&s.page, Page::Subject { guide: Some(_), .. })
}

/// Shows the guide in place of another tab of its thread: the page that was read last.
pub fn show(s: &mut State) {
    if let Page::Subject { guide, .. } = &mut s.page {
        guide.get_or_insert_default();
        s.task.tab = None;
        s.keep_place();
    }
}

fn to_page(s: &mut State, path: &str) {
    if let Page::Subject { whose, host, id, .. } = s.page.clone() {
        super::visit(s, &whose, &host, &id, Some(path.to_owned()));
    }
}

/// The page of a guide that is on screen.
pub struct Showing {
    /// The subject, by its host and id.
    pub of: (String, String),
    pub page: String,
    /// Its editors, by which block each is.
    pub editors: Vec<(usize, Editor)>,
}

fn guide_of(s: &State, host: &str, id: &str) -> Got<Guide> {
    s.read_as(host, "learning.guide", json!({ "id": id }), None)
}

pub fn showing(s: &State) -> Option<Showing> {
    let Page::Subject { host, id, guide: Some(path), .. } = &s.page else { return None };
    if let Some(open) = &s.open
        && task::shown(s, s.task(open)?) != Tab::Guide
    {
        return None;
    }
    let got = guide_of(s, host, id);
    let guide = got.is()?;
    let at = guide.at(path)?;
    let parsed = parsed(s, guide, at);
    let editors = parsed.parts.iter().enumerate().filter_map(|(i, p)| match p {
        Part::Editor(Ok(spec)) => Some((i, spec.clone())),
        _ => None,
    });
    Some(Showing { of: (host.clone(), id.clone()), page: guide.pages[at].path.clone(), editors: editors.collect() })
}

/// Begins a question about the page that is shown.
pub fn begin(s: &mut State, block: Option<usize>, quote: String, anchor: Anchor, said: &str, tx: &mut Tx) {
    let Some(Showing { page, .. }) = showing(s) else { return };
    s.settings.acts.remove(ASK);
    (s.learn.guide.pick, s.learn.guide.draft) = (None, Some(Draft { page, block, quote, anchor, edit: TextEdit::new(said) }));
    tx.clear_text_selection();
    tx.focus_when_shown(ASK_FIELD, true);
}

fn ask(s: &mut State) {
    let Page::Subject { host, id, .. } = s.page.clone() else { return };
    let Some(d) = s.learn.guide.draft.as_ref().filter(|d| !d.edit.text.trim().is_empty()) else { return };
    let question = json!({ "page": d.page, "quote": d.quote, "anchor": d.anchor.payload(), "text": d.edit.text });
    settings::act(s, ASK, &host, "learning.ask", json!({ "id": id, "question": question }), |s, answer, _| {
        if answer.is_some() {
            s.learn.guide.draft = None;
            s.reread(&["learning.guide"]);
        }
    });
}

fn act_of(comment: &str) -> String {
    format!("lesson/asked/{comment}")
}

/// Does something with a question that was asked.
fn act(s: &mut State, comment: &str, method: &'static str, payload: serde_json::Value, then: impl FnOnce(&mut State) + 'static) {
    let Page::Subject { host, .. } = s.page.clone() else { return };
    settings::act(s, act_of(comment), &host, method, payload, |s, answer, _| {
        if answer.is_some() {
            then(s);
            s.reread(&["learning.guide"]);
        }
    });
}

fn reply(s: &mut State, comment: &str) {
    let Some(said) = s.learn.guide.replies.get(comment).map(|e| e.text.clone()).filter(|t| !t.trim().is_empty()) else { return };
    let id = comment.to_owned();
    act(s, comment, "learning.reply", json!({ "id": comment, "text": said }), move |s| {
        s.learn.guide.replies.remove(&id);
    });
}

pub fn view(s: &State, host: &str, subject: &Subject, path: &str, width: f32, cx: &mut Cx<State>) -> El {
    let got = guide_of(s, host, &subject.id);
    let alone = |body: Vec<El>| {
        let body = col().w((width - 48.0).min(560.0)).py(32.0).gap(12.0).children(body);
        ui::scroller("lesson/none").w(width).h_full().items_center().child(body)
    };
    let guide = match &got {
        Got::Asking => return alone(vec![settings::faint("Loading the guide…")]),
        Got::Refused(why) => return alone(vec![ui::error_text(why)]),
        Got::Is(guide) => guide,
    };
    let Some(at) = guide.at(path) else { return alone(none_yet(subject)) };
    let narrow = width < NARROW;
    let list = (!narrow).then(|| pages(guide, subject, at));
    let room = if narrow { width } else { width - LIST - 1.0 };
    let page = &guide.pages[at];
    let wide = (room - if narrow { 24.0 } else { 64.0 }).min(WIDEST);
    let picker = (narrow && guide.pages.len() > 1).then(|| {
        let lines = guide.pages.iter().enumerate().map(|(i, p)| (p.path.clone(), format!("{}. {}", i + 1, p.title))).collect();
        form::select("lesson/pages", "The guide's pages", lines, &page.path, to_page).w_full()
    });
    let body = col()
        .key("page")
        .w(wide)
        .py(if narrow { 16.0 } else { 32.0 })
        .gap(16.0)
        .children(picker)
        .child(article(s, guide, at, subject.task_id.is_some(), wide, cx))
        .child(around(guide, at));
    let body = ui::scroller(format!("lesson/page/{}", page.path)).w(room).h_full().items_center().child(body);
    row().key("lesson").w(width).h_full().children(list).child(body)
}

fn docs(subject: &Subject, slug: &str, said: String) -> El {
    let page = Page::Plugin { id: "docs".into(), path: format!("{}/d/{slug}", subject.profile_id) };
    ui::tap("lesson/docs", said.clone())
        .role("link")
        .gap(6.0)
        .hover_brightness(1.3)
        .help("The Docs document this subject refers to")
        .child(ui::icon(&icons::BOOK_OPEN, 12.0, theme::accent()))
        .child(text(said).font(type_::SMALL).color(theme::accent()).shrink().truncate())
        .on_press(move |s: &mut State| s.visit(page.clone()))
}

fn none_yet(subject: &Subject) -> Vec<El> {
    let title = text("No guide yet").role("heading").font(TextStyle::new(15.0, 600.0)).color(theme::fg());
    let about = "The subject's agent writes it first: it proposes an outline and objectives in the thread, you correct them, and it publishes the guide here. It's read on this tab, with the code it explains in editors you can explore and change, and you can ask about anything in it.";
    let docs = subject
        .guide
        .as_ref()
        .filter(|g| !g.is_empty())
        .map(|slug| row().items_center().gap(6.0).child(note("It refers to a Docs document:")).child(docs(subject, slug, slug.clone())));
    let head = row().items_center().gap(8.0).child(ui::icon(&icons::BOOK_OPEN, 16.0, theme::fg())).child(title);
    [head, ui::prose(about)].into_iter().chain(docs).collect()
}

fn pages(guide: &Guide, subject: &Subject, at: usize) -> El {
    let one = |(i, p): (usize, &Lesson)| {
        let (on, path) = (i == at, p.path.clone());
        let number = text((i + 1).to_string()).font(TextStyle::new(11.0, 400.0).lh(18.0).mono()).color(theme::faint()).w(18.0).align(Align::End);
        let name =
            text(p.title.clone()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).wrap();
        let waits = guide.waits(&p.path).then(|| ui::dot(6.0, theme::accent()).mt(6.0).key("waits").role("img").label("A question here waits for its answer"));
        ui::tap(format!("lesson/to/{}", p.path), p.title.clone())
            .a11y_selected(on)
            .w_full()
            .items_start()
            .px(8.0)
            .py(6.0)
            .gap(8.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(number)
            .child(name)
            .children(waits.map(|dot| dot.help("A question here waits for its answer")))
            .on_press(move |s: &mut State| to_page(s, &path))
    };
    let docs = subject.guide.as_ref().filter(|g| !g.is_empty()).map(|slug| docs(subject, slug, format!("Docs: {slug}")).mt(12.0).px(8.0));
    let list = ui::scroller("lesson/list")
        .role("navigation")
        .label("The guide's pages")
        .w(LIST)
        .h_full()
        .padding(12.0)
        .gap(2.0)
        .fill(theme::panel())
        .child(ui::group("Guide"))
        .children(guide.pages.iter().enumerate().map(one))
        .children(docs);
    row().key("lesson/pages").h_full().child(list).child(el().w(1.0).h_full().fill(theme::line()))
}

/// The pages before and after.
fn around(guide: &Guide, at: usize) -> El {
    let to = |i: usize, next: bool| {
        let page = guide.pages.get(i)?;
        let path = page.path.clone();
        let name = text(page.title.clone()).font(TextStyle::new(12.5, 400.0)).color(theme::muted()).shrink().truncate();
        let mark = ui::icon(if next { &icons::ARROW_RIGHT } else { &icons::ARROW_LEFT }, 14.0, theme::muted());
        let (first, last) = if next { (name, mark) } else { (mark, name) };
        let tap = ui::tap(if next { "lesson/next" } else { "lesson/previous" }, page.title.clone()).w(0.0).grow(1.0).px(12.0).py(10.0).gap(8.0);
        let tap = if next { tap.justify_end() } else { tap };
        let tap = tap.radius(8.0).border(1.0, theme::line()).hover(theme::hover()).child(first).child(last);
        Some(tap.on_press(move |s: &mut State| to_page(s, &path)))
    };
    row().key("around").w_full().gap(12.0).children(at.checked_sub(1).and_then(|i| to(i, false))).children(to(at + 1, true))
}

fn article(s: &State, guide: &Rc<Guide>, at: usize, can_ask: bool, width: f32, cx: &mut Cx<State>) -> El {
    let page = &guide.pages[at];
    let of = parsed(s, guide, at);
    let own = &s.learn.guide;
    let comments = guide.asked(at);
    let mut placed: Vec<Vec<&Comment>> = of.parts.iter().map(|_| Vec::new()).collect();
    let mut rest = Vec::new();
    for c in comments {
        match block_of(&of.shown, &c.quote, &c.anchor) {
            Some(i) => placed[i].push(c),
            None => rest.push(c),
        }
    }
    let draft = own.draft.as_ref().filter(|d| d.page == page.path);
    // A block that isn't there any more leaves its question at the end.
    let under = |block: Option<usize>| draft.filter(|d| d.block.filter(|b| *b < of.parts.len()) == block).map(|d| ask_box(s, d));
    let mut all = Vec::new();
    for (i, part) in of.parts.iter().enumerate() {
        let block = match part {
            Part::Said { source, texts } => {
                let marks = placed[i].iter().filter(|c| !c.resolved && c.anchor.file.is_none()).flat_map(|c| {
                    let on = own.active.as_ref() == Some(&c.id);
                    let ranges = sources(source, texts, &c.quote, c.anchor.before.as_deref().unwrap_or_default());
                    ranges.into_iter().map(move |r| (r, on))
                });
                markdown::lesson(source, width, marks.collect())
            }
            Part::Editor(Ok(spec)) => editor::view(s, &page.path, i, spec, width, can_ask),
            Part::Editor(Err(why)) => settings::warning(format!("This editor can't be shown: {why}")).my(4.0),
            Part::Answer(said) => answer(s, &format!("lesson/answer/{}/{i}", page.path), said, width),
            Part::Diagram(source) => markdown::lesson(source, width, Vec::new()),
        };
        all.push(col().key(format!("block/{i}")).w_full().child(block));
        let asked: Vec<El> = placed[i].iter().map(|c| thread(s, c, can_ask, width)).chain(under(Some(i))).collect();
        if !asked.is_empty() {
            all.push(col().key(format!("asked/{i}")).w_full().gap(8.0).children(asked));
        }
    }
    let title = (!rest.is_empty()).then(|| ui::group("Asked on this page"));
    let rest: Vec<El> = title.into_iter().chain(rest.into_iter().map(|c| thread(s, c, can_ask, width))).chain(under(None)).collect();
    if !rest.is_empty() {
        all.push(col().key("asked/rest").w_full().gap(8.0).pt(16.0).children(rest));
    }
    let whole = if can_ask {
        let button =
            ui::button("lesson/ask-page", "Ask about this page", Kind::Ghost, Look { icon: Some(&icons::MESSAGE_CIRCLE_QUESTION_MARK), ..Look::default() });
        let button = button.on_press(|s: &mut State, tx: &mut Tx| begin(s, None, String::new(), Anchor::default(), "", tx));
        vec![button, note("Or select some of its text to ask about that.")]
    } else {
        vec![note("Its thread was deleted, so there is no agent to ask.")]
    };
    let written = text(format!("Written {}", time_ago(&page.updated_at, s.now))).font(type_::FAINT).color(theme::faint());
    let foot = row().w_full().items_center().gap(12.0).pt(12.0).children(whole).child(spacer().key("space")).child(written);
    let path = page.path.clone();
    let words = col().key("lesson/said").role("article").label(page.title.clone()).w(width).gap(10.0).children(all);
    let words = if can_ask { words.on_selection_change(move |s: &mut State, c: &SelectionChange, _: &mut Tx| picked(s, &path, c)) } else { words };
    let float = own.pick.as_ref().filter(|p| p.page == page.path && can_ask).and_then(|_| ask_this(cx));
    col().w(width).child(words).child(ui::line().key("end").mt(24.0)).child(foot.key("foot")).children(float)
}

/// Notes what was selected, once it is.
fn picked(s: &mut State, page: &str, change: &SelectionChange) {
    s.learn.guide.pick = None;
    let Some(of) = change.selection().filter(|_| !change.dragging()) else { return };
    // How Rune writes a key with a "/" in a path.
    let of_text = |t: &rune::SelectedText| t.path().split('/').find_map(|p| p.strip_prefix("#!block%2F")?.parse::<usize>().ok());
    let mut texts = of.texts().iter().filter(|t| t.is_selected());
    let Some((first, at)) = texts.by_ref().find_map(|t| Some((t, of_text(t)?))) else { return };
    let more = texts.take_while(|t| of_text(t) == Some(at));
    let quote = std::iter::once(first).chain(more).map(rune::SelectedText::text).collect::<Vec<_>>().join("\n");
    let quote = quote_of(&quote);
    if quote.is_empty() {
        return;
    }
    // The selection has only what is selected: what stands before it is in the block.
    let own = &mut s.learn.guide;
    let whole = own.parsed.get_mut().as_ref().and_then(|(_, _, parsed)| match parsed.parts.get(at)? {
        Part::Said { texts, .. } => texts.iter().find(|t| t.len() == first.len() && t.get(first.range()).is_some_and(|said| said == first.content)),
        _ => None,
    });
    let before = whole.map(|t| before_of(&t[..first.range().start])).unwrap_or_default();
    own.pick = Some(Pick { page: page.to_owned(), block: at, quote, before });
}

/// The button that asks about what is selected, at its end.
fn ask_this(cx: &Cx<State>) -> Option<El> {
    let at = cx.selection_rects().into_iter().last()?;
    let button = ui::tap("lesson/ask-this", "Ask about this")
        .keeps_text_selection()
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .radius(6.0)
        .fill(theme::raised())
        .border(1.0, theme::accent().alpha(0.5))
        .shadow(4.0, 14.0, Color::BLACK.alpha(0.35))
        .hover_brightness(1.15)
        .child(ui::icon(&icons::MESSAGE_CIRCLE_QUESTION_MARK, 13.0, theme::accent()))
        .child(text("Ask about this").font(type_::BUTTON).color(theme::fg()))
        .on_press(|s: &mut State, tx: &mut Tx| {
            if let Some(p) = s.learn.guide.pick.take() {
                begin(s, Some(p.block), p.quote, Anchor { before: Some(p.before), ..Anchor::default() }, "", tx);
            }
        });
    Some(button.anchored_rect(at, Side::Bottom, Align::End, 6.0))
}

fn answer(s: &State, key: &str, said: &str, width: f32) -> El {
    let open = s.learn.open.contains(key);
    let (title, turned) = (if open { "The answer" } else { "Show the answer" }, key.to_owned());
    let head = ui::tap(format!("{key}/turn"), title)
        .expanded(open)
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .hover_brightness(1.3)
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::muted()))
        .child(text(title).font(type_::BODY).color(theme::muted()))
        .on_press(move |s: &mut State| s.learn.turn(&turned));
    let body = open.then(|| col().key("said").w_full().px(12.0).py(10.0).child(markdown::lesson(said, width - 26.0, Vec::new())));
    let line = open.then(|| ui::line().key("line"));
    col().w_full().my(6.0).radius(8.0).border(1.0, theme::line()).fill(theme::panel()).child(head).children(line).children(body)
}

fn note(said: &str) -> El {
    text(said.to_owned()).font(type_::SMALL).color(theme::faint())
}

/// The passage that a question is about.
fn quoted(quote: &str, anchor: &Anchor) -> Option<El> {
    let at = anchor.said();
    if quote.is_empty() && at.is_none() {
        return None;
    }
    let style = TextStyle::new(12.0, 400.0).lh(17.0);
    let code = at.is_some();
    let at = at.map(|said| text(said).font(TextStyle::new(11.0, 400.0).mono()).color(theme::faint()).w_full().wrap());
    let said = (!quote.is_empty()).then(|| text(brief(quote, 140)).font(if code { style.mono() } else { style }).color(theme::muted()).w_full().wrap());
    let words = col().w(0.0).grow(1.0).gap(2.0).children(at).children(said);
    Some(row().key("quote").w_full().items_stretch().gap(8.0).child(el().w(2.0).fill(theme::accent().alpha(0.5))).child(words))
}

/// A field to write in, and what it does: Ctrl+Enter sends it, Escape leaves it.
struct Box_<'a> {
    key: String,
    act: String,
    hint: &'a str,
    does: &'a str,
    edit: &'a TextEdit,
    of: form::At<TextEdit>,
    send: Rc<dyn Fn(&mut State)>,
    leave: Rc<dyn Fn(&mut State)>,
}

impl Box_<'_> {
    fn view(self, s: &State) -> El {
        let (of, send, leave) = (self.of, self.send.clone(), self.leave.clone());
        let ready = !self.edit.text.trim().is_empty();
        let field = ui::input(format!("{}/said", self.key), self.hint, self.hint, self.edit).min_h(72.0).on_edit_opt(move |s: &mut State| of(s));
        let field = field.on_input_key(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
            match k.key {
                Key::Enter if k.mods.cmd => send(s),
                Key::Escape => leave(s),
                _ => return false,
            }
            true
        });
        let look = Look { icon: None, busy: settings::busy(s, &self.act), disabled: !ready };
        let (send, leave) = (self.send, self.leave);
        let foot = row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(ui::button(format!("{}/go", self.key), self.does, Kind::Primary, look).on_press(move |s: &mut State| send(s)))
            .child(ui::button(format!("{}/cancel", self.key), "Cancel", Kind::Ghost, Look::default()).on_press(move |s: &mut State| leave(s)))
            .child(spacer().key("space"))
            .child(text("Ctrl+Enter").font(type_::FAINT).color(theme::faint()));
        col().key("box").w_full().gap(8.0).child(field).child(foot)
    }
}

fn card(edge: Color) -> El {
    col().w_full().padding(12.0).gap(8.0).radius(8.0).border(1.0, edge).fill(theme::panel())
}

fn ask_box(s: &State, d: &Draft) -> El {
    let title = row()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::MESSAGE_CIRCLE_QUESTION_MARK, 13.0, theme::accent()))
        .child(text("Ask about this").font(type_::BUTTON).color(theme::fg()));
    let field = Box_ {
        key: ASK.to_owned(),
        act: ASK.to_owned(),
        hint: "What do you want explained? The subject's agent answers here.",
        does: "Ask",
        edit: &d.edit,
        of: Rc::new(|s| s.learn.guide.draft.as_mut().map(|d| &mut d.edit)),
        send: Rc::new(ask),
        leave: Rc::new(|s| s.learn.guide.draft = None),
    };
    card(theme::accent().alpha(0.4)).key("ask").child(title).children(quoted(&d.quote, &d.anchor)).child(field.view(s)).children(settings::refused(s, ASK))
}

fn number(c: &Comment, ink: Color) -> El {
    text(format!("C{}", c.number)).font(TextStyle::new(11.5, 400.0).mono()).color(ink)
}

/// A question and what was answered.
fn thread(s: &State, c: &Comment, can_ask: bool, width: f32) -> El {
    let own = &s.learn.guide;
    let key = act_of(&c.id);
    if c.resolved && !own.unfolded.contains(&c.id) {
        let id = c.id.clone();
        let said = brief(c.messages.first().map_or("", |m| &m.text), 100);
        return ui::tap(format!("{key}/unfold"), format!("Question C{}, resolved", c.number))
            .w_full()
            .px(8.0)
            .py(4.0)
            .gap(6.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(ui::icon(&icons::CHEVRON_RIGHT, 12.0, theme::faint()))
            .child(ui::icon(&icons::CHECK, 12.0, theme::green()))
            .child(number(c, theme::faint()))
            .child(text(said).font(type_::SMALL).color(theme::faint()).shrink().truncate())
            .on_press(move |s: &mut State| {
                s.learn.guide.unfolded.insert(id.clone());
            });
    }
    let waits = c.awaits_answer();
    let (state, ink) = match () {
        () if c.resolved => ("· resolved", theme::green()),
        () if waits => ("· waiting for the answer", theme::faint()),
        () => ("· answered", theme::faint()),
    };
    let (id, to) = (c.id.clone(), !c.resolved);
    let label = if c.resolved { "Open it again" } else { "Resolve: fold it away" };
    let resolve = ui::icon_button(format!("{key}/resolve"), label, if c.resolved { &icons::ROTATE_CCW } else { &icons::CHECK }, 24.0);
    let resolve = resolve.on_press(move |s: &mut State| {
        let of = id.clone();
        act(s, &id, "learning.resolve", json!({ "id": id, "resolved": to }), move |s| {
            s.learn.guide.unfolded.remove(&of);
        });
    });
    let id = c.id.clone();
    let remove = ui::icon_button(format!("{key}/remove"), "Delete the question", &icons::TRASH_2, 24.0)
        .on_press(move |s: &mut State| act(s, &id, "learning.removeComment", json!({ "id": id }), |_| {}));
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::MESSAGE_CIRCLE_QUESTION_MARK, 13.0, theme::accent()))
        .child(number(c, theme::muted()))
        .child(text(state).font(type_::FAINT).color(ink))
        .child(spacer().key("space"))
        .child(resolve)
        .child(remove);
    let messages = c.messages.iter().enumerate().map(|(i, m)| {
        if m.by == "user" {
            return text(m.text.clone()).key(format!("message/{i}")).font(type_::BODY).color(theme::fg()).w_full().wrap().selectable(true);
        }
        let when = text(format!("Answered {}", time_ago(&m.at, s.now))).font(type_::FAINT).color(theme::faint());
        let said = col().w(0.0).grow(1.0).gap(4.0).child(markdown::view(&m.text, width - 70.0, false)).child(when);
        let mark = row().h(20.0).items_center().child(ui::icon(&icons::CORNER_DOWN_RIGHT, 13.0, theme::accent()));
        row().key(format!("message/{i}")).w_full().items_start().gap(8.0).px(10.0).py(8.0).radius(6.0).fill(theme::hover()).child(mark).child(said)
    });
    let going = waits.then(|| {
        let said = text("The subject's agent is answering…").font(type_::SMALL).color(theme::muted());
        row().key("going").items_center().gap(6.0).child(ui::spinner(12.0, theme::muted())).child(said)
    });
    let more = can_ask.then(|| match own.replies.get(&c.id) {
        Some(edit) => {
            let (of, sends, leaves) = (c.id.clone(), c.id.clone(), c.id.clone());
            let field = Box_ {
                key: format!("{key}/reply"),
                act: key.clone(),
                hint: "Say more, or ask again",
                does: "Reply",
                edit,
                of: Rc::new(move |s| s.learn.guide.replies.get_mut(&of)),
                send: Rc::new(move |s| reply(s, &sends)),
                leave: Rc::new(move |s| {
                    s.learn.guide.replies.remove(&leaves);
                }),
            };
            field.view(s)
        }
        None => {
            let (id, field) = (c.id.clone(), format!("{key}/reply/said"));
            let said = text("Reply…").font(type_::SMALL).color(theme::faint());
            row().key("more").child(ui::tap(format!("{key}/more"), "Reply…").hover_brightness(1.4).child(said).on_press(move |s: &mut State, tx: &mut Tx| {
                s.learn.guide.replies.insert(id.clone(), TextEdit::default());
                tx.focus_when_shown(field.clone(), true);
            }))
        }
    });
    let edge = if own.active.as_ref() == Some(&c.id) { theme::accent().alpha(0.6) } else { theme::line() };
    let id = c.id.clone();
    card(edge)
        .key(format!("comment/{}", c.id))
        .role("group")
        .label(format!("Question C{}", c.number))
        .on_hover_change(move |s: &mut State, on: bool, _: &mut Tx| {
            if on {
                s.learn.guide.active = Some(id.clone());
            } else if s.learn.guide.active.as_ref() == Some(&id) {
                s.learn.guide.active = None;
            }
        })
        .child(head)
        .children(quoted(&c.quote, &c.anchor))
        .children(messages)
        .children(going)
        .children(settings::refused(s, &key))
        .children(more)
}
