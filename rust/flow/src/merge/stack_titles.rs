//! A stack's title and description (apps/server/src/agents/StackTitles.ts, stackTitles/text.ts, StackTitleRepo.ts;
//! HA-387): what a whole stack of tasks is for (`lanes::stack_of`), kept on the stack's bottom task (`stack_title`,
//! `stack_description`, `stack_pinned`) and written by the model task titles are written by, from the levels' titles
//! and descriptions in landing order.
//!
//! - `changed` is the reactor's step for each `TaskChanged` that may change a stack: it moves the fields to the stack's
//!   bottom at once (`settle`), and has them written again after a pause of five seconds (a new change of the stack
//!   starting the pause again).
//! - They're written one at a time, and only when what they'd be written from isn't what they were last written from
//!   (the hidden `stack_input` column); never while pinned (edited by hand), nor for a stack whose tasks are all done,
//!   unless asked (`update` with `regenerate`).
//! - A deleted task's fields go to the stack's new bottom.
//!
//! The model (`TitleModel`, `SideCalls`) is R3.6's: until then the write goes through a [`StackTitleWriter`], which
//! the server gives as [`NoWriter`] (no title is written; the rest, settling and pinning, is as the TypeScript's).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::lanes::{stack_of, stacked_below, stacked_on};
use huntaway_board::tasks::repo;
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_prompts::js::trim;
use huntaway_protocol::contracts::{Status, Task, TaskKind};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use regex::Regex;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

/// The model's system prompt for a stack's title (prompts/stackTitle.ts).
pub use huntaway_prompts::texts::misc::STACK_TITLE;

/// How long a stack's levels are left to settle before it's written, and how long after a start `resume` looks.
pub const STACK_DEBOUNCE: Duration = Duration::from_secs(5);
pub const STACK_RESUME: Duration = Duration::from_secs(60);

// ---- the text (stackTitles/text.ts) ---------------------------------------------------------------------------

/// What of each level goes to the model, and how many levels.
pub const DESCRIPTION_CHARS: usize = 1000;
pub const LEVELS: usize = 30;
/// Longest title taken from a reply, in words, and longest description, in characters.
pub const MAX_WORDS: usize = 12;
pub const MAX_DESCRIPTION: usize = 400;

fn head(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_owned()
    }
}

/// What a stack's title and description are written from: its levels' titles and descriptions in landing order, each
/// marked with the level it lands after when that isn't the one before it (in a fork).
pub fn stack_input(rows: &[Task], levels: &[&Task]) -> String {
    let index: HashMap<&str, usize> = levels
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i + 1))
        .collect();
    let mut out = String::from("<stack>\n");
    if levels.len() > LEVELS {
        out += &format!("({} later tasks left out)\n", levels.len() - LEVELS);
    }
    for (i, t) in levels.iter().take(LEVELS).enumerate() {
        let after = if i > 0 {
            stacked_below(rows, t).and_then(|b| index.get(b.id).copied())
        } else {
            None
        };
        let lands = match after {
            Some(a) if a != i => format!(" lands_after=\"{a}\""),
            _ => String::new(),
        };
        out += &format!(
            "<task n=\"{}\"{lands}>\n<title>{}</title>\n",
            i + 1,
            trim(&t.title)
        );
        let d = trim(&t.description);
        if !d.is_empty() {
            out += &format!(
                "<description>\n{}\n</description>\n",
                head(d, DESCRIPTION_CHARS)
            );
        }
        out += "</task>\n";
    }
    format!("{out}</stack>")
}

/// Rust's `str::lines` as titles/text.ts has it: split on `\n` (dropping a `\r` before it), without a last empty line.
fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return vec![];
    }
    let mut out: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if s.ends_with('\n') {
        out.pop();
    }
    out
}

/// The model's reply as a title (titles/text.ts `clean`): its first non-empty line, without a heading's `#`, a
/// `Title:` label, quotes, emphasis or trailing punctuation, at most 120 characters.
pub fn clean(s: &str) -> String {
    static QUOTES: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new("^[\"'`*“”]+|[\"'`*“”]+$").expect("a regex"));
    static END: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new("[.!:;]+$").expect("a regex"));
    let line = lines(s)
        .into_iter()
        .map(trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = trim(line.trim_start_matches('#'));
    let line = trim(line.strip_prefix("Title:").unwrap_or(line));
    let line = QUOTES.replace_all(line, "");
    let line = END.replace(&line, "");
    trim(&line).chars().take(120).collect()
}

