//! A server's release parts (settings/server/Releases.tsx) and a linked host's server (server/RemoteServer.tsx): the
//! release checks of a host with `--release-updates` (what they found, the background download, Check now over
//! `admin.checkRelease`, Include prereleases as its `release_prereleases`, Roll back), the desktop app's own update
//! (`ShellNotice`: its command, or where the app's preload can install its package, Install with its progress), and the
//! restart dialog ([`crate::restart::RestartDialog`]) for this host's server and a linked one's.

use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, App, AppContext, Context, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{Rich, card, time_ago};
use super::server::compare_versions;
use crate::restart::{Kind, RestartDialog, mb, phase_label, staged_release};

/// The desktop app's own update, where its preload has it (`shellUpdater`): what kind of install it can replace, and
/// the update, which reports its progress (`{phase, version, bytes, total}`) and fails with why.
pub trait ShellUpdater {
    fn kind(&self) -> Option<String>;
    fn update(&self, on_progress: Rc<dyn Fn(Value)>)
    -> LocalBoxFuture<'static, Result<(), String>>;
    /// The notice's `shell` (`{version, install, path, outdated, package, error}`) when the app decides itself
    /// whether it has an update (the GPUI desktop app, huntaway-desktop's `update::shell`), in place of the server's
    /// `release.shell`, which describes an app that passed itself to the server. `release` is the server's.
    fn shell(&self, _release: &Value) -> Option<Value> {
        None
    }
}

struct Shell(Rc<dyn ShellUpdater>);
impl gpui::Global for Shell {}

/// Sets the desktop app's updater (the web build, where the page is in the app).
pub fn set_shell_updater(cx: &mut App, u: Rc<dyn ShellUpdater>) {
    cx.set_global(Shell(u));
}

/// The text of a run, in the page's mono.
fn mono(t: impl Into<SharedString>, color: impl Into<gpui::Hsla>) -> AnyElement {
    let t: SharedString = t.into();
    div()
        .mono()
        .text_color(color.into())
        .child(t.clone())
        .a11y(Node::new(Role::Text).text(t))
        .into_any_element()
}

fn line(children: Vec<AnyElement>) -> gpui::Div {
    div().flex().flex_wrap().items_baseline().children(children)
}

/// A time of day as `localeTimeString(…, { hour: "numeric", minute: "2-digit" })` says it in English (UTC: the page has
/// no time zone of its own here).
fn clock_time(ms: i64) -> String {
    let mins = ms.div_euclid(60_000);
    let (h, m) = (mins.div_euclid(60).rem_euclid(24), mins.rem_euclid(60));
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
}

fn text(t: impl Into<SharedString>) -> AnyElement {
    huntaway_a11y::text(t.into()).into_any_element()
}

