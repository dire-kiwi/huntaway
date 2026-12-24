//! `huntaway rpc`: calls a test server's methods from the shell. Never a board in use: only a server on this computer that
//! `scripts/test-server.sh` started.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::RPC;
use crate::contract;
use crate::platform::config::{Args, process_env};

const LIVE_PORTS: &[u16] = &[7878, 7879];

fn fail(code: u8, why: &str) -> u8 {
    eprintln!("huntaway rpc: {why}");
    code
}

/// A command's flags and its other words, which may be anywhere among them.
fn split(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut flags, mut words) = (vec![], vec![]);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg.starts_with("--") {
            flags.push(arg.clone());
            if arg == "--env" {
                flags.extend(args.next().cloned());
            }
        } else {
            words.push(arg.clone());
        }
    }
    (flags, words)
}

fn env_file(given: Option<String>) -> Result<PathBuf, String> {
    let named = given.or_else(|| process_env("HUNTAWAY_TEST_ENV").filter(|e| !e.is_empty()));
    let worktree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.huntaway-test-env");
    let candidates = named.clone().map_or_else(|| vec![PathBuf::from(".huntaway-test-env"), worktree], |n| vec![PathBuf::from(n)]);
    for path in &candidates {
        if path.exists() {
            return Ok(if path.is_dir() { path.join("env") } else { path.clone() });
        }
    }
    Err(match named {
        Some(name) => format!("no env file at {name} (is the test server stopped?)"),
        None => "no test server: start one with scripts/test-server.sh, or pass --env <data dir>/env".into(),
    })
}

fn variables(text: &str) -> HashMap<String, String> {
    let unquoted = |v: &str| {
        let v = v.trim();
        ['\'', '"'].iter().find_map(|q| v.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(v).to_owned()
    };
    let line = |l: &str| {
        let l = l.trim_start();
        let (name, value) = l.strip_prefix("export ").unwrap_or(l).trim_start().split_once('=')?;
        name.starts_with("HUNTAWAY_TEST_").then(|| (name.to_owned(), unquoted(value)))
    };
    text.lines().filter_map(line).collect()
}

fn server(given: Option<String>) -> Result<(reqwest::Url, String), String> {
    let file = env_file(given)?;
    let shown = file.display();
    let vars = variables(&std::fs::read_to_string(&file).map_err(|_| format!("can't read {shown} (is the test server stopped?)"))?);
    let var = |name: &str| vars.get(name).filter(|v| !v.is_empty());
    let (Some(url), Some(token)) = (var("HUNTAWAY_TEST_URL"), var("HUNTAWAY_TEST_TOKEN")) else {
        return Err(format!("{shown} has no HUNTAWAY_TEST_URL or HUNTAWAY_TEST_TOKEN"));
    };
    let parsed = reqwest::Url::parse(url).ok().filter(|u| u.scheme() == "http" && ["127.0.0.1", "localhost"].contains(&u.host_str().unwrap_or_default()));
    let Some(parsed) = parsed else { return Err(format!("{url} isn't a test server: only servers on http://127.0.0.1 are allowed")) };
    if parsed.port().is_some_and(|p| LIVE_PORTS.contains(&p)) {
        return Err(format!("{url} is a live board's port, not a test server's"));
    }
    Ok((parsed, token.clone()))
}

/// A method a board's owner can call: all but what linked hosts call each other with.
fn ours(name: &str) -> Option<&'static contract::Method> {
    contract::method(name).filter(|m| m.scope.as_deref() != Some("link"))
}

