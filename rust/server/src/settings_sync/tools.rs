//! The host's global skills and MCP servers as settings that sync (apps/server/src/hosts/settingsSync/agentTools.ts;
//! HE-46): one field each, by name, null when removed. A skill source syncs as what to clone (its URL, ref and folder):
//! each host makes its own clone, so a source taken here waits, with no commit, for `AgentTools.catchUp` to clone it.
//! Database only, as every field.

use huntaway_agents::agent_tools::validation::{
    check_ref, check_server_config, check_server_name, check_skill, check_subdir, normalize_url,
    source_name,
};
use huntaway_hosts::settings_sync::{
    Field, FieldEvent, Read, SyncError, Write, WriteError, refuse,
};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::agent_tools::{self as rows, ServerRow, SkillRow, SourceRow, ToolTable};
use rusqlite::Connection;
use serde_json::{Value, json};

use super::{decode_uri_component, defect, encode_uri_component};

/// A skill's field is `skill/<name>`; a server's `mcp_server/<name>`; a source's `skill_source/<url>|<ref>|<folder>`.
pub const SKILL: &str = "skill/";
pub const SERVER: &str = "mcp_server/";
pub const SOURCE: &str = "skill_source/";

fn source_key(url: &str, git_ref: Option<&str>, subdir: Option<&str>) -> String {
    format!("{url}|{}|{}", git_ref.unwrap_or(""), subdir.unwrap_or(""))
}

fn key_of(s: &SourceRow) -> String {
    source_key(&s.url, s.git_ref.as_deref(), s.subdir.as_deref())
}

/// The names after `prefix` among `known` (fields other hosts sent), and those here, sorted.
fn names_of(prefix: &str, known: &[String], here: Vec<String>) -> Vec<String> {
    let mut out = here;
    for n in known {
        let Some(rest) = n.strip_prefix(prefix) else {
            continue;
        };
        if let Some(name) = decode_uri_component(rest).filter(|n| !n.is_empty()) {
            out.push(name);
        }
    }
    out.sort_by(|a, b| crate::profiles::checks::js_order(a, b));
    out.dedup();
    out
}

/// The host's own global skill named `name` (not a source's), if it has one.
fn own_skill(c: &Connection, name: &str) -> Result<Option<SkillRow>, SyncError> {
    Ok(rows::skills(c, None)
        .map_err(defect)?
        .into_iter()
        .find(|s| s.name == name && s.source_id.is_none()))
}

fn server(c: &Connection, name: &str) -> Result<Option<ServerRow>, SyncError> {
    Ok(rows::servers(c, None)
        .map_err(defect)?
        .into_iter()
        .find(|s| s.name == name))
}

fn tool_field(name: String, read: Read, write: Write) -> Field {
    Field {
        name,
        read,
        write,
        event: FieldEvent::Tools,
        absent_unknown: true,
    }
}

fn skill_field(name: String) -> Field {
    let (r, w) = (name.clone(), name.clone());
    tool_field(
        format!("{SKILL}{}", encode_uri_component(&name)),
        Box::new(move |c| {
            Ok(own_skill(c, &r)?.map_or(
                Value::Null,
                |s| json!({ "content": s.content, "enabled": s.enabled }),
            ))
        }),
        Box::new(move |c, v| {
            let name = &w;
            let had = own_skill(c, name)?;
            let at = now_timestamp();
            if v.is_null() {
                if let Some(h) = had {
                    rows::remove(c, ToolTable::Skills, None, &h.id)?;
                }
                return Ok(());
            }
            let (Some(content), Some(enabled)) = (
                v.get("content").and_then(Value::as_str),
                v.get("enabled").and_then(Value::as_bool),
            ) else {
                return refuse("must be {content, enabled}");
            };
            let checked = check_skill(content).map_err(|e| WriteError::Refused(e.reason))?;
            if checked.name != *name {
                return refuse(format!("names the skill {}, not {name}", checked.name));
            }
            if let Some(h) = had {
                rows::update_skill(c, &h.id, name, content, enabled, &at)?;
                return Ok(());
            }
            if rows::name_taken(c, ToolTable::Skills, None, name, None)? {
                return refuse("a skill source on this host has a skill of that name");
            }
            rows::insert_skill(
                c,
                &uuid::Uuid::new_v4().to_string(),
                None,
                name,
                content,
                enabled,
                &at,
            )?;
            Ok(())
        }),
    )
}

