//! A stack of tasks as one card (apps/web/src/components/board/StackCard.tsx).

use std::sync::Arc;

use huntaway_client::logic::board::unread_in_review;
use huntaway_client::logic::query::{failed_checks, is_merged};
use huntaway_client::logic::relations::{Stack, fate_label, stacks};
use huntaway_client::logic::stacks::{Merge, Note, Say, merge_check, notes, thread};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, PointerPress, Tx, col, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::json;

use crate::dialogs::{self, Ask, menu_icon};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, ui};

/// What is dragged when a stack's card is: its key.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged(pub String);

/// The stack of this key on the board that is shown.
pub fn by_key(s: &State, key: &str) -> Option<Stack> {
    let tasks = s.scope()?.tasks(&s.board);
    stacks(&tasks).into_iter().find(|st| st.key() == key)
}

pub fn gather(s: &mut State, key: &str, gathered: bool) {
    s.kanban.picked.clear();
    s.prefer(|p| p.gather(key, gathered));
}

pub fn merge(s: &mut State, key: &str) {
    (s.over, s.kanban.error) = (None, None);
    let Some(of) = by_key(s, key) else { return };
    if let Merge::No { why, .. } = merge_check(&s.board, &of) {
        s.kanban.error = Some(format!("The stack can't merge yet. {why}"));
        return;
    }
    let bottom = of.lands_next().unwrap_or(of.bottom()).clone();
    crate::board::call(s, &bottom.host_id, "tasks.mergeStack", json!({ "id": bottom.id }));
}

pub fn open_thread(s: &mut State, key: &str) {
    s.over = None;
    let Some(bottom) = by_key(s, key).map(|of| of.bottom().clone()) else { return };
    let Some(client) = s.client.clone() else { return };
    let host = bottom.host_id.clone();
    s.when(client.call(&host, "tasks.stackThread", json!({ "id": bottom.id })), |s, answer, _| match answer {
        Err(why) => s.kanban.error = Some(why.text),
        Ok(thread) => {
            if let Some(id) = thread["id"].as_str() {
                s.open_task(TaskRef { host, id: id.to_owned() });
            }
        }
    });
}

fn look(say: Say) -> (&'static Icon, Color, Color) {
    let merge = theme::status(Status::ReadyForMerge);
    let needs = theme::status(Status::NeedsAttention);
    match say {
        Say::Merging | Say::Ready => (&icons::GIT_MERGE, merge, theme::muted()),
        Say::Approve => (&icons::SHIELD_QUESTION_MARK, merge, theme::muted()),
        Say::Attention | Say::More => (&icons::CIRCLE_ALERT, needs, theme::amber_ink()),
        Say::Failed => (&icons::CIRCLE_X, theme::red(), theme::red()),
        Say::Landed => (&icons::CHECK_CHECK, theme::status(Status::Done), theme::muted()),
        Say::Next(status) => (&icons::LAYERS, theme::status(status), theme::muted()),
        Say::Beside => (&icons::LAYERS, theme::muted(), theme::muted()),
        Say::Waits => (&icons::GIT_MERGE, theme::faint(), theme::faint()),
        Say::Hidden => (&icons::LIST_FILTER, theme::faint(), theme::faint()),
    }
}

fn note(at: &str, i: usize, n: &Note) -> El {
    let (glyph, mark, ink) = look(n.say);
    let said = text(n.text.clone()).font(TextStyle::new(11.5, 400.0).lh(16.0)).color(ink).w(0.0).grow(1.0).wrap();
    let shape = match &n.opens {
        None => row(),
        Some(t) => {
            let t = TaskRef::of(t);
            ui::tap(format!("{at}/note/{i}"), n.text.clone()).hover_brightness(1.25).on_press(move |s: &mut State| s.open_task(t.clone()))
        }
    };
    let shape = shape.w_full().items_start().gap(6.0).child(ui::icon(glyph, 12.0, mark).mt(2.0)).child(said);
    match &n.title {
        Some(title) if !title.is_empty() => shape.help(title.clone()),
        _ => shape,
    }
}

