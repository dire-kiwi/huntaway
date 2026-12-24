//! A host's own page: what its agents start with, its tools, its server and what else it is set to
//! (apps/web/src/components/settings/HostPage.tsx and hosts/hostRows.tsx).

use std::time::Duration;

use huntaway_client::logic::hosts::{megabytes, mode_label, sync_label, sync_value};
use huntaway_client::logic::kanban::{can_run_agents, time_ago};
use huntaway_client::logic::models::{ALIASES, EFFORTS};
use huntaway_client::logic::modes::MODES;
use huntaway_client::logic::sidebar::host_has;
use huntaway_client::model::{Host, TerminalTool};
use rune::tok::TextStyle;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Tab, act, bar, busy, change, faint, going, link, part, refused};
use crate::confirm::{self, Confirm};
use crate::page::Page;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

#[derive(Clone, Debug, Default)]
pub struct Tool {
    id: String,
    name: TextEdit,
    command: TextEdit,
}

/// What is written on a host's page and not saved, with the host it is of.
#[derive(Default)]
pub struct Ui {
    of: String,
    /// A model that isn't one of the names.
    model: Option<TextEdit>,
    proxy: Option<TextEdit>,
    tools: Option<Vec<Tool>>,
    /// What the desktop's driver said of itself when it was last checked.
    checked: Option<String>,
}

/// What is written of `host`; what was of another is forgotten.
fn ui_of<'a>(s: &'a mut State, host: &str) -> &'a mut Ui {
    let ui = &mut s.settings.host;
    if ui.of != host {
        *ui = Ui { of: host.to_owned(), ..Ui::default() };
    }
    ui
}

fn written<'a>(s: &'a State, host: &str) -> Option<&'a Ui> {
    Some(&s.settings.host).filter(|ui| ui.of == host)
}

fn set(s: &mut State, key: &str, host: &str, patch: Value) {
    change(s, key, host, "host.updateSettings", json!({ "patch": patch }), &[]);
}

const OTHER: &str = "\u{0}other";

