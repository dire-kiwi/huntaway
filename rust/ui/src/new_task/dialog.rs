//! The new task dialog's state (newTask/useDraft.ts, useOptions.ts and useSubmit.ts): its text, files, Asana tasks and
//! toggles, what's remembered where it goes, its draft, and creating the task (or a task for each harness) with what
//! follows.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, WeakEntity, Window};
use huntaway_client::board::HostItem;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, InputStyle, Selection, TextArea, TextInput};
use huntaway_protocol::contracts::ExternalLink;
use huntaway_protocol::domain::{Project, Task};
use huntaway_widgets::Status;
use serde_json::{Value, json};

use super::facts::{choices, scratch_of};
use super::offer::{Offer, offer};
use super::{
    ADD_ANOTHER_KEY, Attached, Branch, ConfigModels, Draft, Facts, Known, Opened, Options, Origin,
    PICKER, PROJECT_KEY, Pending, PickedFile, Picks, config_key, draft_key, effort_key,
    group_target, load_draft, model_key, scratch_target, start_key,
};
use crate::composer::model::ref_items;
use crate::dictation::Dictation;
use crate::extras::Extras;
use crate::tokens::{self, Token, completion_at};

/// A config's `configs.models` read: its answer once it has come, or why it couldn't be listed.
type ModelRead = Rc<RefCell<Option<Result<Value, String>>>>;

/// How many other projects a set across repositories takes (the server's `SET_OTHERS_MAX`).
pub const ALSO_IN_MAX: usize = 7;

/// Where the dialog's options are those of: the place (`prefId`), its host and its profile (`useSubmit`'s `was`).
#[derive(Clone, Debug, PartialEq)]
struct At {
    pref: String,
    host: String,
    profile: String,
}

/// The new task dialog.
pub struct NewTask {
    pub(super) extras: WeakEntity<Extras>,
    pub(super) input: Entity<TextInput>,
    pub(super) offer: Rc<RefCell<Offer>>,
    /// Where it was opened and where it goes without an `in:` (`useOrigin`).
    origin: Origin,
    /// The page's storage: the drafts, where the last task went, Add another.
    pub(super) store: Option<Store>,
    /// Where its draft is kept (`ia.newTask.draft.<where it starts>`), and what was last written there.
    draft_key: String,
    draft_saved: Option<String>,
    /// The `in:` the text last settled on (see [`Facts::of`]).
    settled: Option<Option<String>>,
    pub(super) opts: Options,
    /// Where its remembered options are from, once it's been drawn, and what was last picked there.
    at: Option<At>,
    pub(super) picks: Picks,
    pub(super) files: Vec<Attached>,
    /// The files still uploading: a key of its own for each, and its name.
    pub(super) uploading: Vec<(u64, String)>,
    uploads: u64,
    pub(super) attach_err: Option<String>,
    pub(super) err: Option<String>,
    pub(super) busy: bool,
    pub(super) created: Option<(String, String)>,
    /// The description's placeholder as last set.
    pub(super) placeholder: String,
    /// The description has been given the keyboard.
    pub(super) focused: bool,
    /// The description takes the keyboard back as the dialog is next drawn (after Add another created a task): in
    /// the frame that says so, as React's field has it at once.
    pub(super) refocus: bool,
    /// HE-141: the Asana tasks it's for, what's left of a set after some of it was made, the Codex and ACP configs'
    /// models being read, and the description it was asked to be created with once they're in.
    pub(super) links: Vec<ExternalLink>,
    pub(super) pending: Option<Pending>,
    model_reads: Vec<(String, ModelRead)>,
    pub(super) when_loaded: Option<String>,
    /// What `!` and `^` offered when completion was last asked: models coming in ask it again.
    pub(super) offered: String,
    /// The project's branches (its host and id), read once a `from:` is typed.
    branches: Option<((String, String), Query, gpui::Task<()>)>,
    /// The description's microphone; none without a server.
    pub(super) dictation: Option<Entity<Dictation>>,
    /// The pen it goes in: opened on a pen's tab or row (`pen`).
    pub(super) pen: Option<String>,
    /// HE-120: the other projects it's made in too, as a set across repositories (`AlsoIn`): the list is open, the
    /// projects picked (by id), and the set's title.
    pub(super) also_open: bool,
    pub(super) also_in: Vec<String>,
    pub(super) set_title: Entity<TextInput>,
    _subs: Vec<gpui::Subscription>,
}

