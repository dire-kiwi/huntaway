//! Checkpoints of a task's worktree (apps/server/src/git/Checkpoints.ts; docs/plan/06-server.md, Git; inventory 04,
//! section 2.9), to see what each of its agent's turns changed and to rewind the task to before one of them.
//!
//! A checkpoint is a commit of everything in the worktree that git doesn't ignore (tracked files as they are on disk,
//! and untracked ones), whose parent is the worktree's HEAD then, kept under `refs/huntaway/checkpoints/<task>/<n>`
//! with its row in `checkpoints`: the TypeScript's refs and rows, so either host reads the other's. It's made with a
//! scratch index, `git add -A`, `write-tree` and `commit-tree`, so the worktree's index, branch and stashes are never
//! touched. One is taken before each run starts when the files or HEAD have changed since the last one, and one when
//! each of the agent's turns ends, stopped and failed ones too. Only tasks with a worktree of their own get them. A
//! turn's message is its thread write number (`runs.write_no`).
//!
//! Captures, rewinds and dropping a task's checkpoints run one at a time per task, in the order they were asked for: a
//! worker task per task that has jobs, which goes once they're done.

pub mod changed;
pub mod conversation;
pub mod model;
pub mod restore;
pub mod tools;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};

use huntaway_platform::changes::Actor;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::lit;
use huntaway_protocol::errors::ConflictReason;
use huntaway_protocol::rpc::checkpoints::{
    RewindResult, RewindResultBranch, RewindResultMessage, Turn, TurnConversation,
    TurnConversationNotOk, TurnConversationOk, TurnDiff, TurnRewind, TurnRewindNotOk, TurnRewindOk,
    TurnStats as WireStats, TurnStatus as WireStatus, Turns, TurnsAvailable, TurnsNotAvailable,
};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::agent_config;
use huntaway_store::rows::checkpoint::{
    self, CheckpointKind, CheckpointRow, TurnStats, TurnStatus, UserMessage,
};
use huntaway_store::rows::json::{Agent, DocumentLabel, Rewind, TaskKind, TaskType, WorktreeState};
use huntaway_store::rows::task::TaskRow;

use crate::board::{Board, Level, Reads, TaskColumns, TaskNotFound};
use crate::changes::{utf16_len, utf16_slice};
use crate::git::Git;
use crate::paths::expand_home;
use changed::{brought_in, names, numstat, turn_stats, without_files};
use conversation::{Convo, conversation};
use model::{CheckpointError, MAX_CHECKPOINTS, MAX_DIFF, Snap, ref_name, ref_prefix};
use restore::{restore, unstaged};
use tools::{Tools, head, output_lines, snapshot, text};

/// What a turn's checkpoint reads of its run (a `runs` row has it).
#[derive(Debug, Clone)]
pub struct TurnRun {
    pub id: String,
    pub task_id: String,
    pub kind: String,
    /// The thread write its turn started with; None for a turn the agent started by itself.
    pub write_no: Option<i64>,
    /// Its place in the agent's conversation.
    pub agent_at: Option<String>,
}

/// What a run's start checkpoint and the plan rule read of a run.
#[derive(Debug, Clone)]
pub struct StartedRun {
    pub id: String,
    pub kind: String,
    pub created_at: String,
}

/// What a rewind did: the wire's answer but its task (the server's to write as the wire's), and the task after.
#[derive(Debug, Clone)]
pub struct Rewound {
    /// `task` is None: the server fills it in from [`Rewound::task`].
    pub result: RewindResult,
    pub task: TaskRow,
}

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The text a message starts with, for a turn's label.
fn label(m: &UserMessage) -> String {
    let t = crate::changes::js_trim(m.user_text.as_deref().unwrap_or(&m.text));
    if utf16_len(t) > 300 {
        format!("{}…", utf16_slice(t, 0, 299))
    } else {
        t.to_owned()
    }
}

