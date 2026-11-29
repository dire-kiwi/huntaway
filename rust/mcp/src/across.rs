//! A board tool call across hosts (apps/server/src/mcp/acrossHosts.ts and OtherHosts.ts; docs/plan/08-hosts.md, Board
//! tools across hosts; inventory 03 §2.3; the old `dispatch` in mcp/tools/dispatch.ts, rule for rule but for the checks
//! of hosts on older builds, which can't link): where a board call goes when it names another host, or what it names
//! isn't here. The other hosts are the hosts area's ([`OtherHosts`]), given once it is built: until then a call names
//! this host or none.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use huntaway_protocol::rpc::tools::{RemoteToolCall, ToolOutcome};
use serde_json::{Map, Value, json};

use crate::tool::{Caller, ToolError};

/// A future another host's answer comes on.
pub type Boxed<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A host a call can be passed to (`OtherHost`): its id and name, and how a call gets there. A host that can't be
/// reached answers an `Err` (not "not found"); a hub that doesn't take this host's calls answers `Off`; one that went
/// quiet after the call went up says it may or may not have taken effect.
#[derive(Clone)]
pub struct OtherHost {
    pub id: String,
    pub name: String,
    pub call: Arc<dyn Fn(RemoteToolCall) -> Boxed<ToolOutcome> + Send + Sync>,
}

/// The other hosts a board tool call can go to (`OtherHosts`): what the dispatcher needs of the hosts area, which is
/// built after it.
pub trait OtherHosts: Send + Sync {
    /// The linked hosts connected now (down: this host is their hub), in the order they are asked.
    fn links(&self) -> Vec<OtherHost>;
    /// The hubs that take this host's agents' calls now (up), but not a hub it links itself (asked down instead).
    fn hubs(&self) -> Vec<OtherHost>;
}

/// Tools that list from every host rather than look for one thing.
pub fn fans_out(tool: &str, args: &Map<String, Value>) -> bool {
    tool == "list_projects"
        || tool == "list_pens"
        || (tool == "list_tasks"
            && (args.get("project_id") == Some(&json!("all"))
                || args.get("profile") == Some(&json!("all"))))
}

/// Whether `o` is the host `h` names: its id, or its name in any case.
fn named(h: &str, o: &OtherHost) -> bool {
    o.id == h || o.name.eq_ignore_ascii_case(h)
}

/// What a hub that doesn't take this host's calls is said to need.
fn off_note(here: &str, off: &[(String, Option<String>)]) -> String {
    let why: Vec<String> = off
        .iter()
        .map(|(hub, reason)| {
            reason.clone().unwrap_or_else(|| {
                format!(
                    "{hub} doesn't let this host's agents use its board; the user can switch on \"Let this host's agents use this board\" for {here} in Settings → Hosts there"
                )
            })
        })
        .collect();
    if why.is_empty() {
        String::new()
    } else {
        format!(" ({})", why.join("; "))
    }
}

/// An outcome from another host as the agent is told it.
fn answered(o: ToolOutcome) -> Result<Value, ToolError> {
    match o {
        ToolOutcome::Ok { value } => Ok(value),
        ToolOutcome::Err { message, not_found } => Err(if not_found {
            ToolError::not_found(message)
        } else {
            ToolError::other(message)
        }),
        ToolOutcome::Off { why } => {
            Err(ToolError::other(why.unwrap_or_else(|| "not taken".into())))
        }
    }
}

/// An item's `id`, if it has a string one.
fn id_of(item: &Value) -> Option<&str> {
    item.as_object()?.get("id")?.as_str()
}

/// The calls across hosts: this host's id and name, and the other hosts once they are given.
pub struct Across {
    host_id: String,
    host_name: String,
    others: OnceLock<Arc<dyn OtherHosts>>,
}

impl Across {
    pub fn new(host_id: &str, host_name: &str) -> Across {
        Across {
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            others: OnceLock::new(),
        }
    }

    /// The other hosts (once).
    pub fn set(&self, others: Arc<dyn OtherHosts>) {
        let _ = self.others.set(others);
    }

