//! What else of the board is the same on every host (apps/server/src/hosts/settingsSync/boardFields.ts; HE-46): a
//! profile itself (it exists or not, by name), the rest of its settings that don't belong to one machine, its skill and
//! MCP switches, and an agent config's options. Ids differ from host to host, so whatever names a config, skill or
//! server does it by name; a value that names one this host doesn't have isn't taken whole, and is taken again once it
//! has it. Paths, logins, tokens and keys stay on their machine.

use std::sync::{Arc, Mutex};

use huntaway_hosts::settings_sync::{
    Field, FieldEvent, Read, SyncError, Write, WriteError, refuse,
};
use huntaway_protocol::contracts::Reviewer;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::agent_tools as tools;
use huntaway_store::rows::profile::{self, ProfileRow};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::{
    Folders, bool_of, decode_uri_component, defect, encode_uri_component, refused, row_of,
};
use crate::profiles::checks::{ReviewerCheck, check_tint, js_order, reviewers_value};

/// `profile/<the profile's name, URI-encoded>/`.
pub fn profile_prefix(name: &str) -> String {
    format!("profile/{}/", encode_uri_component(name))
}

/// A profile's own field: it exists on the board (true) or was removed (null), or `{renamed_to}`.
pub const EXISTS: &str = "exists";

/// An agent config's fields go by its name.
pub fn config_prefix(name: &str) -> String {
    format!("config/{}/", encode_uri_component(name))
}

/// The names `prefix` and `suffix` enclose among `known`.
fn names_between(known: &[String], prefix: &str, suffix: &str) -> Vec<String> {
    let mut out = vec![];
    for n in known {
        if !n.starts_with(prefix) || !n.ends_with(suffix) || n.len() <= prefix.len() + suffix.len()
        {
            continue;
        }
        let part = &n[prefix.len()..n.len() - suffix.len()];
        // A name is encoded: a `/` in it is a field further down (`profile/<name>/config/<config>`), not this one.
        if part.contains('/') {
            continue;
        }
        if let Some(name) = decode_uri_component(part) {
            out.push(name);
        }
    }
    out
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Config ids as names, and back: a name this host has no config of is none.
struct ConfigNames {
    all: Vec<AgentConfigRow>,
}

impl ConfigNames {
    fn read(c: &Connection) -> Result<ConfigNames, SyncError> {
        Ok(ConfigNames {
            all: agent_config::list(c).map_err(defect)?,
        })
    }

    fn name(&self, id: Option<&str>) -> Option<String> {
        let id = id?;
        self.all.iter().find(|c| c.id == id).map(|c| c.name.clone())
    }

    fn id(&self, name: Option<&str>) -> Option<String> {
        let name = name?;
        self.all
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.id.clone())
    }

    fn ids(&self) -> Vec<String> {
        self.all.iter().map(|c| c.id.clone()).collect()
    }
}

fn field(name: String, read: Read, write: Write, event: FieldEvent, absent_unknown: bool) -> Field {
    Field {
        name,
        read,
        write,
        event,
        absent_unknown,
    }
}

/// A profile's field over its row: `read` it, and set the row for a value.
fn column(
    p: &ProfileRow,
    key: &str,
    read: impl Fn(&Connection, &ProfileRow) -> Result<Value, SyncError> + Send + 'static,
    write: impl Fn(&Connection, &Value, &mut ProfileRow) -> Result<(), WriteError> + Send + 'static,
) -> Field {
    let (r, w) = (p.id.clone(), p.id.clone());
    field(
        format!("{}{key}", profile_prefix(&p.name)),
        Box::new(move |c| match row_of(c, &r)? {
            None => Ok(Value::Null),
            Some(row) => read(c, &row),
        }),
        Box::new(move |c, v| {
            let Some(mut row) = row_of(c, &w)? else {
                return Ok(());
            };
            write(c, v, &mut row)?;
            profile::save(c, &row, false)?;
            Ok(())
        }),
        FieldEvent::Profiles,
        false,
    )
}

