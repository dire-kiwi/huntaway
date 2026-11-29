//! A stack's title and description (agents/StackTitles.ts, StackTitleRepo.ts, stackTitles/text.ts; HA-387;
//! docs/plan/07-agents.md, As built in 4.8: stack titles): what a whole stack of tasks is for (huntaway-board's
//! `lanes::stack_of`), kept on the stack's bottom task (`stack_title`, `stack_description`, `stack_pinned`) and written
//! by the model task titles are written by ([`super::model::TitleModel`], with the bottom's config), from the levels'
//! titles and descriptions in landing order.
//!
//! - [`StackTitles::changed`] is the reactor's step for each `TaskChanged`: it moves the fields to the stack's bottom
//!   at once, should that have changed (`settle`), and has them written again after [`STACK_DEBOUNCE`] on tokio's
//!   clock, a new change of the stack starting the pause again (a timer per bottom).
//! - They're written one at a time, and only when what they'd be written from isn't what they were last written from
//!   (the hidden `stack_input` column); never while pinned, nor for a stack whose tasks are all done, unless asked
//!   ([`StackTitles::update`] with `regenerate`).
//! - A deleted task's fields go to the stack's new bottom (the `TaskChanged` of its deletion still has the row).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use huntaway_board::tasks::TaskColumns;
use huntaway_board::tasks::lanes::{stack_of, stacked_below, stacked_on};
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::{Actor, Change};
use huntaway_prompts::texts::misc::STACK_TITLE;
use huntaway_prompts::texts::side_calls::{StackInputLevel, stack_input};
use huntaway_protocol::contracts::{StartFrom, Status, Task, TaskKind};
use huntaway_protocol::errors::RpcError;
use regex::Regex;
use rusqlite::{Connection, params};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::config_of;
use super::model::TitleModel;
use super::text::{clean, words};
use crate::json::js_trim;
use crate::tokens::side_calls::{Purpose, SideCalls};

/// How long a stack's levels are left to settle before it's written.
pub const STACK_DEBOUNCE: Duration = Duration::from_secs(5);
/// How long after a start [`StackTitles::resume`] looks.
pub const STACK_RESUME: Duration = Duration::from_secs(60);

/// Longest title taken from a reply, in words, and longest description, in characters.
pub const MAX_WORDS: usize = 12;
pub const MAX_DESCRIPTION: usize = 400;

/// What `update` is given (`tasks.updateStack`'s payload, the old `PATCH /tasks/{id}/stack`).
#[derive(Debug, Clone, Default)]
pub struct StackEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub regenerate: Option<bool>,
}

/// A stack's title and description in the model's reply.
#[derive(Debug, Clone, PartialEq)]
pub struct StackReply {
    pub title: String,
    pub description: Option<String>,
}

