//! Settings → Server (Server.tsx, server/parts.tsx): what this board's own server runs and where (`admin.status`, read
//! every 15 seconds, with `host.info`'s machine and data folder), its Update, Rebuild & restart and Roll back (the
//! restart dialog, `crate::restart`), the release checks and the desktop app's own update (releases.rs).

use std::time::Duration;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::Value;

use super::SettingsPage;
use super::parts::{Rich, card, help_text, panel_heading, time_ago};

/// A commit, short.
pub fn short(sha: Option<&str>) -> String {
    sha.map_or_else(|| "unknown".into(), |s| s.chars().take(7).collect())
}

fn parse_version(v: &str) -> Option<([u64; 3], Vec<String>)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split('+').next()?;
    let (main, pre) = match v.split_once('-') {
        Some((m, p)) => (m, p.split('.').map(String::from).collect()),
        None => (v, vec![]),
    };
    let nums: Vec<u64> = main
        .split('.')
        .map(|n| {
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| n.parse().ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    (nums.len() == 3).then(|| ([nums[0], nums[1], nums[2]], pre))
}

/// Semver precedence of two versions (`compareVersions`): None when either isn't semver. 1.0.0-rc.1 < 1.0.0.
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (x, y) = (parse_version(a)?, parse_version(b)?);
    if x.0 != y.0 {
        return Some(x.0.cmp(&y.0));
    }
    let (p, q) = (&x.1, &y.1);
    if p.is_empty() || q.is_empty() {
        return Some(q.len().cmp(&p.len()));
    }
    for (s, t) in p.iter().zip(q) {
        if s == t {
            continue;
        }
        let num = |v: &str| v.bytes().all(|b| b.is_ascii_digit()) && !v.is_empty();
        return Some(match (num(s), num(t)) {
            (true, true) => s.parse::<u64>().unwrap_or(0).cmp(&t.parse().unwrap_or(0)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => s.cmp(t),
        });
    }
    Some(p.len().cmp(&q.len()))
}

/// The release Update restarts onto: the staged one, once it's newer than the one running.
pub fn staged_release(status: &Value) -> Option<String> {
    let r = &status["release"];
    let staged = r["staged"].as_str()?;
    compare_versions(staged, r["running"].as_str().unwrap_or(""))
        .is_some_and(|o| o.is_gt())
        .then(|| staged.to_string())
}

/// What the server is running (`RunningServer`): its version or commit and since when, its executable, and with
/// `info` the machine and its data folder.
pub fn running_server(status: &Value, info: Option<&Value>) -> Vec<AnyElement> {
    let release = &status["release"];
    let (muted, fg) = (theme::muted(), theme::fg());
    let mut first = Rich::new().sans("Running ", muted);
    if release.is_object() {
        first = first.mono(
            &format!("v{}", release["running"].as_str().unwrap_or("")),
            fg,
        );
        if let Some(c) = status["running_commit"].as_str() {
            first = first.mono(&format!(" ({})", short(Some(c))), muted);
        }
    } else {
        first = first
            .mono(
                &format!("v{}", status["version"].as_str().unwrap_or("")),
                fg,
            )
            .sans(" at ", muted)
            .mono(&short(status["running_commit"].as_str()), fg);
    }
    if let Some(i) = info {
        first = first
            .sans(" on ", muted)
            .mono(i["hostname"].as_str().unwrap_or(""), muted);
    }
    first = first.sans(
        &format!(
            ", started {}",
            time_ago(status["started_at"].as_str().unwrap_or(""))
        ),
        muted,
    );
    if info.is_some_and(|i| i["read_only"].as_bool() == Some(true)) {
        first = first.sans(
            ", read only (a rehearsal over an imported copy of the old board)",
            theme::accent(),
        );
    }
    let mut out = vec![div().child(first.para(12.5, 18.75)).into_any_element()];
    if let Some(exe) = release["exe"].as_str() {
        out.push(
            div()
                .child(
                    Rich::new()
                        .sans("From ", muted)
                        .mono(exe, muted)
                        .para(12.5, 18.75),
                )
                .into_any_element(),
        );
    }
    // The desktop app that started it (`installName`).
    if release["shell"].is_object() {
        let shell = &release["shell"];
        let kind = match shell["install"].as_str() {
            Some("pacman") => "pacman package",
            Some("appimage") => "AppImage",
            Some("mac") => "macOS app",
            _ => "installed by hand",
        };
        let name = match shell["path"].as_str() {
            Some(p) => format!("{kind}, {p}"),
            None => kind.to_string(),
        };
        out.push(
            div()
                .child(huntaway_a11y::text(format!(
                    "Started by the desktop app{} ({name})",
                    shell["version"]
                        .as_str()
                        .map(|v| format!(" v{v}"))
                        .unwrap_or_default()
                )))
                .into_any_element(),
        );
    }
    if let Some(i) = info {
        out.push(
            div()
                .child(
                    Rich::new()
                        .sans("Data folder ", muted)
                        .mono(i["data_dir"].as_str().unwrap_or(""), muted)
                        .para(12.5, 18.75),
                )
                .into_any_element(),
        );
    }
    out
}

impl SettingsPage {
    /// `host`'s `admin.status`, read every `every`.
    pub(super) fn server_status(
        &mut self,
        host: &str,
        every: u64,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.query(
            host,
            "admin.status",
            Value::Null,
            QueryOptions {
                refresh: Some(Duration::from_secs(every)),
                focus: true,
            },
            cx,
        )
        .value
        .and_then(Result::ok)
    }

    pub(super) fn host_info(&mut self, host: &str, cx: &mut Context<Self>) -> Option<Value> {
        self.query(host, "host.info", Value::Null, QueryOptions::default(), cx)
            .value
            .and_then(Result::ok)
    }

    /// Server section of the settings page: the host serving this UI (`ServerPanel`); `small` on a host's page.
    pub(super) fn render_server(
        &mut self,
        board: &Board,
        small: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = board.local_host_id.clone();
        let info = host.as_ref().and_then(|h| self.host_info(h, cx));
        let status = host.as_ref().and_then(|h| self.server_status(h, 15, cx));
        let (muted, fg) = (theme::muted(), theme::fg());
        let mut buttons: Vec<AnyElement> = Vec::new();
        let release = status
            .as_ref()
            .map(|s| s["release"].clone())
            .filter(|r| r.is_object());
        let this = cx.entity().downgrade();
        let open = |kind: crate::restart::Kind| {
            let (this, host, status) = (this.clone(), host.clone(), status.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let (Some(host), Some(status)) = (host.clone(), status.clone()) else {
                    return;
                };
                let _ = this.update(cx, |p, cx| p.open_restart(&host, false, status, kind, cx));
            }
        };
        if let Some(staged) = status.as_ref().and_then(staged_release) {
            buttons.push(
                Button::new("update-release")
                    .small()
                    .primary()
                    .icon(Icon::Download, 13.)
                    .label(format!("Update to v{staged}"))
                    .on_click(open(crate::restart::Kind::Release))
                    .into_any_element(),
            );
        }
        let ahead = status
            .as_ref()
            .and_then(|s| s["deployed_commits"].as_array().map(Vec::len))
            .unwrap_or(0);
        if ahead > 0 {
            let deployed = status
                .as_ref()
                .and_then(|s| s["deployed"]["commit"].as_str().map(String::from));
            buttons.push(
                Button::new("update-deployed")
                    .small()
                    .primary()
                    .icon(Icon::Download, 13.)
                    .label(format!("Update to {}", short(deployed.as_deref())))
                    .on_click(open(crate::restart::Kind::Update))
                    .into_any_element(),
            );
        }
        let source = status
            .as_ref()
            .and_then(|s| s["source_dir"].as_str().map(String::from));
        buttons.push(
            Button::new("restart")
                .small()
                .disabled(status.is_none())
                .icon(Icon::RotateCw, 13.)
                .label(if source.is_some() || release.is_none() {
                    "Rebuild & restart"
                } else {
                    "Restart"
                })
                .on_click(open(crate::restart::Kind::Restart))
                .into_any_element(),
        );
        let mut lines: Vec<AnyElement> = Vec::new();
        match &status {
            None => lines.push(
                div()
                    .child(huntaway_a11y::text("Loading…"))
                    .into_any_element(),
            ),
            Some(s) => {
                lines.extend(running_server(s, info.as_ref()));
                if let Some(dir) = &source {
                    let mut r = Rich::new()
                        .sans("Source ", muted)
                        .mono(dir, muted)
                        .sans(" is at ", muted)
                        .mono(&short(s["source_commit"].as_str()), fg);
                    if let Some(b) = s["source_branch"].as_str() {
                        r = r.sans(" on ", muted).mono(b, muted);
                    }
                    let n = s["new_commits"].as_array().map_or(0, Vec::len);
                    r = if n > 0 {
                        r.sans(
                            &format!(", {n} commit(s) ahead of the running server"),
                            theme::accent(),
                        )
                    } else {
                        r.sans(", the same as the running server", muted)
                    };
                    lines.push(div().child(r.para(12.5, 18.75)).into_any_element());
                } else if release.is_none() {
                    lines.push(
                        div()
                            .child(huntaway_a11y::text(
                                "No source checkout found, so restart reuses the current binary. Start the server \
                                 with --source-dir to enable rebuilds.",
                            ))
                            .into_any_element(),
                    );
                }
                if let Some(from) = s["update_from"].as_str() {
                    let deployed = &s["deployed"];
                    let mut r = Rich::new().sans("Follows ", muted).mono(from, muted);
                    if let Some(c) = deployed["commit"].as_str() {
                        r = r.sans(", which runs ", muted).mono(&short(Some(c)), fg);
                        if ahead > 0 {
                            r = r.sans(
                                &format!(", {ahead} commit(s) ahead of this server"),
                                theme::accent(),
                            );
                        } else if Some(c) == s["running_commit"].as_str() {
                            r = r.sans(", the same as this server", muted);
                        }
                    }
                    r = if deployed.is_object() {
                        r.sans(
                            &format!(
                                " (checked {})",
                                time_ago(deployed["checked_at"].as_str().unwrap_or(""))
                            ),
                            muted,
                        )
                    } else {
                        r.sans(", not checked yet", muted)
                    };
                    lines.push(
                        div()
                            .child(r.para(12.5, 18.75))
                            .children(deployed["error"].as_str().filter(|e| !e.is_empty()).map(
                                |e| {
                                    div()
                                        .mt(px(4.))
                                        .mono()
                                        .text_px(11.5)
                                        .text_color(huntaway_widgets::theme::tw::red_300())
                                        .child(huntaway_a11y::text(e.to_string()))
                                },
                            ))
                            .into_any_element(),
                    );
                }
            }
        }
        let extra: Vec<AnyElement> = match (&status, &release, &host) {
            (Some(s), Some(r), Some(h)) => {
                let mut v = vec![self.releases_panel(h, s, false, cx)];
                v.extend(self.shell_notice(h, r, false, cx));
                v
            }
            _ => vec![],
        };
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(huntaway_a11y::Role::Region)))
            .child(panel_heading(
                "Server",
                (!small).then(|| {
                    "What this board's own server runs, and its restarts and updates.".into()
                }),
                (!small).then(|| {
                    help_text(&[
                        "Agents keep running through a restart. A linked host's server is on its page, from \
                         Settings → Hosts.",
                    ])
                }),
                small,
                buttons,
            ))
            .child(
                card()
                    .mt(px(if small { 12. } else { 20. }))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_px(12.5)
                    .text_color(muted)
                    .children(lines),
            )
            .children(extra)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_their_parts() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("0.10.0", "0.9.1"), Some(Greater));
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0"), Some(Less));
        assert_eq!(compare_versions("1.0.0-rc.2", "1.0.0-rc.10"), Some(Less));
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-1"), Some(Greater));
        assert_eq!(compare_versions("v1.2.0", "1.2.0+build"), Some(Equal));
        assert_eq!(compare_versions("1.2", "1.2.0"), None);
        let status = serde_json::json!({"release": {"staged": "1.3.0", "running": "1.2.0"}});
        assert_eq!(staged_release(&status).as_deref(), Some("1.3.0"));
        let status = serde_json::json!({"release": {"staged": "1.2.0", "running": "1.2.0"}});
        assert_eq!(staged_release(&status), None);
    }
}
