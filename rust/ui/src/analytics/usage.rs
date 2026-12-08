//! The sidebar's usage panel (settings/Usage.tsx, ui/usageConfigs.ts): what's left of the plans of the configs a
//! profile uses that are set to show it.
//!
//! `UsagePanel::new(app, profile, cx)`: `profile` is the profile (by name) whose configs it shows; none follows the
//! sidebar's active profile, as the sidebar mounts it (rust/ui/src/sidebar.rs). While it's mounted it asks each host
//! with such configs for its usage (`host.usage`) at once and every five minutes; the answers come as the board's
//! `usage` events, not from the call. Its refresh button asks each host to read its usage again now.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, Entity, Hsla, IntoElement, ParentElement, Render, Styled, Task,
    Window, div, prelude::*, px,
};
use huntaway_client::board::Board;
use huntaway_client::board::merge::usage_key;
use huntaway_protocol::contracts::usage::{Usage, UsageAccount, UsageLimit};
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, Status as WStatus, icon};
use serde_json::json;

use super::chart;
use super::model::{js_round, millis_of};
use crate::app::AppState;

/// Whether the panel is open: `"0"` (closed) or `"1"`, as `usageOpenAtom` keeps it.
pub const OPEN_KEY: &str = "ia.usageOpen";
/// How much of a limit (percent) is used when the board warns that it's running low.
pub const WARN_AT: f64 = 80.;
/// How often the panel asks the hosts (the host caches for a few minutes and agent runs push updates).
const POLL: Duration = Duration::from_secs(5 * 60);

/// How long until `iso`: "21m", "3h 5m", or a weekday and time further out; "now" once it's past.
pub fn resets_in(iso: &str, now: i64) -> String {
    let Some(at) = millis_of(iso) else {
        return String::new();
    };
    let ms = at - now;
    if ms <= 0 {
        return "now".into();
    }
    let min = (ms as f64 / 60_000.).ceil() as i64;
    if min < 60 {
        return format!("{min}m");
    }
    if min < 24 * 60 {
        let rest = min % 60;
        return if rest > 0 {
            format!("{}h {rest}m", min / 60)
        } else {
            format!("{}h", min / 60)
        };
    }
    // `{ weekday: "short", hour: "numeric" }`: "Tue 6 PM".
    format!("{} {}", chart::weekday(at), chart::hour(at))
}

/// "resets in 2h 10m", or "resets Tue 6 PM" further out.
pub fn resets_phrase(iso: &str, now: i64) -> String {
    let Some(at) = millis_of(iso) else {
        return String::new();
    };
    let ms = at - now;
    if ms <= 0 {
        "has reset".into()
    } else if ms < 24 * 3_600_000 {
        format!("resets in {}", resets_in(iso, now))
    } else {
        format!("resets {}", resets_in(iso, now))
    }
}

/// The configs whose usage the sidebar shows for the profile named `profile`: those set to show it that one of its
/// profiles (on each host) uses, or one of their projects picks instead. As `(host, config id, name)`.
pub fn usage_configs(board: &Board, profile: Option<&str>) -> Vec<(String, String, String)> {
    let mut used = std::collections::HashSet::new();
    for p in board
        .profiles
        .iter()
        .filter(|p| Some(p.name.as_str()) == profile)
    {
        for id in &p.claude_config_ids {
            used.insert(format!("{}:{id}", p.host_id));
        }
        for pr in board
            .projects
            .iter()
            .filter(|x| x.host_id == p.host_id && x.profile_id == p.id)
        {
            for id in pr.claude_config_ids.iter().flatten() {
                used.insert(format!("{}:{id}", p.host_id));
            }
        }
    }
    board
        .claude_configs
        .iter()
        .filter(|c| c.show_usage && used.contains(&format!("{}:{}", c.host_id, c.id)))
        .map(|c| (c.host_id.to_string(), c.id.clone(), c.name.clone()))
        .collect()
}

/// A config's usage worth warning about: out (a run was refused, or a limit is used up), or running low at `WARN_AT`%.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageAlert {
    pub out: bool,
    /// "Session 85% used · resets in 2h 10m".
    pub text: String,
    /// When it resets, if known.
    pub until: Option<String>,
}