fn flag(p: &ProfileRow, key: &'static str) -> Field {
    fn slot<'a>(row: &'a mut ProfileRow, key: &str) -> &'a mut bool {
        match key {
            "asana_enabled" => &mut row.asana_enabled,
            "telemetry" => &mut row.telemetry,
            _ => &mut row.telemetry_titles,
        }
    }
    column(
        p,
        key,
        move |_, row| {
            let mut row = row.clone();
            Ok(json!(*slot(&mut row, key)))
        },
        move |_, v, row| {
            *slot(row, key) = bool_of(v)?;
            Ok(())
        },
    )
}

fn tint(p: &ProfileRow) -> Field {
    column(
        p,
        "tint",
        |_, row| Ok(row.tint.clone().map_or(Value::Null, Value::String)),
        |_, v, row| {
            let given = match v {
                Value::Null => None,
                Value::String(s) => Some(s.as_str()),
                _ => return refuse("must be a colour or null"),
            };
            row.tint = check_tint(given).map_err(refused)?;
            Ok(())
        },
    )
}

/// A reviewer as it syncs: its config by name (or as the TS's `withConfigs` writes one).
fn reviewer_json(r: &huntaway_store::rows::json::Reviewer, config: Option<String>) -> Value {
    let mut o = Map::new();
    o.insert(
        "claude_config_id".into(),
        config.map_or(Value::Null, Value::String),
    );
    o.insert(
        "model".into(),
        r.model.clone().map_or(Value::Null, Value::String),
    );
    o.insert(
        "effort".into(),
        r.effort.clone().map_or(Value::Null, Value::String),
    );
    if let Some(n) = &r.name {
        o.insert("name".into(), json!(n));
    }
    if let Some(s) = &r.skills {
        o.insert("skills".into(), json!(s));
    }
    if let Some(p) = &r.prompt {
        o.insert("prompt".into(), json!(p));
    }
    Value::Object(o)
}

/// Reviewers or summarizers, their configs by name.
fn reviewers(p: &ProfileRow, key: &'static str) -> Field {
    let summarizers = key == "summarizers";
    fn list(
        row: &ProfileRow,
        summarizers: bool,
    ) -> &Option<Vec<huntaway_store::rows::json::Reviewer>> {
        if summarizers {
            &row.summarizers
        } else {
            &row.reviewers
        }
    }
    column(
        p,
        key,
        move |c, row| {
            let names = ConfigNames::read(c)?;
            // The TS reads a null column as none (`JsonColumn(…, [])`): a profile's list is never null there.
            let l = list(row, summarizers).as_deref().unwrap_or_default();
            Ok(Value::Array(
                l.iter()
                    .map(|r| reviewer_json(r, names.name(r.claude_config_id.as_deref())))
                    .collect(),
            ))
        },
        move |c, v, row| {
            let Ok(given) = serde_json::from_value::<Option<Vec<Reviewer>>>(v.clone()) else {
                return refuse("must be a list of reviewers");
            };
            let names = ConfigNames::read(c)?;
            let given = given.map(|l| {
                l.into_iter()
                    .map(|mut r| {
                        r.claude_config_id = names.id(r.claude_config_id.as_deref());
                        r
                    })
                    .collect::<Vec<_>>()
            });
            let saved: Vec<Reviewer> = list(row, summarizers)
                .as_ref()
                .map(|l| serde_json::to_value(l).and_then(serde_json::from_value))
                .transpose()
                .map_err(|e| WriteError::Defect(e.to_string()))?
                .unwrap_or_default();
            let ids = names.ids();
            let check = ReviewerCheck {
                saved: &saved,
                configs: &ids,
                summarizers,
            };
            let value = reviewers_value(given.as_deref(), &check, true).map_err(refused)?;
            let stored = value
                .map(|l| serde_json::to_value(l).and_then(serde_json::from_value))
                .transpose()
                .map_err(|e| WriteError::Defect(e.to_string()))?;
            if summarizers {
                row.summarizers = stored;
            } else {
                row.reviewers = stored;
            }
            Ok(())
        },
    )
}

