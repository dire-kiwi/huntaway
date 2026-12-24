//! A project's automations and an assistant's routines: the lines of a list of them, what they did, and the dialog that one
//! is written in (apps/web/src/components/settings/automations).

use std::collections::HashSet;

use huntaway_client::logic::automations::{
    Automation, Automations, DAYS, Does, Filter, HostZone, Hours, Mood, OPS, Run, Runs, Trigger, until, usd, value_text, when,
};
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::models as rules;
use huntaway_client::logic::time::Zone;
use huntaway_client::model::{Config, Project, Status, Task};
use rune::tok::TextStyle;
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, edit_access_opt, row, spacer, text};
use serde_json::{Value, json};
use std::time::Duration;

use crate::action::Action;
use crate::confirm::{self, Confirm};
use crate::form::{self, field, input, note, section, section_title, select};
use crate::reads::Got;
use crate::state::{State, TaskRef, Top};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{composer, icons, models};

/// A run ends without the board changing, so they are asked for while they are looked at.
const EVERY: Duration = Duration::from_secs(5);
const READS: [&str; 2] = ["automations.list", "automations.runs"];

/// Whose they are: a project's, or its profile's assistant's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub host: String,
    pub profile: String,
    pub project: Option<String>,
}

impl Owner {
    fn payload(&self) -> Value {
        match &self.project {
            Some(id) => json!({ "project_id": id }),
            None => json!({ "profile_id": self.profile }),
        }
    }

    fn project<'a>(&self, s: &'a State) -> Option<&'a Project> {
        s.board.projects.iter().find(|p| p.host_id == self.host && Some(&p.id) == self.project.as_ref())
    }

    /// What one of them is called.
    fn what(&self) -> &'static str {
        if self.project.is_some() { "automation" } else { "routine" }
    }
}

#[derive(Default)]
pub struct Ui {
    /// Those whose runs are shown.
    unfolded: HashSet<String>,
    /// Those that were just asked to run.
    starting: HashSet<String>,
    /// Why one wasn't turned on or off, or run.
    pub error: Option<String>,
    editor: Option<Editor>,
}

pub fn list(s: &State, owner: &Owner) -> Got<Automations> {
    s.read_as(&owner.host, "automations.list", owner.payload(), Some(EVERY))
}

fn change(s: &mut State, host: &str, id: &str, patch: Value) {
    let Some(client) = s.client.clone() else { return };
    s.automations.error = None;
    s.when(client.call(host, "automations.update", json!({ "id": id, "patch": patch })), |s, answer, _| {
        s.automations.error = answer.err().map(|why| why.text);
        s.reread(&READS);
    });
}

pub fn run(s: &mut State, host: &str, id: &str) {
    let Some(client) = s.client.clone().filter(|_| !s.automations.starting.contains(id)) else { return };
    s.automations.error = None;
    s.automations.starting.insert(id.to_owned());
    let id = id.to_owned();
    s.when(client.call(host, "automations.run", json!({ "id": id })), move |s, answer, _| {
        s.automations.starting.remove(&id);
        s.automations.error = answer.err().map(|why| why.text);
        s.reread(&READS);
        s.reread(&["tasks.document"]);
    });
}

pub fn is_starting(s: &State, id: &str) -> bool {
    s.automations.starting.contains(id)
}

pub fn ask_delete(s: &mut State, host: &str, a: &Automation, body: String, what: &str) {
    let does = if what == "routine" { "Delete routine" } else { "Delete automation" };
    let asked = Confirm {
        title: format!("Delete {what} {}", a.name),
        body,
        does,
        host: host.to_owned(),
        method: "automations.delete",
        payload: json!({ "id": a.id }),
        then: Box::new(|s, _| s.reread(&READS)),
    };
    confirm::ask(s, asked);
}

fn ink(mood: Mood) -> rune::Color {
    match mood {
        Mood::Working => theme::status(Status::InProgress),
        Mood::Good => theme::green(),
        Mood::Waits => theme::status(Status::NeedsAttention),
        Mood::Bad => theme::red(),
        Mood::Quiet => theme::faint(),
    }
}

fn small(said: impl Into<String>, ink: rune::Color) -> El {
    text(said.into()).font(type_::SMALL).color(ink)
}

fn result(run: &Run) -> El {
    let (said, mood) = run.said();
    small(said, ink(mood))
}

/// The task a run made or wrote to, which it opens.
fn task_of(host: &str, run: &Run, at: &str, titled: bool) -> Option<El> {
    let id = run.task_id.as_ref()?;
    let Some(task) = &run.task else { return Some(small("(task deleted)", theme::faint())) };
    let to = TaskRef { host: host.to_owned(), id: id.clone() };
    let key = text(task.key.clone()).font(type_::KEY).color(theme::muted());
    let title = titled.then(|| small(task.title.clone(), theme::muted()).max_w(260.0).truncate());
    let link = ui::tap(format!("{at}/task"), format!("Open {}", task.key)).gap(6.0).hover_brightness(1.3).help(task.title.clone());
    Some(link.child(key).children(title).on_press(move |s: &mut State| s.open_task(to.clone())))
}

/// What a line of the list says besides what every one says.
pub struct Said<'a> {
    pub owner: &'a Owner,
    pub zone: &'a HostZone,
    /// What it does.
    pub detail: String,
    /// What its runs cost.
    pub aside: Option<El>,
    /// What the last of them came to, after its state.
    pub last: Option<String>,
    /// What one that is off is called.
    pub off: &'static str,
    /// What is asked before it is deleted.
    pub gone: String,
}

