//! The restart dialog (settings/server/RestartModal.tsx and RestartProgress.tsx): Rebuild & restart, Update to the
//! deployed commit, Update to the staged release, or Roll back, over `admin.restart`, `admin.update`,
//! `admin.updateRelease` and `admin.rollback`. This host's restart is followed by its `restart`, `restart_log` and
//! `release_download` events (the board's `restart`), then, once it is restarting, by asking its `admin.status` every
//! second for a new boot, and the page reloads once it's back; a linked host's dialog closes once its restart has
//! started (its page follows it). A restart in progress shows its steps and a bar.
//!
//! Its owner (Settings → Server, a host's page, the sidebar's Update) keeps the entity while it's open and drops it in
//! `on_close`. The page's reload is the web build's ([`set_reload`]); the desktop app's relayed server-start steps
//! aren't followed (a browser has none).

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::host::RestartState;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

/// What the page does to reload (the web build's `location.reload()`).
struct Reload(Rc<dyn Fn()>);
impl gpui::Global for Reload {}

/// Sets how the page reloads (the web build, at start).
pub fn set_reload(cx: &mut App, f: impl Fn() + 'static) {
    cx.set_global(Reload(Rc::new(f)));
}

fn reload(cx: &App) {
    if let Some(r) = cx.try_global::<Reload>() {
        (r.0)();
    }
}

/// What a restart's phase is called while it runs (`PHASES`).
pub fn phase_label(phase: &str) -> String {
    match phase {
        "starting" => "Starting…",
        "building_ui" => "Building the UI…",
        "building_server" => "Building the server…",
        "downloading" => "Downloading the release…",
        "verifying" => "Checking the download…",
        "installing" => "Installing the release…",
        "restarting" => "Restarting…",
        "failed" => "Restart failed",
        other => other,
    }
    .to_string()
}

/// Megabytes, as the page says a download's size (`mb`).
pub fn mb(bytes: f64) -> String {
    format!("{:.1} MB", bytes / 1e6)
}

/// The release Update restarts onto: the staged one, once it's newer than the one running (`stagedRelease`).
pub fn staged_release(status: &Value) -> Option<String> {
    crate::settings::server_staged_release(status)
}

/// What the dialog does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Rebuild (where it has a checkout) and restart.
    Restart,
    /// Fast-forward the checkout to what its `--update-from` deployment runs, then rebuild and restart.
    Update,
    /// Restart onto the staged release.
    Release,
    /// Restart onto the release before this one.
    Rollback,
}

/// What the server says when the restart it started doesn't come back.
const NOT_BACK: &str = "The server didn't come back within 2 minutes. This dialog keeps waiting, and the board reloads once it's back; if it doesn't come back, check its logs.";

pub struct RestartDialog {
    client: Client,
    host: String,
    remote: bool,
    status: Value,
    kind: Kind,
    rebuild: bool,
    target: Option<String>,
    version: Option<String>,
    boot: String,
    busy: bool,
    error: Option<String>,
    /// The board's restart when this dialog asked for one: until it changes, it shows as starting.
    asked: Option<Option<Arc<RestartState>>>,
    started: bool,
    watched: bool,
    timed_out: bool,
    /// While it restarts: whether the server answers, and whether a new boot does.
    down: bool,
    back: bool,
    following: Option<Task<()>>,
    timer: Option<Task<()>>,
    on_close: OnApp,
    on_started: Option<OnApp>,
    _board: Task<()>,
}

/// What the dialog tells its owner: that it closed, or (a linked host's) that its restart started.
pub type OnApp = Rc<dyn Fn(&mut App)>;

