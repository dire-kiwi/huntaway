//! Who reviews a task's changes and who sums them up, as a list that is written in a form
//! (apps/web/src/components/task/Reviewers.tsx).

use std::rc::Rc;

use huntaway_client::logic::configs::named;
use huntaway_client::logic::profiles::{MOST_REVIEWERS, parse_skills};
use huntaway_client::logic::toolbox::{Global, OfProject};
use huntaway_client::model::{Config, Reviewer};
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde_json::{Value, json};

use crate::composer::growing;
use crate::form::At;
use crate::models::{self, Runs};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// One of them, as it is written.
#[derive(Clone, Debug, Default)]
pub struct Row {
    /// Its login, or nothing for the task's own.
    config: String,
    runs: Runs,
    name: TextEdit,
    skills: TextEdit,
    prompt: TextEdit,
    /// What is in `prompt` is its own, not what every reviewer is told.
    own: bool,
    open: bool,
}

/// Those of a form.
#[derive(Clone, Debug)]
pub struct List {
    /// They sum up, rather than review.
    pub sums: bool,
    pub rows: Vec<Row>,
}

impl Default for List {
    fn default() -> Self {
        Self::of(false, &[])
    }
}

fn or_none(said: &str) -> Option<String> {
    Some(said.trim()).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl List {
    pub fn of(sums: bool, all: &[Reviewer]) -> Self {
        let row = |r: &Reviewer| Row {
            config: r.claude_config_id.clone().unwrap_or_default(),
            runs: Runs::of(r.model.as_deref(), r.effort.as_deref()),
            name: TextEdit::new(r.name.as_deref().unwrap_or_default()),
            skills: TextEdit::new(r.skills.as_deref().unwrap_or_default().join(", ")),
            prompt: TextEdit::new(r.prompt.as_deref().unwrap_or_default()),
            own: r.prompt.is_some(),
            open: sums && r.prompt.is_some(),
        };
        let rows = if all.is_empty() { vec![Row::default()] } else { all.iter().map(row).collect() };
        Self { sums, rows }
    }

    pub fn value(&self) -> Vec<Reviewer> {
        let one = |r: &Row| Reviewer {
            claude_config_id: or_none(&r.config),
            model: r.runs.model.value(),
            effort: r.runs.effort().map(str::to_owned),
            name: or_none(&r.name.text),
            skills: Some(parse_skills(&r.skills.text)).filter(|all| !all.is_empty()),
            prompt: Some(r.prompt.text.clone()).filter(|p| r.own && !p.trim().is_empty()),
        };
        self.rows.iter().map(one).collect()
    }
}

/// What a reviewer can be given beside its login and model: skills by name, and what every one is told.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub skills: Vec<String>,
    pub told: String,
}

/// They are a project's where there is one, whose own prompt is `told`.
pub fn extras(s: &State, host: &str, project: Option<&str>, told: Option<&str>) -> Option<Extras> {
    let defaults = s.read(host, "host.defaultPrompts", Value::Null, None);
    let told = match told.filter(|t| !t.trim().is_empty()) {
        Some(own) => own.to_owned(),
        None => defaults.value()?["review_prompt"].as_str()?.to_owned(),
    };
    let mut skills: Vec<String> = if let Some(id) = project {
        let tools = s.read_as::<OfProject>(host, "agentTools.project", json!({ "project_id": id }), None).is()?.clone();
        tools.skills.iter().chain(tools.global_skills.iter().filter(|k| k.enabled)).map(|k| k.name.clone()).collect()
    } else {
        let tools = s.read_as::<Global>(host, "agentTools.get", Value::Null, None).is()?.clone();
        tools.skills.iter().filter(|k| k.enabled).map(|k| k.name.clone()).collect()
    };
    skills.sort();
    skills.dedup();
    Some(Extras { skills, told })
}

/// Where a list is, and what its lines can be.
pub struct Place<'a> {
    pub key: &'static str,
    pub host: &'a str,
    pub configs: &'a [&'a Config],
    /// The models they have when they pick none, the nearest first.
    pub inherits: &'a [Option<&'a str>],
    pub extras: Option<&'a Extras>,
    pub list: fn(&mut State) -> Option<&mut List>,
}

