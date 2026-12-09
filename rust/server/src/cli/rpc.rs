//! `huntaway rpc <method> [json]` (apps/server/src/cli/rpc.ts; docs/plan/05-protocol.md, The CLI as a client): one
//! call to a test server over `POST /api/rpc`, its result printed as JSON (a stream's messages one line each), its
//! error on stderr with exit 1, and exit 2 for a method the contract doesn't have or a payload it doesn't take. Like
//! the TypeScript's it reaches nothing but a test server on 127.0.0.1, never a live board's port.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use huntaway_protocol::ndjson;
use huntaway_protocol::rpc as p;
use serde_json::Value;

/// A refusal: what it says (after `huntaway rpc: `), and the exit code.
struct Refused(i32, String);

/// The live boards' ports: the old server's and the new one's defaults.
const LIVE_PORTS: [u16; 2] = [7878, 7879];

/// The methods whose success is `Schema.Void` (`type Success = ()` in huntaway-protocol): their `null` prints nothing,
/// as the TypeScript's `undefined` does. A test holds it to the generated contract.
pub const VOID_SUCCESS: &[&str] = &[
    "admin.installService",
    "admin.restart",
    "admin.rollback",
    "admin.updateRelease",
    "agentTools.removeServer",
    "agentTools.removeSkill",
    "agentTools.removeSource",
    "agentTools.setSwitch",
    "automations.delete",
    "configs.delete",
    "git.apply",
    "git.discard",
    "git.reset",
    "git.stage",
    "git.unstage",
    "hub.devices.revoke",
    "hub.devices.stopPairing",
    "hub.devices.unpair",
    "hub.hosts.remove",
    "hub.hosts.update",
    "hub.push.test",
    "hub.push.unsubscribe",
    "images.remove",
    "learning.remove",
    "learning.removeComment",
    "link.upcallResult",
    "pens.delete",
    "profiles.delete",
    "projects.delete",
    "signIns.delete",
    "spaces.delete",
    "tasks.delete",
    "teleport.remove",
    "terminal.keepalive",
    "terminal.kill",
    "threads.actOnSuggestion",
    "workflows.delete",
];

/// Every method `huntaway rpc` can call (`CliRpcs`: public, the host's groups and the hub's; not `link.*`).
pub fn methods() -> Vec<&'static str> {
    let mut tags: Vec<&'static str> = p::all()
        .filter(|m| m.group != "LinkRpcs")
        .map(|m| m.tag)
        .collect();
    tags.sort_unstable();
    tags
}

/// Whether `payload` is what `tag` takes, as the server would decode it: its handler's decoding where this server
/// serves it, else the contract's (`rpc::catalog`).
pub fn decode(tag: &str, payload: &Value) -> Result<(), String> {
    match crate::rpc::registry().check(tag, payload) {
        Some(r) => r,
        None => crate::rpc::catalog::decode_payload(tag, payload),
    }
}