fn plural(n: i64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The git states in which a rewind waits for the user: a merge, rebase, cherry-pick or revert in progress.
const IN_PROGRESS: [&str; 5] = [
    "MERGE_HEAD",
    "rebase-merge",
    "rebase-apply",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
];

fn db_failed(e: huntaway_store::Error) -> CheckpointError {
    CheckpointError::failed(format!("database: {e}"))
}

fn wire_rewind(r: &Rewind) -> huntaway_protocol::contracts::Rewind {
    huntaway_protocol::contracts::Rewind {
        turn: r.turn,
        message_id: r.message_id,
        session: r.session.clone(),
        resume_at: r.resume_at.clone(),
        before_turn: r.before_turn.clone(),
    }
}

fn wire_agent(a: Agent) -> huntaway_protocol::contracts::Agent {
    match a {
        Agent::Claude => huntaway_protocol::contracts::Agent::Claude,
        Agent::Codex => huntaway_protocol::contracts::Agent::Codex,
        Agent::Acp => huntaway_protocol::contracts::Agent::Acp,
    }
}

fn wire_stats(s: &TurnStats) -> WireStats {
    WireStats {
        files: s.files,
        additions: s.additions,
        deletions: s.deletions,
        excluded: s.excluded.clone(),
        excluded_count: s.excluded_count,
    }
}

fn wire_status(s: TurnStatus) -> WireStatus {
    match s {
        TurnStatus::Done => WireStatus::Done,
        TurnStatus::Stopped => WireStatus::Stopped,
        TurnStatus::Failed => WireStatus::Failed,
    }
}

pub struct Checkpoints {
    t: Tools,
    git: Git,
    db: Arc<Db>,
    reads: Reads,
    board: Arc<dyn Board>,
    /// The home `~` in a task's folders stands for.
    home: String,
    /// The data folder (a task's `work_dir` is under it, its documents in `documents/<task>`).
    data_root: String,
    /// Checkpoints a task keeps ([`MAX_CHECKPOINTS`]); tests lower it.
    cap: i64,
    /// Each task's jobs not yet taken; a task has an entry while its worker runs.
    pending: Mutex<HashMap<String, VecDeque<Job>>>,
    me: Weak<Checkpoints>,
}

impl Checkpoints {
    pub fn new(
        git: Git,
        db: Arc<Db>,
        board: Arc<dyn Board>,
        home: impl Into<String>,
        data_root: impl Into<String>,
    ) -> Arc<Checkpoints> {
        Checkpoints::with_cap(git, db, board, home, data_root, MAX_CHECKPOINTS)
    }

    /// With a cap of `cap` checkpoints a task (`CheckpointCap`).
    pub fn with_cap(
        git: Git,
        db: Arc<Db>,
        board: Arc<dyn Board>,
        home: impl Into<String>,
        data_root: impl Into<String>,
        cap: i64,
    ) -> Arc<Checkpoints> {
        let home = home.into();
        let data_root = data_root.into();
        Arc::new_cyclic(|me| Checkpoints {
            t: Tools { git: git.clone() },
            git,
            reads: Reads::new(db.clone()),
            db,
            board,
            home,
            data_root,
            cap,
            pending: Mutex::new(HashMap::new()),
            me: me.clone(),
        })
    }

    fn this(&self) -> Arc<Checkpoints> {
        self.me
            .upgrade()
            .expect("the checkpoints are there while they're used")
    }

    // ---- the queue ----

    /// Run `job` after the task's jobs asked for before it.
    fn enqueue(&self, task: &str, job: Job) {
        let first = {
            let mut all = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            match all.get_mut(task) {
                Some(queue) => {
                    queue.push_back(job);
                    false
                }
                None => {
                    all.insert(task.to_owned(), VecDeque::from([job]));
                    true
                }
            }
        };
        if first {
            let me = self.this();
            let task = task.to_owned();
            tokio::spawn(async move {
                loop {
                    let job = {
                        let mut all = me.pending.lock().unwrap_or_else(|e| e.into_inner());
                        let next = all.get_mut(&task).and_then(VecDeque::pop_front);
                        if next.is_none() {
                            all.remove(&task);
                        }
                        next
                    };
                    match job {
                        Some(job) => job.await,
                        None => return,
                    }
                }
            });
        }
    }

    /// Run `work` in the task's queue and wait for it.
    async fn queued<A: Send + 'static>(
        &self,
        task: &str,
        work: impl Future<Output = A> + Send + 'static,
    ) -> A {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.enqueue(
            task,
            Box::pin(async move {
                let _ = tx.send(work.await);
            }),
        );
        rx.await.expect("a queued job runs to its end")
    }

    // ---- worktrees ----

    fn expand(&self, path: &str) -> String {
        expand_home(path, &self.home)
    }

    /// The folder a task works in instead of a worktree (a documents-only or scratch task's, or a pen's thread's).
    fn work_dir(&self, task: &TaskRow) -> Option<String> {
        if task.kind != TaskKind::Task {
            return None;
        }
        match &task.work_dir {
            Some(d) if !d.starts_with('~') && !d.starts_with('/') => {
                Some(format!("{}/{d}", self.data_root))
            }
            Some(d) => Some(self.expand(d)),
            // HE-127: a learning subject's thread works in its own folder too.
            None => matches!(
                task.task_type,
                Some(TaskType::Scratch | TaskType::Pen | TaskType::Learning)
            )
            .then(|| format!("{}/documents/{}", self.data_root, task.id)),
        }
    }

    /// The worktree a task's checkpoints are of: its own, once it's set up. Not a review thread's (it works in its
    /// task's) nor a document's or scratch task's (they work in folders of their own).
    fn own_worktree(&self, task: &TaskRow) -> Option<String> {
        if task.kind != TaskKind::Task
            || !task.use_worktree
            || task.worktree_state != WorktreeState::Ready
            || self.work_dir(task).is_some()
        {
            return None;
        }
        let path = self.expand(task.worktree_path.as_deref()?);
        std::path::Path::new(&path).is_dir().then_some(path)
    }

    /// The top of a task's own worktree, if it has one that's ready.
    async fn worktree_top(&self, task: &TaskRow) -> Option<String> {
        let wt = self.own_worktree(task)?;
        let o = self
            .t
            .run0(&wt, &["rev-parse", "--show-toplevel"])
            .await
            .ok()?;
        o.ok.then(|| text(&o.stdout))
    }

    fn load(&self, id: &str) -> Result<TaskRow, TaskNotFound> {
        self.reads
            .task(id)
            .ok_or_else(|| TaskNotFound { id: id.to_owned() })
    }

    /// Whether a run of `task` takes checkpoints.
    fn wanted(&self, task: &TaskRow, kind: &str) -> Option<String> {
        if kind == "compact" {
            None
        } else {
            self.own_worktree(task)
        }
    }

    fn list(&self, task: &str) -> Result<Vec<CheckpointRow>, CheckpointError> {
        self.db
            .read(|c| checkpoint::list(c, task))
            .map_err(db_failed)
    }

    fn latest(&self, task: &str) -> Result<Option<CheckpointRow>, CheckpointError> {
        self.db
            .read(|c| checkpoint::latest(c, task))
            .map_err(db_failed)
    }

    fn emit_changed(&self, task: &str) {
        self.db.events().emit(
            "checkpoints",
            [("task_id".to_owned(), serde_json::json!(task))],
        );
    }

    // ---- keeping ----

    /// Store `snap` as the task's next checkpoint: its ref, then its row.
    async fn keep(
        &self,
        task: &str,
        top: &str,
        snap: &Snap,
        make: impl FnOnce(i64) -> CheckpointRow,
    ) -> Result<CheckpointRow, CheckpointError> {
        let n = self
            .db
            .read(|c| checkpoint::next_n(c, task))
            .map_err(db_failed)?;
        let name = ref_name(task, n);
        self.t.ok0(top, &["update-ref", &name, &snap.sha]).await?;
        let c = make(n);
        if let Err(e) = self.db.tx(|tx| checkpoint::insert(tx, task, &c)) {
            let _ = self.t.run0(top, &["update-ref", "-d", &name]).await;
            return Err(db_failed(e));
        }
        Ok(c)
    }

    /// Drop the task's oldest checkpoints past the cap.
    async fn prune(&self, task: &str, top: &str) -> Result<(), CheckpointError> {
        let old = self
            .db
            .read(|c| checkpoint::beyond(c, task, self.cap))
            .map_err(db_failed)?;
        if old.is_empty() {
            return Ok(());
        }
        let stdin: String = old
            .iter()
            .map(|&n| format!("delete {}\n", ref_name(task, n)))
            .collect();
        self.t
            .ok(
                top,
                &["update-ref", "--stdin"],
                &vec![],
                Some(stdin.into_bytes()),
            )
            .await?;
        self.db
            .tx(|tx| checkpoint::remove(tx, task, &old))
            .map_err(db_failed)
    }

    /// The top of the task's own worktree, which it must have.
    async fn require_top(&self, id: &str) -> Result<String, CheckpointError> {
        let task = self.load(id)?;
        self.worktree_top(&task)
            .await
            .ok_or_else(|| CheckpointError::failed("no worktree"))
    }

    /// Before a run of `task` starts (its worktree set up): a checkpoint, if the files or HEAD changed since the last
    /// one.
    pub async fn before_run(&self, task: &TaskRow, run: &StartedRun) {
        if self.wanted(task, &run.kind).is_none() {
            return;
        }
        let me = self.this();
        let id = task.id.clone();
        let session = task.session_id.clone();
        let run_id = run.id.clone();
        let done = self
            .queued(&task.id, async move {
                let top = me.require_top(&id).await?;
                let last = me.latest(&id)?;
                let snap = snapshot(&me.t, &top, last.as_ref()).await?;
                let changed = last
                    .as_ref()
                    .is_none_or(|l| l.tree != snap.tree || l.head != snap.head);
                if changed {
                    let at = now_timestamp();
                    me.keep(&id, &top, &snap, |n| {
                        let mut c = CheckpointRow::new(
                            n,
                            CheckpointKind::Start,
                            &snap.sha,
                            &snap.tree,
                            snap.head.clone(),
                            at,
                        );
                        c.run_id = Some(run_id);
                        c.session = session;
                        c
                    })
                    .await?;
                    me.prune(&id, &top).await?;
                }
                Ok::<_, CheckpointError>(())
            })
            .await;
        if let Err(e) = done {
            tracing::warn!(
                module = "git",
                "task={} couldn't take a checkpoint before the run: {e}",
                task.id
            );
        }
    }

    /// One of the agent's turns ended: a checkpoint of what it left, taken in the background after those asked for
    /// before.
    pub fn after_turn(&self, run: &TurnRun, status: TurnStatus) {
        let Some(task) = self.reads.task(&run.task_id) else {
            return;
        };
        if self.wanted(&task, &run.kind).is_none() {
            return;
        }
        // The session as the turn left it, read when it ended.
        let session = task.session_id.clone();
        let me = self.this();
        let run = run.clone();
        let id = task.id.clone();
        self.enqueue(
            &task.id,
            Box::pin(async move {
                let work = async {
                    let top = me.require_top(&id).await?;
                    let before = me.latest(&id)?;
                    let snap = snapshot(&me.t, &top, before.as_ref()).await?;
                    let stats = match &before {
                        None => None,
                        Some(b) => match turn_stats(&me.t, &top, b, &snap).await {
                            Ok(s) => Some(s),
                            Err(e) => {
                                tracing::warn!(
                                    module = "git",
                                    "task={id} couldn't count a turn's changes: {e}"
                                );
                                None
                            }
                        },
                    };
                    let turn = me
                        .db
                        .read(|c| checkpoint::next_turn(c, &id))
                        .map_err(db_failed)?;
                    let at = now_timestamp();
                    me.keep(&id, &top, &snap, |n| {
                        let mut c = CheckpointRow::new(
                            n,
                            CheckpointKind::Turn,
                            &snap.sha,
                            &snap.tree,
                            snap.head.clone(),
                            at,
                        );
                        c.before_n = before.as_ref().map(|b| b.n);
                        c.run_id = Some(run.id.clone());
                        c.turn = Some(turn);
                        c.write_no = run.write_no;
                        c.status = Some(status);
                        c.session = session;
                        c.agent_at = run.agent_at.clone();
                        c.stats = stats;
                        c
                    })
                    .await?;
                    me.prune(&id, &top).await?;
                    me.emit_changed(&id);
                    Ok::<_, CheckpointError>(())
                };
                if let Err(e) = work.await {
                    tracing::warn!(
                        module = "git",
                        "task={id} couldn't take a checkpoint after a turn: {e}"
                    );
                }
            }),
        );
    }

    /// Drop the task's checkpoints, refs and rows (its worktree at `repo` is going), after any being taken.
    pub async fn forget(&self, task: &str, dir: &str) {
        let me = self.this();
        let id = task.to_owned();
        let dir = dir.to_owned();
        let done = self
            .queued(task, async move {
                let refs =
                    me.t.ok0(
                        &dir,
                        &[
                            "for-each-ref",
                            "--format=delete %(refname)",
                            &ref_prefix(&id),
                        ],
                    )
                    .await?;
                if !refs.is_empty() {
                    me.t.ok(&dir, &["update-ref", "--stdin"], &vec![], Some(refs))
                        .await?;
                }
                me.db
                    .tx(|tx| checkpoint::remove_all(tx, &id))
                    .map_err(db_failed)
            })
            .await;
        if let Err(e) = done {
            tracing::warn!(
                module = "git",
                "task={task} couldn't drop the task's checkpoints: {e}"
            );
        }
    }

    /// A task's checkpoints once those asked for are taken (tests, and what waits for them).
    pub async fn settled(&self, task: &str) -> Vec<CheckpointRow> {
        let me = self.this();
        let id = task.to_owned();
        self.queued(task, async move { me.list(&id).unwrap_or_default() })
            .await
    }

    /// Whether run `run` of `task` wrote or revised only its plan (HA-198): it has the plan label, published its plan
    /// (a docs `publish_document` call, HE-122) and created no tasks, and works in a folder of its own, or in a
    /// worktree whose files and HEAD none of its turns changed (once their checkpoints are taken). False when that
    /// can't be told.
    pub async fn plan_only(&self, task: &TaskRow, run: &StartedRun) -> bool {
        if task.kind != TaskKind::Task
            || run.kind != "prompt"
            || !task.labels.contains(&DocumentLabel::Plan)
        {
            return false;
        }
        let published = self
            .db
            .read(|c| checkpoint::published_since(c, &task.id, &run.created_at))
            .unwrap_or(false);
        let created = self
            .db
            .read(|c| checkpoint::created_tasks_since(c, &task.id, &run.created_at))
            .unwrap_or(true);
        if !published || created {
            return false;
        }
        // A task that works in its own folder has no code to change; one in its project's repository has no
        // checkpoints.
        if self.work_dir(task).is_some() {
            return true;
        }
        if self.own_worktree(task).is_none() {
            return false;
        }
        let all = self.settled(&task.id).await;
        let theirs: Vec<&CheckpointRow> = all
            .iter()
            .filter(|c| {
                c.kind == CheckpointKind::Turn && c.run_id.as_deref() == Some(run.id.as_str())
            })
            .collect();
        if theirs.is_empty() {
            return false;
        }
        theirs.iter().all(|c| {
            let before = all.iter().find(|b| Some(b.n) == c.before_n);
            c.stats.as_ref().is_some_and(|s| s.files == 0)
                && before.is_some_and(|b| b.head == c.head)
        })
    }

    // ---- reading ----

    /// The agent the task runs on (its config's), Claude Code's without one.
    fn agent_of(&self, task: &TaskRow) -> Agent {
        let Some(id) = &task.claude_config_id else {
            return Agent::Claude;
        };
        self.db
            .read(|c| agent_config::get(c, id))
            .ok()
            .flatten()
            .map(|cfg| cfg.agent)
            .unwrap_or(Agent::Claude)
    }

    fn first_user_message(&self, task: &str) -> Option<i64> {
        self.db
            .read(|c| checkpoint::first_user_message(c, task))
            .ok()
            .flatten()
    }

    fn user_message(&self, task: &str, n: i64) -> Option<UserMessage> {
        self.db
            .read(|c| checkpoint::user_message(c, task, n))
            .ok()
            .flatten()
    }

    /// The checkpoints whose refs are still there.
    async fn refs_of(&self, task: &str, top: &str) -> HashSet<i64> {
        let mut have = HashSet::new();
        let Ok(o) = self
            .t
            .run0(
                top,
                &[
                    "for-each-ref",
                    "--format=%(refname:lstrip=-1)",
                    &ref_prefix(task),
                ],
            )
            .await
        else {
            return have;
        };
        for l in output_lines(&o.stdout) {
            let l = crate::changes::js_trim(&l);
            let digits = l.strip_prefix(['+', '-']).unwrap_or(l);
            if !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && let Ok(n) = l.parse::<i64>()
            {
                have.insert(n);
            }
        }
        have
    }

    /// The task's turns with checkpoints, what each changed, and whether each can be rewound to.
    pub async fn turns(&self, id: &str) -> Result<Turns, CheckpointError> {
        let task = self.load(id)?;
        let Some(top) = self.worktree_top(&task).await else {
            let reason = if task.use_worktree {
                "the task's worktree isn't set up"
            } else {
                "the task works in its project's repository, not a worktree of its own"
            };
            return Ok(Turns::NotAvailable(TurnsNotAvailable {
                available: lit::False,
                reason: reason.into(),
                turns: vec![],
                rewind: task.rewind.as_ref().map(wire_rewind),
            }));
        };
        let rows = self.list(id)?;
        let have = self.refs_of(id, &top).await;
        let mut messages: HashMap<i64, UserMessage> = HashMap::new();
        for r in &rows {
            let Some(w) = r.write_no else { continue };
            if messages.contains_key(&w) {
                continue;
            }
            if let Some(m) = self.user_message(id, w) {
                messages.insert(w, m);
            }
        }
        let first = self.first_user_message(id);
        let agent = self.agent_of(&task);
        let mut list = Vec::new();
        for r in &rows {
            if r.kind != CheckpointKind::Turn {
                continue;
            }
            let before = r
                .before_n
                .filter(|b| have.contains(b) && rows.iter().any(|x| x.n == *b));
            let m = r.write_no.and_then(|w| messages.get(&w));
            let files = if task.running {
                Some("the agent is running")
            } else if r.stale > 0 {
                Some("a rewind has gone back to before this turn")
            } else if before.is_none() {
                Some("there's no checkpoint from before this turn")
            } else if r.write_no.is_none() {
                Some("the message this turn started with isn't known")
            } else {
                None
            };
            let c = conversation(task.session_id.as_deref(), &rows, r, agent, first);
            let round = m.and_then(|m| m.review_round);
            list.push(Turn {
                turn: r.turn.unwrap_or(0),
                n: r.n,
                before_n: before,
                run_id: r.run_id.clone(),
                message_id: r.write_no,
                text: m.map(label).unwrap_or_default(),
                auto: m.is_some_and(|m| m.auto == Some(true)),
                review_round: round
                    .filter(|r| r.fract() == 0.0 && r.is_finite() && *r >= 0.0)
                    .map(|r| r as i64),
                status: r.status.map(wire_status),
                stale: r.stale > 0,
                at: r.created_at.clone(),
                head: r.head.clone(),
                before_head: before
                    .and_then(|b| rows.iter().find(|x| x.n == b))
                    .and_then(|x| x.head.clone()),
                stats: r.stats.as_ref().map(wire_stats),
                diff: before.is_some() && have.contains(&r.n),
                rewind: match files {
                    Some(reason) => TurnRewind::NotOk(TurnRewindNotOk {
                        ok: lit::False,
                        reason: reason.into(),
                    }),
                    None => TurnRewind::Ok(TurnRewindOk {
                        ok: lit::True,
                        conversation: match c {
                            Ok(c) => TurnConversation::Ok(TurnConversationOk {
                                ok: lit::True,
                                fresh: c == Convo::Fresh,
                            }),
                            Err(reason) => TurnConversation::NotOk(TurnConversationNotOk {
                                ok: lit::False,
                                reason,
                            }),
                        },
                    }),
                },
            });
        }
        Ok(Turns::Available(TurnsAvailable {
            available: lit::True,
            turns: list,
            head: head(&self.t, &top).await,
            rewind: task.rewind.as_ref().map(wire_rewind),
            agent: wire_agent(agent),
        }))
    }

    /// Fails unless checkpoint `c`'s ref still names its commit.
    async fn still_there(
        &self,
        task: &str,
        top: &str,
        c: &CheckpointRow,
        detail: &str,
    ) -> Result<(), CheckpointError> {
        let spec = format!("{}^{{commit}}", ref_name(task, c.n));
        let o = self
            .t
            .run0(top, &["rev-parse", "-q", "--verify", &spec])
            .await
            .ok();
        match o {
            Some(o) if o.ok && text(&o.stdout) == c.sha => Ok(()),
            _ => Err(CheckpointError::refused(
                ConflictReason::ChangedMeanwhile,
                detail,
            )),
        }
    }

    /// The changes from checkpoint `from` to `to`, without the files git brought in.
    pub async fn turn_diff(
        &self,
        id: &str,
        from_n: i64,
        to_n: i64,
    ) -> Result<TurnDiff, CheckpointError> {
        let task = self.load(id)?;
        let Some(top) = self.worktree_top(&task).await else {
            return Err(CheckpointError::invalid(
                "task_id",
                "the task has no worktree",
            ));
        };
        let rows = self.list(id)?;
        let find = |n: i64| {
            rows.iter()
                .find(|r| r.n == n)
                .ok_or(CheckpointError::NotFound(n))
        };
        let from = find(from_n)?;
        let to = find(to_n)?;
        for c in [from, to] {
            self.still_there(
                id,
                &top,
                c,
                &format!("checkpoint {} is gone from the repository", c.n),
            )
            .await?;
        }
        let excluded = brought_in(
            &self.t,
            &top,
            from.head.as_deref(),
            to.head.as_deref(),
            &to.tree,
        )
        .await?;
        let s = numstat(&self.t, &top, &from.sha, &to.sha, &excluded).await?;
        let raw = self
            .t
            .ok0(
                &top,
                &[
                    "-c",
                    "core.quotePath=false",
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-renames",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    &from.sha,
                    &to.sha,
                    "--",
                ],
            )
            .await?;
        let left: HashSet<String> = s.left_out.iter().cloned().collect();
        let patch = without_files(&crate::git::text(&raw), &left);
        let too_large = patch.len() > MAX_DIFF;
        Ok(TurnDiff {
            patch: if too_large { String::new() } else { patch },
            too_large,
            stats: WireStats {
                files: s.files,
                additions: s.additions,
                deletions: s.deletions,
                excluded: s.left_out.iter().take(200).cloned().collect(),
                excluded_count: s.left_out.len() as i64,
            },
            excluded: s.left_out,
        })
    }

    // ---- rewinding ----

    /// Why the task can't be rewound now: its agent, or a review of it, is running.
    fn busy(&self, task: &TaskRow) -> Option<String> {
        if task.running {
            return Some("The agent is running: stop it before rewinding".into());
        }
        if self
            .reads
            .review_threads(&task.id)
            .iter()
            .any(|r| r.running)
        {
            return Some(
                "A review of the task is running in its worktree: wait for it or stop it first"
                    .into(),
            );
        }
        // HE-118: a set's lead's run that was given the worktree.
        if task.lead_id.is_some()
            && let Some(lead) = self.reads.held_by(&task.id)
        {
            return Some(format!(
                "Its set's lead, {}, is working in its worktree: wait for its run to end or stop it first",
                self.reads.key(&lead)
            ));
        }
        None
    }

    async fn rewind_now(
        &self,
        id: &str,
        message: i64,
        take_conversation: bool,
        branch: bool,
    ) -> Result<Rewound, CheckpointError> {
        let task = self.load(id)?;
        if let Some(why) = self.busy(&task) {
            return Err(CheckpointError::refused(ConflictReason::AgentRunning, why));
        }
        let Some(top) = self.worktree_top(&task).await else {
            return Err(CheckpointError::invalid(
                "task_id",
                "the task has no worktree of its own to rewind",
            ));
        };
        let git_dir = text(
            &self
                .t
                .ok0(&top, &["rev-parse", "--absolute-git-dir"])
                .await?,
        );
        if IN_PROGRESS
            .iter()
            .any(|f| std::path::Path::new(&format!("{git_dir}/{f}")).exists())
        {
            return Err(CheckpointError::refused(
                ConflictReason::InUse,
                "A merge, rebase or cherry-pick is in progress in the worktree: finish or abort it first",
            ));
        }
        let rows = self.list(id)?;
        // The first turn the message started (the agent may have gone on by itself after it).
        let Some(turn) = rows.iter().find(|r| {
            r.kind == CheckpointKind::Turn && r.write_no == Some(message) && r.stale == 0
        }) else {
            return Err(CheckpointError::invalid(
                "message_id",
                "there's no checkpoint for this message's turn (or a rewind has gone back past it)",
            ));
        };
        let Some(before) = turn.before_n.and_then(|b| rows.iter().find(|r| r.n == b)) else {
            return Err(CheckpointError::refused(
                ConflictReason::ChangedMeanwhile,
                "there's no checkpoint from before this turn",
            ));
        };
        self.still_there(
            id,
            &top,
            before,
            "the checkpoint from before this turn is gone from the repository",
        )
        .await?;
        let mut convo = Convo::Nothing;
        if take_conversation {
            match conversation(
                task.session_id.as_deref(),
                &rows,
                turn,
                self.agent_of(&task),
                self.first_user_message(id),
            ) {
                Ok(c) => convo = c,
                Err(why) => {
                    return Err(CheckpointError::refused(
                        ConflictReason::ChangedMeanwhile,
                        format!("Can't take the conversation back: {why}"),
                    ));
                }
            }
        }

        // The files as they are now, kept (stale) so the rewind can be undone by hand.
        let last = self.latest(id)?;
        let snap = snapshot(&self.t, &top, last.as_ref()).await?;
        let at = now_timestamp();
        let kept = self
            .keep(id, &top, &snap, |n| {
                let mut c = CheckpointRow::new(
                    n,
                    CheckpointKind::Rewind,
                    &snap.sha,
                    &snap.tree,
                    snap.head.clone(),
                    at,
                );
                c.session = task.session_id.clone();
                c.stale = 1;
                c
            })
            .await?;
        let kept_ref = ref_name(id, kept.n);

        // The branch goes back once the files have: checked first, so a refusal leaves everything as it was.
        let mut moved: Option<(String, String)> = None;
        if let (Some(old), Some(current)) = (&before.head, &snap.head)
            && branch
            && old != current
        {
            if !self.git.is_ancestor(&top, old, current).await {
                return Err(CheckpointError::refused(
                    ConflictReason::ChangedMeanwhile,
                    "The branch has been rewritten since (a rebase or reset), so it can't be moved back: rewind the files only",
                ));
            }
            moved = Some((old.clone(), current.clone()));
        }
        let restored = async {
            let done = restore(&self.t, &top, &snap.tree, &before.tree).await?;
            let mut unstage = done.changed.clone();
            if let Some((old, current)) = &moved {
                self.t.ok0(&top, &["reset", "-q", "--soft", old]).await?;
                for p in names(&self.t, &top, old, current).await? {
                    if !done.hidden.contains(&p) {
                        unstage.insert(p);
                    }
                }
            }
            unstaged(&self.t, &top, &unstage).await?;
            Ok::<_, CheckpointError>(done)
        }
        .await
        .map_err(|e| {
            let reason = match e {
                CheckpointError::Failed(r) => r,
                other => other.to_string(),
            };
            CheckpointError::refused(
                ConflictReason::ChangedMeanwhile,
                format!(
                    "The rewind stopped part way: {reason}. The files as they were are kept in {kept_ref} ({}).",
                    kept.sha
                ),
            )
        })?;

        let level = if convo == Convo::Nothing { 1 } else { 2 };
        self.db
            .tx(|tx| checkpoint::mark_stale(tx, id, before.n, level, kept.n))
            .map_err(db_failed)?;
        let n = turn.turn.unwrap_or(0);
        let said_convo = match &convo {
            Convo::Nothing if take_conversation => "; the agent had no conversation to take back",
            Convo::Nothing => "; the agent's conversation is kept as it is",
            Convo::Fresh => "; the next message starts a new conversation",
            Convo::Back(_) => "; the agent's next run goes on from before that message",
        };
        let after = match &convo {
            Convo::Nothing => self.load(id)?,
            Convo::Back(r) => {
                let columns = TaskColumns {
                    rewind: Some(Some(r.clone())),
                    ..Default::default()
                };
                self.board.change(id, columns, Actor::User).await?
            }
            Convo::Fresh => {
                let columns = TaskColumns {
                    session_id: Some(None),
                    rewind: Some(None),
                    context: Some(None),
                    ..Default::default()
                };
                self.board.change(id, columns, Actor::User).await?
            }
        };
        let branch_said = match &moved {
            None => String::new(),
            Some((old, current)) => format!(
                "; the branch is back at {} (from {})",
                &old[..old.len().min(8)],
                &current[..current.len().min(8)]
            ),
        };
        let mut detail = format!(
            "The files as they were are kept in {kept_ref} ({}).",
            kept.sha
        );
        if !restored.skipped.is_empty() {
            detail.push_str(&format!(
                "\nLeft as they are (submodules and other repositories, files marked skip-worktree or assume-unchanged, and files or folders the checkpoints don't have, such as ignored ones): {}",
                restored.skipped.join(", ")
            ));
        }
        self.board.notice(
            id,
            Level::Info,
            &format!(
                "Rewound to before turn {n}: {} restored, {} removed{branch_said}{said_convo}",
                plural(restored.written, "file"),
                plural(restored.removed, "file")
            ),
            Some(&detail),
        );
        self.emit_changed(id);
        // The message, for the user to edit and send again.
        let m = self.user_message(id, message);
        Ok(Rewound {
            result: RewindResult {
                message: RewindResultMessage {
                    text: m
                        .as_ref()
                        .map(|m| m.user_text.clone().unwrap_or_else(|| m.text.clone())),
                    auto: m.as_ref().is_some_and(|m| m.auto == Some(true)),
                },
                task: None,
                written: restored.written,
                removed: restored.removed,
                skipped: restored.skipped,
                branch: moved.map(|(old, current)| RewindResultBranch {
                    from: current,
                    to: old,
                }),
                kept: kept_ref,
            },
            task: after,
        })
    }

    /// Restore the task's files to the checkpoint from before the turn message `message` started, and optionally its
    /// branch and (on its next run) its agent's conversation. Refused while its agent or a review of it runs.
    pub async fn rewind(
        &self,
        id: &str,
        message: i64,
        take_conversation: bool,
        branch: bool,
    ) -> Result<Rewound, CheckpointError> {
        self.load(id)?;
        let me = self.this();
        let task = id.to_owned();
        self.queued(id, async move {
            me.rewind_now(&task, message, take_conversation, branch)
                .await
        })
        .await
    }

    /// The agent's next run keeps its conversation as it is.
    pub async fn cancel_rewind(&self, id: &str) -> Result<TaskRow, TaskNotFound> {
        self.clear_rewind(id, Actor::User).await
    }

    async fn clear_rewind(&self, id: &str, by: Actor) -> Result<TaskRow, TaskNotFound> {
        let task = self.load(id)?;
        if task.rewind.is_none() {
            return Ok(task);
        }
        let columns = TaskColumns {
            rewind: Some(None),
            ..Default::default()
        };
        self.board.change(id, columns, by).await
    }

    /// A run of the task has started its agent, with the conversation rollback `used` (if it made one): the task's
    /// rollback is done with, also one for another session than the run's.
    pub async fn rewound(&self, id: &str, used: Option<&Rewind>) {
        if let Err(e) = self.clear_rewind(id, Actor::Board).await {
            tracing::warn!(
                module = "git",
                "task={id} clearing the conversation rollback: {e}"
            );
        }
        if let Some(used) = used {
            self.board.notice(
                id,
                Level::Info,
                &format!("The conversation goes on from before turn {}", used.turn),
                None,
            );
        }
    }
}
