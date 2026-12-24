//! What the `spaces` server's tools do.

use serde_json::{Value, json};

use super::fill::{Tab, masked, origin_of};
use super::spacesd::{self, HIDDEN_TOOLS};
use super::teleport::sites::{Held, approved, best, checked, question};
use super::{sign_ins, teleport};
use crate::agents::access::{SPACES_SERVER, tool_of};
use crate::app::App;
use crate::contract::types::{BringSignIns, Space, SpaceState, Task};
use crate::desktop::cua;
use crate::desktop::tools::may_act;
use crate::error::{Error, Res};
use crate::mcp::{Caller, Told, text_content};
use crate::permissions::{Asker, ask_rule};
use crate::settings::host;

/// Why nothing was done, for the agent.
struct No(String);
impl From<String> for No {
    fn from(why: String) -> Self {
        Self(why)
    }
}
impl From<&str> for No {
    fn from(why: &str) -> Self {
        Self(why.into())
    }
}
type Answer = Result<Value, No>;

fn text(said: impl Into<String>) -> Answer {
    Ok(text_content(said, false))
}
fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}
fn shown(s: &Space) -> Value {
    json!({"id": s.id, "name": s.name, "state": s.state, "detail": s.detail, "created_at": s.created_at})
}
fn told(s: &Space, did: &str) -> Answer {
    if s.state == SpaceState::Running {
        return text(format!("{did} {} ({}).\n\n{}", s.name, s.id, pretty(&shown(s))));
    }
    let detail = s.detail.iter().map(|d| format!(": {d}")).collect::<String>();
    let said = format!("{} ({}) is {}{detail}.\n\n{}", s.name, s.id, s.state, pretty(&shown(s)));
    if s.state == SpaceState::Failed { Err(No(said)) } else { text(said) }
}
/// The end of an output, which is where what went wrong is.
fn end_of(s: &str) -> String {
    const MOST: usize = 30_000;
    let left = s.chars().count().saturating_sub(MOST);
    if left == 0 { s.to_owned() } else { format!("[… {left} characters left out …]\n{}", s.chars().skip(left).collect::<String>()) }
}

