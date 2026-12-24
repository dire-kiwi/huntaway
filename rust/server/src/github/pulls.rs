//! The tasks' pull requests.

use std::collections::HashMap;

use reqwest::Url;
use serde_json::Value;

use super::gh::{Call, gh};
use super::target::preview_for;
use crate::app::{App, Inner, spawn};
use crate::contract::types::{PreviewStatus, Project, Status, Task, TaskKind, WorktreeState};
use crate::error::{Res, invalid};
use crate::git::base::{account, has_work_to_merge, project_of, remote_base};
use crate::git::remote::github;
use crate::git::run::Tried;
use crate::platform::changes::Actor;
use crate::platform::json;
use crate::platform::text::{head, secs};
use crate::tasks::decide::PrApproval;
use crate::tasks::repo::{self, Edit, put};
use crate::{profiles, settings, tasks, warn};

/// The pull request of a task's branch, when its agent opened one and the task doesn't have it yet.
async fn find(app: &App, id: &str) -> Res<()> {
    let found = app.read(|t| {
        let Some(task) = repo::get(t, id)?.filter(|t| t.pr_url.is_none() && t.kind == TaskKind::Task) else { return Ok(None) };
        Ok(project_of(t, &task)?.map(|project| (task, project)))
    })?;
    let Some((task, project)) = found else { return Ok(()) };
    let Some(branch) = &task.branch else { return Ok(()) };
    let dir = app.config.expand(&project.repo_path);
    let on = github(app, &dir, remote_base(app, &task, &project).await?.as_deref()).await;
    let own = task.worktree_path.as_deref().filter(|_| task.worktree_state == WorktreeState::Ready);
    let mut args = vec!["pr", "view", branch, "--json", "url"];
    args.extend(on.iter().flat_map(|on| ["--repo", on.repo.as_str()]));
    let Some(answer) = ask(app, &task, own.unwrap_or(&dir), &args, 30).await else { return Ok(()) };
    let Some(url) = answer["url"].as_str().filter(|u| u.starts_with("https://")) else { return Ok(()) };
    let set = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.pr_url = Some(url.to_owned()));
        t.pr_url.is_none().then_some(edit)
    };
    tasks::unless_gone(tasks::change(app, id, Actor::Board, set).await).map(drop)
}
/// Looks for the pull request its agent may have opened for a task, in the background.
pub fn find_later(app: &App, task: &str) {
    let (app, task) = (app.clone(), task.to_owned());
    spawn("github", async move { find(&app, &task).await });
}

/// What `gh` answers about a task's pull request, if it does.
async fn ask(app: &Inner, task: &Task, dir: &str, args: &[&str], limit: u64) -> Option<Value> {
    let account = account(app, task).ok()?;
    match gh(app, args, Call { cwd: Some(dir), account: account.as_deref(), limit: Some(secs(limit)), ..Call::default() }).await {
        Ok(out) if out.ok() => json::from_str(&out.stdout).ok(),
        Ok(_) => None,
        Err(why) => {
            warn!("github", "couldn't ask GitHub about the pull request of task {}: {why}", task.id);
            None
        }
    }
}

/// Whether a task has work that isn't merged yet: on its branch, with no pull request or one that is open.
pub async fn unmerged(app: &Inner, task: &Task) -> Res<bool> {
    if task.kind != TaskKind::Task || task.task_type.is_some() || !has_work_to_merge(app, task).await? {
        return Ok(false);
    }
    let (Some(url), Some(project)) = (&task.pr_url, app.read(|t| project_of(t, task))?) else { return Ok(true) };
    let answer = ask(app, task, &app.config.expand(&project.repo_path), &["pr", "view", url, "--json", "state"], 5).await;
    Ok(answer.is_none_or(|pr| pr["state"] != "MERGED"))
}

/// Whether reviewers approved a pull request, by GitHub's own word or, where the repository asks for no reviews, by the
/// last verdict of each who may give one.
fn approved(pr: &Value) -> bool {
    match pr["reviewDecision"].as_str() {
        Some("APPROVED") => return true,
        Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED") => return false,
        _ => {}
    }
    let mut verdicts: HashMap<&str, &str> = HashMap::new();
    for r in pr["reviews"].as_array().into_iter().flatten() {
        let (Some(who), Some(said)) = (r["author"]["login"].as_str(), r["state"].as_str()) else { continue };
        let may = matches!(r["authorAssociation"].as_str(), Some("OWNER" | "MEMBER" | "COLLABORATOR"));
        match said {
            "APPROVED" if may => drop(verdicts.insert(who, said)),
            "CHANGES_REQUESTED" => drop(verdicts.insert(who, said)),
            "DISMISSED" => drop(verdicts.remove(who)),
            _ => {}
        }
    }
    !verdicts.is_empty() && verdicts.values().all(|v| *v == "APPROVED")
}
/// Whether a task's pull request has to be approved on GitHub before it is merged, and whether it is.
pub async fn approval(app: &Inner, task: &Task, url: Option<&str>) -> Res<PrApproval> {
    let (project, profile) = app.read(|t| Ok((project_of(t, task)?, profiles::get(t, &task.profile_id)?)))?;
    let Some(project) = project.filter(|p| p.pull_requests && task.branch.is_some()) else { return Ok(PrApproval::NotRequired) };
    if !project.require_pr_approval.or(profile.map(|p| p.require_pr_approval)).unwrap_or(false) {
        return Ok(PrApproval::NotRequired);
    }
    let dir = app.config.expand(&project.repo_path);
    if github(app, &dir, remote_base(app, task, &project).await?.as_deref()).await.is_none() {
        return Ok(PrApproval::NotRequired);
    }
    let (approved, error) = match url {
        None => (false, Some("the task has no pull request yet; open one and get it approved on GitHub first")),
        Some(url) => match ask(app, task, &dir, &["pr", "view", url, "--json", "reviewDecision,reviews"], 30).await {
            Some(pr) => (approved(&pr), None),
            None => (false, Some("couldn't read the pull request's reviews from GitHub")),
        },
    };
    Ok(PrApproval::Required { url: url.map(str::to_owned), approved, error: error.map(str::to_owned) })
}

