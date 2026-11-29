//! The Disk tab (settings/DiskUsage.tsx, settings/disk.ts): what the profile's projects take up on each host.
//!
//! The page makes a [`DiskUsage`] for the profile shown (`DiskUsage::new(app, profile, cx)`: `profile` by name, none
//! for every profile's) and a new one when the profile changes; it draws everything under the page's header (the Disk
//! tab has no filter row: it fills the rest of the page and scrolls itself) and does its own `analytics.diskUsage`
//! reads through `app.read(cx).client`. The last measurement is kept while the page keeps the tab (measuring walks
//! every folder), and made again on "Measure again", after "Reclaim space", or when the hosts or profiles change.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, FontWeight, Hsla, IntoElement, ParentElement,
    Render, ScrollHandle, Styled, StyledText, Task, TextRun, Window, div, prelude::*, px,
};
use huntaway_client::route::Route;
use huntaway_protocol::rpc::analytics::DiskReport;
use huntaway_protocol::rpc::projects::MergedWorktreeResult;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::chart::{self, Tip, bind, heading, hex, swatch};
use super::model::{Answered, Target, targets};
use super::report::Rows;
use super::tokens_data::{grouped, js_number};
use crate::app::{AppState, error_text};
use crate::parts::text;
use disk_data::{
    DProject, DWorktree, Disk, base_name, bytes, disk_of, reclaim_targets, reclaimable,
};

/// The tab's data (settings/disk.ts), beside the view that draws it.
#[path = "disk_data.rs"]
pub mod disk_data;

/// How the parts of a project's bar are told apart: by how strong its colour is.
const PARTS: [(&str, f32); 4] = [
    ("Repository", 1.),
    ("Worktrees", 0.6),
    ("Agent runs", 0.38),
    ("Scratch & data", 0.2),
];

