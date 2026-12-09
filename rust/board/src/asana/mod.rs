//! Asana (apps/server/src/profiles/Asana.ts; docs/plan/06-server.md, "As built in 6.11: Asana and config archives"),
//! for linking a task to the Asana task it's for. A profile connects with a personal access token (`profiles.update`'s
//! `asana_token`, checked here with [`Asana::me`]); the link dialog finds tasks with Asana's typeahead search across
//! the user's workspaces, or by a pasted task URL ([`Asana::search`]). The link itself is the task's `external_links`.
//! Asana's address is `ServerConfig.asana_url` (`HUNTAWAY_ASANA_URL`), so tests and test servers talk to a fake
//! (`fake-asana`, this crate's binary).
//!
//! What crosses the network is behind [`Http`] (usage's trait), so the cases can answer it themselves too.

pub mod fake;

use std::sync::Arc;
use std::time::Duration;

use huntaway_protocol::rpc::asana::AsanaTask;
use serde_json::Value;

use crate::usage::http::{Http, Network, Request};

/// How many tasks a search finds at most in each workspace (Asana's typeahead takes up to 100).
const SEARCH_RESULTS: usize = 25;

const TASK_FIELDS: &str =
    "name,completed,permalink_url,notes,assignee.name,projects.name,workspace.name";

/// How long a call to Asana may take.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// What kind of failure: `Unauthorized` is Asana turning the token down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Unauthorized,
    NotFound,
    Other,
}

/// Why a call to Asana failed, in words for the user (`AsanaFailed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsanaFailed {
    pub kind: Kind,
    pub message: String,
}

fn failed(kind: Kind, other: &str) -> AsanaFailed {
    let message = match kind {
        Kind::Unauthorized => {
            "Asana didn't accept the token; check it in Asana's developer console, or connect again"
                .to_owned()
        }
        Kind::NotFound => "Asana has no such task, or the token can't see it".to_owned(),
        Kind::Other => format!("Asana: {other}"),
    };
    AsanaFailed { kind, message }
}

/// The Asana user a token belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsanaUser {
    pub name: String,
    pub email: Option<String>,
    /// Workspace gids.
    pub workspaces: Vec<String>,
}

/// How the profile shows who it's connected as (`asanaLabel`).
pub fn asana_label(u: &AsanaUser) -> String {
    match &u.email {
        Some(e) if !e.is_empty() && *e != u.name => format!("{} ({e})", u.name),
        _ => u.name.clone(),
    }
}

