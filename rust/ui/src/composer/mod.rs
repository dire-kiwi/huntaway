//! The composer (HE-141, G3.4): apps/web/src/components/task/thread/Composer.tsx and its parts in GPUI, the box under a
//! task's thread (and under every other tab) where what's written goes to its agent.
//!
//! - The field: huntaway-editor's text area in the composer's style, with the `@` list of projects and tasks (the
//!   editor's completion hook, [`model::ref_items`]), the `/` menu of skills and the board's commands over it
//!   (SkillMenu.tsx: `tasks.skills`, read once a message starts with `/`), the hint of the command typed, and the
//!   keys a message names listed under it (`RefChips`).
//! - The draft ([`draft::Draft`]): kept per task in the page's storage under the React app's key, shared by every
//!   composer of the task, with the files attached (picked, pasted or dropped; uploaded at once with
//!   `attachments.upload`).
//! - What's in flight: the messages steering the running agent, the queued one (with "Unqueue and edit",
//!   `tasks.dropQueued`), and Send (`tasks.send`), Queue (`queue: true`, Alt+Enter) and Stop (`tasks.stop`).
//! - The row under the field: the permission mode and its menu (ModeSelect.tsx, Shift+Tab cycles it), the model and
//!   effort (ModelEffort.tsx), the session, dictation (Dictation.tsx: the host's `speech.*`, the microphone through the
//!   platform's recorder, [`set_recorder`]) and the Attach button (the platform's picker, [`set_file_picker`]).
//!
//! The platform hands in what GPUI doesn't give: the page's storage ([`set_store`]), a file picker, the files pasted or
//! dropped ([`take_files`], [`drag_over`]) and the microphone. rust/web gives the browser's.
//!
//! `/rewind` (and picking it from the `/` menu) opens the task's rewinding (G3.5, [`crate::review::rewind`]), which the
//! composer draws, with the note over the box while the agent's next run takes its conversation back; a rewind that
//! took the conversation back puts the message rewound to in front of the draft ([`rewound`]).
//!
//! Not here (other tasks'): the Changes tab's line comments that go with a
//! message (G4.1), a Codex or ACP config's own models (`configs.models`; Claude's aliases are offered), Settings →
//! Voice from the microphone's "Set up dictation" (its title says where), and downloading a file attached.

pub mod draft;
pub mod model;
pub(crate) mod parts;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use base64::Engine as _;
use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    KeyDownEvent, KeyUpEvent, ParentElement, Pixels, Point, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::storage::Store;
use huntaway_editor::completion::{CompletionItem, Completions, ref_pick, ref_typed};
use huntaway_editor::{InputEvent, InputStyle, Keys, Selection, Submit, TextArea, TextInput};
use huntaway_protocol::domain::{PermissionMode, Task};
use huntaway_widgets::popover::Measured;
use huntaway_widgets::status::icon_path;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};
use web_time::Instant;

use crate::changes::comments::{Comment, Review, review_key};
use crate::new_task::PickedFile;
use crate::task::model::{error_text, widget_status};
use draft::{Draft, draft_of};
use model::{RefItem, SkillAsk, SkillItem};

// ---- what the platform gives -----------------------------------------------------------------------------------------

/// What's called back with the files picked.
pub type Picked = Box<dyn FnOnce(Vec<PickedFile>)>;
type Picker = Rc<dyn Fn(Picked)>;

/// A recording going (speech/recorder.ts's `Recording`).
pub trait Recording {
    /// How loud it is now, from 0 to 1.
    fn level(&self) -> f32;
    /// Stops, and gives what was recorded as 16 kHz mono 16-bit little-endian PCM.
    fn finish(self: Box<Self>) -> LocalBoxFuture<'static, Result<Vec<u8>, String>>;
    /// Stops and keeps nothing.
    fn cancel(self: Box<Self>);
}

pub(crate) type StartRecording =
    Rc<dyn Fn() -> LocalBoxFuture<'static, Result<Box<dyn Recording>, String>>>;

/// The platform's microphone: why it can't record (None when it can), and how to start.
struct Recorder {
    cannot: Option<String>,
    start: StartRecording,
}

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
    static TOUCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The composers drawn, for the files pasted or dropped.
    static COMPOSERS: RefCell<Vec<WeakEntity<Composer>>> = const { RefCell::new(Vec::new()) };
}

/// The page's storage, where drafts are kept (the browser's `localStorage` on the web); without one, memory.
pub fn set_store(store: Store) {
    STORE.with(|s| *s.borrow_mut() = Some(store));
}

fn store() -> Store {
    STORE.with(|s| s.borrow_mut().get_or_insert_with(Store::memory).clone())
}

/// How the platform lets the user pick files: opens its picker, and calls back with what's picked.
pub fn set_file_picker(pick: impl Fn(Picked) + 'static) {
    PICKER.with(|p| *p.borrow_mut() = Some(Rc::new(pick)));
}

/// The platform's microphone: `cannot` says why it can't record (no microphone API outside a secure context), else
/// `start` asks for it and starts recording.
pub fn set_recorder(
    cannot: Option<String>,
    start: impl Fn() -> LocalBoxFuture<'static, Result<Box<dyn Recording>, String>> + 'static,
) {
    RECORDER.with(|r| {
        *r.borrow_mut() = Some(Recorder {
            cannot,
            start: Rc::new(start),
        })
    });
}