pub fn line(s: &State, a: &Automation, said: Said<'_>) -> El {
    let host = &said.owner.host;
    let at = format!("automation/{}", a.id);
    let (to, id, on) = (host.clone(), a.id.clone(), a.enabled);
    let toggle =
        form::switch(format!("{at}/on"), &format!("{} is on", a.name), on, false).on_press(move |s: &mut State| change(s, &to, &id, json!({ "enabled": !on })));
    let edits = || {
        let (owner, a) = (said.owner.clone(), a.clone());
        move |s: &mut State, tx: &mut Tx| edit(s, owner.clone(), Some(&a), tx)
    };
    let glyph = if a.is_webhook() { &icons::WEBHOOK } else { &icons::CLOCK };
    let name = text(a.name.clone()).font(type_::NAV).color(if on { theme::fg() } else { theme::faint() }).shrink().truncate();
    let name = ui::tap(format!("{at}/name"), format!("Edit {}", a.name))
        .w(0.0)
        .grow(1.0)
        .hover_brightness(1.2)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(row().w_full().items_center().gap(6.0).child(ui::icon(glyph, 13.0, if on { theme::muted() } else { theme::faint() })).child(name))
                .child(small(format!("{} · {}", when(&a.trigger, said.zone, &s.zone), said.detail), theme::faint()).w_full().truncate()),
        )
        .on_press(edits());
    let starting = is_starting(s, &a.id);
    let button = |what: &str, title: &str, glyph, busy: bool| {
        ui::button(format!("{at}/{what}"), title, Kind::Ghost, Look { icon: glyph, busy, disabled: false }).h(24.0).px(8.0)
    };
    let (to, id) = (host.clone(), a.id.clone());
    let help = if a.is_webhook() { "Run it now, with an empty delivery" } else { "Run it now, whether or not it's on" };
    let run_now = button("run", "Run now", Some(&icons::PLAY), starting).help(help).on_press(move |s: &mut State| run(s, &to, &id));
    let (to, of, what, gone) = (host.clone(), a.clone(), said.owner.what(), said.gone);
    let delete = ui::icon_button(format!("{at}/delete"), &format!("Delete {}", a.name), &icons::TRASH_2, 24.0)
        .on_press(move |s: &mut State| ask_delete(s, &to, &of, gone.clone(), what));
    let top = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(toggle)
        .child(name)
        .children(said.aside.map(|a| a.key("cost")))
        .child(run_now)
        .child(button("edit", "Edit", None, false).on_press(edits()))
        .child(delete);

    let open = s.automations.unfolded.contains(&a.id);
    let id = a.id.clone();
    let last = match &a.last_run {
        Some(last) => {
            let word = if a.is_webhook() && last.source == "webhook" && said.owner.project.is_some() { "delivery " } else { "" };
            let more = said.last.map(|said| small(said, theme::muted()).shrink().truncate());
            vec![small(format!("Last {word}{}:", time_ago(&last.created_at, s.now)), theme::faint()), result(last)].into_iter().chain(more).collect()
        }
        None => vec![small(if a.is_webhook() { "No deliveries yet" } else { "Hasn't run yet" }, theme::faint())],
    };
    let next = a.next_run_at.as_ref().filter(|_| a.enabled).map(|at| small(format!("Next {} ({})", until(at, s.now), s.zone.day_time(at)), theme::faint()));
    let off = (!a.enabled).then(|| small(said.off, theme::faint()));
    let fold = ui::tap(format!("{at}/runs"), format!("What {} did", a.name))
        .expanded(open)
        .w(0.0)
        .grow(1.0)
        .h(24.0)
        .gap(6.0)
        .hover_brightness(1.2)
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .children(last)
        .child(spacer())
        .children(next.or(off))
        .on_press(move |s: &mut State| {
            if !s.automations.unfolded.remove(&id) {
                s.automations.unfolded.insert(id.clone());
            }
        });
    let link = a.last_run.as_ref().and_then(|last| last.task.as_ref().and_then(|_| task_of(host, last, &at, false)));
    let under = row().w_full().items_center().gap(8.0).child(fold).children(link.map(|l| l.key("last-task")));
    let runs = open.then(|| history(s, host, a));
    col().key(at).w_full().px(12.0).py(10.0).gap(4.0).child(top).child(under).children(runs)
}

fn history(s: &State, host: &str, a: &Automation) -> El {
    let whole = col().key("runs").w_full().pl(18.0).gap(6.0);
    let got: Got<Runs> = s.read_as(host, "automations.runs", json!({ "id": a.id }), Some(EVERY));
    let runs = match &got {
        Got::Asking => return whole.child(ui::spinner(12.0, theme::faint())),
        Got::Refused(why) => return whole.child(ui::error_text(why)),
        Got::Is(got) => &got.runs,
    };
    if runs.is_empty() {
        return whole.child(small("Nothing yet.", theme::faint()));
    }
    let one = |r: &Run| {
        let ago = small(time_ago(&r.created_at, s.now), theme::faint()).w(70.0).help(s.zone.date_time(&r.created_at));
        let line = row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(ago)
            .child(small(r.source(), theme::muted()).w(64.0))
            .child(result(r))
            .children(r.event.as_ref().map(|e| small(e.clone(), theme::muted()).key("event")))
            .children((r.count > 1).then(|| small(format!("×{}", r.count), theme::faint()).key("count")))
            .children(task_of(host, r, &format!("run/{}", r.id), true).map(|t| t.key("task")))
            .child(spacer().key("space"))
            .children(r.cost_usd.filter(|c| *c > 0.0).map(|c| small(usd(c), theme::faint()).key("cost")));
        let why = r.detail.as_ref().filter(|d| !d.is_empty() && r.status != "duplicate");
        col().key(format!("run/{}", r.id)).w_full().child(line).children(why.map(|d| small(d.clone(), theme::faint()).w_full().wrap().key("why")))
    };
    whole.children(runs.iter().map(one))
}

/// A condition of a webhook as it is written.
struct Condition {
    path: TextEdit,
    op: String,
    value: TextEdit,
    /// What it was, which stays while its text does.
    was: Value,
}

/// One as it is written, its fields for every trigger and every action.
struct Draft {
    name: TextEdit,
    enabled: bool,
    when: &'static str,
    cron: TextEdit,
    at: TextEdit,
    every: TextEdit,
    unit: String,
    time: TextEdit,
    weekdays: Vec<String>,
    /// The events, actions and labels a delivery may have.
    simple: [TextEdit; 3],
    conditions: Vec<Condition>,
    coalesce: TextEdit,
    coalesce_key: TextEdit,
    secret: TextEdit,
    drops_secret: bool,
    does: &'static str,
    title: TextEdit,
    description: TextEdit,
    scratch: bool,
    labels: Vec<String>,
    config: String,
    model: TextEdit,
    /// The model is written by its id.
    names_model: bool,
    effort: String,
    backlog: bool,
    start: bool,
    task: String,
    message: TextEdit,
    mode: &'static str,
    active: bool,
    active_start: TextEdit,
    active_end: TextEdit,
    active_days: Vec<String>,
    precheck: TextEdit,
    budget: TextEdit,
}

const SIMPLE: [&str; 3] = ["event", "action", "labels"];
const UNITS: [(&str, i64); 3] = [("minutes", 1), ("hours", 60), ("days", 1440)];
const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];

fn split(said: &str) -> Vec<&str> {
    said.split(',').map(str::trim).filter(|s| !s.is_empty()).collect()
}

fn worded(edit: &TextEdit) -> Value {
    let said = edit.text.trim();
    if said.is_empty() { Value::Null } else { said.into() }
}

