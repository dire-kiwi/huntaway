//! What the board itself asks an ACP agent: which models it has, how much of its limits is used, and for titles.

use std::os::unix::fs::DirBuilderExt;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use super::{asking, command_line};
use crate::agents::codex::items::{list, text_of};
use crate::agents::codex::queries::Lately;
use crate::agents::is_antigravity;
use crate::agents::tokens::counts::Spent;
use crate::app::Inner;
use crate::contract::types::{Agent, AgentConfig, AgentModel, UsageLimit};
use crate::platform::config::expand;
use crate::platform::json;
use crate::platform::proc::{Out, Proc, proc};
use crate::platform::text::{head, some, uuid};
use crate::platform::time;

const MODELS_FOR: Duration = Duration::from_secs(600);
const LIMIT: Duration = Duration::from_secs(30);
const TITLE_LIMIT: Duration = Duration::from_secs(60);
/// What `acp-run --list-models` ends with when someone must sign in.
pub const SIGNED_OUT: u8 = 3;

static MODELS: Lately<Vec<AgentModel>> = Lately::new();

/// A folder that goes when this is dropped.
pub struct Folder(pub String);
impl Folder {
    pub fn new(app: &Inner) -> Result<Self, String> {
        let path = format!("{}/huntaway-acp-{}", app.config.tmp_dir, uuid());
        std::fs::DirBuilder::new().mode(0o700).create(&path).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self(path))
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn sign_in(command: Option<&str>) -> String {
    match command_line(command).0.as_str() {
        "agy" => "Antigravity isn't signed in: sign in by running `agy` once".into(),
        program => format!("{program} isn't signed in: sign in by running it once by itself"),
    }
}
/// Why a program failed, by the last thing it said.
fn why(out: &Out, what: &str) -> String {
    let last = out.stderr.trim().lines().last().and_then(some);
    last.map_or_else(|| format!("{what} exited with {}", out.code), |l| head(&l, 300).to_owned())
}

/// Our own adapter, to be asked something in a folder of its own, by a config or the CLI's own login.
pub fn adapter(app: &Inner, config: Option<&AgentConfig>, dir: &Folder, spec: impl FnOnce(&mut Value), with: &[&str]) -> Result<Proc, String> {
    let mut asked = asking(&dir.0, &config.map_or_else(|| (app.config.antigravity_bin.clone(), vec!["acp".into()]), |c| command_line(c.command.as_deref())));
    spec(&mut asked);
    let file = format!("{}/spec.json", dir.0);
    std::fs::write(&file, asked.to_string()).map_err(|e| format!("{file}: {e}"))?;
    let home = config.and_then(|c| some(&c.config_dir)).map(|d| ("GEMINI_HOME".to_owned(), Some(app.config.expand(&d))));
    let call = proc(&app.config.exe).arg("acp-run").args(with.iter().map(|w| (*w).to_owned())).arg(file).cwd(&dir.0);
    Ok(call.envs(app.config.agent_env().into_iter().chain(home)))
}
async fn ask(app: &Inner, config: &AgentConfig, spec: impl FnOnce(&mut Value), with: &[&str], then: impl FnOnce(Proc) -> Proc) -> Result<Out, String> {
    let dir = Folder::new(app)?;
    then(adapter(app, Some(config), &dir, spec, with)?).run().await
}

fn listed(stdout: &str) -> Option<Vec<AgentModel>> {
    let read = |line: &str| -> Option<Vec<AgentModel>> {
        let all: Value = json::from_str(line).ok()?;
        let efforts: Vec<String> = all["efforts"].as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        let one = |m: &Value| {
            Some(AgentModel {
                id: m["id"].as_str()?.to_owned(),
                name: m["name"].as_str()?.to_owned(),
                description: m["description"].as_str().map(str::to_owned),
                is_default: m["id"] == all["current"],
                efforts: efforts.clone(),
                default_effort: all["default_effort"].as_str().map(str::to_owned),
            })
        };
        all["models"].as_array()?.iter().map(one).collect()
    };
    stdout.lines().find_map(read)
}
pub async fn models(app: &Inner, config: &AgentConfig) -> Result<Vec<AgentModel>, String> {
    let key = format!("{}\0{}\0{}", config.id, config.command.as_deref().unwrap_or_default(), config.config_dir);
    if let Some(known) = MODELS.get(&key, MODELS_FOR) {
        return Ok(known);
    }
    let out = ask(app, config, |_| {}, &["--list-models"], |p| p.limit(LIMIT)).await?;
    if out.code == i32::from(SIGNED_OUT) {
        return Err(sign_in(config.command.as_deref()));
    }
    if !out.ok() {
        return Err(why(&out, "acp-run --list-models"));
    }
    let all = listed(&out.stdout).ok_or("the agent's models didn't read")?;
    MODELS.keep(&key, &all);
    Ok(all)
}

// Limits, which only Antigravity tells.

const TOKENS: [&str; 2] = ["antigravity-acp/antigravity-oauth-token", "antigravity-cli/antigravity-oauth-token"];

/// The home that `agy usage` is asked in: it knows no other folder of a login's, so one of its own is made for that.
fn usage_home(app: &Inner, config: &AgentConfig, dir: &str) -> std::io::Result<Option<String>> {
    let home = &app.config.home;
    let folder = expand(&some(&config.config_dir).unwrap_or_else(|| "~/.gemini".into()), home);
    let folder = folder.trim_end_matches('/');
    if folder == format!("{home}/.gemini") {
        return Ok(None);
    }
    if let Some(token) = TOKENS.iter().map(|t| format!("{folder}/{t}")).find(|t| std::path::Path::new(t).exists()) {
        std::fs::create_dir_all(format!("{dir}/.gemini/antigravity-cli"))?;
        std::fs::copy(token, format!("{dir}/.gemini/{}", TOKENS[1]))?;
        return Ok(Some(dir.to_owned()));
    }
    // A Mac keeps it in its keychain, which is by the user and not by a folder.
    Ok((!cfg!(target_os = "macos")).then(|| dir.to_owned()))
}
fn limits_of(stdout: &str) -> Option<Vec<UsageLimit>> {
    let said: Value = json::from_str(stdout.trim()).ok()?;
    let groups = said["command"]["data"]["groups"].as_array().filter(|_| said["status"] == "SUCCESS")?;
    let kind = Regex::new(r"(?i)\s+models$").expect("a pattern");
    let mut out = vec![];
    for g in groups {
        let group = some(&kind.replace(text_of(g, "name"), "")).unwrap_or_else(|| "Antigravity".into());
        let mut buckets: Vec<&Value> = list(&g["buckets"]).iter().collect();
        buckets.sort_by_key(|b| b["window"] != "5h");
        for b in buckets {
            let (Some(id), Some(left)) = (b["id"].as_str(), b["remaining_fraction"].as_f64()) else { continue };
            let window = match b["window"].as_str() {
                Some("5h") => "5-hour",
                Some("weekly") => "Weekly",
                _ => b["name"].as_str().unwrap_or(id),
            };
            let resets_at = b["reset_time"].as_str().filter(|t| time::parse(t).is_some_and(|ms| ms > 0)).and_then(time::normal);
            let percent = ((1.0 - left).clamp(0.0, 1.0) * 1000.0).round() / 10.0;
            out.push(UsageLimit { id: id.into(), label: format!("{group} · {window}"), group: Some(group.clone()), percent, resets_at });
        }
    }
    (!out.is_empty()).then_some(out)
}
pub async fn used(app: &Inner, config: &AgentConfig) -> Result<(Option<String>, Vec<UsageLimit>), String> {
    if !is_antigravity(config) {
        return Err("Only Antigravity's limits can be read".into());
    }
    let dir = Folder::new(app)?;
    let home = usage_home(app, config, &dir.0).map_err(|e| e.to_string())?.map(|home| ("HOME".to_owned(), Some(home)));
    let call = proc(&command_line(config.command.as_deref()).0).args(["usage", "--json"]).cwd(&dir.0).stdin("").limit(LIMIT);
    let env = app.config.agent_env().into_iter().chain(home).chain([("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), Some("true".to_owned()))]);
    let out = call.envs(env).run().await?;
    if out.ok() {
        return Ok((None, limits_of(&out.stdout).ok_or("Antigravity's limits didn't read")?));
    }
    Err(if out.stderr.to_lowercase().contains("please sign in") {
        sign_in(config.command.as_deref())
    } else if out.stderr.contains("unexpected argument \"usage\"") {
        "Update Antigravity to 1.5.22 or later to see its limits".into()
    } else {
        why(&out, "agy usage")
    })
}

// Titles.

#[derive(Debug, Default)]
struct Turn {
    text: String,
    done: bool,
    error: Option<String>,
    spent: Option<Spent>,
}
/// Reads what `acp-run` said of one turn.
fn turn_of(stdout: &str) -> Turn {
    let (mut turn, mut model) = (Turn::default(), "acp".to_owned());
    for line in stdout.lines().filter_map(|l| json::from_str::<Value>(l).ok()) {
        let p = &line["params"];
        match text_of(&line, "method") {
            "huntaway/model" => model = p["model"].as_str().and_then(some).unwrap_or(model),
            "thread/tokenUsage/updated" => turn.spent = Some(Spent::total(Agent::Acp, &model, &p["tokenUsage"])),
            "item/completed" if p["item"]["type"] == "agentMessage" => turn.text = some(text_of(&p["item"], "text")).unwrap_or(turn.text),
            "turn/completed" => {
                turn.done = true;
                let failed = p["turn"]["status"] != "completed";
                turn.error = failed.then(|| p["turn"]["error"]["message"].as_str().unwrap_or("acp title turn failed").to_owned());
            }
            _ => {}
        }
    }
    turn
}
/// What a light model of the agent's answers, and what that used.
pub async fn title(app: &Inner, config: &AgentConfig, system: &str, input: &str) -> (Result<String, String>, Option<Spent>) {
    let spec = |spec: &mut Value| (spec["cheap_model"], spec["system_prompt"]) = (json!(true), json!(system));
    let out = match ask(app, config, spec, &[], |p| p.stdin(input).limit(TITLE_LIMIT)).await {
        Ok(out) => out,
        Err(why) => return (Err(why), None),
    };
    let turn = turn_of(&out.stdout);
    let reply = if out.code == i32::from(SIGNED_OUT) {
        Err(sign_in(config.command.as_deref()))
    } else if let Some(error) = turn.error {
        Err(error)
    } else if !out.ok() {
        Err(why(&out, "acp-run"))
    } else if turn.done {
        Ok(turn.text)
    } else {
        Err("acp-run exited before writing a title".into())
    };
    (reply, turn.spent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_limits_and_turns_are_read() {
        let listing = r#"{"models":[{"id":"g-pro","name":"Pro","description":"The smartest"},{"id":"g-flash","name":"Flash","description":null}],"current":"g-flash","efforts":["low","high"],"default_effort":"high"}"#;
        let all = listed(&format!("noise\n{listing}\n")).unwrap();
        assert_eq!(all.iter().map(|m| (m.id.as_str(), m.is_default)).collect::<Vec<_>>(), [("g-pro", false), ("g-flash", true)]);
        assert_eq!((all[1].description.clone(), all[0].efforts.len(), all[0].default_effort.as_deref()), (None, 2, Some("high")));
        assert!(listed(r#"{"models":"no"}"#).is_none() && listed("").is_none());

        let bucket = |id: &str, window: &str, left: f64, reset: &str| json!({"id": id, "window": window, "remaining_fraction": left, "reset_time": reset});
        let (weekly, hours) = (bucket("w", "weekly", 0.986, "2026-12-14T03:03:12Z"), bucket("h", "5h", 1.0, "1970-01-01T00:00:00Z"));
        let said = json!({"status": "SUCCESS", "command": {"data": {"groups": [{"name": "Gemini Models", "buckets": [weekly, hours]}]}}});
        let limits = limits_of(&said.to_string()).unwrap();
        let seen: Vec<_> = limits.iter().map(|l| (l.label.as_str(), l.percent, l.resets_at.is_some())).collect();
        assert_eq!(seen, [("Gemini · 5-hour", 0.0, false), ("Gemini · Weekly", 1.4, true)]);
        assert!(limits_of(r#"{"status":"ERROR"}"#).is_none() && limits_of("nope").is_none());

        let turn = turn_of(concat!(
            r#"{"method":"huntaway/model","params":{"model":"g-flash"}}"#,
            "\nnoise\n",
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Fix login flow"}}}"#,
            "\n",
            r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":120,"cachedInputTokens":20,"outputTokens":10}}}}"#,
            "\n",
            r#"{"method":"turn/completed","params":{"turn":{"status":"completed"}}}"#,
        ));
        let spent = turn.spent.unwrap().models["g-flash"];
        assert_eq!((turn.text.as_str(), turn.done, turn.error), ("Fix login flow", true, None));
        assert_eq!((spent.input, spent.cache_read, spent.output), (100, 20, 10));
        let failed = turn_of(r#"{"method":"turn/completed","params":{"turn":{"status":"failed","error":{"message":"quota exceeded"}}}}"#);
        assert_eq!(failed.error.as_deref(), Some("quota exceeded"));
    }
}
