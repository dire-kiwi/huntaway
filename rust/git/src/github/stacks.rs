//! GitHub's stacked pull requests (apps/server/src/github/GhStacks.ts; docs/plan/06-server.md, GitHub; inventory 04,
//! section 2.16; HA-336). A stack level lands after the task below it, which the board sees to whether or not GitHub
//! knows. Once a level's pull request and the one below's are both open in the same repository, the board links them
//! as a stack there too (`POST repos/O/R/stacks`, or `…/stacks/N/add` on top of the one below's stack), keeps its
//! number (`github_stack`), and only then calls the level "stacked". In a stack on GitHub, pull requests can't be
//! merged with the legacy API nor have their base changed until unstacked; once the bottom one is merged, GitHub
//! retargets the next and, a few seconds later, rebases its own commits and force-pushes its branch, which a restack
//! waits for and takes in (`restacked`). GitHub stacks are single chains.
//!
//! [`GitHubAccessStacked`] is the git area's [`GitHubAccess`] with these (`GitHubAccessStacked`, Main's).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns as Columns;
use huntaway_board::tasks::lanes::{stacked_below, stacked_levels};
use huntaway_board::tasks::repo as task_repo;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{StartFrom, Status, Task};
use serde_json::Value;
use tokio::sync::{Semaphore, watch};

use super::access::GitHubAccessLive;
use super::gh::{Gh, GhCallOptions};
use super::pr_watch::target::{Target, target_of_url};
use crate::board::Level;
use crate::git::Env;
use crate::github_access::{
    BoxFut, GitHubAccess, GitHubRestack, GitHubUnavailable, PullRequestView,
};
use crate::task_base::TaskBase;

/// How long a linked level's restack waits for GitHub's rebase of it, and how often it looks (`GhStackWait`).
#[derive(Debug, Clone, Copy)]
pub struct GhStackWait {
    pub wait: Duration,
    pub poll: Duration,
}

impl Default for GhStackWait {
    fn default() -> Self {
        GhStackWait {
            wait: Duration::from_secs(90),
            poll: Duration::from_secs(3),
        }
    }
}

/// The URL of stack `number` in pull request `pr`'s repository.
pub fn stack_url(pr: &Target, number: i64) -> String {
    format!(
        "https://{}/{}/{}/stack/{number}",
        pr.host, pr.owner, pr.name
    )
}

fn repo_path(pr: &Target) -> String {
    format!("repos/{}/{}", pr.owner, pr.name)
}

fn same_repo(a: &Target, b: &Target) -> bool {
    a.host == b.host
        && a.owner.to_lowercase() == b.owner.to_lowercase()
        && a.name.to_lowercase() == b.name.to_lowercase()
}

/// A pull request as GitHub's REST API gives it, as much as the board reads (`gh api repos/O/R/pulls/N`).
#[derive(Debug, Clone, Default)]
struct Pull {
    state: Option<String>,
    head_ref: Option<String>,
    head_sha: Option<String>,
    base_ref: Option<String>,
    mergeable_state: Option<String>,
    /// None: no `stack` (or null).
    stack: Option<StackPlace>,
}

#[derive(Debug, Clone, Copy, Default)]
struct StackPlace {
    number: Option<i64>,
    position: Option<f64>,
    size: Option<f64>,
}

fn text_of(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// Read leniently, as the TypeScript's `Schema.decodeOption` over its optional fields: a field of the wrong type fails
/// the read.
fn pull_of(out: &str) -> Option<Pull> {
    let v: Value = huntaway_protocol::json_text::from_str(out).ok()?;
    let o = v.as_object()?;
    let str_field = |v: Option<&Value>| -> Result<Option<String>, ()> {
        match v {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(()),
        }
    };
    let state = str_field(o.get("state")).ok()?;
    let (head_ref, head_sha) = match o.get("head") {
        None => (None, None),
        Some(h @ Value::Object(_)) => {
            (str_field(h.get("ref")).ok()?, str_field(h.get("sha")).ok()?)
        }
        Some(_) => return None,
    };
    let base_ref = match o.get("base") {
        None => None,
        Some(b @ Value::Object(_)) => str_field(b.get("ref")).ok()?,
        Some(_) => return None,
    };
    let mergeable_state = match o.get("mergeable_state") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    let num = |v: Option<&Value>| -> Result<Option<f64>, ()> {
        match v {
            None => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64()),
            Some(_) => Err(()),
        }
    };
    let stack = match o.get("stack") {
        None | Some(Value::Null) => None,
        Some(s @ Value::Object(_)) => Some(StackPlace {
            number: num(s.get("number")).ok()?.map(|n| n as i64),
            position: num(s.get("position")).ok()?,
            size: num(s.get("size")).ok()?,
        }),
        Some(_) => return None,
    };
    Some(Pull {
        state,
        head_ref,
        head_sha,
        base_ref,
        mergeable_state,
        stack,
    })
}

