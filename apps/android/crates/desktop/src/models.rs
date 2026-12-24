//! Which model a thread runs with and how hard it thinks (apps/web/src/components/task/thread/ModelEffort.tsx).

use std::rc::Rc;

use huntaway_client::logic::badges::fallback;
use huntaway_client::logic::models::{self, AgentModel};
use huntaway_client::model::{Config, Task};
use rune::tok::TextStyle;
use rune::{El, Key, KeyEvent, TextEdit, Tx, row, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::composer::{menu, select};
use crate::form::{At, Named, Offers};
use crate::state::{Over, State, TaskRef};
use crate::theme;
use crate::{form, icons, ui};

const NAME: &str = "model/name";

/// The model and the effort a form picks for something that runs.
#[derive(Clone, Debug, Default)]
pub struct Runs {
    pub model: Named,
    pub effort: String,
}

impl Runs {
    pub fn of(model: Option<&str>, effort: Option<&str>) -> Self {
        Self { model: Named::of(model.unwrap_or_default()), effort: effort.unwrap_or_default().to_owned() }
    }

    pub fn effort(&self) -> Option<&str> {
        Some(self.effort.as_str()).filter(|e| !e.is_empty())
    }
}

/// The two fields of [`Runs`] for an agent of `config`, their keys starting with `key`. `inherits` are the models it has
/// when it picks none, the nearest first, and `default` the effort.
pub fn fields(s: &State, key: &str, config: Option<&Config>, runs: &Runs, inherits: &[Option<&str>], default: Option<&str>, at: At<Runs>) -> [El; 2] {
    let all = listed(s, config);
    let own = at.clone();
    let offers = Offers {
        key: &format!("{key}/model"),
        label: "Model",
        lines: models::options(config, &all),
        none: or_default("Default model", models::inherited(config, &all, inherits.iter().copied())),
        other: "Specific model…",
        hint: models::placeholder(config),
    };
    let model = form::named(offers, &runs.model, Rc::new(move |s| Some(&mut own(s)?.model)));
    let mut efforts = models::efforts(config, &all, runs.model.said());
    efforts.extend(runs.effort().filter(|e| !efforts.iter().any(|x| x == e)).map(str::to_owned));
    let first = (String::new(), or_default("Default effort", default));
    let lines = std::iter::once(first).chain(efforts.into_iter().map(|e| (e.clone(), format!("{e} effort")))).collect();
    let effort = form::select(&format!("{key}/effort"), "Effort", lines, &runs.effort, move |s, id| {
        if let Some(it) = at(s) {
            id.clone_into(&mut it.effort);
        }
    });
    [model, effort.w_full()]
}

/// The models that the agent of `config` lists, once it has.
pub fn listed(s: &State, config: Option<&Config>) -> Rc<Vec<AgentModel>> {
    let of = config.filter(|c| models::lists(Some(c)));
    let got = of.and_then(|c| s.read_as::<Vec<AgentModel>>(&c.host_id, "configs.models", json!({ "id": c.id }), None).is().cloned());
    got.unwrap_or_default()
}

/// The model a thread has when it picks none.
fn inherited(s: &State, task: &Task, config: Option<&Config>, all: &[AgentModel]) -> Option<String> {
    let of = |host: &str| host == task.host_id;
    let project = s.board.projects.iter().find(|p| of(&p.host_id) && Some(&p.id) == task.project_id.as_ref()).and_then(|p| p.model.as_deref());
    let profile = s.board.profiles.iter().find(|p| of(&p.host_id) && p.id == task.profile_id).and_then(|p| p.default_model.as_deref());
    let host = s.host(&task.host_id).and_then(|h| h.settings.default_model.as_deref());
    let picked = models::inherited(config, all, [project, profile, host]).map(str::to_owned);
    // What it said it runs with, when nothing here picks one.
    let ran = || task.context.as_ref().filter(|_| task.model.is_none()).and_then(|c| c.model.clone());
    picked.or_else(ran)
}

fn or_default(what: &str, of: Option<&str>) -> String {
    of.map_or_else(|| what.to_owned(), |of| format!("{what} ({of})"))
}

/// The two pickers under a message, and the model that stands in for the picked one.
pub fn pickers(s: &State, t: &TaskRef, task: &Task, naming: Option<&TextEdit>) -> Vec<El> {
    let config = models::config_of(&s.board, task);
    let all = listed(s, config);
    let model = task.model.as_deref().filter(|m| !m.is_empty());
    let label = |m: &str| models::options(config, &all).into_iter().find(|(id, _)| id == m).map_or_else(|| m.to_owned(), |(_, label)| label);
    let now = model.map_or_else(|| or_default("Default model", inherited(s, task, config, &all).as_deref()), label);
    let model =
        if let Some(edit) = naming { name_field(t, edit, models::placeholder(config)) } else { picker("model-trigger", "Model", &now, Over::Model(t.clone())) };
    let host = s.host(&task.host_id).and_then(|h| h.settings.default_effort.as_deref());
    let effort = task.effort.as_ref().map_or_else(|| or_default("Default effort", host), |e| format!("{e} effort"));
    let stands_in = task.model_fallback.as_ref().map(|f| {
        let (to, why) = fallback(f, &s.zone);
        let words = text(to).font(TextStyle::new(11.5, 400.0)).color(theme::amber_ink());
        row().key("fallback").items_center().gap(4.0).help(why).child(ui::icon(&icons::SHIELD_ALERT, 11.0, theme::amber_ink())).child(words)
    });
    [Some(model), stands_in, Some(picker("effort-trigger", "Effort", &effort, Over::Effort(t.clone())))].into_iter().flatten().collect()
}

fn picker(key: &str, label: &str, now: &str, over: Over) -> El {
    select(key.to_owned(), label, now, None).max_w(170.0).shrink().on_press(move |s: &mut State| s.over = Some(over.clone()))
}

/// Where a model is written by its id: Enter and leaving it take it, Escape doesn't.
fn name_field(t: &TaskRef, edit: &TextEdit, hint: &str) -> El {
    let (at, done, key) = (t.clone(), t.clone(), t.clone());
    ui::input(NAME, "Model", hint, edit)
        .font(TextStyle::new(12.0, 400.0).mono().lh(16.0))
        .w(208.0)
        .py(4.0)
        .on_edit_opt(move |s: &mut State| s.composer.draft(&at).naming.as_mut())
        .on_input_key(move |s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            match k.key {
                Key::Enter => named(s, &key),
                Key::Escape => s.composer.draft(&key).naming = None,
                _ => return false,
            }
            tx.focus(crate::composer::owner(&key), false);
            true
        })
        .on_focus_change(move |s: &mut State, on: bool, _: &mut Tx| {
            if !on {
                named(s, &done);
            }
        })
}

