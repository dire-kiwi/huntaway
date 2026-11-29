//! Task titles (agents/Titles.ts; docs/plan/07-agents.md, Titles, usage, tokens; huntaway's agent/title.ts), written
//! with the task's agent and login. A task created from a description alone starts with a placeholder while a title is
//! written ([`Titles::generate`]), and each prompt the user sends it after that re-titles it for what it's about by
//! then ([`Titles::refresh`]), unless its title was renamed by hand (`title_pinned`).
//!
//! - [`text`]: what of a reply is a title (`clean`, `is_keep`, `new_title`), `worth_asking`, which refresh is latest.
//! - [`model`]: the model call ([`model::TitleModel`]; `claude -p`, or a script in tests).
//! - [`stack`]: stack titles (agents/StackTitles.ts).
//!
//! A title's tokens are kept as a `title` side call ([`crate::tokens::side_calls`]), failed or not.

pub mod model;
pub mod stack;
pub mod text;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};

use huntaway_board::Areas;
use huntaway_board::tasks::TaskColumns;
use huntaway_platform::changes::Actor;
use huntaway_prompts::texts::misc::{TITLE_FROM_DESCRIPTION, TITLE_REFRESH, title_input};
use huntaway_protocol::contracts::{Task, TaskKind};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_threads::readers::ThreadReaders;
use rusqlite::{Connection, params};
use tokio::task::JoinHandle;

use crate::json::js_trim;
use crate::tokens::side_calls::{Purpose, SideCalls};
use model::TitleModel;
use text::{MESSAGES, RefreshTask, Refreshes, Steering, clean, is_keep, new_title, refresh_input};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The config the task's agent runs with (the old `task_claude_config`): its own, else its project's or profile's
/// first. A thread with a session and no config of its own started in Claude Code's default folder: None.
pub fn config_of(c: &Connection, task: &Task) -> Option<AgentConfigRow> {
    if let Some(id) = &task.claude_config_id {
        if let Ok(Some(own)) = agent_config::get(c, id) {
            return Some(own);
        }
    } else if task.session_id.is_some() {
        return None;
    }
    let project = match &task.project_id {
        Some(p) => huntaway_board::tasks::repo::project(c, p).ok().flatten(),
        None => None,
    };
    let first = huntaway_board::tasks::repo::configs(c, &task.profile_id, project.as_ref())
        .ok()?
        .into_iter()
        .next()?;
    agent_config::get(c, &first).ok().flatten()
}

