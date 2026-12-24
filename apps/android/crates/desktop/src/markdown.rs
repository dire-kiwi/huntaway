//! Markdown in the web board's look (the `prose` rules of apps/web/src/styles.css), over Rune's kit.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::Board;
use huntaway_client::logic::links::{Keys, document_path, task_keys};
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{El, Tx};
use rune_kit::markdown::{Highlight, MissingImage};
use rune_kit::{Markdown, MarkdownStyle, TextLink};

use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui;

fn style() -> MarkdownStyle {
    let heading = |size: f32| TextStyle::new(size, 600.0).lh(size * 1.4);
    MarkdownStyle::from_kit(&ui::kit())
        .text(theme::fg())
        .muted(theme::muted())
        .body_font(type_::MESSAGE)
        .paragraph_margin(0.0, 10.0)
        .heading_font(1, heading(17.0))
        .heading_font(2, heading(16.0))
        .heading_font(3, heading(14.5))
        .heading_margin(1, 16.0, 8.0)
        .heading_margin(2, 16.0, 8.0)
        .heading_margin(3, 14.0, 6.0)
        .heading_color(theme::heading())
        .strong_weight(600.0)
        .link(theme::accent())
        .link_underline(theme::accent())
        .inline_code_bg(theme::hover())
        .inline_code_text(theme::inline_code())
        .inline_code_font(0.9, 400.0)
        .shortcut_keycaps(false)
        .code_block(theme::pre_bg(), theme::line())
        .code_block_font(TextStyle::new(12.5, 400.0).lh(19.0).mono())
        .code_block_text(theme::pre())
        .code_block_padding(12.0, 10.0)
        .code_block_radius(8.0)
        .code_margin(8.0, 12.0)
        .quote(theme::line_strong(), 3.0, 12.0, theme::muted())
        .rule(theme::line())
        .list(20.0, 4.0)
        .table(theme::line(), theme::raised())
        .table_font(type_::BODY)
        .table_cell_padding(10.0, 6.0)
        .table_radius(6.0)
        .table_margin(8.0, 12.0)
}

thread_local! {
    /// The look in light and in dark, once each is used, and what each is of.
    static STYLES: RefCell<[Option<(theme::Look, MarkdownStyle)>; 2]> = const { RefCell::new([None, None]) };
}

/// The board whose tasks a text can name, and from where they are named.
struct Around {
    board: Arc<Board>,
    keys: Rc<Keys>,
    /// Changes with what the keys are.
    version: u64,
    near: Option<Arc<Task>>,
    profile: Option<String>,
}

thread_local! {
    static AROUND: RefCell<Option<Around>> = const { RefCell::new(None) };
}

/// Notes what the texts of the frame that begins can name.
pub fn begin_drawing(s: &State) {
    AROUND.with_borrow_mut(|had| {
        let same = had.as_ref().filter(|a| Arc::ptr_eq(&a.board, &s.board)).map(|a| (a.keys.clone(), a.version));
        let (keys, version) = same.unwrap_or_else(|| {
            let keys = Keys::of(&s.board);
            let one = |of: (&String, usize)| {
                let mut h = DefaultHasher::new();
                of.hash(&mut h);
                h.finish()
            };
            let version = keys.keys().map(one).fold(0, u64::wrapping_add);
            (Rc::new(keys), version)
        });
        let near = s.open.as_ref().and_then(|t| s.task(t)).cloned();
        *had = Some(Around { board: s.board.clone(), keys, version, near, profile: s.profile().map(str::to_owned) });
    });
}

/// Changes when a text may name other tasks than it did.
pub fn version() -> u64 {
    AROUND.with_borrow(|a| a.as_ref().map_or(0, |a| a.version))
}

const TASK: &str = "task:";

/// The task that a link of ours means, and whether it is in the profile it was named with.
fn meant<T>(link: &str, then: impl FnOnce(&Arc<Task>, bool) -> T) -> Option<T> {
    let (profile, key) = link.strip_prefix(TASK)?.rsplit_once(':')?;
    AROUND.with_borrow(|a| {
        let a = a.as_ref()?;
        let (task, qualified) = a.keys.find(&a.board, key, profile, a.near.as_deref(), a.profile.as_deref())?;
        Some(then(task, qualified))
    })
}