fn defaults(s: &State, h: &Host) -> El {
    let had = &h.settings;
    let one = |what: &'static str, label: &str, now: Option<&String>, none: &str, lines: Vec<(String, String)>| {
        let id = h.id.clone();
        let all = std::iter::once((String::new(), none.to_owned())).chain(lines).collect();
        let select = form::select(&format!("host/default/{what}"), label, all, now.map_or("", String::as_str), move |s, to| {
            if to == OTHER {
                let had = s.host(&id).and_then(|h| h.settings.default_model.clone()).unwrap_or_default();
                ui_of(s, &id).model = Some(TextEdit::new(had));
            } else {
                ui_of(s, &id).model = None;
                let mut patch = json!({});
                patch[what] = if to.is_empty() { Value::Null } else { to.into() };
                set(s, "host/defaults", &id, patch);
            }
        });
        form::field(label, None, select)
    };
    let own = |all: &[&str]| all.iter().map(|m| ((*m).to_owned(), (*m).to_owned())).collect::<Vec<_>>();
    let mut models: Vec<_> = ALIASES.iter().map(|m| ((*m).to_owned(), format!("{}{} (latest)", m[..1].to_uppercase(), &m[1..]))).collect();
    models.extend(had.default_model.iter().filter(|m| !ALIASES.contains(&m.as_str())).map(|m| (m.clone(), m.clone())));
    models.push((OTHER.into(), "Specific model…".into()));
    let model = match written(s, &h.id).and_then(|ui| ui.model.as_ref()) {
        None => one("default_model", "Model", had.default_model.as_ref(), "Claude's default", models),
        Some(edit) => {
            let (of, to) = (h.id.clone(), h.id.clone());
            let field = form::input("host/model", "Model", "model id, e.g. claude-opus-5-5", edit)
                .on_edit_opt(move |s: &mut State| ui_of(s, &of).model.as_mut())
                .on_submit(move |s: &mut State, _: &mut Tx| save_model(s, &to));
            let (to, off) = (h.id.clone(), h.id.clone());
            let buttons = row()
                .gap(6.0)
                .child(ui::button("host/model/save", "Save", Kind::Primary, Look::default()).on_press(move |s: &mut State| save_model(s, &to)))
                .child(ui::button("host/model/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(move |s: &mut State| ui_of(s, &off).model = None));
            form::field("Model", None, col().w_full().gap(6.0).child(field).child(buttons))
        }
    };
    let modes = MODES.iter().filter(|m| m.0 != "default").map(|m| (m.0.to_owned(), m.1.to_owned())).collect();
    let images = form::lines(&[("antigravity", "Antigravity"), ("gpt_image", "GPT Image (Codex)")]);
    let all = [
        model,
        one("default_effort", "Effort", had.default_effort.as_ref(), "Claude's default", own(&EFFORTS)),
        one("default_permission_mode", "Permission mode", had.default_permission_mode.as_ref().filter(|m| *m != "default"), "Ask (default)", modes),
        one("image_generator", "Image generator", had.image_generator.as_ref(), "Automatic", images),
    ];
    let [a, b, c, d] = all.map(|f| f.w(0.0).grow(1.0));
    let body = form::section("defaults")
        .child(row().key("first").w_full().items_start().gap(12.0).child(a).child(b))
        .child(row().key("second").w_full().items_start().gap(12.0).child(c).child(d))
        .children(refused(s, "host/defaults"));
    part(
        "Agent defaults",
        "For every agent on this host. A model set on a thread, project or profile, an effort set on a thread, or a permission mode set on a thread or project, takes precedence.",
        Vec::new(),
        vec![body],
    )
}

fn save_model(s: &mut State, host: &str) {
    let Some(edit) = ui_of(s, host).model.take() else { return };
    let to = edit.text.trim();
    let had = s.host(host).and_then(|h| h.settings.default_model.as_deref()).unwrap_or_default();
    if to != had {
        let to = if to.is_empty() { Value::Null } else { to.into() };
        set(s, "host/defaults", host, json!({ "default_model": to }));
    }
}

/// `SyncLost` in packages/contracts/src/settingsSync.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Lost {
    value: Value,
    by: String,
    at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Entry {
    name: String,
    value: Value,
    changed_by: String,
    lost: Vec<Lost>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Sync {
    enabled: bool,
    entries: Vec<Entry>,
}

const SYNC: &str = "host/sync";

fn sync(s: &State, h: &Host) -> El {
    let got = s.read_as::<Sync>(&h.id, "settingsSync.get", Value::Null, None);
    let mut body = Vec::new();
    if let Some(it) = got.is() {
        let (id, on) = (h.id.clone(), !it.enabled);
        let switch = form::switch("host/sync/on", "Sync this host's settings", it.enabled, true).disabled(busy(s, SYNC)).on_press(move |s: &mut State| {
            change(s, SYNC, &id, "host.updateSettings", json!({ "patch": { "settings_sync": on } }), &["settingsSync.get"]);
        });
        body.push(row().key("on").child(switch));
        body.push(faint(if it.enabled {
            "A setting changed here goes to the other hosts, and theirs come here. If two hosts change the same setting while one is disconnected, the later change wins and the other value is listed below."
        } else {
            "Off: this host keeps its own settings while the rest of the board shares theirs. Turned on again, it takes the board's values where they differ, and its own are listed here to use instead."
        }));
        let named = |id: &str| s.host(id).map_or_else(|| "another host".to_owned(), |h| h.name.clone());
        let resolve = |key: String, title: &str, payload: Value| {
            let id = h.id.clone();
            let look = Look { disabled: busy(s, SYNC), ..Look::default() };
            ui::button(key, title, Kind::Secondary, look).on_press(move |s: &mut State| {
                change(s, SYNC, &id, "settingsSync.resolve", payload.clone(), &["settingsSync.get"]);
            })
        };
        let said = |words: String| text(words).font(type_::SMALL.lh(17.0)).color(theme::muted()).w(0.0).grow(1.0).wrap();
        let lost: Vec<&Entry> = it.entries.iter().filter(|e| it.enabled && !e.lost.is_empty()).collect();
        if !lost.is_empty() {
            body.push(form::section_title("Overwritten values"));
        }
        for e in lost {
            let is = format!("{} is {}, set on {}", sync_label(&e.name), sync_value(&e.value), named(&e.changed_by));
            let keep = resolve(format!("host/sync/{}/keep", e.name), "Keep", json!({ "name": e.name })).help("Keep the value it has, and drop the others");
            let mut lines = vec![row().key("is").w_full().items_center().gap(8.0).child(said(is)).child(keep)];
            lines.extend(e.lost.iter().enumerate().map(|(i, l)| {
                let at = if l.at.is_empty() { "from before it synced".to_owned() } else { s.zone.date_time(&l.at) };
                let had = said(format!("{} had {} ({at})", named(&l.by), sync_value(&l.value)));
                let take = resolve(format!("host/sync/{}/use/{i}", e.name), "Use this", json!({ "name": e.name, "value": l.value }));
                row().key(format!("had/{i}")).w_full().items_center().gap(8.0).pl(12.0).child(had).child(take)
            }));
            body.push(col().key(format!("lost/{}", e.name)).w_full().gap(4.0).children(lines));
        }
    } else if let Some(why) = got.refused() {
        body.push(ui::error_text(why).key("read"));
    } else {
        body.push(ui::spinner(14.0, theme::faint()));
    }
    body.extend(refused(s, SYNC));
    part(
        "Settings sync",
        "On unless switched off: the board's settings are the same on every host, whichever one you use. The agent defaults, terminal tools, experiments, global skills, MCP servers and skill sources, the profiles themselves with their settings, skill switches and approvals, and agent configs' options sync; profiles and configs are matched by name. A profile removed elsewhere stays on a host where it still has projects or tasks. Folders, logins, tokens, links and the SOCKS proxy stay each host's own.",
        Vec::new(),
        vec![form::section("sync").children(body)],
    )
}

fn saved_tools(tools: &[TerminalTool]) -> Vec<Tool> {
    tools.iter().map(|t| Tool { id: t.id.clone(), name: TextEdit::new(&t.name), command: TextEdit::new(&t.command) }).collect()
}

/// The tools as they are written, or as the host has them.
fn tools_of<'a>(s: &'a mut State, host: &str) -> &'a mut Vec<Tool> {
    let saved = s.host(host).map_or_else(Vec::new, |h| saved_tools(&h.settings.terminal_tools));
    ui_of(s, host).tools.get_or_insert(saved)
}