fn part_bytes(p: &DProject) -> [f64; 4] {
    [
        p.repo.as_ref().map_or(0., |r| r.bytes),
        p.worktree_total,
        p.runs.bytes,
        p.other.bytes,
    ]
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn plural_s(n: usize, one: &str) -> String {
    plural(n, one, &format!("{one}s"))
}

/// What reclaiming did with one done task's worktree.
#[derive(Clone)]
struct Reclaimed {
    key: String,
    title: String,
    removed: bool,
    detail: String,
    bytes: f64,
}

pub struct DiskUsage {
    pub app: Entity<AppState>,
    pub profile: Option<String>,
    tip: Entity<Tip>,
    /// The last measurement and when it came back.
    data: Option<(Rc<Disk>, i64)>,
    loading: bool,
    /// What the last read asked (the targets), to read again when they change.
    asked: Option<Vec<Target>>,
    seq: u64,
    _read: Option<Task<()>>,
    /// Projects opened or closed by hand, by host and id.
    open: HashMap<String, bool>,
    confirm: Option<Entity<ConfirmModal>>,
    reclaimed: Option<(Vec<Reclaimed>, Vec<String>)>,
    scroll: ScrollHandle,
}

impl DiskUsage {
    pub fn new(app: Entity<AppState>, profile: Option<String>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            profile,
            tip: cx.new(|_| Tip::default()),
            data: None,
            loading: false,
            asked: None,
            seq: 0,
            _read: None,
            open: HashMap::new(),
            confirm: None,
            reclaimed: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// Measures again when asked to (`again`) or when the targets changed.
    fn ensure_read(&mut self, again: bool, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let ts = targets(&app.board, self.profile.as_deref());
        if !again && self.asked.as_ref() == Some(&ts) {
            return;
        }
        let client = app.client.clone();
        self.asked = Some(ts.clone());
        self.seq += 1;
        let seq = self.seq;
        self.loading = true;
        let calls: Vec<_> = ts
            .into_iter()
            .map(|t| {
                let call = client.as_ref().map(|c| {
                    c.call(
                        &t.host,
                        "analytics.diskUsage",
                        json!({ "profile_id": t.profile_id }),
                    )
                });
                (t, call)
            })
            .collect();
        let profile = self.profile.clone();
        self._read = Some(cx.spawn(async move |this, cx| {
            let mut answered = vec![];
            let mut errors = vec![];
            for (target, call) in calls {
                let Some(call) = call else { continue };
                match call.await {
                    Ok(v) => match serde_json::from_value::<DiskReport>(v) {
                        Ok(report) => answered.push(Answered { target, report }),
                        Err(e) => errors.push(format!("{}: {e}", target.host_name)),
                    },
                    Err(e) => errors.push(format!("{}: {}", target.host_name, error_text(&e))),
                }
            }
            let _ = this.update(cx, |d, cx| {
                if d.seq != seq {
                    return;
                }
                let at = d.app.read(cx).now();
                d.data = Some((Rc::new(disk_of(profile.as_deref(), &answered, errors)), at));
                d.loading = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask_reclaim(&mut self, cx: &mut Context<Self>) {
        let Some((data, _)) = &self.data else { return };
        let targets: Vec<DProject> = reclaim_targets(data).into_iter().cloned().collect();
        let n = targets.len();
        let this = cx.entity().downgrade();
        let close = this.clone();
        let app = self.app.clone();
        let modal = cx.new(move |_| {
            let mut m = ConfirmModal::new(
                "Reclaim space",
                vec![
                    format!(
                        "Removes the worktrees of done tasks in {} whose work is merged and that have no uncommitted or untracked files (ignored files, such as build output, go with them). The tasks and branches are kept, and a task's worktree is set up again if its agent runs again.",
                        plural_s(n, "project")
                    )
                    .into(),
                    "Worktrees that aren't merged, or that have changes in them, are left alone and listed with the reason.".into(),
                ],
                "Reclaim space",
                move |_, cx| {
                    let client = app.read(cx).client.clone();
                    let calls: Vec<_> = targets
                        .iter()
                        .map(|p| {
                            let call = client.as_ref().map(|c| {
                                c.call(
                                    &p.host_id,
                                    "projects.removeMergedWorktrees",
                                    json!({ "id": p.id }),
                                )
                            });
                            (p.clone(), call)
                        })
                        .collect();
                    let this = this.clone();
                    cx.spawn(async move |cx| {
                        let mut results = vec![];
                        let mut errors = vec![];
                        for (p, call) in calls {
                            let Some(call) = call else { continue };
                            match call.await {
                                Ok(v) => {
                                    let removed: Vec<MergedWorktreeResult> =
                                        serde_json::from_value(v).unwrap_or_default();
                                    for r in removed {
                                        let w = p
                                            .worktrees
                                            .iter()
                                            .find(|w| w.task_id.as_deref() == Some(&r.task_id));
                                        results.push(Reclaimed {
                                            key: w
                                                .and_then(|w| w.key.clone())
                                                .unwrap_or_else(|| format!("#{}", r.number)),
                                            title: r.title,
                                            removed: r.removed,
                                            detail: r.detail,
                                            bytes: w.map_or(0., |w| w.size.bytes),
                                        });
                                    }
                                }
                                Err(e) => errors.push(format!("{}: {}", p.name, error_text(&e))),
                            }
                        }
                        let _ = this.update(cx, |d, cx| {
                            d.reclaimed = Some((results, errors));
                            // The hosts it ran on measure again.
                            d.ensure_read(true, cx);
                        });
                        Ok(())
                    })
                },
                move |_, cx| {
                    let _ = close.update(cx, |d, cx| {
                        d.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger();
            m.max_width = 512.;
            m
        });
        self.confirm = Some(modal);
        cx.notify();
    }
}

impl Render for DiskUsage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_read(false, cx);
        let data = self.data.clone();
        let loading = self.loading;
        let status = if loading {
            "Measuring…".to_string()
        } else if let Some((d, at)) = &data {
            format!(
                "Measured at {}, in {}",
                chart::clock(*at),
                if d.elapsed_ms < 1000. {
                    format!("{} ms", js_number(d.elapsed_ms))
                } else {
                    format!("{:.1}s", d.elapsed_ms / 1000.)
                }
            )
        } else {
            String::new()
        };
        let can_reclaim = !loading
            && data
                .as_ref()
                .is_some_and(|(d, _)| !reclaim_targets(d).is_empty());
        let (t1, t2) = (cx.entity().downgrade(), cx.entity().downgrade());
        let bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(20.))
            .py(px(8.))
            .child(
                text(12., 18.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(status)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Button::new("disk-reclaim")
                            .small()
                            .icon(Icon::Trash2, 12.)
                            .label("Reclaim space")
                            .disabled(!can_reclaim)
                            .on_click(move |_, _, cx| {
                                let _ = t1.update(cx, |d, cx| d.ask_reclaim(cx));
                            }),
                    )
                    .child(
                        IconButton::new("disk-refresh", Icon::RefreshCw, 14.)
                            .title("Measure again")
                            .on_click(move |_, _, cx| {
                                let _ = t2.update(cx, |d, cx| d.ensure_read(true, cx));
                            }),
                    ),
            );
        let mut body: Vec<AnyElement> = vec![];
        if let Some((d, _)) = &data {
            for e in &d.errors {
                body.push(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(alpha(tw::amber_500(), 0.25))
                        .bg(alpha(tw::amber_500(), 0.1))
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(12.5))
                        .text_color(tw::amber_200())
                        .child(huntaway_a11y::text(e.clone()))
                        .into_any_element(),
                );
            }
        }
        if let Some((results, errors)) = &self.reclaimed {
            body.push(self.reclaimed_list(results, errors, cx));
        }
        if let Some((d, _)) = &data {
            body.push(disk_tiles(d, window).into_any_element());
            body.push(bars(d, &self.tip));
            if let Some(t) = self.project_table(d, window, cx) {
                body.push(t);
            }
        }
        body.push(self.notes(data.as_ref().map(|(d, _)| d.as_ref())));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(
                div()
                    .id("disk-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .mx_auto()
                            .max_w(px(1152.))
                            .flex()
                            .flex_col()
                            .gap(px(24.))
                            .p(px(24.))
                            .children(body),
                    ),
            )
            .child(self.tip.clone())
            .children(self.confirm.clone())
    }
}

impl DiskUsage {
    fn reclaimed_list(
        &self,
        results: &[Reclaimed],
        errors: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let removed: Vec<&Reclaimed> = results.iter().filter(|r| r.removed).collect();
        let mut head = if results.is_empty() {
            "No done tasks have worktrees.".to_string()
        } else {
            format!(
                "Removed {}, kept {}",
                removed.len(),
                results.len() - removed.len()
            )
        };
        if !removed.is_empty() {
            head.push_str(&format!(
                ", freeing {}",
                bytes(removed.iter().map(|r| r.bytes).sum())
            ));
        }
        let this = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.6))
            .px(px(12.))
            .py(px(8.))
            .text_size(px(12.5))
            .line_height(px(18.75))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(huntaway_a11y::text(head))
                    .child(
                        div()
                            .id("disk-dismiss")
                            .ml_auto()
                            .text_size(px(11.5))
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::fg()))
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |d, cx| {
                                    d.reclaimed = None;
                                    cx.notify();
                                });
                            })
                            .child(huntaway_a11y::text("Dismiss")),
                    ),
            )
            .children(errors.iter().map(|e| {
                div()
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e.clone()))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .text_size(px(12.))
                    .children(results.iter().map(|r| {
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(theme::MONO)
                                    .text_color(if r.removed {
                                        Hsla::from(tw::emerald_400())
                                    } else {
                                        theme::faint().into()
                                    })
                                    .child(huntaway_a11y::text(r.key.clone())),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(huntaway_a11y::text(r.title.clone())),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .max_w(gpui::relative(0.55))
                                    .truncate()
                                    .text_color(theme::faint())
                                    .child(if r.removed {
                                        format!("removed, {}", bytes(r.bytes))
                                    } else {
                                        format!("kept: {}", r.detail)
                                    }),
                            )
                    })),
            )
            .into_any_element()
    }

    fn project_table(
        &self,
        data: &Disk,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if data.projects.is_empty() {
            return None;
        }
        // `md:table-cell`: the status column from 768px.
        let md = f32::from(window.viewport_size().width) >= 768.;
        let hosts: std::collections::HashSet<&str> =
            data.projects.iter().map(|p| p.host_id.as_str()).collect();
        let many_hosts = hosts.len() > 1;
        let mut rows = Rows::new();
        let mut first_body = true;
        let mut line = || std::mem::replace(&mut first_body, false);
        let head = div()
            .flex()
            .h(px(rows.next(33.25)))
            .bg(theme::panel())
            .text_size(px(11.5))
            .line_height(px(17.25))
            .text_color(theme::faint())
            .child(cell(None, false).child(huntaway_a11y::text("Folder")))
            .when(md, |d| {
                d.child(cell(Some(144.), false).child(huntaway_a11y::text("Task status")))
            })
            .child(cell(Some(96.), true).child(huntaway_a11y::text("Files")))
            .child(cell(Some(96.), true).child(huntaway_a11y::text("Size")));
        let mut body: Vec<AnyElement> = vec![];
        // A row: `py` 8 or 6 (with 18.75px of text), a line over all but the first.
        let row = |py: f32, rows: &mut Rows, first: bool| {
            let h = rows.next(py * 2. + 18.75 + if first { 0. } else { 1. });
            div()
                .flex()
                .h(px(h))
                .when(!first, |d| d.border_t_1().border_color(theme::line()))
        };
        fn gap_of<E: ParentElement>(md: bool, d: E) -> E {
            if md {
                d.child(div().w(px(144.)).flex_none())
            } else {
                d
            }
        }
        let status_gap = |d| gap_of(md, d);
        for p in &data.projects {
            let id = format!("{}:{}", p.host_id, p.id);
            // With one project there's nothing else to look at, so it starts open.
            let is_open = self
                .open
                .get(&id)
                .copied()
                .unwrap_or(data.projects.len() == 1);
            let files = p.repo.as_ref().map_or(0, |r| r.files)
                + p.worktrees.iter().map(|w| w.size.files).sum::<i64>()
                + p.runs.files
                + p.other.files;
            let this = cx.entity().downgrade();
            let key = id.clone();
            let first = line();
            body.push(
                gap_of(
                    md,
                    row(8., &mut rows, first)
                        .id(ElementId::Name(format!("disk-project-{id}").into()))
                        .bg(alpha(theme::panel(), 0.6))
                        .hover(|s| s.bg(theme::raised()))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            let k = key.clone();
                            let _ = this.update(cx, |d, cx| {
                                d.open.insert(k, !is_open);
                                cx.notify();
                            });
                        })
                        .child(
                            cell(None, false)
                                .gap(px(8.))
                                .child(div().flex_none().child(icon(
                                    if is_open {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    },
                                    13.,
                                    theme::faint(),
                                )))
                                .child(swatch(hex(p.color)))
                                .child(div().flex_none().child(huntaway_a11y::text(p.name.clone())))
                                .when(many_hosts, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(11.5))
                                            .text_color(theme::faint())
                                            .child(huntaway_a11y::text(format!(
                                                "on {}",
                                                p.host_name
                                            ))),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .text_color(theme::faint())
                                        .child(plural_s(p.worktrees.len(), "worktree")),
                                ),
                        ),
                )
                .child(
                    cell(Some(96.), true)
                        .text_color(theme::muted())
                        .child(grouped(files)),
                )
                .child(cell(Some(96.), true).child(bytes(p.total)))
                .into_any_element(),
            );
            if !is_open {
                continue;
            }
            let sub =
                |rows: &mut Rows, first: bool| row(6., rows, first).bg(alpha(theme::bg(), 0.4));
            let first = line();
            body.push(
                status_gap(
                    sub(&mut rows, first).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .pl(px(36.))
                            .pr(px(12.))
                            .child(huntaway_a11y::text("Repository"))
                            .child(
                                div()
                                    .ml(px(4.))
                                    .font_family(theme::MONO)
                                    .text_size(px(11.5))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(p.repo_path.clone())),
                            )
                            .when_some(p.git.as_ref(), |d, g| {
                                d.child(
                                    div()
                                        .ml(px(8.))
                                        .text_size(px(11.5))
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(format!(
                                            "· {} in .git",
                                            bytes(g.bytes)
                                        ))),
                                )
                            }),
                    ),
                )
                .child(
                    cell(Some(96.), true)
                        .text_color(theme::muted())
                        .child(p.repo.as_ref().map_or(String::new(), |r| grouped(r.files))),
                )
                .child(match &p.repo {
                    Some(r) => cell(Some(96.), true).child(bytes(r.bytes)),
                    None => cell(Some(96.), true).child(
                        div()
                            .italic()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Missing")),
                    ),
                })
                .into_any_element(),
            );
            for w in &p.worktrees {
                let first = line();
                body.push(self.worktree_row(w, md, sub(&mut rows, first), cx));
            }
            for (bytes_, files, label) in [
                (p.runs.bytes, p.runs.files, "Agent runs' output and logs"),
                (
                    p.other.bytes,
                    p.other.files,
                    "Scratch folder and project data",
                ),
            ] {
                if bytes_ > 0. {
                    let first = line();
                    body.push(
                        status_gap(
                            sub(&mut rows, first).child(
                                cell(None, false)
                                    .pl(px(36.))
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(label)),
                            ),
                        )
                        .child(
                            cell(Some(96.), true)
                                .text_color(theme::muted())
                                .child(grouped(files)),
                        )
                        .child(cell(Some(96.), true).child(bytes(bytes_)))
                        .into_any_element(),
                    );
                }
            }
        }
        for (b, label) in [
            (data.scratch, "Group tasks and old scratch chats"),
            (data.runs, "Agent runs of group tasks and scratch chats"),
        ] {
            if b > 0. {
                let first = line();
                body.push(
                    status_gap(
                        row(8., &mut rows, first)
                            .bg(alpha(theme::panel(), 0.6))
                            .child(
                                cell(None, false)
                                    .pl(px(36.))
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(label)),
                            ),
                    )
                    .child(div().w(px(96.)).flex_none())
                    .child(cell(Some(96.), true).child(bytes(b)))
                    .into_any_element(),
                );
            }
        }
        Some(
            div()
                .child(heading("Projects and worktrees").mb(px(8.)))
                .child(
                    div()
                        .overflow_hidden()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme::line())
                        .text_size(px(12.5))
                        .line_height(px(18.75))
                        .child(head)
                        .children(body),
                )
                .into_any_element(),
        )
    }

    fn worktree_row(
        &self,
        w: &DWorktree,
        md: bool,
        row: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.clone();
        let task_id = w.task_id.clone();
        let status = match (&w.task_id, w.status) {
            (None, _) => "No task".to_string(),
            (Some(_), Some(s)) => crate::model::status_label(s).to_string(),
            (Some(_), None) => String::new(),
        };
        let _ = cx;
        let label = match &w.task_id {
            Some(_) => div()
                .flex()
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .mr(px(8.))
                        .font_family(theme::MONO)
                        .text_size(px(11.5))
                        .text_color(theme::faint())
                        .child(w.key.clone().unwrap_or_default()),
                )
                .child(
                    div().truncate().child(
                        w.title
                            .clone()
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| "Untitled".into()),
                    ),
                ),
            None => div()
                .font_family(theme::MONO)
                .text_size(px(11.5))
                .text_color(theme::muted())
                .child(base_name(&w.path)),
        };
        row.id(ElementId::Name(format!("disk-wt-{}", w.path).into()))
            .when(task_id.is_some(), |d| {
                d.cursor_pointer().hover(|s| s.bg(theme::raised()))
            })
            .on_click(move |_, _, cx| {
                if let Some(id) = &task_id {
                    let route = Route::Task {
                        task_id: id.clone(),
                    };
                    app.update(cx, |a, cx| a.go(&route, cx));
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .pl(px(36.))
                    .pr(px(12.))
                    .child(label),
            )
            .when(md, |d| {
                let spare = reclaimable(w);
                d.child(
                    cell(Some(144.), false)
                        .when(spare, |c| c.italic().text_color(theme::faint()))
                        .when(!spare, |c| c.text_color(theme::muted()))
                        .child(huntaway_a11y::text(status)),
                )
            })
            .child(
                cell(Some(96.), true)
                    .text_color(theme::muted())
                    .child(grouped(w.size.files)),
            )
            .child(cell(Some(96.), true).child(bytes(w.size.bytes)))
            .into_any_element()
    }

    /// What the sizes are, and each host's disk.
    fn notes(&self, data: Option<&Disk>) -> AnyElement {
        let mut parts: Vec<(bool, String)> = vec![
            (false, "Sizes are the space files take up on disk, as ".into()),
            (true, "du".into()),
            (
                false,
                " counts them. Worktrees share their repository's ".into(),
            ),
            (true, ".git".into()),
            (false, " folder, which counts toward the repository. Worktrees of done tasks, and worktrees of a project's repository in its worktrees folder that no task on the host has, can usually go: Reclaim space removes the merged, clean worktrees of done tasks, or remove a task's worktree from its details. Agent runs are the folders with each run's output and logs, which a host removes some days after the run ends, and with its task.".into()),
        ];
        if self.profile.is_some() {
            parts.push((false, " A host's database and its backups hold every profile's data, so they're counted under All.".into()));
        }
        let text_all: String = parts.iter().map(|(_, t)| t.as_str()).collect();
        let runs: Vec<TextRun> = parts
            .iter()
            .map(|(mono, t)| TextRun {
                len: t.len(),
                font: gpui::Font {
                    weight: FontWeight::NORMAL,
                    ..gpui::font(if *mono { theme::MONO } else { theme::SANS })
                },
                color: theme::faint().into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            })
            .collect();
        let lines = data.map_or(vec![], |d| {
            d.filesystems
                .iter()
                .map(|f| {
                    let mut s = format!(
                        "{}'s data disk: {} free of {}.",
                        f.host_name,
                        bytes(f.free),
                        bytes(f.total)
                    );
                    if let Some(db) = f.database {
                        s.push_str(&format!(" Its database takes {}.", bytes(db)));
                    }
                    if let Some(b) = &f.backups
                        && b.files > 0
                    {
                        s.push_str(&format!(
                            " {} {} (in the backups folder of its data dir, where older ones can be deleted).",
                            if b.files == 1 {
                                "A backup of it, made when its version changed, takes".to_string()
                            } else {
                                format!("{} backups of it, made when its version changed, take", b.files)
                            },
                            bytes(b.bytes)
                        ));
                    }
                    if let Some(days) = f.runs_kept_days {
                        s.push_str(&format!(
                            " It keeps a run's folder for {} after the run ends.",
                            plural_s(days as usize, "day")
                        ));
                    }
                    s
                })
                .collect()
        });
        div()
            .text_size(px(11.5))
            .line_height(px(11.5 * 1.625))
            .text_color(theme::faint())
            .child(huntaway_a11y::styled(
                StyledText::new(text_all).with_runs(runs),
            ))
            .children(
                lines
                    .into_iter()
                    .map(|l| div().child(huntaway_a11y::text(l))),
            )
            .into_any_element()
    }
}

