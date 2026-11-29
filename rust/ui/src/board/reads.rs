//! What a card reads of its host besides the board (HE-141): whether its preview answers (ui/preview.ts's
//! `usePreviewUp`, `board.previewStatus` every 2 s) and what a task in review has to merge (board/MergeWork.tsx,
//! `git.mergeWork`, every minute). Each is a small view of its own, kept by the card's key (`use_keyed_state`), that
//! holds its query and draws again as its answer changes.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, ParentElement, Render, RenderOnce,
    SharedString, Styled, Window, div, px, rgb,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::domain::{Status, TaskKind};
use huntaway_protocol::rpc::git::{MergeWork, MergeWorkBranch, MergeWorkWorktree};
use huntaway_widgets::links::preview_dot;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::code::held::Held;
use crate::model::HTask;

/// `text-st-merge`.
pub fn st_merge() -> Hsla {
    rgb(0xf472b6).into()
}

/// `text-st-done`.
pub fn st_done() -> Hsla {
    rgb(0x34d399).into()
}

/// `text-st-attention`.
pub fn st_attention() -> Hsla {
    rgb(0xf59e0b).into()
}

/// A query held by a small view: its answer, or none until it comes (or when it failed, with `failed` set).
struct Read<T> {
    held: Option<Held<T>>,
    asked: Option<(String, String, Value)>,
}

impl<T: serde::de::DeserializeOwned + 'static> Read<T> {
    fn new() -> Self {
        Self {
            held: None,
            asked: None,
        }
    }

    /// Holds `method` with `payload` on `host` (once: the same ask keeps its query).
    fn ask<V: 'static>(
        &mut self,
        client: Option<&Client>,
        host: &str,
        method: &str,
        payload: Value,
        options: QueryOptions,
        cx: &mut Context<V>,
    ) {
        let want = (host.to_owned(), method.to_owned(), payload.clone());
        if self.asked.as_ref() == Some(&want) {
            return;
        }
        self.asked = Some(want);
        self.held = client.map(|c| Held::new(c, host, method, payload, options, cx));
    }

    fn drop_query(&mut self) {
        self.held = None;
        self.asked = None;
    }

    fn value(&self) -> Option<Rc<T>> {
        self.held.as_ref().and_then(Held::value)
    }

    fn failed(&self) -> bool {
        self.held
            .as_ref()
            .is_some_and(|h| matches!(h.loaded(), huntaway_widgets::loading::Loaded::Failed(_)))
    }
}

/// Whether a task's mark is shown: a task in review with a branch of its own (`marksMergeWork`).
pub fn marks_merge_work(t: &HTask) -> bool {
    t.status == Status::InReview
        && t.kind == TaskKind::Task
        && t.project_id.is_some()
        && t.branch.is_some()
}

/// How a task's work to merge reads (`MergeWorkFacts`): `tone` picks its colour; `short` is the card's words, `long`
/// the details' and the tooltip.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeWorkFacts {
    pub tone: &'static str,
    pub short: String,
    pub long: String,
}