/// A part for each level in the order they land, each opening its task.
fn levels(at: &str, of: &Stack) -> El {
    let part = |t: &Arc<Task>| {
        let failed = failed_checks(t).is_some();
        let closed = t.status == Status::Done && !is_merged(t);
        let waits = matches!(t.status, Status::Todo | Status::Backlog) && !t.running;
        let ink = if closed { theme::line_strong() } else { theme::status(t.status).alpha(if waits { 0.45 } else { 1.0 }) };
        let more = [(t.running, ", its agent is working"), (failed, ", checks failed")];
        let title = format!("{} {} · {}{}", t.key, t.title, fate_label(t), more.into_iter().filter(|(on, _)| *on).map(|(_, said)| said).collect::<String>());
        let bar = row().w_full().h(6.0).radius(3.0).fill(ink);
        let bar = if failed { bar.border(1.0, theme::red()) } else { bar };
        let to = TaskRef::of(t);
        ui::tap(format!("{at}/level/{}", t.id), title.clone())
            .w(0.0)
            .grow(1.0)
            .py(4.0)
            .help(title)
            .child(bar)
            .on_press(move |s: &mut State| s.open_task(to.clone()))
    };
    let beside = (!of.beside.is_empty()).then(|| ui::dot(4.0, theme::line_strong()).mx(4.0).help("Beside the stack: they land on their own"));
    row().w_full().items_center().gap(3.0).children(of.main.iter().map(part)).children(beside).children(of.beside.iter().map(part))
}

/// The card, `width` wide, `hidden` of its levels being left out by the filters.
pub fn card(s: &State, of: &Arc<Stack>, hidden: usize, width: f32) -> El {
    let key = of.key();
    let at = format!("stack/{key}");
    let open = s.open.as_ref().is_some_and(|o| of.tasks().any(|t| TaskRef::of(t) == *o));
    let own = thread(&s.board, of);
    let asks = own.is_some_and(|t| t.status == Status::NeedsAttention);
    let needs = asks || of.tasks().any(|t| t.status == Status::NeedsAttention);
    let running = own.is_some_and(|t| t.running) || of.tasks().any(|t| t.running);
    let fresh: Vec<_> = of.tasks().filter(|t| unread_in_review(t)).map(|t| t.title.as_str()).collect();
    let fresh = (!fresh.is_empty()).then(|| {
        ui::dot(8.0, theme::status(Status::InReview)).role("img").label("New in review").help(format!("New in review, not opened since: {}", fresh.join(", ")))
    });
    let small = |key: String, title: &str, glyph: &'static Icon, ink: Color| {
        ui::tap(key, title)
            .center()
            .size(24.0, 24.0)
            .radius(6.0)
            .fill(theme::raised())
            .border(1.0, theme::line_strong())
            .hover(theme::hover())
            .help(title)
            .child(ui::icon(glyph, 13.0, ink))
    };
    let title = if asks {
        "The stack's thread is asking you something"
    } else {
        "The stack's thread: message it to restack the stack, or anything else about the stack as a whole"
    };
    let (to, spread) = (key.clone(), key.clone());
    let talk = small(format!("{at}/thread"), title, &icons::MESSAGES_SQUARE, if asks { theme::status(Status::NeedsAttention) } else { theme::muted() })
        .on_press(move |s: &mut State| open_thread(s, &to));
    let apart = small(format!("{at}/spread"), "Spread the stack: show its levels' own cards", &icons::UNFOLD_VERTICAL, theme::muted())
        .on_press(move |s: &mut State| gather(s, &spread, false));
    let beside = if of.beside.is_empty() { String::new() } else { format!(" +{} beside", of.beside.len()) };
    let top = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::LAYERS, 12.0, theme::accent()))
        .child(text(of.name()).font(TextStyle::new(11.0, 500.0)).color(theme::accent()))
        .child(text(format!("{} levels{beside}", of.main.len())).font(type_::FAINT).color(theme::faint()).shrink().truncate())
        .child(spacer())
        .children(fresh)
        .children(running.then(|| ui::dot(6.0, theme::status(Status::InProgress))))
        .child(talk)
        .child(apart);
    let about = of.bottom().stack_description.as_deref().map(str::trim).filter(|d| !d.is_empty());
    let about = about.map(|d| text(d.to_owned()).font(type_::SMALL).color(theme::muted()).w_full().max_lines(3));
    let opens = TaskRef::of(of.lands_next().or(of.main.last()).unwrap_or(of.bottom()));
    let (menu, carried) = (key.clone(), key.clone());
    let edge = if open {
        theme::accent().alpha(0.6)
    } else if needs {
        theme::status(Status::NeedsAttention).alpha(0.45)
    } else {
        theme::accent().alpha(0.45)
    };
    let ghost = (of.name(), of.title().to_owned());
    let body = ui::tap(at.clone(), format!("Stack: {}", of.title()))
        .items_stretch()
        .w(width)
        .padding(12.0)
        .radius(8.0)
        .fill(if open { theme::raised() } else { theme::panel2() })
        .border(1.0, edge)
        .hover_fill(theme::raised())
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .gap(4.0)
                .child(top)
                .child(text(of.title().to_owned()).font(TextStyle::new(13.0, 500.0).lh(18.0)).color(theme::fg()).w_full().wrap())
                .children(about)
                .child(col().w_full().gap(4.0).pt(4.0).children(notes(&s.board, of, hidden).iter().enumerate().map(|(i, n)| note(&at, i, n))))
                .child(levels(&at, of)),
        )
        .on_press(move |s: &mut State| s.open_task(opens.clone()))
        .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| s.over = Some(Over::StackMenu(menu.clone(), [p.x, p.y])))
        .drag_payload(Dragged(key))
        .on_payload_drag_start(move |s: &mut State, _, _: &mut Tx| s.kanban.stack = Some(carried.clone()))
        .drag_preview(move |_: &State| ghost_of(&ghost, width))
        .drag_preview_opacity(0.92)
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| (s.kanban.stack, s.kanban.drop) = (None, None));
    // The edges of the cards under it.
    let under =
        |inset: f32| row().w(width - 2.0 * inset).h(6.0).ml(inset).corners([0.0, 0.0, 8.0, 8.0]).fill(theme::panel2()).border(1.0, theme::line_strong());
    col().w(width).child(body).child(under(8.0)).child(under(16.0))
}