type Job = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub struct GhStacks {
    gh: Arc<Gh>,
    base: Arc<TaskBase>,
    areas: Arc<Areas>,
    /// The pull request pairs tried for each level, so a failure is said once, not on every change.
    tried: Mutex<HashMap<String, String>>,
    /// One link at a time: a level on one being linked joins that stack rather than making another.
    linking: Semaphore,
    /// Links (and scans) asked for and not over (`settled`).
    running: watch::Sender<usize>,
    wait: RwLock<GhStackWait>,
    me: Weak<GhStacks>,
}

impl GhStacks {
    pub fn new(gh: Arc<Gh>, base: Arc<TaskBase>, areas: Arc<Areas>) -> Arc<GhStacks> {
        Arc::new_cyclic(|me| GhStacks {
            gh,
            base,
            areas,
            tried: Mutex::new(HashMap::new()),
            linking: Semaphore::new(1),
            running: watch::Sender::new(0),
            wait: RwLock::new(GhStackWait::default()),
            me: me.clone(),
        })
    }

    /// How long a restack waits for GitHub's rebase, and how often it looks (tests shorten it).
    pub fn set_wait(&self, wait: GhStackWait) {
        *self.wait.write().unwrap_or_else(|e| e.into_inner()) = wait;
    }

    fn get(&self, id: &str) -> Option<Task> {
        self.areas.db.read(|c| task_repo::get(c, id)).ok().flatten()
    }

    fn rows(&self, project: &str) -> Vec<Task> {
        self.areas
            .db
            .read(|c| task_repo::project_tasks(c, project))
            .unwrap_or_default()
    }

    fn say(&self, id: &str, text: &str, detail: Option<&str>) {
        self.base.board.notice(id, Level::Info, text, detail);
    }

    async fn change(&self, id: &str, decide: impl FnOnce(&Task) -> Option<Columns>) {
        if let Err(e) = self.areas.tasks_change(id, decide, &Actor::Board).await {
            tracing::debug!(module = "github", "task={id} a stack's write: {e:?}");
        }
    }

    /// The GitHub account task `t`'s gh calls go as: its project's, else its profile's.
    fn account(&self, t: &Task) -> Option<String> {
        self.base.account(&self.base.reads.task(&t.id)?)
    }

    /// The folder gh runs in for task `t`: its project's repository.
    fn dir_of(&self, t: &Task) -> Option<String> {
        let project = self.base.reads.project(t.project_id.as_deref()?)?;
        Some(self.base.repo_of(&project))
    }

    fn options(&self, t: &Task, dir: &str) -> GhCallOptions {
        GhCallOptions {
            cwd: Some(dir.to_owned()),
            ..GhCallOptions::as_account(self.account(t), Duration::from_secs(60))
        }
    }

    /// `gh api` as task `t`'s account, in `dir`: what it printed, or why it failed.
    async fn api(
        &self,
        t: &Task,
        dir: &str,
        pr: &Target,
        args: &[String],
    ) -> Result<String, String> {
        let mut full = vec!["api".to_owned()];
        if pr.host != "github.com" {
            full.push("--hostname".into());
            full.push(pr.host.clone());
        }
        full.extend(args.iter().cloned());
        match self.gh.gh(&full, &self.options(t, dir)).await {
            Err(e) => Err(e.message),
            Ok(o) if o.code == Some(0) => Ok(o.stdout),
            Ok(o) if o.code.is_none() => Err("gh timed out".into()),
            Ok(o) => {
                let e = o.stderr.trim();
                Err(if e.is_empty() {
                    "gh api failed".into()
                } else {
                    e.to_owned()
                })
            }
        }
    }

