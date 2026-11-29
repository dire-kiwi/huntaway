//! The `spaces` server's tools (apps/server/src/spaces/SpacesTools.ts, tools.ts; HE-37): this host's Spaces for its
//! agents, as Cua Spaces' MCP tools give them. What the server adds to [`Spaces`]:
//!
//! - It is served while the host's page has it on and Docker answers ([`Spaces::tools_available`], asked at each
//!   launch). Turned off since the run started, every call refuses.
//! - A Space is named by id or name ([`Spaces::find`]).
//! - Reviewers and threads in plan mode only look: `list_spaces`, `space_list_tools`, `space_view` (a link that only
//!   watches) and the driver's tools that say they only look. Checked per call.
//! - `delete_space` asks the user first, whatever the thread's mode (`ask_rule` with no rule), and so do
//!   `space_sign_in` (HE-48) and `space_request_sign_ins` (HE-49), whose card lets the user trim the sites.
//! - `space_bash`'s output is capped; the driver's results reach the agent as `desktop`'s do (`for_agent`).
//!
//! The definitions are the TypeScript's (huntaway-prompts' `tools.json`); [`register`] puts these handlers in the
//! stubs' places.

use std::sync::Arc;

use huntaway_mcp::hooks::McpHooks;
use huntaway_mcp::js;
use huntaway_mcp::servers::{McpServers, RegisteredTool, ToolDef};
use huntaway_mcp::tool::{Caller, ToolError, own_thread};
use huntaway_protocol::contracts::{BringSignIns, Space, SpaceState};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::json::TaskKind;
use huntaway_store::rows::task::TaskRow;
use serde_json::{Map, Value, json};

use super::driver_mcp::{
    DriverAnswer, DriverTool, driver_tools, hidden, read_only, tool_detail, tools_summary,
};
use super::fill::{mask_username, origin_of};
use super::service::Spaces;
use super::sign_ins::{SignInTab, SignIns};
use super::teleport::{
    Candidate, CheckedSites, Fail, REQUEST_TOOL, Teleport, approved_sites, ask_input, check_sites,
    pick_profile,
};
use crate::desktop::cua::{CuaResult, for_agent, text};

pub const SPACES_SERVER: &str = "spaces";

/// What is kept of each of a command's streams, from its end.
pub const OUTPUT_MAX: usize = 30_000;

/// The tools, in `tools/list`'s order.
pub const SPACES_TOOLS: [&str; 11] = [
    "list_spaces",
    "create_space",
    "start_space",
    "stop_space",
    "delete_space",
    "space_bash",
    "space_list_tools",
    "space_call_tool",
    "space_view",
    "space_sign_in",
    "space_request_sign_ins",
];

/// The end of a stream's text, saying how much was left out (in UTF-16 units, as JavaScript counts).
pub fn tail(s: &str, max: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() <= max {
        return s.to_owned();
    }
    format!(
        "[… {} characters left out …]\n{}",
        units.len() - max,
        String::from_utf16_lossy(&units[units.len() - max..])
    )
}

/// A Space as the agent is told of it.
fn shown(s: &Space) -> Value {
    json!({"id": s.id, "name": s.name, "state": s.state, "detail": s.detail, "created_at": s.created_at})
}

fn state_word(s: SpaceState) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A Space's state, with what to do about one that didn't come up.
fn told(s: &Space, verb: &str) -> Value {
    if s.state == SpaceState::Running {
        return text(
            &format!("{verb} {} ({}).\n\n{}", s.name, s.id, js::pretty(&shown(s))),
            false,
        );
    }
    text(
        &format!(
            "{} ({}) is {}{}.\n\n{}",
            s.name,
            s.id,
            state_word(s.state),
            s.detail
                .as_ref()
                .map_or(String::new(), |d| format!(": {d}")),
            js::pretty(&shown(s))
        ),
        s.state == SpaceState::Failed,
    )
}

/// The driver's answer, or its failure as an error result.
fn driven(a: DriverAnswer) -> Value {
    match a {
        DriverAnswer::Error(e) => text(&e, true),
        DriverAnswer::Result(r) => match CuaResult::decode(&r) {
            None => text("Cua Driver's answer didn't parse.", true),
            Some(r) => for_agent(&r),
        },
    }
}

/// Why the caller may only look: a reviewer, or a thread in plan mode.
fn only_looks(task: &TaskRow, mode: &str, tool: &str) -> Option<String> {
    if task.kind == TaskKind::Review {
        return Some(format!(
            "{tool} isn't available to reviewers: they can only look at Spaces."
        ));
    }
    (mode == "plan").then(|| format!(
        "{tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only look at Spaces."
    ))
}