/// What's left of a set that only some of was made: the text that makes the others, and why they weren't.
struct Left {
    text: String,
    pending: Pending,
    err: String,
}

/// What follows once its tasks are made (or not) whether or not the dialog is still open, as it was when they were asked
/// for.
struct After {
    extras: WeakEntity<Extras>,
    store: Option<Store>,
    host: String,
    pen: Option<String>,
    /// The model picked, if the text names none.
    model: String,
    /// Whether the dialog offered a choice of where it goes.
    offered: bool,
    /// Where its draft is kept, and the draft that was sent.
    draft_key: String,
    draft: Option<String>,
}

impl After {
    /// Whether `dialog` is the one open: not once it's closed, nor with another opened since.
    fn open_still(&self, dialog: &WeakEntity<NewTask>, cx: &mut gpui::AsyncApp) -> bool {
        let Some(dialog) = dialog.upgrade() else {
            return false;
        };
        self.extras
            .read_with(cx, |e, _| e.new_task.as_ref() == Some(&dialog))
            .unwrap_or(false)
    }

    fn run(
        &self,
        made: &[Value],
        facts: &Facts,
        failed: Option<&str>,
        left: Option<&Left>,
        open: bool,
        cx: &mut App,
    ) {
        // Made on a pen's tab or row, it goes in the pen (the board says why, if it can't).
        if let (Some(pen), Some(e)) = (self.pen.clone(), self.extras.upgrade())
            && !made.is_empty()
        {
            let tasks: Vec<HostItem<Task>> = made
                .iter()
                .filter_map(|v| serde_json::from_value::<Task>(v.clone()).ok())
                .map(|t| HostItem {
                    host_id: std::sync::Arc::from(self.host.as_str()),
                    item: std::sync::Arc::new(t),
                })
                .collect();
            e.update(cx, |e, cx| e.made_on_tab(tasks, pen, cx));
        }
        let Some(failed) = failed else {
            self.remember(facts);
            if !open {
                self.redraft(None);
            }
            return;
        };
        if open {
            return;
        }
        // The dialog that would say so is gone: the board does, and the draft is there to try again with.
        let said = match left {
            Some(left) => {
                self.redraft(Some(left));
                left.err.clone()
            }
            None => format!("Couldn't create the task: {failed}"),
        };
        if let Some(e) = self.extras.upgrade() {
            e.update(cx, |e, cx| e.fail(said, cx));
        }
    }

    /// What it was made with, and where it went, is where the next one starts: one harness; several (or what's left of
    /// them) leave what was picked as it was.
    fn remember(&self, facts: &Facts) {
        let Some(store) = &self.store else { return };
        let keep = |key: fn(&str) -> String, v: &str| store.set_raw(&key(&facts.pref_id), Some(v));
        if let Some(only) = facts.runs.first().filter(|_| !facts.fanout) {
            let named = facts.named_any.then_some(&only.model);
            keep(model_key, named.unwrap_or(&self.model));
            if facts.pick_config {
                keep(config_key, &only.config);
            }
        }
        keep(effort_key, facts.effort.as_deref().unwrap_or_default());
        if self.offered {
            store.set_raw(PROJECT_KEY, Some(&facts.pref_id));
        }
    }

    /// The closed dialog's draft is gone, or has what's `left` to make: unless another has been written there since.
    fn redraft(&self, left: Option<&Left>) {
        let Some(store) = &self.store else { return };
        if self.draft.is_none() || store.raw(&self.draft_key) != self.draft {
            return;
        }
        let next = left.and_then(|left| {
            let mut v: Value =
                huntaway_protocol::json_text::from_str(self.draft.as_deref()?).ok()?;
            v["description"] = json!(left.text);
            v["fanout"] = json!(left.pending);
            Some(v.to_string())
        });
        store.set_raw(&self.draft_key, next.as_deref());
    }
}

