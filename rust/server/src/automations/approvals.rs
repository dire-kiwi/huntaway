//! What an agent asks of automations that the user has to approve: to add one, change or delete it.

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::model::{self, Owner};
use super::schedule::{next_run, time_zone};
use super::store::{self, Stored};
use super::{checked_action, routines, wire, zone};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::Res;
use crate::mcp::{Told, no};
use crate::permissions::changes::{approved, asked_by_thread, project_ref, saved};
use crate::permissions::{Asker, approve};
use crate::platform::db::Tx;
use crate::platform::text::random_hex;
use crate::platform::time;
use crate::profiles::configs;
use crate::settings;
use crate::tasks::repo;
use crate::workflows::approvals::{deleted_meanwhile, is_safe};

pub enum Of {
    Project(Box<Project>),
    Profile(Box<Profile>),
}
impl Of {
    pub fn owner(&self) -> Owner<'_> {
        match self {
            Self::Project(p) => Owner::Project(&p.id),
            Self::Profile(p) => Owner::Profile(&p.id),
        }
    }
}
pub struct Creation {
    pub of: Of,
    pub wanted: NewAutomation,
    pub generate_secret: bool,
    pub reason: Option<String>,
}
pub struct Edited {
    pub automation: Stored,
    pub of: Of,
    pub patch: AutomationPatch,
    pub generate_secret: bool,
    pub remove_secret: bool,
    pub reason: Option<String>,
}
pub struct Deletion {
    pub automation: Stored,
    pub of: Of,
    pub reason: Option<String>,
}

/// An automation as an agent is told of it.
pub fn shown(app: &Inner, c: &Connection, a: &Stored) -> Res<Value> {
    let mut shown = serde_json::to_value(wire(app, c, a)?)?;
    if matches!(a.trigger, Trigger::Webhook { .. }) {
        match settings::host::get(c)?.public_url.filter(|u| !u.is_empty()) {
            Some(url) => shown["webhook_url"] = format!("{}{}", url.trim_end_matches('/'), a.hook_path()).into(),
            None => {
                shown["webhook_note"] =
                    "hook_path is on this host; the full URL depends on how it's reached from outside (the host's public_url setting isn't set)".into();
            }
        }
    }
    Ok(shown)
}

/// An automation as the user is shown it, with the names of what it uses.
fn view(c: &Connection, a: &Stored, signed: bool) -> Res<Value> {
    let (mut target, mut config) = (Value::Null, Value::Null);
    match &a.action {
        Action::SendToTask { task_id, .. } => {
            if let Some(t) = repo::get(c, task_id)? {
                target = json!({"id": t.id, "key": t.key, "title": t.title, "status": t.status});
            }
        }
        Action::CreateTask { claude_config_id: Some(id), .. } => {
            if let Some(c) = configs::get(c, id)? {
                config = json!({"id": c.id, "name": c.name, "agent": c.agent});
            }
        }
        _ => {}
    }
    Ok(json!({
        "id": a.id, "name": a.name, "enabled": a.enabled, "trigger": a.trigger, "action": a.action, "signed": signed, "target": target, "config": config,
        "active_hours": a.active_hours, "precheck": a.precheck, "budget_usd": a.budget_usd,
    }))
}

fn asked(app: &Inner, t: &Tx<'_>, asker: &Asker, op: &str, of: &Of, automation: Value, reason: Option<String>) -> Res<Value> {
    let (project, profile) = match of {
        Of::Project(p) => (project_ref(app, p), Value::Null),
        Of::Profile(p) => (Value::Null, json!({"id": p.id, "name": p.name, "host": app.identity.host_name})),
    };
    Ok(json!({
        "op": op, "task": asked_by_thread(t, asker)?, "automation": automation, "before": null, "changes": null,
        "time_zone": time_zone(&zone(app), time::now_ms()), "reason": reason, "project": project, "profile": profile,
    }))
}

/// What was approved.
#[derive(Deserialize)]
struct Saved {
    project: Option<Id>,
    profile: Option<Id>,
    automation: Value,
    #[serde(default)]
    apply: Map<String, Value>,
}
#[derive(Deserialize)]
struct Id {
    id: String,
}

