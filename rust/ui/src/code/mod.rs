//! The Code tab (HE-141, G4.2): apps/web/src/components/code/ in GPUI. A task's files as they are in its working tree
//! (its worktree once ready, else its project's repository): the tree and a finder on the left (`t`), the file in the
//! middle, highlighted, and on the right where the name clicked in it is defined and used, or the file's outline. A
//! Markdown file shows as its preview first. The places gone to are kept, to go back to (the back button, Alt+←), and
//! (HE-90) what git ignores is shown on asking, with what's in the ignored folders opened.
//!
//! Everything is read with huntaway-client's queries: `git.files` (with the ignored files and the open folders when
//! they're shown), `git.status` (the changed files' marks), `git.readFile` and `git.symbol`, the files read again every
//! ten seconds as the agent may be changing them. Where the tab is (state.rs) is kept by host and task for the page's
//! life, so the Changes tab can open a file here (`state::set_code_state` and the task view's tab).

pub mod file_tree;
pub mod file_view;
pub mod held;
pub mod spans;
pub mod state;
pub mod symbols;
pub mod tree;

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::query::QueryOptions;
use huntaway_client::storage::{CODE_IGNORED, Store};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_markdown::Markdown;
use huntaway_protocol::rpc::git::{GitFileContent, GitStatus, GitSymbol, GitTree};
use huntaway_shared::symbols::OutlineEntry;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::Loaded;
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use serde_json::{Value, json};

use file_tree::{FileTree, Listing, Props};
use file_view::CodeLines;
use held::{Held, polled};
use state::{CodeState, Looked, Place, code_state, go_back, go_to, set_code_state, toggle_folder};

/// Below this width the tree and the file take turns, and the side panel goes under the file.
pub const NARROW: f32 = 760.;

/// What a click does with a path, a flag, a number, or nothing.
pub type OnPath = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type OnFlag = Rc<dyn Fn(bool, &mut Window, &mut App)>;
pub type OnNumber = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type OnAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// `n` bytes as the tab says it (`size`).
pub fn size(n: i64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1024. / 1024.)
    }
}

/// A count with thousands separated (`toLocaleString`).
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