    /// A board tool call here or on other hosts (acrossHosts.ts, rule for rule):
    ///
    /// - `host` (a name, case-insensitive, or an id) pins the call to one host: this one's own name or id means here; a
    ///   linked host gets it with `host` taken out; otherwise it goes up to the hub of that name (or the first hub,
    ///   which may link it), with `host` as it is. A call that came up from a host is never passed back down to it.
    /// - `list_projects`, `list_pens`, and `list_tasks` of `all` list every host: here, each link, then each hub (an
    ///   item a hub's list has that another list had already, by `id`, is left out). A profile only on other hosts
    ///   isn't "not found".
    /// - Anything else runs here, and what isn't found here is asked of each link, then each hub; the first that has
    ///   it answers. A host that has it but refused has its reason told rather than "not found"; a hub that doesn't
    ///   take this host's calls is named in the "not found" with why.
    /// - A call that came up a link (`from`, that host's id) goes to this host's other links but never up again.
    ///
    /// `local` runs it here; `up_id` is the call id a call up goes with (the hub runs it at most once by it).
    pub async fn run<F, Fut>(
        &self,
        caller: &Caller,
        tool: &str,
        args: Map<String, Value>,
        local: F,
        from: Option<&str>,
        up_id: &str,
    ) -> Result<Value, ToolError>
    where
        F: Fn(Map<String, Value>) -> Fut,
        Fut: Future<Output = Result<Value, ToolError>>,
    {
        let host_name = self.host_name.clone();
        let others = self.others.get().cloned();
        let all_links = || others.as_ref().map(|o| o.links()).unwrap_or_default();
        let links_for = || -> Vec<OtherHost> {
            all_links()
                .into_iter()
                .filter(|l| from.is_none_or(|f| l.id != f))
                .collect()
        };
        let hubs_for = || -> Vec<OtherHost> {
            match (from, &others) {
                (None, Some(o)) => o.hubs(),
                _ => vec![],
            }
        };
        let remote = |a: Value, call_id: Option<String>| RemoteToolCall {
            profile: caller.profile.name.clone(),
            tool: tool.to_owned(),
            args: a,
            call_id,
            hops: Some(caller.hops),
        };
        let mut without_host = args.clone();
        without_host.remove("host");
        let without_host = Value::Object(without_host);
        let up_id = up_id.to_owned();
        let down = |link: &OtherHost| (link.call)(remote(without_host.clone(), None));
        let up =
            |hub: &OtherHost| (hub.call)(remote(Value::Object(args.clone()), Some(up_id.clone())));
        let here = |a: Map<String, Value>| local(a);

        let h = args
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let is_here = |h: &str| h == self.host_id || h.eq_ignore_ascii_case(&host_name);
        if !h.is_empty() && !is_here(&h) {
            let link = all_links().into_iter().find(|o| named(&h, o));
            // Never back down: the calling host's own board is its own to ask, not this host's to pass it to.
            if let (Some(link), Some(from)) = (&link, from)
                && link.id == from
            {
                return Err(ToolError::other(format!(
                    "{h} is the host this call came up from ({}), and {host_name} doesn't pass calls back down: leave out host to use that host's own board",
                    link.name
                )));
            }
            if let Some(link) = link {
                return answered(down(&link).await);
            }
            // A hub this host is linked to, or one of its hosts: it goes there with `host` as it is.
            let hubs = hubs_for();
            let Some(hub) = hubs.iter().find(|o| named(&h, o)).or_else(|| hubs.first()) else {
                return Err(ToolError::other(format!("no linked host named {h}")));
            };
            return match up(hub).await {
                ToolOutcome::Off { why } => Err(ToolError::other(format!(
                    "no linked host named {h}{}",
                    off_note(&host_name, &[(hub.name.clone(), why)])
                ))),
                o => answered(o),
            };
        }
        if !h.is_empty() {
            return here(args).await;
        }

        if fans_out(tool, &args) {
            let mut all: Vec<Value> = vec![];
            // A profile that's only on other hosts isn't found here.
            let mut missing: Option<String> = None;
            match here(args.clone()).await {
                Ok(Value::Array(items)) => all.extend(items),
                Ok(_) => {}
                Err(e) if e.not_found => missing = Some(e.message),
                Err(e) => return Err(e),
            }
            for link in links_for() {
                match down(&link).await {
                    ToolOutcome::Ok {
                        value: Value::Array(items),
                    } => {
                        all.extend(items);
                        missing = None;
                    }
                    ToolOutcome::Err { message, .. } => {
                        tracing::debug!(module = "mcp", "{tool} on {}: {message}", link.name)
                    }
                    _ => {}
                }
            }
            for hub in hubs_for() {
                match up(&hub).await {
                    ToolOutcome::Ok {
                        value: Value::Array(items),
                    } => {
                        let seen: HashSet<String> =
                            all.iter().filter_map(id_of).map(str::to_owned).collect();
                        all.extend(
                            items
                                .into_iter()
                                .filter(|i| !seen.contains(id_of(i).unwrap_or(""))),
                        );
                        missing = None;
                    }
                    ToolOutcome::Err { message, .. } => {
                        tracing::debug!(module = "mcp", "{tool} on {}: {message}", hub.name)
                    }
                    _ => {}
                }
            }
            if let Some(missing) = missing
                && all.is_empty()
            {
                return Err(ToolError::not_found(format!("not found: {missing}")));
            }
            return Ok(Value::Array(all));
        }

        let e = match here(args.clone()).await {
            Ok(v) => return Ok(v),
            Err(e) if !e.not_found => return Err(e),
            Err(e) => e,
        };
        // Why a host that has it couldn't do it (a change that needs approval, say), rather than "not found".
        let mut refused: Option<String> = None;
        for link in links_for() {
            match down(&link).await {
                ToolOutcome::Ok { value } => return Ok(value),
                ToolOutcome::Err {
                    message,
                    not_found: false,
                } => {
                    refused.get_or_insert(message);
                }
                _ => {}
            }
        }
        // Then the hubs that take this host's calls, which look on their own boards and their other hosts.
        let mut off: Vec<(String, Option<String>)> = vec![];
        for hub in hubs_for() {
            match up(&hub).await {
                ToolOutcome::Ok { value } => return Ok(value),
                ToolOutcome::Off { why } => off.push((hub.name.clone(), why)),
                ToolOutcome::Err {
                    message,
                    not_found: false,
                } => {
                    refused.get_or_insert(message);
                }
                ToolOutcome::Err { .. } => {}
            }
        }
        if let Some(refused) = refused {
            return Err(ToolError::other(refused));
        }
        Err(ToolError::not_found(format!(
            "not found: {}{}",
            e.message,
            off_note(&host_name, &off)
        )))
    }
}