/// Whether the screen is a touch screen (`pointer: coarse`): Enter starts a new line, and the button sends.
pub fn set_touch(touch: bool) {
    TOUCH.with(|t| t.set(touch));
    huntaway_widgets::set_touch(touch);
}

fn touch() -> bool {
    TOUCH.with(std::cell::Cell::get)
}

fn cannot_record() -> Option<String> {
    RECORDER.with(|r| match &*r.borrow() {
        Some(r) => r.cannot.clone(),
        None => Some("Dictation isn't in this app yet".into()),
    })
}

/// How to start recording, or why this page can't ([`crate::dictation`]'s).
pub(crate) fn recorder() -> Result<StartRecording, String> {
    match cannot_record() {
        Some(why) => Err(why),
        None => RECORDER
            .with(|r| r.borrow().as_ref().map(|r| r.start.clone()))
            .ok_or_else(String::new),
    }
}

fn composers(cx: &App) -> Vec<Entity<Composer>> {
    COMPOSERS
        .with(|c| {
            let mut c = c.borrow_mut();
            c.retain(|w| w.upgrade().is_some());
            c.iter().filter_map(WeakEntity::upgrade).collect::<Vec<_>>()
        })
        .into_iter()
        .filter(|e| e.read(cx).bounds.get().is_some())
        .collect()
}

/// Files pasted (`at` None: to the composer whose field has the keyboard) or dropped at `at` (on the composer there).
/// False when no composer took them.
pub fn take_files(files: Vec<PickedFile>, at: Option<Point<Pixels>>, cx: &mut App) -> bool {
    let Some(window) = cx.windows().first().copied() else {
        return false;
    };
    let mut files = Some(files);
    window
        .update(cx, |_, window, cx| {
            let target = composers(cx).into_iter().find(|c| {
                let c = c.read(cx);
                match at {
                    Some(p) => c.bounds.get().is_some_and(|b| b.contains(&p)),
                    None => c.input.read(cx).is_focused(window),
                }
            });
            let Some(c) = target else { return false };
            c.update(cx, |c, cx| {
                c.dragging = false;
                c.attach(files.take().unwrap_or_default(), cx);
            });
            true
        })
        .unwrap_or(false)
}

/// Files attached in the first composer drawn (rust/web's `attach=` switch): its draft, to wait on the upload.
pub fn attach_first(files: Vec<PickedFile>, cx: &mut App) -> Option<Entity<Draft>> {
    let c = composers(cx).into_iter().next()?;
    c.update(cx, |c, cx| c.attach(files, cx));
    Some(c.read(cx).draft.clone())
}

/// Files dragged over the page at `at` (None: the drag left it or ended): the composer under it shows it takes them.
pub fn drag_over(at: Option<Point<Pixels>>, cx: &mut App) {
    for c in composers(cx) {
        let over = at.is_some_and(|p| c.read(cx).bounds.get().is_some_and(|b| b.contains(&p)));
        if c.read(cx).dragging != over {
            c.update(cx, |c, cx| {
                c.dragging = over;
                cx.notify();
            });
        }
    }
}

// ---- the view --------------------------------------------------------------------------------------------------------

/// The composer of `task` on `host`; `placeholder` is the field's own for a kind of thread (the assistant's…).
pub fn composer_view(
    client: &Client,
    host: &str,
    task: &Task,
    placeholder: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = cx.new(|cx| Composer::new(client.clone(), host, task, placeholder, window, cx));
    COMPOSERS.with(|c| c.borrow_mut().push(view.downgrade()));
    view.into()
}

/// After a rewind that took the conversation back (`rewound`): the message rewound to goes into the task's draft, ahead
/// of what's there, to edit and send again. Not the board's own messages (a review's issues, say).
pub fn rewound(
    host: &str,
    task_id: &str,
    r: &huntaway_protocol::rpc::checkpoints::RewindResult,
    conversation: bool,
    cx: &mut App,
) {
    let text = r.message.text.as_deref().map(str::trim).unwrap_or("");
    if !conversation || r.message.auto || text.is_empty() {
        return;
    }
    let (text, files) = model::split_attachments(text);
    let draft = draft_of(host, task_id, &store(), cx);
    draft.update(cx, |d, cx| d.put_in_front(&text, files, cx));
}

/// Dictation's phase.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Idle,
    Starting,
    Recording,
    Transcribing,
}

/// The `/` menu's state.
#[derive(Default)]
struct Skills {
    /// `tasks.skills` for the task's config, once a message has started with `/`: the key it was asked for.
    query: Option<(String, Query)>,
    selected: usize,
    dismissed: bool,
    /// What the menu was last asked, so a new query starts at the top.
    asked: Option<SkillAsk>,
    scroll: ScrollHandle,
}