/// The assistant's or the threads' config, by name.
fn config_of(p: &ProfileRow, key: &'static str) -> Field {
    let threads = key == "threads_config_id";
    fn slot(row: &mut ProfileRow, threads: bool) -> &mut Option<String> {
        if threads {
            &mut row.threads_config_id
        } else {
            &mut row.assistant_config_id
        }
    }
    column(
        p,
        key,
        move |c, row| {
            let mut row = row.clone();
            let id = slot(&mut row, threads).clone();
            Ok(ConfigNames::read(c)?
                .name(id.as_deref())
                .map_or(Value::Null, Value::String))
        },
        move |c, v, row| {
            let name = match v {
                Value::Null => None,
                Value::String(s) => Some(s.as_str()),
                _ => return refuse("must be a config's name or null"),
            };
            let id = ConfigNames::read(c)?.id(name);
            if let (Some(n), None) = (name, &id) {
                return refuse(format!("there's no config {n} on this host"));
            }
            if let Some(i) = &id
                && !row.claude_config_ids.contains(i)
            {
                return refuse(format!(
                    "{} isn't one of the profile's configs here",
                    name.unwrap_or("")
                ));
            }
            *slot(row, threads) = id;
            Ok(())
        },
    )
}

/// Whether the profile has the config of that name (true, or null once taken off): one field each. Taken off, the
/// assistant's and threads' config go back to the default if it was theirs, as `Profiles.update` does.
fn config_on(p: &ProfileRow, config: String) -> Field {
    let (r, w) = (p.id.clone(), p.id.clone());
    let (rc, wc) = (config.clone(), config.clone());
    field(
        format!(
            "{}config/{}",
            profile_prefix(&p.name),
            encode_uri_component(&config)
        ),
        Box::new(move |c| {
            let Some(row) = row_of(c, &r)? else {
                return Ok(Value::Null);
            };
            let names = ConfigNames::read(c)?;
            Ok(
                if row
                    .claude_config_ids
                    .iter()
                    .any(|id| names.name(Some(id)).as_deref() == Some(&rc))
                {
                    Value::Bool(true)
                } else {
                    Value::Null
                },
            )
        }),
        Box::new(move |c, v| {
            let Some(mut row) = row_of(c, &w)? else {
                return Ok(());
            };
            let names = ConfigNames::read(c)?;
            if *v == Value::Bool(true) {
                let Some(id) = names.id(Some(&wc)) else {
                    return refuse(format!("there's no config {wc} on this host"));
                };
                if row.claude_config_ids.contains(&id) {
                    return Ok(());
                }
                row.claude_config_ids.push(id);
                profile::save(c, &row, false)?;
                return Ok(());
            }
            if !v.is_null() {
                return refuse("must be true or null");
            }
            let left: Vec<String> = row
                .claude_config_ids
                .iter()
                .filter(|id| names.name(Some(id)).as_deref() != Some(&wc))
                .cloned()
                .collect();
            if left.len() == row.claude_config_ids.len() {
                return Ok(());
            }
            let stays = |id: &Option<String>| id.as_ref().is_none_or(|i| left.contains(i));
            if !stays(&row.assistant_config_id) {
                row.assistant_config_id = None;
            }
            if !stays(&row.threads_config_id) {
                row.threads_config_id = None;
            }
            row.claude_config_ids = left;
            profile::save(c, &row, false)?;
            Ok(())
        }),
        FieldEvent::Profiles,
        true,
    )
}

/// The configs named for profile `p` here and in `known`'s entries that this host has a config of.
fn configs_of(c: &Connection, p: &ProfileRow, known: &[String]) -> Result<Vec<String>, SyncError> {
    let names = ConfigNames::read(c)?;
    let mut out: Vec<String> = p
        .claude_config_ids
        .iter()
        .filter_map(|id| names.name(Some(id)))
        .collect();
    out.extend(names_between(
        known,
        &format!("{}config/", profile_prefix(&p.name)),
        "",
    ));
    out.retain(|n| names.id(Some(n)).is_some());
    out.sort_by(|a, b| js_order(a, b));
    out.dedup();
    Ok(out)
}

