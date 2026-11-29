//! Copying an agent config's login and settings from one host to another (apps/server/src/hosts/CopyConfig.ts,
//! `hub.hosts.copyConfig`): through each host's own RPCs, this host's directly (its registry, with its board session),
//! a linked host's through its connection. The config is matched by name and made on the target when it has none of
//! that name, in the source's folder unless another is given; the login travels as the config's archive
//! (`configs.exportArchive`, then `configs.importArchive`), exported before anything is made on the target.
//!
//! The Rust host doesn't make archives yet (`configs.exportArchive`/`importArchive` answer `Unavailable`), so a copy
//! from or to it fails with that until they are ported; between two TypeScript hosts linked to a Rust hub it works.

use std::sync::Arc;

use huntaway_protocol::envelope::{Cause, Exit};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::hub::{CopyConfig, HostsCopyConfigSuccess};
use serde_json::{Value, json};

use crate::rpc::{Reply, Server};

/// A host a copy reads from or writes to.
enum ConfigHost {
    Local,
    Linked(Arc<huntaway_hosts::connections::Live>),
}

/// An error a host answered, as the copy fails with it.
type Failed = Value;

impl ConfigHost {
    fn name(&self, server: &Server) -> String {
        match self {
            ConfigHost::Local => server.identity.host_name.clone(),
            ConfigHost::Linked(live) => live.hello.name.clone(),
        }
    }

    async fn call(&self, server: &Arc<Server>, tag: &str, payload: Value) -> Result<Value, Failed> {
        match self {
            ConfigHost::Local => {
                let request =
                    serde_json::from_value(json!({"id": 0, "tag": tag, "payload": payload}))
                        .expect("a request decodes");
                let headers = vec![(
                    "authorization".to_owned(),
                    format!("Bearer {}", server.identity.token),
                )];
                match server.dispatch(&request, headers).await {
                    Reply::Exit(Exit::Success { value }) => Ok(value.unwrap_or(Value::Null)),
                    Reply::Exit(Exit::Failure { cause }) => Err(cause
                        .into_iter()
                        .find_map(|c| match c {
                            Cause::Fail { error } => Some(error),
                            Cause::Die { defect } => {
                                Some(json!({"_tag": "Die", "message": defect}))
                            }
                            Cause::Interrupt { .. } => None,
                        })
                        .unwrap_or(json!({"_tag": "Interrupt"}))),
                    _ => Err(json!({"_tag": "Die", "message": "a stream"})),
                }
            }
            ConfigHost::Linked(live) => {
                live.client
                    .call_value(tag, payload)
                    .await
                    .map_err(|e| match e {
                        huntaway_hosts::peer::CallError::Failed(error) => error,
                        other => json!({"_tag": "RpcClientError", "message": other.reason()}),
                    })
            }
        }
    }
}

fn tag(e: &Value) -> &str {
    e.get("_tag").and_then(Value::as_str).unwrap_or("")
}

/// A failed call to a host, as what the copy fails with (`unavailable(host)`): its message, else its tag.
fn unavailable(host: &str, e: &Value) -> RpcError {
    let message = e.get("message").and_then(Value::as_str).unwrap_or("");
    RpcError::Unavailable {
        what: format!("the agent configs on {host}"),
        reason: if message.is_empty() {
            tag(e).to_owned()
        } else {
            message.to_owned()
        },
    }
}

/// `Invalid` as it came (and, from this host itself, `Unavailable` too); anything else as `unavailable`.
fn invalid_or_unavailable(from: &ConfigHost, host: &str, e: Value) -> RpcError {
    let passes =
        tag(&e) == "Invalid" || (matches!(from, ConfigHost::Local) && tag(&e) == "Unavailable");
    if passes {
        serde_json::from_value(e.clone()).unwrap_or_else(|_| unavailable(host, &e))
    } else {
        unavailable(host, &e)
    }
}

fn host_of(server: &Server, id: &str) -> Result<ConfigHost, RpcError> {
    if id == server.identity.host_id {
        return Ok(ConfigHost::Local);
    }
    server.hosts.conns.live(id).map(ConfigHost::Linked)
}

fn by_name<'a>(configs: &'a Value, name: &str) -> Option<&'a Value> {
    configs.as_array()?.iter().find(|c| c["name"] == name)
}

/// `hub.hosts.copyConfig`.
pub async fn copy(
    server: &Arc<Server>,
    input: CopyConfig,
) -> Result<HostsCopyConfigSuccess, RpcError> {
    if input.from_host == input.to_host {
        return Err(RpcError::invalid("to_host", "pick two different hosts"));
    }
    let Some(name) = input.config.clone() else {
        return Err(RpcError::invalid(
            "config",
            if input.profile.is_none() {
                "config is required"
            } else {
                "copy the profile's agent config instead: profiles keep no login of their own"
            },
        ));
    };
    let from = host_of(server, &input.from_host)?;
    let to = host_of(server, &input.to_host)?;
    let (from_name, to_name) = (from.name(server), to.name(server));
    let sources = from
        .call(server, "configs.list", Value::Null)
        .await
        .map_err(|e| unavailable(&from_name, &e))?;
    let Some(source) = by_name(&sources, &name).cloned() else {
        return Err(RpcError::not_found(
            &format!("agent config on {from_name}"),
            name,
        ));
    };
    let exported = from
        .call(server, "configs.exportArchive", json!({"id": source["id"]}))
        .await
        .map_err(|e| invalid_or_unavailable(&from, &from_name, e))?;
    let targets = to
        .call(server, "configs.list", Value::Null)
        .await
        .map_err(|e| unavailable(&to_name, &e))?;
    let target = match by_name(&targets, &name).cloned() {
        Some(t) => t,
        None => {
            let dir = match input.config_dir.as_deref().map(str::trim) {
                Some(d) if !d.is_empty() => {
                    Value::String(input.config_dir.clone().unwrap_or_default())
                }
                _ => source["config_dir"].clone(),
            };
            let mut config = json!({"name": name, "config_dir": dir, "agent": source["agent"]});
            if !source["command"].is_null() {
                config["command"] = source["command"].clone();
            }
            to.call(server, "configs.create", json!({ "config": config }))
                .await
                .map_err(|e| match tag(&e) {
                    "Conflict" => {
                        RpcError::invalid("config", e["detail"].as_str().unwrap_or_default())
                    }
                    _ => invalid_or_unavailable(&to, &to_name, e),
                })?
        }
    };
    to.call(
        server,
        "configs.importArchive",
        json!({"id": target["id"], "archive": exported["archive"], "overwrite": input.overwrite == Some(true)}),
    )
    .await
    .map_err(|e| match tag(&e) {
        "Conflict" => RpcError::invalid("overwrite", e["detail"].as_str().unwrap_or_default()),
        _ => invalid_or_unavailable(&to, &to_name, e),
    })?;
    let files = exported["files"].as_array().map(|f| {
        f.iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    });
    Ok(HostsCopyConfigSuccess { ok: true, files })
}
