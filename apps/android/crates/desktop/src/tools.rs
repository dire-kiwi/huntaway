//! The tool calls of a thread (apps/web/src/components/task/thread/tools.tsx): a box of lines that each open to what the
//! call was given and what it brought back.

use std::sync::Arc;

use huntaway_client::logic::thread::tool_name;
use huntaway_client::logic::tools::{Glyph, Input, tool_input, tool_meta};
use huntaway_client::model::{Item, Status};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Tx, col, el, text};
use serde_json::{Value, json};

use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, thread, ui};

/// How many calls of a run show before it is opened.
const SHOWN: usize = 6;
/// How many lines of a call's input or result are drawn. The rest is counted: a log can have a hundred thousand.
const LINES: usize = 400;

fn glyph(of: Glyph) -> &'static Icon {
    match of {
        Glyph::Terminal => &icons::TERMINAL,
        Glyph::File => &icons::FILE_TEXT,
        Glyph::Pencil => &icons::PENCIL,
        Glyph::Search => &icons::SEARCH,
        Glyph::Globe => &icons::GLOBE,
        Glyph::Agent => &icons::BOT,
        Glyph::Todos => &icons::LIST_CHECKS,
        Glyph::Board => &icons::LAYOUT_GRID,
        Glyph::Docs => &icons::BOOK_OPEN,
        Glyph::Image => &icons::IMAGE,
        Glyph::Desktop => &icons::MONITOR,
        Glyph::Wrench => &icons::WRENCH,
    }
}

/// What a call was given, as the web board's tools name it: a file change is in fields of its own in an item.
pub fn input(call: &Item) -> Value {
    if call.input.as_object().is_some_and(|o| !o.is_empty()) {
        return call.input.clone();
    }
    if !call.changes.is_empty() {
        return json!({ "changes": call.changes });
    }
    let named =
        [("command", &call.command), ("file_path", &call.path), ("path", &call.path), ("query", &call.query), ("url", &call.url), ("description", &call.title)];
    named.into_iter().filter_map(|(k, v)| Some((k.to_owned(), Value::from(v.clone()?)))).collect::<serde_json::Map<_, _>>().into()
}

/// The words of a block of code, cut when they are very long.
fn cut(said: &str) -> (String, usize) {
    let lines = said.lines().count();
    if lines <= LINES { (said.to_owned(), 0) } else { (said.lines().take(LINES).collect::<Vec<_>>().join("\n"), lines - LINES) }
}

/// Code or output in a box, which can be selected and copied.
pub fn code(said: &str, failed: bool) -> El {
    let (said, more) = cut(said);
    let ink = if failed { theme::red() } else { theme::code() };
    let edge = if failed { theme::red().alpha(0.3) } else { theme::line() };
    ui::scroller("code")
        .max_h(320.0)
        .radius(6.0)
        .fill(theme::code_bg())
        .border(1.0, edge)
        .px(10.0)
        .py(8.0)
        .child(text(said).font(type_::CODE).color(ink).w_full().wrap_anywhere().selectable(true))
        .children((more > 0).then(|| text(format!("… {more} more lines")).font(type_::FAINT).color(theme::faint())))
}

fn diff(files: &[(String, Vec<String>)]) -> El {
    let several = files.len() > 1;
    let file = |(path, lines): &(String, Vec<String>)| {
        let line = |l: &String| {
            let (ink, fill) = match l.as_bytes().first() {
                Some(b'+') => (theme::green(), theme::green().alpha(0.08)),
                Some(b'-') => (theme::red(), theme::red().alpha(0.08)),
                Some(b'@') => (theme::sky(), Color::TRANSPARENT),
                _ => (theme::code(), Color::TRANSPARENT),
            };
            el().w_full().px(10.0).fill(fill).child(text(l.clone()).font(type_::CODE).color(ink).w_full().wrap_anywhere().selectable(true))
        };
        let more = lines.len().saturating_sub(LINES);
        col()
            .w_full()
            .children(several.then(|| text(path.clone()).font(type_::KEY).color(theme::muted()).px(10.0).py(4.0).w_full().truncate_middle()))
            .children(lines.iter().take(LINES).map(line))
            .children((more > 0).then(|| text(format!("… {more} more lines")).font(type_::FAINT).color(theme::faint()).px(10.0)))
    };
    ui::scroller("diff")
        .max_h(320.0)
        .radius(6.0)
        .fill(theme::code_bg())
        .border(1.0, theme::line())
        .py(6.0)
        .child(col().w_full().selection_group(true).children(files.iter().map(file)))
}

