//! Board tools across hosts, from this host's side (apps/server/src/hosts/Uplink.ts; docs/plan/08-hosts.md, Board tools
//! across hosts; inventory 03 §2.3, 05 §9): the hosts its agents' calls can go to.
//!
//! - Down: each linked host connected now, by `tools.call` on its RPC client ([`via_client`]).
//! - Up: the hubs that take this host's agents' calls. A hub this host dialled in to (`--hub`) is asked with
//!   `tools.call` (`up: true`) on the control connection. A hub that dialled this host has no client here: it holds
//!   `link.upcalls` open on its own connection ([`Uplink::offer`]), the calls go to it on that stream, and its answers
//!   come back by `link.upcallResult` ([`Uplink::answer`]). A hub this host links itself is asked down instead.
//!
//! A call up may have run on the hub whatever becomes of its answer: a lost link or no answer in 300 s is told as "may
//! or may not have taken effect".

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_protocol::contracts::LinkHello;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::link::{UpCall, UpCallResult};
use huntaway_protocol::rpc::tools::{RemoteToolCall, ToolOutcome};
use huntaway_protocol::session::{Session, SessionKind};
use tokio::sync::{mpsc, oneshot};

use crate::peer::{CallError, PeerClient};

/// How long a call to another host may take: a hub's own tools answer at once, but it may ask its other hosts.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// What the agent is told when a call went up and its answer didn't come back.
pub fn maybe(what: &str, tool: &str) -> String {
    format!(
        "{what}: this {tool} call may or may not have taken effect there. Check (with get_task or list_tasks, say) before you call it again."
    )
}

fn err(message: String) -> ToolOutcome {
    ToolOutcome::Err {
        message,
        not_found: false,
    }
}

/// `tools.call` on a host's client, its failures told as the agent is told them.
pub async fn via_client(
    client: &PeerClient,
    name: &str,
    up: bool,
    call: RemoteToolCall,
) -> ToolOutcome {
    let mut payload = serde_json::json!({
        "profile": call.profile,
        "tool": call.tool,
        "args": call.args,
        "call_id": call.call_id,
    });
    if let Some(hops) = call.hops {
        payload["hops"] = hops.into();
    }
    payload["up"] = up.into();
    let tool = call.tool.as_str();
    match tokio::time::timeout(
        CALL_TIMEOUT,
        client.call::<_, ToolOutcome>("tools.call", &payload),
    )
    .await
    {
        Err(_) => err(if up {
            maybe(&format!("{name} didn't answer in time"), tool)
        } else {
            format!("{name} didn't answer in time")
        }),
        Ok(Ok(outcome)) => outcome,
        Ok(Err(e)) => err(if up {
            maybe(&format!("lost the link to {name} before it answered"), tool)
        } else {
            let tag = match &e {
                CallError::Failed(_) => e.tag().unwrap_or("RpcClientError").to_owned(),
                _ => "RpcClientError".to_owned(),
            };
            format!("couldn't reach {name} ({tag}), so this {tool} call wasn't run there")
        }),
    }
}

/// A hub that dialled this host, holding `link.upcalls` open: the calls offered to it, and those waiting for answers.
pub struct Holder {
    pub hello: LinkHello,
    /// Taken when it goes: its stream ends.
    calls: Mutex<Option<mpsc::UnboundedSender<UpCall>>>,
    pending: Mutex<HashMap<i64, oneshot::Sender<Option<ToolOutcome>>>>,
}

impl Holder {
    /// It went: its stream ends, and its calls waiting for answers are told the link was lost.
    fn drop_pending(&self) {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).take();
        let waiting: Vec<_> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect();
        for (_, w) in waiting {
            let _ = w.send(None);
        }
    }
}

/// What `offer` gives the `link.upcalls` handler: the calls to send, while the guard lasts.
pub struct Offered {
    pub calls: mpsc::UnboundedReceiver<UpCall>,
    pub guard: HolderGuard,
}

/// Holds a hub's place as the taker of this host's calls; dropping it lets it go.
pub struct HolderGuard {
    uplink: Arc<Uplink>,
    holder: Arc<Holder>,
}

impl Drop for HolderGuard {
    fn drop(&mut self) {
        self.uplink.drop_holder(&self.holder);
    }
}

pub struct Uplink {
    host_id: String,
    holders: Mutex<HashMap<String, Arc<Holder>>>,
    counter: AtomicI64,
}

impl Uplink {
    pub fn new(host_id: &str) -> Arc<Uplink> {
        Arc::new(Uplink {
            host_id: host_id.to_owned(),
            holders: Mutex::default(),
            counter: AtomicI64::new(0),
        })
    }

