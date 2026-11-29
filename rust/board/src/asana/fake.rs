//! The fake Asana (packages/testing/bin/fake-asana.ts, the same data and answers): one token ([`ASANA_TOKEN`]), two
//! workspaces (100: "Fix login" done and "Fix signup" open; 200: "Write docs"), answering `/users/me`, each
//! workspace's typeahead for tasks, and a task by its gid. [`answer`] is what it answers; the `fake-asana` binary
//! serves it over HTTP (for test servers, `HUNTAWAY_ASANA_URL`), and [`FakeAsana`] is it as an [`Http`] for tests.

use serde_json::{Value, json};

use crate::usage::http::{Http, Request, Response, Sending};

/// The token the fake takes.
pub const ASANA_TOKEN: &str = "good-token";

/// A task as Asana's API has it (`asanaTaskJson`).
pub fn task_json(gid: &str, name: &str, completed: bool) -> Value {
    json!({
        "gid": gid,
        "name": name,
        "completed": completed,
        "permalink_url": format!("https://app.asana.com/0/1/{gid}"),
        "notes": format!("Notes for {name}"),
        "assignee": { "name": "Ivy" },
        "projects": [{ "name": "Web" }],
        "workspace": { "name": "Acme" },
    })
}

fn workspaces() -> Vec<(&'static str, Vec<Value>)> {
    vec![
        (
            "100",
            vec![
                task_json("1001", "Fix login", true),
                task_json("1002", "Fix signup", false),
            ],
        ),
        ("200", vec![task_json("2001", "Write docs", false)]),
    ]
}

/// The status and body for a GET of `target` (path and query) with `authorization`.
pub fn answer(target: &str, authorization: Option<&str>) -> (u16, Value) {
    let errors = |m: &str| json!({ "errors": [{ "message": m }] });
    if authorization != Some(format!("Bearer {ASANA_TOKEN}").as_str()) {
        return (401, errors("Not Authorized"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let params: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let param = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let data = workspaces();
    if path == "/users/me" {
        let ws: Vec<Value> = data.iter().map(|(gid, _)| json!({ "gid": gid })).collect();
        return (
            200,
            json!({ "data": { "gid": "9", "name": "Ivy", "email": "ivy@example.com", "workspaces": ws } }),
        );
    }
    if let Some(w) = path
        .strip_prefix("/workspaces/")
        .and_then(|r| r.strip_suffix("/typeahead"))
        && !w.is_empty()
        && !w.contains('/')
    {
        if param("resource_type") != Some("task") {
            return (500, errors("resource_type must be task"));
        }
        let q = param("query").unwrap_or("").to_lowercase();
        let found: Vec<Value> = data
            .iter()
            .filter(|(gid, _)| *gid == w)
            .flat_map(|(_, ts)| ts.iter())
            .filter(|t| t["name"].as_str().unwrap_or("").to_lowercase().contains(&q))
            .cloned()
            .collect();
        return (200, json!({ "data": found }));
    }
    if let Some(gid) = path.strip_prefix("/tasks/")
        && !gid.is_empty()
        && !gid.contains('/')
    {
        return match data
            .iter()
            .flat_map(|(_, ts)| ts.iter())
            .find(|t| t["gid"] == gid)
        {
            Some(t) => (200, json!({ "data": t })),
            None => (404, errors("Unknown object")),
        };
    }
    (404, errors("no such route"))
}

/// The fake as the network, for tests: a request to `base` + target is answered by [`answer`]; any other fails as
/// a refused connection would.
pub struct FakeAsana {
    pub base: String,
}

impl Http for FakeAsana {
    fn send(&self, request: Request) -> Sending {
        let reply = match request.url.strip_prefix(&self.base) {
            Some(target) => {
                let auth = request
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                    .map(|(_, v)| v.as_str());
                let (status, body) = answer(target, auth);
                Ok(Response {
                    status,
                    body: body.to_string(),
                })
            }
            None => Err(format!("no fake Asana at {}", request.url)),
        };
        Box::pin(async move { reply })
    }
}