fn ghost_of((name, title): &(String, String), width: f32) -> El {
    col()
        .w(width)
        .padding(12.0)
        .gap(4.0)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::line_strong())
        .child(text(name.clone()).font(type_::FAINT).color(theme::accent()))
        .child(text(title.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap())
}

/// The mark on the card of a level whose stack is spread: which one it is, and a way to gather them.
pub fn mark(of: &Stack, t: &Task) -> El {
    let key = of.key();
    let at = of.main.iter().position(|l| l.id == t.id);
    let (said, title) = match at {
        Some(at) => (
            format!("{} of {}", at + 1, of.main.len()),
            format!("Level {} of {} of the stack “{}”. Gather the stack into one card", at + 1, of.main.len(), of.title()),
        ),
        None => ("beside".to_owned(), format!("Beside the stack “{}”: it lands on its own. Gather the stack into one card", of.title())),
    };
    ui::tap(format!("card/{}/{}/gather", t.host_id, t.id), "Gather the stack")
        .h(18.0)
        .px(6.0)
        .gap(4.0)
        .radius(9.0)
        .fill(theme::tint(theme::panel2(), theme::accent(), 0.12))
        .border(1.0, theme::accent().alpha(0.5))
        .hover_brightness(1.25)
        .help(title)
        .child(ui::icon(&icons::LAYERS, 10.0, theme::accent()))
        .child(text(said).font(TextStyle::new(10.0, 500.0)).color(theme::accent()))
        .child(ui::icon(&icons::FOLD_VERTICAL, 10.0, theme::accent()))
        .on_press(move |s: &mut State| gather(s, &key, true))
}

pub fn menu(s: &State, key: &str, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(of) = by_key(s, key) else { return };
    let does = |act: fn(&mut State, &str)| {
        let key = key.to_owned();
        move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            act(s, &key);
        }
    };
    let merges = menu_icon(MenuItem::new("Merge the stack").key("merge"), &icons::GIT_MERGE);
    let merges = match merge_check(&s.board, &of) {
        Merge::Ready => merges.on_select_tx(does(merge)),
        Merge::No { why, .. } => merges.disabled(true).description(why),
    };
    let edit = Ask::Stack(key.to_owned());
    Menu::new("stack-menu")
        .label(format!("Stack: {}", of.title()))
        .at(x, y)
        .open(true)
        .min_width(220.0)
        .max_width(320.0)
        .on_close_tx(|s: &mut State, _: &mut Tx| {
            if matches!(s.over, Some(Over::StackMenu(..))) {
                s.over = None;
            }
        })
        .focus_return(format!("stack/{key}"))
        .group_label(of.title().to_owned())
        .item(merges)
        .item(menu_icon(MenuItem::new("Open its thread").key("thread"), &icons::MESSAGES_SQUARE).on_select_tx(does(open_thread)))
        .item(menu_icon(MenuItem::new("Spread its cards").key("spread"), &icons::UNFOLD_VERTICAL).on_select_tx(does(|s, key| gather(s, key, false))))
        .separator()
        .item(
            menu_icon(MenuItem::new("Edit title and description…").key("edit"), &icons::PENCIL)
                .on_select_tx(move |s: &mut State, tx: &mut Tx| dialogs::open(s, edit.clone(), tx)),
        )
        .build_overlay(&ui::kit(), layer);
}
