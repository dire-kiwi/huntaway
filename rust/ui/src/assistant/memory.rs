//! The assistant's Memory tab (`task/Memory.tsx`): its USER.md, MEMORY.md and daily logs, which the board loads into
//! each of its runs. Edit them, see each file's history and restore a version, or import what another assistant knows
//! about the user (`assistant.memory`, `memoryFile`, `writeMemoryFile`, `memoryHistory`, `memoryDiff`,
//! `restoreMemory`, `importMemory`).
//!
//! A file's edit not saved yet, a save on its way and one refused because the assistant changed the file are kept by
//! host, task and path for the page's life ([`FILES`], Memory.tsx's `fileStates`), not by the editor, which goes when
//! another file or tab is opened.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Hsla, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, Submit, TextArea, TextInput};
use huntaway_protocol::contracts::{
    MemoryCommit, MemoryDiff, MemoryFileContent, MemoryFileInfo, MemoryFileKind, MemoryHistory,
    MemoryOverview,
};
use huntaway_protocol::domain::Task;
use huntaway_widgets::controls::Button;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::{Reads, decoded, thousands};
use huntaway_a11y::A11yExt as _;

/// An edit not saved yet: what's typed, over `base` (what the editor opened; None for a file that wasn't there).
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    content: String,
    base: Option<String>,
}

/// A memory file as its editors share it (`FileState`).
#[derive(Clone, Debug, Default)]
struct FileState {
    draft: Option<Draft>,
    saving: bool,
    conflict: bool,
    /// What the last save or restore wrote, until the file is read again: `over` is the read it was written over.
    written: Option<(String, Option<Value>)>,
}

thread_local! {
    /// Every memory file's state, by `<host>:<task>:<path>`, for the page's life.
    static FILES: RefCell<HashMap<String, FileState>> = RefCell::new(HashMap::new());
}

fn file_state(key: &str) -> FileState {
    FILES.with(|f| f.borrow().get(key).cloned().unwrap_or_default())
}

fn update_file(key: &str, f: impl FnOnce(&mut FileState)) {
    FILES.with(|files| f(files.borrow_mut().entry(key.to_owned()).or_default()));
}

/// A save's answer: what it wrote is the new base; a refusal because the assistant changed the file (not forced) shows as
/// the conflict, and why any other failed is given back.
fn saved(
    key: &str,
    r: Result<Value, huntaway_client::wire::CallError>,
    force: bool,
    over: Option<Value>,
) -> Option<String> {
    match r {
        Ok(written) => {
            let written = written["content"].as_str().unwrap_or_default().to_owned();
            update_file(key, |s| {
                s.saving = false;
                s.draft = s
                    .draft
                    .take()
                    .filter(|d| d.content != written)
                    .map(|d| Draft {
                        content: d.content,
                        base: Some(written.clone()),
                    });
                s.written = Some((written, over));
            });
            None
        }
        Err(e) => {
            let conflict = !force && e.is_tagged("Conflict");
            update_file(key, |s| {
                s.saving = false;
                s.conflict = conflict;
            });
            (!conflict)
                .then(|| crate::task::model::error_text(&e))
                .flatten()
        }
    }
}

/// Files a run is told: USER.md and MEMORY.md (and today's and yesterday's logs).
fn loaded_kind(k: MemoryFileKind) -> bool {
    matches!(k, MemoryFileKind::User | MemoryFileKind::Memory)
}

fn title(k: MemoryFileKind) -> &'static str {
    match k {
        MemoryFileKind::User => "About you",
        MemoryFileKind::Memory => "Memory",
        MemoryFileKind::Log => "Daily logs",
        MemoryFileKind::Other => "Other files",
    }
}

/// The day before `memory/YYYY-MM-DD.md`, as a log's path (`yesterday`).
pub fn yesterday(today: &str) -> String {
    let re = regex::Regex::new(r"([0-9]{4})-([0-9]{2})-([0-9]{2})").expect("a valid pattern");
    let Some(c) = re.captures(today) else {
        return String::new();
    };
    let day = chrono::NaiveDate::from_ymd_opt(
        c[1].parse().unwrap_or(0),
        c[2].parse().unwrap_or(0),
        c[3].parse().unwrap_or(0),
    );
    day.and_then(|d| d.pred_opt()).map_or(String::new(), |d| {
        format!("memory/{}.md", d.format("%Y-%m-%d"))
    })
}

/// The overview's files, with today's log listed before it's written (to start it), before the other files.
pub fn with_today(o: &MemoryOverview) -> Vec<MemoryFileInfo> {
    let mut list = o.files.clone();
    if list.iter().any(|f| f.path == o.today) {
        return list;
    }
    let today = MemoryFileInfo {
        path: o.today.clone(),
        kind: MemoryFileKind::Log,
        size: 0.,
        chars: None,
        modified: None,
    };
    match list.iter().position(|f| f.kind == MemoryFileKind::Other) {
        Some(at) => list.insert(at, today),
        None => list.push(today),
    }
    list
}