fn str_arg<'a>(a: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    a.get(key).and_then(Value::as_str)
}

/// What the tools are made of.
pub struct SpacesTools {
    pub spaces: Arc<Spaces>,
    pub sign_ins: Arc<SignIns>,
    /// HE-49: the host's browsers' sign-ins, for `space_request_sign_ins`.
    pub teleport: Arc<Teleport>,
    pub hooks: Arc<dyn McpHooks>,
    pub host_name: String,
    /// The board's address as a link names it: `public_url`, else this server on 127.0.0.1.
    pub board_url: Arc<dyn Fn() -> String + Send + Sync>,
}

impl SpacesTools {
    fn off(&self) -> String {
        format!(
            "Spaces have been turned off for agents on {}. Don't try to work around it: tell the user if the task needs them.",
            self.host_name
        )
    }

    /// A Space's failure as the agent is told it.
    fn said(&self, e: RpcError) -> Value {
        match e {
            RpcError::NotFound { what, id } if what == "space" => text(
                &format!(
                    "There's no Space {id} on {}: list_spaces shows them.",
                    self.host_name
                ),
                true,
            ),
            RpcError::NotFound { what, id } => text(&format!("No {what} {id}."), true),
            RpcError::Invalid { reason, .. } | RpcError::Unavailable { reason, .. } => {
                text(&reason, true)
            }
            other => text(&format!("{other:?}"), true),
        }
    }

    async fn tools_of(
        &self,
        id: &str,
        task: &TaskRow,
    ) -> Result<Result<Vec<DriverTool>, String>, RpcError> {
        Ok(
            match self
                .spaces
                .driver(id, &task.id, "tools/list", &json!({}))
                .await?
            {
                DriverAnswer::Error(e) => Err(e),
                DriverAnswer::Result(r) => Ok(driver_tools(&r)),
            },
        )
    }

    async fn create(&self, name: &str, reuse: bool) -> Result<Value, RpcError> {
        if reuse {
            // None of that name is the one case that makes one; a name several Spaces share is refused with their ids.
            let found = match self.spaces.find(name).await {
                Ok(s) => Some(s),
                Err(RpcError::NotFound { .. }) => None,
                Err(e) => return Err(e),
            };
            if let Some(s) = found {
                // One that failed before it had a container has nothing to start: it's dropped and made again.
                let kept = if s.state == SpaceState::Stopped || s.state == SpaceState::Failed {
                    match self.spaces.start(&s.id).await {
                        Ok(_) => true,
                        Err(RpcError::NotFound { .. }) => {
                            self.spaces.remove(&s.id).await?;
                            false
                        }
                        Err(e) => return Err(e),
                    }
                } else {
                    true
                };
                if kept {
                    return Ok(told(&self.spaces.settled(&s.id).await?, "Using the Space"));
                }
            }
        }
        let made = self
            .spaces
            .create(huntaway_protocol::contracts::NewSpace {
                name: name.to_owned(),
                claude_config_id: None,
                codex_config_id: None,
                direct: None,
            })
            .await?;
        Ok(told(
            &self.spaces.settled(&made.id).await?,
            "Made the Space",
        ))
    }

    async fn remove(&self, caller: &Caller, reference: &str) -> Result<Value, RpcError> {
        let s = self.spaces.find(reference).await?;
        let input = json!({"space": s.id, "name": s.name});
        if let Err(e) = self
            .hooks
            .ask_rule(caller, "mcp__spaces__delete_space", &input, None)
            .await
        {
            return Ok(text(
                &format!("{} wasn't deleted: {}", s.name, e.message),
                true,
            ));
        }
        self.spaces.remove(&s.id).await?;
        Ok(text(
            &format!("Deleted the Space {} ({}).", s.name, s.id),
            false,
        ))
    }

    async fn bash(
        &self,
        reference: &str,
        command: &str,
        timeout: Option<f64>,
    ) -> Result<Value, RpcError> {
        let s = self.spaces.find(reference).await?;
        let r = self
            .spaces
            .bash(&s.id, command, timeout.unwrap_or(120.0))
            .await?;
        let mut out = vec![format!(
            "exit code {}{}",
            r.code,
            if r.code == 124 { " (timed out)" } else { "" }
        )];
        if !r.stdout.is_empty() {
            out.push(format!("stdout:\n{}", tail(&r.stdout, OUTPUT_MAX)));
        }
        if !r.stderr.is_empty() {
            out.push(format!("stderr:\n{}", tail(&r.stderr, OUTPUT_MAX)));
        }
        Ok(text(&out.join("\n\n"), r.code != 0))
    }