static TITLE_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[*#\s]*title[*\s]*:[*\s]*(.*)$").expect("a regex"));
static DESCRIPTION_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[*#\s]*description[*\s]*:[*\s]*(.*)$").expect("a regex"));
static MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*`#]+").expect("a regex"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("a regex"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^["“]+|["”]+$"#).expect("a regex"));

fn label<'a>(l: &'a str, re: &Regex) -> Option<&'a str> {
    re.captures(l).and_then(|c| c.get(1)).map(|m| m.as_str())
}

fn head(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_owned()
    }
}

/// The title and description in a reply to the stack title prompt, if it gives a title that isn't too long:
/// "Title: …" and "Description: …", in either order, or a title and then the description.
pub fn parse_stack_reply(reply: &str) -> Option<StackReply> {
    let lines: Vec<&str> = reply
        .split('\n')
        .map(js_trim)
        .filter(|l| !l.is_empty())
        .collect();
    let t = lines
        .iter()
        .position(|l| label(l, &TITLE_LABEL).is_some())
        .unwrap_or(0);
    let d = lines
        .iter()
        .position(|l| label(l, &DESCRIPTION_LABEL).is_some());
    let line_t = lines.get(t).copied().unwrap_or("");
    let title_line = label(line_t, &TITLE_LABEL).unwrap_or(line_t);
    let rest: Vec<&str> = match d {
        Some(d) => std::iter::once(label(lines[d], &DESCRIPTION_LABEL).unwrap_or(""))
            .chain(
                lines
                    .iter()
                    .enumerate()
                    .skip(d + 1)
                    .filter(|(i, _)| *i != t)
                    .map(|(_, l)| *l),
            )
            .collect(),
        None => lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != t)
            .map(|(_, l)| *l)
            .collect(),
    };
    let name = clean(title_line);
    let n = words(&name).count();
    if !(1..=MAX_WORDS).contains(&n) {
        return None;
    }
    let joined = rest.join(" ");
    let description = MARKS.replace_all(&joined, "");
    let description = SPACES.replace_all(&description, " ");
    let description = QUOTED.replace_all(js_trim(&description), "").into_owned();
    let description = if description.chars().count() > MAX_DESCRIPTION {
        head(&description, MAX_DESCRIPTION)
    } else {
        description
    };
    Some(StackReply {
        title: name,
        description: (!description.is_empty()).then_some(description),
    })
}

/// What a stack's title and description are written from: its levels in landing order (`stack_of`), each marked with
/// the level it lands after when that isn't the one before it (in a fork). `rows` are the stack's project's tasks.
pub fn stack_input_of(rows: &[Task], levels: &[&Task]) -> String {
    let index: HashMap<&str, usize> = levels
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i + 1))
        .collect();
    let given: Vec<StackInputLevel> = levels
        .iter()
        .map(|t| StackInputLevel {
            title: t.title.clone(),
            description: t.description.clone(),
            lands_after: stacked_below(rows, t).and_then(|l| index.get(l.id).copied()),
        })
        .collect();
    stack_input(&given)
}

// ---- the hidden column (StackTitleRepo) ----------------------------------------------------------------------------

/// What each of `ids` was written from, for those that have one.
pub fn inputs(c: &Connection, ids: &[&str]) -> rusqlite::Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    let mut st = c.prepare_cached(
        "SELECT id, stack_input FROM tasks WHERE id = ?1 AND stack_input IS NOT NULL",
    )?;
    for id in ids {
        let mut rows = st.query(params![id])?;
        if let Some(r) = rows.next()? {
            out.insert(r.get(0)?, r.get(1)?);
        }
    }
    Ok(out)
}

pub fn set_input(c: &Connection, id: &str, input: Option<&str>) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE tasks SET stack_input = ?1 WHERE id = ?2",
        params![input, id],
    )?;
    Ok(())
}

/// Open tasks that land after another (`start_from` a task, merging into none), oldest first: the stacks a start
/// looks at.
pub fn open_levels(c: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare_cached(
        "SELECT id FROM tasks WHERE kind = 'task' AND status != 'done' AND merges_into IS NULL AND start_from IS NOT NULL
            AND json_valid(start_from) AND json_extract(start_from, '$.type') = 'task' ORDER BY created_at",
    )?;
    st.query_map([], |r| r.get(0))?.collect()
}

// ---- the service ---------------------------------------------------------------------------------------------------

/// The stack fields a task holds (as its bottom, or as one before).
#[derive(Debug, Clone, Default, PartialEq)]
struct Fields {
    stack_title: Option<String>,
    stack_description: Option<String>,
    stack_pinned: bool,
    stack_input: Option<String>,
}

fn holds(t: &Task, input: Option<&str>) -> bool {
    t.stack_title.is_some() || t.stack_description.is_some() || t.stack_pinned || input.is_some()
}

fn fields_of(t: &Task, input: Option<&str>) -> Fields {
    Fields {
        stack_title: t.stack_title.clone(),
        stack_description: t.stack_description.clone(),
        stack_pinned: t.stack_pinned,
        stack_input: input.map(str::to_owned),
    }
}

fn starts_on(t: &Task) -> Option<&str> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    }
}

/// A change to one of these may change a stack's levels or what they say.
fn watched(a: &Task, b: &Task) -> bool {
    a.title != b.title
        || a.description != b.description
        || a.status != b.status
        || a.kind != b.kind
        || a.merges_into != b.merges_into
        || starts_on(a) != starts_on(b)
}

/// Trimmed, or None when blank.
fn blank(s: &str) -> Option<String> {
    let t = js_trim(s);
    (!t.is_empty()).then(|| t.to_owned())
}

/// What's scheduled and under way: stacks waiting for their pause, stacks queued to be written (with `force`),
/// writes going.
#[derive(Debug, Clone, Default)]
struct Busy {
    timers: HashSet<String>,
    queued: HashMap<String, bool>,
    writing: usize,
}

impl Busy {
    fn idle(&self) -> bool {
        self.timers.is_empty() && self.queued.is_empty() && self.writing == 0
    }
}

pub struct StackTitles {
    areas: Arc<Areas>,
    model: Arc<dyn TitleModel>,
    side_calls: SideCalls,
    timers: Mutex<HashMap<String, AbortHandle>>,
    one: tokio::sync::Mutex<()>,
    busy: watch::Sender<Busy>,
    me: Weak<StackTitles>,
}

impl StackTitles {
    pub fn new(areas: Arc<Areas>, model: Arc<dyn TitleModel>) -> Arc<StackTitles> {
        Arc::new_cyclic(|me| StackTitles {
            side_calls: SideCalls::new(areas.db.clone()),
            areas,
            model,
            timers: Mutex::default(),
            one: tokio::sync::Mutex::new(()),
            busy: watch::Sender::new(Busy::default()),
            me: me.clone(),
        })
    }

    fn get(&self, id: &str) -> Option<Task> {
        self.areas
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .ok()
            .flatten()
    }

    /// The tasks a stack of `t`'s could have: its project's (or its profile's in no project), of its profile.
    fn rows_of(&self, t: &Task) -> Vec<Task> {
        let all = self.areas.db.read(|c| -> Result<Vec<Task>, Fail> {
            match &t.project_id {
                Some(p) => huntaway_board::tasks::repo::project_tasks(c, p),
                None => {
                    let mut st = c.prepare_cached(
                        "SELECT id FROM tasks WHERE project_id IS NULL AND profile_id = ?1 AND kind = 'task' ORDER BY position, created_at",
                    )?;
                    let ids = st
                        .query_map(params![t.profile_id], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    huntaway_board::tasks::repo::get_many(c, &ids)
                }
            }
        });
        all.unwrap_or_default()
            .into_iter()
            .filter(|x| {
                x.kind == TaskKind::Task
                    && x.profile_id == t.profile_id
                    && x.project_id == t.project_id
            })
            .collect()
    }

    fn input_of(&self, id: &str) -> Option<String> {
        self.areas
            .db
            .read(|c| inputs(c, &[id]))
            .ok()
            .and_then(|mut m| m.remove(id))
    }

    fn inputs_of(&self, ids: &[&str]) -> HashMap<String, String> {
        self.areas.db.read(|c| inputs(c, ids)).unwrap_or_default()
    }

    fn set_input(&self, id: &str, input: Option<&str>) {
        if let Err(e) = self.areas.db.tx(|tx| set_input(tx, id, input)) {
            tracing::warn!(
                module = "stacks",
                "task {id}: keeping its stack's input: {e}"
            );
        }
    }

    /// Write `f` on task `id`: the task's columns, and what they were written from. The task after.
    async fn write(&self, id: &str, f: &Fields) -> Option<Task> {
        let columns = TaskColumns {
            stack_title: Some(f.stack_title.clone()),
            stack_description: Some(f.stack_description.clone()),
            stack_pinned: Some(f.stack_pinned),
            ..TaskColumns::default()
        };
        let after = self
            .areas
            .tasks_change(id, |_| Some(columns), &Actor::Board)
            .await
            .ok();
        self.set_input(id, f.stack_input.as_deref());
        after
    }

    /// Put `t`'s stack's fields on its bottom, and clear them on the stack's other tasks: the bottom's own if pinned,
    /// else the first pinned ones, else the bottom's own if it has any, else the first in landing order. A task in no
    /// stack has them cleared, and they go in `dropped` (if given), for the caller to hand to the stack split off from
    /// it. The stack's bottom, if it's in one.
    async fn settle(&self, t: &Task, dropped: Option<&mut Option<Fields>>) -> Option<Task> {
        let rows = self.rows_of(t);
        let now = rows.iter().find(|x| x.id == t.id).unwrap_or(t);
        let Some(st) = stack_of(&rows, now) else {
            let input = self.input_of(&now.id);
            if holds(now, input.as_deref()) {
                if let Some(d) = dropped {
                    *d = Some(fields_of(now, input.as_deref()));
                }
                self.write(&now.id, &Fields::default()).await;
            }
            return None;
        };
        let bottom = st.bottom.clone();
        let ids: Vec<&str> = st.levels.iter().map(|x| x.id.as_str()).collect();
        let held = self.inputs_of(&ids);
        let held_of = |x: &Task| held.get(&x.id).map(String::as_str);
        let others: Vec<Task> = st
            .levels
            .iter()
            .filter(|x| x.id != bottom.id && holds(x, held_of(x)))
            .map(|x| (*x).clone())
            .collect();
        if others.is_empty() {
            return Some(bottom);
        }
        let from = std::iter::once(&bottom)
            .chain(others.iter())
            .find(|x| x.stack_pinned)
            .or_else(|| {
                if holds(&bottom, held_of(&bottom)) {
                    Some(&bottom)
                } else {
                    others.first()
                }
            })
            .cloned();
        for x in &others {
            self.write(&x.id, &Fields::default()).await;
        }
        match from {
            Some(from) if from.id != bottom.id => {
                let f = fields_of(&from, held_of(&from));
                Some(self.write(&bottom.id, &f).await.unwrap_or(bottom))
            }
            _ => Some(bottom),
        }
    }

    /// Give stack `bottom` the fields a split dropped (see `settle`), unless it has its own. The bottom as it is then.
    async fn hand_on(&self, bottom: Task, dropped: &mut Option<Fields>) -> Task {
        let Some(f) = dropped.clone() else {
            return bottom;
        };
        if holds(&bottom, self.input_of(&bottom.id).as_deref()) {
            return bottom;
        }
        let t = self.write(&bottom.id, &f).await.unwrap_or(bottom);
        *dropped = None;
        t
    }

    async fn ask(
        &self,
        bottom: &Task,
        config: Option<&huntaway_store::rows::agent_config::AgentConfigRow>,
        text: &str,
    ) -> Option<String> {
        let answer = self.model.ask(config, STACK_TITLE, text).await;
        if let Some(spent) = &answer.spent {
            self.side_calls.record(
                Purpose::Title,
                Some(&bottom.id),
                config.map(|c| c.id.as_str()),
                spent,
            );
        }
        answer.reply.ok()
    }

    /// Write the title and description of the stack task `id` is in.
    async fn generate(&self, id: &str, force: bool) {
        let Some(t) = self.get(id) else { return };
        let Some(bottom) = self.settle(&t, None).await else {
            return;
        };
        if bottom.stack_pinned {
            return;
        }
        let rows = self.rows_of(&bottom);
        let text = {
            let Some(st) = stack_of(&rows, &bottom) else {
                return;
            };
            if !force && st.levels.iter().all(|x| x.status == Status::Done) {
                return;
            }
            stack_input_of(&rows, &st.levels)
        };
        if !force && self.input_of(&bottom.id).as_deref() == Some(text.as_str()) {
            return;
        }
        let config = self
            .areas
            .db
            .read(|c| Ok::<_, rusqlite::Error>(config_of(c, &bottom)))
            .ok()
            .flatten();
        // As title refreshes do: asked again, it answers.
        let mut got = self
            .ask(&bottom, config.as_ref(), &text)
            .await
            .and_then(|r| parse_stack_reply(&r));
        if got.is_none() {
            got = self
                .ask(&bottom, config.as_ref(), &text)
                .await
                .and_then(|r| parse_stack_reply(&r));
        }
        let Some(parsed) = got else {
            tracing::warn!(
                module = "stacks",
                "task {}: no stack title in the model's reply",
                bottom.id
            );
            return;
        };
        // Saved on the stack's bottom, if it's still that, and not pinned meanwhile; a change since has a write of
        // its own coming, from what it is by then.
        let Some(now) = self.get(&bottom.id) else {
            return;
        };
        let rows = self.rows_of(&now);
        let still = stack_of(&rows, &now).map(|s| s.bottom.id.clone());
        match still {
            None => return,
            Some(b) if b != now.id => {
                self.schedule(&b, false);
                return;
            }
            Some(_) => {}
        }
        let saved = std::sync::atomic::AtomicBool::new(false);
        let _ = self
            .areas
            .tasks_change(
                &now.id,
                |x| {
                    let ok = !x.stack_pinned;
                    saved.store(ok, std::sync::atomic::Ordering::Relaxed);
                    ok.then(|| TaskColumns {
                        stack_title: Some(Some(parsed.title.clone())),
                        stack_description: Some(parsed.description.clone()),
                        ..TaskColumns::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        if saved.load(std::sync::atomic::Ordering::Relaxed) {
            self.set_input(&now.id, Some(&text));
        }
    }

    /// Queue stack `id` to be written, one at a time; `force` even if unchanged or all done.
    fn enqueue(&self, id: &str, force: bool) {
        let mut fresh = false;
        self.busy.send_modify(|b| {
            let was = b.queued.get(id).copied();
            b.queued
                .insert(id.to_owned(), was.unwrap_or(false) || force);
            fresh = was.is_none();
        });
        if !fresh {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        let id = id.to_owned();
        tokio::spawn(async move {
            let _one = me.one.lock().await;
            let mut taken = force;
            me.busy.send_modify(|b| {
                taken = b.queued.remove(&id).unwrap_or(force);
                b.writing += 1;
            });
            me.generate(&id, taken).await;
            me.busy.send_modify(|b| b.writing -= 1);
        });
    }

    /// Write the stack whose bottom is `id` after the pause (from now), unless it's changed again by then (which
    /// starts the pause again).
    fn schedule(&self, id: &str, force: bool) {
        let due = Instant::now() + STACK_DEBOUNCE;
        self.busy.send_modify(|b| {
            b.timers.insert(id.to_owned());
        });
        let Some(me) = self.me.upgrade() else { return };
        let key = id.to_owned();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(due).await;
            // Queued before it stops waiting, so `settled` never sees it as neither.
            me.enqueue(&key, force);
            me.busy.send_modify(|b| {
                b.timers.remove(&key);
            });
            let mut timers = me.timers.lock().unwrap_or_else(|e| e.into_inner());
            timers.remove(&key);
        });
        let old = self
            .timers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), task.abort_handle());
        if let Some(old) = old {
            old.abort();
        }
    }

    /// The reactor's step for a task's change (`Change::TaskChanged`; others are ignored): settle the stacks it
    /// touches, and write their titles after the pause.
    pub async fn changed(&self, change: &Change) {
        let Change::TaskChanged { before, after, .. } = change else {
            return;
        };
        let Some(after) = after else {
            let Some(before) = before.as_deref().filter(|b| b.kind == TaskKind::Task) else {
                return;
            };
            // Deleted: the stack below it and those of the levels on it, which may each be a stack's bottom now. Its
            // fields, if it held them, go to the first of those that has none.
            let mut dropped = holds(before, None).then(|| fields_of(before, None));
            let rows = self.rows_of(before);
            let below_id = stacked_below(&rows, before).map(|l| l.id.to_owned());
            if let Some(below) = below_id.and_then(|id| self.get(&id))
                && let Some(under) = self.settle(&below, Some(&mut dropped)).await
            {
                self.schedule(&under.id, false);
            }
            let levels: Vec<Task> = stacked_on(&rows, &before.id)
                .into_iter()
                .filter(|x| stacked_below(&rows, x).is_some_and(|l| l.id == before.id))
                .cloned()
                .collect();
            for level in levels {
                if let Some(bottom) = self.settle(&level, None).await {
                    let b = self.hand_on(bottom, &mut dropped).await;
                    self.schedule(&b.id, false);
                }
            }
            return;
        };
        if after.kind != TaskKind::Task || before.as_deref().is_some_and(|b| !watched(b, after)) {
            return;
        }
        let mut dropped: Option<Fields> = None;
        // The stack it was in, if it was a level and isn't on that one now.
        let rows = self.rows_of(after);
        let was = before
            .as_deref()
            .and_then(|b| stacked_below(&rows, b).map(|l| l.id.to_owned()));
        let is = stacked_below(&rows, after).map(|l| l.id.to_owned());
        if let Some(was) = was
            && Some(&was) != is.as_ref()
            && let Some(was) = self.get(&was)
            && let Some(bottom) = self.settle(&was, Some(&mut dropped)).await
        {
            self.schedule(&bottom.id, false);
        }
        if let Some(now) = self.get(&after.id)
            && let Some(bottom) = self.settle(&now, None).await
        {
            let b = self.hand_on(bottom, &mut dropped).await;
            self.schedule(&b.id, false);
        }
    }

    /// The title and description of the stack `id` is in (any of its tasks), kept on its bottom: `title` and
    /// `description` set by hand, which pins them; `regenerate` unpins them and has the model write both again. The
    /// bottom. `NotFound` for a task that isn't there, `Invalid` for an edit that isn't one or a task in no stack.
    pub async fn update(&self, id: &str, edit: &StackEdit) -> Result<Task, Fail> {
        let t = self
            .get(id)
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))?;
        let invalid =
            |field: &str, reason: &str| Err(Fail::Error(RpcError::invalid(field, reason)));
        let regenerate = edit.regenerate == Some(true);
        let edits = edit.title.is_some() || edit.description.is_some();
        if regenerate && edits {
            return invalid(
                "regenerate",
                "give a title or description, or regenerate, not both",
            );
        }
        if !regenerate && !edits {
            return invalid("title", "give a title, a description or regenerate: true");
        }
        if edit
            .title
            .as_deref()
            .is_some_and(|s| js_trim(s).chars().count() > 200)
        {
            return invalid("title", "title: at most 200 characters");
        }
        if edit
            .description
            .as_deref()
            .is_some_and(|s| js_trim(s).chars().count() > 2000)
        {
            return invalid("description", "description: at most 2000 characters");
        }
        let Some(bottom) = self.settle(&t, None).await else {
            return invalid(
                "id",
                "the task isn't in a stack: nothing lands after it, and it lands after nothing",
            );
        };
        let columns = if regenerate {
            TaskColumns {
                stack_pinned: Some(false),
                ..TaskColumns::default()
            }
        } else {
            TaskColumns {
                stack_pinned: Some(true),
                stack_title: edit.title.as_deref().map(blank),
                stack_description: edit.description.as_deref().map(blank),
                ..TaskColumns::default()
            }
        };
        let updated = self
            .areas
            .tasks_change(&bottom.id, |_| Some(columns), &Actor::User)
            .await?;
        if regenerate {
            self.set_input(&bottom.id, None);
            self.enqueue(&bottom.id, true);
        }
        Ok(updated)
    }

    /// At a start, after a minute (in the background): the open stacks not written from what their levels say now.
    pub fn resume(&self) {
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            tokio::time::sleep(STACK_RESUME).await;
            let ids = match me.areas.db.read(open_levels) {
                Ok(ids) => ids,
                Err(e) => {
                    tracing::warn!(module = "stacks", "writing stacks' titles: {e}");
                    return;
                }
            };
            let mut bottoms = HashSet::new();
            for id in ids {
                let Some(t) = me.get(&id) else { continue };
                let rows = me.rows_of(&t);
                if let Some(st) = stack_of(&rows, &t)
                    && bottoms.insert(st.bottom.id.clone())
                {
                    me.enqueue(&st.bottom.id, false);
                }
            }
        });
    }

    /// For tests: waits until no stack waits for its pause, is queued, or is being written (move the clock past the
    /// pause first).
    pub async fn settled(&self) {
        let mut rx = self.busy.subscribe();
        let _ = rx.wait_for(Busy::idle).await;
    }
}