fn server_field(name: String) -> Field {
    let (r, w) = (name.clone(), name.clone());
    tool_field(
        format!("{SERVER}{}", encode_uri_component(&name)),
        Box::new(move |c| {
            Ok(server(c, &r)?.map_or(
                Value::Null,
                |s| json!({ "config": s.config, "enabled": s.enabled, "auto_allow": s.auto_allow }),
            ))
        }),
        Box::new(move |c, v| {
            let name = &w;
            let had = server(c, name)?;
            let at = now_timestamp();
            if v.is_null() {
                if let Some(h) = had {
                    rows::remove(c, ToolTable::Servers, None, &h.id)?;
                }
                return Ok(());
            }
            let (Some(config), Some(enabled), Some(auto_allow)) = (
                v.get("config"),
                v.get("enabled").and_then(Value::as_bool),
                v.get("auto_allow").and_then(Value::as_bool),
            ) else {
                return refuse("must be {config, enabled, auto_allow}");
            };
            check_server_name(name).map_err(|e| WriteError::Refused(e.reason))?;
            let config = check_server_config(config).map_err(|e| WriteError::Refused(e.reason))?;
            let text = serde_json::to_string(&config).unwrap_or_default();
            match had {
                Some(h) => rows::update_server(c, &h.id, name, &text, enabled, auto_allow, &at)?,
                None => rows::insert_server(
                    c,
                    &uuid::Uuid::new_v4().to_string(),
                    None,
                    name,
                    &text,
                    enabled,
                    auto_allow,
                    &at,
                )?,
            }
            Ok(())
        }),
    )
}

fn source_here(c: &Connection, key: &str) -> Result<Option<SourceRow>, SyncError> {
    Ok(rows::sources(c)
        .map_err(defect)?
        .into_iter()
        .find(|s| key_of(s) == key))
}

fn source_field(key: String) -> Field {
    let (r, w) = (key.clone(), key.clone());
    tool_field(
        format!("{SOURCE}{}", encode_uri_component(&key)),
        Box::new(move |c| {
            Ok(source_here(c, &r)?.map_or(
                Value::Null,
                |s| json!({ "url": s.url, "ref": s.git_ref, "subdir": s.subdir }),
            ))
        }),
        Box::new(move |c, v| {
            let key = &w;
            let had = source_here(c, key)?;
            if v.is_null() {
                if let Some(h) = had {
                    rows::remove_source(c, &h.id)?;
                }
                return Ok(());
            }
            if had.is_some() {
                return Ok(());
            }
            let text_or_null = |k: &str| match v.get(k) {
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(Some(s.as_str())),
                _ => None,
            };
            let (Some(Some(url)), Some(git_ref), Some(subdir)) = (
                text_or_null("url"),
                text_or_null("ref"),
                text_or_null("subdir"),
            ) else {
                return refuse("must be {url, ref, subdir}");
            };
            let (Ok(url), Ok(git_ref), Ok(subdir)) =
                (normalize_url(url), check_ref(git_ref), check_subdir(subdir))
            else {
                return refuse("isn't a repository this host takes");
            };
            if source_key(&url, git_ref.as_deref(), subdir.as_deref()) != *key {
                return refuse("names another source");
            }
            // No commit yet: cloned by `AgentTools.catchUp`.
            let at = now_timestamp();
            rows::insert_source(
                c,
                &uuid::Uuid::new_v4().to_string(),
                &url,
                git_ref.as_deref(),
                subdir.as_deref(),
                &source_name(&url),
                "",
                &at,
            )?;
            Ok(())
        }),
    )
}

/// The fields: every global skill and server here, and those `known` (entries other hosts sent) that this host lacks.
pub fn fields(c: &Connection, known: &[String]) -> Result<Vec<Field>, SyncError> {
    let skills = rows::skills(c, None)
        .map_err(defect)?
        .into_iter()
        .filter(|s| s.source_id.is_none())
        .map(|s| s.name)
        .collect();
    let servers = rows::servers(c, None)
        .map_err(defect)?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let sources = rows::sources(c)
        .map_err(defect)?
        .iter()
        .map(key_of)
        .collect();
    let mut out: Vec<Field> = names_of(SKILL, known, skills)
        .into_iter()
        .map(skill_field)
        .collect();
    out.extend(
        names_of(SERVER, known, servers)
            .into_iter()
            .map(server_field),
    );
    out.extend(
        names_of(SOURCE, known, sources)
            .into_iter()
            .map(source_field),
    );
    Ok(out)
}