thread_local! {
    static ASK_OPEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Opens `path` in the next Code tab opened (rust/web's `?open=`, for comparing a file's screen).
pub fn ask_open(path: String) {
    ASK_OPEN.with(|a| *a.borrow_mut() = Some(path));
}

fn is_readme(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "readme"
        || ["md", "markdown", "txt", "rst"]
            .iter()
            .any(|e| n == format!("readme.{e}"))
}

pub struct CodeView {
    client: Client,
    store: Option<Store>,
    host: String,
    task_id: String,
    key: String,
    focus: FocusHandle,
    root: Measured,
    tree: Entity<FileTree>,
    tree_shown: bool,
    /// Whether what git ignores is shown, where there's no storage to keep it in.
    ignored_here: bool,
    status: Held<GitStatus>,
    files: (Value, Held<GitTree>),
    /// The last tree read, shown while the tree is read again with another folder opened.
    last_tree: Option<Rc<GitTree>>,
    listing: Option<(Rc<GitTree>, Rc<Listing>)>,
    changed: Option<(Rc<GitStatus>, Rc<Vec<huntaway_protocol::rpc::git::GitFile>>)>,
    file: Option<(String, Held<GitFileContent>)>,
    lines: Option<Entity<CodeLines>>,
    markdown: Option<(Rc<str>, Entity<Markdown>)>,
    /// The file the preview's choice is for, the choice, and the line it was at.
    preview: (String, bool, Option<usize>),
    symbol: Option<(Looked, Held<GitSymbol>)>,
    outline_filter: Entity<TextInput>,
    outline_query: String,
    outline: Option<(Rc<str>, Rc<Vec<OutlineEntry>>)>,
    _subs: Vec<gpui::Subscription>,
}

impl CodeView {
    pub fn new(
        client: Client,
        store: Option<Store>,
        host: String,
        task_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = format!("{host}:{task_id}");
        if let Some(path) = ASK_OPEN.with(|a| a.borrow_mut().take()) {
            set_code_state(&key, cx, |s| go_to(s, Place { path, line: None }));
        }
        let status = Held::new(
            &client,
            &host,
            "git.status",
            json!({ "id": task_id }),
            QueryOptions::default(),
            cx,
        );
        let s = code_state(&key, cx);
        let ignored = store
            .as_ref()
            .and_then(|st| CODE_IGNORED.get(st))
            .is_some_and(|v| v == "1");
        let asked = Self::asked(&task_id, ignored, &s);
        let files = Held::new(&client, &host, "git.files", asked.clone(), polled(10), cx);
        let tree = cx.new(|cx| FileTree::new(window, cx));
        let leave = cx.subscribe_in(
            &tree,
            window,
            |this, _, _: &file_tree::Leave, window, cx| {
                window.focus(&this.focus, cx);
            },
        );
        let outline_filter = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Filter symbols")
                .with_style(InputStyle {
                    font_size: px(12.),
                    line_height: px(18.),
                    height: Some(px(28.)),
                    padding: gpui::Edges {
                        top: px(0.),
                        right: px(8.),
                        bottom: px(0.),
                        left: px(8.),
                    },
                    background: Some(theme::bg().into()),
                    ring: None,
                    ..InputStyle::field()
                })
        });
        let filter_sub = cx.subscribe(&outline_filter, |this, input, e: &InputEvent, cx| {
            if *e == InputEvent::Changed {
                this.outline_query = input.read(cx).text();
                cx.notify();
            }
        });
        // Keys go to the view as it opens (Code.tsx's own keys), as the Changes tab's do.
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            client,
            store,
            host,
            task_id,
            focus,
            root: Measured::default(),
            tree,
            // Narrow, it opens on the file when there's one to go to (one opened from the Changes tab).
            tree_shown: s.at.is_none(),
            ignored_here: false,
            status,
            files: (asked, files),
            last_tree: None,
            listing: None,
            changed: None,
            file: None,
            lines: None,
            markdown: None,
            preview: (String::new(), false, None),
            symbol: None,
            outline_filter,
            outline_query: String::new(),
            outline: None,
            key,
            _subs: vec![leave, filter_sub],
        }
    }

    fn asked(task_id: &str, show_ignored: bool, s: &CodeState) -> Value {
        // `{ id, ...asked }`.
        let mut out = serde_json::Map::new();
        out.insert("id".into(), json!(task_id));
        if let Value::Object(asked) = tree::files_asked(show_ignored, &s.open) {
            out.extend(asked);
        }
        Value::Object(out)
    }

    fn show_ignored(&self) -> bool {
        match &self.store {
            Some(s) => CODE_IGNORED.get(s).is_some_and(|v| v == "1"),
            None => self.ignored_here,
        }
    }

    /// Changes where the tab is, and draws it again.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&CodeState) -> CodeState) {
        set_code_state(&self.key, cx, f);
        cx.notify();
    }

    fn open(&mut self, path: &str, line: Option<usize>, cx: &mut Context<Self>) {
        let place = Place {
            path: path.to_string(),
            line,
        };
        self.change(cx, |s| go_to(s, place));
        self.tree_shown = false;
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(cx, go_back);
        window.focus(&self.focus, cx);
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let s = code_state(&self.key, cx);
        let typing = !self.focus.is_focused(window);
        match e.keystroke.key.as_str() {
            "t" if !typing && !m.control && !m.platform && !m.alt => {
                self.tree_shown = true;
                let tree = self.tree.clone();
                cx.defer_in(window, move |_, window, cx| {
                    tree.update(cx, |t, cx| t.find(window, cx))
                });
                cx.stop_propagation();
                cx.notify();
            }
            "escape" if !typing && (s.symbol.is_some() || s.outline) => {
                self.change(cx, |s| CodeState {
                    symbol: None,
                    outline: false,
                    ..s.clone()
                });
                cx.stop_propagation();
            }
            "left" if m.alt && !s.back.is_empty() => {
                self.back(window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The tree's listing, the same object while the tree is.
    fn listing(&mut self, tree: &Rc<GitTree>) -> Rc<Listing> {
        if let Some((t, l)) = &self.listing
            && Rc::ptr_eq(t, tree)
        {
            return l.clone();
        }
        let l = Rc::new(Listing {
            files: tree.files.clone(),
            folder: tree.folder.clone().flatten(),
            truncated: tree.truncated,
            ignored: tree.ignored.clone(),
        });
        self.listing = Some((tree.clone(), l.clone()));
        l
    }

    fn changed(&mut self) -> Rc<Vec<huntaway_protocol::rpc::git::GitFile>> {
        let Some(st) = self.status.value() else {
            return Rc::default();
        };
        if let Some((s, c)) = &self.changed
            && Rc::ptr_eq(s, &st)
        {
            return c.clone();
        }
        let c = Rc::new(st.files.clone().unwrap_or_default());
        self.changed = Some((st, c.clone()));
        c
    }
}

impl Focusable for CodeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The file's path from the project's folder, each folder in it a link that opens it in the tree (`Crumbs`).
fn crumbs(path: &str, folder: &str, on_folder: OnPath) -> impl IntoElement {
    let rest = path.strip_prefix(folder).unwrap_or(path);
    let parts: Vec<&str> = rest.split('/').collect();
    let last = parts.len() - 1;
    div()
        .flex()
        .min_w_0()
        .flex_1()
        .items_center()
        .overflow_hidden()
        .mono()
        .text_px(12.)
        .whitespace_nowrap()
        .children(parts.iter().enumerate().map(|(i, p)| {
            let full = format!("{folder}{}", parts[..=i].join("/"));
            if i == last {
                div()
                    .min_w_0()
                    .flex_shrink(1.)
                    .truncate()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(p.to_string()))
                    .into_any_element()
            } else {
                let f = on_folder.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("crumb:{full}")))
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()).underline())
                            .on_click(move |_, w, cx| f(&full, w, cx))
                            .child(huntaway_a11y::text(p.to_string())),
                    )
                    .child(
                        div()
                            .px(px(4.))
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("/")),
                    )
                    .into_any_element()
            }
        }))
        .a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                .title(path.to_string())
                .attr("data-testid", "code-path"),
        )
}