fn str_of(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn name_of(v: &Value) -> Option<String> {
    str_of(v.as_object().and_then(|o| o.get("name")))
}

fn gid_of(v: &Value) -> Option<String> {
    str_of(v.as_object().and_then(|o| o.get("gid")))
}

/// An Asana task from what the API answered, or None for one without a (string) gid (`asanaTask`). What Asana answers
/// is read leniently: a field of the wrong kind is as good as missing.
pub fn asana_task(v: &Value) -> Option<AsanaTask> {
    let o = v.as_object()?;
    let gid = o.get("gid")?.as_str()?.to_owned();
    Some(AsanaTask {
        name: str_of(o.get("name")).unwrap_or_default(),
        url: str_of(o.get("permalink_url"))
            .unwrap_or_else(|| format!("https://app.asana.com/0/0/{gid}")),
        completed: o.get("completed").and_then(Value::as_bool).unwrap_or(false),
        notes: str_of(o.get("notes")).unwrap_or_default(),
        assignee: o.get("assignee").and_then(name_of),
        projects: match o.get("projects") {
            Some(Value::Array(a)) => a.iter().filter_map(name_of).collect(),
            _ => vec![],
        },
        workspace: o.get("workspace").and_then(name_of),
        gid,
    })
}

/// `s` if it's a gid (digits).
fn as_gid(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
}

/// The task an Asana task URL (or a bare gid of 10 digits or more) names (`taskGid`):
/// `https://app.asana.com/0/<project>/<task>` (`/f` after it, or `/0/<project>/<task>/<subtask>`), or the newer
/// `https://app.asana.com/1/<workspace>/project/<project>/task/<task>`.
pub fn task_gid(q: &str) -> Option<String> {
    if q.len() >= 10
        && let Some(g) = as_gid(Some(q))
    {
        return Some(g);
    }
    let rest = q
        .strip_prefix("https://")
        .or_else(|| q.strip_prefix("http://"))?;
    let rest = rest.strip_prefix("app.asana.com/")?;
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if let Some(i) = parts.iter().rposition(|p| *p == "task") {
        return as_gid(parts.get(i + 1).copied());
    }
    if parts.len() >= 2 && parts[0] == "0" {
        return parts[2..].iter().rev().find_map(|p| as_gid(Some(p)));
    }
    None
}

/// Asana's API, as the profile's token.
pub struct Asana {
    url: String,
    http: Arc<dyn Http>,
}

impl Asana {
    /// Asana at `url` (`ServerConfig.asana_url`), over the network.
    pub fn new(url: impl Into<String>) -> Asana {
        // Asana's own 15 s is what a slow call fails with; the network's is only a backstop.
        Asana::with(url, Arc::new(Network::with_timeout(TIMEOUT * 2)))
    }

    pub fn with(url: impl Into<String>, http: Arc<dyn Http>) -> Asana {
        Asana {
            url: url.into(),
            http,
        }
    }

    /// Asana's `data` for a GET of `path` (`Value::Null` for none), or why there's none.
    async fn get(
        &self,
        token: &str,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Value, AsanaFailed> {
        let whole = format!("{}{path}", self.url);
        let Ok(mut url) = url::Url::parse(&whole) else {
            return Err(failed(Kind::Other, &format!("bad URL {whole}")));
        };
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in query {
                pairs.append_pair(k, v);
            }
        }
        let request = Request {
            url: url.to_string(),
            headers: vec![("authorization".into(), format!("Bearer {token}"))],
            json: None,
        };
        let res = match tokio::time::timeout(TIMEOUT, self.http.send(request)).await {
            Err(_) => return Err(failed(Kind::Other, "Asana took more than 15 seconds")),
            Ok(Err(e)) => return Err(failed(Kind::Other, &e)),
            Ok(Ok(r)) => r,
        };
        let body = huntaway_protocol::json_text::from_str::<Value>(&res.body).ok();
        let field = |k: &str| {
            body.as_ref()
                .and_then(|b| b.as_object())
                .and_then(|o| o.get(k))
                .cloned()
        };
        match res.status {
            200..=299 => Ok(field("data").unwrap_or(Value::Null)),
            401 => Err(failed(Kind::Unauthorized, "")),
            403 | 404 => Err(failed(Kind::NotFound, "")),
            status => {
                let message = match field("errors") {
                    Some(Value::Array(a)) => a
                        .first()
                        .and_then(|f| str_of(f.as_object().and_then(|o| o.get("message")))),
                    _ => None,
                };
                Err(failed(
                    Kind::Other,
                    &message.unwrap_or_else(|| format!("HTTP {status}")),
                ))
            }
        }
    }

    /// Who a token belongs to, which also checks it.
    pub async fn me(&self, token: &str) -> Result<AsanaUser, AsanaFailed> {
        let v = self
            .get(
                token,
                "/users/me",
                &[("opt_fields", "name,email,workspaces")],
            )
            .await?;
        let o = v.as_object();
        let field = |k: &str| o.and_then(|o| o.get(k));
        Ok(AsanaUser {
            name: str_of(field("name")).unwrap_or_default(),
            email: str_of(field("email")),
            workspaces: match field("workspaces") {
                Some(Value::Array(a)) => a.iter().filter_map(gid_of).collect(),
                _ => vec![],
            },
        })
    }

    pub async fn task(&self, token: &str, gid: &str) -> Result<AsanaTask, AsanaFailed> {
        let v = self
            .get(
                token,
                &format!("/tasks/{gid}"),
                &[("opt_fields", TASK_FIELDS)],
            )
            .await?;
        asana_task(&v).ok_or_else(|| failed(Kind::NotFound, ""))
    }

    /// The tasks a search finds: the task a pasted URL (or gid) names, or else those whose names match `q` in each of
    /// the user's workspaces (with `q` empty, those Asana ranks first), open ones first.
    pub async fn search(&self, token: &str, given: &str) -> Result<Vec<AsanaTask>, AsanaFailed> {
        let q = given.trim();
        if let Some(gid) = task_gid(q) {
            return Ok(vec![self.task(token, &gid).await?]);
        }
        let user = self.me(token).await?;
        let count = SEARCH_RESULTS.to_string();
        let query = [
            ("resource_type", "task"),
            ("query", q),
            ("count", count.as_str()),
            ("opt_fields", TASK_FIELDS),
        ];
        let paths: Vec<String> = user
            .workspaces
            .iter()
            .map(|w| format!("/workspaces/{w}/typeahead"))
            .collect();
        let mut tasks = vec![];
        // Four workspaces at a time, as the TypeScript's `concurrency: 4`.
        for some in paths.chunks(4) {
            let calls: Vec<_> = some.iter().map(|p| self.get(token, p, &query)).collect();
            for list in futures_util::future::join_all(calls).await {
                if let Value::Array(a) = list? {
                    tasks.extend(a.iter().filter_map(asana_task));
                }
            }
        }
        // Stable, so each workspace's keep Asana's order.
        tasks.sort_by_key(|t| t.completed);
        Ok(tasks)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::fake::{ASANA_TOKEN, FakeAsana};
    use super::{Asana, Kind, asana_label, task_gid};

    fn names(ts: &[huntaway_protocol::rpc::asana::AsanaTask]) -> Vec<&str> {
        ts.iter().map(|t| t.name.as_str()).collect()
    }

    // searches_every_workspace_and_finds_tasks_by_url
    #[tokio::test]
    async fn searches_every_workspace_and_finds_tasks_by_url() {
        let base = "http://fake.asana";
        let asana = Asana::with(base, Arc::new(FakeAsana { base: base.into() }));
        let user = asana.me(ASANA_TOKEN).await.unwrap();
        assert_eq!(asana_label(&user), "Ivy (ivy@example.com)");
        assert_eq!(user.workspaces, ["100", "200"]);
        assert_eq!(asana.me("nope").await.unwrap_err().kind, Kind::Unauthorized);
        // Open tasks first, each workspace's in Asana's order.
        assert_eq!(
            names(&asana.search(ASANA_TOKEN, "").await.unwrap()),
            ["Fix signup", "Write docs", "Fix login"]
        );
        assert_eq!(
            names(&asana.search(ASANA_TOKEN, " fix ").await.unwrap()),
            ["Fix signup", "Fix login"]
        );
        let found = asana
            .search(ASANA_TOKEN, "https://app.asana.com/0/1/1002/f")
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        let t = &found[0];
        assert_eq!(
            (t.gid.as_str(), t.url.as_str(), t.notes.as_str()),
            (
                "1002",
                "https://app.asana.com/0/1/1002",
                "Notes for Fix signup"
            )
        );
        assert_eq!(t.assignee.as_deref(), Some("Ivy"));
        assert_eq!(t.projects, ["Web"]);
        assert_eq!(t.workspace.as_deref(), Some("Acme"));
        let gone = asana
            .search(ASANA_TOKEN, "https://app.asana.com/0/1/5555")
            .await
            .unwrap_err();
        assert_eq!(gone.kind, Kind::NotFound);
        // Asana not there at all.
        let none = Asana::with(
            "http://elsewhere",
            Arc::new(FakeAsana { base: base.into() }),
        );
        let e = none.me(ASANA_TOKEN).await.unwrap_err();
        assert_eq!(e.kind, Kind::Other);
        assert!(e.message.starts_with("Asana: "), "{}", e.message);
    }

    // reads_task_urls
    #[test]
    fn reads_task_urls() {
        let g = |s: &str| task_gid(s);
        assert_eq!(
            g("https://app.asana.com/0/1200000000000001/1200000000000002").as_deref(),
            Some("1200000000000002")
        );
        assert_eq!(
            g("https://app.asana.com/0/1200000000000001/1200000000000002/f").as_deref(),
            Some("1200000000000002")
        );
        assert_eq!(
            g("https://app.asana.com/0/0/1200000000000002?focus=true").as_deref(),
            Some("1200000000000002")
        );
        assert_eq!(
            g("https://app.asana.com/1/1111111111/project/2222222222/task/3333333333").as_deref(),
            Some("3333333333")
        );
        assert_eq!(
            g("https://app.asana.com/1/1111111111/task/3333333333?focus=true").as_deref(),
            Some("3333333333")
        );
        assert_eq!(g("1200000000000002").as_deref(), Some("1200000000000002"));
        // A project, not a task.
        assert_eq!(g("https://app.asana.com/0/1200000000000001"), None);
        assert_eq!(
            g("https://app.asana.com/1/1111111111/project/2222222222/list"),
            None
        );
        // Words and short numbers are searched for.
        assert_eq!(g("fix login"), None);
        assert_eq!(g("2024"), None);
        assert_eq!(g("https://example.com/0/1/2"), None);
    }
}