pub struct Composer {
    client: Client,
    host: String,
    task_id: String,
    /// The task as given, for one the board hasn't got (a routine's thread).
    given: Task,
    own_placeholder: Option<&'static str>,
    draft: Entity<Draft>,
    input: Entity<TextInput>,
    /// The board as last seen, for the `@` list.
    board: Rc<RefCell<Board>>,
    skills: Skills,
    mode_open: bool,
    mode_button: Measured,
    /// The box (whose border shows when anything in it has the keyboard, `focus-within`) and the mode's button.
    box_focus: gpui::FocusHandle,
    pub(crate) mode_focus: gpui::FocusHandle,
    /// The model typed in "Specific model…", while it is.
    custom_model: Option<Entity<TextInput>>,
    /// Why a stop failed, or a change of the mode (shown over the box); of the model or effort (in the row).
    err: Option<String>,
    mode_err: Option<String>,
    change_err: Option<String>,
    /// Set by Escape, so the next Shift+Tab leaves the field rather than cycling the permission mode.
    tab_leaves: bool,
    speech: Option<Query>,
    phase: Phase,
    recording: Option<Box<dyn Recording>>,
    started_at: Option<Instant>,
    level: f32,
    pressed_at: Option<Instant>,
    dictation_err: Option<String>,
    pub(crate) dragging: bool,
    pub(crate) bounds: Measured,
    /// The field's text as the draft last had it.
    synced: String,
    shown_placeholder: String,
    pub(crate) me: WeakEntity<Composer>,
    /// The task's rewinding (`/rewind`, a thread's marks), drawn here.
    rewind: Entity<crate::review::rewind::RewindFlow>,
    _subs: Vec<Subscription>,
    _tasks: Vec<gpui::Task<()>>,
}