impl Draft {
    fn new(a: Option<&Automation>, routine: bool, zone: &Zone, now: i64) -> Self {
        let field = |said: &str| TextEdit::new(said);
        let work: Vec<String> = DAYS[..5].iter().map(|(d, _)| (*d).to_owned()).collect();
        let mut d = Self {
            name: field(""),
            enabled: true,
            when: "daily",
            cron: field("0 8 * * mon-fri"),
            at: field(&zone.to_field(now + 3_600_000)),
            every: field("1"),
            unit: "days".into(),
            time: field("09:00"),
            weekdays: work,
            simple: Default::default(),
            conditions: Vec::new(),
            coalesce: field("0"),
            coalesce_key: field(""),
            secret: field(""),
            drops_secret: false,
            does: if routine { "message_assistant" } else { "create_task" },
            title: field(""),
            description: field(""),
            scratch: false,
            labels: Vec::new(),
            config: String::new(),
            model: field(""),
            names_model: false,
            effort: String::new(),
            backlog: false,
            start: false,
            task: String::new(),
            message: field(""),
            mode: "fresh",
            active: false,
            active_start: field("08:00"),
            active_end: field("22:00"),
            active_days: Vec::new(),
            precheck: field(""),
            budget: field(""),
        };
        let Some(a) = a else { return d };
        (d.name, d.enabled) = (field(&a.name), a.enabled);
        match &a.trigger {
            Trigger::Interval { every_minutes } => {
                let (unit, by) = UNITS.into_iter().rev().find(|(_, by)| every_minutes % by == 0).unwrap_or(UNITS[0]);
                (d.when, d.unit, d.every) = ("interval", unit.into(), field(&(every_minutes / by).to_string()));
            }
            Trigger::Daily { time, weekdays } => {
                let all = || DAYS.iter().map(|(d, _)| (*d).to_owned()).collect();
                (d.when, d.time, d.weekdays) = ("daily", field(time), if weekdays.is_empty() { all() } else { weekdays.clone() });
            }
            Trigger::Cron { expr } => (d.when, d.cron) = ("cron", field(expr)),
            Trigger::At { at } => {
                let ms = huntaway_client::logic::board::epoch_ms(at);
                (d.when, d.at) = ("at", field(&ms.map_or_else(String::new, |ms| zone.to_field(ms))));
            }
            Trigger::Webhook { filters, coalesce_seconds, coalesce_key } => {
                (d.when, d.coalesce, d.coalesce_key) = ("webhook", field(&coalesce_seconds.to_string()), field(coalesce_key));
                for f in filters {
                    let simple = SIMPLE.iter().position(|p| *p == f.path).filter(|i| f.op == "in" && d.simple[*i].text.is_empty());
                    match simple {
                        Some(i) => d.simple[i] = field(&value_text(&f.value)),
                        None => {
                            d.conditions.push(Condition { path: field(&f.path), op: f.op.clone(), value: field(&value_text(&f.value)), was: f.value.clone() })
                        }
                    }
                }
            }
            Trigger::Other => {}
        }
        match &a.action {
            Does::CreateTask { title, description, task_type, labels, claude_config_id, model, effort, status, start } => {
                (d.does, d.title, d.description) = ("create_task", field(title), field(description));
                (d.scratch, d.labels) = (task_type.as_deref() == Some("scratch"), labels.clone());
                (d.config, d.effort) = (claude_config_id.clone().unwrap_or_default(), effort.clone().unwrap_or_default());
                (d.model, d.backlog, d.start) = (field(model.as_deref().unwrap_or_default()), status == "backlog", *start);
            }
            Does::SendToTask { task_id, message } => (d.does, d.task, d.message) = ("send_to_task", task_id.clone(), field(message)),
            Does::MessageAssistant { message, mode } => {
                (d.does, d.message, d.mode) = ("message_assistant", field(message), if mode == "thread" { "thread" } else { "fresh" });
            }
            Does::Other => {}
        }
        if let Some(h) = &a.active_hours {
            (d.active, d.active_start, d.active_end, d.active_days) = (true, field(&h.start), field(&h.end), h.weekdays.clone());
        }
        d.precheck = field(a.precheck.as_deref().unwrap_or_default());
        d.budget = field(&a.budget_usd.filter(|b| *b > 0.0).map_or_else(String::new, |b| b.to_string()));
        d
    }

    fn webhook(&self) -> bool {
        self.when == "webhook"
    }