fn label(l: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(r"(?i)^[*#\s]*{name}[*\s]*:[*\s]*(.*)$")).ok()?;
    re.captures(l)
        .map(|c| c.get(1).map_or("", |m| m.as_str()).to_owned())
}

/// A title and description from the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackReply {
    pub title: String,
    pub description: Option<String>,
}

/// The title and description in a reply to the stack title prompt, if it gives a title that isn't too long.
pub fn parse_stack_reply(reply: &str) -> Option<StackReply> {
    static MARKS: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new("[*`#]+").expect("a regex"));
    static SPACES: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"\s+").expect("a regex"));
    static ENDS: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new("^[\"“]+|[\"”]+$").expect("a regex"));
    let lines: Vec<&str> = reply
        .split('\n')
        .map(trim)
        .filter(|l| !l.is_empty())
        .collect();
    let t = lines
        .iter()
        .position(|l| label(l, "title").is_some())
        .unwrap_or(0);
    let d = lines.iter().position(|l| label(l, "description").is_some());
    let title_line = lines
        .get(t)
        .map(|l| label(l, "title").unwrap_or_else(|| (*l).to_owned()))
        .unwrap_or_default();
    let rest: Vec<String> = match d {
        Some(d) => std::iter::once(label(lines[d], "description").unwrap_or_default())
            .chain(
                lines
                    .iter()
                    .enumerate()
                    .skip(d + 1)
                    .filter(|(i, _)| *i != t)
                    .map(|(_, l)| (*l).to_owned()),
            )
            .collect(),
        None => lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != t)
            .map(|(_, l)| (*l).to_owned())
            .collect(),
    };
    let name = clean(&title_line);
    let words = name.split_whitespace().count();
    if !(1..=MAX_WORDS).contains(&words) {
        return None;
    }
    let joined = rest.join(" ");
    let description = MARKS.replace_all(&joined, "");
    let description = SPACES.replace_all(&description, " ");
    let description = ENDS.replace_all(trim(&description), "").into_owned();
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

// ---- the writer -----------------------------------------------------------------------------------------------

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The title model (`TitleModel.ask` with `STACK_TITLE`, its cost recorded as a side call): the reply to `text`, as
/// the bottom's config (None: the agent's default login), or None when it couldn't answer.
pub trait StackTitleWriter: Send + Sync {
    fn ask<'a>(
        &'a self,
        bottom: &'a Task,
        config: Option<&'a AgentConfigRow>,
        text: &'a str,
    ) -> BoxFuture<'a, Option<String>>;
}

/// No title model on this host yet (R3.6): nothing is written.
pub struct NoWriter;

impl StackTitleWriter for NoWriter {
    fn ask<'a>(
        &'a self,
        _: &'a Task,
        _: Option<&'a AgentConfigRow>,
        _: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(async { None })
    }
}

// ---- the service ----------------------------------------------------------------------------------------------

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

fn start_task(t: &Task) -> Option<&str> {
    match &t.start_from {
        Some(huntaway_protocol::contracts::StartFrom::Task { task_id }) => Some(task_id),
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
        || start_task(a) != start_task(b)
}

/// Trimmed, or None when blank.
fn blank(s: &str) -> Option<String> {
    let t = trim(s);
    (!t.is_empty()).then(|| t.to_owned())
}

/// What `update` is given (`tasks.updateStack`).
#[derive(Debug, Clone, Default)]
pub struct StackEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub regenerate: bool,
}

/// What's scheduled and under way: stacks waiting for their pause, queued to be written (with `force`), writes going.
#[derive(Default)]
struct Busy {
    /// Each stack's timer and its number.
    timers: HashMap<String, (u64, JoinHandle<()>)>,
    queued: HashMap<String, bool>,
    writing: usize,
    next: u64,
}

pub struct StackTitles {
    areas: Arc<Areas>,
    writer: Arc<dyn StackTitleWriter>,
    one: Semaphore,
    busy: Mutex<Busy>,
    /// Bumped at every change of `busy`, for `settled`.
    changed: watch::Sender<u64>,
    me: Weak<StackTitles>,
}

fn invalid(field: &str, reason: &str) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

impl StackTitles {
    pub fn new(areas: Arc<Areas>, writer: Arc<dyn StackTitleWriter>) -> Arc<StackTitles> {
        Arc::new_cyclic(|me| StackTitles {
            areas,
            writer,
            one: Semaphore::new(1),
            busy: Mutex::new(Busy::default()),
            changed: watch::Sender::new(0),
            me: me.clone(),
        })
    }

