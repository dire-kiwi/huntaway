//! The New task sheet: a project, what to do, a title if the person has one, and whether to start now.

use huntaway_client::logic::board::project_key;
use huntaway_platform::dictation::Phase;
use rune::{Cx, El, TextEdit, Tx, col, el, row, text};
use serde_json::json;

use crate::icons;
use crate::screens::composer;
use crate::screens::tasks::{open_task, picked, projects};
use crate::state::{Sheet, State, TaskRef};
use crate::theme::{self, space, type_};
use crate::ui::{self, Kind, Look};

#[derive(Default)]
pub struct Ui {
    /// The picked project's `<host id>/<project id>`.
    pub project: Option<String>,
    pub title: TextEdit,
    pub description: TextEdit,
    pub later: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// Which opening of the sheet this is, so an answer that comes late isn't taken for a later one's.
    opened: u64,
}

const DESCRIPTION: &str = "new/description";

pub fn open(s: &mut State, tx: &mut Tx) {
    begin(s);
    tx.focus_when_shown(DESCRIPTION, false);
}

/// Opens the sheet empty, on the project the list shows or the only one there is.
pub fn begin(s: &mut State) {
    let mine = projects(s);
    let project = picked(s).or(if let [only] = mine[..] { Some(only) } else { None }).map(project_key);
    s.new_task = Ui { project, opened: s.new_task.opened + 1, ..Ui::default() };
    s.sheet = Some(Sheet::NewTask);
}

fn ready(s: &State) -> bool {
    let n = &s.new_task;
    n.project.is_some() && !(n.title.text.trim().is_empty() && n.description.text.trim().is_empty())
}

fn create(s: &mut State, _: &mut Tx) {
    if s.new_task.busy || !ready(s) {
        return;
    }
    s.dictation.cancel(DESCRIPTION);
    let project = projects(s).into_iter().find(|p| Some(project_key(p)) == s.new_task.project).map(|p| (p.host_id.clone(), p.id.clone()));
    let (Some((host, project)), Some(client)) = (project, &s.client) else { return };
    let n = &s.new_task;
    let mut task = json!({
        "project_id": project,
        "description": n.description.text.trim(),
        "status": if n.later { "todo" } else { "in_progress" },
    });
    if !n.title.text.trim().is_empty() {
        task["title"] = n.title.text.trim().into();
    }
    if !n.later {
        task["start"] = true.into();
    }
    let pending = client.call(&host, "tasks.create", json!({ "task": task }));
    s.new_task.busy = true;
    s.new_task.error = None;
    let opened = s.new_task.opened;
    s.when(pending, move |s, answer, tx| {
        // The sheet was closed and opened again since, and what is in it now is another task.
        if s.new_task.opened != opened {
            return;
        }
        s.new_task.busy = false;
        match answer {
            Ok(made) => {
                // It goes to the new task only from the sheet that made it, not from wherever the person has gone since.
                if s.sheet == Some(Sheet::NewTask)
                    && let Some(id) = made["id"].as_str()
                {
                    tx.blur();
                    open_task(s, &TaskRef { host, id: id.to_owned() });
                }
            }
            Err(why) => s.new_task.error = Some(why.text),
        }
    });
}

pub fn sheet(s: &State, cx: &Cx<State>) -> El {
    let n = &s.new_task;
    let mine = projects(s);
    let project = (mine.len() > 1).then(|| {
        let chips = mine.iter().map(|p| {
            let key = project_key(p);
            let on = n.project.as_ref() == Some(&key);
            ui::chip(format!("new/project/{key}"), &p.name, on, None).on_press(move |s: &mut State| s.new_task.project = Some(key.clone()))
        });
        col()
            .w_full()
            .gap(6.0)
            .child(text("Project").font(type_::LABEL).color(theme::muted()))
            .child(col().key("new/projects").w_full().scroll_x().child(row().gap(space::SM).children(chips)))
    });
    let said = "What should the agent do?";
    let hint = if s.dictation.phase(DESCRIPTION) == Some(Phase::Listening) { "Listening…" } else { said };
    let mic = composer::mic(s, DESCRIPTION, &n.description.text, |s, said| s.new_task.description.replace_text(said));
    let description = ui::input(DESCRIPTION, said, hint, &n.description)
        .min_h(120.0)
        .pb(if mic.is_some() { 52.0 } else { 12.0 })
        .return_inserts_newline(true)
        .autofocus()
        .on_edit(|s: &mut State| &mut s.new_task.description)
        .on_input_change(|s: &mut State, _: &mut Tx| s.dictation.edited(DESCRIPTION, &s.new_task.description.text));
    let description = el().w_full().child(description).children(mic.map(|m| m.size(40.0, 40.0).pin(None, None, Some(8.0), Some(8.0))));
    let title = ui::input("new/title", "Title", "Title (optional: the board writes one)", &n.title)
        .single_line()
        .on_edit(|s: &mut State| &mut s.new_task.title)
        .on_submit(create);
    let start = row()
        .w_full()
        .min_h(44.0)
        .items_center()
        .gap(space::SM)
        .child(text("Start its agent now").font(type_::BODY).color(theme::fg()).grow(1.0).truncate())
        .child(ui::switch("new/start", "Start its agent now", !n.later).on_press(|s: &mut State| s.new_task.later = !s.new_task.later));
    let body = col()
        .px(space::SM)
        .gap(space::MD)
        .children(project)
        .child(description)
        .children(s.dictation.error(DESCRIPTION).map(ui::error_text))
        .child(title)
        .child(start);
    let (label, glyph) = if n.later { ("Create", icons::ADD) } else { ("Create and start", icons::PLAY) };
    let look = Look { icon: Some(glyph), busy: n.busy, disabled: !ready(s), ..Look::default() };
    let footer = col()
        .w_full()
        .gap(space::SM)
        .children(n.error.as_ref().map(|why| ui::error_text(why)))
        .child(ui::button("new/create", label, Kind::Primary, look).on_press(create));
    ui::sheet("New task", ui::sheet_insets(cx), body, Some(footer), State::close_sheet)
}