/// The patch's own header lines say nothing the commit's title doesn't (`HEADER`).
fn is_header(l: &str) -> bool {
    [
        "diff --git",
        "index ",
        "--- ",
        "+++ ",
        "new file mode",
        "deleted file mode",
        "similarity",
        "rename ",
    ]
    .iter()
    .any(|p| l.starts_with(p))
}

/// The Memory tab of an assistant (`MemoryView`).
pub struct MemoryView {
    client: Client,
    reads: Reads,
    host: String,
    profile_id: String,
    task_id: String,
    path: String,
    /// How many files have been opened: an answer about one isn't the next one's (React's `FileEditor` is keyed by it).
    opened: u64,
    /// The editor of the file open, by path.
    editor: Option<(String, Entity<TextInput>, Subscription)>,
    /// The editor's box, whose height the text area fills.
    area: Measured,
    show_history: bool,
    viewing: Option<MemoryCommit>,
    error: Option<String>,
    restoring: bool,
    restore_error: Option<String>,
    importing: Option<Entity<ImportDialog>>,
    on_show_thread: super::ShowThread,
    /// Ctrl+S wherever the focus is (React's window listener), while the tab shows.
    _keys: Subscription,
}

impl MemoryView {
    pub fn new(
        client: Client,
        task: &HostItem<Task>,
        on_show_thread: super::ShowThread,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |e, _, cx| {
            let k = &e.keystroke;
            if (k.modifiers.control || k.modifiers.platform) && k.key == "s" {
                let _ = me.update(cx, |v, cx| {
                    if v.viewing.is_none() && v.importing.is_none() {
                        v.save_now(false, cx);
                    }
                });
            }
        });
        Self {
            _keys: keys,
            reads: Reads::new(client.clone()),
            client,
            host: task.host_id.to_string(),
            profile_id: task.profile_id.clone(),
            task_id: task.id.clone(),
            path: "USER.md".into(),
            opened: 0,
            editor: None,
            area: Measured::default(),
            show_history: false,
            viewing: None,
            error: None,
            restoring: false,
            restore_error: None,
            importing: None,
            on_show_thread,
        }
    }

    fn key(&self) -> String {
        format!("{}:{}:{}", self.host, self.task_id, self.path)
    }

    fn open(&mut self, path: String, cx: &mut Context<Self>) {
        if path != self.path {
            self.path = path;
            self.opened += 1;
            self.show_history = false;
            self.viewing = None;
            self.error = None;
            self.restoring = false;
            self.restore_error = None;
        }
        cx.notify();
    }

    /// The file's read now (`fileRead`), when it's there.
    fn read_file(
        &mut self,
        exists: bool,
        cx: &mut Context<Self>,
    ) -> Option<huntaway_client::query::QueryState> {
        exists.then(|| {
            let (host, payload) = (
                self.host.clone(),
                json!({"profile_id": self.profile_id, "path": self.path}),
            );
            self.reads.get(&host, "assistant.memoryFile", payload, cx)
        })
    }

    /// Saves `content` over `base` (`saveFile`): what it wrote is the new base, and what was typed since stays on top.
    fn save(
        &mut self,
        content: String,
        base: Option<String>,
        force: bool,
        over: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let key = self.key();
        if file_state(&key).saving {
            return;
        }
        self.error = None;
        update_file(&key, |s| {
            s.saving = true;
            s.conflict = false;
        });
        let mut payload = json!({
            "profile_id": self.profile_id,
            "path": self.path,
            "content": content,
            "expected": base,
        });
        if force {
            payload["force"] = json!(true);
        }
        let (client, host, opened) = (self.client.clone(), self.host.clone(), self.opened);
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "assistant.writeMemoryFile", payload)
                .await;
            // The tab may have been left meanwhile, and opened again: the file's state is every editor's.
            let error = saved(&key, r, force, over);
            let _ = this.update(cx, |v, _| {
                if v.opened == opened {
                    v.error = error;
                }
            });
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
    }

    /// Drops the edit and reads the file again (`discard`).
    fn discard(&mut self, cx: &mut Context<Self>) {
        update_file(&self.key(), |s| {
            s.draft = None;
            s.conflict = false;
            s.written = None;
        });
        self.error = None;
        self.reads.refresh(&self.host, "assistant.memoryFile");
        cx.notify();
    }

    /// The text area for the file open, made when another file is opened.
    fn editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some((p, e, _)) = &self.editor
            && *p == self.path
        {
            return e.clone();
        }
        let label = format!("Edit {}", self.path);
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_aria_label(label)
                .with_style(InputStyle {
                    font_family: theme::MONO.into(),
                    font_size: px(12.5),
                    line_height: px(12.5 * 1.625),
                    padding: gpui::Edges {
                        top: px(12.),
                        right: px(16.),
                        bottom: px(12.),
                        left: px(16.),
                    },
                    background: None,
                    border: None,
                    focus_border: None,
                    ring: None,
                    radius: px(0.),
                    min_lines: 1,
                    ..InputStyle::textarea()
                })
                .with_keys(Keys {
                    secondary_enter: EnterKey::Emit,
                    ..Keys::area()
                })
        });
        let sub = cx.subscribe_in(&input, window, |v, input, e: &InputEvent, _, cx| match e {
            InputEvent::Changed => {
                let text = input.read(cx).text();
                v.edit(text, cx);
            }
            InputEvent::Submit(Submit::SecondaryEnter) => v.save_now(false, cx),
            _ => {}
        });
        self.editor = Some((self.path.clone(), input.clone(), sub));
        input
    }

    /// What the file open shows: its base (None while it's read; Some(None) for a file that isn't there) and content.
    fn shown(
        &mut self,
        exists: bool,
        cx: &mut Context<Self>,
    ) -> (
        Option<Option<String>>,
        String,
        Option<String>,
        Option<Value>,
    ) {
        let read = self.read_file(exists, cx);
        let read_value = read
            .as_ref()
            .and_then(|r| r.value.as_ref())
            .and_then(|v| v.as_ref().ok())
            .cloned();
        let read_error = read
            .as_ref()
            .and_then(|r| decoded::<MemoryFileContent>(r).1);
        let there: Option<Option<String>> = if !exists {
            Some(None)
        } else {
            read_value
                .as_ref()
                .and_then(|v| serde_json::from_value::<MemoryFileContent>(v.clone()).ok())
                .map(|f| Some(f.content))
        };
        let s = file_state(&self.key());
        let shown = match &s.written {
            Some((content, over)) if *over == read_value => Some(Some(content.clone())),
            _ => there,
        };
        let base = match &s.draft {
            Some(d) => Some(d.base.clone()),
            None => shown,
        };
        let content = match &s.draft {
            Some(d) => d.content.clone(),
            None => base.clone().flatten().unwrap_or_default(),
        };
        (base, content, read_error, read_value)
    }

    fn edit(&mut self, text: String, cx: &mut Context<Self>) {
        let exists = self.exists(cx);
        let (base, _, _, _) = self.shown(exists, cx);
        let Some(base) = base else { return };
        update_file(&self.key(), |s| {
            s.draft = if text == base.clone().unwrap_or_default() && !s.saving {
                None
            } else {
                Some(Draft {
                    content: text,
                    base,
                })
            };
        });
        cx.notify();
    }

    fn exists(&mut self, cx: &mut Context<Self>) -> bool {
        let (host, payload) = (self.host.clone(), json!({"profile_id": self.profile_id}));
        let (o, _) =
            decoded::<MemoryOverview>(&self.reads.get(&host, "assistant.memory", payload, cx));
        o.is_some_and(|o| {
            with_today(&o)
                .iter()
                .any(|f| f.path == self.path && f.modified.is_some())
        })
    }

    /// Ctrl+S, Ctrl+Enter and Save: saves the edit, if there is one (`force` saves it whatever is there).
    fn save_now(&mut self, force: bool, cx: &mut Context<Self>) {
        let exists = self.exists(cx);
        let (base, content, _, read_value) = self.shown(exists, cx);
        let Some(base) = base else { return };
        let dirty = content != base.clone().unwrap_or_default();
        if !dirty && !force {
            return;
        }
        self.save(
            content,
            base,
            force,
            if exists { read_value } else { None },
            cx,
        );
    }

    fn restore(&mut self, commit: &MemoryCommit, dirty: bool, cx: &mut Context<Self>) {
        // The React page asks the browser's `confirm` first while there's an edit not saved: here it goes ahead only
        // without one.
        if self.restoring || dirty {
            if dirty {
                self.restore_error = Some(format!(
                    "Restoring drops the changes you haven't saved to {}: save or revert them first.",
                    self.path
                ));
                cx.notify();
            }
            return;
        }
        self.restoring = true;
        self.restore_error = None;
        let key = self.key();
        let payload = json!({"profile_id": self.profile_id, "path": self.path, "rev": commit.sha});
        let host = self.host.clone();
        let exists = self.exists(cx);
        let over = self.shown(exists, cx).3;
        let (client, opened, sha) = (self.client.clone(), self.opened, commit.sha.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "assistant.restoreMemory", payload)
                .await;
            // As a save's: the file's state whether or not the tab is still there.
            if let Ok(c) = &r {
                let content = c["content"].as_str().unwrap_or_default().to_owned();
                update_file(&key, |s| {
                    s.draft = None;
                    s.written = Some((content, over));
                });
            }
            let _ = this.update(cx, |v, _| {
                if v.opened != opened {
                    return;
                }
                // Why it failed is for the change it was asked from, if that's still the one shown.
                let asked = v.viewing.as_ref().is_some_and(|c| c.sha == sha);
                if asked {
                    v.restoring = false;
                }
                match r {
                    Ok(_) => v.viewing = None,
                    Err(e) if asked => v.restore_error = crate::task::model::error_text(&e),
                    Err(_) => {}
                }
            });
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
    }

    fn open_import(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let (client, host, profile) = (
            self.client.clone(),
            self.host.clone(),
            self.profile_id.clone(),
        );
        let show_thread = self.on_show_thread.clone();
        let dialog = cx.new(|cx| {
            ImportDialog::new(client, host, profile, prompt, me, show_thread, window, cx)
        });
        self.importing = Some(dialog);
        cx.notify();
    }

    fn sidebar(
        &mut self,
        o: &MemoryOverview,
        files: &[MemoryFileInfo],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loaded_logs = [o.today.clone(), yesterday(&o.today)];
        let this = cx.entity();
        let prompt = o.import_prompt.clone();
        let import = Button::new("memory-import")
            .small()
            .ghost()
            .title("Bring in what another assistant knows about you")
            .icon(Icon::Import, 13.)
            .label("Import")
            .on_click({
                let this = this.clone();
                move |_, window, cx| {
                    let prompt = prompt.clone();
                    this.update(cx, |v, cx| v.open_import(prompt, window, cx))
                }
            });
        let mut list = div().flex().flex_col().py(px(4.));
        for kind in MemoryFileKind::ALL {
            let group: Vec<_> = files.iter().filter(|f| f.kind == kind).collect();
            if group.is_empty() {
                continue;
            }
            let mut g = div().flex().flex_col().py(px(4.)).child(
                div()
                    .px(px(12.))
                    .py(px(4.))
                    .text_px(11.)
                    .line_height(px(16.5))
                    .text_color(theme::faint())
                    .child(
                        title(kind)
                            .to_uppercase()
                            .a11y(huntaway_a11y::text_node(title(kind))),
                    ),
            );
            for f in group {
                let loaded = loaded_kind(f.kind) || loaded_logs.contains(&f.path);
                let chars = f.chars.map(|c| c as i64);
                let over = loaded && (chars.unwrap_or(0) as f64 > o.cap || f.size > o.cap_bytes);
                let picked = f.path == self.path;
                let name = if f.kind == MemoryFileKind::Log {
                    f.path.trim_start_matches("memory/").to_owned()
                } else {
                    f.path.clone()
                };
                let unsaved = file_state(&format!("{}:{}:{}", self.host, self.task_id, f.path))
                    .draft
                    .is_some();
                let path = f.path.clone();
                let this = this.clone();
                let right: Option<AnyElement> = if f.chars.is_none() && f.modified.is_none() {
                    Some(
                        div()
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("new"))
                            .into_any_element(),
                    )
                } else {
                    chars.filter(|_| loaded).map(|c| {
                        div()
                            .text_px(11.)
                            .text_color(if over {
                                tw::amber_300().into()
                            } else {
                                Hsla::from(theme::faint())
                            })
                            .child(huntaway_a11y::text(thousands(c)))
                            .into_any_element()
                    })
                };
                g = g.child(
                    div()
                        .id(SharedString::from(format!("memory-file-{}", f.path)))
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .h(px(31.5))
                        .text_px(13.)
                        .when(picked, |d| d.bg(theme::raised()).text_color(theme::fg()))
                        .when(!picked, |d| {
                            d.text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                        })
                        .tooltip(huntaway_widgets::tooltip::text(if loaded {
                            "Loaded into each of the assistant's runs"
                        } else {
                            "Not loaded: the assistant reads it when it needs it"
                        }))
                        .on_click(move |_, _, cx| {
                            let path = path.clone();
                            this.update(cx, |v, cx| v.open(path, cx))
                        })
                        .child(huntaway_a11y::open(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(
                                if loaded {
                                    "Loaded into each of the assistant's runs"
                                } else {
                                    "Not loaded: the assistant reads it when it needs it"
                                },
                            ),
                        ))
                        .child(icon(
                            Icon::FileText,
                            13.,
                            if loaded {
                                theme::accent()
                            } else {
                                theme::faint()
                            },
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .mono()
                                .text_px(12.)
                                .child(huntaway_a11y::text(name)),
                        )
                        .when(unsaved, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("unsaved-{}", f.path)))
                                    .size(px(6.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(tw::amber_400())
                                    .tooltip(huntaway_widgets::tooltip::text("Not saved"))
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Text)
                                            .title("Not saved"),
                                    ),
                            )
                        })
                        .children(right)
                        .child(huntaway_a11y::close()),
                );
            }
            list = list.child(g);
        }
        let note = format!(
            "Highlighted files go into every run, up to {} characters ({} KB) each. The assistant keeps them up to date; you can edit them too.",
            thousands(o.cap as i64),
            thousands((o.cap_bytes / 1024.).floor() as i64)
        );
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                huntaway_a11y::Role::Complementary,
            )))
            .flex()
            .flex_col()
            .w(px(256.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.4))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(theme::line())
                    .px(px(12.))
                    .py(px(8.))
                    .child(
                        div()
                            .text_tw_xs()
                            .medium()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("Memory")),
                    )
                    .child(import),
            )
            .child(
                div()
                    .id("memory-files")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme::line())
                    .px(px(12.))
                    .py(px(8.))
                    .child(crate::settings::parts::Para::new(
                        note,
                        theme::faint(),
                        11.,
                        11. * 1.375,
                    )),
            )
            .child(huntaway_a11y::close())
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn file_editor(
        &mut self,
        o: &MemoryOverview,
        file: Option<&MemoryFileInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loaded_logs = [o.today.clone(), yesterday(&o.today)];
        let cap = (file.is_some_and(|f| loaded_kind(f.kind)) || loaded_logs.contains(&self.path))
            .then_some(o.cap);
        let exists = file.is_some_and(|f| f.modified.is_some());
        let (base, content, read_error, _) = self.shown(exists, cx);
        let s = file_state(&self.key());
        let dirty = base.is_some() && content != base.clone().flatten().unwrap_or_default();
        let shown_error = self.error.clone().or(read_error);
        let this = cx.entity();

        let chars = content.chars().count() as f64;
        let bytes = if content.len() as f64 > o.cap_bytes / 4. {
            content.len() as f64
        } else {
            0.
        };
        let over = cap.is_some_and(|c| chars > c || bytes > o.cap_bytes);
        let mut header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(16.))
            .py(px(8.))
            .child(
                div()
                    .mono()
                    .text_px(13.)
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(self.path.clone())),
            );
        if let Some(cap) = cap {
            let mut t = format!(
                "{} / {} characters",
                thousands(chars as i64),
                thousands(cap as i64)
            );
            if chars <= cap && over {
                t.push_str(&format!(
                    " (over {} KB)",
                    thousands((o.cap_bytes / 1024.).floor() as i64)
                ));
            }
            if over {
                t.push_str(if self.path.starts_with("memory/") {
                    ": only the end is loaded"
                } else {
                    ": the rest isn't loaded"
                });
            }
            header = header.child(
                div()
                    .id("memory-cap")
                    .text_px(11.)
                    .text_color(if over {
                        tw::amber_300().into()
                    } else {
                        Hsla::from(theme::faint())
                    })
                    .tooltip(huntaway_widgets::tooltip::text(
                        "How much of it the assistant is told at the start of each run",
                    ))
                    .child(huntaway_a11y::text(t)),
            );
        }
        let mut buttons = div().ml_auto().flex().items_center().gap(px(6.));
        if o.history && exists {
            let this = this.clone();
            let b = Button::new("memory-history")
                .small()
                .icon(Icon::History, 13.)
                .label("History");
            buttons = buttons.child(if self.show_history { b } else { b.ghost() }.on_click(
                move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.show_history = !v.show_history;
                        v.viewing = None;
                        cx.notify();
                    })
                },
            ));
        }
        if dirty && self.viewing.is_none() {
            let this = this.clone();
            buttons = buttons.child(
                Button::new("memory-revert")
                    .small()
                    .ghost()
                    .title("Drop your changes")
                    .label("Revert")
                    .on_click(move |_, _, cx| this.update(cx, |v, cx| v.discard(cx))),
            );
        }
        if self.viewing.is_none() {
            let this = this.clone();
            let mut save = Button::new("memory-save")
                .small()
                .primary()
                .disabled(!dirty || s.saving)
                .title("Save (Ctrl+S)");
            save = if s.saving {
                save.child(spinner(13., gpui::white()))
            } else {
                save.icon(Icon::Save, 13.)
            };
            buttons = buttons.child(
                save.label("Save")
                    .on_click(move |_, _, cx| this.update(cx, |v, cx| v.save_now(false, cx))),
            );
        }
        header = header.child(buttons);

        let conflict = s.conflict.then(|| {
            let (a, b) = (this.clone(), this.clone());
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(alpha(tw::amber_500(), 0.25))
                .bg(alpha(tw::amber_500(), 0.1))
                .px(px(16.))
                .py(px(8.))
                .text_px(12.5)
                .text_color(tw::amber_200())
                .child(huntaway_a11y::text(format!(
                    "The assistant changed {} since you opened it.",
                    self.path
                )))
                .child(
                    Button::new("memory-load-theirs")
                        .small()
                        .label("Load its version")
                        .on_click(move |_, _, cx| a.update(cx, |v, cx| v.discard(cx))),
                )
                .child(
                    Button::new("memory-overwrite")
                        .small()
                        .danger()
                        .label("Overwrite it with yours")
                        .on_click(move |_, _, cx| b.update(cx, |v, cx| v.save_now(true, cx))),
                )
        });
        let error = shown_error.map(|e| {
            div()
                .flex_none()
                .border_b_1()
                .border_color(theme::line())
                .px(px(16.))
                .py(px(8.))
                .text_px(12.5)
                .text_color(tw::red_300())
                .child(huntaway_a11y::text(e))
        });

        let main: AnyElement = match self.viewing.clone() {
            Some(commit) => self.commit_view(&commit, dirty, cx),
            None => {
                let input = self.editor(window, cx);
                let disabled = base.is_none();
                let placeholder: SharedString = if exists {
                    "".into()
                } else {
                    format!("{} isn't there yet: write it, then save.", self.path).into()
                };
                let height = self.area.get().map(|b| b.size.height);
                input.update(cx, |i, cx| {
                    if i.text() != content {
                        i.set_text(&content, cx);
                    }
                    if i.is_disabled() != disabled {
                        i.set_disabled(disabled, window, cx);
                    }
                    let mut style = i.style().clone();
                    if style.max_height != height {
                        style.max_height = height;
                        i.set_style(style, cx);
                    }
                    i.set_placeholder(placeholder, cx);
                });
                let focus = input.clone();
                div()
                    .id("memory-area")
                    .relative()
                    .min_w_0()
                    .min_h_0()
                    .flex_1()
                    .h_full()
                    .cursor_text()
                    .on_click(move |_, window, cx| focus.update(cx, |i, cx| i.focus(window, cx)))
                    .child(self.area.measure())
                    .child(input)
                    .into_any_element()
            }
        };
        let history = self.show_history.then(|| self.history_list(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(header)
            .children(conflict)
            .children(error)
            .child(
                div()
                    .flex()
                    .min_h_0()
                    .flex_1()
                    .child(main)
                    .children(history),
            )
            .into_any_element()
    }

    fn history_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (host, payload) = (
            self.host.clone(),
            json!({"profile_id": self.profile_id, "path": self.path}),
        );
        let read = self
            .reads
            .get(&host, "assistant.memoryHistory", payload, cx);
        let (h, error) = decoded::<MemoryHistory>(&read);
        let mut col = div()
            .id("memory-history-list")
            .w(px(288.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme::line());
        if let Some(e) = &error {
            col = col.child(
                div()
                    .p(px(12.))
                    .text_px(12.)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e.clone())),
            );
        }
        let Some(h) = h else {
            if error.is_none() {
                col = col.child(div().m(px(12.)).child(spinner(14., theme::muted())));
            }
            return col.into_any_element();
        };
        if h.commits.is_empty() {
            col = col.child(
                div()
                    .p(px(12.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("No history yet.")),
            );
        }
        let this = cx.entity();
        for (i, c) in h.commits.iter().enumerate() {
            let picked = self.viewing.as_ref().is_some_and(|v| v.sha == c.sha);
            let commit = c.clone();
            let this = this.clone();
            col = col.child(
                div()
                    .id(SharedString::from(format!("commit-{}", c.sha)))
                    .w_full()
                    .border_b_1()
                    .border_color(alpha(theme::line(), 0.6))
                    .px(px(12.))
                    .py(px(8.))
                    .when(picked, |d| d.bg(theme::raised()))
                    .when(!picked, |d| d.hover(|s| s.bg(white(0.05))))
                    .on_click(move |_, _, cx| {
                        let commit = commit.clone();
                        this.update(cx, |v, cx| {
                            if v.viewing.as_ref().is_none_or(|c| c.sha != commit.sha) {
                                v.restoring = false;
                                v.restore_error = None;
                            }
                            v.viewing = Some(commit);
                            cx.notify();
                        })
                    })
                    .child(
                        div()
                            .truncate()
                            .text_px(12.5)
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(c.message.clone())),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(
                                div()
                                    .when(c.author == "You", |d| d.text_color(theme::accent()))
                                    .child(huntaway_a11y::text(c.author.clone())),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("commit-date-{}", c.sha)))
                                    .tooltip(huntaway_widgets::tooltip::text(
                                        crate::automations::text::locale_string(&c.date),
                                    ))
                                    .child(crate::settings::parts::time_ago(&c.date)),
                            )
                            .child(
                                div()
                                    .mono()
                                    .child(c.sha.chars().take(7).collect::<String>()),
                            )
                            .when(i == 0, |d| d.child(huntaway_a11y::text("(current)"))),
                    ),
            );
        }
        col.into_any_element()
    }

    fn commit_view(
        &mut self,
        commit: &MemoryCommit,
        dirty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (host, payload) = (
            self.host.clone(),
            json!({"profile_id": self.profile_id, "rev": commit.sha, "path": self.path}),
        );
        let read = self.reads.get(&host, "assistant.memoryDiff", payload, cx);
        let (diff, read_error) = decoded::<MemoryDiff>(&read);
        let error = self.restore_error.clone().or(read_error);
        let this = cx.entity();
        let header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(16.))
            .py(px(8.))
            .text_px(12.5)
            .child(
                div()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(format!(
                        "{} · {}, {}",
                        commit.message,
                        commit.author,
                        crate::automations::text::locale_string(&commit.date)
                    ))),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("memory-back")
                            .small()
                            .ghost()
                            .label("Back to editing")
                            .on_click({
                                let this = this.clone();
                                move |_, _, cx| {
                                    this.update(cx, |v, cx| {
                                        v.viewing = None;
                                        v.restoring = false;
                                        v.restore_error = None;
                                        cx.notify();
                                    })
                                }
                            }),
                    )
                    .child(
                        Button::new("memory-restore")
                            .small()
                            .disabled(self.restoring)
                            .title(format!(
                                "Put {} back as it was after this change",
                                self.path
                            ))
                            .icon(Icon::RotateCcw, 13.)
                            .label("Restore this version")
                            .on_click({
                                let commit = commit.clone();
                                move |_, _, cx| {
                                    let commit = commit.clone();
                                    this.update(cx, |v, cx| v.restore(&commit, dirty, cx))
                                }
                            }),
                    ),
            );
        let mut body = div()
            .id("memory-diff")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(12.))
            .mono()
            // `[font-variant-ligatures:none]`.
            .font_features(gpui::FontFeatures::disable_ligatures())
            .text_px(12.)
            .line_height(px(12. * 1.625));
        match &diff {
            None if error.is_none() => body = body.child(spinner(14., theme::muted())),
            None => {}
            Some(d) => {
                let lines: Vec<&str> = d.diff.split('\n').filter(|l| !is_header(l)).collect();
                if lines.concat().trim().is_empty() {
                    body = body.child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                        format!("No changes to {} in this commit.", self.path),
                    )));
                } else {
                    for l in lines {
                        let (bg, fg): (Option<Hsla>, Hsla) = if l.starts_with('+') {
                            (
                                Some(alpha(tw::emerald_500(), 0.1)),
                                tw::emerald_200().into(),
                            )
                        } else if l.starts_with('-') {
                            (Some(alpha(tw::red_500(), 0.1)), tw::red_200().into())
                        } else if l.starts_with("@@") {
                            (None, theme::faint().into())
                        } else {
                            (None, theme::muted().into())
                        };
                        body =
                            body.child(div().when_some(bg, |d, c| d.bg(c)).text_color(fg).child(
                                if l.is_empty() {
                                    " ".to_owned()
                                } else {
                                    l.to_owned()
                                },
                            ));
                    }
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .child(header)
            .children(error.map(|e| {
                div()
                    .px(px(16.))
                    .py(px(8.))
                    .text_px(12.5)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e))
            }))
            .child(body)
            .into_any_element()
    }
}

