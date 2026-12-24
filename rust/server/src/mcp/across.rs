//! Calls of the board's tools across hosts: run here, on a host linked to this one, or handed up to the hub this one is
//! linked to. A list is asked for everywhere and joined; anything else is run where it is found.

use serde_json::{Value, json};

use super::{Caller, Told, ToolError, missing, no};
use crate::app::App;
use crate::contract::types::{RemoteToolCall, ToolOutcome};
use crate::hosts::{self, Other};
use crate::platform::text::uuid;

/// Whether a call is about every board there is.
fn fans_out(tool: &str, args: &Value) -> bool {
    tool == "list_projects" || tool == "list_pens" || (tool == "list_tasks" && (args["project_id"] == "all" || args["profile"] == "all"))
}
fn named<'a>(others: &'a [Other], name: &str) -> Option<&'a Other> {
    others.iter().find(|o| o.id == name || o.name.eq_ignore_ascii_case(name))
}
/// What to say of the hubs that didn't take the call.
fn off_note(here: &str, off: &[(String, Option<String>)]) -> String {
    let one = |(hub, why): &(String, Option<String>)| {
        why.clone().unwrap_or_else(|| {
            format!(
                "{hub} doesn't let this host's agents use its board; the user can switch on \"Let this host's agents use this board\" for {here} in Settings → Hosts there"
            )
        })
    };
    if off.is_empty() { String::new() } else { format!(" ({})", off.iter().map(one).collect::<Vec<_>>().join("; ")) }
}
fn answered(outcome: ToolOutcome) -> Told<Value> {
    match outcome {
        ToolOutcome::Ok { value } => Ok(value),
        ToolOutcome::Err { message, not_found } => Err(ToolError { message, not_found }),
        ToolOutcome::Off { why } => Err(no(why.unwrap_or_else(|| "not taken".into()))),
    }
}

/// Runs a call where it belongs. `from` is the host it came up from, which it isn't handed back to; `by_id` says that a
/// hub should know it by this call's own id, so that it runs it once.
pub async fn run(
    app: &App,
    caller: &Caller,
    tool: &str,
    args: Value,
    from: Option<&str>,
    by_id: bool,
    local: impl AsyncFnOnce(Value) -> Told<Value>,
) -> Told<Value> {
    let here = &app.identity.host_name;
    let links = hosts::links(app);
    let hubs = if from.is_none() { hosts::hubs(app) } else { vec![] };
    let remote = |args: Value, call_id: Option<String>| RemoteToolCall {
        profile: caller.profile.clone(),
        tool: tool.into(),
        args,
        call_id,
        hops: Some(caller.hops),
        unlimited_hops: caller.unlimited_hops.then_some(true),
    };
    let down = async |link: &Other| {
        let mut args = args.clone();
        args.as_object_mut().map(|a| a.remove("host"));
        hosts::call_tool(app, link, remote(args, None)).await
    };
    let up_id = if by_id { caller.call.clone() } else { uuid() };
    let up = async |hub: &Other| hosts::call_tool(app, hub, remote(args.clone(), Some(up_id.clone()))).await;

    let host = args["host"].as_str().filter(|h| !h.is_empty());
    if let Some(h) = host {
        if h == app.identity.host_id || h.eq_ignore_ascii_case(here) {
            return local(args.clone()).await;
        }
        if let Some(link) = named(&links, h) {
            if Some(link.id.as_str()) == from {
                return Err(no(format!(
                    "{h} is the host this call came up from ({}), and {here} doesn't pass calls back down: leave out host to use that host's own board",
                    link.name
                )));
            }
            return answered(down(link).await);
        }
        let unknown = format!("no linked host named {h}");
        let Some(hub) = named(&hubs, h).or(hubs.first()) else { return Err(no(unknown)) };
        return match up(hub).await {
            ToolOutcome::Off { why } => Err(no(format!("{unknown}{}", off_note(here, &[(hub.name.clone(), why)])))),
            other => answered(other),
        };
    }

    let mine = local(args.clone()).await;
    let below = links.iter().filter(|l| Some(l.id.as_str()) != from);
    if fans_out(tool, &args) {
        let mut nowhere = None;
        let mut all: Vec<Value> = match mine {
            Ok(Value::Array(list)) => list,
            Ok(_) => vec![],
            Err(e) if e.not_found => {
                nowhere = Some(e.message);
                vec![]
            }
            Err(e) => return Err(e),
        };
        for link in below {
            if let ToolOutcome::Ok { value: Value::Array(list) } = down(link).await {
                all.extend(list);
                nowhere = None;
            }
        }
        for hub in &hubs {
            if let ToolOutcome::Ok { value: Value::Array(list) } = up(hub).await {
                let seen: Vec<Value> = all.iter().map(|x| x["id"].clone()).filter(Value::is_string).collect();
                all.extend(list.into_iter().filter(|x| !seen.contains(&x["id"])));
                nowhere = None;
            }
        }
        return match nowhere.filter(|_| all.is_empty()) {
            Some(what) => Err(missing(format!("not found: {what}"))),
            None => Ok(json!(all)),
        };
    }

    let what = match mine {
        Err(e) if e.not_found => e.message,
        done => return done,
    };
    let (mut refused, mut off) = (None, vec![]);
    for link in below {
        match down(link).await {
            ToolOutcome::Ok { value } => return Ok(value),
            ToolOutcome::Err { message, not_found: false } => drop(refused.get_or_insert(message)),
            _ => {}
        }
    }
    for hub in &hubs {
        match up(hub).await {
            ToolOutcome::Ok { value } => return Ok(value),
            ToolOutcome::Off { why } => off.push((hub.name.clone(), why)),
            ToolOutcome::Err { message, not_found: false } => drop(refused.get_or_insert(message)),
            ToolOutcome::Err { .. } => {}
        }
    }
    Err(refused.map_or_else(|| missing(format!("not found: {what}{}", off_note(here, &off))), no))
}