    async fn list_tools(
        &self,
        task: &TaskRow,
        reference: &str,
        tool: Option<&str>,
    ) -> Result<Value, RpcError> {
        let s = self.spaces.find(reference).await?;
        let listed = match self.tools_of(&s.id, task).await? {
            Err(e) => return Ok(text(&e, true)),
            Ok(l) => l,
        };
        let Some(tool) = tool else {
            return Ok(text(
                &format!(
                    "Cua Driver's tools in {}:\n{}",
                    s.name,
                    tools_summary(&listed)
                ),
                false,
            ));
        };
        Ok(match listed.iter().find(|t| t.name == tool) {
            None => text(
                &format!(
                    "{}'s Cua Driver has no tool {tool}: space_list_tools lists them.",
                    s.name
                ),
                true,
            ),
            Some(one) => text(&tool_detail(one), false),
        })
    }

    async fn call(
        &self,
        task: &TaskRow,
        mode: &str,
        reference: &str,
        tool: &str,
        args: Value,
    ) -> Result<Value, RpcError> {
        let s = self.spaces.find(reference).await?;
        if hidden(tool) {
            return Ok(text(
                &format!("{tool} isn't one of the desktop's tools: use the spaces server's own."),
                true,
            ));
        }
        // A caller that only looks may call the driver's tools that say they only look.
        if let Some(why) = only_looks(task, mode, tool) {
            let listed = match self.tools_of(&s.id, task).await? {
                Err(e) => return Ok(text(&e, true)),
                Ok(l) => l,
            };
            if !listed.iter().any(|t| t.name == tool && read_only(t)) {
                return Ok(text(&why, true));
            }
        }
        Ok(driven(
            self.spaces
                .driver(
                    &s.id,
                    &task.id,
                    "tools/call",
                    &json!({"name": tool, "arguments": args}),
                )
                .await?,
        ))
    }

    async fn view(&self, task: &TaskRow, mode: &str, reference: &str) -> Result<Value, RpcError> {
        let s = self.spaces.find(reference).await?;
        let v = self
            .spaces
            .view(&s.id, only_looks(task, mode, "space_view").is_none())
            .await?;
        let board = (self.board_url)();
        let board = board.trim_end_matches('/');
        Ok(text(
            &format!(
                "{board}{}{}\n\nThe link opens {}'s desktop until {}.",
                v.relay_path, v.fragment, s.name, v.expires_at
            ),
            false,
        ))
    }