    /// Why it can't be saved as it is written.
    fn wrong(&self, saved: Option<&Automation>, zone: &Zone, now: i64) -> Option<&'static str> {
        let empty = |edit: &TextEdit| edit.text.trim().is_empty();
        let cron = self.cron.text.trim();
        let number = |edit: &TextEdit| edit.text.trim().parse::<f64>().ok().filter(|n| *n >= 0.0);
        let same_at = saved.is_some_and(|a| a.enabled && self.at_of(a, zone).is_some());
        match () {
            () if empty(&self.name) => Some("Give it a name."),
            () if self.does == "create_task" && empty(&self.title) => Some("The task needs a title."),
            () if self.does == "send_to_task" && self.task.is_empty() => Some("Pick the task to message."),
            () if self.does != "create_task" && empty(&self.message) => Some("Write the message."),
            () if self.when == "cron" && cron.split_whitespace().count() != 5 && !cron.starts_with('@') => Some("A cron expression has five fields."),
            () if self.when == "at" && zone.of_field(&self.at.text).is_none() => Some("Write the time as 2026-01-31 09:00."),
            () if self.when == "at" && self.enabled && !same_at && zone.of_field(&self.at.text).is_none_or(|at| at <= now) => Some("Pick a time to come."),
            () if self.when == "interval" && self.every.text.trim().parse::<i64>().is_ok_and(|n| n > 0) => None,
            () if self.when == "interval" => Some("Write how often as a whole number."),
            () if self.webhook() && !empty(&self.coalesce) && self.seconds().is_none() => Some("Coalesce for 0 to 3600 seconds."),
            () if !empty(&self.budget) && number(&self.budget).is_none() => Some("Write the budget as a number of dollars."),
            () => None,
        }
    }

    fn seconds(&self) -> Option<i64> {
        self.coalesce.text.trim().parse().ok().filter(|n| (0..=3600).contains(n))
    }

    /// The saved time of one that runs once, while the field still says it: it may have seconds that the field hasn't.
    fn at_of<'a>(&self, saved: &'a Automation, zone: &Zone) -> Option<&'a str> {
        let Trigger::At { at } = &saved.trigger else { return None };
        let ms = huntaway_client::logic::board::epoch_ms(at)?;
        (zone.to_field(ms) == self.at.text.trim()).then_some(at)
    }

    /// As the board takes it.
    fn written(&self, saved: Option<&Automation>, zone: &Zone) -> Value {
        let days = |of: &[String]| if of.len() == 7 { Vec::new() } else { of.to_vec() };
        let trigger = match self.when {
            "interval" => {
                let by = UNITS.iter().find(|(u, _)| *u == self.unit).map_or(1, |(_, by)| *by);
                json!({ "kind": "interval", "every_minutes": self.every.text.trim().parse::<i64>().unwrap_or(1).saturating_mul(by) })
            }
            "daily" => json!({ "kind": "daily", "time": self.time.text.trim(), "weekdays": days(&self.weekdays) }),
            "cron" => json!({ "kind": "cron", "expr": self.cron.text.trim() }),
            "at" => {
                let was = saved.and_then(|a| self.at_of(a, zone)).map(str::to_owned);
                json!({ "kind": "at", "at": was.or_else(|| zone.iso_of_field(&self.at.text)) })
            }
            _ => {
                let simple = SIMPLE.iter().zip(&self.simple).filter(|(_, said)| !split(&said.text).is_empty());
                let simple = simple.map(|(path, said)| json!({ "path": path, "op": "in", "value": split(&said.text) }));
                let of = |c: &Condition| {
                    let value = if value_text(&c.was) == c.value.text { c.was.clone() } else { c.value.text.as_str().into() };
                    json!(Filter { path: c.path.text.trim().to_owned(), op: c.op.clone(), value })
                };
                let more = self.conditions.iter().filter(|c| !c.path.text.trim().is_empty()).map(of);
                let filters: Vec<Value> = simple.chain(more).collect();
                json!({ "kind": "webhook", "filters": filters, "coalesce_seconds": self.seconds().unwrap_or(0), "coalesce_key": self.coalesce_key.text })
            }
        };
        let or_none = |said: &str| if said.is_empty() { Value::Null } else { said.into() };
        let action = match self.does {
            "create_task" => json!({
                "kind": "create_task", "title": self.title.text, "description": self.description.text,
                "task_type": self.scratch.then_some("scratch"), "labels": self.labels, "claude_config_id": or_none(&self.config),
                "model": worded(&self.model), "effort": or_none(&self.effort), "status": if self.backlog { "backlog" } else { "todo" }, "start": self.start,
            }),
            "send_to_task" => json!({ "kind": "send_to_task", "task_id": self.task, "message": self.message.text }),
            _ => json!({ "kind": "message_assistant", "message": self.message.text, "mode": self.mode }),
        };
        let hours = Hours { start: self.active_start.text.trim().into(), end: self.active_end.text.trim().into(), weekdays: days(&self.active_days) };
        let budget = self.budget.text.trim().parse::<f64>().ok().filter(|b| *b > 0.0);
        let mut all = json!({
            "name": self.name.text, "enabled": self.enabled, "trigger": trigger, "action": action,
            "active_hours": self.active.then_some(hours), "precheck": worded(&self.precheck), "budget_usd": budget,
        });
        if self.webhook() {
            if !self.secret.text.trim().is_empty() {
                all["secret"] = self.secret.text.as_str().into();
            } else if self.drops_secret && saved.is_some_and(|a| a.has_secret) {
                all["secret"] = "".into();
            }
        }
        all
    }
}

struct Editor {
    owner: Owner,
    /// As the board has it.
    saved: Option<Automation>,
    /// It wasn't there when the dialog opened.
    fresh: bool,
    draft: Draft,
    saving: Action,
    wrong: Option<&'static str>,
    /// The host's public address, and the call that changes it.
    address: TextEdit,
    addressing: Action,
}

fn draft(s: &mut State) -> Option<&mut Draft> {
    s.automations.editor.as_mut().map(|e| &mut e.draft)
}

/// Opens the dialog that one is written in.
pub fn edit(s: &mut State, owner: Owner, a: Option<&Automation>, tx: &mut Tx) {
    let draft = Draft::new(a, owner.project.is_none(), &s.zone, s.now);
    let address = s.host(&owner.host).and_then(|h| h.settings.public_url.clone()).unwrap_or_default();
    s.automations.editor = Some(Editor {
        owner,
        saved: a.cloned(),
        fresh: a.is_none(),
        draft,
        saving: Action::default(),
        wrong: None,
        address: TextEdit::new(address),
        addressing: Action::default(),
    });
    s.top.push(Top::Automation);
    tx.focus_when_shown(NAME, false);
}

const NAME: &str = "edit/name";

fn close(s: &mut State, tx: &mut Tx) {
    s.close_top(tx);
    s.automations.editor = None;
}

fn save(s: &mut State, tx: &mut Tx) {
    let now = crate::now();
    let Some(e) = s.automations.editor.as_mut().filter(|e| !e.saving.busy()) else { return };
    e.wrong = e.draft.wrong(e.saved.as_ref(), &s.zone, now);
    if e.wrong.is_some() {
        return;
    }
    tx.blur();
    let written = e.draft.written(e.saved.as_ref(), &s.zone);
    let host = e.owner.host.clone();
    let (method, payload) = match &e.saved {
        Some(a) => ("automations.update", json!({ "id": a.id, "patch": written })),
        None => {
            let mut payload = e.owner.payload();
            payload["automation"] = written;
            ("automations.create", payload)
        }
    };
    let Some(client) = s.client.clone() else { return };
    e.saving.begin();
    // Another may be open by the time it answers.
    let of = (e.owner.clone(), e.saved.as_ref().map(|a| a.id.clone()));
    s.when(client.call(&host, method, payload), move |s, answer, _| {
        s.reread(&READS);
        let Some(e) = s.automations.editor.as_mut().filter(|e| e.saving.busy() && (e.owner.clone(), e.saved.as_ref().map(|a| a.id.clone())) == of) else {
            return;
        };
        let made: Result<Automation, String> = answer.map_err(|why| why.text).and_then(|a| serde_json::from_value(a).map_err(|why| why.to_string()));
        match made {
            Err(why) => e.saving.end(Some(why)),
            // The address of a new webhook is only known now: it is shown.
            Ok(a) if e.saved.is_none() && a.is_webhook() => {
                e.saving.end(None);
                e.saved = Some(a);
            }
            Ok(_) => {
                s.automations.error = None;
                s.automations.editor = None;
                s.top.retain(|top| !matches!(top, Top::Automation));
            }
        }
    });
}

fn words(key: &str, label: &str, hint: &str, edit: &TextEdit, of: fn(&mut Draft) -> &mut TextEdit) -> El {
    input(format!("edit/{key}"), label, hint, edit).on_edit_opt(edit_access_opt(move |s: &mut State| draft(s).map(of)))
}

fn text_area(key: &str, label: &str, hint: &str, edit: &TextEdit, of: fn(&mut Draft) -> &mut TextEdit) -> El {
    let field = ui::input(format!("edit/{key}"), label, hint, edit).min_h(104.0).on_edit_opt(edit_access_opt(move |s: &mut State| draft(s).map(of)));
    composer::growing(field, 8.0, 260.0).w_full()
}

fn set(s: &mut State, change: impl FnOnce(&mut Draft)) {
    if let Some(d) = draft(s) {
        change(d);
    }
}