/// The test server's URL and token, from `--env` (a file or a data dir), `$HUNTAWAY_TEST_ENV` or `.huntaway-test-env`.
fn find_server(given: Option<&str>) -> Result<(String, String), Refused> {
    let from_variable = std::env::var("HUNTAWAY_TEST_ENV").ok();
    let candidates: Vec<PathBuf> = match (given, &from_variable) {
        (Some(g), _) => vec![PathBuf::from(g)],
        (None, Some(v)) => vec![PathBuf::from(v)],
        (None, None) => {
            let mut c = vec![huntaway_platform::config::absolute(Path::new(
                ".huntaway-test-env",
            ))];
            if let Some(checkout) = huntaway_platform::config::this_checkout() {
                c.push(checkout.join(".huntaway-test-env"));
            }
            c
        }
    };
    let mut file = None;
    for candidate in &candidates {
        let Ok(meta) = std::fs::metadata(candidate) else {
            continue;
        };
        file = Some(if meta.is_dir() {
            candidate.join("env")
        } else {
            candidate.clone()
        });
        break;
    }
    let Some(file) = file else {
        return Err(Refused(
            1,
            if given.is_some() || from_variable.is_some() {
                format!(
                    "no env file at {} (is the test server stopped?)",
                    candidates
                        .iter()
                        .map(|c| c.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" or ")
                )
            } else {
                "no test server: start one with scripts/test-server.sh, or pass --env <data dir>/env".into()
            },
        ));
    };
    let text = std::fs::read_to_string(&file).map_err(|_| {
        Refused(
            1,
            format!(
                "can't read {} (is the test server stopped?)",
                file.display()
            ),
        )
    })?;
    let mut url = None;
    let mut token = None;
    for line in text.split('\n') {
        let rest = line.trim_start();
        let rest = rest
            .strip_prefix("export")
            .filter(|r| r.starts_with(char::is_whitespace))
            .map(str::trim_start)
            .unwrap_or(rest);
        let Some((name, value)) = rest.split_once('=') else {
            continue;
        };
        if !name.starts_with("HUNTAWAY_TEST_")
            || !name[14..].chars().all(|c| c.is_alphanumeric() || c == '_')
            || name.len() == 14
        {
            continue;
        }
        let v = value.trim();
        let v = ["'", "\""]
            .iter()
            .find_map(|q| {
                v.strip_prefix(q)
                    .and_then(|x| x.strip_suffix(q))
                    .filter(|_| v.len() >= 2)
            })
            .unwrap_or(v)
            .to_owned();
        match name {
            "HUNTAWAY_TEST_URL" => url = Some(v),
            "HUNTAWAY_TEST_TOKEN" => token = Some(v),
            _ => {}
        }
    }
    let (Some(url), Some(token)) = (url, token.filter(|t| !t.is_empty())) else {
        return Err(Refused(
            1,
            format!(
                "{} has no HUNTAWAY_TEST_URL or HUNTAWAY_TEST_TOKEN",
                file.display()
            ),
        ));
    };
    let parsed = url::Url::parse(&url).ok();
    let local = parsed.as_ref().is_some_and(|u| {
        u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1") | Some("localhost"))
    });
    if !local {
        return Err(Refused(
            1,
            format!("{url} isn't a test server: only servers on http://127.0.0.1 are allowed"),
        ));
    }
    if parsed
        .and_then(|u| u.port())
        .is_some_and(|p| LIVE_PORTS.contains(&p))
    {
        return Err(Refused(
            1,
            format!("{url} is a live board's port, not a test server's"),
        ));
    }
    Ok((url, token))
}

/// What a defect reads as, as JavaScript's `String(defect)` gives it.
fn defect_text(defect: &Value) -> String {
    match defect {
        Value::String(s) => s.clone(),
        Value::Object(o) => match o.get("message").and_then(Value::as_str) {
            Some(m) => format!(
                "{}: {m}",
                o.get("name").and_then(Value::as_str).unwrap_or("Error")
            ),
            None => serde_json::to_string(defect).unwrap_or_default(),
        },
        other => other.to_string(),
    }
}

