//! What a host's server runs, and its restarts and updates (apps/web/src/components/settings/{Server,server/*}.tsx).

use std::collections::HashMap;
use std::time::Duration;

use huntaway_client::logic::hosts::{compare_versions, is_newer, megabytes, short};
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::model::Session;
use rune::tok::TextStyle;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Dialog, Heading, act, bar, busy, faint, going, link, open, panel as page, part, refused, shut, warning};
use crate::local::said::Step;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

const STATUS: &str = "admin.status";
/// A server that isn't back after so long may not come back.
const LATE: i64 = 2 * 60_000;
/// How long what was so before a restart was asked for can still be what the server says.
const FRESH: i64 = 4_000;

/// `RestartJob`: a build and restart that runs, or that failed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Job {
    pub phase: String,
    pub log: String,
    pub error: Option<String>,
}

impl Job {
    pub fn failed(&self) -> bool {
        self.phase == "failed"
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Deployed {
    commit: Option<String>,
    checked_at: String,
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Asset {
    url: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Latest {
    version: String,
    prerelease: bool,
    published_at: Option<String>,
    notes: Option<String>,
    url: String,
    newer: bool,
}

/// The Electron app that started the server.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Shell {
    version: Option<String>,
    install: String,
    path: Option<String>,
    outdated: bool,
    package: Option<Asset>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Download {
    version: String,
    phase: String,
    bytes: u64,
    total: Option<u64>,
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Release {
    repo: String,
    pub running: String,
    exe: Option<String>,
    latest: Option<Latest>,
    prereleases: bool,
    checked_at: Option<String>,
    error: Option<String>,
    rate_limit_reset: Option<String>,
    shell: Option<Shell>,
    staged: Option<String>,
    download: Option<Download>,
    bad: Vec<String>,
    rollback_to: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Service {
    pub unit: String,
    pub path: String,
    pub installed: bool,
    pub enabled: bool,
    pub running: bool,
    pub other: Option<String>,
    pub linger: bool,
    pub user: String,
}

/// `ServerStatus` in packages/contracts/src/update.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Status {
    pub boot_id: String,
    started_at: String,
    version: String,
    pub source_dir: Option<String>,
    running_commit: Option<String>,
    running_agents: u32,
    pub restart: Option<Job>,
    pub source_commit: Option<String>,
    source_branch: Option<String>,
    dirty: bool,
    new_commits: Vec<String>,
    update_from: Option<String>,
    deployed: Option<Deployed>,
    deployed_commits: Vec<String>,
    pub release: Option<Release>,
    pub service: Option<Service>,
}

impl Status {
    /// The release that is downloaded and waits for a restart.
    fn staged(&self) -> Option<&String> {
        let r = self.release.as_ref()?;
        r.staged.as_ref().filter(|v| is_newer(v, &r.running))
    }

    fn downloads(&self) -> bool {
        self.release.as_ref().and_then(|r| r.download.as_ref()).is_some_and(|d| d.phase != "failed")
    }
}

/// A restart that this app asked for, until the server is back.
#[derive(Clone, Debug)]
struct Watch {
    /// The start of the server that is to end.
    boot: String,
    /// What the server said of a restart before this one was asked for.
    before: Option<Job>,
    since: i64,
    /// Since when it is stopped.
    stopped: Option<i64>,
    late: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Restart,
    /// To the commit that another board's server runs.
    Update,
    Release,
    Rollback,
}

/// What the open dialog is about.
#[derive(Clone, Debug)]
pub struct Asked {
    way: Way,
    /// The commit or the version to go to.
    to: Option<String>,
    rebuild: bool,
    /// It was asked for in this dialog, so that how it ends is shown there.
    started: bool,
}

#[derive(Default)]
pub struct Ui {
    asked: Option<Asked>,
    watching: HashMap<String, Watch>,
}

/// What `host`'s server says of itself.
pub fn status(s: &State, host: &str, seconds: u64) -> Got<Status> {
    let seconds = if s.settings.server.watching.contains_key(host) { 1 } else { seconds };
    s.read_as(host, STATUS, Value::Null, Some(Duration::from_secs(seconds)))
}

fn is_down(s: &State, host: &str) -> bool {
    !matches!(s.board.sessions.get(host), Some(Session::Live) | None)
}

/// Has the server of `host` looked at until it is another one, or says that it failed.
pub fn watch(s: &mut State, host: &str) {
    let Got::Is(st) = status(s, host, 1) else { return };
    let watch = Watch { boot: st.boot_id.clone(), before: st.restart.clone().filter(Job::failed), since: 0, stopped: None, late: false };
    s.settings.server.watching.insert(host.to_owned(), watch);
    s.reread(&[STATUS]);
}

pub fn is_watched(s: &State, host: &str) -> bool {
    s.settings.server.watching.contains_key(host)
}

/// The restart of `host`'s server that runs or that ended badly.
pub fn job(s: &State, host: &str, st: &Status) -> Option<Job> {
    let starting = || Some(Job { phase: "starting".into(), ..Job::default() });
    match s.settings.server.watching.get(host) {
        Some(w) if w.before.is_some() && st.restart == w.before => starting(),
        Some(_) => st.restart.clone().or_else(starting),
        None => st.restart.clone(),
    }
}

/// Notices servers that are back or won't be.
pub fn follow(s: &mut State, now: i64) -> bool {
    let mut changed = false;
    for host in s.settings.server.watching.keys().cloned().collect::<Vec<_>>() {
        let got = status(s, &host, 1);
        let down = is_down(s, &host);
        let Some(w) = s.settings.server.watching.get_mut(&host) else { continue };
        if w.since == 0 {
            w.since = now;
        }
        if now - w.since > FRESH {
            w.before = None;
        }
        let Got::Is(st) = got else { continue };
        let restart = st.restart.as_ref().filter(|j| Some(*j) != w.before.as_ref());
        if st.boot_id != w.boot {
            s.settings.server.watching.remove(&host);
            if s.settings.server.asked.as_ref().is_some_and(|a| a.started) {
                shut(s, &Dialog::Restart(host.clone()));
            }
            s.reread(&["host.info"]);
            changed = true;
        } else if restart.is_some_and(Job::failed) {
            s.settings.server.watching.remove(&host);
            changed = true;
        } else if down || restart.is_some_and(|j| j.phase == "restarting") {
            let since = *w.stopped.get_or_insert(now);
            let late = now - since > LATE;
            changed |= late && !w.late;
            w.late |= late;
        }
    }
    changed
}

fn phase(of: &str) -> String {
    match of {
        "starting" => "Starting…",
        "building_ui" => "Building the UI…",
        "building_server" => "Building the server…",
        "downloading" => "Downloading the release…",
        "verifying" => "Checking the download…",
        "installing" => "Installing the release…",
        "restarting" => "Restarting…",
        "failed" => "Restart failed",
        _ => of,
    }
    .to_owned()
}

fn commit(of: Option<&String>) -> String {
    of.map_or_else(|| "unknown".into(), |c| short(c))
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

pub fn ask(s: &mut State, host: &str, way: Way) {
    let Got::Is(st) = status(s, host, 15) else { return };
    let to = match way {
        Way::Restart => None,
        Way::Update => st.deployed.as_ref().and_then(|d| d.commit.clone()),
        Way::Release => st.staged().cloned(),
        Way::Rollback => st.release.as_ref().and_then(|r| r.rollback_to.clone()),
    };
    s.settings.acts.remove(&going_key(host));
    s.settings.server.asked = Some(Asked { way, to, rebuild: st.source_dir.is_some(), started: is_watched(s, host) });
    open(s, Dialog::Restart(host.to_owned()));
}

/// The line of the sidebar that has this board's server restarted onto what is new, or says how that goes.
pub fn offered(s: &State) -> Option<El> {
    let host = s.board.local_host_id.clone()?;
    let st = status(s, &host, 30).is()?.clone();
    let runs = job(s, &host, &st).filter(|j| !j.failed());
    let (n, does) = match st.deployed_commits.len() {
        0 => (st.new_commits.len(), "Restart"),
        n => (n, "Update"),
    };
    let (title, way) = match (&runs, st.staged()) {
        (Some(job), _) => (phase(&job.phase), Way::Restart),
        (None, Some(v)) => (format!("v{v} · Update"), Way::Release),
        (None, None) if n > 0 => (format!("{} · {does}", count(n, "new commit")), if does == "Update" { Way::Update } else { Way::Restart }),
        _ => return None,
    };
    let mark = if runs.is_some() { ui::spinner(14.0, theme::accent()) } else { ui::icon(&icons::ROTATE_CW, 14.0, theme::accent()) };
    let line = ui::tap("server/offered", title.clone()).w_full().h(32.0).px(10.0).gap(10.0).radius(6.0).fill(theme::accent().alpha(0.1)).hover(theme::hover());
    let words = text(title).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate();
    Some(line.child(mark).child(words).on_press(move |s: &mut State| ask(s, &host, way)))
}

fn going_key(host: &str) -> String {
    format!("server/{host}/restart")
}

fn start(s: &mut State, host: &str) {
    let Some(asked) = s.settings.server.asked.clone() else { return };
    let (method, payload) = match (asked.way, &asked.to) {
        (Way::Restart, _) => ("admin.restart", json!({ "rebuild": asked.rebuild })),
        (Way::Update, to) => ("admin.update", json!({ "commit": to })),
        (Way::Release, to) => ("admin.updateRelease", json!({ "version": to })),
        (Way::Rollback, _) => ("admin.rollback", Value::Null),
    };
    let of = host.to_owned();
    act(s, going_key(host), host, method, payload, move |s, answer, _| {
        let Some(answer) = answer else { return };
        // The page of another host follows its restart; this one's stands over the board, which goes away meanwhile.
        let own = s.board.local_host_id.as_ref() == Some(&of);
        if answer["up_to_date"].as_bool() != Some(true) {
            watch(s, &of);
            if let Some(asked) = &mut s.settings.server.asked {
                asked.started = true;
            }
            if own {
                return;
            }
        }
        shut(s, &Dialog::Restart(of));
    });
}

fn fact(said: impl Into<String>) -> El {
    text(said.into()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::muted()).w_full().wrap().selectable(true)
}

fn installed(shell: &Shell) -> String {
    let kind = match shell.install.as_str() {
        "pacman" => "pacman package",
        "appimage" => "AppImage",
        "mac" => "macOS app",
        _ => "installed by hand",
    };
    shell.path.as_ref().map_or_else(|| kind.to_owned(), |path| format!("{kind}, {path}"))
}

/// What the server runs, where from and since when.
fn facts(s: &State, st: &Status, info: Option<&Value>, own: bool) -> Vec<El> {
    let running = match &st.release {
        Some(r) => format!("v{}{}", r.running, st.running_commit.as_ref().map_or_else(String::new, |c| format!(" ({})", short(c)))),
        None => format!("v{} at {}", st.version, commit(st.running_commit.as_ref())),
    };
    let on = info.and_then(|i| i["hostname"].as_str()).map_or_else(String::new, |name| format!(" on {name}"));
    let read_only = if info.is_some_and(|i| i["read_only"] == true) { ", read only (a rehearsal over an imported copy of the old board)" } else { "" };
    let mut all = vec![fact(format!("Running {running}{on}, started {}{read_only}", time_ago(&st.started_at, s.now)))];
    let r = st.release.as_ref();
    all.extend(r.and_then(|r| r.exe.as_ref()).map(|exe| fact(format!("From {exe}"))));
    all.extend(r.and_then(|r| r.shell.as_ref()).map(|shell| {
        let version = shell.version.as_ref().map_or_else(String::new, |v| format!(" v{v}"));
        fact(format!("Started by the desktop app{version} ({})", installed(shell)))
    }));
    all.extend(info.and_then(|i| i["data_dir"].as_str()).map(|dir| fact(format!("Data folder {dir}"))));
    let branch = st.source_branch.as_ref().map_or_else(String::new, |b| format!(" on {b}"));
    let new = st.new_commits.len();
    match (&st.source_dir, own) {
        (Some(dir), true) => {
            let ahead = if new > 0 { format!("{} ahead of the running server", count(new, "commit")) } else { "the same as the running server".into() };
            all.push(fact(format!("Source {dir} is at {}{branch}, {ahead}", commit(st.source_commit.as_ref()))));
        }
        (Some(dir), false) => {
            let ahead = if new > 0 { format!(", {} there", count(new, "new commit")) } else { String::new() };
            all.push(fact(format!("Builds from {dir}{branch}{ahead}")));
        }
        (None, true) if r.is_none() => {
            all.push(faint("No source checkout found, so restart reuses the current binary. Start the server with --source-dir to enable rebuilds."))
        }
        (None, false) if r.is_none() => all.push(faint("Not running from a source checkout, so it can restart but not rebuild.")),
        _ => {}
    }
    if let Some(from) = st.update_from.as_ref().filter(|_| own) {
        let d = st.deployed.as_ref();
        let runs = d.and_then(|d| d.commit.as_ref()).map_or_else(String::new, |c| {
            let ahead = match st.deployed_commits.len() {
                0 if Some(c) == st.running_commit.as_ref() => ", the same as this server".to_owned(),
                0 => String::new(),
                n => format!(", {} ahead of this server", count(n, "commit")),
            };
            format!(", which runs {}{ahead}", short(c))
        });
        let checked = d.map_or_else(|| ", not checked yet".to_owned(), |d| format!(" (checked {})", time_ago(&d.checked_at, s.now)));
        all.push(fact(format!("Follows {from}{runs}{checked}")));
        all.extend(d.and_then(|d| d.error.as_deref()).map(ui::error_text));
    }
    if !own {
        all.push(faint("Agents keep running through a restart."));
    }
    all
}

/// A part of the server's box.
fn boxes(key: &str, body: Vec<El>) -> El {
    form::section(key).gap(8.0).children(body)
}

fn downloading(d: &Download) -> El {
    if d.phase == "failed" {
        let why = d.error.as_ref().map_or_else(String::new, |e| format!(": {e}"));
        return ui::error_text(&format!("Downloading v{} failed{why}. It's tried again on the next check.", d.version)).key("download");
    }
    let total = d.total.filter(|t| *t > 0);
    let said = match d.phase.as_str() {
        "downloading" => {
            let of = total.map_or_else(String::new, |t| format!(" of {}", megabytes(t)));
            format!("Downloading v{} in the background: {}{of}", d.version, megabytes(d.bytes))
        }
        "verifying" => format!("Checking the download of v{}…", d.version),
        _ => format!("Unpacking v{} and checking that it runs…", d.version),
    };
    let share = total.filter(|_| d.phase == "downloading").map(|t| bar(d.bytes as f32 / t as f32));
    col().key("download").w_full().gap(6.0).child(going(said)).children(share)
}

/// The releases a host's server can go to.
fn releases(s: &State, host: &str, r: &Release) -> El {
    let (check, toggle) = (format!("server/{host}/check"), format!("server/{host}/prereleases"));
    let found = match &r.latest {
        Some(latest) => {
            let pre = if latest.prerelease { " (prerelease)" } else { "" };
            let at = latest.published_at.as_ref().map_or_else(String::new, |at| format!(", published {}", time_ago(at, s.now)));
            let ours = match compare_versions(&latest.version, &r.running) {
                _ if latest.newer => "",
                Some(std::cmp::Ordering::Equal) => ", which this server runs",
                _ => ", older than this server",
            };
            format!("Latest release on {}: v{}{pre}{at}{ours}", r.repo, latest.version)
        }
        None if r.checked_at.is_some() => {
            let pre = if r.prereleases { "" } else { " (not counting prereleases)" };
            format!("No release on {} has a server for this platform{pre}", r.repo)
        }
        None => format!("Releases on {}", r.repo),
    };
    let checked = r.checked_at.as_ref().map_or_else(|| "Not checked yet".to_owned(), |at| format!("Checked {}", time_ago(at, s.now)));
    let look = Look { icon: Some(&icons::REFRESH_CW), busy: busy(s, &check), disabled: false };
    let of = host.to_owned();
    let (key, asks) = (check.clone(), ui::button(check.clone(), "Check now", Kind::Secondary, look));
    let asks = asks.on_press(move |s: &mut State| super::change(s, key.clone(), &of, "admin.checkRelease", Value::Null, &[STATUS]));
    let words = col().w(0.0).grow(1.0).gap(2.0).child(fact(found)).child(faint(checked));
    let mut body = vec![row().key("latest").w_full().items_center().gap(10.0).child(words).child(asks)];
    body.extend(r.latest.as_ref().map(|l| row().key("notes").child(link("server/release", "The release's page", &l.url))));
    if let Some(why) = &r.error {
        let resets = r.rate_limit_reset.as_ref().map_or_else(String::new, |at| format!(" GitHub's rate limit resets at {}.", s.zone.time(at)));
        body.push(ui::error_text(&format!("{why}{resets}")).key("error"));
    }
    body.extend(r.download.as_ref().map(downloading));
    if let Some(v) = r.staged.as_ref().filter(|v| is_newer(v, &r.running)) {
        body.push(fact(format!("v{v} is downloaded and checked: Update restarts the server on it.")).key("staged"));
    }
    if !r.bad.is_empty() {
        let all = r.bad.iter().map(|v| format!("v{v}")).collect::<Vec<_>>().join(", ");
        body.push(faint(format!("Not offered again (rolled back from, or didn't start): {all}")).key("bad"));
    }
    body.extend(refused(s, &check));
    body.extend(refused(s, &toggle));
    let (of, on) = (host.to_owned(), !r.prereleases);
    let include = form::switch(toggle.clone(), "Include prereleases", r.prereleases, true).disabled(busy(s, &toggle)).on_press(move |s: &mut State| {
        super::change(s, toggle.clone(), &of, "host.updateSettings", json!({ "patch": { "release_prereleases": on } }), &[STATUS]);
    });
    let back = r.rollback_to.as_ref().map(|to| {
        let title = if to == "bundled" { "Roll back to the bundled version".to_owned() } else { format!("Roll back to v{to}") };
        let look = Look { icon: Some(&icons::UNDO_2), ..Look::default() };
        let of = host.to_owned();
        ui::button("server/rollback", &title, Kind::Secondary, look).on_press(move |s: &mut State| ask(s, &of, Way::Rollback))
    });
    body.push(row().key("foot").w_full().items_center().gap(10.0).child(include).child(spacer().key("space")).children(back));
    boxes("releases", body)
}

/// The Electron app has another version, which this app can't install.
fn shell_notice(r: &Release, own: bool) -> Option<El> {
    let shell = r.shell.as_ref().filter(|shell| shell.outdated)?;
    let latest = r.latest.as_ref().map_or_else(|| "The latest release".to_owned(), |l| format!("v{}", l.version));
    let this = shell.version.as_ref().map_or_else(String::new, |v| format!(" (this one is v{v})"));
    let how = if own {
        "which the app itself installs, from its own Settings → Server."
    } else {
        "which that host's app installs from its own Settings → Server."
    };
    let mut body = vec![
        text(format!("The desktop app {}has an update", if own { "" } else { "on this host " })).font(TextStyle::new(13.0, 500.0)).color(theme::fg()),
        faint(format!("{latest} comes with a new version of the app itself{this}, {how}")),
    ];
    match (shell.install.as_str(), &shell.package) {
        ("pacman", Some(package)) => {
            let command = format!("sudo pacman -U {}", package.url);
            let line = text(command.clone()).font(form::MONO).color(theme::fg()).w(0.0).grow(1.0).truncate().selectable(true);
            let look = Look { icon: Some(&icons::COPY), ..Look::default() };
            let copy = ui::button("server/shell/copy", "Copy", Kind::Ghost, look).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(command.clone()));
            body.push(faint("Or install its package with:"));
            body.push(row().key("command").w_full().items_center().gap(8.0).child(line).child(copy));
        }
        ("appimage", Some(package)) => body.push(row().key("appimage").child(link("server/shell/get", "Download the new AppImage", &package.url))),
        _ => body.extend(r.latest.as_ref().map(|l| row().key("page").child(link("server/shell/page", "The release's page", &l.url)))),
    }
    Some(boxes("shell", body))
}

/// What can be done with a server, and all there is to say of it. `own`: it is this board's.
fn whole(s: &State, host: &str, own: bool) -> (Vec<El>, Vec<El>) {
    let got = status(s, host, if own { 15 } else { 10 });
    let st = match &got {
        Got::Is(st) => st,
        Got::Refused(why) => return (Vec::new(), vec![boxes("status", vec![ui::error_text(&format!("It doesn't answer: {why}"))])]),
        Got::Asking => return (Vec::new(), vec![boxes("status", vec![faint("Loading…")])]),
    };
    if st.downloads() {
        status(s, host, 3);
    }
    let watched = is_watched(s, host);
    let press = |key: &str, title: &str, kind, glyph, way| {
        let of = host.to_owned();
        let look = Look { icon: Some(glyph), busy: false, disabled: watched };
        ui::button(format!("server/{key}"), title, kind, look).on_press(move |s: &mut State| ask(s, &of, way))
    };
    let mut buttons = Vec::new();
    buttons.extend(st.staged().map(|v| press("release", &format!("Update to v{v}"), Kind::Primary, &icons::DOWNLOAD, Way::Release)));
    if own && !st.deployed_commits.is_empty() {
        let to = commit(st.deployed.as_ref().and_then(|d| d.commit.as_ref()));
        buttons.push(press("update", &format!("Update to {to}"), Kind::Primary, &icons::DOWNLOAD, Way::Update));
    }
    let again = if st.source_dir.is_some() { "Rebuild & restart" } else { "Restart" };
    buttons.push(press("restart", again, Kind::Secondary, &icons::ROTATE_CW, Way::Restart));
    let local = s.board.local_host_id.clone().unwrap_or_default();
    let info = if own { s.read(&local, "host.info", Value::Null, None) } else { crate::reads::Answer::Asking };
    let mut said = facts(s, st, info.value(), own);
    if let Some(job) = job(s, host, st) {
        if job.failed() {
            said.push(ui::error_text(job.error.as_deref().unwrap_or("Restart failed")).key("failed"));
        } else {
            said.push(going(if is_down(s, host) { "Restarting, waiting for it to come back…".into() } else { phase(&job.phase) }));
        }
        said.extend(log(&job, host));
    }
    let mut body = vec![boxes("status", said)];
    body.extend(st.release.as_ref().map(|r| releases(s, host, r)));
    body.extend(st.release.as_ref().and_then(|r| shell_notice(r, own)));
    (buttons, body)
}

pub fn panel(s: &State) -> El {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let (right, body) = whole(s, &host, true);
    let heading = Heading {
        title: "Server",
        about: "What this board's own server runs, and its restarts and updates.".into(),
        help: Some("Agents keep running through a restart. A linked host's server is on its page, from Settings → Hosts."),
        right,
    };
    page(heading, body)
}

/// The same on a host's page.
pub fn section(s: &State, host: &str) -> El {
    let (right, body) = whole(s, host, s.board.local_host_id.as_deref() == Some(host));
    part("Server", "", right, body)
}

/// What the build wrote, its end in view.
fn log(job: &Job, host: &str) -> Option<El> {
    let said = job.log.trim_end();
    let words = || text(said.to_owned()).font(TextStyle::new(11.0, 400.0).lh(16.0).mono()).color(theme::muted()).w_full().wrap().selectable(true);
    (!said.is_empty()).then(|| {
        col()
            .key(format!("log/{host}"))
            .label("What the build wrote")
            .w_full()
            .h(160.0)
            .padding(10.0)
            .radius(8.0)
            .fill(theme::pre_bg())
            .scroll(ScrollSpec { stick_bottom: true })
            .child(words())
    })
}

/// The steps that a restart goes through, by phase and name.
fn steps(asked: &Asked) -> &'static [(&'static str, &'static str)] {
    match asked.way {
        Way::Release => &[("downloading", "Download"), ("verifying", "Check"), ("installing", "Install"), ("restarting", "Stop"), ("waiting", "Start again")],
        Way::Update => &[
            ("starting", "Fetch"),
            ("building_ui", "Build the UI"),
            ("building_server", "Build the server"),
            ("restarting", "Stop"),
            ("waiting", "Start again"),
        ],
        Way::Restart if asked.rebuild => {
            &[("building_ui", "Build the UI"), ("building_server", "Build the server"), ("restarting", "Stop"), ("waiting", "Start again")]
        }
        Way::Restart | Way::Rollback => &[("restarting", "Stop"), ("waiting", "Start again")],
    }
}

/// `starts` is what a server of this computer says as it comes back.
fn progress(asked: &Asked, job: &Job, down: bool, starts: Option<&Step>) -> El {
    let all = steps(asked);
    let now = if down { "waiting" } else { job.phase.as_str() };
    let at = all.iter().position(|(id, _)| *id == now).unwrap_or(0);
    let to = asked.to.as_ref().filter(|_| asked.way == Way::Release).map_or_else(|| "the release".to_owned(), |v| format!("v{v}"));
    let (what, more) = match now {
        "waiting" if let Some(step) = starts => (format!("{}…", step.what), step.more.as_deref().unwrap_or_default()),
        "starting" if asked.way == Way::Update => ("Fetching the update…".to_owned(), ""),
        "downloading" => (format!("Downloading {to}…"), ""),
        "verifying" => ("Checking the download…".into(), "Its sha256, and what it holds"),
        "installing" => (format!("Installing {to}…"), "Unpacking it, and checking that it runs"),
        "restarting" => ("Stopping the server…".into(), "Agents keep running, and the new server picks them back up."),
        "waiting" => (
            "Waiting for the server to come back…".into(),
            "This can take a minute, longer on a big board, whose database is backed up before a new version changes it.",
        ),
        other => (phase(other), ""),
    };
    let one = |(i, (_, label)): (usize, &(&str, &str))| {
        let ink = if i <= at { theme::accent() } else { theme::line_strong() };
        let name = text((*label).to_owned()).font(type_::FAINT).color(if i == at { theme::fg() } else { theme::faint() }).truncate();
        col().key(format!("step/{i}")).w(0.0).grow(1.0).gap(5.0).child(rune::el().w_full().h(4.0).radius(2.0).fill(ink)).child(name)
    };
    let done = row().w_full().gap(4.0).children(all.iter().enumerate().map(one));
    let said = row()
        .items_center()
        .gap(8.0)
        .child(ui::spinner(13.0, theme::accent()))
        .child(text(what).role("status").font(TextStyle::new(13.0, 500.0)).color(theme::fg()));
    col().key("progress").w_full().gap(10.0).child(said).children((!more.is_empty()).then(|| faint(more))).child(done)
}

/// What there is to know before it is asked for.
fn before(s: &State, host: &str, st: &Status, asked: &Asked) -> Vec<El> {
    let own = s.board.local_host_id.as_deref() == Some(host);
    let r = st.release.clone().unwrap_or_default();
    let to = asked.to.clone().unwrap_or_default();
    let dir = st.source_dir.clone().unwrap_or_default();
    let follows = if own { "The board is there again once it's back." } else { "Its page follows it until it's back." };
    let mut body = Vec::new();
    match asked.way {
        Way::Release => {
            let latest = r.latest.as_ref().filter(|l| l.version == to);
            body.push(text(format!("v{} → v{to}", r.running)).key("versions").font(TextStyle::new(14.0, 600.0)).color(theme::fg()));
            if let Some(latest) = latest {
                let notes = latest.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("This release has no notes.");
                let head = row().w_full().child(faint("Release notes").w(0.0).grow(1.0)).child(link("restart/notes", "On GitHub", &latest.url));
                let scroll = ui::scroller("restart/notes-body").h(220.0).child(crate::markdown::view(notes, 590.0, false));
                body.push(form::section("notes").child(head).child(scroll));
            }
            body.push(ui::prose(format!(
                "Restarts the server on v{to}, which is downloaded and checked already. {follows} If the restart fails, this server keeps running v{}.",
                r.running
            )));
        }
        Way::Rollback => {
            let which = if to == "bundled" { "the version that came with the desktop app".to_owned() } else { format!("v{to}, the version before this one") };
            body.push(ui::prose(format!("Restarts the server on {which}, and doesn't offer v{} again. {follows}", r.running)));
            body.push(warning(format!(
                "v{0} may have migrated the database, and an older version might not work with it. Roll back only when v{0} doesn't work.",
                r.running
            )));
        }
        Way::Update => body.push(ui::prose(format!(
            "Fetches {}, which {} runs, from origin and fast-forwards {dir} to it. Then it rebuilds the UI and server and restarts in place. If either build fails, the current server keeps running.",
            short(&to),
            st.update_from.as_deref().unwrap_or("the other board")
        ))),
        Way::Restart if asked.rebuild => body.push(ui::prose(format!(
            "Rebuilds the UI and the shim from {dir} (installing its dependencies when its lockfile changed), then restarts in place. If either build fails, the current server keeps running."
        ))),
        Way::Restart => body.push(ui::prose("Restarts the server process without rebuilding.")),
    }
    let commits = match asked.way {
        Way::Restart => &st.new_commits[..],
        Way::Update => &st.deployed_commits[..],
        Way::Release | Way::Rollback => &[],
    };
    if !commits.is_empty() {
        let title = match asked.way {
            Way::Update => format!("Deployed at {}, not on this server", st.update_from.as_deref().unwrap_or("the other board")),
            _ => format!("New on {} since this server started", st.source_branch.as_deref().unwrap_or("the checkout")),
        };
        let line = |c: &String| {
            let words = text(c.clone()).font(form::MONO).color(theme::muted()).w(0.0).grow(1.0).truncate();
            row().w_full().items_center().gap(6.0).child(ui::icon(&icons::GIT_COMMIT_HORIZONTAL, 13.0, theme::faint())).child(words)
        };
        let list = ui::scroller("restart/commits").max_h(150.0).gap(3.0).children(commits.iter().map(line));
        body.push(form::section("commits").gap(6.0).child(faint(title)).child(list));
    }
    if st.running_agents > 0 {
        let who = if st.running_agents == 1 { "1 agent is".to_owned() } else { format!("{} agents are", st.running_agents) };
        body.push(ui::prose(format!("{who} running. They keep going during the restart and the new server picks them back up.")).key("agents"));
    }
    if matches!(asked.way, Way::Restart | Way::Update) {
        if st.dirty {
            body.push(warning(if asked.way == Way::Update {
                "The source checkout has uncommitted changes, so it can't be updated. Commit or discard them first."
            } else {
                "The source checkout has uncommitted changes, and they'll be included in the build."
            }));
        }
        if let Some(branch) = st.source_branch.as_ref().filter(|b| !matches!(b.as_str(), "main" | "master")) {
            body.push(warning(format!("The source checkout is on {branch}, not master.")).key("branch"));
        }
    }
    if asked.way == Way::Restart && st.source_dir.is_some() {
        body.push(row().key("rebuilds").child(form::switch("restart/rebuild", "Rebuild before restarting", asked.rebuild, true).on_press(|s: &mut State| {
            if let Some(asked) = &mut s.settings.server.asked {
                asked.rebuild = !asked.rebuild;
            }
        })));
    }
    body
}

/// Whether the dialog may go: not while the server is on its way, unless it is late.
fn may_close(s: &State) -> bool {
    s.settings.server.watching.values().all(|w| w.late) || !s.settings.server.asked.as_ref().is_some_and(|a| a.started)
}

fn close(s: &mut State, tx: &mut Tx) {
    if may_close(s) {
        s.close_over(tx);
    }
}

pub fn restart_view(s: &State, host: &str) -> El {
    let (Got::Is(st), Some(asked)) = (status(s, host, 15), &s.settings.server.asked) else {
        let foot = row().w_full().justify_end().child(ui::button("restart/close", "Close", Kind::Ghost, Look::default()).on_press(State::close_over));
        return ui::dialog("restart", "Restart server", 640.0, vec![ui::spinner(16.0, theme::accent())], foot, State::close_over);
    };
    let own = s.board.local_host_id.as_deref() == Some(host);
    let shown = job(s, host, &st).filter(|j| if j.failed() { asked.started } else { own || asked.started });
    let running = shown.as_ref().is_some_and(|j| !j.failed());
    let action = match (asked.way, &asked.to) {
        (Way::Rollback, Some(to)) if to == "bundled" => "Roll back to the bundled version".to_owned(),
        (Way::Rollback, to) => format!("Roll back to v{}", to.as_deref().unwrap_or("?")),
        (Way::Release | Way::Update, _) => "Update & restart".into(),
        (Way::Restart, _) if asked.rebuild => "Rebuild & restart".into(),
        (Way::Restart, _) => "Restart".into(),
    };
    let title = match asked.way {
        Way::Release => "Update Huntaway",
        Way::Rollback => "Roll back Huntaway",
        Way::Update => "Update server",
        Way::Restart => "Restart server",
    };
    let mut body = match &shown {
        None => before(s, host, &st, asked),
        Some(job) => {
            let mut body = Vec::new();
            if job.failed() {
                body.push(ui::error_text(&phase(&job.phase)).key("failed"));
            } else {
                body.push(progress(asked, job, is_down(s, host), crate::local::starting(s).filter(|_| s.board.local_host_id.as_deref() == Some(host))));
            }
            if s.settings.server.watching.get(host).is_some_and(|w| w.late) {
                body.push(
                    warning("The server didn't come back within 2 minutes. This dialog keeps waiting; if it doesn't come back, check its logs.").key("late"),
                );
            }
            body.extend(job.error.as_deref().map(|why| ui::error_text(why).key("why")));
            body.extend(log(job, host));
            if job.failed() {
                let runs = st.release.as_ref().map_or_else(|| "the previous build".to_owned(), |r| format!("v{}", r.running));
                body.push(faint(format!("The server is still running {runs}.")).key("still"));
            }
            body
        }
    };
    let key = going_key(host);
    body.extend(refused(s, &key));
    let busy = busy(s, &key);
    let of = host.to_owned();
    let glyph = if asked.way == Way::Rollback { &icons::UNDO_2 } else { &icons::ROTATE_CW };
    let look = Look { icon: Some(glyph), busy, disabled: asked.way != Way::Restart && asked.to.is_none() || (asked.way == Way::Update && st.dirty) };
    let kind = if asked.way == Way::Rollback { Kind::Danger } else { Kind::Primary };
    let label = if shown.is_some() { "Try again" } else { &action };
    let go = (!running).then(|| ui::button("restart/go", label, kind, look).on_press(move |s: &mut State| start(s, &of)));
    let shuts = (!running || may_close(s)).then(|| ui::button("restart/close", "Close", Kind::Ghost, Look::default()).on_press(close));
    let foot = row().w_full().gap(8.0).child(spacer().key("space")).children(shuts).children(go);
    ui::dialog("restart", title, 640.0, body, foot, close)
}
