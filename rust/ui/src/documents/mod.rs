//! A task's document for one of its labels (HE-141, G3.5's documents; apps/web/src/components/task/Document.tsx): a
//! plan, artifact or diagram its agent wrote, with the versions from earlier turns, read only (HE-122), and the
//! composer to talk to the agent. Read with `tasks.document` (huntaway-client reads it again as the task's
//! `document_at` changes).
//!
//! What GPUI can't draw yet: an HTML page (a plan in the board's theme, an artifact) goes in the frames layer
//! (`htmlFrame.ts`, G0.3/G3.3's, not on this branch yet), and a Mermaid diagram is drawn by Mermaid in the browser
//! (G4.3's "Mermaid through the host"). Until then the preview says so and offers the source, which is drawn here as
//! the React page's Source view is; Download (the browser's `download()`) isn't reachable from huntaway-ui yet, so it
//! copies the source instead. The agent's last reply (`Summary`, from the thread's items, [`last_reply`]) opens over the
//! composer (G3.5), in the Markdown's own 14px rather than the React one's 12.5px.

use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, ClipboardItem, Context, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::contracts::DocumentLabel;
use huntaway_protocol::domain::Task;
use huntaway_protocol::rpc::task_documents::TaskDocument;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::code::held::Held;
use huntaway_widgets::loading::Loaded;

/// What a label's document is called, its icon and its file (`documentInfo`).
pub fn info(label: DocumentLabel) -> (&'static str, Icon, &'static str) {
    match label {
        DocumentLabel::Plan => ("Plan", Icon::ClipboardList, "plan.html"),
        DocumentLabel::Artifact => ("Artifact", Icon::Sparkles, "artifact.html"),
        DocumentLabel::Diagram => ("Diagram", Icon::Workflow, "diagram.mmd"),
    }
}