impl NewTask {
    pub fn new(
        extras: WeakEntity<Extras>,
        status: Status,
        opened: Opened,
        pen: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shared = Rc::new(RefCell::new(Offer {
            facts: None,
            refs: vec![],
        }));
        let source = shared.clone();
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_label("Description")
                // The box around it is the dialog's, which has the chips of what it names too.
                .with_style(InputStyle {
                    border: None,
                    focus_border: None,
                    background: None,
                    ring: None,
                    max_height: InputStyle::description()
                        .max_height
                        .map(|h| h - gpui::px(2.)),
                    ..InputStyle::description()
                })
                .with_label("Description")
                .with_completions(Box::new(move |text, caret| {
                    offer(&source.borrow(), text, caret)
                }))
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let mut subs = vec![cx.subscribe(&input, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Changed) {
                cx.notify();
            }
        })];
        if let Some(e) = extras.upgrade() {
            subs.push(cx.observe(&e, |_, _, cx| cx.notify()));
        }
        let store = opened.store.clone();
        let raw = |k: &str| store.as_ref().and_then(|s| s.raw(k));
        // Where it starts (TaskBoard's `project`, `useOrigin`'s `base`): the project's board's project; on a group's or a
        // profile's the project the last task went in, else its first.
        let (origin, draft_key) = extras
            .upgrade()
            .and_then(|e| {
                let e = e.read(cx);
                let profile = e.profile_name()?;
                let mut origin = Origin {
                    board_project: opened.project.clone(),
                    group: opened.group.clone(),
                    ..Origin::default()
                };
                let choices = choices(&e.board, &profile, &origin);
                let last = raw(PROJECT_KEY);
                let initial = choices
                    .iter()
                    .find(|p| choices.len() > 1 && Some(&p.id) == last.as_ref())
                    .or(choices.first());
                origin.base = initial.map(|p| p.id.clone());
                let mut pref = origin.base.clone().unwrap_or_default();
                // Or no project, or the group task, if that was last picked.
                if let Some(s) = scratch_of(&e.board, &profile, &origin) {
                    let target = scratch_target(&s);
                    if initial.is_none() || last.as_ref() == Some(&target) {
                        origin.no_project = true;
                        pref = target;
                    }
                } else if let (Some((_, name)), Some(p)) = (&origin.group, initial) {
                    let target = group_target(&p.host_id, name);
                    if last.as_ref() == Some(&target) {
                        origin.as_group = true;
                        pref = target;
                    }
                }
                Some((origin, draft_key(&pref)))
            })
            .unwrap_or_else(|| (Origin::default(), draft_key("")));
        // Its draft there comes back: the text, tokens and all, and the files.
        let saved = raw(&draft_key).and_then(|t| load_draft(&t));
        let mut files = vec![];
        if let Some(d) = &saved {
            input.update(cx, |i, cx| i.set_text(&d.text, cx));
            files = d.files.clone();
        }
        let set_title = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("The set's title")
                .with_label("Set title")
        });
        subs.push(cx.observe(&set_title, |_, _, cx| cx.notify()));
        let client = extras.upgrade().and_then(|e| e.read(cx).client.clone());
        let dictation = client.map(|c| {
            let input = input.clone();
            cx.new(|cx| Dictation::new(c, input, cx))
        });
        Self {
            at: None,
            picks: Picks::default(),
            uploads: 0,
            branches: None,
            dictation,
            extras,
            input,
            offer: shared,
            origin,
            draft_saved: raw(&draft_key),
            draft_key,
            settled: None,
            opts: Options {
                status,
                worktree: None,
                start: false,
                add_another: raw(ADD_ANOTHER_KEY).as_deref() == Some("1"),
            },
            store,
            files,
            uploading: vec![],
            attach_err: None,
            err: None,
            busy: false,
            created: None,
            placeholder: String::new(),
            focused: false,
            refocus: false,
            links: saved.as_ref().map_or(vec![], |d| d.links.clone()),
            pending: saved.as_ref().and_then(|d| d.pending.clone()),
            model_reads: vec![],
            when_loaded: None,
            offered: String::new(),
            pen,
            also_open: false,
            also_in: vec![],
            set_title,
            _subs: subs,
        }
    }

    /// What it knows besides the board and the text (see [`Facts::of_known`]).
    fn known(&self) -> Known {
        let branches = self.branches.as_ref().map(|(_, q, _)| q.state.get());
        Known {
            discovered: self.discovered(),
            pending: self.pending.clone(),
            picks: self.picks.clone(),
            branches: match branches {
                Some(QueryState {
                    value: Some(Ok(v)), ..
                }) => serde_json::from_value::<Vec<Branch>>(v).unwrap_or_default(),
                _ => vec![],
            },
        }
    }

    /// Reads the project's branches, once a `from:` is typed (`projects.branches`).
    pub(super) fn read_branches(&mut self, facts: &Facts, cx: &mut Context<Self>) {
        let client = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone());
        let (Some(client), Some(p), true) = (client, &facts.project, facts.from_typed) else {
            return;
        };
        let key = (p.host_id.to_string(), p.id.clone());
        if self.branches.as_ref().is_some_and(|b| b.0 == key) {
            return;
        }
        let payload = json!({ "id": p.id });
        let q = client.query(
            &key.0,
            "projects.branches",
            payload,
            QueryOptions::default(),
        );
        let state = q.state.clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        self.branches = Some((key, q, follow));
    }

    /// The models of the configs that list theirs, as read so far (`useConfigsModels`): while any is being read, all are.
    fn discovered(&self) -> ConfigModels {
        let mut out = ConfigModels::default();
        let waiting = self.model_reads.iter().any(|(_, r)| r.borrow().is_none());
        if waiting {
            out.loading = self.model_reads.iter().map(|(id, _)| id.clone()).collect();
            return out;
        }
        for (id, r) in &self.model_reads {
            match &*r.borrow() {
                Some(Ok(v)) => {
                    out.models
                        .insert(id.clone(), crate::harnesses::AgentModel::list(v));
                }
                Some(Err(e)) => out.failed.push((id.clone(), e.clone())),
                None => {}
            }
        }
        out
    }

    /// Reads the models of the configs that list theirs (`configs.models`), once each: their answer, or why they
    /// couldn't be listed as the React dialog says it (`configModelsAtom`: the error's reason, else its tag).
    pub(super) fn read_models(&mut self, facts: &Facts, cx: &mut Context<Self>) {
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            return;
        };
        for (id, _, agent) in &facts.configs_named {
            if crate::harnesses::lists_models(*agent)
                && !self.model_reads.iter().any(|(x, _)| x == id)
            {
                let read: ModelRead = Rc::default();
                let call = client.call(&facts.host_id, "configs.models", json!({ "id": id }));
                let into = read.clone();
                cx.spawn(async move |this, cx| {
                    let answer = call.await.map_err(|e| match &e {
                        huntaway_client::CallError::Failed(v) => v
                            .get("reason")
                            .and_then(Value::as_str)
                            .or_else(|| v.get("_tag").and_then(Value::as_str))
                            .map_or_else(|| e.to_string(), str::to_owned),
                        _ => e.to_string(),
                    });
                    *into.borrow_mut() = Some(answer);
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
                self.model_reads.push((id.clone(), read));
            }
        }
    }

    /// The projects a set across repositories can take besides this one (`setProjects`): the profile's others on its
    /// host, with worktrees, for a code task with a worktree that isn't one of several, starts from nowhere and merges
    /// into nothing.
    pub(super) fn set_projects(&self, facts: &Facts, cx: &App) -> Vec<HostItem<Project>> {
        let Some(project) = &facts.project else {
            return vec![];
        };
        let ok = facts.code_task
            && facts.worktree(&self.opts)
            && !facts.fanout
            && facts.start_from.is_none()
            && facts.merges_into.is_none();
        let Some(e) = self.extras.upgrade().filter(|_| ok) else {
            return vec![];
        };
        e.read(cx)
            .board
            .projects
            .iter()
            .filter(|p| {
                p.host_id == project.host_id
                    && p.profile_id == project.profile_id
                    && p.id != project.id
                    && p.use_worktrees
                    && p.is_git
            })
            .cloned()
            .collect()
    }

    /// The projects picked that it can still take (a `from:` or a scratch task takes them all out).
    pub(super) fn also_in(&self, facts: &Facts, cx: &App) -> Vec<String> {
        let ok = self.set_projects(facts, cx);
        self.also_in
            .iter()
            .filter(|id| ok.iter().any(|p| p.id == **id))
            .cloned()
            .collect()
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// The files attached, and how many are still uploading.
    pub fn files(&self) -> (&[Attached], usize) {
        (&self.files, self.uploading.len())
    }

    /// Sets the description (and the caret at its end), as a test or a page switch does.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        // What completion offers, ready for the text's token.
        if let Some(e) = self.extras.upgrade() {
            let e = e.read(cx);
            if let Some(profile) = e.profile_name() {
                let facts = Facts::of(&e.board, &profile, &self.origin, text, None, None);
                let mut o = self.offer.borrow_mut();
                o.refs = ref_items(&e.board, &facts.host_id, &facts.profile_id);
                o.facts = Some(Rc::new(facts));
            }
        }
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        cx.notify();
    }

    /// What the text makes of the task now. An `in:` being typed waits while it could still become another (see
    /// [`Facts::of`]).
    pub(super) fn facts(&mut self, cx: &App) -> Option<Facts> {
        let i = self.input.read(cx);
        let typing = completion_at(&i.text(), i.selection().head).map(|c| c.start);
        self.facts_at(typing, cx)
    }

    /// The facts as Ctrl+Enter takes them: an `in:` being typed is taken as it is.
    fn facts_now(&mut self, cx: &App) -> Option<Facts> {
        self.facts_at(None, cx)
    }

    /// The facts where the text sends it, with the options remembered there (`useSubmit`'s `onMove`).
    fn facts_at(&mut self, typing: Option<usize>, cx: &App) -> Option<Facts> {
        let e = self.extras.upgrade()?;
        let e = e.read(cx);
        let profile = e.profile_name()?;
        let text = self.input.read(cx).text();
        let read = |d: &Self| {
            Facts::of_known(
                &e.board,
                &profile,
                &d.origin,
                &d.known(),
                &text,
                typing,
                d.settled.clone().filter(|_| typing.is_some()),
            )
        };
        let mut facts = read(self);
        let at = At {
            pref: facts.pref_id.clone(),
            host: facts.host_id.clone(),
            profile: facts.profile_id.clone(),
        };
        if self.at.as_ref().is_none_or(|was| was.pref != at.pref) {
            self.moved(at);
            facts = read(self);
        }
        self.settled = Some(facts.at.clone());
        Some(facts)
    }

    /// Somewhere else (by an `in:`, or a type that goes elsewhere) brings its own remembered options. Asana tasks go
    /// along within the profile, which is where they were found, and files uploaded to another host would be lost. The
    /// first time is where the dialog opened, with its draft's.
    fn moved(&mut self, to: At) {
        let from = self.at.replace(to.clone());
        (self.picks, self.opts.start) = Picks::load(self.store.as_ref(), &to.pref);
        let Some(from) = from else { return };
        self.opts.worktree = None;
        self.also_in.clear();
        self.created = None;
        self.pending = None;
        if from.host != to.host || from.profile != to.profile {
            self.links.clear();
        }
        if from.host != to.host {
            self.clear_files();
        }
    }

    /// Takes the files off it, those still uploading too.
    fn clear_files(&mut self) {
        self.files.clear();
        self.uploading.clear();
        self.attach_err = None;
    }

    /// Takes a file off it: an uploaded one by its id, one still uploading by its key.
    pub(super) fn remove_file(&mut self, key: &str, cx: &mut Context<Self>) {
        self.files.retain(|f| f.id != key);
        self.uploading.retain(|(k, _)| k.to_string() != key);
        cx.notify();
    }

    /// Where an option picked is kept, for where the task goes.
    pub(super) fn remember(&self, key: fn(&str) -> String, value: &str) {
        if let (Some(store), Some(at)) = (&self.store, &self.at) {
            store.set_raw(&key(&at.pref), Some(value));
        }
    }

    pub(super) fn set_start(&mut self, on: bool) {
        self.opts.start = on;
        self.remember(start_key, if on { "1" } else { "0" });
    }

    /// Takes the tokens `which` picks out of the text (`untoken`), the caret staying where it was among the rest.
    pub(super) fn untoken(&mut self, which: impl Fn(&Token) -> bool, cx: &mut Context<Self>) {
        let Some(facts) = self.facts_now(cx) else {
            return;
        };
        let gone: Vec<Token> = facts
            .tokens
            .iter()
            .filter(|t| t.value.is_some() && which(t))
            .cloned()
            .collect();
        let (text, caret) = {
            let i = self.input.read(cx);
            (i.text(), i.selection().head)
        };
        let next = tokens::remove_tokens(&text, &gone);
        let before: usize = gone
            .iter()
            .filter(|t| t.end <= caret)
            .map(|t| t.end - t.start)
            .sum();
        let at = caret.saturating_sub(before).min(next.len());
        self.input.update(cx, |i, cx| {
            i.set_text(&next, cx);
            i.select(
                Selection {
                    anchor: at,
                    head: at,
                },
                cx,
            );
        });
        cx.notify();
    }

    /// Keeps the draft (`useDraft`): the text, tokens and all, the files uploaded, the Asana tasks it's for and what's
    /// left of a set; none once it's empty.
    pub(super) fn save_draft(&mut self, cx: &App) {
        let Some(store) = &self.store else { return };
        let text = self.input.read(cx).text();
        let kept = !text.trim().is_empty()
            || !self.files.is_empty()
            || !self.links.is_empty()
            || self.pending.is_some();
        let json = kept.then(|| {
            let files: Vec<Value> = self
                .files
                .iter()
                .map(|f| json!({"id": f.id, "name": f.name, "path": f.path}))
                .collect();
            let mut v = json!({"v": 2, "description": text, "files": files, "links": self.links});
            if let Some(p) = &self.pending {
                v["fanout"] = json!(p);
            }
            v.to_string()
        });
        if json != self.draft_saved {
            store.set_raw(&self.draft_key, json.as_deref());
            self.draft_saved = json;
        }
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.extras.upgrade() {
            e.update(cx, |e, cx| {
                e.new_task = None;
                cx.notify();
            });
        }
    }

    /// Uploads files to the host the task goes on (`attachments.upload`), each as it comes.
    pub fn attach(&mut self, files: Vec<PickedFile>, cx: &mut Context<Self>) {
        let Some(facts) = self.facts(cx) else { return };
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            self.attach_err = Some("Not connected to a server".into());
            cx.notify();
            return;
        };
        self.attach_err = None;
        for f in files {
            if f.data.len() > 10 << 20 {
                self.attach_err = Some(format!("{} is larger than 10 MB", f.name));
                continue;
            }
            use base64::Engine as _;
            let data = base64::engine::general_purpose::STANDARD.encode(&f.data);
            // A pasted picture comes as "image.png" (`fileName`).
            let name = crate::composer::model::file_name(&f.name, huntaway_widgets::time::now_ms());
            let bytes = crate::composer::model::is_image(&name).then(|| f.data.clone());
            self.uploads += 1;
            let key = self.uploads;
            self.uploading.push((key, name.clone()));
            let (client, host) = (client.clone(), facts.host_id.clone());
            let host_id = host.clone();
            cx.spawn(async move |this, cx| {
                let r = client
                    .mutate(
                        &host,
                        "attachments.upload",
                        json!({"name": name, "data": data}),
                    )
                    .await;
                let _ = this.update(cx, |d, cx| {
                    // Taken off it meanwhile, or it moved to another host, which hasn't got the file.
                    let Some(i) = d.uploading.iter().position(|(k, _)| *k == key) else {
                        return;
                    };
                    d.uploading.remove(i);
                    match r.map(serde_json::from_value::<Value>) {
                        Ok(Ok(v)) => {
                            let file = Attached {
                                id: v["id"].as_str().unwrap_or_default().into(),
                                name: v["name"].as_str().unwrap_or_default().into(),
                                path: v["path"].as_str().unwrap_or_default().into(),
                            };
                            // This page has the picture: its thumbnail needn't be fetched.
                            if let Some(bytes) = bytes {
                                crate::composer::draft::keep_image(
                                    &host_id, &file.id, &file.name, bytes,
                                );
                            }
                            d.files.push(file);
                        }
                        Ok(Err(e)) => d.attach_err = Some(e.to_string()),
                        Err(e) => d.attach_err = Some(e.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn pick_files(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = PICKER.with(|p| p.borrow().clone()) else {
            return;
        };
        let this = cx.entity().downgrade();
        let async_cx = cx.to_async();
        pick(Box::new(move |files| {
            let _ = this.update(&mut async_cx.clone(), |d, cx| d.attach(files, cx));
        }));
    }

    /// Creates the task, or a task for each harness named (each waits for the one before, so a failure leaves the rest
    /// to try again, as part of the same set).
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(facts) = self.facts_now(cx) else {
            return;
        };
        let has_content = !facts.text.trim().is_empty() || !self.files.is_empty();
        if !has_content || self.busy || !self.uploading.is_empty() || facts.submit_block.is_some() {
            return;
        }
        // Created once the models it waits for are in.
        if facts.models_loading {
            self.when_loaded = Some(self.input.read(cx).text());
            cx.notify();
            return;
        }
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            self.err = Some("Not connected to a server".into());
            cx.notify();
            return;
        };
        if facts.project.is_none() && facts.profile_id.is_empty() {
            self.err = Some("Pick a project for it".into());
            cx.notify();
            return;
        }
        let runs = facts.runs.clone();
        let fanout = match &self.pending {
            Some(p) => p.id.clone(),
            None => facts.fanout.then(new_fanout_id),
        };
        let links = if facts.linking {
            self.links.clone()
        } else {
            vec![]
        };
        let also_in = self.also_in(&facts, cx);
        let set_title = self.set_title.read(cx).text().trim().to_string();
        if !also_in.is_empty() && set_title.is_empty() {
            return;
        }
        let pen = self.pen.clone();
        let before = self.pending.clone();
        let payloads: Vec<Value> = runs
            .iter()
            .map(|h| {
                let mut p = facts.payload(&self.opts, h, &self.files, fanout.as_deref(), &links);
                // HE-120: a set across repositories, this one its lead, in the pen it's opened in (else the server's
                // pen named after its title).
                if !also_in.is_empty() && facts.project.is_some() {
                    let t = &mut p["task"];
                    t["also_in"] = json!(also_in);
                    t["title"] = json!(set_title);
                    if let Some(pen) = &pen {
                        t["pen"] = json!(pen);
                    }
                }
                p
            })
            .collect();
        let host = facts.host_id.clone();
        let description = self.input.read(cx).text();
        // Whether the dialog offered a choice of where it goes (`projects`).
        let offered = !facts.projects.is_empty();
        let kept = facts
            .tokens
            .iter()
            .filter(|t| t.value.is_some())
            .map(|t| description[t.start..t.end].to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let prefix = facts.project.as_ref().map(|p| p.key.clone());
        let key_of = move |t: &Value| match (&prefix, t["number"].as_i64()) {
            (Some(k), Some(n)) => format!("{k}-{n}"),
            _ => t["key"].as_str().unwrap_or_default().to_owned(),
        };
        let facts = Rc::new(facts);
        // What's kept is what's sent, so that it goes once the task is made.
        self.save_draft(cx);
        let after = After {
            extras: self.extras.clone(),
            store: self.store.clone(),
            host: host.clone(),
            pen,
            model: self.picks.model.clone(),
            offered,
            draft_key: self.draft_key.clone(),
            draft: self.draft_saved.clone(),
        };
        self.busy = true;
        self.err = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut made: Vec<Value> = Vec::new();
            let mut failed = None;
            for p in payloads {
                match client.mutate(&host, "tasks.create", p).await {
                    Ok(t) => made.push(t),
                    Err(e) => {
                        failed = Some(
                            crate::task::model::error_text(&e).unwrap_or_else(|| e.to_string()),
                        );
                        break;
                    }
                }
            }
            // Some were made and one wasn't: what's left of the set, for what's typed to make the others.
            let left = failed.as_ref().filter(|_| !made.is_empty()).map(|err| {
                let done = &runs[..made.len()];
                let gone: Vec<Token> = facts
                    .tokens
                    .iter()
                    .filter(|t| t.prefix == "!" && t.value.is_some())
                    .filter(|t| {
                        facts
                            .harness_of(t.value.as_deref())
                            .is_some_and(|h| done.contains(h))
                    })
                    .cloned()
                    .collect();
                let keys: Vec<String> = made.iter().map(&key_of).collect();
                let mut all = before.map(|p| p.made).unwrap_or_default();
                all.extend(keys.iter().cloned());
                Left {
                    text: tokens::remove_tokens(&description, &gone),
                    pending: Pending {
                        id: fanout.clone(),
                        made: all,
                        efforts: facts.effort_list.clone(),
                    },
                    err: format!(
                        "Made {}, but not the one with {}: {err}",
                        keys.join(", "),
                        facts.run_label(&runs[made.len()])
                    ),
                }
            });
            let open = after.open_still(&this, cx);
            cx.update(|cx| after.run(&made, &facts, failed.as_deref(), left.as_ref(), open, cx));
            if !open {
                return;
            }
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                if let Some(left) = left {
                    // Those made are taken out of the text, so trying again makes the others, as part of the set.
                    d.input.update(cx, |i, cx| {
                        i.set_text(&left.text, cx);
                        i.select(Selection::caret(left.text.len()), cx);
                    });
                    d.pending = Some(left.pending);
                    d.err = Some(left.err);
                    cx.notify();
                    return;
                }
                if failed.is_some() {
                    d.err = failed;
                    cx.notify();
                    return;
                }
                d.pending = None;
                d.pick_run(&facts);
                if let Some(store) = &d.store {
                    store.set_raw(&d.draft_key, None);
                }
                d.draft_saved = None;
                d.set_title.update(cx, |i, cx| i.set_text("", cx));
                if !d.opts.add_another {
                    d.input.update(cx, |i, cx| i.set_text("", cx));
                    d.close(cx);
                    return;
                }
                let created = (
                    made.iter().map(&key_of).collect::<Vec<_>>().join(", "),
                    made[0]["title"].as_str().unwrap_or_default().to_owned(),
                );
                d.created = Some(created.clone());
                // The dialog starts there now too, so the next one's draft is kept there; a draft already there comes
                // back rather than being written over.
                let there = if offered {
                    draft_key(&facts.pref_id)
                } else {
                    d.draft_key.clone()
                };
                let theirs = (there != d.draft_key)
                    .then(|| d.store.as_ref().and_then(|s| s.raw(&there)))
                    .flatten()
                    .and_then(|t| load_draft(&t));
                if offered {
                    d.origin.base = facts.place.as_ref().map(|p| p.id.clone());
                    d.origin.no_project = facts.no_project;
                    d.origin.as_group = facts.as_group;
                    d.draft_saved = d.store.as_ref().and_then(|s| s.raw(&there));
                    d.draft_key = there;
                }
                d.clear_files();
                // The description has the keyboard again, for the next one.
                d.refocus = true;
                match theirs {
                    // Its files and Asana tasks are where its own tokens send it, so they're put back after the move
                    // there has dropped those of where the dialog was, and the note of the task just created.
                    Some(Draft {
                        text,
                        files,
                        links,
                        pending,
                    }) => {
                        d.input.update(cx, |i, cx| i.set_text(&text, cx));
                        d.facts(cx);
                        d.files = files;
                        d.links = links;
                        d.pending = pending;
                        d.created = Some(created);
                    }
                    None => {
                        let next = if kept.is_empty() {
                            String::new()
                        } else {
                            format!("{kept} ")
                        };
                        d.input.update(cx, |i, cx| i.set_text(&next, cx));
                        d.links.clear();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What it was made with is picked from then on (as [`After::remember`] remembers it).
    fn pick_run(&mut self, facts: &Facts) {
        if let Some(only) = facts.runs.first().filter(|_| !facts.fanout) {
            if facts.named_any {
                self.picks.model = only.model.clone();
            }
            if facts.pick_config {
                self.picks.config = only.config.clone();
            }
        }
        self.picks.effort = facts.effort.clone().unwrap_or_default();
    }

    /// Picks an Asana task for it (`AsanaPicker`): linked, and its name and notes say what to do when nothing's written
    /// yet.
    pub(super) fn pick_asana(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(facts) = self.facts(cx) else { return };
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            return;
        };
        let this = cx.entity().downgrade();
        crate::asana::open_picker(
            &client,
            &facts.host_id,
            &facts.profile_id,
            self.links.clone(),
            move |t, window, cx| {
                this.update(cx, |d, cx| {
                    d.links.push(crate::asana::asana_link(&t));
                    let description = d.input.read(cx).text();
                    let text = d.facts(cx).map(|f| f.text).unwrap_or_default();
                    let about = [t.name.clone(), t.notes.trim().to_owned()]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let next = if description.trim().is_empty() {
                        about
                    } else {
                        format!("{}\n\n{about}", description.trim_end())
                    };
                    if text.trim().is_empty() {
                        d.input.update(cx, |i, cx| {
                            i.set_text(&next, cx);
                            i.select(Selection::caret(next.len()), cx);
                        });
                    }
                    d.input.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                })
                .ok();
            },
            |_, _| {},
            window,
            cx,
        );
    }
}

/// An id for the tasks made from one prompt (`newFanoutId`): the time in base 36 and eight random base-36 chars.
fn new_fanout_id() -> String {
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let to36 = |mut n: u64| {
        let mut s = String::new();
        loop {
            s.insert(0, std::char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
            n /= 36;
            if n == 0 {
                return s;
            }
        }
    };
    let random = now
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
        ^ (now >> 7);
    let tail: String = to36(random).chars().take(8).collect();
    format!("{}-{tail}", to36(now))
}