/// The tasks that a run of text names.
fn tasks_in(run: &str) -> Vec<TextLink> {
    let link = |n: huntaway_client::logic::links::Named<'_>| {
        let to = format!("{TASK}{}:{}", n.profile, n.key);
        let qualified = meant(&to, |_, qualified| qualified)?;
        // A profile that has no such task isn't part of the link.
        Some(TextLink::new(if qualified { n.at } else { n.key_at..n.at.end }, to))
    };
    task_keys(run).into_iter().filter_map(link).collect()
}

/// The look of a text in a column `width` points wide, and of the diagrams in it.
pub fn look(width: f32) -> MarkdownStyle {
    let now = theme::look();
    STYLES.with(|all| {
        let own = &mut all.borrow_mut()[usize::from(now.dark)];
        own.take_if(|(of, _)| *of != now);
        own.get_or_insert_with(|| (now, style())).1.clone().text_width(width)
    })
}

/// `text` in a column `width` points wide. `streaming` while more of it is still to come.
pub fn view(text: &str, width: f32, streaming: bool) -> El {
    let of = plain(text, width).streaming(streaming);
    let of = of.text_links(version(), tasks_in).link_help(|url| meant(url, |t, _| t.title.clone()));
    // The text is selected on with what is around it: a message is a part of its thread.
    of.on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| open(s, url, tx)).build(&ui::kit()).selection_group(false).w_full()
}

/// A page of the guide, or a part of one, whose links go where `open` takes them.
pub fn page(text: &str, width: f32, open: fn(&mut State, &str, &mut Tx)) -> El {
    plain(text, width).hard_breaks(false).on_link_tx(open).build(&ui::kit()).w_full()
}

/// A part of a subject's guide, with what was asked of marked in it: where in `text`, and whether it is pointed at.
pub fn lesson(text: &str, width: f32, marks: Vec<(std::ops::Range<usize>, bool)>) -> El {
    let marks = marks.into_iter().map(|(at, on)| (at, Highlight::new().bg(theme::accent().alpha(if on { 0.42 } else { 0.2 }))));
    let of = plain(text, width).hard_breaks(false).highlights(marks);
    let of = of.text_links(version(), tasks_in).link_help(|url| meant(url, |t, _| t.title.clone()));
    of.on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| open(s, url, tx)).build(&ui::kit()).selection_group(false).w_full()
}

fn plain(text: &str, width: f32) -> Markdown {
    Markdown::new(text)
        .style(look(width))
        .hard_breaks(true)
        .html_as_text(true)
        .missing_image(MissingImage::AltText)
        .scroll_wide(true)
        .wrap_anywhere(true)
        .selectable(true)
}

/// A link in a message: a task of the board opens here, the web in the browser, and nothing else does.
fn open(s: &mut State, url: &str, tx: &mut Tx) {
    if let Some(t) = meant(url, |t, _| TaskRef::of(t)) {
        s.open_task(t);
        return;
    }
    let base = s.link.url.trim_end_matches('/').to_owned();
    if let Some(path) = document_path(url, &base) {
        // As this board has it, whatever address its agent knew it by.
        let _opened = tx.open_url(&format!("{base}{path}"));
        return;
    }
    let path = url.strip_prefix(&base).unwrap_or(url);
    if let Some(id) = path.strip_prefix("/t/") {
        let id = id.split(['?', '#', '/']).next().unwrap_or(id);
        let here = s.open.as_ref().map(|t| t.host.clone());
        let found = s.board.tasks.values().filter(|t| t.id == id).max_by_key(|t| Some(&t.host_id) == here.as_ref());
        if let Some(t) = found.map(|t| TaskRef::of(t)) {
            s.open_task(t);
            return;
        }
    }
    let whole = if path.starts_with('/') { format!("{base}{path}") } else { url.to_owned() };
    if whole.starts_with("http://") || whole.starts_with("https://") || whole.starts_with("mailto:") {
        let _opened = tx.open_url(&whole);
    }
}