impl SettingsPage {
    /// Opens the restart dialog for `host`'s server (`remote`: a linked host's, whose page follows it).
    pub(super) fn open_restart(
        &mut self,
        host: &str,
        remote: bool,
        status: Value,
        kind: Kind,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let started = this.clone();
        let boot = status["boot_id"].as_str().unwrap_or_default().to_string();
        let host_s = host.to_string();
        let dialog = cx.new(|cx| {
            RestartDialog::new(
                self.client.clone(),
                host.to_string(),
                remote,
                status,
                kind,
                move |cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.dialog = None;
                        cx.notify();
                    });
                },
                remote.then(|| {
                    Rc::new(move |cx: &mut App| {
                        let (host, boot) = (host_s.clone(), boot.clone());
                        let _ = started.update(cx, |p, cx| {
                            p.local.remote_watching.insert(host, boot);
                            cx.notify();
                        });
                    }) as crate::restart::OnApp
                }),
                cx,
            )
        });
        self.dialog = Some(super::Dialog::Restart(dialog));
        cx.notify();
    }

    /// The release checks of `host`'s server (`Releases`).
    pub(super) fn releases_panel(
        &mut self,
        host: &str,
        status: &Value,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let release = &status["release"];
        let latest = &release["latest"];
        let check = self.action(&format!("check-release-{host}"));
        let toggle = self.action(&format!("prereleases-{host}"));
        let running = release["running"].as_str().unwrap_or_default();
        let repo = release["repo"].as_str().unwrap_or_default().to_string();
        let (muted, fg) = (theme::muted(), theme::fg());
        let mut head: Vec<AnyElement> = vec![];
        if latest.is_object() {
            let v = latest["version"].as_str().unwrap_or_default();
            let mut tail = String::new();
            if latest["prerelease"].as_bool() == Some(true) {
                tail.push_str(" (prerelease)");
            }
            if let Some(p) = latest["published_at"].as_str() {
                tail.push_str(&format!(", published {}", time_ago(p)));
            }
            if latest["newer"].as_bool() != Some(true) {
                tail.push_str(
                    if compare_versions(v, running) == Some(std::cmp::Ordering::Equal) {
                        ", which this server runs"
                    } else {
                        ", older than this server"
                    },
                );
            }
            let url = latest["url"].as_str().unwrap_or_default().to_string();
            head.push(
                line(vec![
                    text("Latest release on "),
                    mono(repo.clone(), muted),
                    text(": "),
                    div()
                        .id(SharedString::from(format!("release-link-{host}")))
                        .mono()
                        .text_color(fg)
                        .hover(|s| s.underline())
                        .child(format!("v{v}"))
                        .on_click({
                            let url = url.clone();
                            move |_, _, cx| huntaway_widgets::links::open_url(cx, &url)
                        })
                        .a11y(
                            Node::new(Role::Link)
                                .text(format!("v{v}"))
                                .attr("href", url),
                        )
                        .into_any_element(),
                    text(tail),
                ])
                .into_any_element(),
            );
        } else if release["checked_at"].is_string() {
            head.push(
                line(vec![
                    text("No release on "),
                    mono(repo.clone(), muted),
                    text(format!(
                        " has a server for this platform{}",
                        if release["prereleases"].as_bool() == Some(true) {
                            ""
                        } else {
                            " (not counting prereleases)"
                        }
                    )),
                ])
                .into_any_element(),
            );
        } else {
            head.push(
                line(vec![text("Releases on "), mono(repo.clone(), muted)]).into_any_element(),
            );
        }
        head.push(
            div()
                .child(text(match release["checked_at"].as_str() {
                    Some(t) => format!("Checked {}", time_ago(t)),
                    None => "Not checked yet".into(),
                }))
                .into_any_element(),
        );
        let this = cx.entity().downgrade();
        let host_s = host.to_string();
        let check_btn = {
            let (this, host) = (this.clone(), host_s.clone());
            Button::new(SharedString::from(format!("check-release-{host}")))
                .small()
                .disabled(check.busy)
                .map(|b| {
                    if check.busy {
                        b.child(huntaway_widgets::loading::spinner(13., theme::fg()))
                    } else {
                        b.icon(Icon::RefreshCw, 13.)
                    }
                })
                .label("Check now")
                .on_click(move |_, _, cx| {
                    let host = host.clone();
                    let _ = this.update(cx, |p, cx| {
                        p.local.release_last.insert(host.clone(), "check");
                        p.mutate(
                            &format!("check-release-{host}"),
                            &host,
                            "admin.checkRelease",
                            Value::Null,
                            |_, _, _| {},
                            cx,
                        )
                    });
                })
        };
        let mut rows: Vec<AnyElement> = vec![
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(div().flex().flex_col().gap(px(6.)).children(head))
                .child(check_btn)
                .into_any_element(),
        ];
        if let Some(e) = release["error"].as_str() {
            rows.push(
                div()
                    .mono()
                    .text_px(11.5)
                    .text_color(tw::red_300())
                    .child(text(e.to_string()))
                    .children(release["rate_limit_reset"].as_str().map(|r| {
                        let at = crate::data::parse_time(r)
                            .map(clock_time)
                            .unwrap_or_default();
                        div()
                            .text_color(theme::muted())
                            .child(text(format!("GitHub's rate limit resets at {at}.")))
                    }))
                    .into_any_element(),
            );
        }
        let d = &release["download"];
        if d.is_object() {
            let v = d["version"].as_str().unwrap_or_default();
            if d["phase"].as_str() == Some("failed") {
                rows.push(
                    div()
                        .text_color(tw::red_300())
                        .child(text(format!(
                            "Downloading v{v} failed{}. It's tried again on the next check.",
                            d["error"]
                                .as_str()
                                .map(|e| format!(": {e}"))
                                .unwrap_or_default()
                        )))
                        .into_any_element(),
                );
            } else {
                let bytes = d["bytes"].as_f64().unwrap_or(0.);
                let total = d["total"].as_f64();
                let what = match d["phase"].as_str() {
                    Some("downloading") => format!(
                        "Downloading v{v} in the background: {}{}",
                        mb(bytes),
                        total.map(|t| format!(" of {}", mb(t))).unwrap_or_default()
                    ),
                    Some("verifying") => format!("Checking the download of v{v}…"),
                    _ => format!("Unpacking v{v} and checking that it runs…"),
                };
                let share = (d["phase"].as_str() == Some("downloading"))
                    .then_some(total)
                    .flatten()
                    .map(|t| (bytes / t).min(1.));
                rows.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(huntaway_widgets::loading::spinner(12., theme::accent()))
                                .child(text(what)),
                        )
                        .children(share.map(|s| {
                            div()
                                .h(px(4.))
                                .w_full()
                                .max_w(px(384.))
                                .overflow_hidden()
                                .rounded_full()
                                .bg(theme::line())
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(s as f32))
                                        .rounded_full()
                                        .bg(theme::accent()),
                                )
                        }))
                        .into_any_element(),
                );
            }
        }
        if let Some(staged) = release["staged"]
            .as_str()
            .filter(|s| compare_versions(s, running).is_some_and(|o| o.is_gt()))
        {
            rows.push(
                div()
                    .text_color(fg)
                    .child(text(format!(
                        "v{staged} is downloaded and checked: Update restarts the server on it."
                    )))
                    .into_any_element(),
            );
        }
        let bad: Vec<String> = release["bad"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(|v| format!("v{v}")))
            .collect();
        if !bad.is_empty() {
            rows.push(
                line(vec![
                    text("Not offered again (rolled back from, or didn't start): "),
                    mono(bad.join(", "), muted),
                ])
                .into_any_element(),
            );
        }
        let last = self
            .local
            .release_last
            .get(host)
            .copied()
            .unwrap_or("check");
        if let Some(e) = if last == "check" {
            check.error
        } else {
            toggle.error
        } {
            rows.push(
                div()
                    .text_color(tw::red_400())
                    .child(text(e))
                    .into_any_element(),
            );
        }
        let prereleases = self
            .local
            .prereleases
            .get(host)
            .copied()
            .unwrap_or(release["prereleases"].as_bool() == Some(true));
        // The toggle's value shows until the server's status has it.
        if self.local.prereleases.get(host).copied() == release["prereleases"].as_bool()
            && !toggle.busy
        {
            self.local.prereleases.remove(host);
        }
        let toggle_el = {
            let (this, host) = (this.clone(), host_s.clone());
            Toggle::new(
                SharedString::from(format!("prereleases-{host}")),
                prereleases,
                "Include prereleases",
            )
            .on_change(move |on, _, cx| {
                let host = host.clone();
                let _ = this.update(cx, |p, cx| {
                    p.local.prereleases.insert(host.clone(), on);
                    p.local.release_last.insert(host.clone(), "toggle");
                    p.mutate(
                        &format!("prereleases-{host}"),
                        &host,
                        "host.updateSettings",
                        json!({"patch": {"release_prereleases": on}}),
                        |p, _, _| {
                            p.client.invalidate(
                                &p.client.board().get().local_host_id.unwrap_or_default(),
                                &["admin"],
                            )
                        },
                        cx,
                    );
                });
            })
        };
        let rollback = release["rollback_to"].as_str().map(|r| {
            let to = if r == "bundled" {
                "the bundled version".to_string()
            } else {
                format!("v{r}")
            };
            let (this, host, status) = (this.clone(), host_s.clone(), status.clone());
            Button::new(SharedString::from(format!("rollback-{host}")))
                .small()
                .icon(Icon::Undo2, 13.)
                .label(format!("Roll back to {to}"))
                .on_click(move |_, _, cx| {
                    let (host, status) = (host.clone(), status.clone());
                    let _ = this.update(cx, |p, cx| {
                        p.open_restart(&host, remote, status, Kind::Rollback, cx)
                    });
                })
        });
        rows.push(
            div()
                .pt(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(toggle_el)
                .children(rollback)
                .into_any_element(),
        );
        card()
            .mt(px(12.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_px(12.5)
            .text_color(muted)
            .children(rows)
            .into_any_element()
    }

    /// The desktop app's own update (`ShellNotice`); `remote`: a linked host's app, which only that host's app updates.
    pub(super) fn shell_notice(
        &mut self,
        host: &str,
        release: &Value,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let updater = cx.try_global::<Shell>().map(|s| s.0.clone());
        let own = updater
            .as_ref()
            .filter(|_| !remote)
            .and_then(|u| u.shell(release));
        let shell = own.as_ref().unwrap_or(&release["shell"]);
        if !shell.is_object() || shell["outdated"].as_bool() != Some(true) {
            return None;
        }
        let pkg = &shell["package"];
        let latest = &release["latest"];
        let install = shell["install"].as_str().unwrap_or_default().to_string();
        let kind = updater.as_ref().and_then(|u| u.kind());
        let can = !remote && pkg.is_object() && kind.as_deref() == Some(install.as_str());
        let key = format!("shell-{host}");
        let progress = self.local.shell_progress.get(&key).cloned();
        let err = self
            .local
            .shell_error
            .get(&key)
            .cloned()
            .or_else(|| shell["error"].as_str().map(str::to_owned));
        let copied = self.local.copied.as_deref() == Some(key.as_str());
        let command = (install == "pacman" && pkg.is_object())
            .then(|| format!("sudo pacman -U {}", pkg["url"].as_str().unwrap_or_default()));
        let latest_v = latest["version"]
            .as_str()
            .map_or("The latest release".to_string(), |v| format!("v{v}"));
        let this = cx.entity().downgrade();
        let mut say = format!("{latest_v} comes with a new version of the app itself");
        if let Some(v) = shell["version"].as_str() {
            say.push_str(&format!(" (this one is v{v})"));
        }
        say.push_str(", which");
        say.push_str(if can {
            " the app can install itself."
        } else if remote {
            " that host's app installs from its own Settings → Server."
        } else {
            " the board can't install."
        });
        let mut col = div()
            .mt(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::alpha(theme::accent(), 0.3))
            .bg(theme::alpha(theme::accent(), 0.06))
            .p(px(16.))
            .text_px(12.5)
            .text_color(theme::muted())
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        // It wraps beside the button, as the React page's flex item shrinks.
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().medium().text_color(theme::fg()).child(text(format!(
                                "The desktop app {}has an update",
                                if remote { "on this host " } else { "" }
                            ))))
                            .child(div().child(text(say))),
                    )
                    .when(can, |d| {
                        let (this, key, updater) = (this.clone(), key.clone(), updater.clone());
                        d.child(
                            Button::new(SharedString::from(format!("{key}-install")))
                                .small()
                                .primary()
                                .disabled(progress.is_some())
                                .map(|b| {
                                    if progress.is_some() {
                                        b.child(huntaway_widgets::loading::spinner(
                                            13.,
                                            theme::fg(),
                                        ))
                                    } else {
                                        b.icon(Icon::Download, 13.)
                                    }
                                })
                                .label(if kind.as_deref() == Some("pacman") {
                                    "Install"
                                } else {
                                    "Update app"
                                })
                                .on_click(move |_, _, cx| {
                                    let Some(u) = updater.clone() else { return };
                                    let key = key.clone();
                                    let _ = this.update(cx, |p, cx| {
                                        p.local
                                            .shell_progress
                                            .insert(key.clone(), json!({"phase": "checking"}));
                                        p.local.shell_error.remove(&key);
                                        let (tx, mut rx) =
                                            futures::channel::mpsc::unbounded::<Value>();
                                        let run = u.update(Rc::new(move |v| {
                                            let _ = tx.unbounded_send(v);
                                        }));
                                        let k = key.clone();
                                        cx.spawn(async move |this, cx| {
                                            use futures::StreamExt;
                                            while let Some(v) = rx.next().await {
                                                let k = k.clone();
                                                if this
                                                    .update(cx, |p, cx| {
                                                        p.local.shell_progress.insert(k, v);
                                                        cx.notify();
                                                    })
                                                    .is_err()
                                                {
                                                    return;
                                                }
                                            }
                                        })
                                        .detach();
                                        cx.spawn(async move |this, cx| {
                                            // On success the app quits and relaunches, so the progress stays.
                                            if let Err(e) = run.await {
                                                let _ = this.update(cx, |p, cx| {
                                                    p.local.shell_progress.remove(&key);
                                                    p.local.shell_error.insert(key, e);
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                        cx.notify();
                                    });
                                }),
                        )
                    }),
            );
        if let Some(p) = &progress {
            let v = p["version"]
                .as_str()
                .map_or("the new app".to_string(), |v| format!("v{v}"));
            let what = match p["phase"].as_str() {
                Some("checking") => "Looking up the latest release…".to_string(),
                Some("downloading") => format!(
                    "Downloading {v}: {}{}",
                    mb(p["bytes"].as_f64().unwrap_or(0.)),
                    p["total"]
                        .as_f64()
                        .map(|t| format!(" of {}", mb(t)))
                        .unwrap_or_default()
                ),
                Some("installing") => {
                    format!("Installing {v}: enter your password when the system asks for it")
                }
                _ => format!(
                    "{}. Restarting the app…",
                    if kind.as_deref() == Some("appimage") {
                        "Replaced the AppImage".to_string()
                    } else {
                        format!("Installed {v}")
                    }
                ),
            };
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(huntaway_widgets::loading::spinner(12., theme::accent()))
                    .child(text(what)),
            );
        }
        if let Some(cmd) = command {
            let (this, key, c) = (this.clone(), key.clone(), cmd.clone());
            col = col.child(
                div()
                    .child(div().mb(px(4.)).child(text(format!(
                        "{} its package with:",
                        if can { "Or install" } else { "Install" }
                    ))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::line())
                            .bg(gpui::rgb(0x0c0c10))
                            .py(px(6.))
                            .pr(px(6.))
                            .pl(px(10.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .mono()
                                    .text_px(11.5)
                                    .text_color(gpui::rgb(0xb9b9c8))
                                    .child(text(cmd.clone())),
                            )
                            .child(
                                Button::new(SharedString::from(format!("{key}-copy")))
                                    .small()
                                    .ghost()
                                    .title("Copy the command")
                                    .icon(Icon::Copy, 12.)
                                    .label(if copied { "Copied" } else { "Copy" })
                                    .on_click(move |_, _, cx| {
                                        crate::clipboard::copy_text(cx, &c);
                                        let key = key.clone();
                                        let _ = this.update(cx, |p, cx| {
                                            p.local.copied = Some(key.clone());
                                            let bg = cx.background_executor().clone();
                                            cx.spawn(async move |this, cx| {
                                                bg.timer(std::time::Duration::from_millis(1500))
                                                    .await;
                                                let _ = this.update(cx, |p, cx| {
                                                    if p.local.copied.as_deref()
                                                        == Some(key.as_str())
                                                    {
                                                        p.local.copied = None;
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .detach();
                                            cx.notify();
                                        });
                                    }),
                            ),
                    ),
            );
        } else if install == "appimage" && pkg.is_object() {
            col = col.child(div().child(text(format!(
                "{} the new AppImage and put it in place of {}.",
                if can { "Or download" } else { "Download" },
                shell["path"].as_str().unwrap_or("this one")
            ))));
        } else if install == "mac" {
            col = col.child(div().child(text("Download the dmg from the release's page and open it, then drag Huntaway to Applications.")));
        } else {
            col = col.child(div().child(text("Download it from the release's page.")));
        }
        if let Some(e) = err {
            col = col.child(div().text_color(tw::red_400()).child(text(e)));
        }
        Some(col.into_any_element())
    }

    /// A linked host's server (`RemoteServer`): followed by polling its `admin.status` through the hub's relay.
    pub(super) fn remote_server(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let watching = self.local.remote_watching.get(host).cloned();
        let downloading = self.local.remote_downloading.contains(host);
        let every = if watching.is_some() {
            2
        } else if downloading {
            3
        } else {
            10
        };
        let read = self.query(
            host,
            "admin.status",
            Value::Null,
            huntaway_client::query::QueryOptions {
                refresh: Some(std::time::Duration::from_millis(if watching.is_some() {
                    1500
                } else {
                    every * 1000
                })),
                focus: false,
            },
            cx,
        );
        let current = read.value.clone().and_then(Result::ok);
        if let Some(s) = &current {
            self.local.remote_last.insert(host.to_string(), s.clone());
        }
        let status = current.or_else(|| self.local.remote_last.get(host).cloned());
        let down = read.value.as_ref().is_some_and(|r| r.is_err());
        let now_downloading = status.as_ref().is_some_and(|s| {
            s["release"]["download"].is_object()
                && s["release"]["download"]["phase"].as_str() != Some("failed")
        });
        if now_downloading != downloading {
            if now_downloading {
                self.local.remote_downloading.insert(host.to_string());
            } else {
                self.local.remote_downloading.remove(host);
            }
        }
        if let (Some(w), Some(s)) = (&watching, &status)
            && (s["boot_id"].as_str() != Some(w.as_str())
                || s["restart"]["phase"].as_str() == Some("failed"))
        {
            self.local.remote_watching.remove(host);
        }
        let busy = self.local.remote_watching.contains_key(host);
        let (muted, fg) = (theme::muted(), theme::fg());
        let this = cx.entity().downgrade();
        let staged = status.as_ref().and_then(staged_release);
        let release = status
            .as_ref()
            .map(|s| s["release"].clone())
            .filter(|r| r.is_object());
        let mut buttons: Vec<AnyElement> = vec![];
        if let (Some(v), Some(s)) = (&staged, &status) {
            let (this, host, s) = (this.clone(), host.to_string(), s.clone());
            buttons.push(
                Button::new("remote-update")
                    .small()
                    .primary()
                    .disabled(busy)
                    .icon(Icon::Download, 13.)
                    .label(format!("Update to v{v}"))
                    .on_click(move |_, _, cx| {
                        let (host, s) = (host.clone(), s.clone());
                        let _ = this.update(cx, |p, cx| {
                            p.open_restart(&host, true, s, Kind::Release, cx)
                        });
                    })
                    .into_any_element(),
            );
        }
        {
            let (this, host, s) = (this.clone(), host.to_string(), status.clone());
            buttons.push(
                Button::new("remote-restart")
                    .small()
                    .disabled(status.is_none() || busy)
                    .icon(Icon::RotateCw, 13.)
                    .label(
                        if status.as_ref().is_some_and(|s| !s["source_dir"].is_null()) {
                            "Rebuild & restart"
                        } else {
                            "Restart"
                        },
                    )
                    .on_click(move |_, _, cx| {
                        let Some(s) = s.clone() else { return };
                        let host = host.clone();
                        let _ = this.update(cx, |p, cx| {
                            p.open_restart(&host, true, s, Kind::Restart, cx)
                        });
                    })
                    .into_any_element(),
            );
        }
        let mut lines: Vec<AnyElement> = vec![];
        match &status {
            None => lines.push(
                div()
                    .child(text(if down {
                        "It doesn't answer."
                    } else {
                        "Loading…"
                    }))
                    .into_any_element(),
            ),
            Some(s) => {
                lines.extend(super::server::running_server(s, None));
                if let Some(dir) = s["source_dir"].as_str() {
                    let mut r = Rich::new().sans("Builds from ", muted).mono(dir, muted);
                    if let Some(b) = s["source_branch"].as_str() {
                        r = r.sans(" on ", muted).mono(b, muted);
                    }
                    let n = s["new_commits"].as_array().map_or(0, Vec::len);
                    if n > 0 {
                        r = r.sans(&format!(", {n} new commit(s) there"), theme::accent());
                    }
                    lines.push(div().child(r.para(12.5, 18.75)).into_any_element());
                } else if release.is_none() {
                    lines.push(div().child(text("Not running from a source checkout, so it can restart but not rebuild.")).into_any_element());
                }
                lines.push(
                    div()
                        .child(text("Agents keep running through a restart."))
                        .into_any_element(),
                );
            }
        }
        let job = status
            .as_ref()
            .map(|s| s["restart"].clone())
            .filter(|r| r.is_object());
        if busy {
            let phase = job
                .as_ref()
                .and_then(|j| j["phase"].as_str())
                .unwrap_or("starting");
            lines.push(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(fg)
                    .child(huntaway_widgets::loading::spinner(14., theme::accent()))
                    .child(text(if down {
                        "Restarting, waiting for it to come back…".to_string()
                    } else {
                        phase_label(phase)
                    }))
                    .into_any_element(),
            );
        }
        if let Some(j) = &job
            && j["phase"].as_str() == Some("failed")
        {
            lines.push(
                div()
                    .rounded(px(4.))
                    .bg(theme::alpha(tw::red_500(), 0.1))
                    .p(px(8.))
                    .mono()
                    .text_px(11.5)
                    .text_color(tw::red_300())
                    .child(text(j["error"].as_str().unwrap_or_default().to_string()))
                    .into_any_element(),
            );
        }
        let mut out = super::host_page::section_box()
            .child(
                div()
                    .mb(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(super::host_page::section_title("Server").mb(px(0.)))
                    .child(div().flex().gap(px(8.)).children(buttons)),
            )
            .child(
                card()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_px(12.5)
                    .text_color(muted)
                    .children(lines),
            );
        if let (Some(s), Some(r)) = (&status, &release) {
            out = out.child(self.releases_panel(host, s, true, cx));
            if let Some(n) = self.shell_notice(host, r, true, cx) {
                out = out.child(n);
            }
        }
        out.into_any_element()
    }
}