/// `usageAlert`: for a config with a proxy the alert is worked out from its accounts: the pool has room while any
/// account does, so it's the alert of the account with the most room, taking each account's limit with the least left.
pub fn usage_alert(u: &Usage, now: i64) -> Option<UsageAlert> {
    let live = |iso: Option<&str>| iso.is_none_or(|i| millis_of(i).is_none_or(|t| t > now));
    let when =
        |iso: Option<&str>| iso.map_or(String::new(), |i| format!(" · {}", resets_phrase(i, now)));
    if let Some(out) = u.out_until.as_deref()
        && live(Some(out))
    {
        return Some(UsageAlert {
            out: true,
            text: format!("Out of usage{}", when(Some(out))),
            until: Some(out.to_string()),
        });
    }
    // The limit with the least left, of those that haven't reset since they were read.
    let worst_of = |limits: &[UsageLimit]| -> Option<UsageLimit> {
        let mut live_ones: Vec<&UsageLimit> = limits
            .iter()
            .filter(|l| live(l.resets_at.as_deref()))
            .collect();
        live_ones.sort_by(|a, b| b.percent.total_cmp(&a.percent));
        live_ones.first().map(|l| (*l).clone())
    };
    // Accounts whose usage couldn't be read say nothing either way.
    let read: Vec<&UsageAccount> = u
        .accounts
        .iter()
        .flatten()
        .filter(|a| !a.limits.is_empty())
        .collect();
    let worst = if read.is_empty() {
        worst_of(&u.limits)
    } else {
        let each: Vec<Option<UsageLimit>> = read.iter().map(|a| worst_of(&a.limits)).collect();
        // An account with nothing live to report has room.
        if each.iter().any(Option::is_none) {
            None
        } else {
            let mut all: Vec<UsageLimit> = each.into_iter().flatten().collect();
            all.sort_by(|a, b| a.percent.total_cmp(&b.percent));
            all.into_iter().next()
        }
    }?;
    if worst.percent < WARN_AT {
        return None;
    }
    let used = worst.percent >= 100.;
    let amount = if used {
        "used up".to_string()
    } else {
        format!("{}% used", js_round(worst.percent))
    };
    Some(UsageAlert {
        out: used,
        text: format!(
            "{} {amount}{}",
            worst.label,
            when(worst.resets_at.as_deref())
        ),
        until: worst.resets_at.clone(),
    })
}

/// The attention colour (`st-attention`).
fn attention() -> Hsla {
    theme::status(WStatus::NeedsAttention).into()
}

/// A config running low or out of usage, by its name (`UsageAlertIcon`).
pub fn alert_icon(alert: Option<&UsageAlert>, size: f32) -> Option<AnyElement> {
    let a = alert?;
    Some(
        div()
            .flex_none()
            // Its foot on the name's baseline, as the browser aligns it.
            .relative()
            .bottom(px(4.))
            .child(icon(
                Icon::TriangleAlert,
                size,
                if a.out {
                    Hsla::from(tw::red_400())
                } else {
                    attention()
                },
            ))
            .into_any_element(),
    )
}

fn short_label(l: &UsageLimit) -> String {
    match l.id.as_str() {
        "session" => "Session".into(),
        "weekly" => "Weekly".into(),
        _ => l.label.rsplit(" · ").next().unwrap_or(&l.label).to_string(),
    }
}

/// One limit: what's left of it, like a fuel gauge, and when it resets (`LimitRow`).
fn limit_row(l: &UsageLimit, now: i64) -> Div {
    let used = l.percent.clamp(0., 100.);
    let left = js_round(100. - used);
    let reset = l
        .resets_at
        .as_deref()
        .map_or(String::new(), |r| resets_in(r, now));
    let warn = used >= WARN_AT;
    let low = left <= 10.;
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(10.5))
        .line_height(px(15.75))
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .truncate()
                .text_color(theme::faint())
                .child(short_label(l)),
        )
        .child(
            div()
                .h(px(4.))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .rounded_full()
                .bg(white(0.07))
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(((100. - used) / 100.) as f32))
                        .rounded_full()
                        .bg(if low {
                            Hsla::from(tw::red_400())
                        } else if warn {
                            attention()
                        } else {
                            theme::accent().into()
                        }),
                ),
        )
        .child(
            div()
                .w(px(28.))
                .flex_none()
                .text_right()
                .text_color(if low {
                    Hsla::from(tw::red_300())
                } else if warn {
                    attention()
                } else {
                    theme::muted().into()
                })
                .child(huntaway_a11y::text(format!("{left}%"))),
        )
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .truncate()
                .text_right()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(reset)),
        )
}

