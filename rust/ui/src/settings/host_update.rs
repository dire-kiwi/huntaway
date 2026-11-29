//! A linked host's Update, and the cluster's (hosts/hostUpdate.ts, HostRow.tsx's `HostVersion`; HE-76): Update on one
//! host sends this board's code (its checkout as it is, else the commit it runs) or, to a host installed from a release,
//! the release this board runs, to that host and to every other linked host that differs (`hub.hosts.pushUpdate`), and
//! follows each to its end here, not on its row, so an Update started from a host's page, or a row scrolled away, still
//! ends; each row's version line shows where its host's has got to. It is over when the host is listed on what it was
//! sent, booted again (another `boot_id`), or, its boot unread before, answers with no restart under way; or when its
//! restart failed.

use std::time::Duration;

use futures::FutureExt;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::host::Host;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::SettingsPage;
use super::server::compare_versions;

/// Where a host's Update is (`UpdateState`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateState {
    /// The restart's phase while it updates (`starting` until the host says otherwise).
    pub phase: Option<String>,
    pub error: Option<String>,
    pub up_to_date: bool,
}

/// What Update would take a host to (`UpdateOffer`): whether it's offered, and the release or commit it sends.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub can: bool,
    pub release: bool,
    pub to: Option<String>,
}

/// How long a read of a host's status may take, how often an updating host is asked, and when it's given up on.
const READ: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(1500);
const GIVE_UP: Duration = Duration::from_secs(30 * 60);

fn short(c: Option<&str>) -> Option<String> {
    c.map(|c| c.chars().take(7).collect())
}

/// Whether Update is offered for `host` (`offerOf`), `local` being this board's host and `target` the commit an Update
/// sends: a linked host this board reaches itself, live (or on another protocol), on another commit, or a release host
/// on an older release.
pub fn offer_of(host: &Host, local: Option<&Host>, target: Option<&str>) -> Offer {
    let outdated = host.status.as_deref() == Some("needs_update");
    let release = host.updates_from.as_deref() == Some("releases");
    let release_target = match (
        release,
        local.and_then(|l| l.version.as_deref()),
        host.version.as_deref(),
    ) {
        (true, Some(l), Some(h)) if compare_versions(l, h).is_some_and(|o| o.is_gt()) => {
            Some(l.to_string())
        }
        _ => None,
    };
    let commit = host.commit.as_deref();
    let differs = commit.is_some() && target.is_some() && commit != target;
    let live = host.status.as_deref() == Some("connected") || outdated;
    let can = !host.local
        && host.mode != "mesh"
        && live
        && if release {
            release_target.is_some()
        } else {
            commit.is_some() && target.is_some() && (differs || outdated)
        };
    Offer {
        can,
        release,
        to: if release {
            release_target
        } else {
            target.map(String::from)
        },
    }
}

/// The hosts an Update of `first` updates (`clusterOf`): it, and every other host Update is offered for.
pub fn cluster_of(
    first: &Host,
    hosts: &[Host],
    local: Option<&Host>,
    target: Option<&str>,
) -> Vec<Host> {
    std::iter::once(first.clone())
        .chain(
            hosts
                .iter()
                .filter(|h| h.id != first.id && offer_of(h, local, target).can)
                .cloned(),
        )
        .collect()
}

impl SettingsPage {
    /// The commit an Update sends a host (`useUpdateCommit`): the hub's checkout as it is (which can be ahead of the
    /// server running it), or without a checkout the commit it runs.
    pub fn update_commit(&mut self, board: &Board, cx: &mut Context<Self>) -> Option<String> {
        let local = board.hosts.iter().find(|h| h.local)?;
        let status = self
            .query(
                &local.id.clone(),
                "admin.status",
                Value::Null,
                QueryOptions::default(),
                cx,
            )
            .value
            .and_then(Result::ok);
        status
            .as_ref()
            .filter(|s| !s["source_dir"].is_null())
            .and_then(|s| s["source_commit"].as_str().map(String::from))
            .or_else(|| local.commit.clone())
    }

