//! The Changes tab (HE-141, G4.1): apps/web/src/components/changes/ in GPUI. Laid out as the Code tab is: the tree of
//! the files the task changed on the left (the Code tab's, with its finder, `t`), and on the right the diff of the
//! file picked, or all of them until one is. The changes are the task's own work against where it started,
//! uncommitted and untracked files too (`git.taskDiff`), read again every four seconds. Each file opens in the Code tab
//! at its first change.
//!
//! Diffs are highlighted (huntaway-markdown's highlighter, a file's hunks once it's scrolled near, off the frame),
//! unified or side by side (`|`, kept in `ia.changes.layout`), and drawn as a virtual list (`gpui::list`: a row per
//! line, hunk and file header, the file's header kept at the top as it scrolls). Lines are picked by their numbers
//! (drag or shift-click for more) and commented on for the agent (`n` or a line's comment button): the comments wait
//! in a review at the bottom (`ia.review.<host>:<task>`, as the React app keeps it) until they're sent with
//! `tasks.send`.
//!
//! The React tab has no staging, discarding, committing or stashing (the old lazygit-style view went with HE-96), so
//! neither has this one; the `git.*` methods for them are the host's, for agents and the review.

pub mod comments;
pub mod compare;
pub mod diffs;
mod patch;
mod review_bar;
mod text;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, ListAlignment, ListState, MouseButton, ParentElement, Render, Styled, Window,
    div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, InputStyle, Keys, TextArea, TextInput};
use huntaway_markdown::highlight::Run;
use huntaway_protocol::rpc::git::{DiffResult, GitFile};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::Loaded;
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::json;

use crate::code::file_tree::{FileTree, Listing, Props};
use crate::code::held::{Held, polled};
use crate::code::state::{Place, changes_place, go_to, set_changes_place, set_code_state};
use crate::code::tree::{ancestors, build_tree, rows};
use comments::{CommentSource, Review, branch_source, review_key};
use diffs::{FileDiff, parse_diff};
use patch::Item;

/// Below this width the tree and the diff take turns.
const NARROW: f32 = 760.;
/// How unified or split diffs are kept (git/model.ts's `layoutAtom`).
const LAYOUT_KEY: &str = "ia.changes.layout";

/// What the page asks of the next Changes tab opened (rust/web's switches, for comparing its screens with the React
/// tab driven by clicks): the layout, a scroll down the diff (in pixels, once it's drawn), and a comment added on a
/// line of a file (`path`, the line's number in the file as it is now, the note).
#[derive(Clone, Debug, Default)]
pub struct Asked {
    pub split: Option<bool>,
    pub scroll: Option<f32>,
    pub comment: Option<(String, u32, String)>,
    /// The file picked.
    pub file: Option<String>,
}

thread_local! {
    static ASKED: std::cell::RefCell<Option<Asked>> = const { std::cell::RefCell::new(None) };
}

pub fn ask(asked: Asked) {
    ASKED.with(|a| *a.borrow_mut() = Some(asked));
}

/// What the review bar needs of the task.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskFacts {
    pub running: bool,
    pub steerable: bool,
    pub queued: bool,
}

/// A file's highlighted lines, by hunk and line (`FileRuns`); a line with none shows plain.
pub(crate) type FileRuns = Vec<Vec<Option<Vec<Run>>>>;

/// The line of the file as it is now that its first change is at (`firstChange`).
fn first_change(f: &FileDiff) -> Option<usize> {
    let h = f.hunks.first()?;
    let i = h.lines.iter().position(|l| l.kind != ' ').unwrap_or(0);
    let at = h.lines[i..].iter().find_map(|l| l.new);
    Some(at.map_or(h.new_start.max(1) as usize, |n| n as usize))
}

