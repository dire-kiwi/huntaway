//! What waits on the person: prompts to answer, tasks that need attention, and what is new in review.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use huntaway_client::logic::board::{InboxItem, InboxKind, QUESTION_TOOLS, agent_working, inbox_items};
use huntaway_client::logic::thread::{input_text, short_tool_name};
use huntaway_client::model::Prompt;
use rune::{Cx, El, Selector, col, row, text};
use serde_json::json;

use crate::icons;
use crate::screens::tasks::{open_task, project_names, task_card};
use crate::state::{State, Tab, TaskRef};
use crate::theme::{self, space, type_};
use crate::ui::{self, Kind, Look};

#[derive(Default)]
pub struct Ui {
    list: Selector<List>,
    /// The prompts being answered, by their items' keys, and what went wrong with others.
    answering: HashSet<String>,
    errors: HashMap<String, String>,
}

struct List {
    rows: Vec<Row>,
    waiting: usize,
}

enum Row {
    Working(usize),
    Head(&'static str, usize),
    Item(Box<InboxItem>),
    Empty,
}

fn list(s: &State) -> Rc<List> {
    s.inbox.list.get_or_compute((s.board.revision, s.board.loaded), || {
        let tasks = s.board.tasks.values();
        let working = tasks.clone().filter(|t| t.kind == "task" && agent_working(t)).count();
        let (asks, new): (Vec<_>, Vec<_>) = inbox_items(tasks, &s.board.prompts).into_iter().partition(InboxItem::needs_answer);
        let waiting = asks.len();
        let mut rows: Vec<Row> = (working > 0).then_some(Row::Working(working)).into_iter().collect();
        if asks.is_empty() && new.is_empty() {
            rows.push(Row::Empty);
        }
        for (title, items) in [("Waiting on you", asks), ("New in review", new)] {
            if !items.is_empty() {
                rows.push(Row::Head(title, items.len()));
                rows.extend(items.into_iter().map(|item| Row::Item(Box::new(item))));
            }
        }
        List { rows, waiting }
    })
}

/// How many things wait for an answer.
pub fn waiting(s: &State) -> usize {
    list(s).waiting
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let count = list(s).rows.len();
    ui::rows(
        "inbox",
        count,
        space::XL,
        |s, i| match list(s).rows.get(i) {
            Some(Row::Working(_)) => "inbox/working".into(),
            Some(Row::Head(title, _)) => format!("inbox/{title}").into(),
            Some(Row::Item(item)) => item.key.clone().into(),
            Some(Row::Empty) | None => "inbox/empty".into(),
        },
        |s, i| match list(s).rows.get(i) {
            Some(Row::Working(n)) => working(*n),
            Some(Row::Head(title, n)) => ui::section(format!("inbox/{title}"), title, None, Some(*n), None),
            Some(Row::Item(item)) => item_row(s, item),
            Some(Row::Empty) if s.board.loaded => {
                let hint = "Prompts, questions and finished work show here.";
                ui::empty("Nothing waits on you.", Some(hint), Some(icons::CHECKMARK_CIRCLE_OUTLINE))
            }
            Some(Row::Empty) => ui::empty("Loading the board…", None, None),
            None => col(),
        },
    )
}

fn working(n: usize) -> El {
    let label = format!("{n} {} working", if n == 1 { "agent" } else { "agents" });
    ui::tap("inbox/working", label.clone())
        .role("link")
        .w_full()
        .h(44.0)
        .mb(space::XS)
        .px(space::XL)
        .gap(space::SM)
        .child(ui::icon(icons::PULSE, 18.0, theme::blue()))
        .child(text(label).font(type_::MUTED).color(theme::muted()).grow(1.0).truncate())
        .child(ui::icon(icons::CHEVRON_FORWARD, 15.0, theme::faint()))
        .on_press(|s: &mut State| s.tab = Tab::Tasks)
}

fn item_row(s: &State, item: &InboxItem) -> El {
    match (&item.kind, &item.task) {
        (InboxKind::Prompt(prompt), _) => prompt_card(s, item, prompt),
        (_, Some(task)) => {
            let names = project_names(s);
            let project = task.project_id.as_ref().and_then(|p| names.get(&(task.host_id.clone(), p.clone())).cloned());
            task_card(&item.key, task, project.as_deref(), s.now)
        }
        (_, None) => col(),
    }
}

fn prompt_card(s: &State, item: &InboxItem, prompt: &Prompt) -> El {
    let here = !QUESTION_TOOLS.contains(&prompt.tool_name.as_str()) && prompt.tool_name != "ExitPlanMode";
    let said = if here { input_text(&prompt.input) } else { String::new() };
    let task = TaskRef { host: item.host_id.clone(), id: item.task_id.clone() };
    let (label, line) = match &item.task {
        Some(t) => (format!("{} {}", t.key, t.title), format!("{} · {}", t.key, t.title)),
        None => ("A prompt".into(), item.task_id.clone()),
    };
    let asks = match prompt.tool_name.as_str() {
        "ExitPlanMode" => "A plan to approve".to_owned(),
        _ if here => format!("Allow {}?", short_tool_name(&prompt.tool_name)),
        _ => "A question for you".to_owned(),
    };
    let glyph = if here { icons::SHIELD_HALF_OUTLINE } else { icons::HELP_CIRCLE_OUTLINE };
    let answers = if here {
        let busy = s.inbox.answering.contains(&item.key);
        let button = |what: &'static str, title: &str, kind: Kind, look: Look| {
            let (key, prompt) = (item.key.clone(), prompt.clone());
            ui::button(format!("{what}/{key}"), title, kind, look).grow(1.0).on_press(move |s: &mut State| answer(s, &key, &prompt, what))
        };
        row()
            .w_full()
            .gap(space::SM)
            .pt(2.0)
            .child(button("allow", "Allow", Kind::Primary, Look { icon: Some(icons::CHECKMARK), busy, ..Look::default() }))
            .child(button("deny", "Deny", Kind::Danger, Look { icon: Some(icons::CLOSE), disabled: busy, ..Look::default() }))
    } else {
        let look = Look { icon: Some(icons::CHATBUBBLE_ELLIPSES_OUTLINE), ..Look::default() };
        let task = task.clone();
        ui::button(format!("answer/{}", item.key), "Open to answer", Kind::Secondary, look).on_press(move |s: &mut State| open_task(s, &task))
    };
    ui::card()
        .role("link")
        .label(label)
        .focusable(true)
        .border(1.0, theme::amber().alpha(0.6))
        .child(text(line).font(type_::FAINT).color(theme::faint()).truncate())
        .child(
            row()
                .w_full()
                .gap(space::SM)
                .items_center()
                .child(ui::icon(glyph, 18.0, theme::amber()))
                .child(text(asks).font(type_::TITLE).color(theme::fg()).grow(1.0).shrink().min_w(0.0).wrap()),
        )
        .children((!said.is_empty()).then(|| text(said).font(type_::CODE).color(theme::muted()).w_full().wrap_anywhere().max_lines(3)))
        .child(answers)
        .children(s.inbox.errors.get(&item.key).map(|why| ui::error_text(why)))
        .on_press(move |s: &mut State| open_task(s, &task))
}

fn answer(s: &mut State, key: &str, prompt: &Prompt, decision: &'static str) {
    let Some(client) = &s.client else { return };
    let pending = client.call(&prompt.host_id, "permissions.answer", json!({ "id": prompt.id, "answer": { "decision": decision } }));
    s.inbox.errors.remove(key);
    s.inbox.answering.insert(key.to_owned());
    let key = key.to_owned();
    // An answered prompt stays busy until the board takes it off the list, so it can't be answered twice.
    s.when(pending, move |s, answer, _| {
        if let Err(why) = answer {
            s.inbox.answering.remove(&key);
            s.inbox.errors.insert(key, why.text);
        }
    });
}