/// A plan that is a whole page of its own (`isWholePage`): after any comments, a doctype or an `<html>`.
pub fn is_whole_page(html: &str) -> bool {
    let mut rest = html.trim_start();
    while let Some(after) = rest.strip_prefix("<!--") {
        match after.find("-->") {
            Some(end) => rest = after[end + 3..].trim_start(),
            None => return false,
        }
    }
    let lower = rest.get(..9).unwrap_or(rest).to_ascii_lowercase();
    let word_ends = |n: usize| {
        rest[n..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    };
    (lower.starts_with("<!doctype") && word_ends(9)) || (lower.starts_with("<html") && word_ends(5))
}

/// A version's line in the list: `v2 · 3d ago (latest)`.
pub fn version_line(
    version: i64,
    updated_at: &str,
    latest: bool,
    open: bool,
    running: bool,
) -> String {
    let at = crate::settings::parts::time_ago(updated_at);
    let tail = if !latest {
        ""
    } else if open && running {
        " (being written)"
    } else {
        " (latest)"
    };
    format!("v{version} · {at}{tail}")
}

/// `text` as `white-space: pre-wrap` lays it out in `cols` columns of a mono font: its lines, each wrapped after a run
/// of spaces where the next word wouldn't fit (the spaces hang past the edge); a word longer than a row overflows it.
pub fn wrap_pre(text: &str, cols: usize) -> Vec<String> {
    let mut out = vec![];
    for line in text.split('\n') {
        let mut row = String::new();
        let mut row_len = 0;
        let mut rest = line;
        if rest.is_empty() {
            out.push(String::new());
            continue;
        }
        while !rest.is_empty() {
            // The next word and the spaces after it.
            let word_end = rest.find(' ').unwrap_or(rest.len());
            let spaces_end = rest[word_end..]
                .find(|c| c != ' ')
                .map_or(rest.len(), |i| word_end + i);
            let (word, spaces) = (&rest[..word_end], &rest[word_end..spaces_end]);
            let word_len = word.chars().count();
            if row_len > 0 && row_len + word_len > cols {
                out.push(std::mem::take(&mut row));
                row_len = 0;
            }
            row.push_str(word);
            row.push_str(spaces);
            row_len += word_len + spaces.chars().count();
            rest = &rest[spaces_end..];
        }
        out.push(row);
    }
    out
}

/// What the agent last said, as the server's `last_assistant_text` finds it, from the thread's items (`lastReply`): its
/// latest assistant message in the main conversation, its text blocks (items of their own, `legacy:<message>:<block>`)
/// joined, or a turn's result text no message said.
pub fn last_reply(items: &[std::sync::Arc<serde_json::Value>]) -> Option<String> {
    let said: Vec<&serde_json::Value> = items
        .iter()
        .map(|i| &**i)
        .filter(|i| {
            i["type"] == "assistant_message"
                && i.get("parent_id").is_none_or(|p| p.is_null() || p == "")
        })
        .collect();
    let last = said.last()?;
    let id = |i: &serde_json::Value| i["id"].as_str().unwrap_or("").to_owned();
    let text = |i: &serde_json::Value| i["text"].as_str().unwrap_or("").to_owned();
    let joined = match message_of(&id(last)) {
        None => text(last),
        Some(of) => said
            .iter()
            .filter(|i| message_of(&id(i)).as_deref() == Some(of.as_str()))
            .map(|i| text(i))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    (!joined.is_empty()).then_some(joined)
}

/// The message a thread item's id (`legacy:<message>[:<block>]`) is of.
fn message_of(id: &str) -> Option<String> {
    let rest = id.strip_prefix("legacy:")?;
    let n = rest.split(':').next()?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| n.to_owned())
}

/// Where the document view goes: the thread, for the whole conversation.
pub type ShowThread = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct DocumentView {
    client: Client,
    host: String,
    task_id: String,
    label: DocumentLabel,
    /// The version picked; None follows the latest.
    picked: Option<i64>,
    /// The source shown in place of the preview.
    source: bool,
    doc: Held<TaskDocument>,
    /// The version `doc` reads (`picked` when it was made).
    reading: Option<i64>,
    composer: AnyView,
    show_thread: ShowThread,
    /// The width the source is laid out in, as last drawn.
    source_width: Rc<std::cell::Cell<f32>>,
    /// G3.5: the task's thread, for the agent's last reply (`Summary`), whether it's shown, and its Markdown.
    thread: Option<huntaway_client::client::ThreadHandle>,
    show_reply: bool,
    reply: Option<gpui::Entity<huntaway_markdown::Markdown>>,
    _follow: Vec<gpui::Task<()>>,
}

impl DocumentView {
    pub fn new(
        client: Client,
        host: String,
        task: &Task,
        label: DocumentLabel,
        show_thread: ShowThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let doc = Self::read(&client, &host, &task.id, label, None, cx);
        let composer = crate::task::composer_view(&client, &host, task, None, window, cx);
        // The thread's items, for the agent's last reply; and the board, for whether it's running.
        let thread = client.thread(&host, &task.id);
        let mut follow = vec![];
        if let Some(t) = &thread {
            let view = t.view.clone();
            follow.push(cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = view.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        let board = client.board().clone();
        follow.push(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        DocumentView {
            client,
            host,
            task_id: task.id.clone(),
            label,
            picked: None,
            source: false,
            doc,
            reading: None,
            composer,
            show_thread,
            source_width: Rc::new(std::cell::Cell::new(1200.)),
            thread,
            show_reply: false,
            reply: None,
            _follow: follow,
        }
    }

    fn read(
        client: &Client,
        host: &str,
        task: &str,
        label: DocumentLabel,
        version: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Held<TaskDocument> {
        let mut payload = json!({"id": task, "label": label.as_str()});
        if let Some(v) = version {
            payload["version"] = v.into();
        }
        Held::new(
            client,
            host,
            "tasks.document",
            payload,
            QueryOptions::default(),
            cx,
        )
    }

    fn pick(&mut self, version: Option<i64>, cx: &mut Context<Self>) {
        self.picked = version;
        cx.notify();
    }

    fn header(
        &self,
        doc: Option<&TaskDocument>,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (name, glyph, _) = info(self.label);
        let this = cx.entity().downgrade();
        let versions = doc.map(|d| d.versions.clone()).unwrap_or_default();
        let latest = versions.last().map(|v| v.version);
        let current = doc.and_then(|d| d.version);
        let writing = running
            && versions
                .iter()
                .find(|v| Some(v.version) == current)
                .is_some_and(|v| v.open);
        let content = doc.and_then(|d| d.content.clone());
        let select = (!versions.is_empty()).then(|| {
            let options: Vec<SelectOption> = versions
                .iter()
                .rev()
                .map(|v| {
                    SelectOption::new(
                        v.version.to_string(),
                        version_line(
                            v.version,
                            &v.updated_at,
                            Some(v.version) == latest,
                            v.open,
                            running,
                        ),
                    )
                })
                .collect();
            let pick = this.clone();
            Select::new(
                SharedString::from(format!("doc-versions-{}", self.task_id)),
                current.map(|v| v.to_string()).unwrap_or_default(),
                options,
            )
            .aria_label("Versions: one from each turn that changed it")
            .h(px(24.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .px(px(4.))
            .text_size(px(12.))
            .text_color(theme::fg())
            .on_change(move |v, _, cx| {
                let v: Option<i64> = v.parse().ok();
                let _ = pick.update(cx, |d, cx| {
                    let to = if v == latest { None } else { v };
                    d.pick(to, cx)
                });
            })
        });
        let mode = |on: bool, glyph: Icon, label: &'static str| {
            let lit = self.source == on;
            let this = this.clone();
            div()
                .id(SharedString::from(format!("doc-mode-{label}")))
                .aria_label(label)
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(20.))
                .rounded(px(4.))
                .px(px(6.))
                .text_px(11.5)
                .map(|d| {
                    if lit {
                        d.bg(theme::raised()).text_color(theme::fg())
                    } else {
                        d.text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .child(icon(
                    glyph,
                    12.,
                    if lit { theme::fg() } else { theme::muted() },
                ))
                .child(huntaway_a11y::text(label))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |d, cx| {
                        d.source = on;
                        cx.notify();
                    });
                })
        };
        let file = info(self.label).2;
        div()
            .flex()
            .flex_none()
            .h(px(40.))
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .text_px(12.)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .child(icon(glyph, 12., theme::muted()))
                    .child(huntaway_a11y::text(name)),
            )
            .children(select)
            .when(writing, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(theme::muted())
                        .child(huntaway_widgets::status::running_dot())
                        .child(huntaway_a11y::text("Writing…")),
                )
            })
            .when(self.picked.is_some(), |d| {
                let this = this.clone();
                d.child(
                    div()
                        .id("doc-latest")
                        .text_color(theme::accent())
                        .hover(|s| s.underline())
                        .child(huntaway_a11y::text("Back to the latest"))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |d, cx| d.pick(None, cx));
                        }),
                )
            })
            .children(content.map(|content| {
                let copy = content.clone();
                let download = content;
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::line())
                            .p(px(2.))
                            .child(mode(false, Icon::Eye, "Preview"))
                            .child(mode(true, Icon::Code, "Source")),
                    )
                    .child(
                        IconButton::new("doc-copy", Icon::Copy, 13.)
                            .title("Copy the source")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                    .child(
                        IconButton::new("doc-download", Icon::Download, 13.)
                            .title(format!("Download {file}"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(download.clone()))
                            }),
                    )
            }))
            .into_any_element()
    }

    /// The document's body: loading, none yet, its source, or what GPUI can't draw of it yet.
    fn body(
        &self,
        loaded: Loaded<Rc<TaskDocument>>,
        inset: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let doc = match loaded {
            Loaded::Waiting => {
                return div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(spinner(16., theme::muted()))
                    .into_any_element();
            }
            Loaded::Failed(_) => return div().into_any_element(),
            Loaded::Done(d) => d,
        };
        let label = self.label.as_str();
        let Some(content) = doc.content.clone() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(32.))
                .pb(px(inset + 32.))
                .child(
                    div()
                        .max_w(px(448.))
                        .rounded(px(12.))
                        .border_1()
                        .border_dashed()
                        .border_color(theme::line())
                        .p(px(24.))
                        .text_center()
                        .text_px(13.)
                        .line_height(px(19.5))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "This task has no {label} here: its agent publishes it with docs, and gives you the link in the thread."
                        ))),
                )
                .into_any_element();
        };
        if self.source {
            // `whitespace-pre-wrap leading-relaxed`, wrapped here and laid out a row at a time on Chromium's pixels:
            // GPUI rounds a 19.5px line to 19, which drifts a long source up half a pixel a line.
            let advance = f32::from(huntaway_widgets::text::text_width(
                window,
                "0000000000",
                theme::MONO,
                12.,
                gpui::FontWeight::NORMAL,
            )) / 10.;
            let cols = ((self.source_width.get() - 32.) / advance).floor().max(1.) as usize;
            let rows = wrap_pre(&content, cols);
            let boxes = huntaway_widgets::text::chromium_rows(rows.len(), 0., 19.5, 0., 12., 1.625);
            let width = self.source_width.clone();
            let me = cx.entity().downgrade();
            let measure = gpui::canvas(
                move |bounds, window, cx| {
                    let w = f32::from(bounds.size.width);
                    if (w - width.get()).abs() > 0.5 {
                        width.set(w);
                        let me = me.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = me.update(cx, |_, cx| cx.notify());
                            window.refresh();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            return div()
                .relative()
                .size_full()
                .child(measure)
                .child(
                    div()
                        .id("doc-source")
                        .size_full()
                        .overflow_y_scroll()
                        .p(px(16.))
                        .pb(px(inset + 16.))
                        .mono()
                        .text_px(12.)
                        .text_color(alpha(theme::fg(), 0.9))
                        .children(rows.into_iter().zip(boxes).map(|(row, (h, top))| {
                            div()
                                .h(px(h))
                                .pt(px(top))
                                .line_height(px(h - top))
                                .whitespace_nowrap()
                                .child(row)
                        })),
                )
                .into_any_element();
        }
        let what = match self.label {
            DocumentLabel::Diagram => {
                "This diagram is drawn by Mermaid, which the GPUI board doesn't run yet."
            }
            _ => "This page is shown in a frame of its own, which the GPUI board doesn't draw yet.",
        };
        let this = cx.entity().downgrade();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(32.))
            .pb(px(inset + 32.))
            .child(
                div()
                    .max_w(px(448.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme::line())
                    .p(px(24.))
                    .text_center()
                    .text_px(13.)
                    .line_height(px(19.5))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(what))
                    .child(
                        div()
                            .id("doc-show-source")
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .child(huntaway_a11y::text("Show its source"))
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |d, cx| {
                                    d.source = true;
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reading != self.picked {
            self.doc = Self::read(
                &self.client,
                &self.host,
                &self.task_id,
                self.label,
                self.picked,
                cx,
            );
            self.reading = self.picked;
        }
        let task = self
            .client
            .board()
            .get()
            .tasks
            .get(&self.task_id)
            .filter(|t| *t.host_id == *self.host)
            .map(|t| t.item.clone());
        let running = task.as_ref().is_some_and(|t| t.running);
        let waiting = task.as_ref().is_some_and(|t| t.agent_wait.is_some());
        let loaded = self.doc.loaded();
        let doc = self.doc.value();
        let error = match &loaded {
            Loaded::Failed(e) => Some(e.clone()),
            _ => None,
        };
        let content = doc.as_ref().and_then(|d| d.content.clone());
        // A plan or diagram runs to the bottom, under the composer; a page of its own design stops above it.
        let own_page = content.as_ref().is_some_and(|c| {
            self.label == DocumentLabel::Artifact
                || (self.label == DocumentLabel::Plan && is_whole_page(c))
        });
        let floating = !own_page;
        // Room to scroll clear of what floats over the bottom: the row of buttons and the composer.
        let inset = if floating { 150. } else { 0. };
        let header = self.header(doc.as_deref(), running, cx);
        let body = self.body(loaded, inset, window, cx);
        let show = self.show_thread.clone();
        // The agent's last reply covers the bottom of the document, so it's closed until asked for.
        let reply = (!running)
            .then(|| {
                self.thread
                    .as_ref()
                    .and_then(|t| t.view.get().snap.map(|s| s.items.clone()))
            })
            .flatten()
            .and_then(|items| last_reply(&items));
        let show_reply = self.show_reply;
        let reply_box = reply.as_ref().filter(|_| show_reply).map(|text| {
            let md = match &self.reply {
                Some(md) => {
                    if md.read(cx).source() != text.as_str() {
                        let t = SharedString::from(text.clone());
                        md.update(cx, |md, cx| md.set_source(t, cx));
                    }
                    md.clone()
                }
                None => {
                    let t = SharedString::from(text.clone());
                    let md = cx.new(|cx| {
                        huntaway_markdown::Markdown::new(
                            t,
                            huntaway_markdown::Options::default(),
                            cx,
                        )
                    });
                    self.reply = Some(md.clone());
                    md
                }
            };
            div().mx_auto().w_full().max_w(px(768.)).px(px(20.)).child(
                div()
                    .id("doc-reply")
                    .max_h(px(112.))
                    .overflow_y_scroll()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .px(px(12.))
                    .py(px(8.))
                    .child(md),
            )
        });
        let toggle = cx.entity().downgrade();
        let row = div()
            .mx_auto()
            .w_full()
            .max_w(px(768.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(8.))
            .text_px(12.)
            .text_color(theme::muted())
            .when(running, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(huntaway_widgets::status::running_dot())
                        .child(if waiting { "Waiting…" } else { "Working…" }),
                )
            })
            .when(reply.is_some(), |d| {
                d.child(
                    div()
                        .id("doc-summary")
                        .ml_auto()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .hover(|s| s.text_color(theme::fg()))
                        .tooltip(huntaway_widgets::tooltip::text(if show_reply {
                            "Hide the agent's last reply"
                        } else {
                            "Show the agent's last reply"
                        }))
                        .child(icon(
                            if show_reply {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronUp
                            },
                            12.,
                            theme::muted(),
                        ))
                        .child(huntaway_a11y::text("Summary"))
                        .on_click(move |_, _, cx| {
                            let _ = toggle.update(cx, |d, cx| {
                                d.show_reply = !d.show_reply;
                                cx.notify();
                            });
                        }),
                )
            })
            .child(
                div()
                    .id("doc-thread")
                    .when(reply.is_none(), |d| d.ml_auto())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .hover(|s| s.text_color(theme::fg()))
                    .child(icon(Icon::MessagesSquare, 12., theme::muted()))
                    .child(huntaway_a11y::text("Thread"))
                    .on_click(move |_, w, cx| show(w, cx)),
            );
        let overlay = div()
            .flex_none()
            .children(reply_box)
            .child(row)
            .child(self.composer.clone());
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(error.map(|e| {
                div()
                    .flex_none()
                    .bg(alpha(theme::tw::red_500(), 0.1))
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.)
                    .text_color(theme::tw::red_300())
                    .child(e)
            }))
            .child(div().relative().min_h_0().flex_1().child(body))
            .map(|d| {
                if floating {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .pt(px(24.))
                            .bg(linear_gradient(
                                0.,
                                linear_color_stop(theme::bg(), 0.6),
                                linear_color_stop(alpha(theme::bg(), 0.), 1.),
                            ))
                            .child(overlay),
                    )
                } else {
                    d.child(div().flex_none().pt(px(8.)).child(overlay))
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_wraps_as_pre_wrap() {
        assert_eq!(wrap_pre("ab cd ef", 5), ["ab cd ", "ef"]);
        assert_eq!(
            wrap_pre("  ab\n\nlongword x", 4),
            ["  ab", "", "longword ", "x"]
        );
        assert_eq!(wrap_pre("abc   def", 3), ["abc   ", "def"]);
        let line = "  <div class=\"card\"><h4>A second stylesheet <span class=\"pill grey\">not chosen</span></h4>Swapping whole stylesheets doubles what has to be kept in step, and flashes on load.</div>";
        assert_eq!(wrap_pre(line, 188).len(), 1);
    }

    #[test]
    fn the_last_reply_is_the_latest_messages_blocks_joined() {
        let item = |v: serde_json::Value| std::sync::Arc::new(v);
        let items = vec![
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:3:0", "text": "old"}),
            ),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:5:0", "text": "one"}),
            ),
            item(serde_json::json!({"type": "tool_call", "id": "legacy:5:1"})),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:5:2", "text": "two"}),
            ),
            item(
                serde_json::json!({"type": "assistant_message", "id": "legacy:6:0", "text": "sub", "parent_id": "t1"}),
            ),
        ];
        assert_eq!(last_reply(&items).as_deref(), Some("one\ntwo"));
        let items = vec![item(
            serde_json::json!({"type": "assistant_message", "id": "a1", "text": "plain"}),
        )];
        assert_eq!(last_reply(&items).as_deref(), Some("plain"));
        assert_eq!(last_reply(&[]), None);
    }

    #[test]
    fn a_whole_page_is_told_from_a_plan() {
        assert!(is_whole_page("  <!DOCTYPE html><html>"));
        assert!(is_whole_page(
            "<!-- made by -->\n<html><body>x</body></html>"
        ));
        assert!(!is_whole_page("<h1>Plan</h1><p>Steps</p>"));
        assert!(!is_whole_page("<htmlx>"));
    }
}