fn note(text: String) -> AnyElement {
    div()
        .p(px(24.))
        .text_px(13.)
        .text_color(theme::muted())
        .child(huntaway_a11y::text(text))
        .into_any_element()
}

impl Render for CodeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = code_state(&self.key, cx);
        let show_ignored = self.show_ignored();
        let asked = Self::asked(&self.task_id, show_ignored, &s);
        if asked != self.files.0 {
            if let Some(t) = self.files.1.value() {
                self.last_tree = Some(t);
            }
            let held = Held::new(
                &self.client,
                &self.host,
                "git.files",
                asked.clone(),
                polled(10),
                cx,
            );
            self.files = (asked, held);
        }
        let tree_loaded = self.files.1.loaded();
        let tree: Option<Rc<GitTree>> = match &tree_loaded {
            Loaded::Done(t) => {
                self.last_tree = Some(t.clone());
                Some(t.clone())
            }
            _ => self.last_tree.clone(),
        };
        let folder = tree
            .as_ref()
            .and_then(|t| t.folder.clone().flatten())
            .unwrap_or_default();
        // A README at the top of the project's folder shows until a file is picked.
        let readme = tree.as_ref().and_then(|t| {
            t.files
                .iter()
                .find(|p| p.strip_prefix(folder.as_str()).is_some_and(is_readme))
                .cloned()
        });
        let at: Option<Place> =
            s.at.clone()
                .or(readme.map(|path| Place { path, line: None }));
        let narrow = self
            .root
            .get()
            .is_some_and(|b| f32::from(b.size.width) < NARROW);
        let this = cx.entity().downgrade();

        // The file read.
        if let Some(a) = &at {
            if self.file.as_ref().is_none_or(|(p, _)| *p != a.path) {
                let held = Held::new(
                    &self.client,
                    &self.host,
                    "git.readFile",
                    json!({ "id": self.task_id, "path": a.path }),
                    polled(10),
                    cx,
                );
                self.file = Some((a.path.clone(), held));
            }
        } else {
            self.file = None;
        }
        // The symbol looked up.
        match &s.symbol {
            Some(l) if self.symbol.as_ref().is_none_or(|(x, _)| x != l) => {
                let held = Held::new(
                    &self.client,
                    &self.host,
                    "git.symbol",
                    json!({ "id": self.task_id, "name": l.name, "path": l.from }),
                    QueryOptions {
                        refresh: None,
                        focus: true,
                    },
                    cx,
                );
                self.symbol = Some((l.clone(), held));
            }
            None => self.symbol = None,
            _ => {}
        }

        // The tree.
        let tree_view: AnyElement = match (&tree, &tree_loaded) {
            (Some(t), _) if t.available => {
                let listing = self.listing(t);
                let changed = self.changed();
                let w = this.clone();
                let on_open: OnPath = Rc::new(move |p, window, cx| {
                    let p = p.to_string();
                    w.update(cx, |v, cx| {
                        v.open(&p, None, cx);
                        window.focus(&v.focus, cx);
                    })
                    .ok();
                });
                let w = this.clone();
                let on_toggle: OnPath = Rc::new(move |f, _, cx| {
                    let f = f.to_string();
                    w.update(cx, |v, cx| v.change(cx, |s| toggle_folder(s, &f)))
                        .ok();
                });
                let w = this.clone();
                let on_ignored: OnFlag = Rc::new(move |show, _, cx| {
                    w.update(cx, |v, cx| {
                        match &v.store {
                            Some(st) => CODE_IGNORED.set(st, Some(if show { "1" } else { "0" })),
                            None => v.ignored_here = show,
                        }
                        cx.notify();
                    })
                    .ok();
                });
                let open = Rc::new(s.open.clone());
                let at_path = at.as_ref().map(|a| a.path.clone());
                self.tree.update(cx, |tree, _| {
                    tree.set_props(Props {
                        listing,
                        changed,
                        open,
                        at: at_path,
                        show_ignored,
                        on_ignored: Some(on_ignored),
                        empty: "No files.",
                        on_open,
                        on_toggle,
                    })
                });
                self.tree.clone().into_any_element()
            }
            (Some(t), _) => div()
                .p(px(12.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "No files to show: {}.",
                    t.reason.as_deref().unwrap_or("not a git repository")
                )))
                .into_any_element(),
            (None, Loaded::Failed(e)) => {
                Loaded::<()>::Failed(e.clone()).render(|_| div().into_any_element())
            }
            (None, _) => div()
                .p(px(12.))
                .child(huntaway_widgets::loading::spinner(13., theme::fg()))
                .into_any_element(),
        };

        // The head over the file.
        let file = self.file.as_ref().map(|(_, h)| h.loaded());
        let facts = match &file {
            Some(Loaded::Done(f)) if at.as_ref().is_some_and(|a| a.path == f.path) => {
                let lines = f
                    .text
                    .as_ref()
                    .map(|t| t.split('\n').count() - usize::from(t.ends_with('\n')));
                Some(format!(
                    "{}{}",
                    lines
                        .map(|n| format!("{} lines · ", thousands(n)))
                        .unwrap_or_default(),
                    size(f.size)
                ))
            }
            _ => None,
        };
        let w = this.clone();
        let head = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(8.))
            .when(narrow, |d| {
                let w = w.clone();
                d.child(
                    IconButton::new("files", Icon::FolderTree, 14.)
                        .title("Files")
                        .on_click(move |_, _, cx| {
                            w.update(cx, |v, cx| {
                                v.tree_shown = true;
                                cx.notify();
                            })
                            .ok();
                        }),
                )
            })
            .child({
                let w = w.clone();
                div()
                    .when(s.back.is_empty(), |d| d.opacity(0.3 / 0.4))
                    .child(
                        IconButton::new("back", Icon::ArrowLeft, 14.)
                            .title("Back (Alt+←)")
                            .disabled(s.back.is_empty())
                            .on_click(move |_, window, cx| {
                                w.update(cx, |v, cx| v.back(window, cx)).ok();
                            }),
                    )
            })
            .child(match &at {
                Some(a) => {
                    let w = w.clone();
                    crumbs(
                        &a.path,
                        &folder,
                        Rc::new(move |f, _, cx| {
                            let f = f.to_string();
                            w.update(cx, |v, cx| {
                                v.change(cx, |s| {
                                    let mut open = s.open.clone();
                                    open.extend(tree::ancestors(&format!("{f}/x")));
                                    CodeState { open, ..s.clone() }
                                });
                                v.tree_shown = true;
                            })
                            .ok();
                        }),
                    )
                    .into_any_element()
                }
                None => div()
                    .flex_1()
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Pick a file"))
                    .into_any_element(),
            })
            .when_some(at.clone(), |d, a| {
                let w2 = w.clone();
                let outline_on = s.outline && s.symbol.is_none();
                d.when_some(facts, |d, f| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(4.))
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(f)),
                    )
                })
                .child(
                    IconButton::new("copy-path", Icon::Copy, 13.)
                        .title("Copy the path")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(a.path.clone()))
                        }),
                )
                .child(
                    IconButton::new("outline", Icon::ListTree, 14.)
                        .title("Symbols in this file")
                        .active(outline_on)
                        .on_click(move |_, _, cx| {
                            w2.update(cx, |v, cx| {
                                v.change(cx, |s| CodeState {
                                    outline: !(s.outline && s.symbol.is_none()),
                                    symbol: None,
                                    ..s.clone()
                                })
                            })
                            .ok();
                        }),
                )
            });

        // The file.
        let body: AnyElement = match (&at, file) {
            (None, _) => div()
                .p(px(24.))
                .text_px(13.)
                .text_color(theme::muted())
                .child(huntaway_widgets::text::with_code(
                    &[
                        (false, "Pick a file in the tree, or press "),
                        (true, "t"),
                        (
                            false,
                            " to find one. Click a name in a file to see where it's defined and used.",
                        ),
                    ],
                    theme::muted(),
                    theme::muted(),
                ))
                .into_any_element(),
            (Some(a), Some(loaded)) => {
                let a = a.clone();
                let mark = s.symbol.as_ref().map(|l| l.name.clone());
                loaded.render(|f| self.file_body(&a, &f, mark, cx))
            }
            (Some(_), None) => div().into_any_element(),
        };

        // The side panel.
        let panel: Option<AnyElement> = if let Some((looked, held)) = &self.symbol {
            let w = this.clone();
            let close = this.clone();
            Some(symbols::symbol_panel(
                &looked.name,
                held.loaded(),
                at.as_ref().map(|a| (a.path.as_str(), a.line)),
                Rc::new(move |p, l, _, cx| {
                    let p = p.to_string();
                    w.update(cx, |v, cx| v.open(&p, Some(l), cx)).ok();
                }),
                Rc::new(move |window, cx| {
                    close
                        .update(cx, |v, cx| {
                            v.change(cx, |s| CodeState {
                                symbol: None,
                                ..s.clone()
                            });
                            window.focus(&v.focus, cx);
                        })
                        .ok();
                }),
            ))
        } else if s.outline
            && let Some(a) = &at
        {
            let text = match self.file.as_ref().map(|(_, h)| h.value()) {
                Some(Some(f)) => f.text.clone(),
                _ => None,
            };
            let entries = text.map(|t| {
                let t: Rc<str> = Rc::from(t.as_str());
                match &self.outline {
                    Some((x, e)) if **x == *t => e.clone(),
                    _ => {
                        let e = Rc::new(huntaway_shared::symbols::outline(&t, &a.path));
                        self.outline = Some((t, e.clone()));
                        e
                    }
                }
            });
            let (w, close, path) = (this.clone(), this.clone(), a.path.clone());
            Some(symbols::outline_panel(
                entries.as_deref().map_or(&[], |e| e.as_slice()),
                entries.is_none(),
                &self.outline_filter,
                &self.outline_query,
                a.line,
                Rc::new(move |l, _, cx| {
                    w.update(cx, |v, cx| v.open(&path, Some(l), cx)).ok();
                }),
                Rc::new(move |window, cx| {
                    close
                        .update(cx, |v, cx| {
                            v.change(cx, |s| CodeState {
                                outline: false,
                                ..s.clone()
                            });
                            window.focus(&v.focus, cx);
                        })
                        .ok();
                }),
            ))
        } else {
            None
        };
        // The outline opens unfiltered: React's goes with its filter when it closes or a symbol's panel takes its place.
        let outlined = self.symbol.is_none() && s.outline && at.is_some();
        if !outlined && !self.outline_query.is_empty() {
            self.outline_query.clear();
            self.outline_filter.update(cx, |i, cx| i.set_text("", cx));
        }

        let tree_shown = self.tree_shown;
        div()
            .id("code-view")
            .key_context("CodeView")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .min_h_0()
            .child(self.root.measure())
            .on_key_down(cx.listener(Self::on_key))
            .when(!narrow || tree_shown, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .h_full()
                        .border_r_1()
                        .border_color(theme::line())
                        .when(narrow, |d| d.w_full())
                        .when(!narrow, |d| d.w(px(256.)).flex_none())
                        .child(tree_view),
                )
            })
            .when(!narrow || !tree_shown, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .flex_1()
                        .h_full()
                        .child(head)
                        .child(
                            div()
                                .flex()
                                .min_h_0()
                                .flex_1()
                                .when(narrow, |d| d.flex_col())
                                .child(div().min_h_0().min_w_0().flex_1().size_full().child(body))
                                .when_some(panel, |d, p| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_h_0()
                                            .border_color(theme::line())
                                            .when(narrow, |d| d.h(gpui::relative(0.4)).border_t_1())
                                            .when(!narrow, |d| {
                                                d.w(px(320.)).flex_none().border_l_1()
                                            })
                                            .child(p),
                                    )
                                }),
                        ),
                )
            })
    }
}