/// A table's cell: `px-3`, `w` wide (none: the rest), right-aligned or not.
fn cell(w: Option<f32>, right: bool) -> Div {
    let d = div()
        .px(px(12.))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap();
    let d = match w {
        Some(w) => d.w(px(w)).flex_none(),
        None => d.flex_1().min_w_0(),
    };
    if right { d.justify_end() } else { d }
}

/// A figure with its label and hint (DiskUsage's `tile`), as tall as its row's tallest.
fn disk_tile(label: &str, value: String, hint: String, hero: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(alpha(theme::panel(), 0.6))
        .px(px(16.))
        .py(px(12.))
        .child(
            text(11.5, 17.25)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(label.to_string())),
        )
        .child(
            text(if hero { 26. } else { 20. }, 32.)
                .mt(px(4.))
                .font_weight(FontWeight::BOLD)
                .child(huntaway_a11y::text(value)),
        )
        .child(
            text(11.5, 17.25)
                .mt(px(2.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text(hint)),
        )
}

fn disk_tiles(data: &Disk, window: &Window) -> Div {
    let sum = |f: &dyn Fn(&DProject) -> f64| data.projects.iter().map(f).sum::<f64>();
    let repo = sum(&|p| p.repo.as_ref().map_or(0., |r| r.bytes));
    let git = sum(&|p| p.git.as_ref().map_or(0., |r| r.bytes));
    let worktrees: Vec<&DWorktree> = data.projects.iter().flat_map(|p| &p.worktrees).collect();
    let spare: Vec<&&DWorktree> = worktrees.iter().filter(|w| reclaimable(w)).collect();
    let databases: f64 = data
        .filesystems
        .iter()
        .map(|f| f.database.unwrap_or(0.))
        .sum();
    let items = vec![
        disk_tile(
            "Total",
            bytes(sum(&|p| p.total) + data.scratch + data.runs),
            format!(
                "{}, scratch included",
                plural_s(data.projects.len(), "project")
            ),
            true,
        ),
        disk_tile(
            "Repositories",
            bytes(repo),
            format!("{} of it in .git", bytes(git)),
            false,
        ),
        disk_tile(
            "Worktrees",
            bytes(sum(&|p| p.worktree_total)),
            plural_s(worktrees.len(), "worktree"),
            false,
        ),
        disk_tile(
            "Agent runs",
            bytes(sum(&|p| p.runs.bytes) + data.runs),
            if databases != 0. {
                format!("Output and logs; the database takes {}", bytes(databases))
            } else {
                "Output and logs".into()
            },
            false,
        ),
        disk_tile(
            "Reclaimable",
            bytes(spare.iter().map(|w| w.size.bytes).sum()),
            format!(
                "{} of done tasks or no task",
                plural_s(spare.len(), "worktree")
            ),
            false,
        ),
    ];
    // `grid-cols-2 md:grid-cols-3 xl:grid-cols-5`.
    let width = f32::from(window.viewport_size().width);
    let per = if width >= 1280. {
        5
    } else if width >= 768. {
        3
    } else {
        2
    };
    let mut rows = vec![];
    let mut it = items.into_iter().peekable();
    while it.peek().is_some() {
        let mut row = div().flex().gap(px(12.));
        let mut n = 0;
        for t in it.by_ref().take(per) {
            row = row.child(t);
            n += 1;
        }
        // The grid's empty cells.
        for _ in n..per {
            row = row.child(div().flex_1().min_w_0());
        }
        rows.push(row);
    }
    div().flex().flex_col().gap(px(12.)).children(rows)
}