    fn busy<A>(&self, f: impl FnOnce(&mut Busy) -> A) -> A {
        let a = f(&mut self.busy.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.send_modify(|n| *n += 1);
        a
    }

    /// The tasks a stack of `t`'s could have: its project's (or its profile's in no project), of its profile.
    fn rows_of(&self, t: &Task) -> Result<Vec<Task>, Fail> {
        let all = self.areas.db.read(|c| -> Result<Vec<Task>, Fail> {
            match &t.project_id {
                Some(p) => repo::project_tasks(c, p),
                None => {
                    let mut s = c.prepare(
                        "SELECT id FROM tasks WHERE project_id IS NULL AND profile_id = ?1 AND kind = 'task' \
                         ORDER BY created_at",
                    )?;
                    let ids: Vec<String> = s
                        .query_map([&t.profile_id], |r| r.get(0))?
                        .collect::<Result<_, _>>()?;
                    repo::get_many(c, &ids)
                }
            }
        })?;
        Ok(all
            .into_iter()
            .filter(|x| {
                x.kind == TaskKind::Task
                    && x.profile_id == t.profile_id
                    && x.project_id == t.project_id
            })
            .collect())
    }

    fn get(&self, id: &str) -> Result<Option<Task>, Fail> {
        self.areas.db.read(|c| repo::get(c, id))
    }

    fn input_of(&self, id: &str) -> Result<Option<String>, Fail> {
        Ok(self.areas.db.read(|c| {
            c.query_row("SELECT stack_input FROM tasks WHERE id = ?1", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
        })?)
    }

    fn set_input(&self, id: &str, input: Option<&str>) -> Result<(), Fail> {
        self.areas.db.tx(|tx| -> Result<(), Fail> {
            tx.execute(
                "UPDATE tasks SET stack_input = ?1 WHERE id = ?2",
                rusqlite::params![input, id],
            )?;
            Ok(())
        })
    }

    /// Write `f` on task `id`: the task's columns, and what they were written from. The task after.
    async fn write(&self, id: &str, f: &Fields) -> Result<Option<Task>, Fail> {
        let after = self
            .areas
            .tasks_change(
                id,
                |_| {
                    Some(TaskColumns {
                        stack_title: Some(f.stack_title.clone()),
                        stack_description: Some(f.stack_description.clone()),
                        stack_pinned: Some(f.stack_pinned),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await
            .ok();
        self.set_input(id, f.stack_input.as_deref())?;
        Ok(after)
    }

    /// Put `t`'s stack's fields on its bottom, and clear them on the stack's other tasks: the bottom's own if pinned,
    /// else the first pinned ones, else the bottom's own if it has any, else the first in landing order. A task in no
    /// stack has them cleared, and they go in `dropped` (if given), for the caller to hand to the stack split off from
    /// it. The stack's bottom, if it's in one.
    async fn settle(
        &self,
        t: &Task,
        dropped: Option<&mut Option<Fields>>,
    ) -> Result<Option<Task>, Fail> {
        let rows = self.rows_of(t)?;
        let now = rows.iter().find(|x| x.id == t.id).unwrap_or(t).clone();
        let Some(st) = stack_of(&rows, &now) else {
            let input = self.input_of(&now.id)?;
            if holds(&now, input.as_deref()) {
                if let Some(d) = dropped {
                    *d = Some(fields_of(&now, input.as_deref()));
                }
                self.write(&now.id, &Fields::default()).await?;
            }
            return Ok(None);
        };
        let bottom = st.bottom.clone();
        let mut held: HashMap<String, Option<String>> = HashMap::new();
        for x in &st.levels {
            held.insert(x.id.clone(), self.input_of(&x.id)?);
        }
        let input = |id: &str| held.get(id).cloned().flatten();
        let others: Vec<Task> = st
            .levels
            .iter()
            .filter(|x| x.id != bottom.id && holds(x, input(&x.id).as_deref()))
            .map(|x| (*x).clone())
            .collect();
        if others.is_empty() {
            return Ok(Some(bottom));
        }
        let from = std::iter::once(&bottom)
            .chain(others.iter())
            .find(|x| x.stack_pinned)
            .cloned()
            .or_else(|| holds(&bottom, input(&bottom.id).as_deref()).then(|| bottom.clone()))
            .or_else(|| others.first().cloned());
        for x in &others {
            self.write(&x.id, &Fields::default()).await?;
        }
        match from {
            Some(from) if from.id != bottom.id => {
                let f = fields_of(&from, input(&from.id).as_deref());
                Ok(Some(self.write(&bottom.id, &f).await?.unwrap_or(bottom)))
            }
            _ => Ok(Some(bottom)),
        }
    }

    /// Give stack `bottom` the fields a split dropped, unless it has its own. The bottom as it is then.
    async fn hand_on(&self, bottom: Task, dropped: &mut Option<Fields>) -> Result<Task, Fail> {
        let Some(f) = dropped.clone() else {
            return Ok(bottom);
        };
        if holds(&bottom, self.input_of(&bottom.id)?.as_deref()) {
            return Ok(bottom);
        }
        let t = self.write(&bottom.id, &f).await?.unwrap_or(bottom);
        *dropped = None;
        Ok(t)
    }

    /// The config the bottom's agent runs with (as `Titles` picks it): its own, else its project's or profile's first.
    fn config_of(&self, task: &Task) -> Result<Option<AgentConfigRow>, Fail> {
        self.areas
            .db
            .read(|c| -> Result<Option<AgentConfigRow>, Fail> {
                if let Some(id) = &task.claude_config_id {
                    if let Some(own) = agent_config::get(c, id)? {
                        return Ok(Some(own));
                    }
                } else if task.session_id.is_some() {
                    return Ok(None);
                }
                let project = match &task.project_id {
                    Some(p) => repo::project(c, p)?,
                    None => None,
                };
                let Some(first) = repo::configs(c, &task.profile_id, project.as_ref())?
                    .into_iter()
                    .next()
                else {
                    return Ok(None);
                };
                Ok(agent_config::get(c, &first)?)
            })
    }

    /// Write the title and description of the stack task `id` is in.
    async fn generate(&self, id: &str, force: bool) -> Result<(), Fail> {
        let Some(t) = self.get(id)? else {
            return Ok(());
        };
        let Some(bottom) = self.settle(&t, None).await? else {
            return Ok(());
        };
        if bottom.stack_pinned {
            return Ok(());
        }
        let rows = self.rows_of(&bottom)?;
        let Some(st) = stack_of(&rows, &bottom) else {
            return Ok(());
        };
        if !force && st.levels.iter().all(|x| x.status == Status::Done) {
            return Ok(());
        }
        let text = stack_input(&rows, &st.levels);
        if !force && self.input_of(&bottom.id)?.as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        let config = self.config_of(&bottom)?;
        // As title refreshes do: asked again, it answers.
        let mut got = None;
        for _ in 0..2 {
            let reply = self.writer.ask(&bottom, config.as_ref(), &text).await;
            got = reply.as_deref().and_then(parse_stack_reply);
            if got.is_some() {
                break;
            }
        }
        let Some(parsed) = got else {
            tracing::debug!(
                module = "titles",
                "task {}: no stack title in the model's reply",
                bottom.id
            );
            return Ok(());
        };
        // Saved on the stack's bottom, if it's still that, and not pinned meanwhile; a change since has a write of its
        // own coming, from what it is by then.
        let Some(now) = self.get(&bottom.id)? else {
            return Ok(());
        };
        let rows = self.rows_of(&now)?;
        let still = stack_of(&rows, &now).map(|s| s.bottom.id.clone());
        match still {
            None => return Ok(()),
            Some(b) if b != now.id => {
                self.schedule(&b, false);
                return Ok(());
            }
            _ => {}
        }
        let mut saved = false;
        let _ = self
            .areas
            .tasks_change(
                &now.id,
                |x| {
                    saved = !x.stack_pinned;
                    saved.then(|| TaskColumns {
                        stack_title: Some(Some(parsed.title.clone())),
                        stack_description: Some(parsed.description.clone()),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        if saved {
            self.set_input(&now.id, Some(&text))?;
        }
        Ok(())
    }

    /// Queue stack `id` to be written, one at a time; `force` even if unchanged or all done.
    fn enqueue(&self, id: &str, force: bool) {
        let fresh = self.busy(|b| {
            let was = b.queued.get(id).copied();
            b.queued
                .insert(id.to_owned(), was.unwrap_or(false) || force);
            was.is_none()
        });
        if !fresh {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        let id = id.to_owned();
        tokio::spawn(async move {
            let Ok(_permit) = me.one.acquire().await else {
                return;
            };
            let f = me.busy(|b| {
                let taken = b.queued.remove(&id).unwrap_or(force);
                b.writing += 1;
                taken
            });
            if let Err(e) = me.generate(&id, f).await {
                tracing::warn!(
                    module = "titles",
                    "task {id}: writing its stack's title failed: {e:?}"
                );
            }
            me.busy(|b| b.writing -= 1);
        });
    }

    /// Write the stack whose bottom is `id` after the pause (from now), unless it's changed again by then (which starts
    /// the pause again).
    fn schedule(&self, id: &str, force: bool) {
        let Some(me) = self.me.upgrade() else { return };
        let due = tokio::time::Instant::now() + STACK_DEBOUNCE;
        let key = id.to_owned();
        self.busy(|b| {
            b.next += 1;
            let n = b.next;
            let timer = tokio::spawn({
                let me = me.clone();
                let key = key.clone();
                async move {
                    tokio::time::sleep_until(due).await;
                    // Queued before it stops waiting, so `settled` never sees it as neither.
                    me.enqueue(&key, force);
                    me.busy(|b| {
                        if b.timers.get(&key).is_some_and(|(m, _)| *m == n) {
                            b.timers.remove(&key);
                        }
                    });
                }
            });
            if let Some((_, old)) = b.timers.insert(key.clone(), (n, timer)) {
                old.abort();
            }
        });
    }

    /// The reactor's step for a task's change: settle the stacks it touches, and write their titles after the pause.
    pub async fn changed(&self, before: Option<&Task>, after: Option<&Task>) {
        if let Err(e) = self.changed_(before, after).await {
            tracing::warn!(module = "titles", "settling a stack's title: {e:?}");
        }
    }

    async fn changed_(&self, before: Option<&Task>, after: Option<&Task>) -> Result<(), Fail> {
        let Some(after) = after else {
            let Some(before) = before.filter(|b| b.kind == TaskKind::Task) else {
                return Ok(());
            };
            // Deleted: the stack below it and those of the levels on it, which may each be a stack's bottom now. Its
            // fields, if it held them, go to the first of those that has none, and so do the bottom's below it.
            let mut dropped = holds(before, None).then(|| fields_of(before, None));
            let rows = self.rows_of(before)?;
            let below_id = stacked_below(&rows, before).map(|l| l.id.to_owned());
            let below = match below_id {
                Some(b) => self.get(&b)?,
                None => None,
            };
            if let Some(below) = below
                && let Some(under) = self.settle(&below, Some(&mut dropped)).await?
            {
                self.schedule(&under.id, false);
            }
            let levels: Vec<Task> = stacked_on(&rows, &before.id)
                .into_iter()
                .filter(|x| stacked_below(&rows, x).map(|l| l.id) == Some(before.id.as_str()))
                .cloned()
                .collect();
            for level in levels {
                if let Some(bottom) = self.settle(&level, None).await? {
                    let b = self.hand_on(bottom, &mut dropped).await?;
                    self.schedule(&b.id, false);
                }
            }
            return Ok(());
        };
        if after.kind != TaskKind::Task || before.is_some_and(|b| !watched(b, after)) {
            return Ok(());
        }
        let mut dropped: Option<Fields> = None;
        // The stack it was in, if it was a level and isn't on that one now.
        let rows = self.rows_of(after)?;
        let was = before.and_then(|b| stacked_below(&rows, b).map(|l| l.id.to_owned()));
        let is = stacked_below(&rows, after).map(|l| l.id.to_owned());
        if let Some(was) = was
            && Some(&was) != is.as_ref()
            && let Some(was) = self.get(&was)?
            && let Some(bottom) = self.settle(&was, Some(&mut dropped)).await?
        {
            self.schedule(&bottom.id, false);
        }
        if let Some(now) = self.get(&after.id)?
            && let Some(bottom) = self.settle(&now, None).await?
        {
            let b = self.hand_on(bottom, &mut dropped).await?;
            self.schedule(&b.id, false);
        }
        Ok(())
    }

    /// The title and description of the stack `id` is in (any of its tasks), kept on its bottom: `title` and
    /// `description` set by hand, which pins them; `regenerate` unpins them and has the model write both again. The
    /// bottom. Errors are the RPC's: `NotFound`, or `Invalid` (`StackInvalid`'s field and reason).
    pub async fn update(&self, id: &str, edit: &StackEdit) -> Result<Task, Fail> {
        let t = self
            .get(id)?
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))?;
        let edits = edit.title.is_some() || edit.description.is_some();
        if edit.regenerate && edits {
            return Err(invalid(
                "regenerate",
                "give a title or description, or regenerate, not both",
            ));
        }
        if !edit.regenerate && !edits {
            return Err(invalid(
                "title",
                "give a title, a description or regenerate: true",
            ));
        }
        if edit
            .title
            .as_deref()
            .is_some_and(|x| trim(x).chars().count() > 200)
        {
            return Err(invalid("title", "title: at most 200 characters"));
        }
        if edit
            .description
            .as_deref()
            .is_some_and(|x| trim(x).chars().count() > 2000)
        {
            return Err(invalid(
                "description",
                "description: at most 2000 characters",
            ));
        }
        let Some(bottom) = self.settle(&t, None).await? else {
            return Err(invalid(
                "id",
                "the task isn't in a stack: nothing lands after it, and it lands after nothing",
            ));
        };
        let columns = if edit.regenerate {
            TaskColumns {
                stack_pinned: Some(false),
                ..Default::default()
            }
        } else {
            TaskColumns {
                stack_pinned: Some(true),
                stack_title: edit.title.as_deref().map(blank),
                stack_description: edit.description.as_deref().map(blank),
                ..Default::default()
            }
        };
        let updated = self
            .areas
            .tasks_change(&bottom.id, |_| Some(columns), &Actor::User)
            .await?;
        if edit.regenerate {
            self.set_input(&bottom.id, None)?;
            self.enqueue(&bottom.id, true);
        }
        Ok(updated)
    }

    /// At a start, after a minute (in the background): the open stacks not written from what their levels say now.
    pub fn resume(&self) {
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            tokio::time::sleep(STACK_RESUME).await;
            let open = me.areas.db.read(|c| -> rusqlite::Result<Vec<String>> {
                let mut s = c.prepare(
                    "SELECT id FROM tasks WHERE kind = 'task' AND status != 'done' AND merges_into IS NULL \
                     AND start_from IS NOT NULL AND json_valid(start_from) AND json_extract(start_from, '$.type') = 'task' \
                     ORDER BY created_at",
                )?;
                s.query_map([], |r| r.get(0))?.collect()
            });
            let open = match open {
                Ok(o) => o,
                Err(e) => {
                    tracing::warn!(module = "titles", "writing stacks' titles: {e}");
                    return;
                }
            };
            let mut bottoms = HashSet::new();
            for id in open {
                let Ok(Some(t)) = me.get(&id) else { continue };
                let Ok(rows) = me.rows_of(&t) else { continue };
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
        let mut rx = self.changed.subscribe();
        loop {
            let idle = {
                let b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
                b.timers.is_empty() && b.queued.is_empty() && b.writing == 0
            };
            if idle {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(title: &str, description: Option<&str>) -> Option<StackReply> {
        Some(StackReply {
            title: title.into(),
            description: description.map(str::to_owned),
        })
    }

    #[test]
    fn replies_give_a_title_and_a_description() {
        assert_eq!(
            parse_stack_reply("Title: Ship sessions\nDescription: Login on sessions."),
            r("Ship sessions", Some("Login on sessions."))
        );
        assert_eq!(
            parse_stack_reply(
                "**Title:** \"Ship sessions.\"\n\n**Description:** Login on sessions.\nThen logout."
            ),
            r("Ship sessions", Some("Login on sessions. Then logout."))
        );
        assert_eq!(
            parse_stack_reply("Description: Login on sessions.\nTitle: Ship sessions"),
            r("Ship sessions", Some("Login on sessions."))
        );
        assert_eq!(
            parse_stack_reply("Ship sessions\nLogin on sessions."),
            r("Ship sessions", Some("Login on sessions."))
        );
        assert_eq!(
            parse_stack_reply("Title: Ship sessions"),
            r("Ship sessions", None)
        );
        assert_eq!(parse_stack_reply(""), None);
        assert_eq!(
            parse_stack_reply(
                "Title: one two three four five six seven eight nine ten eleven twelve thirteen\nDescription: x"
            ),
            None
        );
        assert_eq!(
            parse_stack_reply(&format!("Title: T\nDescription: {}", "x".repeat(1000)))
                .and_then(|r| r.description)
                .map(|d| d.chars().count()),
            Some(401)
        );
    }
}