/// A changed file as the Code tab's tree marks it (`asChanged`).
fn as_changed(f: &FileDiff) -> GitFile {
    let x = if f.old_path.is_none() {
        "A"
    } else if f.new_path.is_none() {
        "D"
    } else if f.old_path != f.new_path {
        "R"
    } else {
        "M"
    };
    GitFile {
        path: f.path.clone(),
        orig_path: (f.old_path != f.new_path)
            .then(|| f.old_path.clone())
            .flatten(),
        x: x.into(),
        y: " ".into(),
    }
}

/// A diff read into what the tab shows of it.
pub(crate) struct Parsed {
    diff: Rc<DiffResult>,
    files: Vec<FileDiff>,
    /// New files whose contents the diff hasn't (only the first 50's are read).
    unread: Vec<String>,
    listing: Rc<Listing>,
    changed: Rc<Vec<GitFile>>,
    /// The diff was cut (at 2 MB).
    cut: bool,
    /// The files in the tree's order, for `j`/`k`.
    order: Vec<String>,
    layouts: Vec<patch::FileLayout>,
}

impl Parsed {
    fn new(diff: Rc<DiffResult>) -> Self {
        let files = parse_diff(diff.patch.as_deref().unwrap_or(""));
        let layouts = files.iter().map(patch::layout_of).collect();
        let known: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let unread: Vec<String> = diff
            .untracked
            .iter()
            .flatten()
            .filter(|p| !known.contains(p.as_str()))
            .cloned()
            .collect();
        let paths: Vec<String> = files
            .iter()
            .map(|f| f.path.clone())
            .chain(unread.iter().cloned())
            .collect();
        let mut changed: Vec<GitFile> = files.iter().map(as_changed).collect();
        changed.extend(unread.iter().map(|p| GitFile {
            path: p.clone(),
            orig_path: None,
            x: "A".into(),
            y: " ".into(),
        }));
        let cut = diff
            .patch
            .as_deref()
            .is_some_and(|p| p.contains("\n… [truncated"));
        let every: HashSet<String> = paths.iter().flat_map(|p| ancestors(p)).collect();
        let order = rows(
            &build_tree(&paths, None, &[]),
            &|f| every.contains(f),
            &HashSet::new(),
        )
        .into_iter()
        .filter(|r| !r.folder)
        .map(|r| r.path)
        .collect();
        Parsed {
            listing: Rc::new(Listing {
                files: paths,
                folder: None,
                truncated: false,
                ignored: None,
            }),
            changed: Rc::new(changed),
            diff,
            files,
            unread,
            cut,
            layouts,
            order,
        }
    }
}

/// Lines picked: in which (shown) file, and from which row to which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sel {
    file: usize,
    anchor: usize,
    cursor: usize,
}

pub struct ChangesView {
    client: Client,
    store: Option<Store>,
    host: String,
    task_id: String,
    key: String,
    facts: TaskFacts,
    focus: FocusHandle,
    root: Measured,
    tree: Entity<FileTree>,
    tree_shown: bool,
    diff: Held<DiffResult>,
    parsed: Option<Rc<Parsed>>,
    split: bool,
    /// Files folded or unfolded by hand, by `<shown index>:<path>`.
    folded: HashMap<String, bool>,
    sel: Option<Sel>,
    dragging: bool,
    /// The row under the pointer, for its comment button.
    hovered: Option<(usize, usize)>,
    review: Review,
    review_seen: Option<u64>,
    drafts: HashMap<String, Entity<TextInput>>,
    focus_draft: Option<String>,
    review_open: bool,
    sending: bool,
    flash: Option<String>,
    flash_timer: Option<gpui::Task<()>>,
    /// A comment to scroll to once its file's diff is drawn.
    jump: Option<String>,
    list: ListState,
    items: Rc<Vec<Item>>,
    /// The items' text, for selecting it, and what it's drawn as this frame.
    text: Option<Rc<text::DiffText>>,
    area: Option<huntaway_markdown::select::Area>,
    /// Which files (by index in `parsed.files`) the items were made for, and the files' highlighted lines.
    shown: Vec<usize>,
    /// The comments under each row of the files shown, and the diff pane's box.
    under_rows: HashMap<(usize, usize), Vec<comments::Comment>>,
    pane: Measured,
    runs: HashMap<usize, Option<Rc<FileRuns>>>,
    highlighting: Vec<gpui::Task<()>>,
    scroll_x: f32,
    confirm: Option<Entity<ConfirmModal>>,
    on_show_code: crate::code::OnAction,
    /// What the page asked of this tab, until the diff has come to do it on.
    asked: Option<Asked>,
    /// Only the branch's diff, as the compare view shows each task's (`BranchView` with no comments): no tree, no bar,
    /// no picking lines or commenting, no keys, and no polling (the diff is read again as the task changes).
    bare: bool,
    _subs: Vec<gpui::Subscription>,
    _watch: Option<gpui::Task<()>>,
}

