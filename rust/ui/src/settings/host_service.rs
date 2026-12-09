//! A host's systemd service (server/RemoteServer.tsx's `HostService`) and computer use on it (HostDesktop.tsx): sections
//! of a host's page. The service is in the host's `admin.status`, followed by polling it through a switch; Cua Driver and
//! whether agents may use the desktop are its `desktop.*`.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px, relative,
};
use huntaway_client::query::QueryOptions;
use huntaway_protocol::contracts::{DesktopStatus, DesktopStatusInstalledSource};
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::SettingsPage;
use super::host_page::{section_box, section_title};
use super::parts::{Para, Rich, time_ago};

/// The error boxes of a host's page (`rounded bg-red-500/10 p-2 font-mono text-[11.5px] whitespace-pre-wrap`).
pub fn failure_box(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .rounded(px(4.))
        .bg(theme::alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .mono()
        .text_px(11.5)
        .line_height(px(17.25))
        .text_color(tw::red_300())
        .child(huntaway_a11y::text(text.into()))
}

/// A log that follows its end (`<pre ref={logRef}>`): as lines come, it scrolls to the last.
pub fn log_box(
    id: impl Into<SharedString>,
    text: String,
    size: f32,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let state = window.use_keyed_state(id.clone(), cx, |_, _| (gpui::ScrollHandle::new(), 0usize));
    let scroll = state.update(cx, |(scroll, shown), _| {
        if *shown != text.len() {
            *shown = text.len();
            scroll.scroll_to_bottom();
        }
        scroll.clone()
    });
    div()
        .id(id)
        .relative()
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Pre).scroll_handle(&scroll),
        ))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(gpui::rgb(0x0c0c10))
        .p(px(8.))
        .mono()
        .text_px(size)
        .text_color(gpui::rgb(0xb9b9c8))
        .child(huntaway_a11y::text(text))
        .child(huntaway_a11y::close_scroller())
}

