//! Agents' changes to automations (apps/server/src/automations/AutomationApprovals.ts): creating, changing and deleting
//! one asks the user first (a prompt of kind `automation` whose input shows what would run, `before` and `changes` for a
//! change, and `apply`, what is made once approved); only turning one off or renaming it is done without asking. What
//! is made is exactly what was approved. A call that was asking when the server stopped carries on with the input it
//! asked about (`Permissions::asked`).

use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_protocol::contracts::{
    Action, ActionInput, ActiveHours, ActiveHoursInput, AutomationPatch, NewAutomation, Trigger,
    TriggerInput,
};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::permissions::prompts::PromptKind;
use huntaway_runs::permissions::{Asker, Permissions};
use serde_json::{Map, Value, json};

use super::delivery::sorted_json;
use super::model::{
    check_active_hours, check_budget, check_name, check_precheck, check_trigger, hook_path,
};
use super::schedule::{next_after, time_zone_of};
use super::service::{Automations, Owner, Stored};

/// Why a board tool's change wasn't made, as the agent is told.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolFail {
    /// Not found here (so linked hosts may be asked).
    NotFound(String),
    Other(String),
    Defect(String),
}

impl From<Fail> for ToolFail {
    fn from(f: Fail) -> Self {
        match f {
            Fail::Defect(d) => ToolFail::Defect(d),
            Fail::Error(e) => e.into(),
        }
    }
}

impl From<RpcError> for ToolFail {
    fn from(e: RpcError) -> Self {
        match e {
            RpcError::NotFound { what, id } => ToolFail::NotFound(format!("{what} {id}")),
            RpcError::Invalid { reason, .. } => ToolFail::Other(reason),
            RpcError::Conflict { detail, .. } => ToolFail::Other(detail),
            other => ToolFail::Other(format!("{other:?}")),
        }
    }
}

/// The owner of a call, as the tools resolved it.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolOwner {
    Project {
        id: String,
        key: String,
        name: String,
    },
    Profile {
        id: String,
        name: String,
    },
}

impl ToolOwner {
    pub fn owner(&self) -> Owner {
        match self {
            ToolOwner::Project { id, .. } => Owner::Project(id.clone()),
            ToolOwner::Profile { id, .. } => Owner::Profile(id.clone()),
        }
    }
}

/// The guards an agent gives: each left out (None) keeps what it was; Some(None) clears it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuardsGiven {
    pub active_hours: Option<Option<ActiveHoursInput>>,
    pub precheck: Option<Option<String>>,
    pub budget_usd: Option<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Guards {
    active_hours: Option<ActiveHours>,
    precheck: Option<String>,
    budget_usd: Option<f64>,
}

/// What an agent asks to create. Its action's task is already resolved to an id.
#[derive(Debug, Clone)]
pub struct CreationRequest {
    pub owner: ToolOwner,
    pub name: Option<String>,
    pub trigger: Option<TriggerInput>,
    pub action: Option<ActionInput>,
    pub enabled: Option<bool>,
    pub guards: GuardsGiven,
    pub generate_secret: bool,
    pub reason: Option<String>,
}

/// What an agent asks to change; what's None is kept.
#[derive(Debug, Clone)]
pub struct ChangeRequest {
    pub automation: Stored,
    pub owner: ToolOwner,
    pub name: Option<String>,
    pub trigger: Option<TriggerInput>,
    pub action: Option<ActionInput>,
    pub enabled: Option<bool>,
    pub guards: GuardsGiven,
    pub generate_secret: bool,
    pub remove_secret: bool,
    pub rotate_url: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeletionRequest {
    pub automation: Stored,
    pub owner: ToolOwner,
    pub reason: Option<String>,
}

fn field<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |x, k| x.as_object()?.get(*k))
}

