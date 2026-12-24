//! GitHub's tools, run as the account the run was given.

use serde_json::Value;

use crate::app::App;
use crate::github::accounts::Account;
use crate::github::gh::{self, Place};
use crate::mcp::{Caller, Told, Tool, no, text_content};
use crate::merge::gate;

pub async fn run(app: &App, tool: &Tool, args: &Value, caller: &Caller) -> Told<Value> {
    let (run, task) = caller.local(&tool.name)?;
    let given = app.run_dir(&run.id).mcp_run().unwrap_or_default();
    let account = match &given.github_account {
        Some(name) => Some(Account::parse(name).ok_or_else(|| no(format!("the GitHub account {name} isn't one gh can use")))?),
        None => None,
    };
    let place = Place { cwd: Some(given.cwd.as_str()).filter(|d| !d.is_empty()), account: account.as_ref() };
    let blocked = async || match app.read(|t| gate::blocked(t, &task.id)) {
        Ok(why) => why.map(str::to_owned),
        Err(e) => Some(e.text()),
    };
    let (text, failed) = gh::tool(app, &tool.name, args, place, blocked).await.map_err(no)?;
    let mut said = text_content(text, failed);
    said["isError"] = failed.into();
    Ok(said)
}