fn plural(n: i64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What `w` says, in words (`mergeWorkFacts`).
pub fn merge_work_facts(w: &MergeWork) -> MergeWorkFacts {
    let base = w.base.clone().unwrap_or_else(|| "its base branch".into());
    let commits = w.commits.unwrap_or(0);
    let uncommitted = w.uncommitted.unwrap_or(0);
    let worktree_gone = w.worktree == MergeWorkWorktree::Gone;
    let lost = if worktree_gone {
        "; its worktree's folder is gone"
    } else {
        ""
    };
    if w.branch == MergeWorkBranch::Gone {
        return MergeWorkFacts {
            tone: "gone",
            short: "branch gone".into(),
            long: format!(
                "Its branch is gone{}{}",
                if worktree_gone {
                    ", and so is its worktree"
                } else {
                    ""
                },
                if uncommitted > 0 {
                    format!(
                        "; its worktree has {} with uncommitted changes",
                        plural(uncommitted, "file")
                    )
                } else {
                    String::new()
                }
            ),
        };
    }
    if commits > 0 || uncommitted > 0 {
        let mut parts = vec![];
        if commits > 0 {
            parts.push(format!("{} not on {base}", plural(commits, "commit")));
        }
        if uncommitted > 0 {
            parts.push(format!(
                "{} with uncommitted changes",
                plural(uncommitted, "file")
            ));
        }
        return MergeWorkFacts {
            tone: "changes",
            short: String::new(),
            long: format!("To merge: {}{lost}", parts.join(", ")),
        };
    }
    if w.commits.is_none() {
        return MergeWorkFacts {
            tone: "unknown",
            short: String::new(),
            long: format!("Couldn't count its commits against {base}{lost}"),
        };
    }
    if worktree_gone {
        return MergeWorkFacts {
            tone: "gone",
            short: "worktree gone".into(),
            long: format!("Nothing to merge into {base}, but its worktree's folder is gone"),
        };
    }
    MergeWorkFacts {
        tone: "nothing",
        short: "nothing to merge".into(),
        long: format!(
            "Nothing to merge: {base} has all of its commits, and nothing is uncommitted"
        ),
    }
}

fn tone_color(tone: &str, other: Hsla) -> Hsla {
    match tone {
        "changes" => st_merge(),
        "gone" => alpha(tw::amber_300(), 0.8),
        _ => other,
    }
}

/// How a merge-work read is shown: the card's mark or the details' line.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Mark,
    Line,
}

/// A task's `git.mergeWork`, read while it's in review, every minute and when the window comes back.
pub struct MergeWorkRead {
    read: Read<MergeWork>,
    shown: Shown,
}

impl MergeWorkRead {
    fn sync(&mut self, client: Option<&Client>, t: &HTask, cx: &mut Context<Self>) {
        if marks_merge_work(t) {
            self.read.ask(
                client,
                &t.host_id,
                "git.mergeWork",
                json!({ "id": t.id }),
                QueryOptions {
                    refresh: Some(Duration::from_secs(60)),
                    focus: true,
                },
                cx,
            );
        } else {
            self.read.drop_query();
        }
    }
}

impl Render for MergeWorkRead {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(w) = self.read.value().filter(|_| !self.read.failed()) else {
            return div().into_any_element();
        };
        let facts = merge_work_facts(&w);
        match self.shown {
            Shown::Mark => {
                if facts.tone == "unknown" {
                    return div().into_any_element();
                }
                let color = tone_color(facts.tone, theme::faint().into());
                let count = |i: Icon, n: i64| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(icon(i, 11., color))
                        .child(huntaway_a11y::text(n.to_string()))
                };
                let inner: Vec<AnyElement> = if facts.tone == "changes" {
                    let mut v = vec![];
                    if let Some(n) = w.commits.filter(|n| *n > 0) {
                        v.push(count(Icon::GitMerge, n).into_any_element());
                    }
                    if let Some(n) = w.uncommitted.filter(|n| *n > 0) {
                        v.push(count(Icon::FilePen, n).into_any_element());
                    }
                    if w.worktree == MergeWorkWorktree::Gone {
                        v.push(
                            icon(Icon::FolderX, 11., alpha(tw::amber_300(), 0.8))
                                .into_any_element(),
                        );
                    }
                    v
                } else {
                    let i = if facts.tone == "nothing" {
                        Icon::Check
                    } else if w.branch == MergeWorkBranch::Gone {
                        Icon::Unlink
                    } else {
                        Icon::FolderX
                    };
                    vec![
                        icon(i, 11., color).into_any_element(),
                        huntaway_a11y::text(facts.short.clone()).into_any_element(),
                    ]
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .whitespace_nowrap()
                    .text_color(color)
                    .children(inner)
                    .a11y(
                        Node::new(Role::Text)
                            .name(facts.long.clone())
                            .title(facts.long.clone())
                            .attr("data-merge-work", facts.tone),
                    )
                    .into_any_element()
            }
            Shown::Line => {
                let color = tone_color(facts.tone, theme::muted().into());
                let i = match facts.tone {
                    "nothing" => Icon::Check,
                    "gone" => Icon::FolderX,
                    _ => Icon::GitMerge,
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_px(12.)
                    .line_height(px(18.))
                    .text_color(color)
                    .child(div().mt(px(2.)).flex_none().child(icon(i, 12., color)))
                    .child(
                        div()
                            .min_w_0()
                            .child(huntaway_a11y::text(facts.long.clone())),
                    )
                    .a11y(Node::new(Role::Text).attr("data-merge-work", facts.tone))
                    .into_any_element()
            }
        }
    }
}