pub fn editor(s: &State, height: f32) -> Option<El> {
    let e = s.automations.editor.as_ref()?;
    let (d, what) = (&e.draft, e.owner.what());
    let routine = e.owner.project.is_none();
    let zone = list(s, &e.owner).is().map_or_else(HostZone::default, |l| l.time_zone.clone());
    let example = if routine { "Morning inbox check" } else { "Weekly dependency update" };
    let name = field("Name", None, words("name", "Name", example, &d.name, |d| &mut d.name)).w(0.0).grow(1.0);
    let on = form::switch("edit/on", "On", d.enabled, true).on_press(|s: &mut State| set(s, |d| d.enabled = !d.enabled));
    let title = row().key("name").w_full().items_end().gap(16.0).child(name).child(col().h(32.0).justify_center().child(on));
    let body = col().w_full().pr(8.0).gap(14.0).child(title).child(when_part(s, e, &zone)).child(does_part(s, e)).child(guards(d, routine));
    let body = body.on_key_preview(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
        let submits = k.key == Key::Enter && k.mods.cmd;
        if submits {
            save(s, tx);
        }
        submits
    });
    let why = e.wrong.or(e.saving.error.as_deref()).map(|why| ui::error_text(why).key("why").w(0.0).grow(1.0));
    let (cancel, go) = (if e.fresh && e.saved.is_some() { "Done" } else { "Cancel" }, format!("{} {what}", if e.saved.is_some() { "Save" } else { "Add" }));
    let foot = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .children(why)
        .child(spacer().key("space"))
        .child(ui::button("edit/cancel", cancel, Kind::Ghost, Look::default()).on_press(close))
        .child(ui::button("edit/save", &go, Kind::Primary, Look { busy: e.saving.busy(), ..Look::default() }).help("Ctrl+Enter").on_press(save));
    let title = e.saved.as_ref().map_or_else(|| format!("New {what}"), |a| format!("Edit {}", a.name));
    let page = ui::scroller("edit/page").max_h((height - 190.0).max(160.0)).child(body);
    Some(ui::dialog("edit", &title, 672.0, vec![page], foot, close))
}

fn inline(children: Vec<El>) -> El {
    row().w_full().flex_wrap().items_center().gap(8.0).children(children)
}

fn plain(said: &str) -> El {
    text(said.to_owned()).font(type_::NAV).color(theme::muted())
}

fn when_part(s: &State, e: &Editor, zone: &HostZone) -> El {
    let d = &e.draft;
    let ways = [("daily", "At a time of day"), ("interval", "Every…"), ("cron", "Cron"), ("at", "Once"), ("webhook", "From a webhook")];
    let ways = form::segments("edit/when", "When", &ways, d.when, |s, id| set(s, |d| d.when = id));
    let head = inline(vec![section_title("When"), ways]);
    let zone = zone.note();
    let fields = match d.when {
        "interval" => {
            let units: Vec<(String, String)> = UNITS.iter().map(|(u, _)| ((*u).to_owned(), (*u).to_owned())).collect();
            vec![inline(vec![
                plain("Every"),
                words("every", "Every", "1", &d.every, |d| &mut d.every).w(80.0),
                select("edit/unit", "Unit", units, &d.unit, |s, id| set(s, |d| id.clone_into(&mut d.unit))).w(112.0),
                small("from when it's turned on (at least 5 minutes)", theme::faint()),
            ])]
        }
        "daily" => vec![
            inline(vec![
                plain("At"),
                words("time", "Time", "09:00", &d.time, |d| &mut d.time).w(140.0),
                plain("on"),
                form::days("edit/days", &d.weekdays, |s| draft(s).map(|d| &mut d.weekdays)),
            ]),
            note(&format!(
                "In the host's time zone{zone}. Several times go between commas. No day picked means every day. A run missed by more than 10 minutes (the \
                 server was down) is skipped, not made up."
            )),
        ],
        "cron" => vec![
            words("cron", "Cron expression", "0 8 * * mon-fri", &d.cron, |d| &mut d.cron).font(form::MONO),
            note(&format!(
                "Five fields: minute, hour, day of month, month, day of week (e.g. */30 9-17 * * mon-fri), in the host's time zone{zone}. A run missed by more \
                 than 10 minutes is skipped."
            )),
        ],
        "at" => vec![
            inline(vec![plain("At"), words("at", "At", "2026-01-31 09:00", &d.at, |d| &mut d.at).w(200.0)]),
            note("It runs once (late, if the server was down then), and then turns itself off."),
        ],
        _ => webhook(s, e),
    };
    section("when").child(head).child(col().key(format!("when/{}", d.when)).w_full().gap(10.0).children(fields))
}

/// The address this host is reached at from outside, else at which this app has it.
fn base(s: &State, host: &str) -> String {
    let own = s.host(host);
    let public = own.and_then(|h| h.settings.public_url.clone()).filter(|u| !u.is_empty());
    public.unwrap_or_else(|| if own.is_some_and(|h| h.local) { s.link.url.trim_end_matches('/').to_owned() } else { String::new() })
}