struct Use<'a> {
    app: &'a App,
    caller: &'a Caller,
    task: &'a Task,
    asker: Asker,
}
impl Use<'_> {
    fn why(&self, e: &Error) -> No {
        let host = &self.app.identity.host_name;
        No(match e {
            Error::NotFound { what, id } if what == "space" => format!("There's no Space {id} on {host}: list_spaces shows them."),
            Error::NotFound { what, id } => format!("No {what} {id}."),
            Error::Invalid { reason, .. } | Error::Unavailable { reason, .. } => reason.clone(),
            e => e.text(),
        })
    }
    fn of<T>(&self, r: Res<T>) -> Result<T, No> {
        r.map_err(|e| self.why(&e))
    }
    async fn find(&self, asked: &str) -> Result<Space, No> {
        self.of(super::find(self.app, asked).await)
    }
    async fn settled(&self, id: &str, did: &str) -> Answer {
        told(&self.of(super::settled(self.app, id).await)?, did)
    }
    /// Asks the user, whatever the mode: what they allowed, as they left it, or why they didn't.
    async fn ask(&self, tool: &str, input: &Value) -> Result<Value, String> {
        let said = ask_rule(self.app, &self.asker, &tool_of(SPACES_SERVER, tool), input, None).await.map_err(|e| e.text())?;
        if said["behavior"] == "allow" {
            return Ok(said.get("updatedInput").unwrap_or(input).clone());
        }
        Err(said["message"].as_str().unwrap_or("The user didn't allow it.").to_owned())
    }

    async fn create(&self, name: &str, reuse: bool) -> Answer {
        if reuse {
            match super::find(self.app, name).await {
                Ok(s) => {
                    let is_down = matches!(s.state, SpaceState::Stopped | SpaceState::Failed);
                    match if is_down { super::start(self.app, &s.id).await.map(drop) } else { Ok(()) } {
                        Ok(()) => return self.settled(&s.id, "Using the Space").await,
                        // It failed before it had a container, so there is nothing to start.
                        Err(Error::NotFound { .. }) => self.of(super::remove(self.app, &s.id).await)?,
                        Err(e) => return Err(self.why(&e)),
                    }
                }
                Err(Error::NotFound { .. }) => {}
                Err(e) => return Err(self.why(&e)),
            }
        }
        let asked = crate::contract::types::NewSpace { name: name.into(), ..Default::default() };
        let made = self.of(super::create(self.app, asked).await)?;
        self.settled(&made.id, "Made the Space").await
    }
    async fn delete(&self, asked: &str) -> Answer {
        let s = self.find(asked).await?;
        self.ask("delete_space", &json!({"space": s.id, "name": s.name})).await.map_err(|why| format!("{} wasn't deleted: {why}", s.name))?;
        self.of(super::remove(self.app, &s.id).await)?;
        text(format!("Deleted the Space {} ({}).", s.name, s.id))
    }
    async fn bash(&self, asked: &str, command: &str, timeout: i64) -> Answer {
        let s = self.find(asked).await?;
        let r = self.of(super::bash(self.app, &s.id, command, timeout).await)?;
        let mut out = format!("exit code {}{}", r.code, if r.code == 124 { " (timed out)" } else { "" });
        for (name, said) in [("stdout", &r.stdout), ("stderr", &r.stderr)] {
            if !said.is_empty() {
                out.push_str(&format!("\n\n{name}:\n{}", end_of(said)));
            }
        }
        if r.ok() { text(out) } else { Err(No(out)) }
    }

    async fn driver(&self, s: &Space, method: &str, params: &Value) -> Result<Value, No> {
        Ok(self.of(super::driver(self.app, &s.id, &self.task.id, method, params).await)??)
    }
    async fn tools(&self, s: &Space) -> Result<Vec<Value>, No> {
        Ok(spacesd::tools_in(&self.driver(s, "tools/list", &json!({})).await?))
    }
    async fn list_tools(&self, asked: &str, tool: Option<&str>) -> Answer {
        let s = self.find(asked).await?;
        let all = self.tools(&s).await?;
        let Some(tool) = tool else {
            return text(format!("Cua Driver's tools in {}:\n{}", s.name, spacesd::summary(&all)));
        };
        match all.iter().find(|t| t["name"] == tool) {
            Some(one) => text(spacesd::detail(one)),
            None => Err(format!("{}'s Cua Driver has no tool {tool}: space_list_tools lists them.", s.name).into()),
        }
    }
    async fn call_tool(&self, asked: &str, tool: &str, args: &Value) -> Answer {
        let s = self.find(asked).await?;
        if HIDDEN_TOOLS.contains(&tool) {
            return Err(format!("{tool} isn't one of the desktop's tools: use the spaces server's own.").into());
        }
        if let Err(why) = self.may_act(tool)
            && !self.tools(&s).await?.iter().any(|t| t["name"] == tool && spacesd::only_looks(t))
        {
            return Err(why);
        }
        let args = if args.is_null() { &json!({}) } else { args };
        let said = self.driver(&s, "tools/call", &json!({"name": tool, "arguments": args})).await?;
        if said["content"].is_array() || said["structuredContent"].is_object() {
            Ok(cua::for_agent(&said))
        } else {
            Err("Cua Driver's answer didn't parse.".into())
        }
    }
    fn may_act(&self, tool: &str) -> Result<(), No> {
        Ok(may_act(self.caller, self.task, tool, "Spaces")?)
    }
    async fn view(&self, asked: &str) -> Answer {
        let s = self.find(asked).await?;
        let v = self.of(super::view(self.app, &s.id, self.may_act("space_view").is_ok()).await)?;
        let url = self.of(self.app.read(|t| host::get(t)))?.public_url.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty());
        let board = url.unwrap_or_else(|| format!("http://127.0.0.1:{}", self.app.port()));
        let link = format!("{}{}{}", board.trim_end_matches('/'), v.relay_path, v.fragment);
        text(format!("{link}\n\nThe link opens {}'s desktop until {}.", s.name, v.expires_at))
    }

    async fn sign_in(&self, args: &Value) -> Answer {
        let given = |name: &str| args[name].as_str();
        let s = self.find(given("space").unwrap_or_default()).await?;
        let url = given("url").unwrap_or_default();
        let site = origin_of(url).ok_or_else(|| format!("{url} isn't a website's address: give the sign-in page's http:// or https:// URL."))?;
        let saved = self.of(self.app.read(|t| sign_ins::for_site(t, &self.task.profile_id, &site)))?;
        if saved.is_empty() {
            return Err(format!("The user has no sign-in saved for {site}. Ask them to add one (Settings → Profiles → Site sign-ins), then call space_sign_in again; never ask them for the password itself.").into());
        }
        let line = |x: &crate::contract::types::SignIn| {
            let label = x.label.iter().map(|l| format!(" ({l})")).collect::<String>();
            format!("- {}: {}{label}", x.id, masked(&x.username))
        };
        let listed = saved.iter().map(line).collect::<Vec<_>>().join("\n");
        let named: Vec<_> = saved.iter().filter(|x| given("sign_in").is_none_or(|id| id == x.id)).collect();
        let one = match named[..] {
            [one] => one,
            [] => return Err(format!("There's no sign-in {} for {site}. The saved ones:\n{listed}", given("sign_in").unwrap_or_default()).into()),
            _ => return Err(format!("The user has several sign-ins for {site}: name one with sign_in.\n{listed}").into()),
        };
        let asks = json!({"space": s.name, "site": site, "username": masked(&one.username), "sign_in": one.label.as_ref().unwrap_or(&one.id)});
        self.ask("space_sign_in", &asks).await.map_err(|why| format!("Not signed in to {site}: {why}"))?;

        let own = |name: &str| given(name).map(str::to_owned);
        let tab = Tab { session: own("session"), target: own("target_id"), tab: own("tab_id") };
        let done = self.of(sign_ins::sign_in(self.app, &s.id, &self.task.id, &one.id, Some(url), tab).await)?;
        let next = if done.submitted {
            "Check the page shows the signed-in state (get_browser_state with this session, target_id and tab_id); a code the site asks for next is the user's to enter in the Space's viewer (space_view)."
        } else {
            "No submit button was found: the fields are filled, so submit the form yourself (press Enter in the password field)."
        };
        let leaked = if done.password_in_address {
            "\n\nThe site sent the form by GET, which put the password in the tab's address: the tab was taken to the same page without it. Tell the user: the site may keep it in its logs."
        } else {
            ""
        };
        text(format!("Signed in to {site} as {} in {}.\n\n{}\n\n{next}{leaked}", done.username_hint, s.name, pretty(&json!(done))))
    }

    async fn request_sign_ins(&self, args: &Value) -> Answer {
        let s = self.find(args["space"].as_str().unwrap_or_default()).await?;
        if s.state != SpaceState::Running {
            return Err(format!("{} isn't running: start it with start_space first.", s.name).into());
        }
        let (wanted, others) = checked(args["sites"].as_array().into_iter().flatten().filter_map(Value::as_str));
        if wanted.is_empty() {
            let not = if others.is_empty() { String::new() } else { format!(" (not: {})", others.join(", ")) };
            return Err(format!("Give sites as registrable domains, like github.com or bbc.co.uk{not}.").into());
        }
        let mut all = vec![];
        for source in self.of(teleport::sources(self.app).await)? {
            for p in source.profiles {
                if let Ok(found) = teleport::sites(self.app, &source.key, &p.id).await {
                    let (browser, browser_label) = (source.key.clone(), source.label.clone());
                    all.push(Held { browser, browser_label, profile: p.id, profile_label: p.label, sites: found.sites });
                }
            }
        }
        let host = &self.app.identity.host_name;
        let from = best(all, &wanted).ok_or_else(|| format!("No browser profile on {host} holds sign-ins for {}.", wanted.join(", ")))?;
        let asks = question(&s, &from, &wanted);
        let input = self.ask("space_request_sign_ins", &asks).await.map_err(|why| format!("No sign-ins were brought into {}: {why}", s.name))?;
        let chosen = approved(&input, &asks);
        if chosen.is_empty() {
            return Err(format!("The user left no sites ticked, so nothing was brought into {}.", s.name).into());
        }
        let bring = BringSignIns { id: s.id, browser: from.browser, profile: from.profile, sites: chosen.clone(), wipe_after: None };
        let done = self.of(teleport::bring(self.app, bring).await)?;
        let left: Vec<String> = wanted.into_iter().filter(|w| !chosen.contains(w)).collect();
        let mut out = vec![format!("Brought sign-ins for {} into {} from {} ({}).", chosen.join(", "), s.name, from.browser_label, from.profile_label)];
        if !left.is_empty() {
            out.push(format!("Not brought: {}.", left.join(", ")));
        }
        if !others.is_empty() {
            out.push(format!("Not sites (a subdomain, or a public suffix such as com), so not offered: {}.", others.join(", ")));
        }
        if !done.skipped.is_empty() {
            out.push(format!("Skipped: {}.", done.skipped.join("; ")));
        }
        out.push("The Space's browser starts out signed in to those sites the next time it opens.".into());
        text(out.join("\n"))
    }
}