/// The heading over limit `i`: its group, where a plan meters groups of models apart and the limit above isn't of the
/// same one (HE-150: Antigravity's).
fn group_heading(limits: &[UsageLimit], i: usize) -> Option<&str> {
    let group = limits[i].group.as_deref()?;
    let above = i.checked_sub(1).and_then(|i| limits[i].group.as_deref());
    (above != Some(group)).then_some(group)
}

/// One of a proxy's accounts, on one line: what's left of its session and weekly limits (`AccountRow`).
fn account_row(a: &UsageAccount) -> Div {
    let shown: Vec<&UsageLimit> = a
        .limits
        .iter()
        .filter(|l| l.id == "session" || l.id == "weekly")
        .collect();
    let row = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(10.5))
        .line_height(px(15.75))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if a.error.is_some() {
                    theme::faint()
                } else {
                    theme::muted()
                })
                .child(huntaway_a11y::text(a.name.clone())),
        );
    if a.error.is_some() && shown.is_empty() {
        return row.child(
            div()
                .flex_none()
                .child(icon(Icon::TriangleAlert, 10., attention())),
        );
    }
    row.children(shown.into_iter().map(|l| {
        let left = js_round(100. - l.percent.clamp(0., 100.));
        div()
            .flex_none()
            .text_color(if left <= 10. {
                Hsla::from(tw::red_300())
            } else if l.percent >= WARN_AT {
                attention()
            } else {
                theme::faint().into()
            })
            .child(huntaway_a11y::text(format!(
                "{} {left}%",
                if l.id == "session" { "S" } else { "W" }
            )))
    }))
}

pub struct UsagePanel {
    pub app: Entity<AppState>,
    pub profile: Option<String>,
    refreshing: bool,
    _poll: Task<()>,
    _refresh: Option<Task<()>>,
    _tick: Task<()>,
}

/// The hosts with configs that show their usage.
fn usage_hosts(board: &Board) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for c in board.claude_configs.iter().filter(|c| c.show_usage) {
        if !out.iter().any(|h| **h == *c.host_id) {
            out.push(c.host_id.to_string());
        }
    }
    out
}