/// The profile's switches for global skills and servers (its defaults), by `skill:<name>` and `mcp:<name>`.
fn switches(p: &ProfileRow, builtins: Arc<Vec<(String, String)>>) -> Field {
    let items = move |c: &Connection| -> Result<Vec<(String, String)>, SyncError> {
        let own = tools::skills(c, None).map_err(defect)?;
        let mut out: Vec<(String, String)> = own
            .iter()
            .map(|s| (s.id.clone(), format!("skill:{}", s.name)))
            .collect();
        // HE-129: the built-in ones too, but where one of the host's own takes the name.
        for (id, name) in builtins.iter() {
            if !own.iter().any(|s| &s.name == name) {
                out.push((id.clone(), format!("skill:{name}")));
            }
        }
        for s in tools::servers(c, None).map_err(defect)? {
            out.push((s.id, format!("mcp:{}", s.name)));
        }
        Ok(out)
    };
    let items = Arc::new(items);
    let (ri, wi) = (items.clone(), items);
    let (r, w) = (p.id.clone(), p.id.clone());
    field(
        format!("{}tool_switches", profile_prefix(&p.name)),
        Box::new(move |c| {
            if row_of(c, &r)?.is_none() {
                return Ok(Value::Null);
            }
            let named = ri(c)?;
            let mut out = Map::new();
            for (id, on) in tools::switches(c, "profile", &r).map_err(defect)? {
                if let Some((_, name)) = named.iter().find(|(i, _)| *i == id) {
                    out.insert(name.clone(), Value::Bool(on));
                }
            }
            Ok(Value::Object(out))
        }),
        Box::new(move |c, v| {
            let given = if v.is_null() { json!({}) } else { v.clone() };
            let Ok(want) = serde_json::from_value::<std::collections::HashMap<String, bool>>(given)
            else {
                return refuse("must be {skill:<name> or mcp:<name>: on}");
            };
            let named = wi(c)?;
            let have = tools::switches(c, "profile", &w)?;
            for (id, name) in named {
                let on = want.get(&name).copied();
                let had = have.iter().find(|(i, _)| *i == id).map(|(_, on)| *on);
                let differs = match on {
                    None => had.is_some(),
                    Some(on) => had != Some(on),
                };
                if differs {
                    tools::set_switch(c, "profile", &w, &id, on)?;
                }
            }
            Ok(())
        }),
        FieldEvent::Tools,
        false,
    )
}

/// Whether a profile of that name is on the board: true, null once removed, or `{renamed_to}` once renamed. One another
/// host made is made here; one renamed elsewhere is renamed here, in place of an empty one of the new name sync may
/// have made first; one removed elsewhere is removed here only while it holds nothing here (sync never deletes work).
fn exists(name: String, folders: Arc<Mutex<Folders>>) -> Field {
    let (r, w) = (name.clone(), name.clone());
    let by_name = |c: &Connection, name: &str| -> Result<Option<ProfileRow>, SyncError> {
        Ok(profile::list(c)
            .map_err(defect)?
            .into_iter()
            .find(|p| p.name == name))
    };
    field(
        format!("{}{EXISTS}", profile_prefix(&name)),
        Box::new(move |c| {
            if by_name(c, &r)?.is_some() {
                return Ok(Value::Bool(true));
            }
            let Some(id) = profile::formerly(c, &r).map_err(defect)? else {
                return Ok(Value::Null);
            };
            Ok(row_of(c, &id)?.map_or(Value::Null, |now| json!({ "renamed_to": now.name })))
        }),
        Box::new(move |c, v| {
            let name = &w;
            let p = by_name(c, name)?;
            let gone = |id: &str| {
                folders
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .gone
                    .push(id.to_owned());
            };
            if *v == Value::Bool(true) {
                if p.is_some() {
                    return Ok(());
                }
                // One of the name in another case may be one being renamed to this: the rename comes, and this after.
                if profile::list(c)?.iter().any(|o| same_name(&o.name, name)) {
                    return refuse("a profile of that name in another case is here");
                }
                let id = uuid::Uuid::new_v4().to_string();
                profile::insert(c, &ProfileRow::new(&id, name, now_timestamp()))?;
                folders
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .made
                    .push(id);
                return Ok(());
            }
            if !v.is_null() {
                let Some(to) = v
                    .get("renamed_to")
                    .and_then(Value::as_str)
                    .filter(|_| v.is_object())
                else {
                    return refuse("must be true, null or {renamed_to}");
                };
                let Some(mut p) = p else {
                    return Ok(());
                };
                if let Some(there) = by_name(c, to)? {
                    if profile::holds(c, &there.id)? > 0 {
                        return refuse(format!("a profile {to} that holds work here is here too"));
                    }
                    profile::delete(c, &there.id)?;
                    gone(&there.id);
                } else if profile::list(c)?
                    .iter()
                    .any(|o| o.id != p.id && same_name(&o.name, to))
                {
                    return refuse(format!("a profile {to} in another case is here"));
                }
                p.name = to.to_owned();
                profile::save(c, &p, true)?;
                profile::renamed(c, &p.id, name)?;
                return Ok(());
            }
            let Some(p) = p else {
                return Ok(());
            };
            if profile::holds(c, &p.id)? > 0 {
                return refuse(
                    "it holds projects, tasks, automations, pens or documents on this host, which sync doesn't delete",
                );
            }
            profile::delete(c, &p.id)?;
            gone(&p.id);
            Ok(())
        }),
        FieldEvent::Profiles,
        true,
    )
}