fn differ(written: &[Tool], saved: &[TerminalTool]) -> bool {
    written.len() != saved.len() || written.iter().zip(saved).any(|(w, h)| w.id != h.id || w.name.text != h.name || w.command.text != h.command)
}

const TOOLS: &str = "host/tools";

fn save_tools(s: &mut State, host: &str) {
    let all = tools_of(s, host).iter().map(|t| (t.id.clone(), t.name.text.trim().to_owned(), t.command.text.trim().to_owned()));
    let all: Vec<Value> = all
        .filter(|(_, name, command)| !name.is_empty() || !command.is_empty())
        .map(|(id, name, command)| json!({ "id": id, "name": name, "command": command }))
        .collect();
    let of = host.to_owned();
    act(s, TOOLS, host, "host.updateSettings", json!({ "patch": { "terminal_tools": all } }), move |s, answer, _| {
        if answer.is_some() {
            ui_of(s, &of).tools = None;
        }
    });
}

fn tools(s: &State, h: &Host) -> El {
    let saved = saved_tools(&h.settings.terminal_tools);
    let draft = written(s, &h.id).and_then(|ui| ui.tools.as_ref());
    let shown = draft.unwrap_or(&saved);
    let changed = draft.is_some_and(|d| differ(d, &h.settings.terminal_tools));
    let one = |(i, t): (usize, &Tool)| {
        let (a, b, to, gone) = (h.id.clone(), h.id.clone(), h.id.clone(), h.id.clone());
        let name = form::input(format!("host/tool/{i}/name"), "Name of the tool", "Name, e.g. git", &t.name)
            .on_edit_opt(move |s: &mut State| tools_of(s, &a).get_mut(i).map(|t| &mut t.name));
        let command = form::input(format!("host/tool/{i}/command"), "Command of the tool", "Command, e.g. lazygit or ~/bin/review.sh", &t.command)
            .on_edit_opt(move |s: &mut State| tools_of(s, &b).get_mut(i).map(|t| &mut t.command))
            .on_submit(move |s: &mut State, _: &mut Tx| save_tools(s, &to));
        let remove = ui::icon_button(format!("host/tool/{i}/remove"), "Remove", &icons::TRASH_2, 28.0).on_press(move |s: &mut State| {
            let all = tools_of(s, &gone);
            if i < all.len() {
                all.remove(i);
            }
        });
        let (name, command) = (col().w(0.0).grow(1.0).child(name), col().w(0.0).grow(2.0).child(command));
        row().key(format!("tool/{i}")).w_full().items_center().gap(8.0).child(name).child(command).child(remove)
    };
    let mut body: Vec<El> = shown.iter().enumerate().map(one).collect();
    if body.is_empty() {
        body.push(faint("No tools yet."));
    }
    let (more, off, to) = (h.id.clone(), h.id.clone(), h.id.clone());
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let mut foot = vec![ui::button("host/tools/add", "Add tool", Kind::Ghost, look).on_press(move |s: &mut State, tx: &mut Tx| {
        let all = tools_of(s, &more);
        all.push(Tool::default());
        tx.focus_when_shown(format!("host/tool/{}/name", all.len() - 1), true);
    })];
    if changed {
        let look = Look { busy: busy(s, TOOLS), ..Look::default() };
        foot.push(spacer().key("space"));
        foot.push(ui::button("host/tools/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(move |s: &mut State| {
            ui_of(s, &off).tools = None;
            s.settings.acts.remove(TOOLS);
        }));
        foot.push(ui::button("host/tools/save", "Save", Kind::Primary, look).on_press(move |s: &mut State| save_tools(s, &to)));
    }
    body.push(row().key("foot").w_full().gap(8.0).children(foot));
    body.extend(refused(s, TOOLS));
    part(
        "Terminal tools",
        "TUI programs or scripts to open from a task, next to its Terminal tab. Each runs in its own tmux session in the task's worktree, through your login shell, and keeps running while the board is open; a couple of minutes after the last board showing it closes, it ends.",
        Vec::new(),
        vec![form::section("tools").children(body)],
    )
}

