//! What settings sync keeps the same on the hosts that take part (apps/server/src/hosts/settingsSync/fields.ts,
//! agentTools.ts, boardFields.ts; inventory 05 §3.3): a fixed list of fields over this host's tables, each under a
//! name that doesn't depend on the host. A profile has a different id on each host, so its fields go by its name, and
//! whatever names a config, skill or server does it by name. Paths, config folders, tokens and keys never sync.
//!
//! The service itself (entries, the merge, observe, resolve) is `huntaway_hosts::settings_sync`; this module is its
//! [`Fields`] over the server's rows, written inside the pass's transaction as the TS's repositories write them, and the
//! events a pass announces: `settings_changed` with the settings, `profiles_changed` (every profile and config),
//! `agent_tools_changed`, and `approval_rules` with the profile's view.

mod board_fields;
mod tools;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use huntaway_hosts::settings_sync::{
    Field, FieldEvent, Fields, SettingsSync, SyncError, WriteError, refuse,
};
use huntaway_platform::DataDir;
use huntaway_platform::db::Tx;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{ApprovalRule, HostEffort, PermissionMode};
use huntaway_shared::approval_rules::{Decision, Rule, Rules};
use huntaway_store::rows::approval_log;
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::settings::{self, EXPERIMENTS, experiment_key};
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::board::Fail;
use crate::rpc::Server;

pub use board_fields::profile_prefix;

/// `encodeURIComponent`: every byte of the UTF-8 but the unreserved marks as `%XX`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `decodeURIComponent`: None for text it throws on (a bad escape, bytes that aren't UTF-8).
pub fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn defect(e: impl std::fmt::Display) -> SyncError {
    SyncError::Defect(e.to_string())
}

fn fail(e: Fail) -> SyncError {
    match e {
        Fail::Error(e) => SyncError::Error(e),
        Fail::Defect(d) => SyncError::Defect(d),
    }
}

/// A check's `Fail` as a refusal (its reason) or a defect.
fn refused(e: Fail) -> WriteError {
    match e {
        Fail::Error(e) => WriteError::Refused(reason_of(&e)),
        Fail::Defect(d) => WriteError::Defect(d),
    }
}

/// An error's reason, as the TS's `e.reason`.
fn reason_of(e: &huntaway_protocol::errors::RpcError) -> String {
    serde_json::to_value(e)
        .ok()
        .and_then(|v| v.get("reason").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| format!("{e:?}"))
}

fn string_or_null(v: &Value) -> Result<Option<String>, WriteError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => refuse("must be a string or null"),
    }
}

fn one_of(list: &[&str], v: &Value) -> Result<Option<String>, WriteError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if list.contains(&s.as_str()) => Ok(Some(s.clone())),
        _ => refuse(format!("must be one of {}", list.join(", "))),
    }
}

fn bool_of(v: &Value) -> Result<bool, WriteError> {
    match v {
        Value::Bool(b) => Ok(*b),
        _ => refuse("must be true or false"),
    }
}

fn text_or_null(s: Option<String>) -> Value {
    s.map(Value::String).unwrap_or(Value::Null)
}

/// A host-wide setting's check: the text to store for a value, or why it can't be taken.
type Check = fn(&Value) -> Result<Option<String>, WriteError>;

fn effort(v: &Value) -> Result<Option<String>, WriteError> {
    let all: Vec<&str> = HostEffort::ALL.iter().map(|e| e.as_str()).collect();
    one_of(&all, v)
}

fn permission_mode(v: &Value) -> Result<Option<String>, WriteError> {
    let all: Vec<&str> = PermissionMode::ALL.iter().map(|e| e.as_str()).collect();
    one_of(&all, v)
}

fn only_true(v: &Value) -> Result<Option<String>, WriteError> {
    one_of(&["true"], v)
}

fn terminal_tools(v: &Value) -> Result<Option<String>, WriteError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Tool {
        id: String,
        name: String,
        command: String,
    }
    match v {
        Value::Null => Ok(None),
        Value::String(s) => match huntaway_protocol::json_text::from_str::<Vec<Tool>>(s) {
            Ok(_) => Ok(Some(s.clone())),
            Err(_) => refuse("must be a JSON list of {id, name, command}"),
        },
        _ => refuse("must be a JSON list or null"),
    }
}