fn named(s: &mut State, t: &TaskRef) {
    let Some(edit) = s.composer.draft(t).naming.take() else { return };
    let name = edit.text.trim();
    if s.task(t).is_some_and(|task| task.model.as_deref().unwrap_or_default() != name) {
        set(s, t, "model", if name.is_empty() { Value::Null } else { name.into() });
    }
}

fn set(s: &mut State, t: &TaskRef, what: &str, to: Value) {
    s.update_task(t, json!({ what: to }));
}

fn choice(t: &TaskRef, what: &'static str, id: Option<&str>, label: String, on: bool) -> MenuItem {
    let (t, to) = (t.clone(), id.map_or(Value::Null, Into::into));
    MenuItem::new(label).key(format!("{what}/{}", id.unwrap_or("none"))).radio(on).on_select_tx(move |s: &mut State, _: &mut Tx| {
        s.over = None;
        set(s, &t, what, to.clone());
    })
}

pub fn models_menu(s: &State, t: &TaskRef, layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let config = models::config_of(&s.board, task);
    let all = listed(s, config);
    let now = task.model.as_deref().filter(|m| !m.is_empty());
    let mut options = models::options(config, &all);
    if let Some(own) = now.filter(|m| !options.iter().any(|(id, _)| id == m)) {
        options.push((own.to_owned(), own.to_owned()));
    }
    let first = or_default("Default model", inherited(s, task, config, &all).as_deref());
    let list = Menu::new("model").label("Model").min_width(220.0).item(choice(t, "model", None, first, now.is_none())).separator();
    let list = options.into_iter().fold(list, |list, (id, label)| {
        let on = now == Some(id.as_str());
        list.item(choice(t, "model", Some(&id), label, on))
    });
    let to = t.clone();
    let other = MenuItem::new("Specific model…").key("model/other").on_select_tx(move |s: &mut State, tx: &mut Tx| {
        s.over = None;
        let now = s.task(&to).and_then(|t| t.model.clone()).unwrap_or_default();
        s.composer.draft(&to).naming = Some(TextEdit::new(now));
        tx.focus_when_shown(NAME, true);
    });
    menu(list.separator().item(other), layer);
}

pub fn efforts_menu(s: &State, t: &TaskRef, layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let config = models::config_of(&s.board, task);
    let mut all = models::efforts(config, &listed(s, config), task.model.as_deref().unwrap_or_default());
    all.extend(task.effort.iter().filter(|e| !all.contains(e)).cloned().collect::<Vec<_>>());
    let now = task.effort.as_deref();
    let host = s.host(&task.host_id).and_then(|h| h.settings.default_effort.as_deref());
    let list =
        Menu::new("effort").label("Effort").min_width(200.0).item(choice(t, "effort", None, or_default("Default effort", host), now.is_none())).separator();
    menu(all.into_iter().fold(list, |list, e| list.item(choice(t, "effort", Some(&e), format!("{e} effort"), now == Some(&e)))), layer);
}