impl ChangesView {
    pub fn new(
        client: Client,
        store: Option<Store>,
        host: String,
        task_id: String,
        on_show_code: crate::code::OnAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::make(
            client,
            store,
            host,
            task_id,
            on_show_code,
            false,
            window,
            cx,
        )
    }

    /// A task's diff against its base alone, unified or `split`, for the compare view.
    pub fn bare(
        client: Client,
        host: String,
        task_id: String,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut v = Self::make(
            client,
            None,
            host,
            task_id,
            Rc::new(|_, _| {}),
            true,
            window,
            cx,
        );
        v.split = split;
        v
    }

    /// Unified or side by side, as the compare view's toggle says.
    pub fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split != split {
            self.split = split;
            self.scroll_x = 0.;
            cx.notify();
        }
    }

    /// Scrolls to file `path`'s diff, unfolded (the compare view's overview).
    pub fn go_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(p) = self.parsed() else { return };
        let Some(i) = p.files.iter().position(|f| f.path == path) else {
            return;
        };
        let Some(k) = self.shown.iter().position(|&s| s == i) else {
            return;
        };
        if let Some(at) = self.items.iter().position(|x| *x == Item::File(k)) {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: at,
                offset_in_item: px(0.),
            });
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make(
        client: Client,
        store: Option<Store>,
        host: String,
        task_id: String,
        on_show_code: crate::code::OnAction,
        bare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = format!("{host}:{task_id}");
        let diff = Held::new(
            &client,
            &host,
            "git.taskDiff",
            json!({ "id": task_id }),
            if bare {
                huntaway_client::query::QueryOptions::default()
            } else {
                polled(4)
            },
            cx,
        );
        let tree = cx.new(|cx| FileTree::new(window, cx));
        let leave = cx.subscribe_in(
            &tree,
            window,
            |this, _, _: &crate::code::file_tree::Leave, window, cx| {
                window.focus(&this.focus, cx);
            },
        );
        let asked = if bare {
            None
        } else {
            ASKED.with(|a| a.borrow_mut().take())
        };
        if let Some(file) = asked.as_ref().and_then(|a| a.file.clone()) {
            set_changes_place(&key, cx, |p| p.at = Some(file));
        }
        let split = asked.as_ref().and_then(|a| a.split).unwrap_or_else(|| {
            store
                .as_ref()
                .and_then(|s| s.raw(LAYOUT_KEY))
                .is_some_and(|v| v == "split")
        });
        // Another tab's comments: read again as the page's storage changes.
        let watch = store.as_ref().map(|s| {
            let changes = s.changes.clone();
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut c = changes.changes();
                while c.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
        });
        let focus = cx.focus_handle();
        let mut view = Self {
            client,
            store,
            host,
            task_id,
            key,
            facts: TaskFacts::default(),
            focus,
            root: Measured::default(),
            tree,
            tree_shown: true,
            diff,
            parsed: None,
            split,
            folded: HashMap::new(),
            sel: None,
            dragging: false,
            hovered: None,
            review: Review::default(),
            review_seen: None,
            drafts: HashMap::new(),
            focus_draft: None,
            review_open: false,
            sending: false,
            flash: None,
            flash_timer: None,
            jump: None,
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            items: Rc::new(Vec::new()),
            text: None,
            area: None,
            shown: Vec::new(),
            under_rows: HashMap::new(),
            pane: Measured::default(),
            runs: HashMap::new(),
            highlighting: Vec::new(),
            scroll_x: 0.,
            confirm: None,
            on_show_code,
            asked,
            bare,
            _subs: vec![leave],
            _watch: watch,
        };
        view.load_review();
        // As the Code tab does, keys go to the view as it opens.
        if !bare {
            window.focus(&view.focus, cx);
        }
        view
    }

    pub fn set_facts(&mut self, facts: TaskFacts) {
        self.facts = facts;
    }

    // The review, kept in the page's storage.

    fn load_review(&mut self) {
        let Some(store) = &self.store else { return };
        let version = store.changes.version();
        if self.review_seen == Some(version) {
            return;
        }
        self.review_seen = Some(version);
        self.review = store
            .raw(&review_key(&self.host, &self.task_id))
            .and_then(|t| huntaway_protocol::json_text::from_str(&t).ok())
            .unwrap_or_default();
    }

    fn edit_review(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Review)) {
        f(&mut self.review);
        if let Some(store) = &self.store {
            let key = review_key(&self.host, &self.task_id);
            if self.review.is_empty() {
                store.set_raw(&key, None);
            } else {
                store.set_raw(&key, serde_json::to_string(&self.review).ok().as_deref());
            }
            self.review_seen = Some(store.changes.version());
        }
        cx.notify();
    }

    fn set_flash(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.flash = Some(text.into());
        self.flash_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |v, cx| {
                v.flash = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // Where the tab is.

    fn at(&self, cx: &App) -> Option<String> {
        changes_place(&self.key, cx).at
    }

    fn pick_file(&mut self, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let picked = path.is_some();
        set_changes_place(&self.key, cx, |p| p.at = path);
        window.focus(&self.focus, cx);
        if picked {
            self.tree_shown = false;
        }
        self.list.scroll_to(gpui::ListOffset::default());
        self.scroll_x = 0.;
        cx.notify();
    }

    fn toggle_layout(&mut self, cx: &mut Context<Self>) {
        self.split = !self.split;
        if let Some(s) = &self.store {
            s.set_raw(
                LAYOUT_KEY,
                Some(if self.split { "split" } else { "unified" }),
            );
        }
        self.scroll_x = 0.;
        cx.notify();
    }

    /// Opens a file in the Code tab, at `line`.
    fn open_path(
        &mut self,
        path: &str,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = Place {
            path: path.to_string(),
            line,
        };
        set_code_state(&self.key, cx, |s| go_to(s, place));
        let f = self.on_show_code.clone();
        cx.defer_in(window, move |_, window, cx| f(window, cx));
    }

    fn open_in_code(&mut self, f: &FileDiff, window: &mut Window, cx: &mut Context<Self>) {
        let line = first_change(f);
        self.open_path(&f.path.clone(), line, window, cx);
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if self.bare
            || !self.focus.is_focused(window)
            || m.control
            || m.platform
            || m.alt
            || self.confirm.is_some()
        {
            return;
        }
        let at = self.at(cx);
        let key = e
            .keystroke
            .key_char
            .clone()
            .unwrap_or_else(|| e.keystroke.key.clone());
        let order = self
            .parsed
            .as_ref()
            .map(|p| p.order.clone())
            .unwrap_or_default();
        let step = |by: isize| -> Option<String> {
            if order.is_empty() {
                return None;
            }
            let i = at.as_ref().and_then(|a| order.iter().position(|p| p == a));
            let n = order.len() as isize;
            let next = match i {
                None if by > 0 => 0,
                None => n - 1,
                Some(i) => (i as isize + by).clamp(0, n - 1),
            };
            order.get(next as usize).cloned()
        };
        match key.as_str() {
            "t" => {
                self.tree_shown = true;
                let tree = self.tree.clone();
                cx.defer_in(window, move |_, window, cx| {
                    tree.update(cx, |t, cx| t.find(window, cx))
                });
            }
            "j" => {
                if let Some(p) = step(1) {
                    self.pick_file(Some(p), window, cx)
                }
            }
            "k" => {
                if let Some(p) = step(-1) {
                    self.pick_file(Some(p), window, cx)
                }
            }
            "|" => self.toggle_layout(cx),
            "n" => {
                if let Some(s) = self.sel {
                    self.comment_on(s.file, s.anchor, s.cursor, cx)
                } else {
                    self.set_flash(
                        "Pick lines by their numbers first (drag or shift-click for more), or use a line's comment button",
                        cx,
                    )
                }
            }
            "escape" if at.is_some() => self.pick_file(None, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn discard_review(&mut self, cx: &mut Context<Self>) {
        let one = self.review.comments.len() + self.review.drafts.len() == 1;
        let this = cx.entity().downgrade();
        let close = this.clone();
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Discard the comments",
                vec![
                    format!(
                        "Throw away {} been sent?",
                        if one {
                            "the comment for the agent, which hasn't"
                        } else {
                            "all the comments for the agent that haven't"
                        }
                    )
                    .into(),
                ],
                "Discard",
                move |_, cx| {
                    this.update(cx, |v, cx| v.edit_review(cx, |r| *r = Review::default()))
                        .ok();
                    gpui::Task::ready(Ok(()))
                },
                move |window, cx| {
                    close
                        .update(cx, |v, cx| {
                            v.confirm = None;
                            window.focus(&v.focus, cx);
                            cx.notify();
                        })
                        .ok();
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    /// Keeps a text area for each draft being written, and focuses the one just opened.
    fn sync_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: HashSet<String> = self.review.drafts.iter().map(|d| d.id.clone()).collect();
        self.drafts.retain(|id, _| ids.contains(id));
        for d in self.review.drafts.clone() {
            if self.drafts.contains_key(&d.id) {
                continue;
            }
            let input = cx.new(|cx| {
                TextArea::new(window, cx)
                    .with_text(&d.note)
                    .with_placeholder("What should the agent know or change here?")
                    .with_keys(Keys {
                        enter: huntaway_editor::EnterKey::Emit,
                        escape: huntaway_editor::EnterKey::Emit,
                        ..Keys::area()
                    })
                    .with_style(InputStyle {
                        font_size: px(12.5),
                        line_height: px(18.),
                        padding: gpui::Edges {
                            top: px(6.),
                            right: px(8.),
                            bottom: px(6.),
                            left: px(8.),
                        },
                        background: Some(theme::bg().into()),
                        border: Some(theme::line_strong().into()),
                        radius: px(4.),
                        ring: None,
                        min_lines: 3,
                        ..InputStyle::textarea()
                    })
            });
            let id = d.id.clone();
            let sub = cx.subscribe_in(
                &input,
                window,
                move |this, input, e: &InputEvent, window, cx| {
                    match e {
                        InputEvent::Changed => {
                            let note = input.read(cx).text();
                            let id = id.clone();
                            this.edit_review(cx, |r| r.set_draft_note(&id, &note));
                        }
                        InputEvent::Submit(_) => this.save_draft(&id.clone(), window, cx),
                        InputEvent::Escape => {
                            let d = this.review.drafts.iter().find(|d| d.id == id).cloned();
                            // An empty one goes; one with a note stays, for later.
                            if let Some(d) = d
                                && d.note.trim().is_empty()
                                && d.of.is_none()
                            {
                                this.edit_review(cx, |r| r.drop_draft(&d.id));
                            }
                            window.focus(&this.focus, cx);
                        }
                        _ => {}
                    }
                },
            );
            self._subs.push(sub);
            self.drafts.insert(d.id.clone(), input);
        }
        if let Some(id) = self.focus_draft.take() {
            match self.drafts.get(&id) {
                // In the frame that first shows it, as React's `autoFocus` has it: the mirror's field has the
                // keyboard as the draft is found.
                Some(input) => input.update(cx, |i, cx| i.focus(window, cx)),
                None => self.focus_draft = Some(id),
            }
        }
    }

    fn save_draft(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut saved = false;
        self.edit_review(cx, |r| saved = r.save_draft(id));
        if saved {
            window.focus(&self.focus, cx);
        }
    }

    fn source(&self) -> CommentSource {
        let base = self
            .parsed
            .as_ref()
            .and_then(|p| p.diff.base.clone().flatten());
        branch_source(base.as_deref())
    }

    /// Sends the comments to the agent as one message (`sendComments`).
    fn send_review(&mut self, cx: &mut Context<Self>) {
        let comments = self.review.comments.clone();
        if comments.is_empty() || self.sending {
            return;
        }
        self.sending = true;
        let text = comments::review_message(&comments);
        let (client, host, id) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.send", json!({ "id": id, "text": text }))
                .await;
            let ids: Vec<String> = comments.iter().map(|c| c.id.clone()).collect();
            // Sent, so no longer the review's, whether or not the changes still show: the composer would send them again.
            if r.is_ok() {
                crate::composer::edit_review(&review_key(&host, &id), |r| r.remove_comments(&ids));
            }
            this.update(cx, |v, cx| {
                v.sending = false;
                match r {
                    Ok(_) => {
                        v.edit_review(cx, |r| r.remove_comments(&ids));
                        v.review_open = false;
                    }
                    Err(e) => {
                        let why = crate::task::model::error_text(&e).unwrap_or_default();
                        v.set_flash(format!("Couldn't send the comments: {why}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The parsed diff, the same while the diff is.
    fn parsed(&mut self) -> Option<Rc<Parsed>> {
        let diff = self.diff.value()?;
        if let Some(p) = &self.parsed
            && Rc::ptr_eq(&p.diff, &diff)
        {
            return Some(p.clone());
        }
        let p = Rc::new(Parsed::new(diff));
        self.parsed = Some(p.clone());
        self.runs.clear();
        self.highlighting.clear();
        self.sel = None;
        Some(p)
    }
}

impl Focusable for ChangesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `+a −d`.
fn counts(adds: u32, dels: u32) -> impl IntoElement {
    div()
        .flex()
        .gap(px(6.6))
        .child(
            div()
                .text_color(tw::emerald_400())
                .child(huntaway_a11y::text(format!("+{adds}"))),
        )
        .child(
            div()
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(format!("−{dels}"))),
        )
}

impl Render for ChangesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.bare {
            return self.render_bare(window, cx);
        }
        self.load_review();
        self.sync_drafts(window, cx);
        let place = changes_place(&self.key, cx);
        let loaded = self.diff.loaded();
        let parsed = self.parsed();
        let narrow = self
            .root
            .get()
            .is_some_and(|b| f32::from(b.size.width) < NARROW);
        let this = cx.entity().downgrade();

        let file_ix = place.at.as_ref().and_then(|a| {
            parsed
                .as_ref()
                .and_then(|p| p.files.iter().position(|f| f.path == *a))
        });
        let unread_at = place
            .at
            .clone()
            .filter(|a| file_ix.is_none() && parsed.as_ref().is_some_and(|p| p.unread.contains(a)));
        let picked_path = file_ix
            .and_then(|i| parsed.as_ref().map(|p| p.files[i].path.clone()))
            .or(unread_at.clone());

        // The tree.
        let tree_view: AnyElement = match (&parsed, &loaded) {
            (Some(p), _) if p.diff.available => {
                // Every folder open, but those closed.
                let open: BTreeSet<String> = p
                    .listing
                    .files
                    .iter()
                    .flat_map(|f| ancestors(f))
                    .filter(|f| !place.closed.contains(f))
                    .collect();
                let w = this.clone();
                let w2 = this.clone();
                let key = self.key.clone();
                self.tree.update(cx, |tree, _| {
                    tree.set_props(Props {
                        listing: p.listing.clone(),
                        changed: p.changed.clone(),
                        open: Rc::new(open),
                        at: place.at.clone(),
                        show_ignored: false,
                        on_ignored: None,
                        empty: "No changes yet.",
                        on_open: Rc::new(move |path, window, cx| {
                            let path = path.to_string();
                            w.update(cx, |v, cx| v.pick_file(Some(path), window, cx))
                                .ok();
                        }),
                        on_toggle: Rc::new(move |f, _, cx| {
                            let f = f.to_string();
                            set_changes_place(&key, cx, |p| {
                                if !p.closed.remove(&f) {
                                    p.closed.insert(f);
                                }
                            });
                            w2.update(cx, |_, cx| cx.notify()).ok();
                        }),
                    })
                });
                self.tree.clone().into_any_element()
            }
            (Some(p), _) => div()
                .p(px(12.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "No changes to show: {}.",
                    p.diff.reason.as_deref().unwrap_or("not a git repository")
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

        // The bar over the diff.
        let file = file_ix.and_then(|i| parsed.as_ref().map(|p| p.files[i].clone()));
        let bar = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(8.))
            .when(narrow, |d| {
                let w = this.clone();
                d.child(
                    IconButton::new("files", Icon::FolderTree, 14.)
                        .title("Files")
                        .on_click(move |_, window, cx| {
                            w.update(cx, |v, cx| {
                                v.tree_shown = true;
                                window.focus(&v.focus, cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                )
            })
            .map(|d| match &picked_path {
                Some(path) => {
                    let (w, w2) = (this.clone(), this.clone());
                    let copy = path.clone();
                    let open_file = file.clone();
                    let open_path = path.clone();
                    d.child(
                        div()
                            .id("all-changes")
                            .flex_none()
                            .text_px(12.)
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()).underline())
                            .tooltip(huntaway_widgets::tooltip::text("All the changes (Esc)"))
                            .on_click(move |_, window, cx| {
                                w.update(cx, |v, cx| v.pick_file(None, window, cx)).ok();
                            })
                            .child(huntaway_a11y::text("All changes")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(4.))
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("/")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .mono()
                            .text_px(12.)
                            .text_color(theme::fg())
                            .child(path.clone())
                            .a11y(
                                huntaway_a11y::text_node(path.clone())
                                    .title(path.clone())
                                    .attr("data-testid", "changes-path"),
                            ),
                    )
                    .when_some(file.as_ref(), |d, f| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(4.))
                                .mono()
                                .text_px(11.)
                                .child(counts(f.adds, f.dels)),
                        )
                    })
                    .child(
                        IconButton::new("copy-path", Icon::Copy, 13.)
                            .title("Copy the path")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                    .when(
                        file.as_ref().is_none_or(|f| f.new_path.is_some()),
                        |d| {
                            d.child(
                                IconButton::new("open-code", Icon::FileCode, 14.)
                                    .title("Open in the Code tab")
                                    .on_click(move |_, window, cx| {
                                        w2.update(cx, |v, cx| match &open_file {
                                            Some(f) => v.open_in_code(f, window, cx),
                                            None => v.open_path(&open_path, None, window, cx),
                                        })
                                        .ok();
                                    }),
                            )
                        },
                    )
                }
                None => d.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(match &parsed {
                            Some(p) if p.diff.available => {
                                let n = p.listing.files.len();
                                format!(
                                    "{n}{} file{} changed{}",
                                    if p.cut { "+" } else { "" },
                                    if n == 1 { "" } else { "s" },
                                    p.diff
                                        .base
                                        .clone()
                                        .flatten()
                                        .map(|b| format!(" against {b}"))
                                        .unwrap_or_default()
                                )
                            }
                            _ => "Changes".to_string(),
                        })),
                ),
            })
            .child(self.layout_toggle(cx));

        // The diff.
        let diff_view = self.diff_pane(parsed.as_ref(), file_ix, unread_at.as_deref(), window, cx);
        self.apply_asked(cx);

        let tree_shown = self.tree_shown;
        let review = self.review_bar(window, cx);
        div()
            .id("changes-view")
            .key_context("ChangesView")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(self.root.measure())
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, _| v.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, _| v.dragging = false),
            )
            .child(
                div()
                    .flex()
                    .min_h_0()
                    .flex_1()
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
                                .when(parsed.as_ref().is_some_and(|p| p.cut), |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .border_b_1()
                                            .border_color(theme::line())
                                            .px(px(12.))
                                            .py(px(6.))
                                            .text_px(11.5)
                                            .text_color(tw::amber_300())
                                            .child(huntaway_a11y::text("The diff is too big to read whole: the files after its first 2 MB aren't listed.")),
                                    )
                                })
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
                                .child(bar)
                                .child(diff_view),
                        )
                    }),
            )
            .children(review)
            .when_some(self.flash.clone(), |d, f| {
                d.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(theme::line())
                        .px(px(12.))
                        .py(px(4.))
                        .text_px(11.5)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(f)),
                )
            })
            .children(self.confirm.clone())
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("data-testid", "changes-view"),
            )
            .into_any_element()
    }
}