impl Place<'_> {
    fn at(&self, i: usize) -> impl Fn(&mut State) -> Option<&mut Row> + Clone + 'static {
        let list = self.list;
        move |s| list(s)?.rows.get_mut(i)
    }

    fn picks(&self, s: &State, i: usize, r: &Row, sums: bool, alone: bool) -> El {
        let key = format!("{}/{i}", self.key);
        let config = self.configs.iter().copied().find(|c| c.id == r.config);
        let mut lines = vec![(String::new(), "The task's config".to_owned())];
        lines.extend(self.configs.iter().map(|c| (c.id.clone(), named(c))));
        if config.is_none() && !r.config.is_empty() {
            lines.push((r.config.clone(), "Deleted config (uses the task's)".into()));
        }
        let row_at = self.at(i);
        let login = form::select(&format!("{key}/config"), "Agent config", lines, &r.config, move |s, id| {
            if let Some(r) = row_at(s) {
                // Another agent has other models.
                (r.config, r.runs) = (id.to_owned(), Runs::default());
            }
        });
        let host = s.host(self.host).map(|h| &h.settings);
        let inherits: Vec<Option<&str>> = self.inherits.iter().copied().chain([host.and_then(|h| h.default_model.as_deref())]).collect();
        let row_at = self.at(i);
        let runs: At<Runs> = Rc::new(move |s| Some(&mut row_at(s)?.runs));
        let [model, effort] = models::fields(s, &key, config, &r.runs, &inherits, host.and_then(|h| h.default_effort.as_deref()), runs);
        let list = self.list;
        let what = if sums { "Remove this summarizer" } else { "Remove this reviewer" };
        let remove = (!alone).then(|| {
            ui::icon_button(format!("{key}/remove"), what, &icons::TRASH_2, 28.0).on_press(move |s: &mut State| {
                if let Some(list) = list(s)
                    && i < list.rows.len()
                {
                    list.rows.remove(i);
                }
            })
        });
        let third = |el: El| col().w(0.0).grow(1.0).child(el.w_full());
        row().key("picks").w_full().items_center().gap(6.0).child(third(login)).child(third(model)).child(third(effort)).children(remove)
    }

    /// The names of skills, and those there are to add to them.
    fn skills(&self, i: usize, r: &Row, hint: &str) -> El {
        let key = format!("{}/{i}/skills", self.key);
        let row_at = self.at(i);
        let field = form::input(key.clone(), "Skills it uses", hint, &r.skills).on_edit_opt(move |s: &mut State| Some(&mut row_at(s)?.skills));
        let had = parse_skills(&r.skills.text);
        let more: Vec<(String, String)> =
            self.extras.into_iter().flat_map(|x| &x.skills).filter(|k| !had.contains(k)).map(|k| (k.clone(), k.clone())).collect();
        let row_at = self.at(i);
        let add = (!more.is_empty()).then(|| {
            let lines = std::iter::once((String::new(), "Add a skill…".to_owned())).chain(more).collect();
            form::select(&format!("{key}/add"), "Add a skill", lines, "", move |s, id| {
                let Some(r) = row_at(s).filter(|_| !id.is_empty()) else { return };
                let all: Vec<String> = parse_skills(&r.skills.text).into_iter().chain([id.to_owned()]).collect();
                r.skills = TextEdit::new(all.join(", "));
            })
            .w(130.0)
        });
        row().key("skills").w_full().items_center().gap(6.0).child(col().w(0.0).grow(1.0).child(field)).children(add)
    }

    fn prompt(&self, i: usize, r: &Row, label: &str, hint: &str, told: Option<&str>) -> El {
        let (row_at, changed) = (self.at(i), self.at(i));
        let told = told.map(str::to_owned);
        let field = ui::input(format!("{}/{i}/prompt", self.key), label, hint, &r.prompt)
            .min_h(84.0)
            .on_edit_opt(move |s: &mut State| Some(&mut row_at(s)?.prompt))
            .on_input_change(move |s: &mut State, _: &mut Tx| {
                if let Some(r) = changed(s) {
                    r.own = told.as_ref() != Some(&r.prompt.text);
                }
            });
        growing(field, 8.0, 220.0).key("prompt").w_full()
    }

    fn reviews(&self, i: usize, r: &Row) -> Vec<El> {
        let Some(x) = self.extras else { return Vec::new() };
        let key = format!("{}/{i}", self.key);
        let own = r.own && !r.prompt.text.trim().is_empty();
        let custom = own || !r.skills.text.trim().is_empty();
        let (row_at, told) = (self.at(i), x.told.clone());
        let ink = if custom { theme::accent() } else { theme::muted() };
        let fold = ui::tap(format!("{key}/more"), "Instructions and skills")
            .expanded(r.open)
            .gap(4.0)
            .h(22.0)
            .hover_brightness(1.4)
            .child(ui::icon(if r.open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, ink))
            .child(text("Instructions and skills").font(type_::SMALL).color(ink))
            .on_press(move |s: &mut State| {
                if let Some(r) = row_at(s) {
                    r.open = !r.open;
                    if !r.own {
                        r.prompt = TextEdit::new(&told);
                    }
                }
            });
        let fold = if custom { fold.help("It has instructions or skills of its own") } else { fold };
        let mut all = vec![row().key("fold").child(fold)];
        if r.open {
            let (row_at, told) = (self.at(i), x.told.clone());
            let reset = own.then(|| {
                ui::button(format!("{key}/reset"), "Reset to default", Kind::Ghost, Look::default()).h(22.0).on_press(move |s: &mut State| {
                    if let Some(r) = row_at(s) {
                        (r.own, r.prompt) = (false, TextEdit::new(&told));
                    }
                })
            });
            let small = |said: &str, ink| text(said.to_owned()).font(type_::SMALL).color(ink);
            let head = row()
                .key("head")
                .w_full()
                .h(22.0)
                .items_center()
                .gap(8.0)
                .child(small("What it looks for", theme::muted()))
                .child(small(if own { "Its own" } else { "The default" }, theme::faint()))
                .child(spacer().key("space"))
                .children(reset);
            let about = "The board's skills among them are on in its thread, whether or not they are for the project. Its own change from the next review.";
            let skills = form::field("Skills it uses", Some(about), self.skills(i, r, "e.g. security-review, code-review"));
            let body = col().key("more").w_full().gap(8.0).padding(10.0).radius(8.0).fill(theme::panel2());
            all.push(body.child(head).child(self.prompt(i, r, "What it looks for", "", Some(&x.told))).child(skills));
        }
        all
    }

    fn sums(&self, i: usize, r: &Row) -> Vec<El> {
        let key = format!("{}/{i}", self.key);
        let (row_at, folds) = (self.at(i), self.at(i));
        let name = form::input(format!("{key}/name"), "Name", "Name", &r.name).on_edit_opt(move |s: &mut State| Some(&mut row_at(s)?.name));
        let name = name.help("What to call this summarizer where its summary is shown");
        let title = match (r.open, r.prompt.text.is_empty()) {
            (true, _) => "Hide prompt",
            (false, false) => "Prompt",
            (false, true) => "Add a prompt",
        };
        let fold = ui::button(format!("{key}/more"), title, Kind::Ghost, Look::default()).on_press(move |s: &mut State| {
            if let Some(r) = folds(s) {
                r.open = !r.open;
            }
        });
        let skills = col().w(0.0).grow(1.0).child(self.skills(i, r, "Skills to use, e.g. tldr, changelog"));
        let mut all = vec![row().key("more").w_full().items_center().gap(6.0).child(col().w(120.0).child(name)).child(skills).child(fold)];
        let hint = "How to write the summary. Replaces the board's instructions (what to cover, how long, its format); the board still asks it to end with only the summary.";
        all.extend(r.open.then(|| self.prompt(i, r, "Prompt", hint, None)));
        all
    }

    /// The login, the model and the effort of the first of them, which is all there is.
    pub fn one(&self, s: &State, list: &List) -> Option<El> {
        Some(self.picks(s, 0, list.rows.first()?, list.sums, true))
    }

    pub fn view(&self, s: &State, list: &List) -> El {
        let alone = list.rows.len() == 1;
        let one = |(i, r): (usize, &Row)| {
            let more = if list.sums { self.sums(i, r) } else { self.reviews(i, r) };
            let shape = col().key(format!("{}/{i}", self.key)).w_full().gap(6.0).padding(8.0).radius(8.0).border(1.0, theme::line());
            shape.child(self.picks(s, i, r, list.sums, alone)).children(more)
        };
        let at = self.list;
        let title = if list.sums { "Add summarizer" } else { "Add reviewer" };
        let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
        let add = (list.rows.len() < MOST_REVIEWERS).then(|| {
            let button = ui::button(format!("{}/add", self.key), title, Kind::Ghost, look).on_press(move |s: &mut State| {
                if let Some(list) = at(s) {
                    list.rows.push(Row::default());
                }
            });
            row().key("more-of-them").child(button)
        });
        col().key(self.key).w_full().gap(6.0).children(list.rows.iter().enumerate().map(one)).children(add)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_sent_as_it_came() {
        let all = vec![
            Reviewer { claude_config_id: Some("c".into()), model: Some("opus".into()), effort: Some("low".into()), ..Reviewer::default() },
            Reviewer { name: Some("Short".into()), skills: Some(vec!["tldr".into(), "x".into()]), prompt: Some("Be brief.".into()), ..Reviewer::default() },
        ];
        assert_eq!(List::of(true, &all).value(), all);
        assert_eq!(List::of(false, &[]).value(), [Reviewer::default()], "a task without a reviewer has the default one");
    }

    #[test]
    fn what_every_reviewer_is_told_isnt_its_own() {
        let mut list = List::of(false, &[]);
        list.rows[0].prompt = TextEdit::new("Look for bugs.");
        assert_eq!(list.value()[0].prompt, None);
        list.rows[0].own = true;
        assert_eq!(list.value()[0].prompt.as_deref(), Some("Look for bugs."));
    }
}