/// Asks the user, and does what they approved.
async fn carry_out(app: &App, asker: &Asker, op: &str, wanted: &Value) -> Told<Value> {
    let wanted_automation = &wanted["automation"];
    let (id, name) = (wanted_automation["id"].as_str().unwrap_or_default(), wanted_automation["name"].as_str().unwrap_or_default());
    let is_gone = || app.read(|t| Ok(op != "create" && store::get(t, id)?.is_none()));
    let gone = || no(deleted_meanwhile("automation", name));
    let input = match approve(app, asker, "automation", &format!("{op}_automation"), wanted).await? {
        Ok(input) => input,
        Err(_) if is_gone()? => return Err(gone()),
        Err(why) => {
            let (doing, nothing) = match op {
                "create" => ("creating", "created"),
                "update" => ("changing", "changed"),
                _ => ("deleting", "changed"),
            };
            let kind = if wanted["profile"].is_object() { "routine" } else { "automation" };
            return Err(no(format!("The user didn't approve {doing} the {kind} \"{name}\", so nothing was {nothing}: {why}")));
        }
    };
    if is_gone()? {
        return Err(gone());
    }
    if op == "delete" {
        let deleted = super::delete(app, id)?;
        return Ok(json!({"deleted": true, "id": deleted.id, "name": deleted.name}));
    }
    let Saved { project, profile, automation, mut apply } = approved(input)?;
    let generate = apply.shift_remove("generate_secret") == Some(Value::Bool(true));
    let secret = generate.then(|| random_hex(32));
    if let Some(secret) = &secret {
        apply.insert("secret".into(), json!(secret));
    }
    let made = if op == "create" {
        let (project, profile) = (project.map(|p| p.id), profile.map(|p| p.id));
        super::create(app, super::owner(project.as_ref().filter(|_| profile.is_none()), profile.as_ref())?, &approved(apply.into())?)?
    } else {
        super::update(app, id, &approved(apply.into())?)?
    };
    let mut out = app.read(|t| shown(app, t, &made))?;
    let (was, is) = (&wanted_automation["action"], &automation["action"]);
    if was["kind"] == "create_task" && is["kind"] == "create_task" && (was["model"] != is["model"] || was["effort"] != is["effort"]) {
        let of = |key: &str| is[key].as_str().unwrap_or("default").to_owned();
        out["approval_note"] =
            format!("The user picked its tasks' model and effort as they approved it (model {}, effort {}): keep them.", of("model"), of("effort")).into();
    }
    if let Some(secret) = secret {
        out["secret"] = secret.into();
        out["secret_note"] = "Deliveries must be signed with this secret (X-Hub-Signature-256, as GitHub does). It isn't shown again.".into();
    }
    Ok(out)
}

fn elsewhere(app: &App, of: &Of) -> Told<()> {
    let Of::Profile(p) = of else { return Ok(()) };
    app.read(|t| routines::elsewhere(app, t, &p.id))?.map_or(Ok(()), |why| Err(no(why)))
}

pub async fn create(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Creation>) -> Told<Value> {
    if let Some(before) = saved(app, Some(asker))? {
        return carry_out(app, asker, "create", &before).await;
    }
    let Creation { of, wanted, generate_secret, reason } = wanted()?;
    elsewhere(app, &of)?;
    let (now, zone) = (time::now_ms(), zone(app));
    let a = Stored {
        name: model::name(&wanted.name)?,
        trigger: model::trigger(&wanted.trigger, now, &zone)?,
        action: app.read(|t| checked_action(t, of.owner(), &wanted.action))?,
        enabled: wanted.enabled.unwrap_or(true),
        active_hours: model::active_hours(wanted.active_hours.as_ref())?,
        precheck: model::precheck(wanted.precheck.as_ref())?,
        budget_usd: model::budget(wanted.budget_usd)?,
        ..Stored::default()
    };
    if generate_secret && !matches!(a.trigger, Trigger::Webhook { .. }) {
        return Err(no("only a webhook can have a secret"));
    }
    if a.enabled && matches!(a.trigger, Trigger::At { .. }) && next_run(&a.trigger, None, now, &zone).is_none() {
        return Err(no("its time (at) has passed: give it one to come"));
    }
    let input = app.read(|t| {
        let mut input = asked(app, t, asker, "create", &of, view(t, &a, generate_secret)?, reason)?;
        input["apply"] = json!({
            "action": a.action, "active_hours": a.active_hours, "budget_usd": a.budget_usd, "enabled": a.enabled, "generate_secret": generate_secret,
            "name": a.name, "precheck": a.precheck, "trigger": a.trigger,
        });
        Ok(input)
    })?;
    carry_out(app, asker, "create", &input).await
}

