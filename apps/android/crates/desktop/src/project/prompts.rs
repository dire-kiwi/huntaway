//! What the board tells a project's agents, and all it adds to a thread's own (`PromptsTab` of
//! apps/web/src/components/settings/project/tabs.tsx).

use huntaway_client::logic::configs::AGENTS;
use rune::{El, ScrollSpec, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{State, View};
use crate::form;
use crate::reads::Got;
use crate::settings::{group, help};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

pub const DEFAULTS: &str = "host.defaultPrompts";
pub const FIELDS: [&str; 3] = ["start_prompt", "review_prompt", "merge_prompt"];
const SAID: [(&str, &str); 3] = [
    ("Start prompt", "Sent to a task's agent when the task starts (In progress), after its title and description."),
    ("Review prompt", "What a reviewer looks for (In review), when reviews are on. The board adds where the changes are and how to report the verdict."),
    ("Merge prompt", "How the agent merges (Ready for merge). The board adds which branch to merge into which, and moving the task to Done."),
];
const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];

/// `SystemPromptPreview` in packages/contracts/src/project.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Preview {
    text: String,
    runtime: String,
    permission_mode: String,
}

/// The thread whose prompt is shown.
#[derive(Default)]
pub struct Ui {
    scratch: bool,
    labels: Vec<&'static str>,
    worktree: Option<bool>,
    runtime: Option<String>,
    plan: Option<bool>,
    /// What was shown before the last change, until its answer comes.
    before: Option<Preview>,
}