    async fn sign_in(
        &self,
        caller: &Caller,
        task: &TaskRow,
        a: &Map<String, Value>,
    ) -> Result<Value, RpcError> {
        let s = self.spaces.find(str_arg(a, "space").unwrap_or("")).await?;
        let url = str_arg(a, "url").unwrap_or("");
        let Some(origin) = origin_of(url) else {
            return Ok(text(
                &format!(
                    "{url} isn't a website's address: give the sign-in page's http:// or https:// URL."
                ),
                true,
            ));
        };
        let saved = self.sign_ins.for_site(&task.profile_id, url)?;
        let wanted = str_arg(a, "sign_in");
        let named: Vec<_> = saved
            .iter()
            .filter(|x| wanted.is_none_or(|w| x.id == w))
            .collect();
        let listed = saved
            .iter()
            .map(|x| {
                format!(
                    "- {}: {}{}",
                    x.id,
                    mask_username(&x.username),
                    x.label
                        .as_ref()
                        .map_or(String::new(), |l| format!(" ({l})"))
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if saved.is_empty() {
            return Ok(text(
                &format!(
                    "The user has no sign-in saved for {origin}. Ask them to add one (Settings → Profiles → Site sign-ins), then call space_sign_in again; never ask them for the password itself."
                ),
                true,
            ));
        }
        if named.is_empty() {
            return Ok(text(
                &format!(
                    "There's no sign-in {} for {origin}. The saved ones:\n{listed}",
                    wanted.unwrap_or("")
                ),
                true,
            ));
        }
        if named.len() > 1 {
            return Ok(text(
                &format!(
                    "The user has several sign-ins for {origin}: name one with sign_in.\n{listed}"
                ),
                true,
            ));
        }
        let one = named[0];
        let input = json!({
            "space": s.name,
            "site": origin,
            "username": mask_username(&one.username),
            "sign_in": one.label.clone().unwrap_or_else(|| one.id.clone()),
        });
        if let Err(e) = self
            .hooks
            .ask_rule(caller, "mcp__spaces__space_sign_in", &input, None)
            .await
        {
            return Ok(text(
                &format!("Not signed in to {origin}: {}", e.message),
                true,
            ));
        }
        let tab = SignInTab {
            session: str_arg(a, "session").map(str::to_owned),
            target_id: str_arg(a, "target_id").map(str::to_owned),
            tab_id: str_arg(a, "tab_id").map(str::to_owned),
        };
        let done = self
            .sign_ins
            .sign_in(&s.id, &task.id, &one.id, Some(url), tab)
            .await?;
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
        let shown = serde_json::to_value(&done).unwrap_or(Value::Null);
        Ok(text(
            &format!(
                "Signed in to {origin} as {} in {}.\n\n{}\n\n{next}{leaked}",
                done.username_hint,
                s.name,
                js::pretty(&shown)
            ),
            false,
        ))
    }

    /// Bring the user's own sign-ins for `sites` from the host's browser into the Space (HE-49). It asks the user
    /// itself, whatever the thread's mode (`ask_rule` with no rule; `USER_ONLY`: Bypass doesn't allow it, and it can't
    /// be always allowed), with a card that names the Space, the browser profile and the sites, which the user can
    /// trim. Only registrable domains the profile holds are offered, identity providers unticked; only what the user
    /// leaves ticked goes. A teleport's defect is the call's.
    async fn request_sign_ins(
        &self,
        caller: &Caller,
        a: &Map<String, Value>,
    ) -> Result<Result<Value, ToolError>, RpcError> {
        let s = self.spaces.find(str_arg(a, "space").unwrap_or("")).await?;
        if s.state != SpaceState::Running {
            return Ok(Ok(text(
                &format!("{} isn't running: start it with start_space first.", s.name),
                true,
            )));
        }
        let sites: Vec<String> = a
            .get("sites")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let CheckedSites { valid, invalid } = check_sites(&sites);
        if valid.is_empty() {
            return Ok(Ok(text(
                &format!(
                    "Give sites as registrable domains, like github.com or bbc.co.uk{}.",
                    if invalid.is_empty() {
                        String::new()
                    } else {
                        format!(" (not: {})", invalid.join(", "))
                    }
                ),
                true,
            )));
        }
        let mut candidates: Vec<Candidate> = Vec::new();
        for src in self.teleport.sources().await {
            for p in &src.profiles {
                if let Ok(listed) = self.teleport.sites(&src.key, &p.id).await {
                    candidates.push(Candidate {
                        browser: src.key.clone(),
                        browser_label: src.label.clone(),
                        profile: p.id.clone(),
                        profile_label: p.label.clone(),
                        sites: listed.sites,
                    });
                }
            }
        }
        let Some(picked) = pick_profile(&candidates, &valid) else {
            return Ok(Ok(text(
                &format!(
                    "No browser profile on {} holds sign-ins for {}.",
                    self.host_name,
                    valid.join(", ")
                ),
                true,
            )));
        };
        let input = ask_input(&s.id, &s.name, picked, &valid);
        let offered: Vec<String> = input.offered.iter().map(|o| o.site.clone()).collect();
        let input = serde_json::to_value(&input).unwrap_or(Value::Null);
        let asked = match self
            .hooks
            .ask_rule(caller, REQUEST_TOOL, &input, None)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                return Ok(Ok(text(
                    &format!("No sign-ins were brought into {}: {}", s.name, e.message),
                    true,
                )));
            }
        };
        let chosen = approved_sites(&asked, &offered);
        if chosen.is_empty() {
            return Ok(Ok(text(
                &format!(
                    "The user left no sites ticked, so nothing was brought into {}.",
                    s.name
                ),
                true,
            )));
        }
        let bring = BringSignIns {
            id: s.id.clone(),
            browser: picked.browser.clone(),
            profile: picked.profile.clone(),
            sites: chosen.clone(),
            wipe_after: None,
        };
        let r = match self.teleport.bring(&bring).await {
            Ok(r) => r,
            Err(Fail::Error(e)) => return Err(e),
            Err(Fail::Defect(d)) => return Ok(Err(ToolError::defect(d))),
        };
        let mut out = vec![format!(
            "Brought sign-ins for {} into {} from {} ({}).",
            chosen.join(", "),
            s.name,
            picked.browser_label,
            picked.profile_label
        )];
        let left: Vec<&String> = valid.iter().filter(|v| !chosen.contains(v)).collect();
        if !left.is_empty() {
            out.push(format!(
                "Not brought: {}.",
                left.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !invalid.is_empty() {
            out.push(format!(
                "Not sites (a subdomain, or a public suffix such as com), so not offered: {}.",
                invalid.join(", ")
            ));
        }
        if !r.skipped.is_empty() {
            out.push(format!("Skipped: {}.", r.skipped.join("; ")));
        }
        out.push(
            "The Space's browser starts out signed in to those sites the next time it opens."
                .into(),
        );
        Ok(Ok(text(&out.join("\n"), false)))
    }

    /// A tool's call: refused while Spaces are off for agents, with the Spaces' failures told as error results.
    async fn run(
        &self,
        name: &str,
        a: Map<String, Value>,
        caller: &Caller,
    ) -> Result<Value, ToolError> {
        let (_, task) = own_thread(caller, name)?;
        if !self.spaces.tools_enabled() {
            return Ok(text(&self.off(), true));
        }
        let mode = caller.mode.as_str();
        let acting = matches!(
            name,
            "create_space"
                | "start_space"
                | "stop_space"
                | "delete_space"
                | "space_bash"
                | "space_sign_in"
                | "space_request_sign_ins"
        );
        if acting && let Some(why) = only_looks(task, mode, name) {
            return Ok(text(&why, true));
        }
        let space = str_arg(&a, "space").unwrap_or("").to_owned();
        let answer = match name {
            "list_spaces" => {
                let st = self.spaces.status().await;
                Ok(text(
                    &js::pretty(&Value::Array(st.spaces.iter().map(shown).collect())),
                    false,
                ))
            }
            "create_space" => {
                let reuse = a.get("reuse").and_then(Value::as_bool).unwrap_or(true);
                self.create(str_arg(&a, "name").unwrap_or(""), reuse).await
            }
            "start_space" => {
                async {
                    let s = self.spaces.find(&space).await?;
                    self.spaces.start(&s.id).await?;
                    Ok(told(
                        &self.spaces.settled(&s.id).await?,
                        "Started the Space",
                    ))
                }
                .await
            }
            "stop_space" => {
                async {
                    let s = self.spaces.find(&space).await?;
                    Ok(told(&self.spaces.stop(&s.id).await?, "Stopped the Space"))
                }
                .await
            }
            "delete_space" => self.remove(caller, &space).await,
            "space_bash" => {
                let timeout = a.get("timeout").and_then(Value::as_f64);
                self.bash(&space, str_arg(&a, "command").unwrap_or(""), timeout)
                    .await
            }
            "space_list_tools" => self.list_tools(task, &space, str_arg(&a, "tool")).await,
            "space_call_tool" => {
                let args = a.get("args").cloned().unwrap_or_else(|| json!({}));
                self.call(task, mode, &space, str_arg(&a, "tool").unwrap_or(""), args)
                    .await
            }
            "space_view" => self.view(task, mode, &space).await,
            "space_sign_in" => self.sign_in(caller, task, &a).await,
            "space_request_sign_ins" => match self.request_sign_ins(caller, &a).await {
                Ok(told) => return told,
                Err(e) => Err(e),
            },
            other => return Err(ToolError::other(format!("no tool {other}"))),
        };
        Ok(answer.unwrap_or_else(|e| self.said(e)))
    }
}

/// The `spaces` server's handlers on `servers`, in its stubs' places, and its gate: runs get it while the host's page
/// has it on and Docker answers.
pub fn register(servers: &McpServers, tools: Arc<SpacesTools>) {
    let registered = SPACES_TOOLS
        .iter()
        .filter_map(|name| {
            let def = ToolDef::built_in(SPACES_SERVER, name)?;
            let tools = tools.clone();
            let name = (*name).to_owned();
            Some(RegisteredTool::new(def, move |args, caller: Caller| {
                let tools = tools.clone();
                let name = name.clone();
                async move { tools.run(&name, args, &caller).await }
            }))
        })
        .collect();
    servers.add(SPACES_SERVER, registered);
    let spaces = tools.spaces.clone();
    servers.serve_when(
        SPACES_SERVER,
        Arc::new(move || {
            let spaces = spaces.clone();
            Box::pin(async move { spaces.tools_available().await })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spaces_tool_has_its_definition() {
        for name in SPACES_TOOLS {
            assert!(ToolDef::built_in(SPACES_SERVER, name).is_some(), "{name}");
        }
    }

    #[test]
    fn keeps_the_end_of_a_long_stream() {
        assert_eq!(tail("abc", 5), "abc");
        assert_eq!(tail("abcdef", 2), "[… 4 characters left out …]\nef");
    }
}
