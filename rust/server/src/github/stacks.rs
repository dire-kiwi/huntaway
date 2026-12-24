//! Stacked pull requests on GitHub: linking those of tasks that land after each other, and what GitHub does to them.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::gh::{Call, gh};
use super::target::{Target, of_url};
use crate::app::{App, Inner, spawn};
use crate::contract::types::{StartFrom, Status, Task};
use crate::error::Res;
use crate::git::base::{account, project_of};
use crate::git::run::Tried;
use crate::git::stacks::base;
use crate::platform::changes::Actor;
use crate::platform::json;
use crate::platform::row::Rows;
use crate::platform::text::{secs, some};
use crate::tasks::lanes::{stacked_below, stacked_levels};
use crate::tasks::repo::{self, Edit, put};
use crate::{tasks, warn};

/// How long GitHub is given to rebase a branch of a stack, and how often it is asked.
const WAIT: Duration = secs(90);
const EVERY: Duration = secs(3);

/// The pairs of pull requests that were looked at already, by the upper one's task: they aren't tried again until one
/// of them changes.
#[derive(Default)]
pub struct Links {
    tried: Mutex<HashMap<String, String>>,
    one: tokio::sync::Mutex<()>,
}
impl Links {
    fn tried(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.tried.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Ref {
    #[serde(rename = "ref")]
    name: Option<String>,
    sha: Option<String>,
}
#[derive(Debug, Deserialize)]
struct InStack {
    number: i64,
    position: Option<i64>,
    size: Option<i64>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Pull {
    state: Option<String>,
    head: Ref,
    base: Ref,
    mergeable_state: Option<String>,
    stack: Option<InStack>,
}
impl Pull {
    fn open(&self) -> bool {
        self.state.as_deref() == Some("open")
    }
}

fn say(app: &Inner, id: &str, text: &str) {
    tell(app, id, "info", text, "");
}
fn tell(app: &Inner, id: &str, level: &'static str, text: &str, detail: &str) {
    crate::git::worktrees::note(app, id, &crate::git::upstream::Note::new(level, text).with(detail));
}
async fn set_stack(app: &App, id: &str, to: Option<i64>) {
    let set = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.github_stack = to);
        (t.github_stack != to).then_some(edit)
    };
    // A task that is gone has no stack to say.
    let _ = tasks::change(app, id, Actor::Board, set).await;
}

/// GitHub as a task's account, from its project's repository.
struct Api<'a> {
    app: &'a App,
    dir: &'a str,
    account: Option<String>,
}
impl<'a> Api<'a> {
    fn of(app: &'a App, task: &Task, dir: &'a str) -> Res<Self> {
        Ok(Self { app, dir, account: account(app, task)? })
    }
    async fn gh(&self, args: &[&str], otherwise: &str) -> Tried<String> {
        let out = gh(self.app, args, Call { cwd: Some(self.dir), account: self.account.as_deref(), ..Call::default() }).await?;
        if out.ok() { Ok(out.stdout) } else { Err(some(&out.stderr).unwrap_or_else(|| otherwise.to_owned())) }
    }
    async fn call(&self, on: &Target, path: &str, more: &[&str]) -> Tried<String> {
        let path = format!("repos/{}/{}/{path}", on.owner, on.name);
        let host = if on.host == "github.com" { vec![] } else { vec!["--hostname", on.host.as_str()] };
        let (before, after) = more.split_at(if more.first() == Some(&"-X") { 2 } else { 0 });
        self.gh(&[&["api"], &host[..], before, &[path.as_str()], after].concat(), "gh api failed").await
    }
    async fn pull(&self, pr: &Target) -> Option<Pull> {
        read(&self.call(pr, &format!("pulls/{}", pr.number), &[]).await.ok()?)
    }
}
fn read<T: DeserializeOwned>(answer: &str) -> Option<T> {
    json::from_str(answer).ok()
}