async fn answer(u: &Use<'_>, tool: &str, args: &Value) -> Answer {
    if !u.of(super::tools_enabled(u.app))? {
        let host = &u.app.identity.host_name;
        return Err(format!("Spaces have been turned off for agents on {host}. Don't try to work around it: tell the user if the task needs them.").into());
    }
    let given = |name: &str| args[name].as_str().unwrap_or_default();
    let space = given("space");
    match tool {
        "list_spaces" => return text(pretty(&u.of(super::status(u.app).await)?.spaces.iter().map(shown).collect())),
        "space_list_tools" => return u.list_tools(space, args["tool"].as_str()).await,
        "space_call_tool" => return u.call_tool(space, given("tool"), &args["args"]).await,
        "space_view" => return u.view(space).await,
        _ => u.may_act(tool)?,
    }
    match tool {
        "create_space" => u.create(given("name"), args["reuse"] != false).await,
        "start_space" => {
            let s = u.find(space).await?;
            u.of(super::start(u.app, &s.id).await)?;
            u.settled(&s.id, "Started the Space").await
        }
        "stop_space" => {
            let s = u.find(space).await?;
            told(&u.of(super::stop(u.app, &s.id).await)?, "Stopped the Space")
        }
        "delete_space" => u.delete(space).await,
        "space_bash" => u.bash(space, given("command"), args["timeout"].as_i64().unwrap_or(120)).await,
        "space_sign_in" => u.sign_in(args).await,
        "space_request_sign_ins" => u.request_sign_ins(args).await,
        _ => Err(format!("{tool} can't be used on this host yet").into()),
    }
}

pub async fn run(app: &App, tool: &str, args: &Value, caller: &Caller) -> Told<Value> {
    let (run, task) = caller.local(tool)?;
    let asker = Asker { run: run.clone(), call: caller.call.clone(), control: None };
    let u = Use { app, caller, task, asker };
    Ok(answer(&u, tool, args).await.unwrap_or_else(|No(why)| text_content(why, true)))
}