impl Render for MemoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let (host, payload) = (self.host.clone(), json!({"profile_id": self.profile_id}));
        let read = self.reads.get(&host, "assistant.memory", payload, cx);
        let (overview, error) = decoded::<MemoryOverview>(&read);
        let Some(o) = overview else {
            let el = div()
                .p(px(32.))
                .text_px(13.)
                .text_color(theme::muted())
                .child(match error {
                    Some(e) => div()
                        .child(huntaway_a11y::text(format!(
                            "Couldn't open the assistant's memory: {e}"
                        )))
                        .into_any_element(),
                    None => spinner(14., theme::muted()),
                });
            self.reads.end();
            return el.into_any_element();
        };
        let files = with_today(&o);
        let file = files.iter().find(|f| f.path == self.path).cloned();
        let sidebar = self.sidebar(&o, &files, cx);
        let editor = self.file_editor(&o, file.as_ref(), window, cx);
        self.reads.end();
        div()
            .id("memory")
            .flex()
            .size_full()
            .min_h_0()
            .child(sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .min_w_0()
                    .flex_1()
                    .child(editor),
            )
            .children(self.importing.clone())
            .into_any_element()
    }
}

/// `ImportDialog`: the prompt to paste into another assistant, and its answer, sent to this one.
pub struct ImportDialog {
    client: Client,
    host: String,
    profile_id: String,
    prompt: String,
    input: Entity<TextInput>,
    copied: bool,
    busy: bool,
    error: Option<String>,
    owner: gpui::WeakEntity<MemoryView>,
    on_sent: super::ShowThread,
    _sub: Subscription,
}