/// A section's heading with its buttons at the right (`mb-1 flex items-center justify-between gap-2`).
fn heading(title: &str, buttons: Vec<AnyElement>) -> gpui::Div {
    div()
        .mb(px(4.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(section_title(title).mb(px(0.)))
        .child(div().flex().items_center().gap(px(8.)).children(buttons))
}

/// Under the heading: `text-[12.5px] text-muted`, its lines `gap` apart.
fn lines(gap: f32, children: Vec<AnyElement>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .text_px(12.5)
        .line_height(px(18.75))
        .text_color(theme::muted())
        .children(children)
}

/// Where the server runs, of its systemd service (`HostService`'s lines).
fn service_lines(svc: &Value) -> Vec<AnyElement> {
    let (muted, fg) = (theme::muted(), theme::fg());
    let on = |k: &str| svc[k].as_bool() == Some(true);
    let text = |k: &str| svc[k].as_str().unwrap_or_default().to_string();
    let first = if on("running") {
        Rich::new()
            .sans("Runs as the user service ", muted)
            .mono(&text("unit"), fg)
            .sans(
                &if !on("enabled") {
                    ", which isn't enabled.".to_string()
                } else if on("linger") {
                    ", started at boot.".to_string()
                } else {
                    format!(", started when {} logs in.", text("user"))
                },
                muted,
            )
    } else if let Some(other) = svc["other"].as_str() {
        Rich::new()
            .sans("Runs as the systemd service ", muted)
            .mono(other, fg)
            .sans(", which keeps it running.", muted)
    } else if on("installed") {
        Rich::new().mono(&text("unit"), fg).sans(
            " is installed, but this server was started some other way. Restart it under the service to have systemd \
             keep it running.",
            muted,
        )
    } else {
        Rich::new().sans(
            "Run this host as a user systemd service, so it starts at boot and comes back if it stops. A hub that links \
             it over SSH needs it running.",
            muted,
        )
    };
    let mut out = vec![first.para(12.5, 18.75).into_any_element()];
    if on("running") && !on("linger") {
        let user = text("user");
        out.push(
            Rich::new()
                .sans(&format!("Lingering is off for {user}: "), muted)
                .mono(&format!("sudo loginctl enable-linger {user}"), muted)
                .sans(" on that machine starts it at boot.", muted)
                .para(12.5, 18.75)
                .into_any_element(),
        );
    }
    out
}

impl SettingsPage {
    /// `host`'s `admin.status` read every `every` (`useServerStatus`): the last one read, kept while the host doesn't
    /// answer, and whether it doesn't.
    pub(super) fn followed_status(
        &mut self,
        host: &str,
        every: Duration,
        cx: &mut Context<Self>,
    ) -> (Option<Value>, bool) {
        let read = self.query(
            host,
            "admin.status",
            Value::Null,
            QueryOptions {
                refresh: Some(every),
                focus: false,
            },
            cx,
        );
        let current = read.value.clone().and_then(Result::ok);
        if let Some(s) = &current {
            self.local.remote_last.insert(host.to_string(), s.clone());
        }
        let status = current
            .clone()
            .or_else(|| self.local.remote_last.get(host).cloned());
        let down = read.value.as_ref().is_some_and(|r| r.is_err())
            || (current.is_none() && status.is_some());
        (status, down)
    }

    /// A host on Linux with systemd: whether it runs as a user service, and if not, Install service, which writes the
    /// unit, turns lingering on and restarts the host under it (`HostService`).
    pub(super) fn host_service(
        &mut self,
        host: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The boot id before the switch: it's over when that changes, or the switch fails.
        let watching = self.local.service_watching.get(host).cloned();
        let every = if watching.is_some() { 1_500 } else { 30_000 };
        let (status, _) = self.followed_status(host, Duration::from_millis(every), cx);
        let status = status?;
        let failed = status["restart"]["phase"].as_str() == Some("failed");
        if watching.is_some_and(|w| status["boot_id"].as_str() != Some(w.as_str()) || failed) {
            self.local.service_watching.remove(host);
            self.draw_again(cx);
        }
        let watching = self.local.service_watching.contains_key(host);
        let svc = status["service"].clone();
        if !svc.is_object() {
            return None;
        }
        let installed = svc["installed"].as_bool() == Some(true);
        let mut buttons = vec![];
        if svc["running"].as_bool() != Some(true) && !svc["other"].is_string() {
            let (this, host) = (cx.entity().downgrade(), host.to_string());
            let (svc, boot) = (
                svc.clone(),
                status["boot_id"].as_str().unwrap_or_default().to_string(),
            );
            buttons.push(
                Button::new("install-service")
                    .small()
                    .disabled(watching)
                    .label(if installed {
                        "Restart under the service"
                    } else {
                        "Install service"
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.ask_install_service(&host, &svc, boot.clone(), cx)
                        });
                    })
                    .into_any_element(),
            );
        }
        let mut body = service_lines(&svc);
        if watching {
            body.push(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::fg())
                    .child(spinner(14., theme::accent()))
                    .child(huntaway_a11y::text(format!(
                        "Restarting under {}…",
                        svc["unit"].as_str().unwrap_or_default()
                    )))
                    .into_any_element(),
            );
        } else if failed {
            let why = status["restart"]["error"].as_str().unwrap_or_default();
            body.push(failure_box(why.to_string()).into_any_element());
        }
        Some(
            section_box()
                .child(heading("Service", buttons))
                .child(lines(4., body))
                .into_any_element(),
        )
    }

    fn ask_install_service(
        &mut self,
        host: &str,
        svc: &Value,
        boot: String,
        cx: &mut Context<Self>,
    ) {
        let installed = svc["installed"].as_bool() == Some(true);
        let text = |k: &str| svc[k].as_str().unwrap_or_default().to_string();
        let (unit, path, user) = (text("unit"), text("path"), text("user"));
        let (client, host) = (self.client.clone(), host.to_string());
        let (this, close) = (cx.entity().downgrade(), cx.entity().downgrade());
        let modal = cx.new(|_| {
            ConfirmModal::new(
                if installed {
                    format!("Restart under {unit}")
                } else {
                    "Install service".into()
                },
                vec![],
                if installed {
                    "Restart under it"
                } else {
                    "Install & restart"
                },
                move |_, cx| {
                    let call = client.mutate(&host, "admin.installService", Value::Null);
                    let (this, host, boot) = (this.clone(), host.clone(), boot.clone());
                    cx.spawn(async move |cx| {
                        call.await.map_err(|e| e.to_string())?;
                        let _ = this.update(cx, |p, cx| {
                            p.local.service_watching.insert(host, boot);
                            cx.notify();
                        });
                        Ok(())
                    })
                },
                move |_, cx| {
                    let _ = close.update(cx, |p, cx| {
                        p.confirm = None;
                        cx.notify();
                    });
                },
            )
            .wide(512.)
            .paragraphs(move |_| {
                let muted = theme::muted();
                vec![
                    Rich::new()
                        .sans("This writes ", muted)
                        .mono(&path, theme::fg())
                        .sans(
                            &format!(
                                " to run this server with the flags and settings it has now, enables it, turns lingering \
                                 on for {user} (so it starts at boot), and restarts the host under it."
                            ),
                            muted,
                        )
                        .para(12.5, 18.75)
                        .into_any_element(),
                    Para::new(
                        "Agents keep running through the restart, and stopping or restarting the service later leaves them \
                         running too.",
                        muted,
                        12.5,
                        18.75,
                    )
                    .into_any_element(),
                ]
            })
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    /// Runs `method` of the desktop as the section's one change (`act`).
    fn desktop_act(
        &mut self,
        host: &str,
        what: &'static str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        self.local.desktop_doing = Some(what);
        let h = host.to_string();
        self.mutate(
            &format!("desktop-{host}"),
            host,
            method,
            payload,
            move |p, r, _| {
                if let Ok(v) = r
                    && let Some(check) = v["check"].as_str()
                {
                    p.local.desktop_check.insert(h, check.to_string());
                }
            },
            cx,
        );
    }

    /// Computer use on a host (`HostDesktop`, HA-273): install Cua Driver, and let the host's agents see and use its
    /// desktop. Nothing for a host that can't say.
    pub(super) fn host_desktop(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Every 15 s, and every second while Cua Driver installs.
        let fast = self.local.desktop_installing.contains(host);
        let read = self.query(
            host,
            "desktop.status",
            Value::Null,
            QueryOptions {
                refresh: Some(Duration::from_secs(if fast { 1 } else { 15 })),
                focus: false,
            },
            cx,
        );
        let failed_read = match &read.value {
            Some(Err(e)) => Some(e.to_string()),
            _ => None,
        };
        if let Some(Ok(v)) = &read.value {
            self.local.desktop_last.insert(host.to_string(), v.clone());
        }
        let st: DesktopStatus =
            serde_json::from_value(self.local.desktop_last.get(host)?.clone()).ok()?;
        let install = st
            .install
            .as_ref()
            .map(|i| (wire(&i.phase), i))
            .filter(|(phase, _)| phase != "done");
        let installing = install.as_ref().is_some_and(|(p, _)| p != "failed");
        if installing != fast {
            if installing {
                self.local.desktop_installing.insert(host.to_string());
            } else {
                self.local.desktop_installing.remove(host);
            }
            self.draw_again(cx);
        }
        let action = self.action(&format!("desktop-{host}"));
        let doing = self.local.desktop_doing.filter(|_| action.busy);
        let err = action.error.clone().or(failed_read);
        let off = action.busy || installing;
        let this = cx.entity().downgrade();
        let act = |what: &'static str, method: &'static str, host: &str| {
            let (this, host) = (this.clone(), host.to_string());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |p, cx| {
                    p.desktop_act(&host, what, method, Value::Null, cx)
                });
            }
        };
        let own = st
            .installed
            .as_ref()
            .filter(|i| i.source == DesktopStatusInstalledSource::Installed);
        let outdated = own
            .zip(st.release.as_ref())
            .is_some_and(|(i, r)| i.version.as_deref() != Some(r.version.as_str()));
        let mut buttons = vec![];
        if st.installed.is_some() {
            buttons.push(
                Button::new("desktop-check")
                    .small()
                    .ghost()
                    .disabled(off)
                    .when(doing == Some("check"), |b| {
                        b.child(spinner(12., theme::muted()))
                    })
                    .label("Check")
                    .on_click(act("check", "desktop.check", host))
                    .into_any_element(),
            );
        }
        if let Some(r) = st
            .release
            .as_ref()
            .filter(|_| st.installed.is_none() || outdated)
        {
            buttons.push(
                Button::new("desktop-install")
                    .small()
                    .disabled(off)
                    .when(installing, |b| b.child(spinner(12., theme::fg())))
                    .label(if outdated {
                        format!("Update Cua Driver to {}", r.version)
                    } else {
                        format!("Install Cua Driver {}", r.version)
                    })
                    .on_click(act("install", "desktop.install", host))
                    .into_any_element(),
            );
        }
        if let Some(i) = own {
            let (this, host) = (this.clone(), host.to_string());
            let version = i.version.clone().unwrap_or_default();
            buttons.push(
                Button::new("desktop-remove")
                    .small()
                    .ghost()
                    .disabled(off)
                    .label("Remove")
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.ask(
                                "Remove Cua Driver",
                                format!(
                                    "Remove Cua Driver {version} from this host? Agents here lose their desktop tools \
                                     from their next run."
                                ),
                                "Remove",
                                true,
                                host.clone(),
                                "desktop.uninstall",
                                Value::Null,
                                cx,
                            )
                        });
                    })
                    .into_any_element(),
            );
        }
        let (muted, fg) = (theme::muted(), theme::fg());
        let mut body = vec![
            Rich::new()
                .sans(
                    "Let agents on this host see and use its desktop through ",
                    muted,
                )
                .link("Cua Driver", "https://github.com/trycua/cua")
                .sans(
                    ": they read apps' windows and click and type in them, in the background, without taking the pointer \
                     or focus. Looking needs no approval; acting, starting apps and the clipboard ask first, unless the \
                     task runs in Bypass. One task drives the desktop at a time, and nothing runs while the screen is \
                     locked.",
                    muted,
                )
                .para(12.5, 18.75)
                .into_any_element(),
        ];
        if let Some((phase, i)) = &install {
            body.push(if phase == "failed" {
                failure_box(format!(
                    "Install failed: {}",
                    i.error.as_deref().unwrap_or_default()
                ))
                .into_any_element()
            } else {
                let (received, total) = (i.received as f64, i.total as f64);
                let mut c = phase.chars();
                let what = if phase == "downloading" {
                    format!(
                        "Downloading Cua Driver {}… {} of {}",
                        i.version,
                        crate::restart::mb(received),
                        crate::restart::mb(total)
                    )
                } else {
                    let first = c.next().map(|f| f.to_uppercase().to_string());
                    format!("{}{}…", first.unwrap_or_default(), c.as_str())
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_color(fg)
                            .child(spinner(13., theme::accent()))
                            .child(huntaway_a11y::text(what)),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .overflow_hidden()
                            .rounded(px(4.))
                            .bg(theme::line())
                            .child(
                                div()
                                    .h_full()
                                    .bg(theme::accent())
                                    .w(relative((received / total.max(1.)) as f32)),
                            ),
                    )
                    .into_any_element()
            });
        }
        match &st.installed {
            None if st.release.is_none() => body.push(
                huntaway_a11y::text(format!(
                    "Cua Driver has no release for this host's platform ({}).",
                    st.platform
                ))
                .into_any_element(),
            ),
            None => {}
            Some(inst) => {
                let mut rows = vec![
                    Rich::new()
                        .sans(
                            &match inst.source {
                                DesktopStatusInstalledSource::Installed => {
                                    format!(
                                        "Cua Driver {}, ",
                                        inst.version.as_deref().unwrap_or_default()
                                    )
                                }
                                DesktopStatusInstalledSource::Env => {
                                    "Cua Driver from HUNTAWAY_CUA_DRIVER, ".into()
                                }
                                DesktopStatusInstalledSource::Path => {
                                    "Cua Driver from PATH, ".into()
                                }
                            },
                            muted,
                        )
                        .mono(&inst.path, fg)
                        .para(12.5, 18.75)
                        .into_any_element(),
                    Para::new(driver_line(&st), muted, 12.5, 18.75).into_any_element(),
                ];
                if wire(&st.driver.state) == "failed"
                    && let Some(e) = st.driver.error.as_deref().filter(|e| !e.is_empty())
                {
                    rows.push(failure_box(e.to_string()).into_any_element());
                }
                if let Some(check) = self.local.desktop_check.get(host) {
                    let text: SharedString = check.clone().into();
                    rows.push(
                        div()
                            .id("desktop-check-text")
                            .max_h(px(192.))
                            .overflow_y_scroll()
                            .rounded(px(4.))
                            .bg(theme::raised())
                            .p(px(8.))
                            .mono()
                            .text_px(11.5)
                            .line_height(px(17.25))
                            .text_color(fg)
                            .child(huntaway_a11y::A11yExt::a11y(
                                div().child(text.clone()),
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Pre).text(text),
                            ))
                            .into_any_element(),
                    );
                }
                let (toggled, h) = (this.clone(), host.to_string());
                rows.push(
                    div()
                        .pt(px(4.))
                        .child(
                            Toggle::new(
                                SharedString::from(format!("desktop-enabled-{host}")),
                                st.enabled,
                                "Let agents on this host use its desktop (from their next run)",
                            )
                            .on_change(move |v, _, cx| {
                                let _ = toggled.update(cx, |p, cx| {
                                    p.desktop_act(
                                        &h,
                                        "enable",
                                        "desktop.setEnabled",
                                        json!({"enabled": v}),
                                        cx,
                                    )
                                });
                            }),
                        )
                        .into_any_element(),
                );
                if st.session.as_deref() == Some("wayland") {
                    rows.push(
                        Para::new(
                            "On Hyprland, Cua's background input needs its experimental plugin; without it, agents can act \
                             only in the foreground (moving the pointer and focus), which they ask you for first.",
                            theme::faint(),
                            12.,
                            18.,
                        )
                        .into_any_element(),
                    );
                }
                body.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(rows)
                        .into_any_element(),
                );
            }
        }
        if let Some(e) = err {
            body.push(crate::spaces::error_note(e).into_any_element());
        }
        let _ = window;
        Some(
            section_box()
                .child(heading("Computer use", buttons))
                .child(lines(8., body))
                .into_any_element(),
        )
    }
}