/// Host-wide settings that sync (`settings` rows, as their text), with what a value has to be. Settings → Experiments'
/// switches are one field each, so switching two on two hosts apart doesn't conflict.
fn global() -> Vec<(String, Check)> {
    let mut out: Vec<(String, Check)> = vec![
        ("default_model".into(), string_or_null as Check),
        ("default_effort".into(), effort),
        ("default_permission_mode".into(), permission_mode),
        ("release_prereleases".into(), only_true),
        ("terminal_tools".into(), terminal_tools),
    ];
    out.extend(
        EXPERIMENTS
            .iter()
            .map(|id| (experiment_key(id), only_true as Check)),
    );
    out
}

/// A profile's row by id, in the pass's transaction.
fn row_of(c: &Connection, id: &str) -> Result<Option<ProfileRow>, SyncError> {
    profile::get(c, id).map_err(defect)
}

/// A profile column that syncs: how it reads, and how a value is set on the row (`name` is the profile's).
type ProfileRead = fn(&ProfileRow) -> Value;
type ProfileWrite = fn(&mut ProfileRow, &Value) -> Result<(), WriteError>;

fn trimmed(v: &Value) -> Result<Option<String>, WriteError> {
    Ok(string_or_null(v)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty()))
}

/// Profile columns that sync (fields.ts's `PROFILE`).
fn profile_columns() -> Vec<(&'static str, ProfileRead, ProfileWrite)> {
    vec![
        (
            "default_model",
            |p| text_or_null(p.default_model.clone()),
            |p, v| {
                p.default_model = trimmed(v)?;
                Ok(())
            },
        ),
        (
            "default_output_style",
            |p| text_or_null(p.default_output_style.clone()),
            |p, v| {
                p.default_output_style = trimmed(v)?;
                Ok(())
            },
        ),
        (
            "github_account",
            |p| text_or_null(p.github_account.clone()),
            |p, v| {
                let account = string_or_null(v)?
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                if let Some(a) = &account
                    && crate::profiles::checks::parse_github_account(a).is_none()
                {
                    return refuse("must be a GitHub login");
                }
                p.github_account = account;
                Ok(())
            },
        ),
        (
            "limit_wait",
            |p| json!(p.limit_wait),
            |p, v| {
                p.limit_wait = bool_of(v)?;
                Ok(())
            },
        ),
        (
            "limit_switch",
            |p| json!(p.limit_switch),
            |p, v| {
                p.limit_switch = bool_of(v)?;
                Ok(())
            },
        ),
        (
            "merge_approval",
            |p| json!(p.merge_approval),
            |p, v| {
                p.merge_approval = bool_of(v)?;
                Ok(())
            },
        ),
        (
            "require_pr_approval",
            |p| json!(p.require_pr_approval),
            |p, v| {
                p.require_pr_approval = bool_of(v)?;
                Ok(())
            },
        ),
        (
            "agent_access",
            |p| json!(p.agent_access),
            |p, v| {
                let Some(list) = v.as_array().and_then(|l| {
                    l.iter()
                        .map(|x| x.as_str().map(str::to_owned))
                        .collect::<Option<Vec<String>>>()
                }) else {
                    return refuse("must be a list of profile names");
                };
                p.agent_access = crate::profiles::checks::check_agent_access(&p.name, &list);
                Ok(())
            },
        ),
    ]
}

/// The rules a profile saved, read leniently as `ApprovalRulesRepo.saved` does: none for the defaults, text that
/// doesn't read, rules of the wrong shape, a negative expiry, or no such profile.
fn saved_rules(c: &Connection, profile_id: &str) -> Result<Option<Rules>, SyncError> {
    let Some(Some(text)) = approval_log::saved_rules(c, profile_id).map_err(defect)? else {
        return Ok(None);
    };
    let Ok(v) = huntaway_protocol::json_text::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let Some(list) = v.get("rules").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut rules = vec![];
    for r in list {
        let (Some(tool), Some(decision)) = (
            r.get("tool").and_then(Value::as_str),
            r.get("decision")
                .and_then(Value::as_str)
                .and_then(Decision::parse),
        ) else {
            return Ok(None);
        };
        rules.push(Rule {
            tool: tool.to_owned(),
            decision,
        });
    }
    let expiry = match v.get("expiry_minutes") {
        None => huntaway_agents::rules::DEFAULT_EXPIRY_MINUTES as i64,
        Some(n) => match n.as_i64() {
            Some(n) => n,
            None => return Ok(None),
        },
    };
    if expiry < 0 {
        return Ok(None);
    }
    Ok(Some(Rules {
        rules,
        expiry_minutes: expiry as u64,
    }))
}

