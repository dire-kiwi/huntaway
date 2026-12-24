//! Passing a client's socket on to another host: a ticket is asked for over the RPC, and used once, soon.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State as Given};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::connections::{self, Live, Via, attached_over, is_live, is_path, is_stream, offline, own, shared_with};
use super::{LINKED_MS, RELAYED_MS, devices, link_refused, mesh, repo, seal};
use crate::app::App;
use crate::contract::types::{
    AssertedSession, AssertedSessionKind, BrowserOpenAnswer, ConflictReason, HostMode, HubHostsOpenRelayPayload, HubHostsOpenRelayPayloadAs,
    HubHostsOpenRelayPayloadAsKind, Scope,
};
use crate::error::{Res, conflict, invalid, not_found};
use crate::http::json as answer;
use crate::platform::lock::held;
use crate::platform::text::random_hex;
use crate::platform::time;
use crate::platform::ws::{self, End};
use crate::rpc::session::Kind;
use crate::rpc::{MAX_MESSAGE, Session};

const TICKET_MS: i64 = 60_000;

enum Target {
    Link(String),
    /// A host behind a linked one.
    Mesh {
        host: String,
        hop: String,
    },
    /// This host, for one that dialled in to it.
    Own(String),
}
pub struct Ticket {
    target: Target,
    path: String,
    session: AssertedSession,
    expires: i64,
    /// The host that asked for it, whose connection it goes with.
    guard: Option<Arc<Live>>,
    device: Option<String>,
}

fn issue(app: &App, ticket: Ticket) -> BrowserOpenAnswer {
    let name = random_hex(32);
    let now = time::now_ms();
    let mut all = held(&app.hosts.tickets);
    all.retain(|_, t| t.expires > now);
    all.insert(name.clone(), ticket);
    BrowserOpenAnswer { ticket: name }
}
fn holds(app: &App, guard: &Arc<Live>) -> bool {
    is_live(app, guard) && app.read(|t| repo::get(t, &guard.id)).is_ok_and(|link| shared_with(guard, link.as_ref()))
}

/// Who a session is for another host: no more than it is here, and never a link.
fn asserted(session: &Session, given: Option<&HubHostsOpenRelayPayloadAs>, exp: i64) -> AssertedSession {
    let own: Vec<Scope> = session.scopes.iter().filter_map(|s| Scope::read(s)).collect();
    let device = session.kind == Kind::Device;
    let (kind, device_id) = match given.filter(|_| !device) {
        Some(g) if g.kind == HubHostsOpenRelayPayloadAsKind::Device => (AssertedSessionKind::Device, g.device_id.clone()),
        Some(_) => (AssertedSessionKind::Board, None),
        None if device => (AssertedSessionKind::Device, session.device_id.clone()),
        None => (AssertedSessionKind::Board, None),
    };
    let scopes = given.map_or_else(|| own.clone(), |g| g.scopes.clone()).into_iter().filter(|s| *s != Scope::Link && own.contains(s)).collect();
    AssertedSession { kind, scopes, device_id, exp }
}

/// `hub.hosts.openRelay`: a ticket for a socket to another host.
pub fn open(app: &App, session: &Session, asked: &HubHostsOpenRelayPayload) -> Res<BrowserOpenAnswer> {
    let host = &asked.host_id;
    let path = asked.path.as_deref().unwrap_or("/api/rpc");
    if *host == app.identity.host_id {
        return Err(invalid("host_id", "this host is reached directly, not through the relay"));
    }
    if !is_path(path, &["terminal", "browser", "lsp"]) {
        return Err(invalid("path", "only a host's /api/rpc, a terminal, a task's browser or a language server can be relayed"));
    }
    if session.kind == Kind::Link && asked.r#as.is_none() {
        return Err(conflict(ConflictReason::InUse, "a host's own connection is relayed further only for a client of its own"));
    }
    let said = asserted(session, asked.r#as.as_ref(), time::now_ms() + RELAYED_MS);
    let guard = match &session.via_link {
        None => None,
        Some(via) => {
            let live = connections::live(app, via).ok();
            let link = app.read(|t| repo::get(t, via))?;
            let inbound = link.as_ref().is_some_and(|l| l.mode == HostMode::Inbound);
            if inbound && !live.as_ref().is_some_and(|l| shared_with(l, link.as_ref())) {
                return Err(not_found("host", via));
            }
            live
        }
    };
    let device = session.device_id.clone().filter(|_| session.kind == Kind::Device && session.via_link.is_none());
    let target = if app.read(|t| repo::get(t, host))?.is_some() {
        Target::Link(connections::live(app, host)?.id.clone())
    } else {
        let hop = mesh::through(app, host)?.ok_or_else(|| not_found("host", host))?;
        connections::live(app, &hop)?;
        Target::Mesh { host: host.clone(), hop }
    };
    Ok(issue(app, Ticket { target, path: path.into(), session: said, expires: time::now_ms() + TICKET_MS, guard, device }))
}