    async fn pull(&self, t: &Task, dir: &str, pr: &Target) -> Option<Pull> {
        let path = format!("{}/pulls/{}", repo_path(pr), pr.number);
        pull_of(&self.api(t, dir, pr, &[path]).await.ok()?)
    }

    async fn stack_of(&self, t: &Task, dir: &str) -> Option<i64> {
        let pr = target_of_url(t.pr_url.as_deref())?;
        self.pull(t, dir, &pr).await?.stack?.number
    }

    /// Takes `t`'s pull request out of stack `n` on GitHub (and every one in it): None once done, else why not.
    async fn unstack(&self, t: &Task, dir: &str, n: i64) -> Option<String> {
        let pr = target_of_url(t.pr_url.as_deref())?;
        let project = t.project_id.clone()?;
        let path = format!("{}/stacks/{n}/unstack", repo_path(&pr));
        let r = self
            .api(t, dir, &pr, &["-X".into(), "POST".into(), path])
            .await;
        // Gone already (404) is as good as unstacked.
        if let Err(e) = &r
            && !e.contains("HTTP 404")
        {
            return Some(e.clone());
        }
        let stacked: Vec<Task> = self
            .rows(&project)
            .into_iter()
            .filter(|s| s.github_stack == Some(n))
            .collect();
        for x in stacked {
            self.tried
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&x.id);
            self.change(&x.id, |now| {
                now.github_stack.is_some().then(|| Columns {
                    github_stack: Some(None),
                    ..Default::default()
                })
            })
            .await;
            if x.id != t.id && x.status != Status::Done {
                self.say(
                    &x.id,
                    &format!("Its pull request was unstacked on GitHub, with {}'s", t.key),
                    None,
                );
            }
        }
        self.say(
            &t.id,
            "Unstacked its pull request on GitHub, so its base can be changed",
            None,
        );
        None
    }

    /// Links stack level `id` with the one below it on GitHub, if it can be (the old `link`).
    fn link_one(self: Arc<Self>, id: String, depth: usize) -> Job {
        Box::pin(async move {
            let Some(t) = self.get(&id) else { return };
            if t.status == Status::Done || t.github_stack.is_some() {
                return;
            }
            let Some(project_id) = t.project_id.clone() else {
                return;
            };
            let rows = self.rows(&project_id);
            let Some(mut below) = stacked_below(&rows, &t).and_then(|l| l.task).cloned() else {
                return;
            };
            if below.status == Status::Done {
                return;
            }
            // The level below goes in a stack with its own first, if it can: GitHub adds to a stack's top, not below
            // it.
            if below.github_stack.is_none() && stacked_below(&rows, &below).is_some() && depth < 16
            {
                self.clone().link_one(below.id.clone(), depth + 1).await;
                below = self.get(&below.id).unwrap_or(below);
            }
            let (Some(up), Some(low)) = (
                target_of_url(t.pr_url.as_deref()),
                target_of_url(below.pr_url.as_deref()),
            ) else {
                return;
            };
            if !same_repo(&up, &low) {
                return;
            }
            let pair = format!(
                "{} {} {}",
                up.url(),
                low.url(),
                below
                    .github_stack
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            );
            if self
                .tried
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                == Some(&pair)
            {
                return;
            }
            let Some(dir) = self.dir_of(&t) else { return };
            let them = below.key.clone();
            let (mine, theirs) = tokio::join!(self.pull(&t, &dir, &up), self.pull(&t, &dir, &low));
            // Unreadable (gh not signed in, say): tried again on the next change, or when the server starts.
            let (Some(mine), Some(theirs)) = (mine, theirs) else {
                return;
            };
            if mine.state.as_deref() != Some("open") || theirs.state.as_deref() != Some("open") {
                return;
            }
            self.tried
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.clone(), pair);
            let beside = |text: String| {
                self.say(
                    &t.id,
                    &format!(
                        "{text}: it lands after {them} all the same, and the board restacks it"
                    ),
                    None,
                );
            };
            // In a stack already (linked by hand, or before the server stopped): kept if it's on that one's.
            if let Some(sm) = mine.stack
                && let Some(n) = sm.number
            {
                let st = theirs.stack;
                if st.and_then(|s| s.number) == Some(n)
                    && st.and_then(|s| s.position) == Some(sm.position.unwrap_or(0.0) - 1.0)
                {
                    self.linked(&t, &up, &them, n, &project_id, depth).await;
                } else {
                    beside(format!(
                        "Its pull request is in a stack on GitHub that {them}'s isn't just below it in"
                    ));
                }
                return;
            }
            if mine.base_ref != theirs.head_ref {
                beside(format!(
                    "Its pull request targets {} rather than {them}'s branch, so it isn't stacked on GitHub",
                    mine.base_ref.as_deref().unwrap_or("another branch")
                ));
                return;
            }
            // The bottom of a new stack is one whose base the board never changes: a task of the project's own whose
            // pull request targets its base branch. Otherwise the one below has to be in a stack itself.
            if below.github_stack.is_none() {
                let moves = if below.merges_into.is_some() {
                    Some("the task it merges into")
                } else if stacked_below(&rows, &below).is_some() {
                    Some("the task it lands after")
                } else if matches!(below.start_from, Some(StartFrom::PullRequest { .. })) {
                    Some("the pull request it started from")
                } else {
                    None
                };
                if let Some(moves) = moves {
                    beside(format!(
                        "{them} isn't in a stack on GitHub itself, and its pull request's base changes once {moves} lands, so this one isn't stacked on it there"
                    ));
                    return;
                }
                let project = self.base.reads.project(&project_id);
                let trunk = self
                    .base
                    .reads
                    .task(&below.id)
                    .and_then(|row| self.base.task_base(&row, project.as_ref()));
                if trunk.is_none() || theirs.base_ref != trunk {
                    beside(format!(
                        "{them}'s pull request targets {} rather than {}, so this one isn't stacked on it on GitHub",
                        theirs.base_ref.as_deref().unwrap_or("another branch"),
                        trunk.as_deref().unwrap_or("its base branch")
                    ));
                    return;
                }
            }
            let made = match theirs.stack.and_then(|s| s.number.map(|n| (n, s))) {
                Some((n, st)) => {
                    // GitHub's stacks are single chains: another pull request is on that one's already.
                    if st.position != st.size {
                        beside(format!(
                            "{them}'s pull request has another stacked on it on GitHub already, so this one isn't"
                        ));
                        return;
                    }
                    let args = [
                        "-X".into(),
                        "POST".into(),
                        format!("{}/stacks/{n}/add", repo_path(&up)),
                        "-F".into(),
                        format!("pull_requests[]={}", up.number),
                    ];
                    self.api(&t, &dir, &up, &args).await
                }
                None => {
                    let args = [
                        "-X".into(),
                        "POST".into(),
                        format!("{}/stacks", repo_path(&up)),
                        "-F".into(),
                        format!("pull_requests[]={}", low.number),
                        "-F".into(),
                        format!("pull_requests[]={}", up.number),
                    ];
                    self.api(&t, &dir, &up, &args).await
                }
            };
            let number = made.as_ref().ok().and_then(|out| {
                let v: Value = huntaway_protocol::json_text::from_str(out).ok()?;
                v.get("number")?.as_f64().map(|n| n as i64)
            });
            let Some(number) = number else {
                let detail = match &made {
                    Err(e) => e.clone(),
                    Ok(_) => "GitHub didn't say which stack".into(),
                };
                self.say(
                    &t.id,
                    &format!(
                        "Couldn't stack its pull request on {them}'s on GitHub: it lands after {them} all the same, and the board restacks it"
                    ),
                    Some(&detail),
                );
                return;
            };
            // Unless it changed meanwhile.
            if self.get(&t.id).and_then(|x| x.pr_url) == t.pr_url {
                self.linked(&t, &up, &them, number, &project_id, depth)
                    .await;
            }
        })
    }

    /// `t` is in stack `number` on GitHub: kept, said, and the levels on it go on top of it.
    async fn linked(
        self: &Arc<Self>,
        t: &Task,
        up: &Target,
        them: &str,
        number: i64,
        project: &str,
        depth: usize,
    ) {
        self.change(&t.id, |_| {
            Some(Columns {
                github_stack: Some(Some(number)),
                ..Default::default()
            })
        })
        .await;
        self.say(
            &t.id,
            &format!(
                "Its pull request is stacked on {them}'s on GitHub: {}",
                stack_url(up, number)
            ),
            None,
        );
        let rows = self.rows(project);
        let ups: Vec<String> = stacked_levels(&rows, &t.id)
            .into_iter()
            .map(|x| x.id.clone())
            .collect();
        for x in ups {
            self.clone().link_one(x, depth + 1).await;
        }
    }

    /// Runs `job` in the background, counted for `settled`.
    fn spawn(&self, job: Job) {
        self.running.send_modify(|n| *n += 1);
        let Some(me) = self.me.upgrade() else {
            self.running.send_modify(|n| *n = n.saturating_sub(1));
            return;
        };
        tokio::spawn(async move {
            job.await;
            me.running.send_modify(|n| *n = n.saturating_sub(1));
        });
    }

    fn queue(&self, id: &str) {
        let Some(me) = self.me.upgrade() else { return };
        let id = id.to_owned();
        self.spawn(Box::pin(async move {
            let Ok(_permit) = me.linking.acquire().await else {
                return;
            };
            me.clone().link_one(id, 0).await;
        }));
    }

    /// Task `id`'s pull request was set (or changed), or it was restacked: link it into a stack on GitHub with the one
    /// below it, and the levels on it with it. In the background, one link at a time.
    pub fn link(&self, id: &str) {
        let Some(t) = self.get(id) else { return };
        let Some(p) = &t.project_id else { return };
        self.queue(id);
        let rows = self.rows(p);
        for x in stacked_levels(&rows, id) {
            self.queue(&x.id);
        }
    }

    /// Link the open stack levels with pull requests that aren't in a GitHub stack yet, as when the server starts. In
    /// the background: it returns at once, and `settled` waits for it too.
    pub fn link_all(&self) {
        let Some(me) = self.me.upgrade() else { return };
        self.spawn(Box::pin(async move {
            // Each project with a candidate is read once, and the candidates are found among its tasks.
            let projects = me
                .areas
                .db
                .read(huntaway_store::rows::task::unstacked_pr_projects)
                .unwrap_or_default();
            for project in projects {
                let rows = me.rows(&project);
                for t in &rows {
                    if t.status == Status::Done || t.github_stack.is_some() || t.pr_url.is_none() {
                        continue;
                    }
                    if stacked_below(&rows, t).is_some() {
                        me.queue(&t.id);
                    }
                }
            }
        }));
    }

    /// Waits for the links asked for so far (tests).
    pub async fn settled(&self) {
        let mut rx = self.running.subscribe();
        let _ = rx.wait_for(|n| *n == 0).await;
    }

    /// Linked level `id`'s level below was merged: wait (up to [`GhStackWait`]) for GitHub's rebase of its branch,
    /// from `pushed` (where the branch was on the remote) onto `base`. `Unstacked` clears its `github_stack`.
    pub async fn restacked(&self, id: &str, dir: &str, pushed: &str, base: &str) -> GitHubRestack {
        let Some(t) = self.get(id) else {
            return GitHubRestack::Unknown;
        };
        let Some(pr) = target_of_url(t.pr_url.as_deref()) else {
            return GitHubRestack::Unknown;
        };
        let wait = *self.wait.read().unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + wait.wait;
        loop {
            if let Some(p) = self.pull(&t, dir, &pr).await {
                if p.state.as_deref() != Some("open") {
                    return GitHubRestack::Unknown;
                }
                if p.stack.is_none() {
                    self.change(&t.id, |now| {
                        now.github_stack.is_some().then(|| Columns {
                            github_stack: Some(None),
                            ..Default::default()
                        })
                    })
                    .await;
                    self.say(
                        &t.id,
                        "Its pull request isn't in a stack on GitHub any more, so the board restacks it",
                        None,
                    );
                    return GitHubRestack::Unstacked;
                }
                if p.head_sha.as_deref().is_some_and(|s| s != pushed) {
                    return GitHubRestack::Rebased;
                }
                if p.base_ref.as_deref() == Some(base)
                    && p.mergeable_state.as_deref() == Some("dirty")
                {
                    return GitHubRestack::Conflict;
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return GitHubRestack::Unknown;
            }
            tokio::time::sleep(wait.poll).await;
        }
    }

    /// Have task `id`'s pull request (`url`) target `to`, unstacking it on GitHub first if it's in a stack there:
    /// whether it moved, or why it couldn't.
    pub async fn retarget(&self, id: &str, dir: &str, url: &str, to: &str) -> Result<bool, String> {
        let Some(t) = self.get(id) else {
            return Err(format!("task {id} isn't on the board"));
        };
        let options = self.options(&t, dir);
        // What it targets now (unknown if gh can't say, when it's changed anyway).
        let viewed = self
            .gh
            .gh(
                &[
                    "pr".into(),
                    "view".into(),
                    url.into(),
                    "--json".into(),
                    "baseRefName".into(),
                ],
                &options,
            )
            .await;
        let now = match &viewed {
            Ok(o) if o.code == Some(0) => {
                huntaway_protocol::json_text::from_str::<Value>(&o.stdout)
                    .ok()
                    .and_then(|v| text_of(&v, "baseRefName"))
            }
            _ => None,
        };
        if now.as_deref() == Some(to) {
            return Ok(false);
        }
        // GitHub doesn't change the base of a pull request in a stack, whether the board recorded it or GitHub says so.
        let stack = match t.github_stack {
            Some(n) => Some(n),
            None => self.stack_of(&t, dir).await,
        };
        if let Some(n) = stack
            && let Some(e) = self.unstack(&t, dir, n).await
        {
            return Err(format!(
                "it's in a stack on GitHub, which couldn't be unstacked: {e}"
            ));
        }
        let out = self
            .gh
            .gh(
                &[
                    "pr".into(),
                    "edit".into(),
                    url.into(),
                    "--base".into(),
                    to.into(),
                ],
                &options,
            )
            .await;
        match out {
            Err(e) => Err(e.message),
            Ok(o) if o.code == Some(0) => Ok(true),
            Ok(o) if o.code.is_none() => Err("gh timed out".into()),
            Ok(o) => {
                let e = o.stderr.trim();
                Err(if e.is_empty() {
                    "gh pr edit failed".into()
                } else {
                    e.to_owned()
                })
            }
        }
    }
}

