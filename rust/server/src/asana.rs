//! Asana's API, for linking its tasks.

use std::time::Duration;

use futures_util::future::try_join_all;
use serde_json::Value;

use crate::app::App;
use crate::contract::types::AsanaTask;
use crate::error::{Error, Res, external, unavailable};
use crate::platform::row::Rows;

const FIELDS: &str = "name,completed,permalink_url,notes,assignee.name,projects.name,workspace.name";

fn failed(why: impl std::fmt::Display) -> Error {
    external("Asana", why.to_string())
}
fn no_task() -> Error {
    failed("Asana has no such task, or the token can't see it")
}

async fn get(app: &App, token: &str, path: &str, query: &[(&str, &str)]) -> Res<Value> {
    let asked = app.http.get(format!("{}{path}", app.config.asana_url)).query(query).bearer_auth(token).timeout(Duration::from_secs(15));
    let other = |e: reqwest::Error| {
        failed(if e.is_timeout() { "Asana: Asana took more than 15 seconds".into() } else { format!("Asana: {}", crate::error::request(&e)) })
    };
    let answer = asked.send().await.map_err(other)?;
    let status = answer.status();
    let mut body: Value = answer.json().await.unwrap_or_default();
    match status.as_u16() {
        200..=299 => Ok(body["data"].take()),
        401 => Err(failed("Asana didn't accept the token; check it in Asana's developer console, or connect again")),
        403 | 404 => Err(no_task()),
        n => Err(failed(format!("Asana: {}", body["errors"][0]["message"].as_str().map_or_else(|| format!("HTTP {n}"), str::to_owned)))),
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

fn task_of(v: &Value) -> Option<AsanaTask> {
    let gid = text(&v["gid"])?;
    Some(AsanaTask {
        name: text(&v["name"]).unwrap_or_default(),
        url: text(&v["permalink_url"]).unwrap_or_else(|| format!("https://app.asana.com/0/0/{gid}")),
        completed: v["completed"].as_bool().unwrap_or(false),
        notes: text(&v["notes"]).unwrap_or_default(),
        assignee: text(&v["assignee"]["name"]),
        projects: v["projects"].as_array().into_iter().flatten().filter_map(|p| text(&p["name"])).collect(),
        workspace: text(&v["workspace"]["name"]),
        gid,
    })
}

/// A task's id, from itself or its page's address.
fn task_gid(q: &str) -> Option<&str> {
    let gid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if q.len() >= 10 && gid(q) {
        return Some(q);
    }
    let rest = q.strip_prefix("https://").or_else(|| q.strip_prefix("http://"))?.strip_prefix("app.asana.com/")?;
    let parts: Vec<&str> = rest.split(['?', '#']).next()?.split('/').filter(|p| !p.is_empty()).collect();
    if let Some(at) = parts.iter().rposition(|p| *p == "task") {
        return parts.get(at + 1).copied().filter(|p| gid(p));
    }
    if parts.first() == Some(&"0") { parts.iter().skip(2).rev().copied().find(|p| gid(p)) } else { None }
}

/// Who a token is, as the board names them.
pub async fn me(app: &App, token: &str) -> Res<String> {
    let v = get(app, token, "/users/me", &[("opt_fields", "name,email,workspaces")]).await?;
    let name = text(&v["name"]).unwrap_or_default();
    let email = v["email"].as_str().filter(|e| *e != name);
    Ok(crate::profiles::label(&name, email))
}

pub async fn search(app: &App, profile: &str, q: &str) -> Res<Vec<AsanaTask>> {
    let (profile, token) = app.read(|t| {
        let token: Option<String> = t.one("SELECT asana_token FROM profiles WHERE id = ?", [profile])?;
        Ok((crate::profiles::need(t, profile)?, token))
    })?;
    let name = &profile.name;
    if !profile.asana_enabled {
        return Err(unavailable("asana", format!("Asana is turned off for the {name} profile (Settings → Profiles)")));
    }
    let token = token.ok_or_else(|| unavailable("asana", format!("the {name} profile isn't connected to Asana")))?;
    let q = q.trim();
    if let Some(gid) = task_gid(q) {
        let found = get(app, &token, &format!("/tasks/{gid}"), &[("opt_fields", FIELDS)]).await?;
        return task_of(&found).map(|t| vec![t]).ok_or_else(no_task);
    }
    let v = get(app, &token, "/users/me", &[("opt_fields", "name,email,workspaces")]).await?;
    let spaces = v["workspaces"].as_array().into_iter().flatten().filter_map(|w| w["gid"].as_str());
    let found = try_join_all(spaces.map(|w| {
        let path = format!("/workspaces/{w}/typeahead");
        let token = &token;
        async move { get(app, token, &path, &[("resource_type", "task"), ("query", q), ("count", "25"), ("opt_fields", FIELDS)]).await }
    }))
    .await?;
    let mut tasks: Vec<AsanaTask> = found.iter().filter_map(Value::as_array).flatten().filter_map(task_of).collect();
    tasks.sort_by_key(|t| t.completed);
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_by_its_address() {
        assert_eq!(task_gid("1200000000000001"), Some("1200000000000001"));
        assert_eq!(task_gid("123"), None);
        assert_eq!(task_gid("https://app.asana.com/0/11/22/f"), Some("22"));
        assert_eq!(task_gid("https://app.asana.com/1/5/project/11/task/33?focus=true"), Some("33"));
        assert_eq!(task_gid("https://example.com/0/11/22"), None);
    }
}