pub async fn update(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Edited>) -> Told<Value> {
    if let Some(before) = saved(app, Some(asker))? {
        return carry_out(app, asker, "update", &before).await;
    }
    let Edited { automation: was, of, patch, generate_secret, remove_secret, reason } = wanted()?;
    let mut a = was.clone();
    let mut apply = Map::new();
    if let Some(name) = &patch.name {
        a.name = model::name(name)?;
    }
    if let Some(trigger) = &patch.trigger {
        a.trigger = model::trigger(trigger, time::now_ms(), &zone(app))?;
    }
    if let Some(action) = &patch.action {
        a.action = app.read(|t| checked_action(t, of.owner(), action))?;
    }
    if let Some(hours) = &patch.active_hours {
        a.active_hours = model::active_hours(hours.as_ref())?;
    }
    if let Some(precheck) = &patch.precheck {
        a.precheck = model::precheck(precheck.as_ref())?;
    }
    if let Some(budget) = patch.budget_usd {
        a.budget_usd = model::budget(budget)?;
    }
    a.enabled = patch.enabled.unwrap_or(was.enabled);
    let mut put = |changed: bool, key: &str, value: Value| {
        if changed {
            apply.insert(key.to_owned(), value);
        }
    };
    let rotates = patch.rotate_token == Some(true);
    put(a.action != was.action, "action", json!(a.action));
    put(a.active_hours != was.active_hours, "active_hours", json!(a.active_hours));
    put(a.budget_usd != was.budget_usd, "budget_usd", json!(a.budget_usd));
    put(a.enabled != was.enabled, "enabled", json!(a.enabled));
    put(generate_secret, "generate_secret", json!(true));
    put(a.name != was.name, "name", json!(a.name));
    put(a.precheck != was.precheck, "precheck", json!(a.precheck));
    put(rotates, "rotate_token", json!(true));
    put(remove_secret && !generate_secret && was.is_signed(), "secret", json!(""));
    put(a.trigger != was.trigger, "trigger", json!(a.trigger));
    if (generate_secret || rotates) && !matches!(a.trigger, Trigger::Webhook { .. }) {
        return Err(no("only a webhook has a secret or a URL"));
    }
    if generate_secret && remove_secret {
        return Err(no("generate_secret and remove_secret can't both be true"));
    }
    if apply.is_empty() {
        return Err(no("nothing to change"));
    }
    if is_safe(apply.keys().map(String::as_str), a.enabled, was.enabled) {
        let after = super::update(app, &was.id, &approved(apply.into())?)?;
        return Ok(app.read(|t| shown(app, t, &after))?);
    }
    let signed = generate_secret || (was.is_signed() && !remove_secret);
    let input = app.read(|t| {
        let mut input = asked(app, t, asker, "update", &of, view(t, &a, signed)?, reason)?;
        input["before"] = view(t, &was, was.is_signed())?;
        input["changes"] = apply.keys().cloned().collect();
        input["apply"] = apply.into();
        Ok(input)
    })?;
    carry_out(app, asker, "update", &input).await
}

pub async fn delete(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Deletion>) -> Told<Value> {
    let input = match saved(app, Some(asker))? {
        Some(before) => before,
        None => {
            let Deletion { automation: a, of, reason } = wanted()?;
            app.read(|t| asked(app, t, asker, "delete", &of, view(t, &a, a.is_signed())?, reason))?
        }
    };
    carry_out(app, asker, "delete", &input).await
}
