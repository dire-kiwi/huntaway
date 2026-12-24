//! The computers of the board: adding, naming and updating them (`HostsPanel` of apps/web/src/components/settings/panels.tsx
//! and hosts/{HostRow,hub}).

use std::collections::HashMap;
use std::time::Duration;

use huntaway_client::logic::hosts::{Offer, Standing, cluster, is_access, mode_label, offer, short, standing};
use huntaway_client::logic::kanban::{can_run_agents, time_ago};
use huntaway_client::model::{Host, Session};
use rune::tok::TextStyle;
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::server::Status;
use super::{Dialog, Heading, act, busy, change, faint, help, open, panel as page, refused, shut, warning};
use crate::confirm::{self, Confirm};
use crate::page::Page;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// A host that hasn't come back from its update after so long isn't waited for.
const GIVE_UP: i64 = 30 * 60_000;
const PORT: u16 = 7879;

/// A host's update, as far as it has come.
#[derive(Clone, Debug, Default)]
pub struct Update {
    phase: Option<String>,
    error: Option<String>,
    up_to_date: bool,
    offer: Offer,
    /// The start of the server that is to end.
    boot: Option<String>,
    /// It has what it needs: it is looked at until it is back.
    sent: bool,
    since: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum How {
    #[default]
    Ssh,
    Url,
}

/// What is written of a host to add.
#[derive(Default)]
pub struct Add {
    how: How,
    target: TextEdit,
    ssh_port: TextEdit,
    bin: TextEdit,
    port: TextEdit,
    url: TextEdit,
    token: TextEdit,
}

#[derive(Default)]
pub struct Ui {
    updates: HashMap<String, Update>,
    naming: Option<(String, TextEdit)>,
    add: Add,
    /// The token of the other way round is shown.
    reveals: bool,
}

fn local(s: &State) -> Option<&Host> {
    s.board.hosts.iter().find(|h| h.local)
}

fn hub(s: &State) -> String {
    s.board.local_host_id.clone().unwrap_or_default()
}

/// The commit that hosts are updated to: what this board's checkout has, or what its server runs.
fn target(s: &State) -> Option<String> {
    let status = s.read_as::<Status>(&hub(s), "admin.status", Value::Null, None);
    let source = status.is().filter(|st| st.source_dir.is_some()).and_then(|st| st.source_commit.clone());
    source.or_else(|| local(s).and_then(|h| h.commit.clone()))
}

fn update(s: &mut State, ids: &[String]) {
    let (Some(client), to) = (s.client.clone(), target(s)) else { return };
    let here = hub(s);
    for id in ids {
        let Some(h) = s.host(id).cloned() else { continue };
        let going = s.settings.hosts.updates.get(id).is_some_and(|u| u.phase.is_some());
        let offer = offer(&h, local(s), to.as_deref());
        if going || !offer.can {
            continue;
        }
        s.settings.hosts.updates.insert(id.clone(), Update { phase: Some("starting".into()), offer, ..Update::default() });
        let (id, hub) = (id.clone(), here.clone());
        if h.connected {
            // Which start of its server is to end, so that the next can be told from it.
            s.when(client.call(&h.id, "admin.status", Value::Null), move |s, answer, _| {
                let boot = answer.ok().and_then(|st| st["boot_id"].as_str().map(str::to_owned));
                push(s, &hub, &id, boot);
            });
        } else {
            push(s, &hub, &id, None);
        }
    }
}

fn push(s: &mut State, hub: &str, id: &str, boot: Option<String>) {
    let Some(client) = s.client.clone() else { return };
    let id = id.to_owned();
    s.when(client.call(hub, "hub.hosts.pushUpdate", json!({ "id": id })), move |s, answer, _| {
        let Some(u) = s.settings.hosts.updates.get_mut(&id) else { return };
        u.boot = boot;
        match answer {
            Err(why) => *u = Update { error: Some(why.text), ..Update::default() },
            Ok(it) if it["up_to_date"] == true => *u = Update { up_to_date: true, ..Update::default() },
            Ok(_) => u.sent = true,
        }
        s.reread(&["admin.status"]);
    });
}

/// Looks at the hosts that are updating, whichever page is shown.
pub fn follow(s: &mut State, now: i64) -> bool {
    let mut changed = false;
    let ids: Vec<String> = s.settings.hosts.updates.iter().filter(|(_, u)| u.sent).map(|(id, _)| id.clone()).collect();
    for id in ids {
        let got = s.read_as::<Status>(&id, "admin.status", Value::Null, Some(Duration::from_millis(1500)));
        let listed = s.host(&id).cloned();
        let live = matches!(s.board.sessions.get(&id), Some(Session::Live));
        let Some(u) = s.settings.hosts.updates.get_mut(&id) else { continue };
        if u.since == 0 {
            u.since = now;
        }
        let st = got.is();
        let job = st.and_then(|st| st.restart.as_ref());
        let restarted = match &u.boot {
            Some(boot) => st.is_some_and(|st| st.boot_id != *boot),
            None => live && st.is_some_and(|st| st.restart.is_none()),
        };
        let next = if listed.is_none() || listed.is_some_and(|h| u.offer.is_on(&h)) || restarted {
            Some(Update::default())
        } else if now - u.since > GIVE_UP {
            Some(Update { error: Some("it hasn't come back after 30 minutes".into()), ..Update::default() })
        } else if let Some(job) = job.filter(|j| live && j.failed()) {
            Some(Update { error: Some(job.error.clone().unwrap_or_else(|| "update failed".into())), ..Update::default() })
        } else {
            let phase = if live { job.map(|j| j.phase.clone()) } else { Some("restarting".into()) };
            if let Some(phase) = phase.filter(|p| u.phase.as_ref() != Some(p)) {
                u.phase = Some(phase);
                changed = true;
            }
            None
        };
        if let Some(next) = next {
            *u = next;
            changed = true;
        }
    }
    changed
}

/// Which version a host has, and what it can be updated to.
pub fn version(s: &State, h: &Host) -> Option<El> {
    let outdated = h.status == "needs_update";
    if h.version.is_none() && !outdated {
        return None;
    }
    let to = target(s);
    let here = local(s);
    let offer = offer(h, here, to.as_deref());
    let idle = Update::default();
    let u = s.settings.hosts.updates.get(&h.id).unwrap_or(&idle);
    let mut parts = Vec::new();
    if let Some(v) = &h.version {
        let protocol = h.protocol.map_or_else(String::new, |p| format!(" · protocol {p}"));
        let commit = h.commit.as_ref().map_or_else(String::new, |c| format!(" · {}", short(c)));
        parts.push(text(format!("v{v}{protocol}{commit}")).font(TextStyle::new(11.0, 400.0).mono()).color(theme::faint()));
    }
    let ours = here.and_then(|l| l.commit.as_ref());
    if outdated {
        parts.push(ui::tag("Needs an update", theme::amber(), theme::amber().alpha(0.12)).help("It speaks another protocol than this board. Update it."));
    } else if let Some(ours) = ours.filter(|c| !h.local && h.commit.as_ref().is_some_and(|had| had != *c)) {
        parts.push(text(format!("differs from this board ({})", short(ours))).font(type_::FAINT).color(theme::amber()));
    }
    if let Some(phase) = &u.phase {
        let said = text(format!("{}…", phase.replace('_', " "))).role("status").font(type_::FAINT).color(theme::accent());
        parts.push(row().key("phase").items_center().gap(5.0).child(ui::spinner(11.0, theme::accent())).child(said));
    } else if offer.can {
        let ids: Vec<String> = cluster(h, &s.board.hosts, here, to.as_deref()).iter().map(|h| h.id.clone()).collect();
        let all = if ids.len() > 1 { format!(" · all {} hosts", ids.len()) } else { String::new() };
        let to = offer.to.as_deref().unwrap_or("?");
        let title = if offer.release { format!("Update to v{to}{all}") } else { format!("Update to {}{all}", short(to)) };
        let what = if offer.release {
            "The host downloads this release and restarts onto it. Agents keep running."
        } else {
            "Sends this board's code to the host, which rebuilds and restarts. Agents keep running."
        };
        let button = ui::button(format!("host/{}/update", h.id), &title, Kind::Secondary, Look::default()).h(22.0).help(what);
        parts.push(button.on_press(move |s: &mut State| update(s, &ids)));
    }
    if u.up_to_date && u.phase.is_none() {
        parts.push(text("already up to date").font(type_::FAINT).color(theme::faint()));
    }
    let error = u.error.as_deref().map(|why| ui::error_text(&format!("Couldn't update it: {why}")).key("update-error"));
    Some(col().key("version").w_full().gap(4.0).child(row().w_full().flex_wrap().items_center().gap(8.0).children(parts)).children(error))
}

fn name_it(s: &mut State) {
    let Some((id, name)) = s.settings.hosts.naming.take() else { return };
    let name = name.text.trim().to_owned();
    if !name.is_empty() && s.host(&id).is_some_and(|h| h.name != name) {
        let hub = hub(s);
        change(s, format!("host/{id}/rename"), &hub, "hub.hosts.update", json!({ "id": id, "name": name }), &[]);
    }
}

pub fn remove(s: &mut State, h: &Host) {
    let gone = h.id.clone();
    let asked = Confirm {
        title: format!("Remove {}", h.name),
        body: format!("Remove {} from this board? Its projects, threads and agents stay on that host.", h.name),
        does: "Remove from board",
        host: hub(s),
        method: "hub.hosts.remove",
        payload: json!({ "id": h.id }),
        then: Box::new(move |s, _| {
            if s.page == Page::Host(gone.clone()) {
                s.page = Page::Settings(super::Tab::Hosts);
            }
        }),
    };
    confirm::ask(s, asked);
}

/// Something of a host's link that is on or off.
fn allows(s: &State, h: &Host, what: &'static str, label: &str, on: bool, said: &'static str) -> El {
    let key = format!("host/{}/{what}", h.id);
    let (id, hub, at) = (h.id.clone(), hub(s), key.clone());
    let switch = form::switch(key.clone(), label, on, true).disabled(busy(s, &key)).on_press(move |s: &mut State| {
        let mut payload = json!({ "id": id });
        payload[what] = json!(!on);
        change(s, at.clone(), &hub, "hub.hosts.update", payload, &[]);
    });
    col().key(what).w_full().gap(4.0).child(row().items_center().gap(6.0).child(switch).child(help(label, said))).children(refused(s, &key))
}

fn what_for(s: &State, h: &Host) -> El {
    let key = format!("host/{}/role", h.id);
    let (id, at) = (h.id.clone(), key.clone());
    let now = if is_access(h) { "access" } else { "projects" };
    let lines = form::lines(&[("projects", "Projects"), ("access", "Access only")]);
    let select = form::select(&key, &format!("What {} is for", h.name), lines, now, move |s, to| {
        change(s, at.clone(), &id, "host.updateSettings", json!({ "patch": { "role": to } }), &[]);
    });
    let said = "A host for projects holds projects and runs their agents. A host for access only is a way in to the board, like a public hub: it isn't offered for new projects. With settings sync on, its settings, skills and MCP servers are kept the same as the other hosts' either way.";
    let line = row()
        .items_center()
        .gap(6.0)
        .child(text("For").font(type_::SMALL).color(theme::faint()))
        .child(select.h(26.0).w(130.0).disabled(busy(s, &key)))
        .child(help("What this host is for", said));
    col().key("role").w_full().gap(4.0).child(line).children(refused(s, &key))
}

fn card(s: &State, h: &Host) -> El {
    let (said, how) = standing(h);
    let ink = match how {
        Standing::Well => theme::green(),
        Standing::Waiting => theme::amber(),
        Standing::Bad => theme::red(),
    };
    let naming = s.settings.hosts.naming.as_ref().filter(|(id, _)| *id == h.id);
    let name = match naming {
        Some((_, edit)) => form::input("host/name", "Host name", "", edit)
            .h(30.0)
            .on_edit_opt(|s: &mut State| s.settings.hosts.naming.as_mut().map(|(_, edit)| edit))
            .on_submit(|s: &mut State, _: &mut Tx| name_it(s))
            .on_input_key(|s: &mut State, k: &KeyEvent, _: &mut Tx| {
                let leaves = k.key == Key::Escape;
                if leaves {
                    s.settings.hosts.naming = None;
                }
                leaves
            })
            .on_focus_change(|s: &mut State, on: bool, _: &mut Tx| {
                if !on {
                    name_it(s);
                }
            }),
        None => row()
            .key("name")
            .items_center()
            .gap(8.0)
            .child(text(h.name.clone()).font(TextStyle::new(13.5, 500.0)).color(theme::fg()))
            .child(row().role("img").label(said).help(said).child(ui::dot(7.0, ink))),
    };
    let away = how != Standing::Well && !h.local;
    let mut words = match h.through.as_ref().filter(|_| h.mode == "mesh").and_then(|id| s.host(id)) {
        Some(through) => format!("through {}", through.name),
        None => mode_label(h).to_owned(),
    };
    words.extend(h.url.iter().map(|u| format!(" · {u}")));
    if away {
        words.push_str(&format!(" · {}", said.to_lowercase()));
        words.extend(h.status_reason.iter().map(|why| format!(": {why}")));
    }
    if let Some(at) = h.last_seen.as_ref().filter(|_| !h.connected) {
        words.push_str(&format!(" · last seen {}", time_ago(at, s.now)));
    }
    if h.connected && h.agents == Some(false) {
        words.push_str(" · board only (can't run agents)");
    }
    let rename = format!("host/{}/rename", h.id);
    let mut body = vec![name, faint(words).key("about")];
    body.extend(version(s, h));
    body.extend(refused(s, &rename));
    if h.connected {
        body.push(what_for(s, h));
    }
    if let Some(on) = h.mesh {
        body.push(allows(s, h, "mesh", &format!("Let {} reach this board", h.name), on, "On, its board shows this host and the hosts it reaches, and their projects, as this board shows its, and settings sync (skills and MCP servers too) reaches the hosts beyond it. Off, only this host reaches it.\nA host that dials in does so with the hub token, which any host given it holds, so one that dials in for the first time starts with this off, and any host given that token could claim to be it while it is away. Off, settings don't sync with it either, nor through it."));
    }
    let linked = !h.local && !matches!(h.mode.as_str(), "mesh" | "reverse" | "hub");
    if linked && (h.uplink || h.connected) {
        body.push(allows(s, h, "uplink", "Let this host's agents use this board", h.uplink, "Agents there, in the profiles whose assistant runs there, can list, read, create and change this board's projects and tasks (and its other hosts'), with the access that profile has here. Off, they only see their own host's board and the hosts it links.\nA host that dials in is known only by the id it gives with the hub token: any host given that token could claim to be it. A host linked over SSH or by URL can't be stood in for."));
        if h.uplink && h.mode == "inbound" {
            body.push(warning("It dials in, so any host given the hub token could claim to be it.").key("claims"));
        }
    }
    let (id, it) = (h.id.clone(), h.clone());
    let mut right = vec![
        ui::button(format!("host/{}/configure", h.id), "Configure", Kind::Secondary, Look::default())
            .on_press(move |s: &mut State| s.visit(Page::Host(id.clone()))),
    ];
    if !h.local && h.mode != "mesh" {
        let (id, name) = (h.id.clone(), h.name.clone());
        let look = Look { busy: busy(s, &rename), ..Look::default() };
        right.push(ui::button(rename, "Rename", Kind::Ghost, look).on_press(move |s: &mut State, tx: &mut Tx| {
            s.settings.acts.remove(&format!("host/{id}/rename"));
            s.settings.hosts.naming = Some((id.clone(), TextEdit::new(&name)));
            tx.focus_when_shown("host/name", true);
        }));
        right.push(
            ui::icon_button(format!("host/{}/remove", h.id), &format!("Remove {}", h.name), &icons::TRASH_2, 28.0)
                .on_press(move |s: &mut State| remove(s, &it)),
        );
    }
    let mark = row().h(20.0).items_center().child(ui::icon(&icons::SERVER, 15.0, theme::muted()));
    row()
        .key(format!("host/{}", h.id))
        .role("group")
        .label(h.name.clone())
        .w_full()
        .items_start()
        .gap(12.0)
        .padding(14.0)
        .radius(10.0)
        .border(1.0, theme::line())
        .child(mark)
        .child(col().key("words").w(0.0).grow(1.0).gap(6.0).children(body))
        .children(right)
}

/// `FoundHost` in packages/contracts/src/rpc/network.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Found {
    host_id: Option<String>,
    name: String,
    url: String,
    /// `lan`, `tailscale` or `mesh`.
    via: String,
    through: Option<String>,
    version: Option<String>,
    linked: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Nearby {
    tailscale: bool,
    hosts: Vec<Found>,
}

fn begin_add(s: &mut State, url: Option<&str>, tx: &mut Tx) {
    let how = if url.is_some() { How::Url } else { How::Ssh };
    let port = TextEdit::new(PORT.to_string());
    s.settings.hosts.add = Add { how, ssh_port: TextEdit::new("22"), port, url: TextEdit::new(url.unwrap_or("http://")), ..Add::default() };
    for key in ["hosts/add/ssh", "hosts/add/url"] {
        s.settings.acts.remove(key);
    }
    open(s, Dialog::AddHost);
    tx.focus_when_shown(if url.is_some() { "add/token" } else { "add/target" }, true);
}

fn nearby(s: &State) -> El {
    let hub = hub(s);
    let got = s.read_as::<Nearby>(&hub, "hub.hosts.discover", Value::Null, None);
    let searching = matches!(got, Got::Asking) || s.reads.renews("hub.hosts.discover");
    let on_tailscale = got.is().is_some_and(|n| n.tailscale);
    let place = if on_tailscale { "on this network or Tailscale" } else { "on this network" };
    let title = if searching { "Searching…" } else { "Search again" };
    let look = Look { icon: Some(&icons::REFRESH_CW), busy: searching, disabled: false };
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::RADAR, 14.0, theme::muted()))
        .child(text("Nearby hosts").font(TextStyle::new(13.0, 500.0)).color(theme::fg()))
        .child(help("Nearby hosts", "Hosts found on this network or Tailscale, or linked from the hosts linked here, that aren't on this board yet. A host answers when it listens beyond localhost (not --host 127.0.0.1); on Tailscale, one on its default port is found whatever its version."))
        .child(spacer().key("space"))
        .child(ui::button("hosts/search", title, Kind::Ghost, look).on_press(|s: &mut State| s.reread(&["hub.hosts.discover"])));
    let known = |f: &Found| f.linked || s.board.hosts.iter().any(|h| f.host_id.as_ref() == Some(&h.id) || h.url.as_ref() == Some(&f.url));
    let line = |f: &Found| {
        let via = match f.via.as_str() {
            "mesh" => format!("Linked from {}", f.through.as_deref().unwrap_or("a linked host")),
            "tailscale" => "Tailscale".into(),
            _ => "LAN".into(),
        };
        let version = f.version.as_ref().map_or_else(String::new, |v| format!(" · v{v}"));
        let url = f.url.clone();
        let link = ui::button(format!("hosts/link/{}", f.url), "Link", Kind::Secondary, Look::default())
            .on_press(move |s: &mut State, tx: &mut Tx| begin_add(s, Some(&url), tx));
        let name = text(f.name.clone()).font(type_::NAV).color(theme::fg());
        super::entry_line(f.url.clone(), name, Some(faint(format!("{via} · {}{version}", f.url))), vec![link]).px(0.0).py(4.0)
    };
    let body = match &got {
        Got::Asking => Vec::new(),
        Got::Refused(why) => vec![ui::error_text(&format!("Couldn't search: {why}"))],
        Got::Is(all) => {
            let new: Vec<El> = all.hosts.iter().filter(|f| !known(f)).map(line).collect();
            if new.is_empty() { vec![faint(format!("No other hosts found {place}, or linked from the hosts linked here."))] } else { new }
        }
    };
    form::section("nearby").children([head]).children(body)
}