/// [`GitHubAccessLive`] with GitHub's stacks ([`GhStacks`]), which a restack waits for, retargets and links
/// (`GitHubAccessStacked`, Main's).
pub struct GitHubAccessStacked {
    pub live: GitHubAccessLive,
    pub stacks: Arc<GhStacks>,
}

impl GitHubAccess for GitHubAccessStacked {
    fn fetch_env<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        remote_url: &'a str,
    ) -> BoxFut<'a, Env> {
        self.live.fetch_env(cwd, account, remote_url)
    }

    fn pull_request<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        reference: &'a str,
        repo: Option<&'a str>,
    ) -> BoxFut<'a, Result<Option<PullRequestView>, GitHubUnavailable>> {
        self.live.pull_request(cwd, account, reference, repo)
    }

    fn restacked<'a>(
        &'a self,
        task: &'a str,
        dir: &'a str,
        pushed: &'a str,
        base: &'a str,
    ) -> BoxFut<'a, GitHubRestack> {
        Box::pin(self.stacks.restacked(task, dir, pushed, base))
    }

    fn retarget<'a>(
        &'a self,
        task: &'a str,
        dir: &'a str,
        url: &'a str,
        to: &'a str,
    ) -> BoxFut<'a, Result<bool, String>> {
        Box::pin(self.stacks.retarget(task, dir, url, to))
    }

    fn link_stacks<'a>(&'a self, id: &'a str) -> BoxFut<'a, ()> {
        self.stacks.link(id);
        Box::pin(async {})
    }
}
