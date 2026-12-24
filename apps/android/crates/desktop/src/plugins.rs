//! What a board's plugins add: a page of their own, and a part of a task's Details (apps/web/src/components/plugins).
//! Rune draws no HTML, so a page's text is shown here, and the browser shows the page itself.

use std::rc::Rc;
use std::time::Duration;

use huntaway_client::logic::html::{self, Page as Read};
use rune::{El, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::document::{self, Paged};
use crate::page::Page;
use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{details, icons, sidebar};

/// How often a page is asked for while it is shown.
const AGAIN: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub nav: Option<Nav>,
    pub settings: Option<Nav>,
    /// It has a part in a task's Details.
    pub task: bool,
    pub error: Option<String>,
    pub mcp: Option<Mcp>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Mcp {
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Nav {
    pub title: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Answer {
    Html {
        title: Option<String>,
        html: String,
        #[serde(default)]
        empty: bool,
    },
    Redirect {
        path: String,
    },
}

#[derive(Default)]
pub struct Ui {
    page: Paged<Answer>,
}

pub fn all(s: &State, host: &str) -> Rc<Vec<Plugin>> {
    s.read_as::<Vec<Plugin>>(host, "plugins.list", Value::Null, None).is().cloned().unwrap_or_default()
}

fn ask(s: &State, host: &str, plugin: &str, slot: &str, path: &str, task: Option<&str>) -> Got<Answer> {
    s.read_as(host, "plugins.page", json!({ "plugin": plugin, "slot": slot, "path": path, "query": {}, "task_id": task }), Some(AGAIN))
}

/// The host whose plugins a page is of: that of the profile it starts with, else the board's own.
fn host_of(s: &State, path: &str) -> Option<String> {
    let first = path.split('/').next().unwrap_or_default();
    let mut of = s.board.profiles.iter().filter(|p| p.id == first);
    let own = s.board.local_host_id.clone();
    let any = of.clone().next().map(|p| p.host_id.clone());
    if of.any(|p| Some(&p.host_id) == own.as_ref()) { own } else { any.or(own) }
}

/// The plugins that have a page, in the sidebar.
pub fn entries(s: &State) -> Vec<El> {
    let Some(host) = &s.board.local_host_id else { return Vec::new() };
    let one = |p: &Plugin| {
        let nav = p.nav.as_ref().filter(|_| p.error.is_none())?;
        let page = Page::Plugin { id: p.id.clone(), path: String::new() };
        let on = matches!(&s.page, Page::Plugin { id, .. } if *id == p.id);
        let mark = ui::icon(&icons::BLOCKS, 15.0, if on { theme::fg() } else { theme::muted() });
        let line = sidebar::item(format!("plugin/{}", p.id), &nav.title, on, mark, None);
        Some(line.help(p.description.clone().unwrap_or_else(|| p.name.clone())).on_press(move |s: &mut State| s.visit(page.clone())))
    };
    all(s, host).iter().filter_map(one).collect()
}

/// The page that is shown is another by now: the plugin sent it on.
pub fn follow(s: &mut State) -> bool {
    let Page::Plugin { id, path } = &s.page else { return false };
    let Some(host) = host_of(s, path) else { return false };
    let got = ask(s, &host, id, "page", path, None);
    let Some(Answer::Redirect { path: to }) = got.is().map(Rc::as_ref) else { return false };
    let to = to.trim_start_matches('/').to_owned();
    if to == *path {
        return false;
    }
    s.page = Page::Plugin { id: id.clone(), path: to };
    true
}

fn in_browser(s: &State, id: &str, path: &str) -> El {
    let url = format!("{}/{id}/{path}", s.link.url.trim_end_matches('/'));
    let look = Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() };
    ui::button("plugin/open", "Open in the browser", Kind::Secondary, look).on_press(move |s: &mut State, tx: &mut Tx| {
        if let Err(why) = tx.open_url(&url) {
            s.say(format!("Couldn't open {url}: {why}"));
        }
    })
}

/// The page of the plugin `id`, in place of the board.
pub fn view(s: &State, id: &str, path: &str, width: f32) -> El {
    let Some(host) = host_of(s, path) else { return col().w(width).h_full().center().child(ui::spinner(22.0, theme::accent())) };
    let list = s.read_as::<Vec<Plugin>>(&host, "plugins.list", Value::Null, None);
    let plugin = list.is().and_then(|all| all.iter().find(|p| p.id == id));
    let got = plugin.filter(|p| p.error.is_none()).map(|_| ask(s, &host, id, "page", path, None));
    let html = got.as_ref().and_then(Got::is);
    let title = match html.map(Rc::as_ref) {
        Some(Answer::Html { title: Some(title), .. }) => title.clone(),
        _ => plugin.map_or_else(|| id.to_owned(), |p| p.name.clone()),
    };
    let middle = |e: El| col().w_full().grow(1.0).center().padding(24.0).child(e);
    let prose = |said: String| middle(ui::prose(said).align(rune::Align::Center).max_w(460.0));
    let body = match (&list, plugin, &got) {
        (Got::Refused(why), ..) | (_, _, Some(Got::Refused(why))) => middle(ui::error_text(why).w(460.0)),
        (Got::Is(_), None, _) => prose("This board has no such plugin any more.".into()),
        (_, Some(Plugin { name, error: Some(why), .. }), _) => prose(format!("{name} isn't running: {why}")),
        _ => match html {
            Some(it) => words(s, it, width),
            None => middle(ui::spinner(22.0, theme::accent())),
        },
    };
    let shows = plugin.is_some_and(|p| p.error.is_none());
    let head = row()
        .key("plugin/header")
        .w_full()
        .h(48.0)
        .px(20.0)
        .gap(10.0)
        .items_center()
        .child(ui::icon(&icons::BLOCKS, 16.0, theme::muted()))
        .child(text(title).role("heading").font(type_::TITLE).color(theme::fg()).truncate())
        .child(spacer())
        .children(shows.then(|| in_browser(s, id, path)));
    col().key(format!("plugin/{id}/{path}")).w(width).h_full().fill(theme::bg()).child(head).child(ui::line()).child(body)
}

fn words(s: &State, it: &Rc<Answer>, width: f32) -> El {
    let Answer::Html { html, .. } = it.as_ref() else { return col() };
    let page = s.plugins.page.of(it, html);
    let inner = (width - 48.0).min(860.0);
    let note = page.partial.then(|| ui::prose("This is the page's text. The browser shows its look and what can be done on it."));
    let empty = page.blocks.is_empty().then(|| ui::prose("This page has no text to show here: open it in the browser."));
    let column = col().key("page").w(inner).gap(10.0).children(note).children(document::blocks(s, &page.blocks, "plugin", inner)).children(empty);
    ui::scroller("plugin/page").grow(1.0).role("document").selection_group(true).items_center().child(column.py(24.0))
}

/// What the plugins of a task's host say of it.
pub fn sections(s: &State, t: &TaskRef, width: f32) -> Vec<El> {
    let one = |p: &Plugin| {
        let got = ask(s, &t.host, &p.id, "task", "", Some(&t.id));
        let Answer::Html { html, empty: false, .. } = got.is()?.as_ref() else { return None };
        let page: Read = html::read(html);
        let blocks = document::blocks(s, &page.blocks, &format!("plugin/{}", p.id), width - 32.0);
        let more = page.blocks.is_empty().then(|| details::faint("What it shows here needs the web board."));
        Some(details::section(&p.name, blocks.into_iter().chain(more).collect()))
    };
    all(s, &t.host).iter().filter(|p| p.task && p.error.is_none()).filter_map(one).collect()
}