fn rules_value(r: &Rules) -> Value {
    json!({
        "rules": r.rules.iter().map(|x| json!({ "tool": x.tool, "decision": x.decision.as_str() })).collect::<Vec<_>>(),
        "expiry_minutes": r.expiry_minutes,
    })
}

/// A profile's rules for what its assistant may do without asking: null for the defaults.
fn approval_rules_field(prefix: &str, id: &str) -> Field {
    let (read_id, write_id) = (id.to_owned(), id.to_owned());
    Field {
        name: format!("{prefix}approval_rules"),
        read: Box::new(move |c| {
            Ok(saved_rules(c, &read_id)?.map_or(Value::Null, |r| rules_value(&r)))
        }),
        write: Box::new(move |c, v| {
            if v.is_null() {
                approval_log::save_rules(c, &write_id, None)?;
                return Ok(());
            }
            #[derive(serde::Deserialize)]
            struct Given {
                rules: Vec<ApprovalRule>,
                expiry_minutes: i64,
            }
            let Ok(given) = serde_json::from_value::<Given>(v.clone()) else {
                return refuse("must be {rules, expiry_minutes}");
            };
            let checked =
                huntaway_runs::permissions::rules::check_rules(&given.rules, given.expiry_minutes)
                    .map_err(|e| WriteError::Refused(reason_of(&e)))?;
            let text = serde_json::to_string(&rules_value(&checked)).expect("rules encode");
            approval_log::save_rules(c, &write_id, Some(&text))?;
            Ok(())
        }),
        event: FieldEvent::Rules(id.to_owned()),
        absent_unknown: false,
    }
}

/// The server's fields, and how their changes are announced.
pub struct ServerFields {
    home: PathBuf,
    data: DataDir,
    /// The built-in skills (HE-129): their ids and names, for the profiles' switches.
    builtins: Vec<(String, String)>,
    /// Profiles a pass made or removed, whose folders are seen to once it commits (`Profiles.folders`).
    folders: Arc<Mutex<Folders>>,
}

#[derive(Default)]
struct Folders {
    made: Vec<String>,
    gone: Vec<String>,
}

impl ServerFields {
    pub fn new(home: PathBuf, data: DataDir, builtins: Vec<(String, String)>) -> ServerFields {
        ServerFields {
            home,
            data,
            builtins,
            folders: Arc::default(),
        }
    }

    /// The server's: its home, data folder and built-in skills.
    pub fn of(server: &Server) -> ServerFields {
        ServerFields::new(
            server.config.home.clone(),
            DataDir::at(&server.config.data_dir),
            server
                .agent_tools
                .builtins()
                .skills
                .iter()
                .map(|s| (s.id.clone(), s.name.clone()))
                .collect(),
        )
    }
}

impl Fields for ServerFields {
    fn fields(&self, c: &Connection, known: &[String]) -> Result<Vec<Field>, SyncError> {
        // Asked once, as a pass starts in its transaction: what one that was rolled back noted never happened.
        *self.folders.lock().unwrap_or_else(|e| e.into_inner()) = Folders::default();
        let mut out: Vec<Field> = vec![];
        for (key, check) in global() {
            let (read_key, write_key) = (key.clone(), key.clone());
            out.push(Field {
                name: format!("global/{key}"),
                read: Box::new(move |c| {
                    Ok(text_or_null(settings::get(c, &read_key).map_err(defect)?))
                }),
                write: Box::new(move |c, v| {
                    let value = check(v)?;
                    settings::set(c, &write_key, value.as_deref())?;
                    Ok(())
                }),
                event: FieldEvent::Settings,
                absent_unknown: false,
            });
        }
        let mut names: Vec<String> = vec![];
        for p in profile::list(c).map_err(defect)? {
            // Two profiles of one name (allowed before HA-37, in different cases only): the oldest is the one that syncs.
            if names.contains(&p.name) {
                continue;
            }
            names.push(p.name.clone());
            let prefix = profile_prefix(&p.name);
            for (key, read, write) in profile_columns() {
                let (read_id, write_id) = (p.id.clone(), p.id.clone());
                out.push(Field {
                    name: format!("{prefix}{key}"),
                    read: Box::new(move |c| {
                        Ok(row_of(c, &read_id)?.map_or(Value::Null, |r| read(&r)))
                    }),
                    write: Box::new(move |c, v| {
                        let Some(mut row) = row_of(c, &write_id)? else {
                            return Ok(());
                        };
                        write(&mut row, v)?;
                        profile::save(c, &row, false)?;
                        Ok(())
                    }),
                    event: FieldEvent::Profiles,
                    absent_unknown: false,
                });
            }
            out.push(approval_rules_field(&prefix, &p.id));
        }
        out.extend(tools::fields(c, known)?);
        out.extend(board_fields::fields(
            c,
            known,
            &self.builtins,
            self.folders.clone(),
        )?);
        Ok(out)
    }