/// An agent config's options that mean the same on every host, by its name. Its folder, keys and proxy stay here.
fn config_field(c: &AgentConfigRow, key: &'static str) -> Field {
    let restart = key == "restart_window";
    let (r, w) = (c.id.clone(), c.id.clone());
    field(
        format!("{}{key}", config_prefix(&c.name)),
        Box::new(move |c| {
            Ok(agent_config::get(c, &r)
                .map_err(defect)?
                .map_or(Value::Null, |o| {
                    json!(if restart {
                        o.restart_window
                    } else {
                        o.show_usage
                    })
                }))
        }),
        Box::new(move |c, v| {
            let on = bool_of(v)?;
            let Some(mut row) = agent_config::get(c, &w)? else {
                return Ok(());
            };
            if restart {
                row.restart_window = on;
            } else {
                row.show_usage = on;
            }
            agent_config::update(c, &row)?;
            Ok(())
        }),
        FieldEvent::Profiles,
        false,
    )
}

/// The fields: each profile's here and each one `known` names, and each config's here.
pub fn fields(
    c: &Connection,
    known: &[String],
    builtins: &[(String, String)],
    folders: Arc<Mutex<Folders>>,
) -> Result<Vec<Field>, SyncError> {
    let builtins = Arc::new(builtins.to_vec());
    let mut out = vec![];
    let mut seen: Vec<String> = vec![];
    for p in profile::list(c).map_err(defect)? {
        if seen.contains(&p.name) {
            continue;
        }
        seen.push(p.name.clone());
        out.push(exists(p.name.clone(), folders.clone()));
        out.push(flag(&p, "asana_enabled"));
        out.push(flag(&p, "telemetry"));
        out.push(flag(&p, "telemetry_titles"));
        out.push(tint(&p));
        out.push(reviewers(&p, "reviewers"));
        out.push(reviewers(&p, "summarizers"));
        out.push(config_of(&p, "assistant_config_id"));
        out.push(config_of(&p, "threads_config_id"));
        out.push(switches(&p, builtins.clone()));
        for config in configs_of(c, &p, known)? {
            out.push(config_on(&p, config));
        }
    }
    for name in names_between(known, "profile/", &format!("/{EXISTS}")) {
        if !seen.contains(&name) {
            out.push(exists(name, folders.clone()));
        }
    }
    let mut config_names: Vec<String> = vec![];
    for cfg in agent_config::list(c).map_err(defect)? {
        if config_names.contains(&cfg.name) {
            continue;
        }
        config_names.push(cfg.name.clone());
        out.push(config_field(&cfg, "show_usage"));
        out.push(config_field(&cfg, "restart_window"));
    }
    Ok(out)
}