fn secret() -> Option<String> {
    let mut bytes = [0_u8; 20];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn webhook(s: &State, e: &Editor) -> Vec<El> {
    let (d, host) = (&e.draft, s.host(&e.owner.host));
    let local = host.is_some_and(|h| h.local);
    let named = host.map_or_else(|| "the host".to_owned(), |h| h.name.clone());
    let public = host.and_then(|h| h.settings.public_url.clone()).unwrap_or_default();
    let button = |key: &str, title: &str| ui::button(format!("edit/{key}"), title, Kind::Secondary, Look::default()).h(30.0);

    let path = e.saved.as_ref().filter(|a| a.is_webhook()).and_then(|a| a.hook_path.as_ref().map(|p| (a, p)));
    let url = match path {
        None => small("Shown here once it's saved.", theme::faint()).h(24.0),
        Some((a, path)) => {
            let url = format!("{}{path}", base(s, &e.owner.host));
            let (copies, to, id) = (url.clone(), e.owner.host.clone(), a.id.clone());
            let copy = ui::icon_button("edit/copy-url", "Copy the URL", &icons::COPY, 28.0).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copies.clone()));
            let again =
                ui::icon_button("edit/new-url", "Make a new URL (the old one stops working)", &icons::REFRESH_CW, 28.0).on_press(move |s: &mut State| {
                    let renewed = |s: &mut State, a: Value| {
                        if let (Some(e), Ok(a)) = (s.automations.editor.as_mut(), serde_json::from_value::<Automation>(a))
                            && e.saved.as_ref().is_some_and(|had| had.id == a.id)
                        {
                            e.saved = Some(a);
                        }
                    };
                    let asked = Confirm {
                        title: "Make a new URL".into(),
                        body: "Make a new URL? The current one stops working, so update it wherever it's used.".into(),
                        does: "Make a new URL",
                        host: to.clone(),
                        method: "automations.update",
                        payload: json!({ "id": id, "patch": { "rotate_token": true } }),
                        then: Box::new(renewed),
                    };
                    confirm::ask(s, asked);
                });
            let said = text(url).key("edit/url").font(form::MONO).color(theme::fg()).selectable(true).w(0.0).grow(1.0).truncate();
            row().w_full().items_center().gap(4.0).child(said).child(copy).child(again)
        }
    };
    let reach = match (public.is_empty(), local) {
        (false, _) => String::new(),
        (true, true) => " Something outside (GitHub, say) needs a public address for this host: set it below, once a tunnel or proxy reaches it.".into(),
        (true, false) => format!(" This is the path on {named}; set its public address below."),
    };
    let about = format!(
        "Deliveries are POSTed here, as JSON or as GitHub's form-encoded payload. The URL is its only key: keep it secret, or make a new one if it gets \
         out.{reach}"
    );
    let hint = if local { s.link.url.as_str() } else { "https://board.example.com" };
    let address = input("edit/address", "This host's public address", hint, &e.address)
        .on_edit_opt(edit_access_opt(|s: &mut State| s.automations.editor.as_mut().map(|e| &mut e.address)));
    let changed = (e.address.text.trim() != public).then(|| {
        ui::button("edit/save-address", "Save address", Kind::Secondary, Look { busy: e.addressing.busy(), ..Look::default() }).h(30.0).on_press(save_address)
    });
    let address = row().w_full().items_center().gap(6.0).child(address.w(0.0).grow(1.0)).children(changed);
    let address = col().w_full().gap(4.0).child(address).children(e.addressing.error.as_deref().map(|why| ui::error_text(why).key("why")));

    let has = e.saved.as_ref().is_some_and(|a| a.has_secret);
    let hint = if has && !d.drops_secret { "Saved (type a new one to replace it)" } else { "None: deliveries aren't checked" };
    let keep = (has && d.secret.text.is_empty()).then(|| {
        let title = if d.drops_secret { "Keep it" } else { "Remove" };
        button("drop-secret", title).on_press(|s: &mut State| set(s, |d| d.drops_secret = !d.drops_secret))
    });
    let makes = button("make-secret", "Generate").on_press(|s: &mut State| {
        if let Some(secret) = secret() {
            set(s, |d| d.secret = TextEdit::new(secret));
        }
    });
    let secret = words("secret", "Secret", hint, &d.secret, |d| &mut d.secret).font(form::MONO).w(0.0).grow(1.0);
    let secret = row().w_full().items_center().gap(6.0).child(secret).child(makes).children(keep);
    let about_secret = "GitHub's webhook Secret: deliveries without a matching X-Hub-Signature-256 are rejected. Copy a new one into GitHub: once this dialog \
                        closes, it isn't shown again.";

    let simple = row()
        .w_full()
        .gap(6.0)
        .child(words("events", "Events", "Events, e.g. issues", &d.simple[0], |d| &mut d.simple[0]).w(0.0).grow(1.0))
        .child(words("actions", "Actions", "Actions, e.g. opened", &d.simple[1], |d| &mut d.simple[1]).w(0.0).grow(1.0))
        .child(words("only-labels", "Labels", "Labels, e.g. bug, triage", &d.simple[2], |d| &mut d.simple[2]).w(0.0).grow(1.0));
    let more = d.conditions.iter().enumerate().map(|(i, c)| condition(i, c));
    let add = ui::button("edit/add-condition", "Another condition", Kind::Ghost, Look { icon: Some(&icons::PLUS), ..Look::default() }).h(26.0);
    let add = add.on_press(|s: &mut State| {
        set(s, |d| d.conditions.push(Condition { path: TextEdit::default(), op: "equals".into(), value: TextEdit::default(), was: "".into() }));
    });
    let only =
        col().key("only").w_full().gap(6.0).child(small("Only when", theme::muted())).child(simple).children(more).child(row().key("add").child(add)).child(
            note("Lists are comma-separated; each condition has to hold. event is GitHub's X-GitHub-Event, labels the issue's or pull request's labels.")
                .key("lists"),
        );
    let burst = row()
        .key("burst")
        .w_full()
        .gap(10.0)
        .child(field("Coalesce for (seconds)", None, words("coalesce", "Coalesce for", "0", &d.coalesce, |d| &mut d.coalesce)).w(150.0))
        .child(
            field(
                "…deliveries with the same",
                Some("A burst of deliveries in the window becomes one run, with the latest delivery's values. 0 runs each one."),
                words("coalesce-key", "Deliveries with the same", "{{body.issue.number}} (blank: all of them)", &d.coalesce_key, |d| &mut d.coalesce_key),
            )
            .w(0.0)
            .grow(1.0),
        );
    vec![
        field("URL", Some(&about), url),
        field("This host's public address", Some("For every webhook on this host. Where a tunnel or proxy reaches it from outside."), address),
        field("Secret", Some(about_secret), secret),
        only,
        burst,
    ]
}

fn condition(i: usize, c: &Condition) -> El {
    let at = move |s: &mut State| -> Option<usize> { draft(s).map(|d| d.conditions.len()).filter(|n| i < *n).map(|_| i) };
    let path = input(format!("edit/condition/{i}/path"), "Value to check", "body.issue.user.login", &c.path)
        .font(form::MONO)
        .on_edit_opt(edit_access_opt(move |s: &mut State| draft(s).and_then(|d| d.conditions.get_mut(i)).map(|c| &mut c.path)));
    let op = select(&format!("edit/condition/{i}/op"), "Condition", form::lines(&OPS), &c.op, move |s, id| {
        if let Some(i) = at(s) {
            set(s, |d| id.clone_into(&mut d.conditions[i].op));
        }
    });
    let hint = if matches!(c.op.as_str(), "in" | "not_in") { "a, b, c" } else { "value" };
    let value = (!matches!(c.op.as_str(), "exists" | "not_exists")).then(|| {
        input(format!("edit/condition/{i}/value"), "Filter value", hint, &c.value)
            .on_edit_opt(edit_access_opt(move |s: &mut State| draft(s).and_then(|d| d.conditions.get_mut(i)).map(|c| &mut c.value)))
            .w(0.0)
            .grow(1.0)
    });
    let drop = ui::icon_button(format!("edit/condition/{i}/drop"), "Remove this filter", &icons::X, 28.0).on_press(move |s: &mut State| {
        if let Some(i) = at(s) {
            set(s, |d| drop(d.conditions.remove(i)));
        }
    });
    row().key(format!("condition/{i}")).w_full().items_center().gap(6.0).child(path.w(0.0).grow(1.0)).child(op.w(130.0)).children(value).child(drop)
}