impl ChangesView {
    /// The bare view: the diff, "Loading the diff…" until it has come, or why it couldn't be read (`useDiffs` makes a
    /// failed read an unavailable diff), in the compare view's `p-2`.
    fn render_bare(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let loaded = self.diff.loaded();
        let parsed = self.parsed();
        let body = match (&parsed, loaded) {
            (Some(_), _) => self.diff_pane(parsed.as_ref(), None, None, window, cx),
            (None, Loaded::Failed(e)) => div()
                .p(px(8.))
                .child(
                    div()
                        .px(px(6.))
                        .text_px(12.)
                        .line_height(px(18.))
                        .mono()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(format!("Diff unavailable: {e}"))),
                )
                .into_any_element(),
            (None, _) => div()
                .p(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(6.))
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(theme::faint())
                        .child(huntaway_widgets::loading::spinner(12., theme::faint()))
                        .child(huntaway_a11y::text("Loading the diff…")),
                )
                .into_any_element(),
        };
        div()
            .id("compare-diff")
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(theme::bg())
            .child(body)
            .into_any_element()
    }

    /// `LayoutToggle`: unified or split (`|`).
    fn layout_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let split = self.split;
        div()
            .flex()
            .flex_none()
            .gap(px(2.))
            .mono()
            .text_px(11.)
            .line_height(px(16.5))
            .children([("unified", false), ("split", true)].map(|(label, is)| {
                let on = split == is;
                let w = cx.entity().downgrade();
                div()
                    .id(label)
                    .rounded(px(4.))
                    .px(px(4.))
                    .when(on, |d| d.bg(theme::white(0.1)).text_color(theme::fg()))
                    .when(!on, |d| {
                        d.text_color(theme::faint())
                            .hover(|s| s.text_color(theme::muted()))
                    })
                    .tooltip(huntaway_widgets::tooltip::text(
                        "Unified or split diffs (|)",
                    ))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(move |_, _, cx| {
                        if !on {
                            w.update(cx, |v, cx| v.toggle_layout(cx)).ok();
                        }
                    })
                    .child(huntaway_a11y::text(label))
            }))
    }
}