async fn call(method: &str, json: Option<&str>, env: Option<&str>) -> Result<(), Refused> {
    if !methods().contains(&method) {
        return Err(Refused(
            2,
            format!("no method {method} (huntaway rpc --list lists them)"),
        ));
    }
    // A method that takes no payload takes `null`.
    let void = decode(method, &Value::Null).is_ok();
    // Absent is no payload, or `{}` for one whose fields are all optional.
    let text = if void {
        match json {
            None => None,
            Some(j) if j.trim() == "{}" => None,
            Some(j) => Some(j.to_owned()),
        }
    } else {
        Some(json.unwrap_or("{}").to_owned())
    };
    let payload = match &text {
        None => None,
        Some(t) => {
            let refuse =
                |why: String| Refused(2, format!("{method} doesn't take that payload: {why}"));
            let value: Value = huntaway_protocol::json_text::from_str(t)
                .map_err(|_| refuse("Expected a valid JSON string".into()))?;
            if !void && let Err(why) = decode(method, &value) {
                return Err(refuse(why));
            }
            // A method without a payload is given none, whatever was said.
            (!void).then_some(value)
        }
    };
    let (url, token) = find_server(env)?;
    let request = serde_json::json!({
        "_tag": "Request", "id": "0", "tag": method, "payload": payload.unwrap_or(Value::Null), "headers": [],
    });
    let endpoint = format!("{}/api/rpc", url.trim_end_matches('/'));
    let transport = || {
        Refused(
            1,
            format!(
                "~effect/rpc/RpcClientError: HttpError: Transport error (POST {endpoint}/) (is the test server running?)"
            ),
        )
    };
    let response = huntaway_platform::http::client()
        .post(&endpoint)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/ndjson")
        .body(format!("{request}\n"))
        .send()
        .await
        .map_err(|_| transport())?;
    let mut body = response.bytes_stream();
    // Read as `JSON.parse` reads it: the TypeScript host sends stored text as it is, a cut emoji's lone surrogate escape
    // included (printed here as U+FFFD), and JSON nested deeper than serde_json's 128 levels.
    let mut parser = ndjson::Parser::new(ndjson::RPC_MAX_MESSAGE);
    loop {
        let Some(chunk) = body.next().await else {
            return Err(Refused(
                1,
                "the call failed: the server ended the answer without an exit (is the test server running?)".into(),
            ));
        };
        let lines = parser
            .decode_lines(&chunk.map_err(|_| transport())?)
            .map_err(|e| Refused(1, format!("the call failed: {e:?}")))?;
        for line in lines {
            let message = match line {
                Ok(message) => message,
                Err(bad) if bad.request_id.as_deref() == Some("0") => {
                    return Err(Refused(
                        1,
                        format!("the call failed: its answer can't be read: {}", bad.error),
                    ));
                }
                Err(_) => continue,
            };
            match message.get("_tag").and_then(Value::as_str) {
                Some("Chunk") => {
                    for v in message["values"].as_array().into_iter().flatten() {
                        println!("{}", serde_json::to_string(v).unwrap_or_default());
                    }
                }
                Some("Exit") => return finish(&message["exit"], VOID_SUCCESS.contains(&method)),
                Some("Defect") => {
                    return Err(Refused(
                        1,
                        format!("the call failed: {}", defect_text(&message["defect"])),
                    ));
                }
                _ => {}
            }
        }
    }
}

/// A request's exit: its value printed (none for a method that answers nothing), else its error on stderr.
fn finish(exit: &Value, void: bool) -> Result<(), Refused> {
    if exit["_tag"] == "Success" {
        if let Some(v) = exit.get("value").filter(|_| !void) {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        }
        return Ok(());
    }
    let causes = exit["cause"].as_array().cloned().unwrap_or_default();
    if let Some(fail) = causes.iter().find(|c| c["_tag"] == "Fail") {
        eprintln!(
            "{}",
            serde_json::to_string(&fail["error"]).unwrap_or_default()
        );
        return Err(Refused(1, String::new()));
    }
    let defect = causes
        .iter()
        .find(|c| c["_tag"] == "Die")
        .map(|c| defect_text(&c["defect"]))
        .unwrap_or_else(|| "interrupted".into());
    Err(Refused(1, format!("the call failed: {defect}")))
}

/// `huntaway rpc`: the exit code.
pub fn run(method: Option<String>, json: Option<String>, env: Option<String>, list: bool) -> i32 {
    if list {
        println!("{}", methods().join("\n"));
        return 0;
    }
    let Some(method) = method else {
        eprintln!("huntaway rpc: usage: huntaway rpc <method> [json], or huntaway rpc --list");
        return 2;
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("huntaway rpc: {e}");
            return 1;
        }
    };
    match rt.block_on(call(&method, json.as_deref(), env.as_deref())) {
        Ok(()) => 0,
        Err(Refused(code, message)) => {
            if !message.is_empty() {
                eprintln!("huntaway rpc: {message}");
            }
            code
        }
    }
}