/// What a call was given, in a box: its command, its change or its fields.
pub fn given(name: &str, input: &Value) -> Option<El> {
    Some(match tool_input(name, input)? {
        Input::Code(said) => code(&said, false),
        Input::Diff(files) => diff(&files),
    })
}

fn state(call: &Item) -> (bool, bool) {
    (matches!(call.status.as_str(), "running" | "pending"), matches!(call.status.as_str(), "failed" | "denied"))
}

fn line(t: &TaskRef, call: &Arc<Item>, cwd: Option<&str>, open: bool) -> El {
    let (name, input) = (tool_name(call), input(call));
    let m = tool_meta(&name, &input, cwd);
    let (runs, failed) = state(call);
    let mark = match () {
        () if runs => Some(ui::spinner(12.0, theme::status(Status::InProgress))),
        () if failed => Some(ui::icon(&icons::X, 12.0, theme::red())),
        () => None,
    };
    let (t, id) = (t.clone(), call.id.clone());
    let head = ui::tap(format!("tool/{}", call.id), format!("{} {}", m.label, m.summary))
        .expanded(open)
        .w_full()
        .h(27.0)
        .gap(8.0)
        .px(8.0)
        .radius(4.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()).key("fold"))
        .child(ui::icon(glyph(m.glyph), 13.0, theme::muted()).key("glyph"))
        .child(text(m.label.clone()).font(type_::TOOL).color(theme::muted()))
        .child(text(m.summary.lines().next().unwrap_or_default().to_owned()).font(type_::TOOL_CODE).color(theme::tool()).w(0.0).grow(1.0).truncate())
        .children(mark.map(|m| m.key("mark")))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.keep_on_screen(format!("tool/{id}"));
            thread::toggle(s, &t, &id);
        });
    let body = open.then(|| {
        let edits = matches!(name.as_str(), "Edit" | "MultiEdit" | "Write" | "ApplyPatch" | "NotebookEdit");
        let result = call.result.as_ref().filter(|r| !r.content.is_empty() && (failed || !edits));
        col()
            .key("body")
            .w_full()
            .gap(8.0)
            .pl(28.0)
            .pr(8.0)
            .pt(4.0)
            .pb(8.0)
            .children(given(&name, &input).map(|e| e.key("given")))
            .children(result.map(|r| code(&r.content, failed).key("result")))
    });
    col().key(call.id.clone()).w_full().px(4.0).child(head).children(body)
}

/// Tool calls with nothing between them. `open` says which are, `all` whether the earlier ones show, and `own` draws
/// those that have a look of their own.
pub fn group(t: &TaskRef, key: &str, calls: &[Arc<Item>], cwd: Option<&str>, all: bool, open: impl Fn(&str) -> bool, own: impl Fn(&str) -> Option<El>) -> El {
    let hidden = if all { 0 } else { calls.len().saturating_sub(SHOWN) };
    let more = (hidden > 0).then(|| {
        let (t, id) = (t.clone(), format!("{key}/all"));
        let said = format!("Show {hidden} earlier tool call{}", if hidden == 1 { "" } else { "s" });
        ui::tap(format!("{key}/earlier"), said.clone())
            .px(12.0)
            .h(24.0)
            .child(text(said).font(TextStyle::new(12.0, 400.0)).color(theme::faint()).hover(theme::hover()))
            .on_press(move |s: &mut State| thread::toggle(s, &t, &id))
    });
    col()
        .w_full()
        .py(4.0)
        .radius(8.0)
        .fill(theme::panel().alpha(0.6))
        .border(1.0, theme::line())
        .children(more)
        .children(calls[hidden..].iter().map(|c| own(&c.id).unwrap_or_else(|| line(t, c, cwd, open(&c.id)))))
}