    fn announce(&self, tx: &mut Tx<'_>, changed: &[FieldEvent]) -> Result<(), SyncError> {
        if changed.contains(&FieldEvent::Settings) {
            let s = crate::board::host_settings(tx).map_err(fail)?;
            crate::settings::emit_changed(tx, &s).map_err(fail)?;
        }
        if changed.contains(&FieldEvent::Profiles) {
            let profiles = crate::board::profiles(tx).map_err(fail)?;
            let configs = crate::board::wire_configs(
                &huntaway_store::rows::agent_config::list(tx).map_err(defect)?,
                Some(&self.home),
            )
            .map_err(fail)?;
            tx.emit(
                "profiles_changed",
                [
                    (
                        "profiles".to_owned(),
                        serde_json::to_value(&profiles).map_err(defect)?,
                    ),
                    (
                        "configs".to_owned(),
                        serde_json::to_value(&configs).map_err(defect)?,
                    ),
                ],
            );
            // Its folders: made for a profile sync made, removed for one it removed (as `Profiles.delete` does).
            let mut folders =
                std::mem::take(&mut *self.folders.lock().unwrap_or_else(|e| e.into_inner()));
            // Only the rows say who has gone: a folder is never removed under a profile that's here.
            let here: Vec<String> = profile::list(tx)
                .map_err(defect)?
                .into_iter()
                .map(|p| p.id)
                .collect();
            folders.gone.retain(|id| !here.contains(id));
            let used = profile::used_paths(tx).map_err(defect)?;
            let data = self.data.clone();
            tx.after_commit(move || {
                for id in &folders.made {
                    let _ = std::fs::create_dir_all(data.profile_dir(id).join("scratch"));
                }
                for id in &folders.gone {
                    crate::profiles::remove_unused_dir(&data.profile_dir(id), &used, "profile");
                }
            });
        }
        if changed.contains(&FieldEvent::Tools) {
            tx.emit("agent_tools_changed", []);
        }
        let mut rules_of: Vec<&str> = vec![];
        for e in changed {
            if let FieldEvent::Rules(p) = e
                && !rules_of.contains(&p.as_str())
            {
                rules_of.push(p);
            }
        }
        for p in rules_of {
            if row_of(tx, p)?.is_none() {
                continue;
            }
            let view = huntaway_runs::permissions::rules::view(saved_rules(tx, p)?.as_ref());
            tx.emit(
                "approval_rules",
                [
                    ("profile_id".to_owned(), json!(p)),
                    (
                        "rules".to_owned(),
                        serde_json::to_value(&view).map_err(defect)?,
                    ),
                ],
            );
        }
        Ok(())
    }
}

/// The server's settings sync: its database, these fields, its host id.
pub fn settings_sync(server: &Server) -> SettingsSync {
    SettingsSync::new(
        server.db.clone(),
        Arc::new(ServerFields::of(server)),
        &server.identity.host_id,
    )
}

/// Notes each change to a synced setting as it's made (`SettingsSync.observer`), so that its time is when it was
/// made, not when a hub next asked: a look at the start, then one after each event that says a synced setting may
/// have changed. Subscribed before the first look, so nothing falls between.
pub fn spawn_observer(sync: Arc<SettingsSync>, events: &Events) -> tokio::task::JoinHandle<()> {
    let mut watch = events.watch(None);
    tokio::spawn(async move {
        let look = |sync: &SettingsSync| {
            if let Err(e) = sync.observe() {
                tracing::warn!("settings sync: {e:?}");
            }
        };
        look(&sync);
        while let Some(e) = watch.live.recv().await {
            if huntaway_hosts::settings_sync::exchange::synced(e.kind()) {
                look(&sync);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_names_as_encode_uri_component() {
        assert_eq!(
            encode_uri_component("Ivan's board/2 é"),
            "Ivan's%20board%2F2%20%C3%A9"
        );
        assert_eq!(
            decode_uri_component("Ivan's%20board%2F2%20%C3%A9").as_deref(),
            Some("Ivan's board/2 é")
        );
        assert_eq!(decode_uri_component("%E0%A4%A"), None);
        assert_eq!(decode_uri_component("%FF"), None);
    }
}