/// `link.ticket`: a ticket for a socket to this host, for one that dialled in to it.
pub fn for_dial_in(app: &App, connection: u64, path: &str, session: &AssertedSession) -> Res<BrowserOpenAnswer> {
    let here = &app.identity.host_name;
    let live = attached_over(app, connection)
        .filter(|l| l.via == Via::DialIn)
        .ok_or_else(|| link_refused(format!("{here} gives tickets only to a host that dialled in, on the connection it attached on")))?;
    if !shared_with(&live, app.read(|t| repo::get(t, &live.id))?.as_ref()) {
        return Err(link_refused(format!("{here} doesn't let this host reach it back")));
    }
    if !is_stream(path) {
        return Err(link_refused(format!("{path} isn't something a host is asked for")));
    }
    let kind = if session.kind == AssertedSessionKind::Device { AssertedSessionKind::Device } else { AssertedSessionKind::Board };
    let said = AssertedSession {
        kind,
        scopes: session.scopes.iter().copied().filter(|s| seal::allowed(kind, s.as_str())).collect(),
        device_id: session.device_id.clone().filter(|_| kind == AssertedSessionKind::Device),
        exp: session.exp.min(time::now_ms() + LINKED_MS),
    };
    let target = Target::Own(live.id.clone());
    Ok(issue(app, Ticket { target, path: path.into(), session: said, expires: time::now_ms() + TICKET_MS, guard: Some(live), device: None }))
}

async fn opened(app: &App, t: &Ticket) -> Res<End> {
    match &t.target {
        Target::Link(host) => connections::live(app, host)?.open(app, &t.path, &t.session).await,
        Target::Own(via) => own(app, &t.path, &t.session, via).await,
        Target::Mesh { host, hop } => {
            let live = connections::live(app, hop)?;
            let device = t.session.kind == AssertedSessionKind::Device;
            let asked = HubHostsOpenRelayPayload {
                host_id: host.clone(),
                path: Some(t.path.clone()),
                r#as: Some(HubHostsOpenRelayPayloadAs {
                    kind: if device { HubHostsOpenRelayPayloadAsKind::Device } else { HubHostsOpenRelayPayloadAsKind::Board },
                    scopes: t.session.scopes.clone(),
                    device_id: t.session.device_id.clone(),
                }),
            };
            let given: BrowserOpenAnswer = live.call(app, "hub.hosts.openRelay", asked).await.map_err(|_| offline(app, host))?;
            live.open(app, &format!("/api/relay/{}", given.ticket), &t.session).await
        }
    }
}
/// Until the host or the device that asked for it is let go.
async fn revoked(app: &App, t: &Ticket) {
    let host = async {
        let Some(guard) = &t.guard else { return std::future::pending().await };
        let mut changes = connections::changes(app);
        while holds(app, guard) && changes.changed().await.is_ok() {}
    };
    let device = async {
        match &t.device {
            Some(id) => devices::gone(app, id).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = host => {}
        () = device => {}
    }
}

/// `GET /api/relay/{ticket}`: the socket a ticket is for.
pub async fn relay(Given(app): Given<App>, Path(ticket): Path<String>, upgrade: crate::http::Upgrade) -> Response {
    let found = held(&app.hosts.tickets).remove(&ticket);
    let Some(t) = found.filter(|t| t.expires > time::now_ms() && t.guard.as_ref().is_none_or(|g| holds(&app, g))) else {
        return answer(StatusCode::NOT_FOUND, &json!({"error": "no such relay ticket, or it was used or has expired"}));
    };
    let hop = match &t.target {
        Target::Link(id) | Target::Mesh { hop: id, .. } => Some(id),
        Target::Own(_) => None,
    };
    if let Some(Err(e)) = hop.map(|id| connections::live(&app, id)) {
        return answer(StatusCode::SERVICE_UNAVAILABLE, &json!({"error": format!("host {e}")}));
    }
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(no) => return no.into_response(),
    };
    upgrade.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(move |socket| async move {
        let mut client = End::from(socket);
        let other = match opened(&app, &t).await {
            Ok(other) => other,
            Err(e) => return ws::close(&mut client.to, 1011, &e.text()).await,
        };
        let left = Duration::from_millis(u64::try_from(t.session.exp - time::now_ms()).unwrap_or(0));
        tokio::select! {
            () = ws::pipe(client, other, None) => {}
            () = tokio::time::sleep(left) => {}
            () = revoked(&app, &t) => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_never_more_elsewhere() {
        let words = |s: &AssertedSession| s.scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
        let board = asserted(&Session::board(), None, 5);
        assert_eq!((board.kind, words(&board).as_str(), board.exp), (AssertedSessionKind::Board, "read operate git terminal settings admin", 5));
        let link = Session::new(Kind::Link, &["read", "operate", "link"]);
        let given = |kind, scopes: &[&str]| HubHostsOpenRelayPayloadAs {
            kind,
            scopes: scopes.iter().filter_map(|s| Scope::read(s)).collect(),
            device_id: Some("d".into()),
        };
        let said = asserted(&link, Some(&given(HubHostsOpenRelayPayloadAsKind::Device, &["read", "admin", "link"])), 5);
        assert_eq!((said.kind, words(&said).as_str(), said.device_id.as_deref()), (AssertedSessionKind::Device, "read", Some("d")));
        let said = asserted(&link, Some(&given(HubHostsOpenRelayPayloadAsKind::Board, &["read"])), 5);
        assert_eq!((said.kind, said.device_id), (AssertedSessionKind::Board, None));
        let phone = Session { device_id: Some("own".into()), ..Session::new(Kind::Device, &["read", "operate"]) };
        let said = asserted(&phone, Some(&given(HubHostsOpenRelayPayloadAsKind::Board, &["read", "git"])), 5);
        assert_eq!((said.kind, words(&said).as_str(), said.device_id.as_deref()), (AssertedSessionKind::Device, "read", Some("own")));
    }
}