/// Which host a scratch task runs on, when this one runs no agents.
fn scratch(s: &State) -> Option<El> {
    let here = local(s).filter(|h| !can_run_agents(h))?;
    let others: Vec<&Host> = s.board.hosts.iter().filter(|h| !h.local && can_run_agents(h)).collect();
    if others.is_empty() {
        return None;
    }
    let picked = here.settings.scratch_host.clone().unwrap_or_default();
    let mut lines = vec![(String::new(), "Automatic (first available host)".to_owned())];
    lines.extend(others.iter().map(|h| (h.id.clone(), h.name.clone())));
    if !lines.iter().any(|(id, _)| *id == picked) {
        lines.push((picked.clone(), "Unavailable host".into()));
    }
    let id = here.id.clone();
    let select = form::select("hosts/scratch", "Scratch task host", lines, &picked, move |s, to| {
        let to = if to.is_empty() { Value::Null } else { to.into() };
        change(s, "hosts/scratch", &id, "host.updateSettings", json!({ "patch": { "scratch_host": to } }), &[]);
    });
    let hint = "This board can't run agents, so new scratch tasks (which are in no project) run on this host.";
    Some(form::section("scratch").child(form::field("Scratch task host", Some(hint), select.w(280.0))).children(refused(s, "hosts/scratch")))
}