fn text(v: &Value, path: &[&str]) -> String {
    field(v, path)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// A JSON object with its top-level keys sorted, as the old server's serde map wrote it.
fn sorted_object(v: Map<String, Value>) -> Map<String, Value> {
    let mut keys: Vec<String> = v.keys().cloned().collect();
    keys.sort();
    let mut v = v;
    keys.into_iter()
        .map(|k| {
            let x = v.remove(&k).unwrap_or(Value::Null);
            (k, x)
        })
        .collect()
}

/// What an approval of `tool` is about, for the agent: `creating the automation "Triage"`.
fn what(tool: &str, v: &Value) -> String {
    let verb = if tool.starts_with("create") {
        "creating"
    } else if tool.starts_with("update") {
        "changing"
    } else {
        "deleting"
    };
    let kind = if field(v, &["profile"]).is_some_and(Value::is_object) {
        "routine"
    } else {
        "automation"
    };
    format!("{verb} the {kind} \"{}\"", text(v, &["automation", "name"]))
}

fn to_value<T: serde::Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

/// The board tools' side of the automations: what they show, and the changes they ask the user about.
pub struct AutomationApprovals {
    pub automations: Arc<Automations>,
    pub permissions: Arc<Permissions>,
    pub host_name: String,
}

impl AutomationApprovals {
    /// An automation as the board tools show it: with its webhook's full URL when the host's public address is set.
    pub fn json(&self, a: &Stored) -> Result<Map<String, Value>, Fail> {
        let mut shown = self.automations.tool_json(a)?;
        if matches!(a.trigger, Trigger::Webhook { .. }) {
            let url = self
                .automations
                .db
                .read(huntaway_store::rows::settings::host_settings)?
                .public_url
                .filter(|u| !u.is_empty());
            match url {
                Some(url) => {
                    shown.insert(
                        "webhook_url".into(),
                        json!(format!(
                            "{}{}",
                            url.trim_end_matches('/'),
                            hook_path(&a.row.id, &a.row.token)
                        )),
                    );
                }
                None => {
                    shown.insert(
                        "webhook_note".into(),
                        json!("hook_path is on this host; the full URL depends on how it's reached from outside (the host's public_url setting isn't set)"),
                    );
                }
            }
        }
        Ok(shown)
    }

    /// The thread asking, as the approval shows it.
    fn asked_by(&self, asker: &Asker) -> Result<Value, Fail> {
        Ok(match self.automations.task(&asker.run.task_id)? {
            None => Value::Null,
            Some(t) => json!({
                "id": t.id,
                "key": if t.kind == huntaway_protocol::contracts::TaskKind::Task { json!(t.key) } else { Value::Null },
                "title": t.title,
            }),
        })
    }

    /// An automation as its approval shows it: what it is, and the task its message goes to and the config its tasks
    /// use, by name.
    #[allow(clippy::too_many_arguments)]
    fn view(
        &self,
        id: &str,
        name: &str,
        enabled: bool,
        trigger: &Trigger,
        action: &Action,
        signed: bool,
        guards: &Guards,
    ) -> Result<Value, Fail> {
        let mut v = Map::new();
        v.insert("id".into(), json!(id));
        v.insert("name".into(), json!(name));
        v.insert("enabled".into(), json!(enabled));
        v.insert("trigger".into(), to_value(trigger));
        v.insert("action".into(), to_value(action));
        v.insert("signed".into(), json!(signed));
        v.insert("target".into(), Value::Null);
        v.insert("config".into(), Value::Null);
        v.insert("active_hours".into(), to_value(&guards.active_hours));
        v.insert("precheck".into(), json!(guards.precheck));
        v.insert("budget_usd".into(), json!(guards.budget_usd));
        match action {
            Action::SendToTask { task_id, .. } => {
                if let Some(t) = self.automations.task(task_id)? {
                    v.insert(
                        "target".into(),
                        json!({"id": t.id, "key": t.key, "title": t.title, "status": t.status}),
                    );
                }
            }
            Action::CreateTask {
                claude_config_id: Some(c),
                ..
            } => {
                if let Some(c) = self
                    .automations
                    .db
                    .read(|conn| huntaway_store::rows::agent_config::get(conn, c))?
                {
                    v.insert(
                        "config".into(),
                        json!({"id": c.id, "name": c.name, "agent": c.agent}),
                    );
                }
            }
            _ => {}
        }
        Ok(Value::Object(v))
    }

    /// What an automation approval asks: `op` on `automation` of `owner`, asked by the calling agent, with the zone.
    fn input(
        &self,
        asker: &Asker,
        op: &str,
        owner: &ToolOwner,
        automation: Value,
    ) -> Result<Map<String, Value>, Fail> {
        let mut v = Map::new();
        v.insert("op".into(), json!(op));
        v.insert("task".into(), self.asked_by(asker)?);
        v.insert("automation".into(), automation);
        v.insert("before".into(), Value::Null);
        v.insert("changes".into(), Value::Null);
        v.insert(
            "time_zone".into(),
            to_value(&time_zone_of(
                &self.automations.zone,
                self.automations.now(),
            )),
        );
        v.insert("reason".into(), Value::Null);
        v.insert(
            "project".into(),
            match owner {
                ToolOwner::Project { id, key, name } => {
                    json!({"id": id, "key": key, "name": name, "host": self.host_name})
                }
                ToolOwner::Profile { .. } => Value::Null,
            },
        );
        v.insert(
            "profile".into(),
            match owner {
                ToolOwner::Profile { id, name } => {
                    json!({"id": id, "name": name, "host": self.host_name})
                }
                ToolOwner::Project { .. } => Value::Null,
            },
        );
        Ok(v)
    }

    fn guards_of(&self, given: &GuardsGiven, was: &Guards) -> Result<Guards, Fail> {
        Ok(Guards {
            active_hours: match &given.active_hours {
                None => was.active_hours.clone(),
                Some(h) => check_active_hours(h.as_ref())?,
            },
            precheck: match &given.precheck {
                None => was.precheck.clone(),
                Some(p) => check_precheck(p.as_deref())?,
            },
            budget_usd: match given.budget_usd {
                None => was.budget_usd,
                Some(b) => check_budget(b)?,
            },
        })
    }

    /// Asks the user to approve `v` for `tool` and waits: what they approved, or why not (`NotApproved`'s message).
    async fn ask(
        &self,
        asker: &Asker,
        tool: &str,
        v: &Value,
    ) -> Result<Result<Value, String>, Fail> {
        Ok(
            match self
                .permissions
                .approve(asker, PromptKind::Automation, tool, v)
                .await?
            {
                Ok(approved) => Ok(approved),
                Err(why) => Err(format!(
                    "The user didn't approve {}, so nothing was {}: {why}",
                    what(tool, v),
                    if tool.starts_with("create") {
                        "created"
                    } else {
                        "changed"
                    }
                )),
            },
        )
    }

    /// Asks about `v` (an `op` on an automation) and makes exactly what was approved. A new secret is made once it's
    /// approved, and returned once.
    async fn change(&self, asker: &Asker, v: Value) -> Result<Map<String, Value>, ToolFail> {
        let op = text(&v, &["op"]);
        let tool = format!("{op}_automation");
        let id = text(&v, &["automation", "id"]);
        let name = text(&v, &["automation", "name"]);
        let gone = |e: ToolFail| -> ToolFail {
            match self.automations.stored(&id) {
                Err(_) => ToolFail::Other(format!(
                    "the automation \"{name}\" was deleted meanwhile, so nothing was changed"
                )),
                Ok(_) => e,
            }
        };
        let approved = match self.ask(asker, &tool, &v).await? {
            Ok(a) => a,
            Err(why) if op == "create" => return Err(ToolFail::Other(why)),
            Err(why) => return Err(gone(ToolFail::Other(why))),
        };
        if op == "delete" {
            let deleted = self.automations.delete(&id).map_err(|e| gone(e.into()))?;
            let mut out = Map::new();
            out.insert("deleted".into(), json!(true));
            out.insert("id".into(), json!(deleted.row.id));
            out.insert("name".into(), json!(deleted.row.name));
            return Ok(out);
        }
        let mut apply = field(&approved, &["apply"])
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let generate = apply.get("generate_secret") == Some(&Value::Bool(true));
        apply.shift_remove("generate_secret");
        let secret = generate.then(|| {
            let mut b = [0u8; 32];
            let _ = getrandom::fill(&mut b);
            super::delivery::hex_of(&b)
        });
        if let Some(s) = &secret {
            apply.insert("secret".into(), json!(s));
        }
        let unreadable =
            || ToolFail::Other("the approved change doesn't read: call it again".into());
        let made = if op == "create" {
            let owner = match field(&approved, &["profile", "id"]).and_then(Value::as_str) {
                Some(p) => Owner::Profile(p.to_owned()),
                None => Owner::Project(text(&approved, &["project", "id"])),
            };
            let input: NewAutomation =
                serde_json::from_value(Value::Object(apply)).map_err(|_| unreadable())?;
            self.automations.create(&owner, &input)?
        } else {
            let patch: AutomationPatch =
                serde_json::from_value(Value::Object(apply)).map_err(|_| unreadable())?;
            self.automations.update(&id, &patch).map_err(|e| match &e {
                Fail::Error(RpcError::NotFound { what, .. }) if what == "automation" => {
                    gone(e.into())
                }
                _ => e.into(),
            })?
        };
        let mut out = self.json(&made)?;
        // The user picked its tasks' model and effort as they approved it: say so, so it isn't put back.
        let asked = field(&v, &["automation", "action"])
            .cloned()
            .unwrap_or(Value::Null);
        let got = field(&approved, &["automation", "action"])
            .cloned()
            .unwrap_or(Value::Null);
        if text(&asked, &["kind"]) == "create_task"
            && text(&got, &["kind"]) == "create_task"
            && (field(&asked, &["model"]) != field(&got, &["model"])
                || field(&asked, &["effort"]) != field(&got, &["effort"]))
        {
            let model = field(&got, &["model"])
                .and_then(Value::as_str)
                .unwrap_or("default");
            let effort = field(&got, &["effort"])
                .and_then(Value::as_str)
                .unwrap_or("default");
            out.insert(
                "approval_note".into(),
                json!(format!(
                    "The user picked its tasks' model and effort as they approved it (model {model}, effort {effort}): keep them."
                )),
            );
        }
        if let Some(s) = secret {
            out.insert("secret".into(), json!(s));
            out.insert(
                "secret_note".into(),
                json!("Deliveries must be signed with this secret (X-Hub-Signature-256, as GitHub does). It isn't shown again."),
            );
        }
        Ok(out)
    }

    /// What this call asked before it was cut short, if it did.
    fn saved(&self, asker: &Asker) -> Result<Option<Value>, Fail> {
        Ok(self
            .permissions
            .asked(&asker.call_id)?
            .filter(Value::is_object))
    }

    /// `create_automation`: asks to add it, and adds it once approved. `request` is only made when this call hasn't
    /// asked before.
    pub async fn create(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<CreationRequest, ToolFail>,
    ) -> Result<Map<String, Value>, ToolFail> {
        if let Some(before) = self.saved(asker)? {
            return self.change(asker, before).await;
        }
        let r = request()?;
        if let ToolOwner::Profile { id, .. } = &r.owner
            && let Some(why) = self.automations.host.elsewhere(id)?
        {
            return Err(ToolFail::Other(why));
        }
        let now = self.automations.now();
        let zone = &self.automations.zone;
        let name = check_name(r.name.as_deref())?;
        let Some(trigger) = &r.trigger else {
            return Err(ToolFail::Other("trigger: missing".into()));
        };
        let Some(action) = &r.action else {
            return Err(ToolFail::Other("action: missing".into()));
        };
        let trigger = check_trigger(trigger, now, zone)?;
        let action = self.automations.action_of(&r.owner.owner(), action)?;
        let guards = self.guards_of(
            &r.guards,
            &Guards {
                active_hours: None,
                precheck: None,
                budget_usd: None,
            },
        )?;
        let enabled = r.enabled.unwrap_or(true);
        if r.generate_secret && !matches!(trigger, Trigger::Webhook { .. }) {
            return Err(ToolFail::Other("only a webhook can have a secret".into()));
        }
        if enabled
            && matches!(trigger, Trigger::At { .. })
            && next_after(&trigger, now, zone).is_none()
        {
            return Err(ToolFail::Other(
                "its time (at) has passed: give it one to come".into(),
            ));
        }
        let view = self.view(
            "",
            &name,
            enabled,
            &trigger,
            &action,
            r.generate_secret,
            &guards,
        )?;
        let mut v = self.input(asker, "create", &r.owner, view)?;
        v.insert(
            "apply".into(),
            json!({
                "action": to_value(&action),
                "active_hours": to_value(&guards.active_hours),
                "budget_usd": guards.budget_usd,
                "enabled": enabled,
                "generate_secret": r.generate_secret,
                "name": name,
                "precheck": guards.precheck,
                "trigger": to_value(&trigger),
            }),
        );
        v.insert("reason".into(), json!(r.reason));
        self.change(asker, Value::Object(sorted_object(v))).await
    }

    /// `update_automation`: turning it off or renaming it at once; anything else asked about first.
    pub async fn update(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<ChangeRequest, ToolFail>,
    ) -> Result<Map<String, Value>, ToolFail> {
        if let Some(before) = self.saved(asker)? {
            return self.change(asker, before).await;
        }
        let r = request()?;
        let a = &r.automation;
        let now = self.automations.now();
        let zone = &self.automations.zone;
        let mut apply = Map::new();
        let name = match &r.name {
            None => a.row.name.clone(),
            Some(n) => check_name(Some(n))?,
        };
        if name != a.row.name {
            apply.insert("name".into(), json!(name));
        }
        let trigger = match &r.trigger {
            None => a.trigger.clone(),
            Some(t) => check_trigger(t, now, zone)?,
        };
        if sorted_json(&to_value(&trigger)) != sorted_json(&to_value(&a.trigger)) {
            apply.insert("trigger".into(), to_value(&trigger));
        }
        let action = match &r.action {
            None => a.action.clone(),
            Some(x) => self.automations.action_of(&r.owner.owner(), x)?,
        };
        if sorted_json(&to_value(&action)) != sorted_json(&to_value(&a.action)) {
            apply.insert("action".into(), to_value(&action));
        }
        let was = Guards {
            active_hours: a.active_hours.clone(),
            precheck: a.row.precheck.clone(),
            budget_usd: a.row.budget_usd,
        };
        let guards = self.guards_of(&r.guards, &was)?;
        if sorted_json(&to_value(&guards.active_hours)) != sorted_json(&to_value(&was.active_hours))
        {
            apply.insert("active_hours".into(), to_value(&guards.active_hours));
        }
        if guards.precheck != was.precheck {
            apply.insert("precheck".into(), json!(guards.precheck));
        }
        if guards.budget_usd != was.budget_usd {
            apply.insert("budget_usd".into(), json!(guards.budget_usd));
        }
        let enabled = r.enabled.unwrap_or(a.row.enabled);
        if enabled != a.row.enabled {
            apply.insert("enabled".into(), json!(enabled));
        }
        let webhook = matches!(trigger, Trigger::Webhook { .. });
        if (r.generate_secret || r.rotate_url) && !webhook {
            return Err(ToolFail::Other(
                "only a webhook has a secret or a URL".into(),
            ));
        }
        if r.generate_secret && r.remove_secret {
            return Err(ToolFail::Other(
                "generate_secret and remove_secret can't both be true".into(),
            ));
        }
        let has_secret = a.has_secret();
        if r.generate_secret {
            apply.insert("generate_secret".into(), json!(true));
        } else if r.remove_secret && has_secret {
            apply.insert("secret".into(), json!(""));
        }
        if r.rotate_url {
            apply.insert("rotate_token".into(), json!(true));
        }
        if apply.is_empty() {
            return Err(ToolFail::Other("nothing to change".into()));
        }
        // Turning it off, or renaming it, doesn't make it do anything it didn't.
        if apply.keys().all(|k| k == "name" || k == "enabled") && (!enabled || a.row.enabled) {
            let patch = AutomationPatch {
                name: apply.contains_key("name").then(|| name.clone()),
                enabled: apply.contains_key("enabled").then_some(enabled),
                trigger: None,
                action: None,
                secret: None,
                rotate_token: None,
                active_hours: None,
                precheck: None,
                budget_usd: None,
            };
            let made = self.automations.update(&a.row.id, &patch)?;
            return Ok(self.json(&made)?);
        }
        let signed = if r.generate_secret {
            true
        } else if r.remove_secret {
            false
        } else {
            has_secret
        };
        let view = self.view(
            &a.row.id, &name, enabled, &trigger, &action, signed, &guards,
        )?;
        let mut v = self.input(asker, "update", &r.owner, view)?;
        v.insert(
            "before".into(),
            self.view(
                &a.row.id,
                &a.row.name,
                a.row.enabled,
                &a.trigger,
                &a.action,
                has_secret,
                &was,
            )?,
        );
        let mut keys: Vec<&String> = apply.keys().collect();
        keys.sort();
        v.insert("changes".into(), json!(keys));
        v.insert("apply".into(), Value::Object(apply.clone()));
        v.insert("reason".into(), json!(r.reason));
        self.change(asker, Value::Object(sorted_object(v))).await
    }

    /// `delete_automation`: asked about first.
    pub async fn delete(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<DeletionRequest, ToolFail>,
    ) -> Result<Map<String, Value>, ToolFail> {
        if let Some(before) = self.saved(asker)? {
            return self.change(asker, before).await;
        }
        let r = request()?;
        let a = &r.automation;
        let guards = Guards {
            active_hours: a.active_hours.clone(),
            precheck: a.row.precheck.clone(),
            budget_usd: a.row.budget_usd,
        };
        let view = self.view(
            &a.row.id,
            &a.row.name,
            a.row.enabled,
            &a.trigger,
            &a.action,
            a.has_secret(),
            &guards,
        )?;
        let mut v = self.input(asker, "delete", &r.owner, view)?;
        v.insert("reason".into(), json!(r.reason));
        self.change(asker, Value::Object(sorted_object(v))).await
    }
}