    fn holders_now(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Holder>>> {
        self.holders.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `holder` went: its calls waiting for answers are told the link was lost.
    fn drop_holder(&self, holder: &Arc<Holder>) {
        {
            let mut all = self.holders_now();
            if all
                .get(&holder.hello.host_id)
                .is_some_and(|h| Arc::ptr_eq(h, holder))
            {
                all.remove(&holder.hello.host_id);
            }
        }
        holder.drop_pending();
    }

    /// A hub that dialled this host, saying `hello`, on its own connection (`session`: a sealed session of kind `link`
    /// from that hub): the calls this host's agents pass up to it, until it goes. It takes the place of an earlier
    /// connection of the same hub, whose waiting calls are then told the link was lost.
    pub fn offer(
        self: &Arc<Self>,
        hello: LinkHello,
        session: &Session,
    ) -> Result<Offered, RpcError> {
        // Only the hub itself: its own connection carries a session it sealed with this host's token, naming it.
        if session.kind != SessionKind::Link
            || session.via_link.as_deref() != Some(hello.host_id.as_str())
        {
            return Err(RpcError::LinkRefused {
                reason: "board tool calls go up only to a hub on its own connection".into(),
            });
        }
        if hello.host_id == self.host_id {
            return Err(RpcError::LinkRefused {
                reason: "that's this host".into(),
            });
        }
        let (tx, calls) = mpsc::unbounded_channel();
        let name = hello.name.clone();
        let holder = Arc::new(Holder {
            hello,
            calls: Mutex::new(Some(tx)),
            pending: Mutex::default(),
        });
        let before = self
            .holders_now()
            .insert(holder.hello.host_id.clone(), holder.clone());
        if let Some(before) = before {
            before.drop_pending();
        }
        tracing::info!(
            module = "hosts",
            "hub {name} takes this host's board tool calls"
        );
        Ok(Offered {
            calls,
            guard: HolderGuard {
                uplink: self.clone(),
                holder,
            },
        })
    }

    /// The answer of the hub on `session`'s connection to one of the calls it was offered.
    pub fn answer(&self, session: &Session, result: UpCallResult) {
        if session.kind != SessionKind::Link {
            return;
        }
        let Some(via) = &session.via_link else { return };
        let Some(holder) = self.holders_now().get(via).cloned() else {
            return;
        };
        let waiting = holder
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&result.id);
        if let Some(w) = waiting {
            let _ = w.send(Some(result.outcome));
        }
    }

    /// The hubs holding `link.upcalls` open now.
    pub fn holders(&self) -> Vec<Arc<Holder>> {
        self.holders_now().values().cloned().collect()
    }

    /// Calls `holder`'s hub: offered on its stream, answered by `answer`.
    pub async fn call_on(&self, holder: &Holder, call: RemoteToolCall) -> ToolOutcome {
        let name = &holder.hello.name;
        let id = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        holder
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        let up = UpCall {
            id,
            profile: call.profile,
            tool: call.tool.clone(),
            args: call.args,
            call_id: call.call_id.unwrap_or_else(|| id.to_string()),
            hops: call.hops,
        };
        let offered = holder
            .calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.send(up).is_ok());
        let outcome = if !offered {
            err(format!(
                "lost the link to {name}, so this {} call wasn't sent there",
                call.tool
            ))
        } else {
            match tokio::time::timeout(CALL_TIMEOUT, rx).await {
                Err(_) => err(maybe(&format!("{name} didn't answer in time"), &call.tool)),
                Ok(Ok(Some(o))) => o,
                Ok(_) => err(maybe(
                    &format!("lost the link to {name} before it answered"),
                    &call.tool,
                )),
            }
        };
        holder
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(id: &str) -> LinkHello {
        LinkHello {
            host_id: id.into(),
            name: format!("{id}-name"),
            protocol: 1,
            version: "x".into(),
            capabilities: vec![],
            commit: None,
            agents: true,
            updates_from: None,
            role: None,
        }
    }

    fn link_session(via: Option<&str>) -> Session {
        Session {
            kind: SessionKind::Link,
            scopes: vec![huntaway_protocol::session::Scope::Link],
            device_id: None,
            via_link: via.map(str::to_owned),
        }
    }

    fn call(tool: &str) -> RemoteToolCall {
        RemoteToolCall {
            profile: "personal".into(),
            tool: tool.into(),
            args: serde_json::json!({}),
            call_id: Some("c1".into()),
            hops: Some(0),
        }
    }

    // Uplink.test.ts's cases.
    #[tokio::test]
    async fn only_the_hub_on_its_own_connection_takes_calls() {
        let uplink = Uplink::new("me");
        let refused = |r: Result<Offered, RpcError>| match r {
            Err(RpcError::LinkRefused { reason }) => reason,
            _ => panic!("taken"),
        };
        assert!(refused(uplink.offer(hello("hub"), &Session::hub())).contains("own connection"));
        assert!(
            refused(uplink.offer(hello("hub"), &link_session(Some("other"))))
                .contains("own connection")
        );
        assert!(
            refused(uplink.offer(hello("me"), &link_session(Some("me")))).contains("this host")
        );
        assert!(
            uplink
                .offer(hello("hub"), &link_session(Some("hub")))
                .is_ok()
        );
    }

    #[tokio::test]
    async fn a_call_goes_up_on_the_stream_and_its_answer_comes_back() {
        let uplink = Uplink::new("me");
        let mut offered = uplink
            .offer(hello("hub"), &link_session(Some("hub")))
            .unwrap();
        let holder = uplink.holders().pop().unwrap();
        let (u, h) = (uplink.clone(), holder.clone());
        let asked = tokio::spawn(async move { u.call_on(&h, call("get_task")).await });
        let sent = offered.calls.recv().await.unwrap();
        assert_eq!(
            (sent.tool.as_str(), sent.call_id.as_str()),
            ("get_task", "c1")
        );
        // An answer on another connection is no answer.
        uplink.answer(
            &link_session(Some("other")),
            UpCallResult {
                id: sent.id,
                outcome: ToolOutcome::Ok { value: 2.into() },
            },
        );
        uplink.answer(
            &link_session(Some("hub")),
            UpCallResult {
                id: sent.id,
                outcome: ToolOutcome::Ok { value: 1.into() },
            },
        );
        assert_eq!(asked.await.unwrap(), ToolOutcome::Ok { value: 1.into() });
    }

    #[tokio::test]
    async fn the_next_connection_takes_over_and_the_old_ones_calls_may_or_may_not() {
        let uplink = Uplink::new("me");
        let mut first = uplink
            .offer(hello("hub"), &link_session(Some("hub")))
            .unwrap();
        let holder = uplink.holders().pop().unwrap();
        let (u, h) = (uplink.clone(), holder.clone());
        let asked = tokio::spawn(async move { u.call_on(&h, call("get_task")).await });
        first.calls.recv().await.unwrap();
        // The hub connects again: its earlier connection's waiting calls fail, rather than wait on, and its stream ends.
        let second = uplink
            .offer(hello("hub"), &link_session(Some("hub")))
            .unwrap();
        let ToolOutcome::Err { message, .. } = asked.await.unwrap() else {
            panic!("answered")
        };
        assert!(message.contains("lost the link to hub-name before it answered"));
        assert!(message.contains("may or may not have taken effect"));
        assert!(first.calls.recv().await.is_none());
        // The old one going leaves the new one.
        drop(first);
        assert_eq!(uplink.holders().len(), 1);
        drop(second);
        assert!(uplink.holders().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_hub_that_went_quiet_is_given_up_on_after_300_seconds() {
        let uplink = Uplink::new("me");
        let _offered = uplink
            .offer(hello("hub"), &link_session(Some("hub")))
            .unwrap();
        let holder = uplink.holders().pop().unwrap();
        let ToolOutcome::Err { message, .. } = uplink.call_on(&holder, call("get_task")).await
        else {
            panic!("answered")
        };
        assert!(message.starts_with(
            "hub-name didn't answer in time: this get_task call may or may not have taken effect"
        ));
    }

    #[tokio::test]
    async fn a_hub_that_goes_leaves_its_calls_may_or_may_not() {
        let uplink = Uplink::new("me");
        let offered = uplink
            .offer(hello("hub"), &link_session(Some("hub")))
            .unwrap();
        let holder = uplink.holders().pop().unwrap();
        let (u, h) = (uplink.clone(), holder.clone());
        let asked = tokio::spawn(async move { u.call_on(&h, call("create_task")).await });
        // Its call is waiting: then the hub's stream ends.
        while holder.pending.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        drop(offered);
        assert!(uplink.holders().is_empty());
        let ToolOutcome::Err { message, .. } = asked.await.unwrap() else {
            panic!("answered")
        };
        assert!(message.starts_with(
            "lost the link to hub-name before it answered: this create_task call may or may not"
        ));
        // A call after it went isn't sent.
        let ToolOutcome::Err { message, .. } = uplink.call_on(&holder, call("x")).await else {
            panic!("answered")
        };
        assert_eq!(
            message,
            "lost the link to hub-name, so this x call wasn't sent there"
        );
    }
}