/// The user's parts of what is queued for the task's next run (the old `queued_user_text`), joined with a blank line.
fn queued_user_text(c: &Connection, id: &str) -> rusqlite::Result<Option<String>> {
    let mut st = c.prepare_cached(
        "SELECT text FROM task_queue WHERE task_id = ?1 AND source = 'user' ORDER BY seq",
    )?;
    let texts = st
        .query_map(params![id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((!texts.is_empty()).then(|| texts.join("\n\n")))
}

pub struct Titles {
    areas: Arc<Areas>,
    readers: ThreadReaders,
    model: Arc<dyn TitleModel>,
    side_calls: SideCalls,
    refreshes: Mutex<Refreshes>,
    background: Mutex<Vec<JoinHandle<()>>>,
    me: Weak<Titles>,
}

impl Titles {
    /// Over the board's areas (the database, and `tasks_change` to save under the task's lock) and a model.
    pub fn new(areas: Arc<Areas>, model: Arc<dyn TitleModel>) -> Arc<Titles> {
        Arc::new_cyclic(|me| Titles {
            readers: ThreadReaders::new(areas.db.clone()),
            side_calls: SideCalls::new(areas.db.clone()),
            areas,
            model,
            refreshes: Mutex::default(),
            background: Mutex::default(),
            me: me.clone(),
        })
    }

    fn task(&self, id: &str) -> Option<Task> {
        self.areas
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .ok()
            .flatten()
    }

    /// Ask for a title with the task's agent and login, and keep the tokens it took (failed or not): the title, or why
    /// there is none.
    async fn ask(&self, task: &Task, system: &str, input: &str) -> Result<String, String> {
        let config = self
            .areas
            .db
            .read(|c| Ok::<_, rusqlite::Error>(config_of(c, task)))
            .ok()
            .flatten();
        let answer = self.model.ask(config.as_ref(), system, input).await;
        if let Some(spent) = &answer.spent {
            self.side_calls.record(
                Purpose::Title,
                Some(&task.id),
                config.as_ref().map(|c| c.id.as_str()),
                spent,
            );
        }
        let title = clean(&answer.reply?);
        if title.is_empty() {
            return Err(format!(
                "{} returned no title",
                config.as_ref().map_or("claude", |c| c.agent.as_str())
            ));
        }
        Ok(title)
    }

    /// Save a title written for the task, unless it's pinned, or its title has changed from `old` (if given) since it
    /// was asked for.
    async fn save(&self, id: &str, old: Option<&str>, title: String) {
        let done = self
            .areas
            .tasks_change(
                id,
                |t| {
                    if t.title_pinned || old.is_some_and(|o| t.title != o) || t.title == title {
                        return None;
                    }
                    Some(TaskColumns {
                        title: Some(title.clone()),
                        ..TaskColumns::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        match done {
            Ok(_) => {}
            Err(huntaway_board::Fail::Error(e)) if e.tag() == "NotFound" => {}
            Err(e) => tracing::warn!(module = "titles", "task {id}: saving its title: {e:?}"),
        }
    }

    /// Write `task`'s title from its description, over the title it has as this is asked (the placeholder): kept if
    /// the user renames it meanwhile, never written over a pinned one. Waits for the model; a failure is logged and
    /// leaves the title as it is.
    pub async fn generate(&self, id: &str) {
        let Some(task) = self.task(id) else { return };
        match self
            .ask(
                &task,
                TITLE_FROM_DESCRIPTION,
                &title_input(&task.description),
            )
            .await
        {
            Ok(title) => self.save(id, Some(&task.title), title).await,
            Err(reason) => {
                tracing::warn!(
                    module = "titles",
                    "task {id}: title generation failed: {reason}"
                )
            }
        }
    }

    /// `generate` in the background, then `then`: a new task's start, which waits for its title because the title
    /// names its branch and opens its agent's prompt. Returns at once.
    pub fn generate_later(&self, id: &str, then: Option<BoxFuture<'static, ()>>) {
        let Some(me) = self.me.upgrade() else { return };
        let id = id.to_owned();
        self.spawn(async move {
            me.generate(&id).await;
            if let Some(then) = then {
                then.await;
            }
        });
    }

    /// What a refresh finds: the task's new title, if it has one.
    async fn reconsider(&self, id: &str) -> Result<Option<String>, String> {
        let Some(task) = self
            .task(id)
            .filter(|t| t.kind == TaskKind::Task && !t.title_pinned)
        else {
            return Ok(None);
        };
        let replies = self
            .readers
            .user_replies(id, Some(MESSAGES))
            .map_err(|e| e.to_string())?;
        let queued = self
            .areas
            .db
            .read(|c| queued_user_text(c, id))
            .map_err(|e| e.to_string())?;
        let pending = task.steering.iter().any(|s| !s.from_agent) || queued.is_some();
        if js_trim(&task.description).is_empty() && replies.replies.is_empty() && !pending {
            return Ok(None);
        }
        let input = refresh_input(
            &RefreshTask {
                title: task.title.clone(),
                description: task.description.clone(),
                steering: task
                    .steering
                    .iter()
                    .map(|s| Steering {
                        text: s.text.clone(),
                        from_agent: s.from_agent,
                    })
                    .collect(),
                queued_user_text: queued,
            },
            &replies.replies,
            replies.since.as_deref(),
            replies.earlier as i64,
        );
        let mut reply = self.ask(&task, TITLE_REFRESH, &input).await?;
        // The model now and then explains itself instead; asked again, it answers.
        if new_title(&reply, &task.title).is_none() && !is_keep(&reply, &task.title) {
            reply = self.ask(&task, TITLE_REFRESH, &input).await?;
        }
        Ok(new_title(&reply, &task.title).filter(|t| *t != task.title))
    }

    fn begin(&self, id: &str) -> u64 {
        self.refreshes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin(id)
    }

    /// Refresh number `n` of the task: applied only if it's still the latest asked.
    async fn refresh_numbered(&self, id: &str, n: u64) {
        let found = self.reconsider(id).await;
        let latest = self
            .refreshes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .end(id, n);
        match found {
            Err(reason) => {
                tracing::warn!(
                    module = "titles",
                    "task {id}: title refresh failed: {reason}"
                )
            }
            // Over a title the board wrote meanwhile, since this one has seen the newest message; a rename by hand is
            // pinned, so it's kept.
            Ok(Some(title)) if latest => self.save(id, None, title).await,
            Ok(_) => {}
        }
    }

    /// Re-title the task for what it is about now, from its description and the messages the user has sent it: not a
    /// pinned title, and not a thread other than a code task. Of two refreshes of a task, only the latest asked is
    /// applied. Waits for the model; a failure is logged.
    pub async fn refresh(&self, id: &str) {
        let n = self.begin(id);
        self.refresh_numbered(id, n).await;
    }

    /// `refresh` in the background (numbered as it is asked, so the latest asked still wins). Returns at once.
    pub fn refresh_later(&self, id: &str) {
        let Some(me) = self.me.upgrade() else { return };
        let n = self.begin(id);
        let id = id.to_owned();
        self.spawn(async move { me.refresh_numbered(&id, n).await });
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let handle = tokio::spawn(work);
        let mut bg = self.background.lock().unwrap_or_else(|e| e.into_inner());
        bg.retain(|h| !h.is_finished());
        bg.push(handle);
    }

    /// Waits for what `generate_later` and `refresh_later` started (tests).
    pub async fn settled(&self) {
        loop {
            let handles: Vec<JoinHandle<()>> =
                std::mem::take(&mut *self.background.lock().unwrap_or_else(|e| e.into_inner()));
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }
}