pub fn panel(s: &State) -> El {
    let join = Look { icon: Some(&icons::KEY_ROUND), ..Look::default() };
    let add = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let heading = Heading {
        title: "Hosts",
        about: "The machines whose projects and agents this board shows.".into(),
        help: Some(
            "Each host keeps its own projects, tasks and agent threads. Any other board linked to a host sees the same data.\nConfigure opens a host's page: its agent defaults, agent configs, profiles, terminal tools and server.",
        ),
        right: vec![
            ui::button("hosts/join", "Connect from elsewhere", Kind::Ghost, join).on_press(|s: &mut State| {
                s.settings.hosts.reveals = false;
                open(s, Dialog::Join);
            }),
            ui::button("hosts/add", "Add host", Kind::Secondary, add).on_press(|s: &mut State, tx: &mut Tx| begin_add(s, None, tx)),
        ],
    };
    let hosts = s.board.hosts.iter().map(|h| card(s, h));
    page(heading, vec![col().key("hosts").w_full().gap(8.0).children(hosts).child(nearby(s)).children(scratch(s))])
}

/// Something to copy whole.
fn copied(key: &'static str, label: &str, said: &str, hides: Option<bool>) -> El {
    let shown = if hides == Some(true) { "•".repeat(24) } else { said.to_owned() };
    let words = text(shown).font(form::MONO).color(theme::fg()).w(0.0).grow(1.0).truncate().selectable(hides != Some(true));
    let field = row().w(0.0).grow(1.0).h(32.0).px(10.0).items_center().radius(8.0).fill(theme::panel2()).border(1.0, theme::line()).label(label).child(words);
    let reveal = hides.map(|hides| {
        ui::button(format!("{key}/reveal"), if hides { "Reveal" } else { "Hide" }, Kind::Secondary, Look::default())
            .on_press(|s: &mut State| s.settings.hosts.reveals = !s.settings.hosts.reveals)
    });
    let whole = said.to_owned();
    let look = Look { icon: Some(&icons::COPY), busy: false, disabled: said.is_empty() };
    let copy = ui::button(format!("{key}/copy"), "Copy", Kind::Secondary, look).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(whole.clone()));
    row().w_full().items_center().gap(8.0).child(field).children(reveal).child(copy)
}