/// One bar per project, biggest first, split into its repository, worktrees and the rest.
fn bars(data: &Disk, tip: &Entity<Tip>) -> AnyElement {
    if data.projects.is_empty() {
        return chart::empty("No projects", 24.).into_any_element();
    }
    let max = data.projects.iter().map(|p| p.total).fold(1., f64::max);
    let rows = data.projects.iter().map(|p| {
        let pb = part_bytes(p);
        let parts: Vec<(usize, f64)> = (0..4).map(|i| (i, pb[i])).filter(|x| x.1 > 0.).collect();
        let n = parts.len();
        let color = p.color;
        let name = p.name.clone();
        let total = p.total;
        let row = div()
            .id(ElementId::Name(
                format!("disk-bar-{}:{}", p.host_id, p.id).into(),
            ))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(2.))
            .py(px(2.))
            .hover(|s| s.bg(chart::bar_hover()))
            .child(
                div()
                    .w(px(160.))
                    .flex_none()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(p.name.clone())),
            )
            .child(
                div().flex().h(px(14.)).flex_1().min_w_0().child(
                    div()
                        .flex()
                        .h_full()
                        .gap(px(2.))
                        .w(gpui::relative((p.total / max) as f32))
                        .children(parts.iter().enumerate().map(|(i, (k, b))| {
                            div()
                                .h_full()
                                .flex_grow((*b / total.max(1.)) as f32)
                                .flex_shrink(1.)
                                .flex_basis(px(0.))
                                .min_w(px(2.))
                                .bg(alpha(hex(color), PARTS[*k].1))
                                .when(i == n - 1, |d| d.rounded_r(px(4.)))
                        })),
                ),
            )
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .text_right()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(bytes(p.total)),
            );
        bind(row, tip, move || {
            div()
                .child(
                    div()
                        .mb(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(swatch(hex(color)))
                        .child(huntaway_a11y::text(name.clone())),
                )
                .children(PARTS.iter().enumerate().map(|(i, (label, op))| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(swatch(alpha(hex(color), *op)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme::muted())
                                .child(*label),
                        )
                        .child(div().pl(px(12.)).child(bytes(pb[i])))
                }))
                .child(
                    div()
                        .mt(px(4.))
                        .border_t_1()
                        .border_color(theme::line())
                        .pt(px(4.))
                        .text_right()
                        .child(bytes(total)),
                )
                .into_any_element()
        })
        .into_any_element()
    });
    let legend = div()
        .pt(px(8.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(4.))
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::muted())
        .children(PARTS.iter().map(|(label, op)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(swatch(alpha(hex("#c8c8d0"), *op)))
                .child(*label)
        }))
        .child(
            div()
                .text_color(theme::faint())
                .child(huntaway_a11y::text("in each project's colour")),
        );
    div()
        .child(heading("By project").mb(px(8.)))
        .child(
            chart::frame()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(rows)
                .child(legend),
        )
        .into_any_element()
}