impl UsagePanel {
    pub fn new(app: Entity<AppState>, profile: Option<String>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        let poll = {
            let app = app.clone();
            cx.spawn(async move |_, cx| {
                loop {
                    let calls = cx.update(|cx| {
                        let a = app.read(cx);
                        let client = a.client.clone();
                        usage_hosts(&a.board)
                            .into_iter()
                            .filter_map(|h| {
                                client
                                    .as_ref()
                                    .map(|c| c.call(&h, "host.usage", json!({ "refresh": false })))
                            })
                            .collect::<Vec<_>>()
                    });
                    for c in calls {
                        let _ = c.await;
                    }
                    cx.background_executor().timer(POLL).await;
                }
            })
        };
        // Times shown relative to now (`useNow(30_000)`).
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            app,
            profile,
            refreshing: false,
            _poll: poll,
            _refresh: None,
            _tick: tick,
        }
    }

    /// Each host reads its usage again now rather than giving what it keeps; one that can't is left as it is.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let a = self.app.read(cx);
        let client = a.client.clone();
        let calls: Vec<_> = usage_hosts(&a.board)
            .into_iter()
            .filter_map(|h| {
                client
                    .as_ref()
                    .map(|c| c.call(&h, "host.usage", json!({ "refresh": true })))
            })
            .collect();
        self.refreshing = true;
        self._refresh = Some(cx.spawn(async move |this, cx| {
            futures::future::join_all(calls).await;
            let _ = this.update(cx, |p, cx| {
                p.refreshing = false;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for UsagePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = self.app.read(cx);
        let board = &a.board;
        let profile = self
            .profile
            .clone()
            .or_else(|| huntaway_client::page::active_for(board, &a.store, &a.route()));
        let now = a.now();
        let open = a.store.raw(OPEN_KEY).as_deref() != Some("0");
        let mut rows: Vec<(String, String, Usage)> = usage_configs(board, profile.as_deref())
            .into_iter()
            .filter_map(|(host, id, name)| {
                board
                    .usage
                    .get(&usage_key(&host, &id))
                    .map(|u| (host, name, (*u.item).clone()))
            })
            .collect();
        if rows.is_empty() {
            return div().into_any_element();
        }
        rows.sort_by_key(|x| x.1.to_lowercase());
        let multi_host = rows.iter().any(|r| r.0 != rows[0].0);
        let host_name = |id: &str| {
            board
                .hosts
                .iter()
                .find(|h| h.id == id)
                .map_or(String::new(), |h| h.name.clone())
        };
        let toggle = {
            let app = self.app.clone();
            div()
                .id("usage-toggle")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.))
                .line_height(px(16.5))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::muted()))
                .on_click(move |_, _, cx| {
                    app.update(cx, |a, cx| {
                        a.store
                            .set_raw(OPEN_KEY, Some(if open { "0" } else { "1" }));
                        cx.notify();
                    })
                })
                // `tracking-wide`: 0.025em.
                .child(chart::label("USAGE LEFT", 11.).bold())
                .child(icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    12.,
                    theme::faint(),
                ))
        };
        let refresh = open.then(|| {
            let this = cx.entity().downgrade();
            div()
                .id("usage-refresh")
                .ml_auto()
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |p, cx| p.refresh(cx));
                })
                .child(icon(Icon::RefreshCw, 11., theme::faint()))
        });
        let head = div()
            .flex()
            .items_center()
            .px(px(8.))
            .pb(px(4.))
            .child(toggle)
            .children(refresh);
        let list = open.then(|| {
            div()
                .id("usage-list")
                .max_h(px(224.))
                .overflow_y_scroll()
                .px(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(rows.iter().map(|(host, name, u)| {
                    let alert = usage_alert(u, now);
                    let title = div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .pb(px(2.))
                        .text_size(px(11.5))
                        .line_height(px(17.25))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(name.clone())),
                        )
                        .children(alert_icon(alert.as_ref(), 11.))
                        .when(multi_host, |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(10.))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!("· {}", host_name(host)))),
                            )
                        })
                        .when_some(u.plan.clone(), |d, plan| {
                            let plan = if u.accounts.is_none() {
                                capitalize(&plan)
                            } else {
                                plan
                            };
                            d.child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .text_size(px(10.))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(plan)),
                            )
                        });
                    let accounts: Vec<&UsageAccount> = u.accounts.iter().flatten().collect();
                    let detail = if !u.limits.is_empty() {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(u.limits.iter().enumerate().flat_map(|(i, l)| {
                                let heading = group_heading(&u.limits, i).map(|g| {
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .line_height(px(15.75))
                                        .text_color(theme::muted())
                                        .child(huntaway_a11y::text(g.to_owned()))
                                });
                                heading.into_iter().chain([limit_row(l, now)])
                            }))
                            .when(!accounts.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .border_l_1()
                                        .border_color(theme::line())
                                        .pl(px(6.))
                                        .children(accounts.iter().map(|a| account_row(a))),
                                )
                            })
                    } else if !accounts.is_empty() {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(accounts.iter().map(|a| account_row(a)))
                    } else {
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .line_height(px(15.75))
                            .text_color(theme::faint())
                            .child(u.error.clone().unwrap_or_else(|| "No usage yet".into()))
                    };
                    div().child(title).child(detail)
                }))
        });
        div()
            .flex_none()
            .border_t_1()
            .border_color(theme::line())
            .px(px(8.))
            .py(px(8.))
            .child(head)
            .children(list)
            .into_any_element()
    }
}

