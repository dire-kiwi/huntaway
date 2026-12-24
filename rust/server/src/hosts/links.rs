//! The hosts of the board: this one, those linked to it and those behind them; adding, changing and removing them.

use std::time::Duration;

use rusqlite::params;
use serde_json::json;

use super::connections::{self, Via, View};
use super::repo::{self, Link, Target};
use super::{link_refused, mesh, peer, ssh};
use crate::app::App;
use crate::contract::types::{
    AddSshHost, Host, HostInfo, HostMode, HubHostsAddSshAnswer, HubHostsUpdatePayload, JoinInfo, LinkHello, LinkStatus, UpdateResult,
};
use crate::error::{Error, Res, invalid, not_found, unavailable};
use crate::platform::config::DEFAULT_PORT;
use crate::platform::row::Rows;
use crate::platform::text::some;
use crate::profiles::configs;
use crate::rpc::{Answer, stream};
use crate::settings::about;
use crate::update;

fn here(info: HostInfo) -> Host {
    Host {
        id: info.host_id,
        name: info.host_name,
        local: true,
        connected: true,
        mode: HostMode::Local,
        agents: Some(info.agents),
        version: Some(info.version),
        protocol: Some(info.protocol),
        capabilities: info.capabilities,
        commit: info.commit,
        updates_from: info.updates_from,
        role: info.role,
        ..Host::default()
    }
}
fn entry(link: &Link, view: Option<&View>) -> Host {
    let live = view.filter(|v| matches!(v.status, LinkStatus::Connected | LinkStatus::NeedsUpdate));
    let hello = live.and_then(|v| v.hello.as_ref());
    let unseen = if link.dials() { LinkStatus::Connecting } else { LinkStatus::Offline };
    Host {
        id: link.id.clone(),
        name: link.name.clone(),
        local: false,
        connected: view.is_some_and(|v| v.status == LinkStatus::Connected),
        mode: match live.and_then(|v| v.via) {
            Some(Via::DialIn) => HostMode::Inbound,
            Some(Via::Reverse) => HostMode::Reverse,
            _ => link.mode,
        },
        agents: hello.map(|h| h.agents),
        url: link.ssh.as_ref().map(|ssh| format!("ssh://{}", ssh.target)).or_else(|| link.url.clone()),
        version: hello.map(|h| h.version.clone()),
        protocol: hello.map(|h| h.protocol),
        capabilities: hello.map(|h| h.capabilities.clone()).unwrap_or_default(),
        commit: hello.and_then(|h| h.commit.clone()),
        updates_from: hello.and_then(|h| h.updates_from),
        last_seen: link.last_seen.clone(),
        last_message_at: live.and_then(|v| v.last_message_at.clone()),
        uplink: link.uplink,
        mesh: (link.dials() || link.mode == HostMode::Inbound).then_some(link.mesh),
        through: None,
        route: None,
        role: hello.and_then(|h| h.role),
        status: Some(view.map_or(unseen, |v| v.status)),
        status_reason: view.and_then(|v| v.reason.clone()),
    }
}

pub fn list(app: &App) -> Res<Vec<Host>> {
    let views = connections::views(app);
    let (info, links) = app.read(|t| Ok((about::info(app, t)?, repo::list(t)?)))?;
    let mut all = vec![here(info)];
    all.extend(links.iter().map(|l| entry(l, views.get(&l.id))));
    all.extend(mesh::entries(app)?);
    Ok(all)
}
/// `hub.hosts.watch`: the list, and again whenever it changes.
pub fn watch(app: &App) -> Answer {
    let app = app.clone();
    stream(move |sender| async move {
        let mut changes = connections::changes(&app);
        let mut told: Option<Vec<Host>> = None;
        loop {
            changes.borrow_and_update();
            let now = list(&app);
            if now.as_ref().ok() != told.as_ref() || now.is_err() {
                told = now.as_ref().ok().cloned();
                let failed = now.is_err();
                if sender.send(now.map(|hosts| json!(hosts))).await.is_err() || failed {
                    return;
                }
            }
            if changes.changed().await.is_err() {
                return;
            }
        }
    })
}

fn bare(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}
async fn probe(app: &App, url: &str, token: &str) -> Res<HostInfo> {
    let asked = tokio::time::timeout(Duration::from_secs(10), peer::ask(&app.http, url, token, "host.info", ())).await;
    match asked.map_err(|_| invalid("url", format!("{url} didn't answer in time")))? {
        Ok(info) => serde_json::from_value(info).map_err(|e| invalid("url", format!("can't reach {url}: {e}"))),
        Err(Error::Unauthorized | Error::Forbidden { .. }) => Err(invalid("token", format!("{url} refused the token"))),
        Err(e) => Err(invalid("url", format!("can't reach {url}: {e}"))),
    }
}
/// Dials a link as it is kept now.
fn dial(app: &App, id: &str) -> Res<Link> {
    let link = app.read(|t| repo::get(t, id))?.ok_or_else(|| not_found("host", id))?;
    connections::start(app, link.clone());
    Ok(link)
}