/// An enum of the contracts as the wire has it.
fn wire<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// The session the driver sees, whether it runs, and who uses the desktop.
fn driver_line(st: &DesktopStatus) -> String {
    let mut out = match st.session.as_deref() {
        Some("wayland") => "On a Wayland session".into(),
        Some("x11") => "On an X11 session".into(),
        Some("macos") => "On macOS".into(),
        Some(other) => format!("On {other}"),
        None => "No graphical session found: the driver needs one (DISPLAY or WAYLAND_DISPLAY), so log in on that \
                 machine"
            .to_string(),
    };
    if st.locked == Some(true) {
        out.push_str(", with the screen locked");
    }
    out.push_str(". ");
    let d = &st.driver;
    out.push_str(&match wire(&d.state).as_str() {
        "running" => format!(
            "The driver is running{}{}.",
            d.version
                .as_deref()
                .map(|v| format!(" ({v})"))
                .unwrap_or_default(),
            d.last_call_at
                .as_deref()
                .map(|at| format!(", last used {}", time_ago(at)))
                .unwrap_or_default()
        ),
        "starting" => "The driver is starting.".into(),
        _ => "The driver starts when an agent uses the desktop.".into(),
    });
    if let Some(by) = &st.in_use_by {
        out.push_str(&format!(" In use by “{}”.", by.title));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(over: Value) -> DesktopStatus {
        let mut v = json!({
            "enabled": false, "platform": "linux", "release": null, "installed": null, "install": null,
            "driver": {"state": "stopped", "version": null, "error": null, "started_at": null, "last_call_at": null, "tools": 0, "stderr": ""},
            "session": null, "locked": null, "in_use_by": null,
        });
        for (k, val) in over.as_object().cloned().unwrap_or_default() {
            v[k] = val;
        }
        serde_json::from_value(v).unwrap_or_else(|e| panic!("a status: {e}"))
    }

    #[test]
    fn the_driver_is_told_as_host_desktop_tells_it() {
        assert_eq!(
            driver_line(&status(json!({}))),
            "No graphical session found: the driver needs one (DISPLAY or WAYLAND_DISPLAY), so log in on that machine. \
             The driver starts when an agent uses the desktop."
        );
        assert_eq!(
            driver_line(&status(json!({
                "session": "x11", "locked": true,
                "driver": {"state": "running", "version": "0.9", "error": null, "started_at": null, "last_call_at": null, "tools": 0, "stderr": ""},
                "in_use_by": {"task_id": "t", "title": "Book a table"},
            }))),
            "On an X11 session, with the screen locked. The driver is running (0.9). In use by “Book a table”."
        );
    }
}