impl Composer {
    fn new(
        client: Client,
        host: &str,
        task: &Task,
        placeholder: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = draft_of(host, &task.id, &store(), cx);
        let board = Rc::new(RefCell::new(client.board().get()));
        let text = draft.read(cx).text.clone();
        let source = {
            let board = board.clone();
            let (host, profile) = (host.to_string(), task.profile_id.clone());
            Box::new(move |text: &str, caret: usize| {
                ref_completions(&board.borrow(), &host, &profile, text, caret)
            })
        };
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_style(InputStyle::composer())
                .with_keys(Keys::composer())
                .with_text(&text)
                .with_completions(source)
        });
        let rewind = crate::review::rewind::rewind_of(&client, host, &task.id, cx);
        let subs = vec![
            cx.observe(&rewind, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, Self::on_input),
            cx.observe_in(&draft, window, |this, draft, window, cx| {
                let text = draft.read(cx).text.clone();
                if text != this.synced {
                    this.synced = text.clone();
                    if this.input.read(cx).text() != text {
                        this.input.update(cx, |i, cx| i.set_text(&text, cx));
                    }
                }
                let _ = window;
                cx.notify();
            }),
        ];
        let follow = {
            let changes = client.board().clone();
            let board = board.clone();
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = changes.changes();
                while changes.next().await.is_some() {
                    let Ok(()) = this.update(cx, |c, cx| {
                        *board.borrow_mut() = c.client.board().get();
                        c.follow_speech(cx);
                        cx.notify();
                    }) else {
                        return;
                    };
                }
            })
        };
        // The comments on the diff, which the Changes tab keeps in the page's storage: read again as it changes.
        let watch_store = {
            let changes = store().changes.clone();
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = changes.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
        };
        let mut this = Self {
            client,
            host: host.into(),
            task_id: task.id.clone(),
            given: task.clone(),
            own_placeholder: placeholder,
            draft,
            input,
            board,
            skills: Skills::default(),
            mode_open: false,
            mode_button: Measured::default(),
            box_focus: cx.focus_handle(),
            mode_focus: cx.focus_handle(),
            custom_model: None,
            err: None,
            mode_err: None,
            change_err: None,
            tab_leaves: false,
            speech: None,
            phase: Phase::Idle,
            recording: None,
            started_at: None,
            level: 0.,
            pressed_at: None,
            dictation_err: None,
            dragging: false,
            bounds: Measured::default(),
            synced: text,
            shown_placeholder: String::new(),
            me: cx.entity().downgrade(),
            rewind,
            _subs: subs,
            _tasks: vec![follow, watch_store],
        };
        this.follow_speech(cx);
        this.fetch_images(cx);
        this
    }

    /// The task as the board has it now, else as it was given.
    fn task(&self) -> Task {
        self.board
            .borrow()
            .tasks
            .get(&self.task_id)
            .filter(|t| *t.host_id == *self.host)
            .map(|t| (*t.item).clone())
            .unwrap_or_else(|| self.given.clone())
    }

    /// `speech.status` of the page's own host, which transcribes: asked once its id is known.
    fn follow_speech(&mut self, cx: &mut Context<Self>) {
        if self.speech.is_some() {
            return;
        }
        let Some(local) = self.board.borrow().local_host_id.clone() else {
            return;
        };
        let q = self.client.query(
            &local,
            "speech.status",
            Value::Null,
            QueryOptions::default(),
        );
        let changes = q.state.clone();
        self._tasks.push(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = changes.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        self.speech = Some(q);
    }

    fn speech_status(&self) -> Option<Value> {
        match self.speech.as_ref().map(|q| q.state.get()) {
            Some(QueryState {
                value: Some(Ok(v)), ..
            }) => Some(v),
            _ => None,
        }
    }

    /// Pictures in the draft this page hasn't got (a draft from an earlier visit).
    fn fetch_images(&mut self, cx: &mut Context<Self>) {
        let files = self.draft.read(cx).files.clone();
        for f in files.iter().filter(|f| model::is_image(&f.name)) {
            let this = cx.entity().downgrade();
            draft::fetch_image(&self.client, &self.host, f, cx, move |cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }
    }

    fn text(&self, cx: &App) -> String {
        self.draft.read(cx).text.clone()
    }

    fn on_input(
        &mut self,
        input: &Entity<TextInput>,
        e: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            InputEvent::Changed => {
                let text = input.read(cx).text();
                self.synced = text.clone();
                self.draft.update(cx, |d, cx| d.set_text(&text, cx));
                self.refresh_skills(cx);
            }
            InputEvent::Submit(key) => {
                let touch = touch();
                let task = self.task();
                match key {
                    Submit::Enter if !touch => self.send(false, window, cx),
                    Submit::SecondaryEnter => self.send(false, window, cx),
                    // Alt+Enter queues it for after the agent's turn (HE-113).
                    Submit::AltEnter if !touch => {
                        self.send(model::working(&task) && task.steerable, window, cx)
                    }
                    // On a touch screen's keyboard Enter starts a new line.
                    _ => input.update(cx, |i, cx| {
                        let r = i.selection().range();
                        i.replace(r.clone(), "\n", cx);
                        i.select(Selection::caret(r.start + 1), cx);
                    }),
                }
            }
            InputEvent::Focused | InputEvent::Blurred | InputEvent::SelectionChanged => cx.notify(),
            InputEvent::Escape => {}
        }
    }

    /// What the `/` menu is asked now, read again as the text changes; the skills are asked of the host the first
    /// time a message starts with `/` (for the task's config).
    fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let data = self.skills_data();
        let agent = data
            .as_ref()
            .and_then(|d| d["agent"].as_str().map(str::to_owned));
        let ask = model::skill_ask(&text, agent.as_deref());
        if ask != self.skills.asked {
            self.skills.selected = 0;
            if ask.is_none() {
                self.skills.dismissed = false;
            }
            self.skills.asked = ask.clone();
        }
        let task = self.task();
        let key = format!(
            "{}/{}/{}",
            self.host,
            self.task_id,
            task.claude_config_id.as_deref().unwrap_or("")
        );
        if ask.is_some() && self.skills.query.as_ref().is_none_or(|(k, _)| *k != key) {
            let q = self.client.query(
                &self.host,
                "tasks.skills",
                json!({ "id": self.task_id }),
                QueryOptions::default(),
            );
            let changes = q.state.clone();
            self._tasks.push(cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = changes.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
            self.skills.query = Some((key, q));
        }
        cx.notify();
    }

    fn skills_data(&self) -> Option<Value> {
        match self.skills.query.as_ref().map(|(_, q)| q.state.get()) {
            Some(QueryState {
                value: Some(Ok(v)), ..
            }) => Some(v),
            _ => None,
        }
    }

    fn skills_failed(&self) -> bool {
        matches!(
            self.skills.query.as_ref().map(|(_, q)| q.state.get()),
            Some(QueryState {
                value: Some(Err(_)),
                ..
            })
        )
    }

    /// The menu as it shows now: its items, whether it's open, and whether the list is still loading.
    fn skill_menu(&self, task: &Task, text: &str) -> (Vec<SkillItem>, Vec<SkillItem>, bool, bool) {
        let data = self.skills_data();
        let all = model::skill_items(task, data.as_ref());
        let agent = data.as_ref().and_then(|d| d["agent"].as_str());
        let ask = model::skill_ask(text, agent);
        let items = ask
            .as_ref()
            .map(|a| model::skill_matches(task, data.as_ref(), &all, a))
            .unwrap_or_default();
        let waiting = ask.is_some() && data.is_none() && !self.skills_failed();
        let open = ask.is_some() && !self.skills.dismissed && (!items.is_empty() || waiting);
        (all, items, open, waiting)
    }

    /// `/rewind`: the message goes, and the list of messages to go back to before opens.
    fn run_rewind(&mut self, cx: &mut Context<Self>) {
        self.draft.update(cx, |d, cx| d.set_text("", cx));
        self.rewind.update(cx, |f, cx| f.open_picker(cx));
    }

    fn pick_skill(&mut self, item: &SkillItem, window: &mut Window, cx: &mut Context<Self>) {
        if item.runs() {
            self.run_rewind(cx);
            return;
        }
        let text = model::skill_pick(item);
        self.input.update(cx, |i, cx| i.set_text(&text, cx));
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Up, Down, Enter, Tab and Escape while the `/` menu is open: true when the key was the menu's.
    fn skill_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let task = self.task();
        let text = self.text(cx);
        let (_, items, open, _) = self.skill_menu(&task, &text);
        if !open {
            return false;
        }
        if key == "escape" {
            self.skills.dismissed = true;
            cx.notify();
            return true;
        }
        let take = key == "enter" || key == "tab";
        if items.is_empty() {
            // Still loading: waits for the list rather than sending a half-typed command.
            return take;
        }
        let sel = self.skills.selected.min(items.len() - 1);
        match key {
            "down" | "up" => {
                let n = items.len();
                self.skills.selected = if key == "down" {
                    (sel + 1) % n
                } else {
                    (sel + n - 1) % n
                };
                self.skills.scroll.scroll_to_item(self.skills.selected);
                cx.notify();
                true
            }
            _ if take => {
                let item = items[sel].clone();
                // Typed out in full, Enter sends it as it is.
                if key == "enter" && model::typed_out(&text, &item) {
                    return false;
                }
                self.pick_skill(&item, window, cx);
                true
            }
            _ => false,
        }
    }

    fn attach(&mut self, files: Vec<PickedFile>, cx: &mut Context<Self>) {
        let now = now_ms();
        let client = self.client.clone();
        self.draft
            .update(cx, |d, cx| d.add(&client, files, now, cx));
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = PICKER.with(|p| p.borrow().clone()) else {
            return;
        };
        let this = cx.entity().downgrade();
        let async_cx = cx.to_async();
        pick(Box::new(move |files| {
            let _ = this.update(&mut async_cx.clone(), |c, cx| c.attach(files, cx));
        }));
    }

    /// Sends what's written (`queue`: after the agent's turn, HE-113).
    fn send(&mut self, queue: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let task = self.task();
        let d = self.draft.read(cx);
        let text = d.text.clone();
        if crate::review::model::is_rewind_command(&text) {
            self.run_rewind(cx);
            return;
        }
        let files = d.files.clone();
        let comments = self.comments();
        let body = model::with_attachments(&model::with_comments(&text, &comments), &files);
        if d.sending > 0 || d.uploading() {
            return;
        }
        if body.is_empty() && (task.session_id.is_some() || task.running) {
            return;
        }
        self.err = None;
        self.mode_err = None;
        let client = self.client.clone();
        // The comments that went with it come off the task's review once it has gone.
        let ids: Vec<String> = comments.iter().map(|c| c.id.clone()).collect();
        let key = review_key(&self.host, &self.task_id);
        let on_sent = move |_: &mut App| {
            if !ids.is_empty() {
                edit_review(&key, |r| r.remove_comments(&ids));
            }
        };
        let out = draft::Outgoing {
            body,
            sent: text,
            files,
            queue,
        };
        self.draft
            .update(cx, |d, cx| d.send(&client, out, on_sent, cx));
    }

    /// The task's comments on its diff (the Changes tab's, kept in the page's storage), which go with the next message.
    fn comments(&self) -> Vec<Comment> {
        store()
            .raw(&review_key(&self.host, &self.task_id))
            .and_then(|t| serde_json::from_str::<Review>(&t).ok())
            .map(|r| r.comments)
            .unwrap_or_default()
    }

    fn remove_comment(&mut self, id: String, cx: &mut Context<Self>) {
        edit_review(&review_key(&self.host, &self.task_id), |r| {
            r.remove_comments(&[id])
        });
        cx.notify();
    }

    fn unqueue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.err = None;
        let client = self.client.clone();
        self.draft.update(cx, |d, cx| d.unqueue(&client, cx));
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.err = None;
        let (client, host, id) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.stop", json!({ "id": id }))
                .await;
            if let Err(e) = r {
                let why = error_text(&e);
                let _ = this.update(cx, |c, cx| {
                    c.err = why.map(|w| format!("Couldn't stop the agent: {w}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `tasks.update` of the task's `patch`; a failure to `slot`'s message.
    fn update_task(&mut self, patch: Value, what: Option<&'static str>, cx: &mut Context<Self>) {
        let (client, host, id) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        if what.is_some() {
            self.change_err = None;
        } else {
            self.mode_err = None;
        }
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.update", json!({ "id": id, "patch": patch }))
                .await;
            let _ = this.update(cx, |c, cx| {
                let e = r.err().and_then(|e| error_text(&e));
                match what {
                    Some(w) => c.change_err = e.map(|e| format!("Couldn't change the {w}: {e}")),
                    None => c.mode_err = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: Option<PermissionMode>, cx: &mut Context<Self>) {
        self.mode_open = false;
        self.update_task(json!({ "permission_mode": mode }), None, cx);
    }

    fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        let task = self.task();
        let mode = model::mode_control(&self.board.borrow(), &self.host, &task).mode;
        self.set_mode(Some(model::next_mode(mode)), cx);
    }

    // Dictation.

    fn start_dictation(&mut self, cx: &mut Context<Self>) {
        let ready = self.speech_status().is_some_and(|s| !s["active"].is_null())
            && cannot_record().is_none();
        if !ready || self.phase != Phase::Idle {
            return;
        }
        let Some(start) = RECORDER.with(|r| r.borrow().as_ref().map(|r| r.start.clone())) else {
            return;
        };
        self.dictation_err = None;
        self.phase = Phase::Starting;
        cx.notify();
        let starting = start();
        cx.spawn(async move |this, cx| {
            let r = starting.await;
            let _ = this.update(cx, |c, cx| {
                match r {
                    Err(e) => {
                        c.phase = Phase::Idle;
                        c.dictation_err = Some(e);
                    }
                    // Cancelled while the browser asked for the microphone.
                    Ok(rec) if c.phase != Phase::Starting => rec.cancel(),
                    Ok(rec) => {
                        c.recording = Some(rec);
                        c.started_at = Some(Instant::now());
                        c.phase = Phase::Recording;
                        c.watch_recording(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The level a few times a second, the clock, and the five-minute limit, while it records.
    fn watch_recording(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(go) = this.update(cx, |c, cx| {
                    if c.phase != Phase::Recording {
                        c.level = 0.;
                        return false;
                    }
                    c.level = c.recording.as_ref().map_or(0., |r| r.level());
                    if c.started_at.is_some_and(|s| {
                        s.elapsed() >= Duration::from_secs(model::SPEECH_MAX_SECONDS)
                    }) {
                        c.finish_dictation(cx);
                    }
                    cx.notify();
                    true
                }) else {
                    return;
                };
                if !go {
                    return;
                }
            }
        }));
    }

    fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        if let Some(r) = self.recording.take() {
            r.cancel();
        }
        cx.notify();
    }

    fn finish_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.recording.take() else {
            return;
        };
        let Some(local) = self.board.borrow().local_host_id.clone() else {
            return;
        };
        self.phase = Phase::Transcribing;
        cx.notify();
        let finished = r.finish();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let r: Result<String, String> = async {
                let pcm = finished.await?;
                // A tap of the button, with nothing said, is nothing to transcribe.
                if (pcm.len() as f64)
                    < model::SPEECH_SAMPLE_RATE as f64 * model::SPEECH_MIN_SECONDS * 2.
                {
                    return Ok(String::new());
                }
                let audio = base64::engine::general_purpose::STANDARD.encode(pcm);
                let v = client
                    .mutate(&local, "speech.transcribe", json!({ "audio": audio }))
                    .await
                    .map_err(|e| error_text(&e).unwrap_or_else(|| "it stopped".into()))?;
                Ok(v["text"].as_str().unwrap_or_default().to_string())
            }
            .await;
            let _ = this.update(cx, |c, cx| {
                c.phase = Phase::Idle;
                match r {
                    Ok(heard) => {
                        c.dictation_err = None;
                        c.input.update(cx, |i, cx| {
                            let text = i.text();
                            let sel = i.selection().range();
                            let (next, caret) =
                                model::insert_dictation(&text, sel.start, sel.end, &heard);
                            if next != text {
                                i.set_text(&next, cx);
                                i.select(Selection::caret(caret), cx);
                            }
                        });
                        if let Some(w) = cx.windows().first().copied() {
                            let input = c.input.clone();
                            let _ = w.update(cx, |_, window, cx| {
                                input.update(cx, |i, cx| i.focus(window, cx))
                            });
                        }
                    }
                    Err(e) => c.dictation_err = Some(format!("Couldn't transcribe it: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+Shift+D (⌘⇧D) in the field starts and finishes dictation, or held, records until it's let go.
    fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let mac = cfg!(target_os = "macos");
        let shortcut = (if mac { m.platform } else { m.control })
            && m.shift
            && !m.alt
            && e.keystroke.key.eq_ignore_ascii_case("d");
        if !shortcut {
            return;
        }
        cx.stop_propagation();
        if e.is_held {
            return;
        }
        match self.phase {
            Phase::Idle => {
                self.pressed_at = Some(Instant::now());
                self.start_dictation(cx);
            }
            Phase::Recording => self.finish_dictation(cx),
            _ => {}
        }
    }

    fn on_key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !e.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        let Some(at) = self.pressed_at.take() else {
            return;
        };
        if at.elapsed() >= Duration::from_millis(300) && self.phase == Phase::Recording {
            self.finish_dictation(cx);
        }
    }
}

/// Changes a task's review in the page's storage (none kept once it's empty).
fn edit_review(key: &str, f: impl FnOnce(&mut Review)) {
    let store = store();
    let mut review: Review = store
        .raw(key)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    f(&mut review);
    if review.is_empty() {
        store.set_raw(key, None);
    } else {
        store.set_raw(key, serde_json::to_string(&review).ok().as_deref());
    }
}

fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The `@` list at the caret: the projects and tasks the task's agent can name.
fn ref_completions(
    board: &Board,
    host: &str,
    profile: &str,
    text: &str,
    caret: usize,
) -> Option<Completions> {
    let (range, query) = ref_typed(text, caret)?;
    let items: Vec<CompletionItem> =
        model::ref_matches(&model::ref_items(board, host, profile), &query)
            .into_iter()
            .map(|i| ref_completion(text, &range, &i))
            .collect();
    (!items.is_empty()).then(|| Completions {
        range,
        items,
        title: None,
        width: px(416.),
        caret: None,
        below_line: true,
        name: Some("Projects and tasks".into()),
        enter_breaks: false,
    })
}

fn ref_completion(text: &str, range: &std::ops::Range<usize>, i: &RefItem) -> CompletionItem {
    let (insert, _) = ref_pick(text, range, &i.value);
    let detail = if i.project {
        "project".to_string()
    } else {
        [
            i.status
                .map(|s| crate::task::model::status_label(s).to_string()),
            i.in_project.as_ref().map(|(_, n)| n.clone()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    };
    let item = CompletionItem::new(i.value.clone(), i.title.clone(), insert).detail(detail);
    match i.status {
        Some(st) => {
            let w = widget_status(st);
            item.icon(icon_path(w, 12), theme::status(w))
        }
        None => item.icon(Icon::FolderGit2.path(), theme::faint()),
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let narrow = huntaway_widgets::narrow(window);
        let touch = touch();
        let d = self.draft.read(cx);
        let text = d.text.clone();
        let (busy, uploading) = (d.sending > 0, d.uploading());
        let unsaved = d.unsaved;
        let has_files = d.has_files();
        let shown_err = self
            .err
            .clone()
            .or_else(|| d.send_err.clone())
            .or_else(|| d.unqueue_err.clone())
            .or_else(|| self.mode_err.clone());
        let comments = self.comments();
        let placeholder = model::placeholder(&task, self.own_placeholder, touch, comments.len());
        if self.shown_placeholder != placeholder {
            self.shown_placeholder = placeholder.clone();
            self.input
                .update(cx, |i, cx| i.set_placeholder(placeholder, cx));
        }
        let focused = self.box_focus.contains_focused(window, cx);
        let working = model::working(&task);
        let can_steer = task.steerable;
        let something = !text.trim().is_empty() || has_files || !comments.is_empty();
        let (all_skills, skill_items, skills_open, skills_loading) = self.skill_menu(&task, &text);
        let hint = (!skills_open)
            .then(|| model::skill_hint(&text, &all_skills).cloned())
            .flatten();
        let mentions = if model::may_mention(&text) {
            model::ref_mentions(
                &text,
                &model::ref_items(&self.board.borrow(), &self.host, &task.profile_id),
            )
        } else {
            vec![]
        };
        let enter = if touch { "" } else { " (Enter)" };
        let round = if narrow { 36. } else { 28. };

        let mut box_ = div()
            .id("composer-box")
            .track_focus(&self.box_focus)
            .rounded(px(16.))
            .border_1()
            .border_color(if self.dragging {
                theme::accent().into()
            } else if focused {
                alpha(theme::accent(), 0.5)
            } else {
                theme::line_strong().into()
            })
            .bg(theme::panel_2())
            .when(self.dragging, |d| d.bg(alpha(theme::accent(), 0.05)))
            .child(self.bounds.measure());
        for s in &task.steering {
            box_ = box_.child(parts::steer_row(self, s, cx));
        }
        if let Some(q) = &task.queued_message {
            box_ = box_.child(parts::queued_row(
                self,
                q,
                model::queued_note(&task),
                cx.listener(|this, _, window, cx| this.unqueue(window, cx)),
                cx,
            ));
        }
        if !comments.is_empty() {
            box_ = box_.child(parts::comments(&comments, cx));
        }
        if skills_open {
            box_ = box_.child(parts::skill_menu(
                &skill_items,
                self.skills
                    .selected
                    .min(skill_items.len().saturating_sub(1)),
                skills_loading,
                matches!(self.skills.asked, Some(SkillAsk::Style(_))),
                &self.skills.scroll,
                window,
                cx,
            ));
        }
        if let Some(h) = &hint {
            box_ = box_.child(parts::skill_hint(h));
        }
        box_ = box_.child(self.input.clone());
        if !mentions.is_empty() {
            box_ = box_.child(parts::mentions(&mentions));
        }
        {
            let d = self.draft.read(cx);
            if d.has_files() || d.attach_err.is_some() {
                box_ = box_.child(parts::draft_attachments(self, d, cx));
            }
        }
        box_ = box_.child(self.bottom_row(
            &task, narrow, round, busy, uploading, something, working, can_steer, enter, window, cx,
        ));

        let recording = matches!(self.phase, Phase::Recording | Phase::Starting);
        let note = self.rewind.update(cx, |f, cx| f.note(&task, cx));
        div()
            .id("composer")
            .flex_none()
            .px(px(if narrow { 8. } else { 20. }))
            .pb(px(if narrow { 8. } else { 16. }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            // The `/` menu's keys, and Escape while dictating, before the field takes them.
            .capture_action(cx.listener(|this, _: &huntaway_editor::Up, w, cx| {
                if this.skill_key("up", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &huntaway_editor::Down, w, cx| {
                if this.skill_key("down", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &huntaway_editor::Enter, w, cx| {
                if this.skill_key("enter", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &huntaway_editor::Tab, w, cx| {
                if this.skill_key("tab", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(
                cx.listener(move |this, _: &huntaway_editor::Escape, w, cx| {
                    this.tab_leaves = true;
                    if recording {
                        cx.stop_propagation();
                        this.cancel_dictation(cx);
                    } else if this.skill_key("escape", w, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            // Shift+Tab in the field cycles the permission mode; after Escape it moves the focus out, as elsewhere.
            .capture_action(
                cx.listener(|this, _: &huntaway_widgets::focus::FocusPrev, w, cx| {
                    let leaving = std::mem::take(&mut this.tab_leaves);
                    if this.input.read(cx).is_focused(w) && !leaving {
                        cx.stop_propagation();
                        this.cycle_mode(cx);
                    }
                }),
            )
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(768.))
                    .children(note)
                    .when_some(shown_err, |d, e| d.child(parts::error_line(e)))
                    .when(unsaved, |d| {
                        d.child(
                            div()
                                .mb(px(8.))
                                .text_tw_xs()
                                .text_color(huntaway_widgets::theme::tw::amber_400())
                                .child(huntaway_a11y::text(
                                    "This browser couldn't save the draft (its storage may be full), so it's only kept until the page is closed or reloaded.",
                                )),
                        )
                    })
                    .child(box_),
            )
            .child(self.rewind.clone())
    }
}

impl Composer {
    /// "Specific model…": the model typed in a field in the picker's place, saved once with the whole id on blur or
    /// Enter (ModelPicker's `commitOnBlur`).
    fn edit_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.task();
        let value = task.model.clone().unwrap_or_default();
        let field = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            style.height = Some(px(28.));
            TextInput::new(window, cx)
                .with_style(style)
                .with_text(&value)
                .with_placeholder("model id, e.g. claude-opus-5-5")
        });
        field.update(cx, |f, cx| f.focus(window, cx));
        let commit = move |this: &mut Self, field: &Entity<TextInput>, cx: &mut Context<Self>| {
            let v = field.read(cx).text().trim().to_string();
            this.custom_model = None;
            if v != value {
                let m = (!v.is_empty()).then_some(v);
                this.update_task(json!({ "model": m }), Some("model"), cx);
            }
            cx.notify();
        };
        self._subs.push(
            cx.subscribe(&field, move |this, field, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Blurred | InputEvent::Submit(_))
                    && this.custom_model.is_some()
                {
                    commit(this, &field, cx);
                }
            }),
        );
        self.custom_model = Some(field);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn bottom_row(
        &mut self,
        task: &Task,
        narrow: bool,
        round: f32,
        busy: bool,
        uploading: bool,
        something: bool,
        working: bool,
        can_steer: bool,
        enter: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let control = model::mode_control(&self.board.borrow(), &self.host, task);
        let mode = parts::mode_select(self, &control, task.running, window, cx);
        let model_effort = parts::model_effort(self, task, window, cx);
        let session = (!narrow).then(|| {
            div()
                .min_w_0()
                .truncate()
                .text_px(11.)
                .text_color(theme::faint())
                .child(model::session_label(task))
        });
        let dictation = parts::dictation(self, round, cx);
        let attach = parts::plain_button("composer-attach", Icon::Paperclip, 14., 28.)
            .tooltip(huntaway_widgets::tooltip::text(
                "Attach files (or paste or drop them)",
            ))
            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                    .title("Attach files (or paste or drop them)"),
            );
        let disabled = busy || uploading;
        let queue = (working && can_steer && something).then(|| {
            parts::round_button(
                "composer-queue",
                round,
                false,
                disabled,
                format!(
                    "Queue: send when the agent finishes its turn{}",
                    if touch() { "" } else { " (Alt+Enter)" }
                ),
            )
            .child(icon(
                Icon::ListEnd,
                14.,
                if disabled {
                    theme::faint()
                } else {
                    theme::fg()
                },
            ))
            .tooltip(huntaway_widgets::tooltip::text(format!(
                "Queue: send when the agent finishes its turn{}",
                if touch() { "" } else { " (Alt+Enter)" }
            )))
            .when(!disabled, |b| {
                b.on_click(cx.listener(|this, _, w, cx| this.send(true, w, cx)))
            })
        });
        let send_icon = |busy: bool, on: bool| -> AnyElement {
            if busy {
                huntaway_widgets::loading::spinner(14., theme::faint())
            } else {
                icon(
                    Icon::ArrowUp,
                    15.,
                    if on {
                        gpui::white().into()
                    } else {
                        theme::faint()
                    },
                )
                .into_any_element()
            }
        };
        let steer = (working && something).then(|| {
            let title = format!(
                "{}{enter}",
                if can_steer {
                    "Send to the agent now"
                } else {
                    "Queue"
                }
            );
            parts::round_button("composer-steer", round, true, disabled, title.clone())
                .child(send_icon(busy, !disabled))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .when(!disabled, |b| {
                    b.on_click(cx.listener(|this, _, w, cx| this.send(false, w, cx)))
                })
        });
        let last = if working {
            let title = crate::task::model::stop_title(task);
            parts::round_button("composer-stop", round, false, false, title)
                .child(huntaway_a11y::A11yExt::a11y(
                    div().size(px(9.)).rounded(px(1.5)).bg(theme::fg()),
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Icon)
                        .attr("class", "lucide lucide-square"),
                ))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            let off = disabled || (!something && !model::can_start_empty(task));
            parts::round_button("composer-send", round, true, off, format!("Send{enter}"))
                .child(send_icon(busy, !off))
                .tooltip(huntaway_widgets::tooltip::text(format!("Send{enter}")))
                .when(!off, |b| {
                    b.on_click(cx.listener(|this, _, w, cx| this.send(false, w, cx)))
                })
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .pb(px(8.))
            .child(mode)
            .children(model_effort)
            .children(session)
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .children(dictation)
                    .child(attach)
                    .children(queue)
                    .children(steer)
                    .child(last),
            )
            .into_any_element()
    }
}