/// Whether a preview is there yet, as the user's browser would find it.
pub async fn preview_status(app: &Inner, url: &str) -> Res<PreviewStatus> {
    let to = Url::parse(url).ok().filter(|u| ["http", "https"].contains(&u.scheme())).ok_or_else(|| invalid("url", "url must be http(s)"))?;
    let host = to.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let here = host == "localhost" || host.ends_with(".localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let proxy = app.read(|t| settings::host::get(t))?.socks_proxy.filter(|_| !here);
    let client = match &proxy {
        // The proxy finds the name's address, as it does for the browser.
        Some(at) => reqwest::Proxy::all(at.replacen("socks5:", "socks5h:", 1)).and_then(|p| reqwest::Client::builder().proxy(p).build()),
        None => Ok(app.http.clone()),
    };
    let answer = async { client?.get(to).send().await };
    let why = match tokio::time::timeout(secs(5), answer).await {
        Ok(Ok(res)) => {
            let status = i64::from(res.status().as_u16());
            return Ok(PreviewStatus { up: status == 200, status: Some(status), error: None });
        }
        Ok(Err(e)) => e.to_string(),
        Err(_) => "timed out after 5 seconds".into(),
    };
    let error = proxy.map_or_else(|| why.clone(), |at| format!("{why}, through the SOCKS proxy {at}"));
    Ok(PreviewStatus { up: false, status: None, error: Some(error) })
}

/// Fills in the previews of the pull requests once the project says where they are, but for those the user set.
pub fn follow_previews(app: &App, before: &Project, after: &Project) -> Res<()> {
    let preview = |p: &Project, t: &Task| p.pr_preview_url.as_deref().and_then(|template| preview_for(template, t.pr_url.as_deref()));
    app.tx(|t| {
        for task in repo::project_tasks(t, &after.id)?.iter().filter(|t| t.kind == TaskKind::Task) {
            let ours = if task.preview_url.is_some() { task.preview_url == preview(before, task) } else { task.status != Status::Done };
            let now = preview(after, task);
            if ours && now != task.preview_url {
                tasks::change_in(t, &task.id, &Actor::Board, |task| {
                    let mut edit = Edit::of(task);
                    put!(edit.preview_url = now);
                    Some(edit)
                })?;
            }
        }
        Ok(())
    })
}

/// A pull request as `gh` shows it.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct View {
    pub state: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub head_ref_oid: String,
    pub is_cross_repository: bool,
    pub url: String,
}

fn is_none(stderr: &str) -> bool {
    let said = stderr.to_lowercase();
    ["no pull request found", "no pull requests found", "could not resolve to a pullrequest"].iter().any(|n| said.contains(n))
}

/// A pull request by its number, URL or branch; none when there isn't one.
pub async fn view(app: &Inner, dir: &str, account: Option<&str>, which: &str, repo: Option<&str>) -> Tried<Option<View>> {
    let mut args = vec!["pr", "view", which];
    args.extend(repo.into_iter().flat_map(|r| ["--repo", r]));
    args.extend(["--json", "state,headRefName,baseRefName,headRefOid,isCrossRepository,url"]);
    let out = gh(app, &args, Call { cwd: Some(dir), account, limit: Some(secs(30)), ..Call::default() }).await?;
    if out.ok() {
        return json::from_str(&out.stdout).map(Some).map_err(|_| format!("unexpected answer from gh: {}", head(out.stdout.trim(), 200)));
    }
    match out.stderr.trim() {
        said if is_none(said) => Ok(None),
        "" => Err(format!("gh pr view exited with {}", out.code)),
        said => Err(said.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_pull_request_is_approved_by_who_may() {
        let review = |who: &str, state: &str, association: &str| json!({"author": {"login": who}, "state": state, "authorAssociation": association});
        let by = |reviews: Vec<Value>| approved(&json!({"reviewDecision": "", "reviews": reviews}));
        assert!(approved(&json!({"reviewDecision": "APPROVED"})) && !approved(&json!({"reviewDecision": "REVIEW_REQUIRED"})));
        assert!(!by(vec![]) && by(vec![review("a", "APPROVED", "MEMBER")]) && !by(vec![review("a", "APPROVED", "NONE")]));
        assert!(!by(vec![review("a", "APPROVED", "OWNER"), review("b", "CHANGES_REQUESTED", "NONE")]));
        assert!(by(vec![review("a", "CHANGES_REQUESTED", "OWNER"), review("a", "COMMENTED", "OWNER"), review("a", "APPROVED", "OWNER")]));
        assert!(!by(vec![review("a", "APPROVED", "OWNER"), review("a", "DISMISSED", "OWNER")]));
    }
}