/// Links the task's pull request to that of the task it lands after, and those of the tasks that land after it to it.
fn link_one<'a>(app: &'a App, id: &'a str, depth: u8) -> Pin<Box<dyn Future<Output = Res<()>> + Send + 'a>> {
    Box::pin(async move {
        let level = || {
            app.read(|c| {
                let Some(t) = repo::get(c, id)?.filter(|t| t.status != Status::Done && t.github_stack.is_none()) else { return Ok(None) };
                let Some(project) = project_of(c, &t)? else { return Ok(None) };
                let rows = repo::project_tasks(c, &project.id)?;
                let Some(below) = stacked_below(&rows, &t).and_then(|l| l.task.cloned()).filter(|b| b.status != Status::Done) else { return Ok(None) };
                let under = stacked_below(&rows, &below).is_some();
                Ok(Some((t, project, below, under)))
            })
        };
        let Some((_, _, below, under)) = level()? else { return Ok(()) };
        if below.github_stack.is_none() && under && depth < 16 {
            link_one(app, &below.id, depth + 1).await?;
        }
        let Some((t, project, below, under)) = level()? else { return Ok(()) };
        let (Some(up), Some(low)) = (of_url(t.pr_url.as_deref()), of_url(below.pr_url.as_deref())) else { return Ok(()) };
        let pair = format!("{} {} {}", up.url(), low.url(), below.github_stack.unwrap_or(0));
        if !up.same_repo(&low) || app.links.tried().get(id) == Some(&pair) {
            return Ok(());
        }
        let dir = app.config.expand(&project.repo_path);
        let api = Api::of(app, &t, &dir)?;
        let them = &below.key;
        let (Some(mine), Some(theirs)) = tokio::join!(api.pull(&up), api.pull(&low)) else { return Ok(()) };
        if !mine.open() || !theirs.open() {
            return Ok(());
        }
        app.links.tried().insert(id.to_owned(), pair);
        let beside = |why: String| say(app, id, &format!("{why}: it lands after {them} all the same, and the board restacks it"));
        let elsewhere = |r: &Ref| r.name.clone().unwrap_or_else(|| "another branch".into());

        let number = if let Some(sm) = &mine.stack {
            let under = theirs.stack.as_ref().is_some_and(|st| st.number == sm.number && st.position == Some(sm.position.unwrap_or(0) - 1));
            if !under {
                beside(format!("Its pull request is in a stack on GitHub that {them}'s isn't just below it in"));
                return Ok(());
            }
            sm.number
        } else {
            if mine.base.name != theirs.head.name {
                beside(format!("Its pull request targets {} rather than {them}'s branch, so it isn't stacked on GitHub", elsewhere(&mine.base)));
                return Ok(());
            }
            if below.github_stack.is_none() {
                let moves = match &below.start_from {
                    _ if below.merges_into.is_some() => Some("the task it merges into"),
                    _ if under => Some("the task it lands after"),
                    Some(StartFrom::PullRequest { .. }) => Some("the pull request it started from"),
                    _ => None,
                };
                if let Some(moves) = moves {
                    beside(format!(
                        "{them} isn't in a stack on GitHub itself, and its pull request's base changes once {moves} lands, so this one isn't stacked on it there"
                    ));
                    return Ok(());
                }
                let trunk = app.read(|c| base(c, &below, Some(&project)))?;
                if trunk.is_none() || theirs.base.name != trunk {
                    let trunk = trunk.as_deref().unwrap_or("its base branch");
                    beside(format!("{them}'s pull request targets {} rather than {trunk}, so this one isn't stacked on it on GitHub", elsewhere(&theirs.base)));
                    return Ok(());
                }
            }
            let (upper, lower) = (format!("pull_requests[]={}", up.number), format!("pull_requests[]={}", low.number));
            let made = match &theirs.stack {
                Some(st) if st.position != st.size => {
                    beside(format!("{them}'s pull request has another stacked on it on GitHub already, so this one isn't"));
                    return Ok(());
                }
                Some(st) => api.call(&up, &format!("stacks/{}/add", st.number), &["-X", "POST", "-F", &upper]).await,
                None => api.call(&up, "stacks", &["-X", "POST", "-F", &lower, "-F", &upper]).await,
            };
            #[derive(Deserialize)]
            struct Made {
                number: i64,
            }
            match made.and_then(|out| read::<Made>(&out).ok_or_else(|| "GitHub didn't say which stack".into())) {
                Ok(made) => made.number,
                Err(why) => {
                    let text = format!("Couldn't stack its pull request on {them}'s on GitHub: it lands after {them} all the same, and the board restacks it");
                    tell(app, id, "info", &text, &why);
                    return Ok(());
                }
            }
        };
        if app.read(|c| repo::get(c, id))?.is_none_or(|now| now.pr_url != t.pr_url) {
            return Ok(());
        }
        set_stack(app, id, Some(number)).await;
        let page = format!("https://{}/{}/{}/stack/{number}", up.host, up.owner, up.name);
        say(app, id, &format!("Its pull request is stacked on {them}'s on GitHub: {page}"));
        for above in levels(app, id)? {
            link_one(app, &above, depth + 1).await?;
        }
        Ok(())
    })
}
fn levels(app: &Inner, id: &str) -> Res<Vec<String>> {
    app.read(|c| {
        let Some(project) = repo::get(c, id)?.and_then(|t| t.project_id) else { return Ok(vec![]) };
        Ok(stacked_levels(&repo::project_tasks(c, &project)?, id).into_iter().map(|t| t.id.clone()).collect())
    })
}