fn number(edit: &TextEdit, or: u16) -> u16 {
    edit.text.trim().parse().ok().filter(|n| *n > 0).unwrap_or(or)
}

/// What the machine is to run, and the line that lets this board in to it.
fn setup_of(add: &Add, key: Option<&str>) -> (String, String) {
    let bin = add.bin.text.trim();
    let bin = if bin.is_empty() { "/path/to/huntaway" } else { bin };
    let port = number(&add.port, PORT);
    let line =
        key.map_or_else(String::new, |key| format!("restrict,port-forwarding,permitopen=\"127.0.0.1:{port}\",command=\"{bin} ssh-host --port {port}\" {key}"));
    (format!("{bin} install-service --host 127.0.0.1 --port {port}"), line)
}

fn can_add(add: &Add) -> bool {
    match add.how {
        How::Ssh => add.target.text.contains('@'),
        How::Url => !add.token.text.trim().is_empty() && add.url.text.trim().len() >= 10,
    }
}

fn send(s: &mut State) {
    let (add, hub) = (&s.settings.hosts.add, hub(s));
    if !can_add(add) {
        return;
    }
    let said = |edit: &TextEdit| edit.text.trim().to_owned();
    let (key, method, payload) = match add.how {
        How::Ssh => {
            let payload = json!({ "target": said(&add.target), "ssh_port": number(&add.ssh_port, 22), "remote_port": number(&add.port, PORT) });
            ("hosts/add/ssh", "hub.hosts.addSsh", payload)
        }
        How::Url => ("hosts/add/url", "hub.hosts.add", json!({ "url": said(&add.url), "token": said(&add.token) })),
    };
    act(s, key, &hub, method, payload, |s, answer, _| {
        if answer.is_some() {
            s.settings.hosts.add = Add::default();
            shut(s, &Dialog::AddHost);
            s.reread(&["hub.hosts.discover"]);
        }
    });
}

