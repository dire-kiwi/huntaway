//! What an assistant does by itself and what it writes each morning.

use huntaway_client::logic::automations::{Automation, Automations};
use serde_json::{Value, json};

use super::{STUDIO, State, ago, assistant};
use crate::automations::{self, Owner};
use crate::state::TaskRef;
use crate::task::Tab;

pub const BRIEF: &str = "morning";
pub const HOOK: &str = "triage";

const PAGE: &str = "<!doctype html><html><body><h1>Tuesday, 24 December</h1><p>Two things need you before lunch.</p>\
<h2>Calendar</h2><ul><li><b>09:30</b> Stand-up</li><li><b>11:00</b> Rune, with the desktop team</li></ul>\
<h2>Mail</h2><ul><li><b>Alex</b> asks which computers come first.</li></ul>\
<h2>On the board</h2><p>HE-12 is ready to review.</p></body></html>";

fn from_now(minutes: i64) -> String {
    ago(-minutes)
}

fn run(id: &str, source: &str, status: &str, minutes: i64, more: Value) -> Value {
    let mut run = json!({
        "id": id, "source": source, "status": status, "detail": null, "outcome": null, "cost_usd": 0.0412, "task_id": null, "event": null, "count": 1,
        "created_at": ago(minutes),
    });
    for (key, value) in more.as_object().into_iter().flatten() {
        run[key] = value.clone();
    }
    run
}