impl ImportDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        client: Client,
        host: String,
        profile_id: String,
        prompt: String,
        owner: gpui::WeakEntity<MemoryView>,
        on_sent: super::ShowThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_placeholder("Its answer…")
                .with_style(InputStyle {
                    min_lines: 10,
                    max_height: Some(px(19.5 * 10. + 18.)),
                    ..InputStyle::textarea()
                })
        });
        let sub = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            client,
            host,
            profile_id,
            prompt,
            input,
            copied: false,
            busy: false,
            error: None,
            owner,
            on_sent,
            _sub: sub,
        }
    }

    fn close(&self, cx: &mut App) {
        let _ = self.owner.update(cx, |v, cx| {
            v.importing = None;
            cx.notify();
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text();
        if text.trim().is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let payload = json!({"profile_id": self.profile_id, "text": text});
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = client
                .mutate(&host, "assistant.importMemory", payload)
                .await;
            this.update_in(cx, |d, window, cx| {
                d.busy = false;
                match r {
                    Ok(_) => {
                        d.close(cx);
                        (d.on_sent)(window, cx);
                    }
                    Err(e) => d.error = crate::task::model::error_text(&e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let empty = self.input.read(cx).text().trim().is_empty();
        let prompt = self.prompt.clone();
        let footer = modal_footer()
            .children(self.error.clone().map(|e| {
                div()
                    .text_px(12.5)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e))
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("import-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click({
                                let this = this.clone();
                                move |_, _, cx| this.update(cx, |d, cx| d.close(cx))
                            }),
                    )
                    .child({
                        let this = this.clone();
                        let b = Button::new("import-send")
                            .primary()
                            .disabled(empty || self.busy);
                        if self.busy {
                            b.child(spinner(13., gpui::white()))
                        } else {
                            b
                        }
                        .label("Send to the assistant")
                        .on_click(move |_, window, cx| this.update(cx, |d, cx| d.send(window, cx)))
                    }),
            );
        let close = this.clone();
        let submit = this.clone();
        Modal::new(
            "import-memory",
            "Import memory from another assistant",
            move |_, cx| close.update(cx, |d, cx| d.close(cx)),
        )
        .max_width(672.)
        .keep_on_backdrop(!empty)
        .on_submit(move |window, cx| submit.update(cx, |d, cx| d.send(window, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .text_px(13.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_color(theme::muted()).child(
                            huntaway_a11y::text("1. Paste this into the assistant that knows you (ChatGPT, Claude.ai, Gemini…), in a chat where it can use its memory:"),
                        ))
                        .child(
                            div()
                                .relative()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .bg(alpha(theme::raised(), 0.5))
                                .p(px(12.))
                                .pr(px(80.))
                                .text_px(12.5)
                                .line_height(px(12.5 * 1.625))
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(self.prompt.clone()))
                                .child(
                                    div().absolute().top(px(8.)).right(px(8.)).child(
                                        Button::new("import-copy")
                                            .small()
                                            .icon(Icon::Copy, 12.)
                                            .label(if self.copied { "Copied" } else { "Copy" })
                                            .on_click({
                                                let this = this.clone();
                                                move |_, _, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(prompt.clone()));
                                                    this.update(cx, |d, cx| {
                                                        d.copied = true;
                                                        cx.notify();
                                                    })
                                                }
                                            }),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_color(theme::muted()).child(
                            huntaway_a11y::text("2. Paste its answer here. Your assistant folds it into USER.md and MEMORY.md, and tells you what it changed."),
                        ))
                        .child(self.input.clone()),
                ),
        )
        .footer(footer, 16.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yesterday_of_a_log() {
        assert_eq!(yesterday("memory/2026-03-01.md"), "memory/2026-02-28.md");
        assert_eq!(yesterday("memory/2026-01-01.md"), "memory/2025-12-31.md");
        assert_eq!(yesterday("nothing"), "");
    }

    #[test]
    fn today_listed_before_the_other_files() {
        let f = |path: &str, kind| MemoryFileInfo {
            path: path.into(),
            kind,
            size: 1.,
            chars: Some(1.),
            modified: Some("x".into()),
        };
        let o = MemoryOverview {
            task_id: "t".into(),
            dir: "/d".into(),
            cap: 8000.,
            cap_bytes: 16384.,
            today: "memory/2026-11-30.md".into(),
            history: true,
            files: vec![
                f("USER.md", MemoryFileKind::User),
                f(".gitignore", MemoryFileKind::Other),
            ],
            import_prompt: String::new(),
        };
        let paths: Vec<_> = with_today(&o).into_iter().map(|f| f.path).collect();
        assert_eq!(paths, ["USER.md", "memory/2026-11-30.md", ".gitignore"]);
    }

    #[test]
    fn patch_headers_left_out() {
        assert!(is_header("diff --git a/USER.md b/USER.md"));
        assert!(is_header("+++ b/USER.md"));
        assert!(!is_header("+- a line"));
    }
}