    /// The version line (`HostVersion`): what the host runs, whether it needs an update, and its Update.
    pub fn host_version_line(
        &mut self,
        board: &Board,
        host: &Host,
        mt: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let outdated = host.status.as_deref() == Some("needs_update");
        if host.version.is_none() && !outdated {
            return None;
        }
        let local: Option<Host> = board.hosts.iter().find(|h| h.local).map(|h| (**h).clone());
        let all: Vec<Host> = board.hosts.iter().map(|h| (**h).clone()).collect();
        let target = self.update_commit(board, cx);
        let state = self
            .local
            .host_updates
            .get(&host.id)
            .cloned()
            .unwrap_or_default();
        let behind = !host.local
            && host.commit.is_some()
            && local.as_ref().and_then(|l| l.commit.as_ref()).is_some()
            && host.commit != local.as_ref().and_then(|l| l.commit.clone());
        let offer = offer_of(host, local.as_ref(), target.as_deref());
        let cluster = cluster_of(host, &all, local.as_ref(), target.as_deref());
        let others = cluster.len() - 1;
        let to = if offer.release {
            format!("v{}", offer.to.as_deref().unwrap_or("?"))
        } else {
            short(offer.to.as_deref()).unwrap_or_default()
        };
        let what = if offer.release {
            "The host downloads this release and restarts onto it."
        } else {
            "Send this board's code to the host, which rebuilds and restarts."
        };
        let title = if others > 0 {
            format!(
                "{what} The {others} other host{} that differ{} from this board update too. Agents keep running.",
                if others == 1 { "" } else { "s" },
                if others == 1 { "s" } else { "" }
            )
        } else {
            format!("{what} Agents keep running.")
        };
        let label = format!(
            "Update to {to}{}",
            if others > 0 {
                format!(" · all {} hosts", others + 1)
            } else {
                String::new()
            }
        );
        let this = cx.entity().downgrade();
        let (target_c, local_c) = (target.clone(), local.clone());
        Some(
            div()
                .mt(px(mt))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .text_px(11.5)
                .line_height(px(17.25))
                .text_color(theme::faint())
                .children(host.version.as_ref().map(|v| {
                    let mut s = format!("v{v}");
                    if let Some(p) = host.protocol {
                        s.push_str(&format!(" · protocol {p}"));
                    }
                    if let Some(c) = short(host.commit.as_deref()) {
                        s.push_str(&format!(" · {c}"));
                    }
                    div()
                        .h(px(17.))
                        .mono()
                        .child(s.clone())
                        .a11y(Node::new(Role::Text).text(s))
                }))
                .when(outdated, |d| {
                    d.child(
                        div()
                            .rounded(px(4.))
                            .bg(theme::alpha(
                                theme::status(huntaway_widgets::Status::NeedsAttention),
                                0.15,
                            ))
                            .px(px(6.))
                            .py(px(1.))
                            .text_color(tw::amber_300())
                            .child("Needs an update")
                            .a11y(
                                Node::new(Role::Text).text("Needs an update").title(
                                    "It speaks another protocol than this board. Update it.",
                                ),
                            ),
                    )
                })
                .when(behind && !outdated, |d| {
                    let t = format!(
                        "differs from this board ({})",
                        short(local.as_ref().and_then(|l| l.commit.as_deref())).unwrap_or_default()
                    );
                    d.child(
                        div()
                            .text_color(theme::muted())
                            .child(t.clone())
                            .a11y(Node::new(Role::Text).text(t)),
                    )
                })
                .when(offer.can && state.phase.is_none(), |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("update-host-{}", host.id)))
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .child(label.clone())
                            .on_click(move |_, _, cx| {
                                let (cluster, local, target) =
                                    (cluster.clone(), local_c.clone(), target_c.clone());
                                let _ = this
                                    .update(cx, |p, cx| p.update_hosts(cluster, local, target, cx));
                            })
                            .a11y(Node::new(Role::Button).text(label).title(title)),
                    )
                })
                .children(state.phase.as_ref().map(|p| {
                    let t = format!("{}…", p.replacen('_', " ", 1));
                    div()
                        .text_color(theme::status(huntaway_widgets::Status::InProgress))
                        .child(t.clone())
                        .a11y(Node::new(Role::Text).text(t))
                }))
                .when(state.up_to_date && state.phase.is_none(), |d| {
                    d.child(
                        div()
                            .text_color(theme::muted())
                            .child("already up to date")
                            .a11y(Node::new(Role::Text).text("already up to date")),
                    )
                })
                .children(state.error.clone().map(|e| {
                    div()
                        .text_color(tw::red_400())
                        .child(e.clone())
                        .a11y(Node::new(Role::Text).text(e))
                }))
                .into_any_element(),
        )
    }

    fn set_update(&mut self, host: &str, state: UpdateState, cx: &mut Context<Self>) {
        self.local.host_updates.insert(host.to_string(), state);
        cx.notify();
    }

    /// Updates each of `hosts` but those already updating (`updateHosts`), then follows each to its end.
    pub fn update_hosts(
        &mut self,
        hosts: Vec<Host>,
        local: Option<Host>,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        for host in hosts {
            if self
                .local
                .host_updates
                .get(&host.id)
                .is_some_and(|s| s.phase.is_some())
            {
                continue;
            }
            let offer = offer_of(&host, local.as_ref(), target.as_deref());
            self.set_update(
                &host.id,
                UpdateState {
                    phase: Some("starting".into()),
                    ..Default::default()
                },
                cx,
            );
            let client = self.client.clone();
            cx.spawn(async move |this, cx| {
                // Its status, None when it doesn't answer in time.
                let bg = cx.background_executor().clone();
                let status = async |client: &huntaway_client::Client, id: &str| {
                    let read = client.call(id, "admin.status", Value::Null).fuse();
                    let late = bg.timer(READ).fuse();
                    futures::pin_mut!(read, late);
                    futures::select! {
                        r = read => Some(r),
                        _ = late => None,
                    }
                };
                // Its boot, to tell it came back by: not read from a host this page can't reach.
                let boot = if host.connected {
                    match status(&client, &host.id).await {
                        Some(Ok(s)) => s["boot_id"].as_str().map(String::from),
                        _ => None,
                    }
                } else {
                    None
                };
                let sent = client
                    .call_hub("hub.hosts.pushUpdate", json!({"id": host.id}))
                    .await;
                client.invalidate(&host.id, &["admin"]);
                let set = |state: UpdateState, cx: &mut gpui::AsyncApp| {
                    let id = host.id.clone();
                    this.update(cx, |p, cx| p.set_update(&id, state, cx))
                        .is_ok()
                };
                match sent {
                    Err(e) => {
                        set(
                            UpdateState {
                                error: Some(e.to_string()),
                                ..Default::default()
                            },
                            cx,
                        );
                        return;
                    }
                    Ok(v) if v["up_to_date"].as_bool() == Some(true) => {
                        set(
                            UpdateState {
                                up_to_date: true,
                                ..Default::default()
                            },
                            cx,
                        );
                        return;
                    }
                    Ok(_) => {}
                }
                // No clock on wasm32: the polls are counted.
                let mut polls: u32 = 0;
                let mut phase = "starting".to_string();
                loop {
                    let listed = this
                        .update(cx, |p, _| {
                            p.client
                                .board()
                                .get()
                                .hosts
                                .iter()
                                .find(|h| h.id == host.id)
                                .cloned()
                        })
                        .ok()
                        .flatten();
                    let back = listed.is_some_and(|l| match &offer.to {
                        Some(to) if offer.release => l.version.as_deref() == Some(to),
                        Some(to) => l.commit.as_deref() == Some(to),
                        None => false,
                    });
                    if back {
                        set(UpdateState::default(), cx);
                        return;
                    }
                    match status(&client, &host.id).await {
                        // Not reachable from this page (a host on another protocol, which the hub lists not
                        // connected): no answer, as the React page's read waits out its timeout.
                        Some(Err(huntaway_client::wire::CallError::Disconnected(_))) => {}
                        // Failing: it's restarting.
                        Some(Err(_)) => phase = "restarting".into(),
                        None => {}
                        Some(Ok(st)) => {
                            let over = match &boot {
                                Some(b) => st["boot_id"].as_str() != Some(b),
                                None => st["restart"].is_null(),
                            };
                            if over {
                                set(UpdateState::default(), cx);
                                return;
                            }
                            if st["restart"]["phase"].as_str() == Some("failed") {
                                set(
                                    UpdateState {
                                        error: Some(
                                            st["restart"]["error"]
                                                .as_str()
                                                .unwrap_or("update failed")
                                                .to_string(),
                                        ),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                                return;
                            }
                            if let Some(p) = st["restart"]["phase"].as_str() {
                                phase = p.to_string();
                            }
                        }
                    }
                    if !set(
                        UpdateState {
                            phase: Some(phase.clone()),
                            ..Default::default()
                        },
                        cx,
                    ) {
                        return;
                    }
                    polls += 1;
                    if POLL * polls > GIVE_UP {
                        set(
                            UpdateState {
                                error: Some("it hasn't come back after 30 minutes".into()),
                                ..Default::default()
                            },
                            cx,
                        );
                        return;
                    }
                    bg.timer(POLL).await;
                }
            })
            .detach();
        }
    }
}