/// Links them in the background, one after the other.
fn queue(app: &App, ids: Vec<String>) {
    let app = app.clone();
    spawn("github", async move {
        for id in ids {
            let _one = app.links.one.lock().await;
            if let Err(e) = link_one(&app, &id, 0).await {
                warn!("github", "linking the pull request of task {id} failed: {e}");
            }
        }
        Ok(())
    });
}
/// A task's pull request may be one of a stack now, and with it those of the tasks that land after it.
pub fn link(app: &App, id: &str) -> Res<()> {
    let ids = std::iter::once(id.to_owned()).chain(levels(app, id)?).collect();
    queue(app, ids);
    Ok(())
}
/// Those that were opened while the server didn't run.
pub fn link_all(app: &App) -> Res<()> {
    let open = "SELECT DISTINCT project_id FROM tasks WHERE project_id IS NOT NULL AND kind = 'task' AND status != 'done' AND github_stack IS NULL AND pr_url IS NOT NULL ORDER BY project_id";
    let ids = app.read(|c| {
        let mut ids = vec![];
        for project in c.list::<String>(open, [])? {
            let rows = repo::project_tasks(c, &project)?;
            let alone = |t: &&Task| t.status != Status::Done && t.github_stack.is_none() && t.pr_url.is_some();
            ids.extend(rows.iter().filter(alone).filter(|t| stacked_below(&rows, t).is_some()).map(|t| t.id.clone()));
        }
        Ok(ids)
    })?;
    queue(app, ids);
    Ok(())
}

/// What GitHub did to a pull request of a stack once the one below it was merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restacked {
    Rebased,
    Conflict,
    Unstacked,
    Unknown,
}
/// Waits for GitHub to rebase the task's branch, which was at `pushed`, onto its new base.
pub async fn restacked(app: &App, t: &Task, dir: &str, pushed: &str, onto: &str) -> Restacked {
    let (Some(pr), Ok(api)) = (of_url(t.pr_url.as_deref()), Api::of(app, t, dir)) else { return Restacked::Unknown };
    let until = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(p) = api.pull(&pr).await {
            if !p.open() {
                return Restacked::Unknown;
            }
            if p.stack.is_none() {
                set_stack(app, &t.id, None).await;
                say(app, &t.id, "Its pull request isn't in a stack on GitHub any more, so the board restacks it");
                return Restacked::Unstacked;
            }
            if p.head.sha.as_deref().is_some_and(|sha| sha != pushed) {
                return Restacked::Rebased;
            }
            if p.base.name.as_deref() == Some(onto) && p.mergeable_state.as_deref() == Some("dirty") {
                return Restacked::Conflict;
            }
        }
        if tokio::time::Instant::now() >= until {
            return Restacked::Unknown;
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// Takes a stack on GitHub apart: a pull request in one can't have its base changed.
async fn unstack(app: &App, t: &Task, api: &Api<'_>, stack: i64) -> Tried<()> {
    let (Some(pr), Some(project)) = (of_url(t.pr_url.as_deref()), &t.project_id) else { return Ok(()) };
    if let Err(why) = api.call(&pr, &format!("stacks/{stack}/unstack"), &["-X", "POST"]).await
        && !why.contains("HTTP 404")
    {
        return Err(why);
    }
    let rows = app.read(|c| repo::project_tasks(c, project)).map_err(|e| e.text())?;
    for x in rows.iter().filter(|x| x.github_stack == Some(stack)) {
        app.links.tried().remove(&x.id);
        set_stack(app, &x.id, None).await;
        if x.id != t.id && x.status != Status::Done {
            say(app, &x.id, &format!("Its pull request was unstacked on GitHub, with {}'s", t.key));
        }
    }
    say(app, &t.id, "Unstacked its pull request on GitHub, so its base can be changed");
    Ok(())
}
/// Makes a pull request go to another branch. Whether it had to.
pub async fn retarget(app: &App, t: &Task, dir: &str, url: &str, to: &str) -> Tried<bool> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Based {
        base_ref_name: String,
    }
    let api = Api::of(app, t, dir).map_err(|e| e.text())?;
    let now = api.gh(&["pr", "view", url, "--json", "baseRefName"], "").await.ok().and_then(|out| read::<Based>(&out));
    if now.is_some_and(|b| b.base_ref_name == to) {
        return Ok(false);
    }
    let stack = match (t.github_stack, of_url(t.pr_url.as_deref())) {
        (Some(stack), _) => Some(stack),
        (None, Some(pr)) => api.pull(&pr).await.and_then(|p| p.stack).map(|s| s.number),
        (None, None) => None,
    };
    if let Some(stack) = stack {
        unstack(app, t, &api, stack).await.map_err(|why| format!("it's in a stack on GitHub, which couldn't be unstacked: {why}"))?;
    }
    api.gh(&["pr", "edit", url, "--base", to], "gh pr edit failed").await.map(|_| true)
}