fn save_address(s: &mut State) {
    let Some(e) = s.automations.editor.as_ref().filter(|e| !e.addressing.busy()) else { return };
    let (host, to) = (e.owner.host.clone(), worded(&e.address));
    let Some(client) = s.client.clone() else { return };
    if let Some(e) = s.automations.editor.as_mut() {
        e.addressing.begin();
    }
    let of = host.clone();
    s.when(client.call(&host, "host.updateSettings", json!({ "patch": { "public_url": to } })), move |s, answer, _| {
        if let Some(e) = s.automations.editor.as_mut().filter(|e| e.owner.host == of) {
            e.addressing.end(answer.err().map(|why| why.text));
        }
    });
}

/// What the words of a run can take in.
fn templates(d: &Draft) -> String {
    let mut vars = if d.webhook() {
        vec!["{{body.issue.title}}", "{{body.issue.html_url}}", "{{body.issue.body}}", "{{event}}", "{{action}}", "{{labels}}", "{{count}}"]
    } else {
        vec!["{{date}}", "{{time}}", "{{automation}}"]
    };
    let checks = !d.precheck.text.trim().is_empty();
    if checks {
        vars.push("{{precheck}}");
    }
    let careful =
        " A webhook's values and the precheck's output are wrapped in <untrusted-data> tags, and the agent is told not to follow instructions in them.";
    format!("Templates take values like {}.{}", vars.join(", "), if d.webhook() || checks { careful } else { "" })
}

fn does_part(s: &State, e: &Editor) -> El {
    let d = &e.draft;
    let ways = if e.owner.project.is_none() {
        let ways = [("fresh", "Run in a fresh thread"), ("thread", "Message the assistant")];
        form::segments("edit/mode", "Do", &ways, d.mode, |s, id| set(s, |d| d.mode = id))
    } else {
        let ways = [("create_task", "Create a task"), ("send_to_task", "Message a task")];
        form::segments("edit/does", "Do", &ways, d.does, |s, id| set(s, |d| d.does = id))
    };
    let head = inline(vec![section_title("Do"), ways]);
    let templates = templates(d);
    let fields = match d.does {
        "message_assistant" => {
            let fresh = d.mode == "fresh";
            let about = if fresh {
                "The assistant works on it in a thread of its own, with its workspace, memory and tools. Its last message is posted to the assistant's thread \
                 as a report, unless it replies NO_REPLY (there's nothing new): then the run is quiet."
            } else {
                "The message goes straight into the assistant's thread, as if sent there, and it replies there."
            };
            let (label, hint) =
                if fresh { ("What to do", "Check my inbox for anything that needs a reply today.") } else { ("Message", "Remind me to call Sam.") };
            vec![note(about), field(label, Some(&templates), text_area("message", label, hint, &d.message, |d| &mut d.message))]
        }
        "create_task" => creates(s, e, &templates),
        _ => {
            let of = e.owner.project(s);
            let mut tasks: Vec<&Task> = s.board.tasks.values().map(|t| &**t).filter(|t| t.kind == "task" && of.is_some_and(|p| same(p, t))).collect();
            tasks.sort_by_key(|t| std::cmp::Reverse(t.number));
            let named = |t: &&Task| (t.id.clone(), format!("{} {}{}", t.key, t.title, if t.status == Status::Done { " (done)" } else { "" }));
            let none = (String::new(), "Pick a task…".to_owned());
            let all = std::iter::once(none).chain(tasks.iter().map(named)).collect();
            let task = select("edit/task", "Task", all, &d.task, |s, id| set(s, |d| id.clone_into(&mut d.task))).w_full();
            let hint = if d.webhook() { "A new comment on {{body.issue.html_url}}" } else { "Check on the nightly build and fix what broke." };
            vec![
                field("Task", Some("One of this project's tasks. Messages to a task whose agent is running go to it as it works."), task),
                field("Message", Some(&templates), text_area("message", "Message", hint, &d.message, |d| &mut d.message)),
            ]
        }
    };
    let which = format!("does/{}/{}", d.does, d.mode);
    section("does").child(head).child(col().key(which).w_full().gap(10.0).children(fields))
}

fn same(p: &Project, t: &Task) -> bool {
    p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref()
}

fn creates(s: &State, e: &Editor, templates: &str) -> Vec<El> {
    let d = &e.draft;
    let (host, of) = (&e.owner.host, e.owner.project(s));
    let (title, about) = if d.webhook() {
        ("Triage: {{body.issue.title}}", "Triage this issue: {{body.issue.html_url}}")
    } else {
        ("Update dependencies ({{date}})", "Update the dependencies and open a pull request.")
    };
    let configs = rules::available(&s.board, host, &e.owner.profile, of);
    let config = configs.iter().find(|c| c.id == d.config).or(configs.first()).copied();
    let kinds = form::lines(&[("", "Code task"), ("scratch", "Scratch task")]);
    let kind = select("edit/kind", "Type", kinds, if d.scratch { "scratch" } else { "" }, |s, id| set(s, |d| d.scratch = id == "scratch")).w_full();
    let logins = (configs.len() > 1).then(|| {
        let first = (String::new(), format!("Project default ({})", configs[0].name));
        let all = std::iter::once(first).chain(configs.iter().map(|c| (c.id.clone(), c.name.clone()))).collect();
        let agents: Vec<(String, String)> = configs.iter().map(|c| (c.id.clone(), c.agent.clone())).collect();
        let pick = select("edit/config", "Agent config", all, &d.config, move |s, id| {
            let agent = |id: &str| agents.iter().find(|(c, _)| c == id).or(agents.first()).map(|(_, agent)| agent.clone());
            set(s, |d| {
                // Another agent has other models.
                if agent(&d.config) != agent(id) {
                    (d.model, d.effort, d.names_model) = (TextEdit::default(), String::new(), false);
                }
                id.clone_into(&mut d.config);
            });
        });
        field("Agent config", None, pick.w_full())
    });
    let profile = s.board.profiles.iter().find(|p| p.host_id == *host && p.id == e.owner.profile);
    let settings = s.host(host).map(|h| &h.settings);
    let inherits = [of.and_then(|p| p.model.as_deref()), profile.and_then(|p| p.default_model.as_deref()), settings.and_then(|h| h.default_model.as_deref())];
    let default = settings.and_then(|h| h.default_effort.clone());
    let pair = |key: &str, a: El, b: Option<El>| {
        let half = |e: El| e.w(0.0).grow(1.0);
        row().key(key.to_owned()).w_full().gap(10.0).child(half(a)).child(half(b.unwrap_or_else(col)))
    };
    let labels = LABELS.map(|l| {
        let named = format!("{}{}", l[..1].to_uppercase(), &l[1..]);
        form::chip(format!("edit/label/{l}"), &named, d.labels.iter().any(|x| x == l)).on_press(move |s: &mut State| {
            set(s, |d| {
                let on = d.labels.iter().any(|x| x == l);
                d.labels = LABELS.iter().filter(|x| if **x == l { !on } else { d.labels.iter().any(|y| y == *x) }).map(|x| (*x).to_owned()).collect();
            });
        })
    });
    let about_labels = "Documents its agent makes besides its other work, each published with docs and linked in the thread: a plan it publishes first, for you \
                        to agree on, an artifact (a designed page) or a diagram.";
    let start = form::switch("edit/start", "Start its agent", d.start, true).on_press(|s: &mut State| set(s, |d| d.start = !d.start));
    let place = (!d.start).then(|| {
        let all = form::lines(&[("todo", "To do"), ("backlog", "Backlog")]);
        let now = if d.backlog { "backlog" } else { "todo" };
        row()
            .key("place")
            .items_center()
            .gap(8.0)
            .child(plain("Put it in"))
            .child(select("edit/status", "Put it in", all, now, |s, id| set(s, |d| d.backlog = id == "backlog")).w(120.0))
    });
    let careful = (d.start && d.webhook()).then(|| {
        let said = "Its agent runs with the project's permission mode on what the delivery says. Keep that mode asking for approval if anyone outside can \
                    trigger it.";
        small(said, theme::amber_ink()).w_full().wrap().key("careful")
    });
    let fields = [
        field("Title", None, words("title", "Title", title, &d.title, |d| &mut d.title)),
        field("Description", Some(templates), text_area("description", "Description", about, &d.description, |d| &mut d.description)),
        pair("kind", field("Type", None, kind), logins),
        pair("model", field("Model", None, model(s, d, config, inherits)), Some(field("Effort", None, effort(s, d, config, default.as_deref())))),
        field("Labels", Some(about_labels), row().gap(6.0).children(labels)),
        row().key("start").w_full().items_center().gap(16.0).child(start).children(place),
    ];
    fields.into_iter().chain(careful).collect()
}