pub async fn run(args: &[String]) -> u8 {
    let (flags, words) = split(args);
    let args = match Args::read(RPC, &flags) {
        Ok(args) => args,
        Err(why) => return fail(2, &why),
    };
    if args.is_on("list", &process_env, RPC) {
        println!("{}", contract::methods().into_iter().filter(|m| ours(m).is_some()).collect::<Vec<_>>().join("\n"));
        return 0;
    }
    let Some(name) = words.first() else { return fail(2, "usage: huntaway rpc <method> [json], or huntaway rpc --list") };
    let Some(method) = ours(name) else { return fail(2, &format!("no method {name} (huntaway rpc --list lists them)")) };
    let text = words.get(1).map_or("{}", String::as_str);
    let mut payload: Value = match serde_json::from_str(text) {
        Ok(payload) => payload,
        Err(e) => return fail(2, &format!("{name} doesn't take that payload: {e}")),
    };
    if payload == json!({}) && method.payload.check(&payload).is_err() {
        payload = Value::Null;
    }
    if let Err(why) = method.payload.check(&payload) {
        return fail(2, &format!("{name} doesn't take that payload: {why}"));
    }
    match server(args.text("env", &process_env, RPC)) {
        Ok((url, token)) => call(url, &token, name, payload, method.streams).await,
        Err(why) => fail(1, &why),
    }
}

/// One call of a server on this computer: its answer, if it gave one.
pub async fn ask(http: &reqwest::Client, base: &str, token: &str, name: &str, payload: &Value) -> Option<Value> {
    let body = format!("{}\n", json!({"_tag": "Request", "id": "1", "tag": name, "payload": payload, "headers": []}));
    let asked = http.post(format!("{base}/api/rpc")).bearer_auth(token).header("content-type", "application/ndjson").body(body);
    let text = asked.timeout(std::time::Duration::from_secs(10)).send().await.ok()?.text().await.ok()?;
    let exit = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|m| m["_tag"] == "Exit")?;
    (exit["exit"]["_tag"] == "Success").then(|| exit["exit"]["value"].clone())
}

async fn call(url: reqwest::Url, token: &str, name: &str, payload: Value, streams: bool) -> u8 {
    let gone = |e: reqwest::Error| fail(1, &format!("{e} (is the test server running?)"));
    let body = format!("{}\n", json!({"_tag": "Request", "id": "1", "tag": name, "payload": payload, "headers": []}));
    let asked = reqwest::Client::new().post(format!("{}/api/rpc", url.as_str().trim_end_matches('/'))).bearer_auth(token);
    let mut answer = match asked.header("content-type", "application/ndjson").body(body).send().await {
        Ok(answer) => answer,
        Err(e) => return gone(e),
    };
    let mut rest: Vec<u8> = vec![];
    loop {
        match answer.chunk().await {
            Ok(Some(more)) => rest.extend_from_slice(&more),
            Ok(None) => return fail(1, "the server ended the call without an answer"),
            Err(e) => return gone(e),
        }
        while let Some(at) = rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = rest.drain(..=at).collect();
            let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
            match message["_tag"].as_str().unwrap_or_default() {
                "Chunk" => message["values"].as_array().into_iter().flatten().for_each(|v| println!("{v}")),
                "Exit" => return ended(&message["exit"], streams),
                "Defect" => return fail(1, &format!("the call failed: {}", message["defect"])),
                _ => {}
            }
        }
    }
}

fn ended(exit: &Value, streams: bool) -> u8 {
    if exit["_tag"] == "Success" {
        if !streams && !exit["value"].is_null() {
            println!("{}", serde_json::to_string_pretty(&exit["value"]).unwrap_or_default());
        }
        return 0;
    }
    match exit["cause"].as_array().into_iter().flatten().find(|c| c["_tag"] == "Fail") {
        Some(failed) => {
            eprintln!("{}", failed["error"]);
            1
        }
        None => fail(1, &format!("the call failed: {}", exit["cause"][0]["defect"].as_str().unwrap_or("it was interrupted"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_env_file() {
        let vars = variables("export HUNTAWAY_TEST_URL='http://127.0.0.1:1'\nHUNTAWAY_TEST_TOKEN=\"t\"\nPATH=/bin\n");
        assert_eq!(vars.len(), 2);
        assert_eq!((vars["HUNTAWAY_TEST_URL"].as_str(), vars["HUNTAWAY_TEST_TOKEN"].as_str()), ("http://127.0.0.1:1", "t"));
    }
}