impl View<'_> {
    fn options(&self) -> Value {
        let ui = &self.ui().prompt;
        let mut all = json!({ "type": if ui.scratch { "scratch" } else { "task" }, "labels": ui.labels });
        if !ui.scratch {
            all["worktree"] = self.owns_worktree().into();
        }
        if let Some(runtime) = &ui.runtime {
            all["runtime"] = runtime.as_str().into();
        }
        if let Some(plan) = ui.plan {
            all["permission_mode"] = if plan { "plan" } else { "default" }.into();
        }
        all
    }

    fn owns_worktree(&self) -> bool {
        self.ui().prompt.worktree.unwrap_or(self.p.use_worktrees && self.p.is_git)
    }

    fn system(&self) -> Got<Preview> {
        // What the project is set to is part of it.
        self.s.read_as(&self.p.host_id, "projects.systemPrompt", json!({ "id": self.p.id, "options": self.options() }), None)
    }

    pub(super) fn prompts(&self) -> Vec<El> {
        let defaults = self.s.read(&self.p.host_id, DEFAULTS, Value::Null, None);
        let mut all = Vec::new();
        if let crate::reads::Answer::Got(answer) = &defaults {
            match answer.as_ref() {
                Ok(defaults) => all.extend(FIELDS.into_iter().zip(SAID).map(|(key, (label, about))| self.prompt(key, label, about, &defaults[key]))),
                Err(why) => all.push(ui::error_text(&format!("Couldn't load the default prompts: {}", why.text)).key("why")),
            }
        } else {
            all.push(ui::spinner(14.0, theme::faint()).key("asking"));
        }
        all.push(self.whole());
        all
    }

    fn prompt(&self, key: &'static str, label: &'static str, about: &'static str, default: &Value) -> El {
        let custom = self.edit(key).text != default.as_str().unwrap_or_default();
        let mark = if custom { ui::tag("Custom", theme::accent(), theme::accent().alpha(0.12)) } else { ui::tag("Default", theme::muted(), theme::raised()) };
        let to = default.as_str().unwrap_or_default().to_owned();
        let reset = custom.then(|| {
            ui::button(format!("project/{key}/reset"), "Reset to default", Kind::Ghost, Look::default()).h(22.0).on_press(move |s: &mut State| {
                if let Some(edit) = super::edit_of(s, key) {
                    *edit = rune::TextEdit::new(&to);
                }
            })
        });
        let head = row()
            .w_full()
            .h(22.0)
            .items_center()
            .gap(6.0)
            .child(text(label).font(type_::SMALL).color(theme::muted()))
            .child(help(label, about))
            .child(mark.key("mark"))
            .child(spacer().key("space"))
            .children(reset);
        col().key(format!("prompt/{key}")).w_full().gap(4.0).child(head).child(self.area(key, label, "", 92.0))
    }

    fn whole(&self) -> El {
        let ui = &self.ui().prompt;
        let got = self.system();
        let preview = got.is().map(|p| p.as_ref().clone()).or_else(|| ui.before.clone());
        let runtime = ui.runtime.clone().or_else(|| preview.as_ref().map(|p| p.runtime.clone())).unwrap_or_else(|| "claude".into());
        let shown = preview.clone();
        // What there is stays until there is another.
        let change = move |to: fn(&mut Ui, &str)| {
            let shown = shown.clone();
            move |s: &mut State, id: &str| {
                let ui = &mut s.project_page.prompt;
                ui.before.clone_from(&shown);
                to(ui, id);
            }
        };
        let kinds = form::lines(&[("task", "Task"), ("scratch", "Scratch task")]);
        let kind = form::select("prompt/type", "Type", kinds, if ui.scratch { "scratch" } else { "task" }, change(|ui, id| ui.scratch = id == "scratch"));
        let agents = AGENTS.iter().map(|a| (a.id.to_owned(), a.label.to_owned())).collect();
        let agent = form::select("prompt/agent", "Agent", agents, &runtime, change(|ui, id| ui.runtime = Some(id.to_owned())));
        let labels = LABELS.map(|l| {
            let to = change(|ui, id| {
                let on = ui.labels.contains(&id);
                ui.labels = LABELS.into_iter().filter(|x| if *x == id { !on } else { ui.labels.contains(x) }).collect();
            });
            form::chip(format!("prompt/label/{l}"), l, ui.labels.contains(&l)).on_press(move |s: &mut State| to(s, l))
        });
        let turn = |key: &str, label: &str, on: bool, to: fn(&mut Ui, &str)| {
            let to = change(to);
            form::switch(format!("prompt/{key}"), label, on, true).on_press(move |s: &mut State| to(s, if on { "off" } else { "on" }))
        };
        let own = (!ui.scratch).then(|| turn("worktree", "Own worktree", self.owns_worktree(), |ui, id| ui.worktree = Some(id == "on")));
        let plan = (runtime != "claude").then(|| {
            let on = ui.plan.unwrap_or_else(|| preview.as_ref().is_some_and(|p| p.permission_mode == "plan"));
            turn("plan", "Plan mode", on, |ui, id| ui.plan = Some(id == "on"))
        });
        let picks = row()
            .key("picks")
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(10.0)
            .child(kind.w(130.0))
            .child(agent.w(200.0))
            .child(row().key("labels").role("group").label("Labels").gap(4.0).children(labels))
            .children(own)
            .children(plan);
        let page = match got.refused() {
            Some(why) => ui::error_text(&format!("Couldn't load the system prompt: {why}")).key("refused"),
            None => {
                let said = preview.map_or_else(|| "Loading…".to_owned(), |p| p.text);
                let said = text(said).font(form::MONO).color(theme::muted()).w_full().wrap().selectable(true);
                let page = col().key("prompt/text").role("document").label("System prompt").w_full().max_h(420.0).scroll(ScrollSpec { stick_bottom: false });
                page.padding(12.0).radius(8.0).fill(theme::panel2()).border(1.0, theme::line()).child(said)
            }
        };
        let about = "What the board adds to the agent's own system prompt for a new thread in this project, with the options picked here and the project's saved settings. It's for the project's next task number, with a placeholder title and id, and isn't editable.";
        group("System prompt", Some(about), vec![picks, page])
    }
}