pub async fn add(app: &App, url: &str, token: &str) -> Res<Host> {
    let (url, token) = (bare(url), token.trim());
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    if rest.is_none_or(|r| r.starts_with('/') || r.is_empty() || r.contains(char::is_whitespace)) {
        return Err(invalid("url", "enter the host's URL, as http(s)://host:port"));
    }
    if token.is_empty() {
        return Err(invalid("token", "enter the host's board token"));
    }
    let info = probe(app, url, token).await?;
    if info.host_id == app.identity.host_id {
        return Err(invalid("url", "that's this host"));
    }
    let link =
        Link { id: info.host_id, name: info.host_name, mode: HostMode::Outbound, url: Some(url.to_owned()), token: Some(token.to_owned()), ..Link::default() };
    app.tx(|t| repo::upsert(t, &link))?;
    Ok(entry(&dial(app, &link.id)?, None))
}

pub async fn add_ssh(app: &App, asked: &AddSshHost) -> Res<HubHostsAddSshAnswer> {
    let target = ssh::check_target(&asked.target)?;
    let port = |given: Option<i64>, or: u16| match given {
        None => Ok(or),
        Some(p) => u16::try_from(p).ok().filter(|p| *p > 0).ok_or_else(|| invalid("ssh_port", "ports are 1 to 65535")),
    };
    let target = Target { target, ssh_port: port(asked.ssh_port, 22)?, remote_port: port(asked.remote_port, DEFAULT_PORT)? };
    let there = ssh::details(app, &target, true).await?;
    let (id, name) = (there.info.host_id, there.info.host_name);
    if id == app.identity.host_id {
        return Err(invalid("target", "that's this host"));
    }
    let link = Link { id: id.clone(), name: name.clone(), mode: HostMode::Ssh, token: Some(there.token), ssh: Some(target), ..Link::default() };
    app.tx(|t| repo::upsert(t, &link))?;
    dial(app, &id)?;
    Ok(HubHostsAddSshAnswer { id, name, started: there.started })
}

pub fn update(app: &App, change: &HubHostsUpdatePayload) -> Res<()> {
    let id = &change.id;
    let link = app.tx(|t| {
        let link = repo::get(t, id)?.ok_or_else(|| not_found("host", id))?;
        if let Some(name) = change.name.as_deref().and_then(some) {
            t.run("UPDATE links SET name = ? WHERE id = ?", params![name, id])?;
        }
        if let Some(uplink) = change.uplink {
            t.run("UPDATE links SET uplink = ? WHERE id = ?", params![uplink, id])?;
        }
        Ok(link)
    })?;
    let mesh = change.mesh.filter(|m| *m != link.mesh && (link.dials() || link.mode == HostMode::Inbound));
    if let Some(mesh) = mesh {
        app.tx(|t| t.run("UPDATE links SET mesh = ? WHERE id = ?", params![mesh, id]))?;
        // It is connected anew, for what it may see now.
        if link.dials() {
            dial(app, id)?;
        } else if connections::live(app, id).is_ok() {
            connections::stop(app, id);
        }
    }
    connections::touch(app);
    Ok(())
}

pub fn remove(app: &App, id: &str) -> Res<()> {
    connections::stop(app, id);
    app.tx(|t| if repo::delete(t, id)? { configs::emit_changed(app, t) } else { Ok(()) })?;
    connections::touch(app);
    Ok(())
}

/// `hub.hosts.join`: what a host is started with to dial in to this one.
pub fn join(app: &App, url: &str) -> JoinInfo {
    let hub = &app.identity.hub_token;
    JoinInfo { hub_token: hub.clone(), host_token: app.identity.token.clone(), command: format!("huntaway serve --hub {} --hub-token {hub}", bare(url)) }
}

/// `link.hello`: a host says who it is, and is told who this one is.
pub fn greet(app: &App, theirs: &LinkHello) -> Res<LinkHello> {
    if theirs.host_id == app.identity.host_id {
        return Err(link_refused("that's this host"));
    }
    super::hello(app)
}

/// Has a linked host run what this one does.
pub async fn push_update(app: &App, id: &str) -> Res<UpdateResult> {
    if id == app.identity.host_id {
        return Err(invalid("id", "use Rebuild & restart for this host"));
    }
    let live = connections::live(app, id)?;
    let fail = |reason: &str| unavailable(&format!("host {}", live.hello.name), reason);
    let request = update::request_for(app, live.hello.commit.as_deref()).await?;
    live.call(app, "admin.update", request).await.map_err(|e| match e {
        Error::Unauthorized => fail("it didn't accept this hub's token for it; link it again"),
        Error::Forbidden { .. } => fail("it didn't let this hub update it"),
        e if peer::tag(&e) == "RpcClientError" => fail("the connection to it broke during the update"),
        e => e,
    })
}