impl RestartDialog {
    /// The dialog for `host`'s server with its status `status`; `remote`: a linked host's, which closes once started.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        host: String,
        remote: bool,
        status: Value,
        kind: Kind,
        on_close: impl Fn(&mut App) + 'static,
        on_started: Option<OnApp>,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = (kind == Kind::Update
            && status["deployed_commits"]
                .as_array()
                .is_some_and(|c| !c.is_empty()))
        .then(|| status["deployed"]["commit"].as_str().map(String::from))
        .flatten();
        let version = match kind {
            Kind::Release => staged_release(&status),
            Kind::Rollback => status["release"]["rollback_to"].as_str().map(String::from),
            _ => None,
        };
        let board = client.board().changes();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board;
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let mut d = RestartDialog {
            rebuild: !status["source_dir"].is_null(),
            boot: status["boot_id"].as_str().unwrap_or_default().to_string(),
            client,
            host,
            remote,
            kind,
            target,
            version,
            busy: false,
            error: None,
            asked: None,
            started: false,
            watched: false,
            timed_out: false,
            down: false,
            back: false,
            following: None,
            timer: None,
            on_close: Rc::new(on_close),
            on_started,
            status,
            _board: follow,
        };
        // A restart already running (begun before it opened, or elsewhere) is watched.
        d.watched = d.current().is_some_and(|c| c.phase != "failed");
        d
    }

    fn live(&self) -> Option<Arc<RestartState>> {
        if self.remote {
            None
        } else {
            self.client.board().get().restart.clone()
        }
    }

    /// The restart shown: this host's, as its events tell it, or as its status had it when the dialog opened.
    fn current(&self) -> Option<Arc<RestartState>> {
        if self.remote {
            return None;
        }
        let live = self.live();
        if let Some(from) = &self.asked
            && *from == live
        {
            return Some(Arc::new(RestartState {
                phase: "starting".into(),
                ..Default::default()
            }));
        }
        live.or_else(|| {
            let r = &self.status["restart"];
            r.is_object().then(|| {
                Arc::new(RestartState {
                    phase: r["phase"].as_str().unwrap_or_default().to_string(),
                    error: r["error"].as_str().map(String::from),
                    log: r["log"]
                        .as_str()
                        .unwrap_or_default()
                        .lines()
                        .filter(|l| !l.is_empty())
                        .map(String::from)
                        .collect(),
                    download: None,
                })
            })
        })
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.timed_out = false;
        self.busy = true;
        self.error = None;
        let (method, payload) = match self.kind {
            Kind::Release => (
                "admin.updateRelease",
                json!({"version": self.version.clone().unwrap_or_default()}),
            ),
            Kind::Rollback => ("admin.rollback", Value::Null),
            _ => match &self.target {
                Some(t) => ("admin.update", json!({"commit": t})),
                None => ("admin.restart", json!({"rebuild": self.rebuild})),
            },
        };
        if !self.remote {
            self.started = true;
            self.asked = Some(self.live());
        }
        // Sent now, as the React page's call is: what the page shows next (Starting…) follows the request.
        let (client, host) = (self.client.clone(), self.host.clone());
        let call = client.call(&host, method, payload);
        cx.spawn(async move |this, cx| {
            let r = call.await;
            client.invalidate(&host, &["admin"]);
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                match r {
                    Ok(v) => {
                        if d.remote {
                            if let Some(f) = d.on_started.clone() {
                                f(cx);
                            }
                            d.close_later(cx);
                        } else if method == "admin.update"
                            && v["up_to_date"].as_bool() == Some(true)
                        {
                            // Already on the deployed commit: nothing to restart for.
                            d.asked = None;
                            d.close_later(cx);
                        }
                    }
                    Err(e) => {
                        d.error = Some(e.to_string());
                        d.asked = None;
                        d.started = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Closes it (its owner drops it).
    fn close_later(&mut self, cx: &mut Context<Self>) {
        (self.on_close.clone())(cx);
    }

    /// Once it's restarting: asks for the server's boot every second, and reloads the page once a new one answers;
    /// after 2 minutes, says it hasn't come back (and goes on asking).
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.following.is_some() {
            return;
        }
        let late = cx.background_executor().timer(Duration::from_secs(120));
        self.timer = Some(cx.spawn(async move |this, cx| {
            late.await;
            let _ = this.update(cx, |d, cx| {
                d.timed_out = true;
                cx.notify();
            });
        }));
        let (client, host, boot) = (self.client.clone(), self.host.clone(), self.boot.clone());
        let bg = cx.background_executor().clone();
        self.following = Some(cx.spawn(async move |this, cx| {
            loop {
                bg.timer(Duration::from_secs(1)).await;
                let r = client.call(&host, "admin.status", Value::Null).await;
                let back = r
                    .as_ref()
                    .is_ok_and(|s| s["boot_id"].as_str().is_some_and(|b| b != boot));
                let ok = this
                    .update(cx, |d, cx| {
                        d.down = r.is_err();
                        if back {
                            d.back = true;
                            reload(cx);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok || back {
                    return;
                }
            }
        }));
    }
}

/// The steps of a kind of restart, by the phase each stands for (`waiting`: the part of `restarting` after the server
/// went down).
fn steps(kind: &str) -> &'static [(&'static str, &'static str)] {
    const RESTART: [(&str, &str); 2] = [("restarting", "Stop"), ("waiting", "Start again")];
    match kind {
        "release" => &[
            ("downloading", "Download"),
            ("verifying", "Check"),
            ("installing", "Install"),
            RESTART[0],
            RESTART[1],
        ],
        "update" => &[
            ("starting", "Fetch"),
            ("building_ui", "Build the UI"),
            ("building_server", "Build the server"),
            RESTART[0],
            RESTART[1],
        ],
        "rebuild" => &[
            ("building_ui", "Build the UI"),
            ("building_server", "Build the server"),
            RESTART[0],
            RESTART[1],
        ],
        _ => &RESTART,
    }
}

/// A running restart's progress (`RestartProgress`).
fn progress(
    kind: &str,
    job: &RestartState,
    version: Option<&str>,
    down: bool,
    back: bool,
) -> gpui::AnyElement {
    let steps = steps(kind);
    let restarting = job.phase == "restarting";
    let key = if restarting {
        if down || back {
            "waiting"
        } else {
            "restarting"
        }
    } else {
        job.phase.as_str()
    };
    let at = steps.iter().position(|(k, _)| *k == key).unwrap_or(0);
    let v = version.map_or("the release".to_string(), |v| format!("v{v}"));
    let (what, detail, share): (String, Option<String>, Option<f64>) = match key {
        "starting" => (
            if kind == "update" {
                "Fetching the update…"
            } else {
                "Starting…"
            }
            .into(),
            None,
            None,
        ),
        "downloading" => (
            format!("Downloading {v}…"),
            job.download.map(|(b, t)| {
                format!(
                    "{}{}",
                    mb(b),
                    t.map(|t| format!(" of {}", mb(t))).unwrap_or_default()
                )
            }),
            job.download.and_then(|(b, t)| t.map(|t| (b / t).min(1.))),
        ),
        "verifying" => (
            "Checking the download…".into(),
            Some("Its sha256, and what it holds".into()),
            None,
        ),
        "installing" => (
            format!("Installing {v}…"),
            Some("Unpacking it, and checking that it runs".into()),
            None,
        ),
        "building_ui" => ("Building the UI…".into(), None, None),
        "building_server" => ("Building the server…".into(), None, None),
        "restarting" => (
            "Stopping the server…".into(),
            Some("Agents keep running, and the new server picks them back up.".into()),
            None,
        ),
        _ if back => (
            "The server is back. Reloading the board…".into(),
            None,
            Some(1.),
        ),
        _ => (
            if kind == "release" {
                format!("Starting {v}…")
            } else {
                "Waiting for the server to come back…".into()
            },
            None,
            None,
        ),
    };
    let overall = (((at as f64) + share.unwrap_or(0.)) / steps.len() as f64 * 100.).round() as i64;
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .child(
                    div()
                        .medium()
                        .text_color(theme::fg())
                        .child(what.clone())
                        .a11y(Node::new(Role::Status).text(what)),
                )
                .child(
                    div()
                        .min_h(px(18.75))
                        .text_px(12.5)
                        .text_color(theme::muted())
                        .children(detail.map(huntaway_a11y::text)),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(4.))
                .children(steps.iter().enumerate().map(|(i, _)| {
                    div()
                        .relative()
                        .h(px(6.))
                        .flex_1()
                        .overflow_hidden()
                        .rounded_full()
                        .bg(theme::line())
                        .when(i < at, |d| d.child(div().absolute().inset_0().rounded_full().bg(theme::accent())))
                        .when(i == at, |d| {
                            let w = share.map_or(0.4, |s| s as f32);
                            d.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(gpui::relative(w))
                                    .rounded_full()
                                    .bg(theme::accent()),
                            )
                        })
                }))
                .a11y(
                    Node::new(Role::ProgressBar)
                        .name("Restart progress")
                        .attr("aria-valuemin", "0")
                        .attr("aria-valuemax", "100")
                        .attr("aria-valuenow", overall.to_string()),
                ),
        )
        .child(div().flex().gap(px(4.)).text_px(11.5).children(steps.iter().enumerate().map(|(i, (_, label))| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(px(4.))
                .text_color(if i < at {
                    theme::muted()
                } else if i == at {
                    theme::fg()
                } else {
                    theme::faint()
                })
                .when(i < at, |d| d.child(huntaway_widgets::icon(Icon::Check, 11., theme::accent())))
                .child(huntaway_a11y::text(*label))
        })))
        .when(restarting, |d| {
            d.child(div().text_px(12.5).text_color(theme::muted()).child(huntaway_a11y::text(
                "This can take a minute, longer on a big board, whose database is backed up before a new version changes it. Please wait, and don't reload or close this window: the board reloads by itself once the server is back.",
            )))
        })
        .into_any_element()
}

/// A warning box (`Warning`).
pub fn warning(children: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .gap(px(8.))
        .rounded(px(6.))
        .bg(theme::alpha(
            theme::status(huntaway_widgets::Status::NeedsAttention),
            0.08,
        ))
        .px(px(12.))
        .py(px(8.))
        .text_px(12.5)
        .text_color(theme::alpha(tw::amber_200(), 0.9))
        .child(div().mt(px(2.)).child(huntaway_widgets::icon(
            Icon::CircleAlert,
            14.,
            tw::amber_200(),
        )))
        .child(div().flex_1().child(children))
}

/// A release's notes as a page's Markdown: headings, list items and paragraphs, with **bold**, `code` and links as
/// runs (`Markdown` over the notes, `.prose-chat`, whose `<strong>`s a check reads).
fn notes(text: &str) -> gpui::AnyElement {
    let mut blocks: Vec<gpui::AnyElement> = vec![];
    for line in text.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let (body, heading, item) = if let Some(h) = line
            .strip_prefix("## ")
            .or(line.strip_prefix("# "))
            .or(line.strip_prefix("### "))
        {
            (h, true, false)
        } else if let Some(i) = line
            .trim_start()
            .strip_prefix("- ")
            .or(line.trim_start().strip_prefix("* "))
        {
            (i, false, true)
        } else {
            (line, false, false)
        };
        // Bold runs, split out.
        let mut runs: Vec<(String, bool)> = vec![];
        for (i, part) in body.split("**").enumerate() {
            if !part.is_empty() {
                runs.push((part.to_string(), i % 2 == 1));
            }
        }
        let plain: String = runs.iter().map(|(t, _)| t.as_str()).collect();
        let mut row = div()
            .flex()
            .flex_wrap()
            .when(heading, |d| d.semibold().text_color(theme::fg()));
        if item {
            row = row.child(div().w(px(16.)).child("•"));
        }
        for (t, bold) in &runs {
            row = row.child(if *bold {
                div()
                    .semibold()
                    .text_color(theme::fg())
                    .child(t.clone())
                    .a11y(Node::new(Role::Strong).text(t.clone()))
                    .into_any_element()
            } else {
                div()
                    .child(t.clone())
                    .a11y(Node::new(Role::Text).text(t.clone()))
                    .into_any_element()
            });
        }
        blocks.push(
            row.a11y(
                Node::new(if heading {
                    Role::Heading(2)
                } else if item {
                    Role::ListItem
                } else {
                    Role::Paragraph
                })
                .key(plain),
            )
            .into_any_element(),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .text_px(12.5)
        .relative()
        .child(huntaway_a11y::open(
            Node::new(Role::Generic).attr("class", "prose-chat"),
        ))
        .children(blocks)
        .into_any_element()
}

impl Render for RestartDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        if current.as_ref().is_some_and(|c| c.phase != "failed") && !self.watched {
            self.watched = true;
        }
        let job = current.filter(|c| c.phase != "failed" || self.started || self.watched);
        let inherited = job.as_ref().is_some_and(|j| j.phase == "failed") && !self.started;
        let in_progress = job.as_ref().is_some_and(|j| j.phase != "failed");
        let restarting = job.as_ref().is_some_and(|j| j.phase == "restarting");
        if restarting && !self.remote {
            self.follow(cx);
        }
        let status = &self.status;
        let running = status["release"]["running"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let rollback_to = match self.version.as_deref() {
            Some("bundled") => "the bundled version".to_string(),
            Some(v) => format!("v{v}"),
            None => "v?".into(),
        };
        let action = match self.kind {
            Kind::Rollback => format!("Roll back to {rollback_to}"),
            Kind::Release => "Update & restart".into(),
            _ if self.target.is_some() => "Update & restart".into(),
            _ if self.rebuild => "Rebuild & restart".into(),
            _ => "Restart".into(),
        };
        let title = match self.kind {
            Kind::Release => "Update Huntaway",
            Kind::Rollback => "Roll back Huntaway",
            _ if self.target.is_some() => "Update server",
            _ => "Rebuild & restart server",
        };
        let this = cx.entity().downgrade();
        let mono = |t: String, color: gpui::Hsla| {
            div()
                .mono()
                .text_color(color)
                .child(t.clone())
                .a11y(Node::new(Role::Text).text(t))
        };
        let mut body = div().flex().flex_col().gap(px(16.)).text_px(13.);
        if job.is_none() {
            if self.kind == Kind::Release
                && let Some(v) = &self.version
            {
                let latest = &status["release"]["latest"];
                let latest = (latest["version"].as_str() == Some(v.as_str())).then_some(latest);
                body = body.child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .text_px(15.)
                        .child(mono(format!("v{running}"), theme::muted().into()))
                        .child(mono("→".into(), theme::faint().into()))
                        .child(mono(format!("v{v}"), theme::fg().into()))
                        .when(
                            latest.is_some_and(|l| l["prerelease"].as_bool() == Some(true)),
                            |d| {
                                d.child(
                                    div()
                                        .text_px(11.)
                                        .text_color(tw::amber_300())
                                        .child(huntaway_a11y::text("prerelease")),
                                )
                            },
                        ),
                );
                if let Some(l) = latest {
                    let url = l["url"].as_str().unwrap_or_default().to_string();
                    let notes_text = l["notes"].as_str().unwrap_or_default().trim().to_string();
                    body = body.child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::line())
                            .bg(theme::alpha(theme::panel(), 0.6))
                            .p(px(12.))
                            .child(
                                div()
                                    .mb(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_px(11.)
                                    .semibold()
                                    .text_color(theme::faint())
                                    .child(
                                        div()
                                            .child("RELEASE NOTES")
                                            .a11y(Node::new(Role::Text).text("Release notes")),
                                    )
                                    .child(
                                        div()
                                            .id("release-github")
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_color(theme::accent())
                                            .hover(|s| s.underline())
                                            .child("On GitHub")
                                            .child(huntaway_widgets::icon(
                                                Icon::ExternalLink,
                                                11.,
                                                theme::accent(),
                                            ))
                                            .on_click({
                                                let url = url.clone();
                                                move |_, _, cx| {
                                                    huntaway_widgets::links::open_url(cx, &url)
                                                }
                                            })
                                            .a11y(
                                                Node::new(Role::Link)
                                                    .text("On GitHub")
                                                    .attr("href", url)
                                                    .attr("target", "_blank"),
                                            ),
                                    ),
                            )
                            .child(div().max_h(px(288.)).child(if notes_text.is_empty() {
                                div()
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text("This release has no notes."))
                                    .into_any_element()
                            } else {
                                notes(&notes_text)
                            })),
                    );
                }
                body = body.child(div().text_color(theme::muted()).child(
                    crate::settings::rich_para(&[
                        (false, "Restarts the server on "),
                        (true, &format!("v{v}")),
                        (
                            false,
                            &format!(
                                ", which is downloaded and checked already, and {}. If the restart fails, this server keeps running v{running}.",
                                if self.remote { "this page follows it until it's back" } else { "the board reloads once it's back" }
                            ),
                        ),
                    ]),
                ));
                if status["release"]["shell"]["outdated"].as_bool() == Some(true) {
                    body = body.child(div().text_px(12.).text_color(theme::faint()).child(
                        huntaway_a11y::text(format!(
                            "The desktop app itself has an update too: {} says how to install it.",
                            if self.remote {
                                "this host's page"
                            } else {
                                "Settings → Server"
                            }
                        )),
                    ));
                }
            }
            if self.kind == Kind::Rollback {
                let to = match self.version.as_deref() {
                    Some("bundled") => vec![(
                        false,
                        "the version that came with the desktop app".to_string(),
                    )],
                    Some(v) => vec![
                        (true, format!("v{v}")),
                        (false, ", the version before this one".into()),
                    ],
                    None => vec![],
                };
                let mut parts: Vec<(bool, String)> =
                    vec![(false, "Restarts the server on ".into())];
                parts.extend(to);
                parts.push((false, ", and doesn't offer ".into()));
                parts.push((true, format!("v{running}")));
                parts.push((
                    false,
                    format!(
                        " again. {}",
                        if self.remote {
                            "This page follows it until it's back."
                        } else {
                            "The board reloads once it's back."
                        }
                    ),
                ));
                let refs: Vec<(bool, &str)> = parts.iter().map(|(c, t)| (*c, t.as_str())).collect();
                body = body
                    .child(div().text_color(theme::muted()).child(crate::settings::rich_para(&refs)))
                    .child(warning(huntaway_a11y::text(format!(
                        "v{running} may have migrated the database, and an older version might not work with it. Roll back only when v{running} doesn't work."
                    ))));
            }
            if matches!(self.kind, Kind::Restart | Kind::Update) {
                let dir = status["source_dir"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let text: Vec<(bool, String)> = if let Some(t) = &self.target {
                    vec![
                        (false, "Fetches ".into()),
                        (true, t.chars().take(7).collect()),
                        (false, format!(", which {} runs, from origin and fast-forwards ", status["update_from"].as_str().unwrap_or_default())),
                        (true, dir.clone()),
                        (false, " to it. Then it rebuilds the UI and server and restarts in place. If either build fails, the current server keeps running.".into()),
                    ]
                } else if self.rebuild {
                    vec![
                        (false, "Rebuilds the UI and the shim from ".into()),
                        (true, dir.clone()),
                        (false, " (installing its dependencies when its lockfile changed), then restarts in place. If either build fails, the current server keeps running.".into()),
                    ]
                } else {
                    vec![(
                        false,
                        "Restarts the server process without rebuilding.".into(),
                    )]
                };
                let refs: Vec<(bool, &str)> = text.iter().map(|(c, t)| (*c, t.as_str())).collect();
                body = body.child(
                    div()
                        .text_color(theme::muted())
                        .child(crate::settings::rich_para(&refs)),
                );
                let commits: Vec<String> = status[if self.target.is_some() {
                    "deployed_commits"
                } else {
                    "new_commits"
                }]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(String::from))
                .collect();
                if !commits.is_empty() {
                    body = body.child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::line())
                            .p(px(12.))
                            .child(
                                div()
                                    .mb(px(6.))
                                    .text_px(11.)
                                    .semibold()
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(if self.target.is_some() {
                                        format!(
                                            "Deployed at {}, not on this server",
                                            status["update_from"].as_str().unwrap_or_default()
                                        )
                                    } else {
                                        format!(
                                            "New on {} since this server started",
                                            status["source_branch"]
                                                .as_str()
                                                .unwrap_or("the checkout")
                                        )
                                    })),
                            )
                            .children(commits.into_iter().map(|c| {
                                div()
                                    .mono()
                                    .text_px(12.)
                                    .text_color(theme::muted())
                                    .truncate()
                                    .child(huntaway_a11y::text(c))
                            })),
                    );
                }
            }
            let agents = status["running_agents"].as_i64().unwrap_or(0);
            if agents > 0 {
                body = body.child(div().text_px(12.5).text_color(theme::muted()).child(huntaway_a11y::text(format!(
                    "{agents} agent{} running. They keep going during the restart and the new server picks them back up.",
                    if agents == 1 { " is" } else { "s are" }
                ))));
            }
            if matches!(self.kind, Kind::Restart | Kind::Update) {
                if status["dirty"].as_bool() == Some(true) {
                    body = body.child(warning(huntaway_a11y::text(if self.target.is_some() {
                        "The source checkout has uncommitted changes, so it can't be updated. Commit or discard them first."
                    } else {
                        "The source checkout has uncommitted changes, and they'll be included in the build."
                    })));
                }
                if let Some(b) = status["source_branch"]
                    .as_str()
                    .filter(|b| *b != "master" && *b != "main")
                {
                    body = body.child(warning(huntaway_a11y::text(format!(
                        "The source checkout is on {b}, not master."
                    ))));
                }
                if !status["source_dir"].is_null() && self.target.is_none() {
                    let this = this.clone();
                    body = body.child(
                        Toggle::new("restart-rebuild", self.rebuild, "Rebuild before restarting")
                            .on_change(move |v, _, cx| {
                                let _ = this.update(cx, |d, cx| {
                                    d.rebuild = v;
                                    cx.notify();
                                });
                            }),
                    );
                }
            }
        }
        if let Some(j) = &job {
            let kind = match self.kind {
                Kind::Release => "release",
                _ if self.target.is_some() => "update",
                Kind::Restart if self.rebuild => "rebuild",
                _ => "restart",
            };
            let mut col = div().flex().flex_col().gap(px(12.));
            col = if j.phase == "failed" {
                col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(tw::red_400())
                        .child(huntaway_widgets::icon(
                            Icon::CircleAlert,
                            15.,
                            tw::red_400(),
                        ))
                        .child(huntaway_a11y::text(phase_label("failed"))),
                )
            } else {
                col.child(progress(
                    kind,
                    j,
                    if self.kind == Kind::Release {
                        self.version.as_deref()
                    } else {
                        None
                    },
                    self.down || !self.client.board().get().connected,
                    self.back,
                ))
            };
            if self.timed_out && !self.back {
                col = col.child(warning(huntaway_a11y::text(NOT_BACK)));
            }
            if let Some(e) = &j.error {
                col = col.child(
                    div()
                        .rounded(px(4.))
                        .bg(theme::alpha(tw::red_500(), 0.1))
                        .p(px(8.))
                        .mono()
                        .text_px(11.5)
                        .text_color(tw::red_300())
                        .child(huntaway_a11y::text(e.clone())),
                );
            }
            if !j.log.is_empty() {
                col = col.child(
                    div()
                        .max_h(px(288.))
                        .overflow_hidden()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(gpui::rgb(0x0c0c10))
                        .p(px(8.))
                        .mono()
                        .text_px(11.5)
                        .text_color(gpui::rgb(0xb9b9c8))
                        .child(huntaway_a11y::text(j.log.join("\n"))),
                );
            }
            if j.phase == "failed" {
                col = col.child(div().text_px(12.).text_color(theme::muted()).child(
                    huntaway_a11y::text(format!(
                        "The server is still running {}.",
                        if matches!(self.kind, Kind::Release | Kind::Rollback) {
                            format!("v{running}")
                        } else {
                            "the previous build".into()
                        }
                    )),
                ));
            }
            body = body.child(col);
        }
        let closable = !in_progress || self.timed_out;
        let show_action = job.as_ref().is_none_or(|j| j.phase == "failed");
        let (close_a, close_b, act) = (self.on_close.clone(), self.on_close.clone(), this.clone());
        let label = if inherited {
            format!("{action}…")
        } else if job.is_some() {
            "Try again".into()
        } else {
            action
        };
        let disabled = self.busy
            || (matches!(self.kind, Kind::Release | Kind::Rollback) && self.version.is_none());
        body = body.child(
            modal_footer()
                .gap(px(16.))
                .children(self.error.clone().map(crate::settings::error_text_line))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .when(closable, |d| {
                            d.child(
                                Button::new("restart-close")
                                    .ghost()
                                    .label("Close")
                                    .on_click(move |_, _, cx| close_a(cx)),
                            )
                        })
                        .when(show_action, |d| {
                            let rollback = self.kind == Kind::Rollback && !inherited;
                            d.child(
                                Button::new("restart-go")
                                    .variant(if rollback {
                                        huntaway_widgets::controls::Variant::Danger
                                    } else {
                                        huntaway_widgets::controls::Variant::Primary
                                    })
                                    .disabled(disabled)
                                    .icon(
                                        if self.kind == Kind::Rollback {
                                            Icon::Undo2
                                        } else {
                                            Icon::RotateCw
                                        },
                                        13.,
                                    )
                                    .label(label)
                                    .on_click(move |_, _, cx| {
                                        let _ = act.update(cx, |d, cx| {
                                            if inherited {
                                                // Back to this dialog's own confirm, rather than a retry.
                                                d.watched = false;
                                                d.asked = None;
                                                d.status["restart"] = Value::Null;
                                                cx.notify();
                                            } else {
                                                d.start(cx)
                                            }
                                        });
                                    }),
                            )
                        }),
                ),
        );
        Modal::new("restart", SharedString::from(title), move |_, cx| {
            if closable {
                close_b(cx)
            }
        })
        .max_width(672.)
        .child(body)
    }
}
