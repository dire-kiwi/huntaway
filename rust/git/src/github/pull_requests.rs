//! A task's pull request (apps/server/src/github/PullRequests.ts; docs/plan/inventory/04-git-review.md 2.11): finding
//! it once its agent's run ends, whether moving the task to Done would leave work of its unmerged, whether it needs and
//! has an approving review before a merge, whether a preview answers (`super::preview`), and previews following a
//! project's template. Pull requests are opened by the agents; the board only looks them up, as the task's GitHub
//! account and never as another.

use std::sync::Arc;
use std::time::Duration;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::PrApproval;
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_protocol::rpc::board::PreviewStatus;
use huntaway_store::rows::json::{Status, TaskKind, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::settings::host_settings;
use huntaway_store::rows::task::TaskRow;
use serde_json::Value;

use super::gh::{Gh, GhCallOptions};
use super::pr_watch::target::preview_for;
use super::preview::preview_status;
use crate::task_base::TaskBase;

/// Whether a pull request (as `gh pr view --json reviewDecision,reviews` prints it) is approved: GitHub's decision if
/// it has one, else each reviewer's standing verdict from their reviews in order (comments keep it, a dismissal clears
/// it) is an approval with no change request standing.
pub fn approved_by_reviews(v: &Value) -> bool {
    // `{reviewDecision?: unknown, reviews?: unknown[]}`, read leniently: anything else is no decision and no reviews.
    let pr = match v {
        Value::Object(o) if o.get("reviews").is_none_or(Value::is_array) => Some(o),
        _ => None,
    };
    let decision = pr
        .and_then(|o| o.get("reviewDecision"))
        .and_then(Value::as_str);
    if decision == Some("APPROVED") {
        return true;
    }
    // Required reviews GitHub doesn't count as met, or changes asked for.
    if matches!(decision, Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")) {
        return false;
    }
    let mut verdicts: Vec<(String, String)> = Vec::new();
    let reviews = pr
        .and_then(|o| o.get("reviews"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for raw in reviews {
        // `{author?: null | {login?: unknown}, state?: unknown, authorAssociation?: unknown}`.
        let Some(r) = raw.as_object() else { continue };
        let author = match r.get("author") {
            None | Some(Value::Null) => None,
            Some(Value::Object(a)) => Some(a),
            Some(_) => continue,
        };
        let who = author.and_then(|a| a.get("login")).and_then(Value::as_str);
        let st = r.get("state").and_then(Value::as_str);
        let (Some(who), Some(st)) = (who, st) else {
            continue;
        };
        // Anyone can review a public repository's pull request: only those with a say in the repository count.
        let assoc = r
            .get("authorAssociation")
            .and_then(Value::as_str)
            .unwrap_or("");
        if st == "APPROVED" && !["OWNER", "MEMBER", "COLLABORATOR"].contains(&assoc) {
            continue;
        }
        if st == "APPROVED" || st == "CHANGES_REQUESTED" {
            match verdicts.iter_mut().find(|(w, _)| w == who) {
                Some(v) => v.1 = st.to_owned(),
                None => verdicts.push((who.to_owned(), st.to_owned())),
            }
        } else if st == "DISMISSED" {
            verdicts.retain(|(w, _)| w != who);
        }
    }
    verdicts.iter().any(|(_, v)| v == "APPROVED")
        && !verdicts.iter().any(|(_, v)| v == "CHANGES_REQUESTED")
}

/// A task's pull request, as the board looks it up.
pub struct PullRequests {
    pub gh: Arc<Gh>,
    pub base: Arc<TaskBase>,
    pub areas: Arc<Areas>,
}

impl PullRequests {
    pub fn new(gh: Arc<Gh>, base: Arc<TaskBase>, areas: Arc<Areas>) -> PullRequests {
        PullRequests { gh, base, areas }
    }

    /// Whether a preview URL answers 200, asked from here through the host's SOCKS proxy if it has one
    /// (`previewStatus`).
    pub async fn preview_status(&self, url: &str) -> Result<PreviewStatus, Fail> {
        let proxy = self.areas.db.read(host_settings)?.socks_proxy;
        Ok(preview_status(proxy.as_deref(), url).await)
    }

    /// The JSON a gh command prints, as the task's account, or None when it fails.
    async fn gh_json(
        &self,
        task: &TaskRow,
        cwd: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Option<Value> {
        let account = self.base.account(task);
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let options = GhCallOptions {
            cwd: Some(cwd.to_owned()),
            ..GhCallOptions::as_account(account, timeout)
        };
        match self.gh.gh(&args, &options).await {
            Err(e) => {
                tracing::warn!(
                    module = "github",
                    "task={}: couldn't ask GitHub about its pull request: {}",
                    task.id,
                    e.message
                );
                None
            }
            Ok(out) if out.code != Some(0) => None,
            Ok(out) => huntaway_protocol::json_text::from_str(&out.stdout).ok(),
        }
    }

    /// Look up the pull request of a task's branch with gh as its GitHub account (once its agent's run ends) and keep
    /// its URL on the task, unless it has one or gets one meanwhile. The URL found, if any.
    pub async fn find(&self, id: &str) -> Option<String> {
        let task = self.base.reads.task(id)?;
        let branch = task.branch.clone()?;
        if task.pr_url.is_some() || task.kind != TaskKind::Task {
            return None;
        }
        let project = self.base.reads.project_of(&task)?;
        let repo_path = self.base.repo_of(&project);
        let dir = match (&task.worktree_path, task.worktree_state) {
            (Some(wt), WorktreeState::Ready) => wt.clone(),
            _ => repo_path.clone(),
        };
        // In the GitHub repository it's pushed to, which gh wouldn't pick from the remotes' fetch URLs if they're
        // elsewhere.
        let remote = self.base.remote_base(&task, &project).await;
        let where_ = self.base.github(&repo_path, remote.as_deref()).await;
        let mut args = vec!["pr", "view", branch.as_str(), "--json", "url"];
        if let Some(w) = &where_ {
            args.push("--repo");
            args.push(&w.repo);
        }
        let found = self
            .gh_json(&task, &dir, &args, Duration::from_secs(30))
            .await?;
        let url = found.get("url")?.as_str()?.to_owned();
        if !url.starts_with("https://") {
            return None;
        }
        // Unless it was set meanwhile.
        let set = url.clone();
        let _ = self
            .areas
            .tasks_change(
                id,
                move |t| {
                    t.pr_url.is_none().then(|| TaskColumns {
                        pr_url: Some(Some(set)),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        Some(url)
    }

    /// `find` in the background (a run's end doesn't wait on GitHub).
    pub fn find_later(self: &Arc<Self>, id: &str) {
        let me = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            me.find(&id).await;
        });
    }

    /// Whether moving a task to Done would leave work of its unmerged: it has work to merge and its pull request, if
    /// it has one, isn't merged on GitHub. A task with a document type has none. A pull request that can't be read in
    /// five seconds counts as not merged.
    pub async fn unmerged(&self, task: &TaskRow) -> bool {
        if task.kind != TaskKind::Task
            || task.task_type.is_some()
            || !self.base.has_work_to_merge(task).await
        {
            return false;
        }
        let Some(url) = &task.pr_url else {
            return true;
        };
        let Some(project) = self.base.reads.project_of(task) else {
            return true;
        };
        let pr = self
            .gh_json(
                task,
                &self.base.repo_of(&project),
                &["pr", "view", url, "--json", "state"],
                Duration::from_secs(5),
            )
            .await;
        !pr.is_some_and(|p| p.get("state") == Some(&Value::String("MERGED".into())))
    }

    /// Whether a task needs an approving review on its pull request to go to Ready for merge (its project's
    /// `require_pr_approval`, else its profile's), and whether the pull request it will have (`url`) has one.
    pub async fn approval(&self, task: &TaskRow, url: Option<&str>) -> PrApproval {
        let project: Option<ProjectRow> = self.base.reads.project_of(task);
        let profile = self.base.reads.profile(&task.profile_id);
        let required = project
            .as_ref()
            .and_then(|p| p.require_pr_approval)
            .or_else(|| profile.as_ref().map(|p| p.require_pr_approval))
            .unwrap_or(false);
        // Agents open a pull request only for a task with its own branch, in a project that has them, pushed to
        // GitHub.
        let Some(project) = project else {
            return PrApproval::NotRequired;
        };
        if !project.pull_requests || !required || task.branch.is_none() {
            return PrApproval::NotRequired;
        }
        let repo_path = self.base.repo_of(&project);
        let remote = self.base.remote_base(task, &project).await;
        if self
            .base
            .github(&repo_path, remote.as_deref())
            .await
            .is_none()
        {
            return PrApproval::NotRequired;
        }
        let answer = |approved: bool, error: Option<&str>| PrApproval::Required {
            url: url.map(str::to_owned),
            approved,
            error: error.map(str::to_owned),
        };
        let Some(url) = url else {
            return answer(
                false,
                Some(
                    "the task has no pull request yet; open one and get it approved on GitHub first",
                ),
            );
        };
        match self
            .gh_json(
                task,
                &repo_path,
                &["pr", "view", url, "--json", "reviewDecision,reviews"],
                Duration::from_secs(30),
            )
            .await
        {
            None => answer(
                false,
                Some("couldn't read the pull request's reviews from GitHub"),
            ),
            Some(pr) => answer(approved_by_reviews(&pr), None),
        }
    }

    /// A project's preview template changed from `before`'s to `after`'s: its tasks' previews of their pull requests
    /// follow it. A preview set otherwise stays, and done tasks without one get none.
    pub async fn follow_previews(&self, before: Option<&str>, after: Option<&str>, project: &str) {
        for t in self.base.reads.project_tasks(project) {
            if t.kind != TaskKind::Task {
                continue;
            }
            let ours = match &t.preview_url {
                Some(p) => Some(p.as_str()) == preview_for(before, t.pr_url.as_deref()).as_deref(),
                None => t.status != Status::Done,
            };
            let preview = preview_for(after, t.pr_url.as_deref());
            if !ours || preview == t.preview_url {
                continue;
            }
            // Unless the task changed meanwhile.
            let (was_preview, was_pr) = (t.preview_url.clone(), t.pr_url.clone());
            let _ = self
                .areas
                .tasks_change(
                    &t.id,
                    move |now| {
                        (now.preview_url == was_preview && now.pr_url == was_pr).then(|| {
                            TaskColumns {
                                preview_url: Some(preview),
                                ..Default::default()
                            }
                        })
                    },
                    &Actor::Board,
                )
                .await;
        }
    }
}

// The `approvedByReviews` cases of apps/server/src/github/prWatch/pr.test.ts ("approval on GitHub").
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reviewers_standing_verdict_survives_their_comments() {
        let r = |who: &str, state: &str| json!({ "author": { "login": who }, "state": state, "authorAssociation": "MEMBER" });
        assert!(approved_by_reviews(
            &json!({ "reviewDecision": "APPROVED" })
        ));
        assert!(!approved_by_reviews(
            &json!({ "reviewDecision": "REVIEW_REQUIRED", "reviews": [r("a", "APPROVED")] })
        ));
        assert!(approved_by_reviews(
            &json!({ "reviewDecision": "", "reviews": [r("a", "APPROVED"), r("a", "COMMENTED")] })
        ));
        assert!(!approved_by_reviews(
            &json!({ "reviews": [r("a", "APPROVED"), r("b", "CHANGES_REQUESTED")] })
        ));
        assert!(!approved_by_reviews(
            &json!({ "reviews": [r("a", "APPROVED"), r("a", "DISMISSED")] })
        ));
        assert!(!approved_by_reviews(
            &json!({ "reviews": [{ "author": { "login": "x" }, "state": "APPROVED", "authorAssociation": "NONE" }] })
        ));
        assert!(!approved_by_reviews(&json!(null)));
    }
}