impl CodeView {
    /// `FileBody`: a binary or too large file's note, else its lines (or a Markdown file's preview).
    fn file_body(
        &mut self,
        at: &Place,
        f: &GitFileContent,
        mark: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if f.binary == Some(true) {
            return note(format!("A binary file ({}).", size(f.size)));
        }
        if f.too_large == Some(true) {
            return note(format!("Too large to show here ({}).", size(f.size)));
        }
        let text: &str = f.text.as_deref().unwrap_or("");
        let markdown =
            huntaway_markdown::highlight::lang_for_path(&at.path).as_deref() == Some("markdown");
        // Opened on its preview; going to a line of it shows its code.
        if self.preview.0 != at.path {
            self.preview = (at.path.clone(), markdown && at.line.is_none(), at.line);
        } else if self.preview.2 != at.line {
            self.preview.2 = at.line;
            if at.line.is_some() {
                self.preview.1 = false;
            }
        }
        let preview = markdown && self.preview.1;
        let this = cx.entity().downgrade();
        let bar = (markdown || f.not_utf8 == Some(true)).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(alpha(theme::line(), 0.6))
                .px(px(12.))
                .py(px(4.))
                .text_px(11.5)
                .when(f.not_utf8 == Some(true), |d| {
                    d.child(div().text_color(tw::amber_300()).child(huntaway_a11y::text(
                        "Not UTF-8: shown with what couldn't be read replaced.",
                    )))
                })
                .when(markdown, |d| {
                    d.child(
                        div()
                            .ml_auto()
                            .flex()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::line())
                            .p(px(2.))
                            .children([("Preview", true), ("Code", false)].map(|(label, is)| {
                                let on = preview == is;
                                let w = this.clone();
                                div()
                                    .id(label)
                                    .rounded(px(4.))
                                    .px(px(8.))
                                    .py(px(2.))
                                    .when(on, |d| d.bg(theme::raised()).text_color(theme::fg()))
                                    .when(!on, |d| {
                                        d.text_color(theme::muted())
                                            .hover(|s| s.text_color(theme::fg()))
                                    })
                                    .on_click(move |_, _, cx| {
                                        w.update(cx, |v, cx| {
                                            v.preview.1 = is;
                                            cx.notify();
                                        })
                                        .ok();
                                    })
                                    .child(huntaway_a11y::text(label))
                            })),
                    )
                })
        });
        let content: AnyElement = if preview {
            let md = match &self.markdown {
                Some((t, m)) if **t == *text => m.clone(),
                _ => {
                    let t: Rc<str> = Rc::from(text);
                    let options = crate::markdown::options(&self.client, None, cx);
                    let m = cx.new(|cx| crate::markdown::view(text.to_string(), options, cx));
                    self.markdown = Some((t, m.clone()));
                    m
                }
            };
            div()
                .id("md-preview")
                .size_full()
                .overflow_y_scroll()
                .px(px(24.))
                .py(px(16.))
                .child(md)
                .into_any_element()
        } else {
            let lines = match &self.lines {
                Some(l) if l.read(cx).path() == at.path && **l.read(cx).text() == *text => {
                    l.clone()
                }
                _ => {
                    let l = cx.new(|cx| CodeLines::new(at.path.clone(), Rc::from(text), cx));
                    self.lines = Some(l.clone());
                    l
                }
            };
            let (look, line) = (this.clone(), this.clone());
            let path = at.path.clone();
            lines.update(cx, |l, _| {
                l.line = at.line;
                l.mark = mark;
                l.on_look = Some(Rc::new(move |name, _, cx| {
                    let name = name.to_string();
                    let from = path.clone();
                    look.update(cx, |v, cx| {
                        v.change(cx, |s| CodeState {
                            symbol: Some(Looked {
                                name,
                                from: s.at.as_ref().map_or(from, |a| a.path.clone()),
                            }),
                            ..s.clone()
                        })
                    })
                    .ok();
                }));
                let p = at.path.clone();
                l.on_line = Some(Rc::new(move |n, _, cx| {
                    let p = p.clone();
                    line.update(cx, |v, cx| {
                        v.change(cx, |s| CodeState {
                            back: s.back.clone(),
                            ..go_to(
                                s,
                                Place {
                                    path: p,
                                    line: Some(n),
                                },
                            )
                        })
                    })
                    .ok();
                }));
            });
            lines.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .children(bar)
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .on_mouse_down(MouseButton::Left, |_, _, _| {})
                    .child(content),
            )
            .into_any_element()
    }
}