const PROXY: &str = "host/proxy";

fn save_proxy(s: &mut State, host: &str) {
    let Some(to) = ui_of(s, host).proxy.as_ref().map(|e| e.text.trim().to_owned()) else { return };
    let of = host.to_owned();
    let to = if to.is_empty() { Value::Null } else { to.into() };
    act(s, PROXY, host, "host.updateSettings", json!({ "patch": { "socks_proxy": to } }), move |s, answer, _| {
        if answer.is_some() {
            ui_of(s, &of).proxy = None;
        }
    });
}

fn proxy(s: &State, h: &Host) -> El {
    let had = h.settings.socks_proxy.clone().unwrap_or_default();
    let saved = TextEdit::new(&had);
    let shown = written(s, &h.id).and_then(|ui| ui.proxy.as_ref()).unwrap_or(&saved);
    let changed = shown.text.trim() != had;
    let (of, to, on) = (h.id.clone(), h.id.clone(), h.id.clone());
    let field = form::input("host/proxy/url", "SOCKS proxy", "socks5://127.0.0.1:1080", shown)
        .on_edit(move |s: &mut State| ui_of(s, &of).proxy.get_or_insert_with(|| TextEdit::new(&had)))
        .on_submit(move |s: &mut State, _: &mut Tx| save_proxy(s, &to));
    let look = Look { busy: busy(s, PROXY), ..Look::default() };
    let save = changed.then(|| ui::button("host/proxy/save", "Save", Kind::Primary, look).on_press(move |s: &mut State| save_proxy(s, &on)));
    let line = row().key("line").w_full().items_center().gap(8.0).child(col().w(0.0).grow(1.0).child(field)).children(save);
    part(
        "SOCKS proxy",
        "For previews only reachable through a VPN or an SSH tunnel (ssh -D 1080 host): this host checks them, and its tasks' browser opens every page, through it. Pages on this machine don't go through it.",
        Vec::new(),
        vec![form::section("proxy").child(line).children(refused(s, PROXY))],
    )
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Driver {
    state: String,
    version: Option<String>,
    error: Option<String>,
    last_call_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Installed {
    path: String,
    /// `installed`, `env` or `path`.
    source: String,
    version: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Install {
    version: String,
    phase: String,
    received: u64,
    total: u64,
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Named {
    version: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct User {
    title: String,
}

/// `DesktopStatus` in packages/contracts/src/desktop.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Desktop {
    enabled: bool,
    platform: String,
    release: Option<Named>,
    installed: Option<Installed>,
    install: Option<Install>,
    driver: Driver,
    session: Option<String>,
    locked: Option<bool>,
    in_use_by: Option<User>,
}

const DRIVER: &str = "host/driver";
const DESKTOP: &str = "desktop.status";

/// How the driver is, in words.
fn drives(s: &State, st: &Desktop) -> String {
    let on = match st.session.as_deref() {
        Some("wayland") => "On a Wayland session".to_owned(),
        Some("x11") => "On an X11 session".into(),
        Some("macos") => "On macOS".into(),
        Some(other) => format!("On {other}"),
        None => "No graphical session found: the driver needs one (DISPLAY or WAYLAND_DISPLAY), so log in on that machine".into(),
    };
    let locked = if st.locked == Some(true) { ", with the screen locked" } else { "" };
    let d = &st.driver;
    let runs = match d.state.as_str() {
        "running" => {
            let version = d.version.as_ref().map_or_else(String::new, |v| format!(" ({v})"));
            let used = d.last_call_at.as_ref().map_or_else(String::new, |at| format!(", last used {}", time_ago(at, s.now)));
            format!("The driver is running{version}{used}.")
        }
        "starting" => "The driver is starting.".into(),
        _ => "The driver starts when an agent uses the desktop.".into(),
    };
    let by = st.in_use_by.as_ref().map_or_else(String::new, |t| format!(" In use by “{}”.", t.title));
    format!("{on}{locked}. {runs}{by}")
}

fn computer_use(s: &State, h: &Host) -> Option<El> {
    let read = |seconds| s.read_as::<Desktop>(&h.id, DESKTOP, Value::Null, Some(Duration::from_secs(seconds)));
    let st = read(15).is()?.clone();
    let install = st.install.as_ref();
    let installing = install.filter(|i| i.phase != "done" && i.phase != "failed");
    if installing.is_some() {
        read(1);
    }
    let busy = busy(s, DRIVER) || installing.is_some();
    let look = Look { disabled: busy, ..Look::default() };
    let had = st.installed.as_ref();
    let own = had.filter(|i| i.source == "installed");
    let mut right = Vec::new();
    if had.is_some() {
        let id = h.id.clone();
        right.push(ui::button("host/driver/check", "Check", Kind::Ghost, look).on_press(move |s: &mut State| {
            let of = id.clone();
            act(s, DRIVER, &id, "desktop.check", Value::Null, move |s, answer, _| {
                ui_of(s, &of).checked = answer.and_then(|a| a["check"].as_str().map(str::to_owned));
                s.reread(&[DESKTOP]);
            });
        }));
    }
    let release = st.release.as_ref().filter(|r| had.is_none() || own.is_some_and(|i| i.version.as_ref() != Some(&r.version)));
    if let Some(r) = release {
        let title = if had.is_some() { format!("Update Cua Driver to {}", r.version) } else { format!("Install Cua Driver {}", r.version) };
        let (id, look) = (h.id.clone(), Look { busy, ..Look::default() });
        right.push(
            ui::button("host/driver/install", &title, Kind::Secondary, look)
                .on_press(move |s: &mut State| change(s, DRIVER, &id, "desktop.install", Value::Null, &[DESKTOP])),
        );
    }
    if let Some(i) = own {
        let (id, version) = (h.id.clone(), i.version.clone().unwrap_or_default());
        right.push(ui::button("host/driver/remove", "Remove", Kind::Ghost, look).on_press(move |s: &mut State| {
            let asked = Confirm {
                title: "Remove Cua Driver".into(),
                body: format!("Remove Cua Driver {version} from this host? Agents here lose their desktop tools from their next run."),
                does: "Remove",
                host: id.clone(),
                method: "desktop.uninstall",
                payload: Value::Null,
                then: Box::new(|s, _| s.reread(&[DESKTOP])),
            };
            confirm::ask(s, asked);
        }));
    }
    let mut body = vec![row().key("driver").child(link("host/driver/about", "Cua Driver", "https://github.com/trycua/cua"))];
    if let Some(i) = installing {
        if i.phase == "downloading" {
            body.push(going(format!("Downloading Cua Driver {}… {} of {}", i.version, megabytes(i.received), megabytes(i.total))));
            body.push(bar(i.received as f32 / i.total.max(1) as f32).key("bar"));
        } else {
            body.push(going(if i.phase == "verifying" { "Verifying…" } else { "Unpacking…" }));
        }
    }
    if let Some(i) = install.filter(|i| i.phase == "failed") {
        body.push(ui::error_text(&format!("Install failed: {}", i.error.as_deref().unwrap_or("no reason was given"))).key("failed"));
    }
    match had {
        None if st.release.is_none() => body.push(faint(format!("Cua Driver has no release for this host's platform ({}).", st.platform))),
        None => {}
        Some(i) => {
            let name = match i.source.as_str() {
                "installed" => format!("Cua Driver {}", i.version.as_deref().unwrap_or("")),
                "env" => "Cua Driver from HUNTAWAY_CUA_DRIVER".into(),
                _ => "Cua Driver from PATH".into(),
            };
            body.push(ui::prose(format!("{name}, {}", i.path)).key("which"));
            body.push(faint(drives(s, &st)).key("how"));
            if st.driver.state == "failed" {
                body.push(ui::error_text(st.driver.error.as_deref().unwrap_or("The driver failed.")).key("error"));
            }
            if let Some(said) = written(s, &h.id).and_then(|ui| ui.checked.as_ref()) {
                body.push(
                    text(said.clone()).key("checked").font(TextStyle::new(11.0, 400.0).lh(16.0).mono()).color(theme::muted()).w_full().wrap().selectable(true),
                );
            }
            let (id, on) = (h.id.clone(), !st.enabled);
            let switch = form::switch("host/driver/on", "Let agents on this host use its desktop (from their next run)", st.enabled, true);
            body.push(
                row().key("on").child(switch.on_press(move |s: &mut State| change(s, DRIVER, &id, "desktop.setEnabled", json!({ "enabled": on }), &[DESKTOP]))),
            );
            if st.session.as_deref() == Some("wayland") {
                body.push(faint("On Hyprland, Cua's background input needs its experimental plugin; without it, agents can act only in the foreground (moving the pointer and focus), which they ask you for first.").key("wayland"));
            }
        }
    }
    body.extend(refused(s, DRIVER));
    Some(part(
        "Computer use",
        "Let agents on this host see and use its desktop through Cua Driver: they read apps' windows and click and type in them, in the background, without taking the pointer or focus. Looking needs no approval; acting, starting apps and the clipboard ask first, unless the task runs in Bypass. One task drives the desktop at a time, and nothing runs while the screen is locked.",
        right,
        vec![form::section("computer-use").children(body)],
    ))
}

fn away(h: &Host) -> El {
    let it = h.clone();
    let look = Look { icon: Some(&icons::TRASH_2), ..Look::default() };
    let button = ui::button("host/remove", "Remove from board", Kind::Danger, look).on_press(move |s: &mut State| super::hosts::remove(s, &it));
    let words = faint("Take this host off the board. Its projects, threads and agents stay on the host.").w(0.0).grow(1.0);
    part("Remove", "", Vec::new(), vec![form::section("remove").child(row().w_full().items_center().gap(12.0).child(words).child(button))])
}

pub fn view(s: &State, id: &str, width: f32) -> El {
    let back = |el: El| el.on_press(|s: &mut State| s.visit(Page::Settings(Tab::Hosts)));
    let h = s.host(id);
    let name = h.map_or("Host", |h| h.name.as_str());
    let head = row()
        .key("header")
        .w_full()
        .h(48.0)
        .px(20.0)
        .gap(8.0)
        .items_center()
        .child(back(ui::icon_button("host/back", "Back to Settings", &icons::CHEVRON_LEFT, 28.0)))
        .child(back(ui::tap("host/settings", "Settings").child(text("Settings").font(type_::NAV).color(theme::muted()))))
        .child(text("/").font(type_::NAV).color(theme::faint()))
        .child(ui::icon(&icons::SERVER, 14.0, theme::muted()))
        .child(text(name.to_owned()).role("heading").font(type_::TITLE).color(theme::fg()));
    let body = match h {
        None => vec![ui::prose("Host not found.")],
        Some(h) => sections(s, h),
    };
    let inner = (width - 48.0).min(760.0);
    let all = col().key("sections").w(inner).gap(32.0).py(24.0).children(body);
    let scroll = ui::scroller("host/scroll").grow(1.0).items_center().child(all);
    col().w(width).h_full().fill(theme::bg()).child(head).child(ui::line()).child(scroll)
}

fn sections(s: &State, h: &Host) -> Vec<El> {
    let agents = can_run_agents(h);
    let url = h.url.as_ref().map_or_else(String::new, |u| format!(" · {u}"));
    let mode = if h.local { "this hub's own host" } else { mode_label(h) };
    let mut about = vec![ui::prose(format!("{mode}{url}"))];
    about.extend(super::hosts::version(s, h));
    if !h.connected {
        let seen = h.last_seen.as_ref().map_or_else(String::new, |at| format!(", last seen {}", time_ago(at, s.now)));
        about.push(faint(format!("This host is offline{seen}. Its settings can be changed once it reconnects.")).key("offline"));
    } else if !agents {
        about.push(super::warning("Board only: this host can't run agents (no claude or ia-shim). New projects go on hosts that can.").key("board-only"));
    }
    let mut all = vec![col().key("about").w_full().gap(6.0).children(about)];
    if h.connected {
        all.extend(agents.then(|| defaults(s, h)));
        all.extend(host_has(h, "settings_sync").then(|| sync(s, h)));
        all.extend(agents.then(|| super::configs::section(s, h)));
        all.extend(agents.then(|| super::profiles::section(s, h)));
        all.push(tools(s, h));
        all.push(proxy(s, h));
        all.extend(super::telemetry::section(s, &h.id));
        all.push(super::server::section(s, &h.id));
        all.extend(super::service::section(s, &h.id));
        all.extend(if agents { computer_use(s, h) } else { None });
        all.extend(super::spaces::section(s, h));
    }
    all.extend((!h.local).then(|| away(h)));
    all
}
