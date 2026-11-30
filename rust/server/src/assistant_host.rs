//! A profile's assistant on a host of its own (apps/server/src/hosts/AssistantHost.ts; docs/plan/08-hosts.md, As built
//! HE-8; inventory 02 §2.12, 05 §9): a profile can name a linked host for its assistant (`assistant_host`), so its
//! thread, memory, routines and agents' credentials stay on that machine. `assistant.get` and `assistant.send` here
//! then go to that host over the link, to its profile of the same name (profiles are matched by name across hosts),
//! asking for its own assistant there (`here`), so that host's profile naming another host (back to this one, say)
//! doesn't send it on again. Asked with `here`, or for a profile whose assistant is on this host, it's this host's.

use std::sync::Arc;

use huntaway_hosts::connections::Live;
use huntaway_hosts::peer::CallError;
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::host::PROTOCOL;
use serde_json::{Value, json};

use crate::rpc::Server;

/// The profile's assistant host and the profile of its name there, when it's another host's; None for this host's.
struct Elsewhere {
    live: Arc<Live>,
    profile: String,
    who: String,
    name: String,
}

impl Elsewhere {
    /// What went wrong on the way there, as the assistant's host being out of reach.
    fn unreachable(&self, tag: &str) -> RpcError {
        RpcError::Unavailable {
            what: "assistant host".into(),
            reason: format!(
                "{}'s assistant runs on {}, which couldn't be reached ({tag})",
                self.who, self.name
            ),
        }
    }

    /// A call's failure: the host's own error as it is, else it couldn't be reached.
    fn failed(&self, e: CallError) -> Result<Value, RpcError> {
        match &e {
            CallError::Failed(error) => match e.tag() {
                Some("Unauthorized") | Some("Forbidden") | None => {
                    Err(self.unreachable(e.tag().unwrap_or("RpcClientError")))
                }
                Some(_) => Err(serde_json::from_value(error.clone())
                    .unwrap_or_else(|_| self.unreachable("RpcClientError"))),
            },
            _ => Err(self.unreachable("RpcClientError")),
        }
    }
}

fn elsewhere(server: &Server, profile: &str) -> Result<Option<Elsewhere>, RpcError> {
    let p = server
        .db
        .read(|c| huntaway_store::rows::profile::get(c, profile))
        .ok()
        .flatten()
        .ok_or_else(|| RpcError::not_found("profile", profile))?;
    let Some(host) = p
        .assistant_host
        .clone()
        .filter(|h| *h != server.identity.host_id)
    else {
        return Ok(None);
    };
    let name = server
        .hosts
        .conns
        .row(&host)
        .map(|r| r.name)
        .unwrap_or_else(|| host.clone());
    let unavailable = |why: &str| RpcError::Unavailable {
        what: "assistant host".into(),
        reason: format!("{}'s assistant runs on {name}, which {why}", p.name),
    };
    let live = server
        .hosts
        .conns
        .live(&host)
        .map_err(|_| unavailable("is offline"))?;
    if live.hello.protocol != PROTOCOL {
        return Err(unavailable("needs an update"));
    }
    Ok(Some(Elsewhere {
        live,
        profile: String::new(),
        who: p.name,
        name,
    }))
}

/// The profile of `there.who`'s name on that host.
async fn placed(mut there: Elsewhere) -> Result<Elsewhere, RpcError> {
    let theirs = match there
        .live
        .client
        .call_value("profiles.list", Value::Null)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            return Err(there.unreachable(match &e {
                CallError::Failed(_) => e.tag().unwrap_or("RpcClientError"),
                _ => "RpcClientError",
            }));
        }
    };
    let found = theirs.as_array().and_then(|all| {
        all.iter()
            .find(|q| q.get("name").and_then(Value::as_str) == Some(there.who.as_str()))
            .and_then(|q| q.get("id").and_then(Value::as_str))
            .map(str::to_owned)
    });
    let Some(id) = found else {
        return Err(RpcError::Conflict {
            reason: ConflictReason::NoProfile,
            detail: format!(
                "{} has no profile named {}, for its assistant; add one there",
                there.name, there.who
            ),
        });
    };
    there.profile = id;
    Ok(there)
}

/// `assistant.get` or `assistant.send` (with `text`) for `profile` on the host its assistant runs on: None when that is
/// this host (or `here`), else that host's answer.
pub async fn there(
    server: &Server,
    profile: &str,
    text: Option<&str>,
    here: bool,
) -> Option<Result<Value, RpcError>> {
    if here {
        return None;
    }
    let there = match elsewhere(server, profile) {
        Ok(None) => return None,
        Ok(Some(t)) => t,
        Err(e) => return Some(Err(e)),
    };
    let there = match placed(there).await {
        Ok(t) => t,
        Err(e) => return Some(Err(e)),
    };
    let asked = match text {
        None => {
            there
                .live
                .client
                .call_value(
                    "assistant.get",
                    json!({ "profile_id": there.profile, "here": true }),
                )
                .await
        }
        Some(text) => {
            there
                .live
                .client
                .call_value(
                    "assistant.send",
                    json!({ "profile_id": there.profile, "text": text, "here": true }),
                )
                .await
        }
    };
    Some(match asked {
        Ok(v) => Ok(v),
        Err(e) => there.failed(e),
    })
}