/// The client the page reads its hosts with.
fn client_of(app: &Entity<crate::AppState>, cx: &App) -> Option<Client> {
    app.read(cx).client.clone()
}

/// The card's mark of what a task in review has to merge (`MergeWorkMark`).
#[derive(IntoElement)]
pub struct MergeWorkMark {
    pub task: HTask,
    pub app: Entity<crate::AppState>,
    /// The details' line (`MergeWorkLine`) rather than the card's mark.
    pub line: bool,
}

impl RenderOnce for MergeWorkMark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shown = if self.line { Shown::Line } else { Shown::Mark };
        let key = SharedString::from(format!(
            "merge-work:{}:{}:{}",
            if self.line { "line" } else { "mark" },
            self.task.host_id,
            self.task.id
        ));
        let read = window.use_keyed_state(key, cx, move |_, _| MergeWorkRead {
            read: Read::new(),
            shown,
        });
        let client = client_of(&self.app, cx);
        read.update(cx, |r, cx| r.sync(client.as_ref(), &self.task, cx));
        read
    }
}

/// Whether a preview answers (`board.previewStatus`): null until the first check comes back, a failed check not up.
pub struct PreviewRead {
    read: Read<Value>,
    url: String,
    label: bool,
}

impl Render for PreviewRead {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let up = !self.read.failed()
            && self
                .read
                .value()
                .is_some_and(|v| v.get("up").and_then(Value::as_bool) == Some(true));
        preview_dot(self.url.clone(), up, self.label)
    }
}

/// A task's preview dot (`PreviewDot`), its URL checked every 2 s while it's shown.
#[derive(IntoElement)]
pub struct PreviewDot {
    pub url: String,
    pub host: String,
    pub label: bool,
    pub app: Entity<crate::AppState>,
}

impl RenderOnce for PreviewDot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("preview:{}:{}", self.host, self.url));
        let (url, label) = (self.url.clone(), self.label);
        let read = window.use_keyed_state(key, cx, move |_, _| PreviewRead {
            read: Read::new(),
            url,
            label,
        });
        let client = client_of(&self.app, cx);
        read.update(cx, |r, cx| {
            r.read.ask(
                client.as_ref(),
                &self.host,
                "board.previewStatus",
                json!({ "url": self.url }),
                QueryOptions {
                    refresh: Some(Duration::from_secs(2)),
                    focus: false,
                },
                cx,
            );
        });
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(
        branch: MergeWorkBranch,
        worktree: MergeWorkWorktree,
        c: Option<i64>,
        u: Option<i64>,
    ) -> MergeWork {
        MergeWork {
            base: Some("main".into()),
            branch,
            worktree,
            commits: c,
            uncommitted: u,
        }
    }

    #[test]
    fn facts_say_what_there_is_to_merge() {
        use MergeWorkBranch as B;
        use MergeWorkWorktree as W;
        let f = merge_work_facts(&work(B::Ok, W::Ok, Some(2), Some(1)));
        assert_eq!(f.tone, "changes");
        assert_eq!(
            f.long,
            "To merge: 2 commits not on main, 1 file with uncommitted changes"
        );
        let f = merge_work_facts(&work(B::Ok, W::Gone, Some(1), None));
        assert_eq!(
            f.long,
            "To merge: 1 commit not on main; its worktree's folder is gone"
        );
        let f = merge_work_facts(&work(B::Ok, W::Ok, Some(0), Some(0)));
        assert_eq!((f.tone, f.short.as_str()), ("nothing", "nothing to merge"));
        assert_eq!(
            f.long,
            "Nothing to merge: main has all of its commits, and nothing is uncommitted"
        );
        let f = merge_work_facts(&work(B::Gone, W::Gone, None, None));
        assert_eq!(
            (f.tone, f.long.as_str()),
            ("gone", "Its branch is gone, and so is its worktree")
        );
    }
}