/// The routines of an assistant, as `automations.list` answers.
pub fn routines() -> Value {
    let one = |id: &str, name: &str, trigger: Value, action: Value, more: Value| {
        let mut one = json!({
            "id": id, "profile_id": "work", "project_id": null, "name": name, "enabled": true, "trigger": trigger, "action": action, "active_hours": null,
            "precheck": null, "budget_usd": null, "next_run_at": null, "cost_usd": 0.0, "cost_today_usd": 0.0, "hook_path": null, "has_secret": false,
            "last_run": null,
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            one[key] = value.clone();
        }
        one
    };
    let says = |message: &str, mode: &str| json!({ "kind": "message_assistant", "message": message, "mode": mode });
    let week = json!(["mon", "tue", "wed", "thu", "fri"]);
    let filters = json!([
        { "path": "event", "op": "in", "value": ["issues"] },
        { "path": "action", "op": "in", "value": ["opened", "reopened"] },
        { "path": "body.issue.user.login", "op": "not_equals", "value": "dependabot" },
    ]);
    let task = json!({ "key": "WORK-A3", "title": "Morning brief", "status": "done", "running": false });
    json!({
        "time_zone": { "name": "Pacific/Auckland", "offset": "UTC+13" },
        "automations": [
            one(BRIEF, "Morning brief", json!({ "kind": "daily", "time": "07:30", "weekdays": week }), says("Write today's brief.", "fresh"), json!({
                "next_run_at": from_now(975), "cost_usd": 3.812, "cost_today_usd": 0.214, "budget_usd": 2,
                "last_run": run("r1", "schedule", "ok", 465, json!({ "outcome": "reported", "task_id": "brief-run", "task": task })),
            })),
            one("inbox", "Inbox check", json!({ "kind": "cron", "expr": "*/30 9-17 * * mon-fri" }), says("Check my inbox.", "thread"), json!({
                "next_run_at": from_now(12), "precheck": "./new-mail.sh", "active_hours": { "start": "08:00", "end": "18:00", "weekdays": [] },
                "last_run": run("r2", "schedule", "skipped", 18, json!({ "detail": "Skipped: nothing new", "cost_usd": null })),
            })),
            one(HOOK, "Issue triage", json!({ "kind": "webhook", "filters": filters, "coalesce_seconds": 60, "coalesce_key": "{{body.issue.number}}" }),
                says("Triage {{body.issue.title}}.", "fresh"), json!({ "enabled": false, "hook_path": "/hooks/4f1c09", "has_secret": true })),
        ],
    })
}

pub fn runs() -> Value {
    let task = json!({ "key": "WORK-A3", "title": "Morning brief for Tuesday", "status": "done", "running": false });
    json!({ "latest_delivery": null, "runs": [
        run("r1", "schedule", "ok", 465, json!({ "outcome": "reported", "task_id": "brief-run", "task": task })),
        run("r0", "manual", "failed", 1500, json!({ "detail": "The agent couldn't sign in to Google.", "task_id": "gone" })),
        run("r9", "schedule", "ok", 1905, json!({ "outcome": "quiet" })),
    ] })
}

fn owner() -> Owner {
    Owner { host: STUDIO.into(), profile: "work".into(), project: None }
}

fn open(s: &State) -> TaskRef {
    s.open.clone().expect("the assistant is open")
}

pub fn list(s: &mut State) {
    assistant(s);
    s.reads.put(STUDIO, "automations.list", json!({ "profile_id": "work" }), routines());
    s.reads.put(STUDIO, "automations.runs", json!({ "id": BRIEF }), runs());
    s.task.tab = Some(Tab::Routines);
}

pub fn unfolded(s: &mut State) {
    list(s);
    automations::unfold(s, BRIEF);
}

pub fn none(s: &mut State) {
    list(s);
    s.reads.put(STUDIO, "automations.list", json!({ "profile_id": "work" }), json!({ "automations": [], "time_zone": {} }));
    crate::routines::put(s);
    for h in &mut std::sync::Arc::make_mut(&mut s.board).hosts {
        h.settings.experiments = vec!["check_ins".into()];
    }
}

fn one(id: &str) -> Automation {
    let all: Automations = serde_json::from_value(routines()).expect("they are routines");
    all.automations.into_iter().find(|a| a.id == id).expect("it is one of them")
}

pub fn edited(s: &mut State) {
    list(s);
    automations::put(s, owner(), Some(&one(BRIEF)), "");
}

pub fn hook(s: &mut State) {
    list(s);
    automations::put(s, owner(), Some(&one(HOOK)), "");
}

/// An automation of a project that makes a task.
pub fn made(s: &mut State) {
    super::board(s);
    let project = s.board.projects.iter().find(|p| p.host_id == STUDIO).map(|p| p.id.clone());
    s.reads.put(STUDIO, "automations.list", json!({ "project_id": project }), json!({ "automations": [], "time_zone": {} }));
    automations::put(s, Owner { host: STUDIO.into(), profile: "work".into(), project }, None, "daily");
}

fn briefs(s: &mut State, content: Option<&str>) {
    list(s);
    s.task.tab = Some(Tab::Brief);
    let id = open(s).id;
    let days = [(1, 2880), (2, 1440), (3, 5)].map(|(v, at)| json!({ "version": v, "created_at": ago(at), "updated_at": ago(at), "open": false, "size": 900 }));
    let items = json!([
        { "kind": "calendar", "topic": "Rune", "title": "11:00 Rune, with the desktop team" },
        { "kind": "mail", "topic": "Alex", "title": "Alex asks which computers come first" },
        { "kind": "board", "topic": "Reviews", "title": "HE-12 is ready to review" },
    ]);
    let answer = |version: Option<u64>, content: Option<String>| {
        json!({
            "label": "brief", "file": "brief.html", "versions": if content.is_some() { json!(days) } else { json!([]) }, "version": version,
            "content": content, "items": if content.is_some() { items.clone() } else { json!([]) },
        })
    };
    let asked = json!({ "id": id, "label": "brief" });
    s.reads.put(STUDIO, "tasks.document", asked, answer(content.map(|_| 3), content.map(str::to_owned)));
    let older = content.map(|c| c.replace("Two things need you before lunch.", "A quiet day."));
    s.reads.put(STUDIO, "tasks.document", json!({ "id": id, "label": "brief", "version": 2 }), answer(content.map(|_| 2), older));
}

pub fn brief(s: &mut State) {
    briefs(s, Some(PAGE));
    let at = open(s);
    s.prefs.rated.entry(format!("{}:{}", at.host, at.id)).or_default().insert("mail:alex".into(), "up".into());
}

/// There is no brief yet, and no routine that writes one.
pub fn brief_none(s: &mut State) {
    briefs(s, None);
    s.reads.put(STUDIO, "automations.list", json!({ "profile_id": "work" }), json!({ "automations": [], "time_zone": {} }));
}