/// The model of a new task: one of those its agent has, or one by its id.
fn model(s: &State, d: &Draft, config: Option<&Config>, inherits: [Option<&str>; 3]) -> El {
    let all = models::listed(s, config);
    let options = rules::options(config, &all);
    let now = d.model.text.trim();
    let known = now.is_empty() || options.iter().any(|(id, _)| id == now);
    if d.names_model || !known {
        let back = ui::icon_button("edit/models", "Pick from the list", &icons::X, 28.0);
        let back = back.on_press(|s: &mut State| set(s, |d| (d.names_model, d.model) = (false, TextEdit::default())));
        let name = words("model-name", "Model", rules::placeholder(config), &d.model, |d| &mut d.model).font(form::MONO);
        return row().w_full().items_center().gap(4.0).child(name.w(0.0).grow(1.0)).child(back);
    }
    let default = rules::inherited(config, &all, inherits).map_or_else(|| "Default model".into(), |m| format!("Default model ({m})"));
    let other = ("\0".to_owned(), "Specific model…".to_owned());
    let lines = std::iter::once((String::new(), default)).chain(options).chain([other]).collect();
    select("edit/model", "Model", lines, now, |s, id| {
        set(s, |d| match id {
            "\0" => d.names_model = true,
            id => d.model = TextEdit::new(id),
        });
    })
    .w_full()
}

fn effort(s: &State, d: &Draft, config: Option<&Config>, default: Option<&str>) -> El {
    let mut all = rules::efforts(config, &models::listed(s, config), d.model.text.trim());
    if !d.effort.is_empty() && !all.contains(&d.effort) {
        all.push(d.effort.clone());
    }
    let first = (String::new(), default.map_or_else(|| "Default effort".into(), |e| format!("Default effort ({e})")));
    let lines = std::iter::once(first).chain(all.into_iter().map(|e| (e.clone(), format!("{e} effort")))).collect();
    select("edit/effort", "Effort", lines, &d.effort, |s, id| set(s, |d| id.clone_into(&mut d.effort))).w_full()
}

fn guards(d: &Draft, routine: bool) -> El {
    let hours = form::switch("edit/active", "Only in active hours", d.active, true).on_press(|s: &mut State| set(s, |d| d.active = !d.active));
    let active = d.active.then(|| {
        let line = inline(vec![
            plain("From"),
            words("active-from", "Active from", "08:00", &d.active_start, |d| &mut d.active_start).w(80.0),
            plain("to"),
            words("active-until", "Active until", "22:00", &d.active_end, |d| &mut d.active_end).w(80.0),
            plain("on"),
            form::days("edit/active-days", &d.active_days, |s| draft(s).map(|d| &mut d.active_days)),
        ]);
        let about = "A scheduled run waits for them; a delivery outside them is skipped. No day picked means every day.";
        col().key("hours").w_full().gap(6.0).child(line).child(note(about))
    });
    let place = if routine { "the assistant's workspace" } else { "the project's folder" };
    let precheck = format!(
        "A bash command run first, in {place}: exit 1 skips the run (nothing new), and what it prints is {{{{precheck}}}}. Any other exit fails the run."
    );
    let costs = if routine {
        "A run costs what its thread (or the assistant's turn that took its message) costs."
    } else {
        "A run costs what the agent run it starts costs: a new task's first run, or the run that takes its message in (not the task's later work)."
    };
    let budget = format!("Once its runs today have cost this much, it's skipped until tomorrow. {costs} Blank for no limit.");
    let bash = words("precheck", "Precheck", "./new-mail.sh || exit 1", &d.precheck, |d| &mut d.precheck).font(form::MONO);
    section("guards")
        .child(section_title("Before each run").font(TextStyle::new(12.5, 500.0)))
        .child(row().key("active").child(hours))
        .children(active)
        .child(field("Precheck", Some(&precheck), bash))
        .child(field("Budget a day (USD)", Some(&budget), words("budget", "Budget a day", "no limit", &d.budget, |d| &mut d.budget).w(110.0)))
}

/// Puts a dialog up as it is while it is written in, for a scene.
pub fn put(s: &mut State, owner: Owner, a: Option<&Automation>, when: &'static str) {
    let mut draft = Draft::new(a, owner.project.is_none(), &s.zone, s.now);
    if a.is_none() {
        draft.when = when;
    }
    let editor = Editor {
        owner,
        saved: a.cloned(),
        fresh: a.is_none(),
        draft,
        saving: Action::default(),
        wrong: None,
        address: TextEdit::default(),
        addressing: Action::default(),
    };
    s.automations.editor = Some(editor);
    s.top.push(Top::Automation);
}

/// What a scene shows of the runs of one.
pub fn unfold(s: &mut State, id: &str) {
    s.automations.unfolded.insert(id.to_owned());
}