/// CSS's `capitalize`: each word's first letter upper case.
fn capitalize(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase().collect::<String>() + c.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(id: &str, percent: f64, resets_at: Option<&str>) -> UsageLimit {
        UsageLimit {
            group: None,
            id: id.into(),
            label: if id == "session" { "Session" } else { "Weekly" }.into(),
            percent,
            resets_at: resets_at.map(str::to_owned),
        }
    }

    fn usage(limits: Vec<UsageLimit>) -> Usage {
        Usage {
            config_id: "c".into(),
            limits,
            plan: Some("max".into()),
            updated_at: None,
            error: None,
            out_until: None,
            accounts: None,
        }
    }

    const NOW: i64 = 1_800_000_000_000;
    fn iso(ms: i64) -> String {
        super::super::model::iso_of(ms)
    }

    #[test]
    fn resets_in_minutes_hours_and_days() {
        assert_eq!(resets_in(&iso(NOW + 21 * 60_000), NOW), "21m");
        assert_eq!(resets_in(&iso(NOW + 185 * 60_000), NOW), "3h 5m");
        assert_eq!(resets_in(&iso(NOW + 120 * 60_000), NOW), "2h");
        assert_eq!(resets_in(&iso(NOW - 1), NOW), "now");
        assert_eq!(resets_phrase(&iso(NOW - 1), NOW), "has reset");
        assert_eq!(
            resets_phrase(&iso(NOW + 130 * 60_000), NOW),
            "resets in 2h 10m"
        );
        assert!(resets_phrase(&iso(NOW + 3 * 86_400_000), NOW).starts_with("resets "));
    }

    #[test]
    fn alerts_running_low_and_out() {
        let later = iso(NOW + 3_600_000);
        assert_eq!(
            usage_alert(&usage(vec![limit("session", 50., None)]), NOW),
            None
        );
        let a = usage_alert(&usage(vec![limit("session", 85., Some(&later))]), NOW).unwrap();
        assert!(!a.out);
        assert_eq!(a.text, "Session 85% used · resets in 1h");
        let a = usage_alert(&usage(vec![limit("weekly", 100., None)]), NOW).unwrap();
        assert!(a.out);
        assert_eq!(a.text, "Weekly used up");
        // A limit that has reset since it was read says nothing.
        assert_eq!(
            usage_alert(
                &usage(vec![limit("session", 99., Some(&iso(NOW - 1)))]),
                NOW
            ),
            None
        );
        let mut u = usage(vec![]);
        u.out_until = Some(later.clone());
        assert_eq!(
            usage_alert(&u, NOW).unwrap().text,
            "Out of usage · resets in 1h"
        );
        // A proxy's pool has room while any account does.
        let acct = |p: f64| UsageAccount {
            name: "a".into(),
            limits: vec![limit("session", p, None)],
            error: None,
        };
        let mut u = usage(vec![limit("session", 95., None)]);
        u.accounts = Some(vec![acct(95.), acct(40.)]);
        assert_eq!(usage_alert(&u, NOW), None);
        u.accounts = Some(vec![acct(95.), acct(90.)]);
        assert_eq!(usage_alert(&u, NOW).unwrap().text, "Session 90% used");
    }

    #[test]
    fn heads_each_group_of_limits_once() {
        let of = |groups: &[Option<&str>]| -> Vec<Option<String>> {
            let limits: Vec<UsageLimit> = groups
                .iter()
                .map(|g| UsageLimit {
                    group: g.map(str::to_owned),
                    ..limit("x", 0., None)
                })
                .collect();
            (0..limits.len())
                .map(|i| group_heading(&limits, i).map(str::to_owned))
                .collect()
        };
        let (g, c) = (Some("Gemini"), Some("Claude and GPT"));
        let said = |v: &[Option<&str>]| v.iter().map(|s| s.map(str::to_owned)).collect::<Vec<_>>();
        assert_eq!(of(&[g, g, c, c]), said(&[g, None, c, None]));
        assert_eq!(of(&[None, g, None, g]), said(&[None, g, None, g]));
    }
}