pub fn add_view(s: &State) -> El {
    let add = &s.settings.hosts.add;
    let mono = |el: El| el.on_submit(|s: &mut State, _: &mut Tx| send(s));
    let pair = |wide: El, narrow: El| row().w_full().items_start().gap(10.0).child(wide.w(0.0).grow(3.0)).child(narrow.w(0.0).grow(1.0));
    let ways = [("ssh", "Over SSH"), ("url", "By URL and token")];
    let now = if add.how == How::Ssh { "ssh" } else { "url" };
    let how = form::segments("add/how", "How to reach it", &ways, now, |s, id| s.settings.hosts.add.how = if id == "ssh" { How::Ssh } else { How::Url });
    let mut body = vec![row().key("how").child(how)];
    let key = if add.how == How::Ssh { "hosts/add/ssh" } else { "hosts/add/url" };
    if add.how == How::Ssh {
        let public = s.read(&hub(s), "hub.hosts.sshKey", Value::Null, None);
        let public_key = public.value().and_then(|v| v["public_key"].as_str());
        let (service, line) = setup_of(add, public_key);
        let target = form::input("add/target", "SSH target", "user@host", &add.target).on_edit(|s: &mut State| &mut s.settings.hosts.add.target);
        let ssh_port = form::input("add/ssh-port", "SSH port", "22", &add.ssh_port).on_edit(|s: &mut State| &mut s.settings.hosts.add.ssh_port);
        let bin = form::input("add/bin", "huntaway on that machine", "/home/you/huntaway/apps/server/bin/huntaway", &add.bin)
            .on_edit(|s: &mut State| &mut s.settings.hosts.add.bin);
        let port = form::input("add/port", "Host port", "7879", &add.port).on_edit(|s: &mut State| &mut s.settings.hosts.add.port);
        body.extend([
            ui::prose("This board connects to huntaway running on the machine through an SSH tunnel. The host only listens on that machine's localhost, and its agents keep running if the connection drops.").key("about"),
            pair(form::field("SSH target", None, mono(target)), form::field("SSH port", None, mono(ssh_port))).key("where"),
            pair(
                form::field("huntaway on that machine", Some("Absolute path: a release's huntaway, or apps/server/bin/huntaway in a checkout that has built ia-shim."), mono(bin)),
                form::field("Host port", None, mono(port)),
            )
            .key("what"),
            form::field(
                "Start the host on that machine",
                Some("On Linux, this runs it as a user systemd service, started at boot (its page here can install one later too). Elsewhere, keep huntaway serve --host 127.0.0.1 running."),
                copied("add/service", "The command that starts the host", &service, None),
            ),
            form::field(
                "Add this line to ~/.ssh/authorized_keys on that machine",
                Some("The key can only run huntaway ssh-host and forward to the host's port."),
                copied("add/line", "The line of authorized_keys", &line, None),
            ),
        ]);
        if let Got::Refused(why) = s.read_as::<Value>(&hub(s), "hub.hosts.sshKey", Value::Null, None) {
            body.push(ui::error_text(&why).key("no-key"));
        }
    } else {
        let url = form::input("add/url", "URL", "http://buildbox:7879", &add.url).on_edit(|s: &mut State| &mut s.settings.hosts.add.url);
        let token = form::input("add/token", "Token", "", &add.token).on_edit(|s: &mut State| &mut s.settings.hosts.add.token);
        body.extend([
            ui::prose(
                "For a host that's already running and reachable from this board, e.g. over Tailscale. Get its token with huntaway token on that machine.",
            )
            .key("about"),
            form::field("URL", None, mono(url)),
            form::field("Token", None, mono(token).secure()),
        ]);
    }
    body.extend(refused(s, key));
    let running = busy(s, key);
    let title = match (add.how, running) {
        (How::Ssh, true) => "Connecting…",
        (How::Ssh, false) => "Connect",
        (How::Url, _) => "Add host",
    };
    let look = Look { icon: None, busy: running, disabled: !can_add(add) };
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("add/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("add/go", title, Kind::Primary, look).on_press(send));
    ui::dialog("add-host", "Add a host", 640.0, body, foot, State::close_over)
}

pub fn join_view(s: &State) -> El {
    let payload = json!({ "url": s.link.url.trim_end_matches('/') });
    let got = s.read(&hub(s), "hub.hosts.join", payload, None);
    let of = |what: &str| got.value().and_then(|v| v[what].as_str()).unwrap_or_default().to_owned();
    let title = |said: &str| text(said.to_owned()).font(TextStyle::new(13.0, 500.0)).color(theme::fg());
    let away = col()
        .key("away")
        .w_full()
        .gap(6.0)
        .child(title("A host that can't be reached directly"))
        .child(faint("Run this on it. It dials out to this board, so it needs no open ports. Swap in an address it can reach this machine on."))
        .child(copied("join/command", "The command that joins this board", &of("command"), None));
    let other = col()
        .key("other")
        .w_full()
        .gap(6.0)
        .child(title("Another board using this host"))
        .child(faint("In that board's Settings → Hosts → Add host, enter this machine's URL and token:"))
        .child(copied("join/token", "This host's token", &of("host_token"), Some(!s.settings.hosts.reveals)));
    let mut body = vec![away, other];
    if let crate::reads::Answer::Got(answer) = &got
        && let Err(why) = answer.as_ref()
    {
        body.push(ui::error_text(&why.text).key("refused"));
    }
    body.push(faint("These tokens give full control of agents on this machine; share them only over a trusted network.").key("care"));
    let foot = row().w_full().justify_end().child(ui::button("join/close", "Close", Kind::Secondary, Look::default()).on_press(State::close_over));
    ui::dialog("join", "Connect hosts and boards", 640.0, body, foot, State::close_over)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_is_told_what_to_run_and_whom_to_let_in() {
        let mut add = Add { port: TextEdit::new("8080"), ..Add::default() };
        let (service, line) = setup_of(&add, None);
        assert_eq!((service.as_str(), line.as_str()), ("/path/to/huntaway install-service --host 127.0.0.1 --port 8080", ""));
        (add.bin, add.port) = (TextEdit::new(" /opt/huntaway "), TextEdit::new("no"));
        let (_, line) = setup_of(&add, Some("ssh-ed25519 AAAA"));
        assert_eq!(line, "restrict,port-forwarding,permitopen=\"127.0.0.1:7879\",command=\"/opt/huntaway ssh-host --port 7879\" ssh-ed25519 AAAA");
    }

    #[test]
    fn a_host_needs_an_address_and_what_lets_one_in() {
        let mut add = Add { target: TextEdit::new("box"), ..Add::default() };
        assert!(!can_add(&add));
        add.target = TextEdit::new("me@box");
        assert!(can_add(&add));
        (add.how, add.url) = (How::Url, TextEdit::new("http://box:7879"));
        assert!(!can_add(&add));
        add.token = TextEdit::new("secret");
        assert!(can_add(&add));
    }
}
