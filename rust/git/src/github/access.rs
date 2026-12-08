//! What the git area needs of GitHub ([`GitHubAccess`]), as [`Gh`] runs it (apps/server/src/github/GitHubAccessLive.ts):
//! an HTTPS fetch as a task's account, and a pull request read as it (a task that starts from a pull request). Without
//! GitHub's stacks, which come with `Restack` (R5.5).

use std::sync::Arc;
use std::time::Duration;

use super::gh::{Gh, GhCallOptions};
use super::js;
use crate::git::Env;
use crate::github_access::{BoxFut, GitHubAccess, GitHubUnavailable, PullRequestView};

const FIELDS: &str = "state,headRefName,baseRefName,headRefOid,isCrossRepository,url";

/// What gh says when there's no such pull request (rather than that it couldn't ask).
fn none_found(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("no pull request found")
        || s.contains("no pull requests found")
        || s.contains("could not resolve to a pullrequest")
}

/// [`GitHubAccess`] over `gh` (`GitHubAccessLive`).
pub struct GitHubAccessLive {
    pub gh: Arc<Gh>,
}

impl GitHubAccess for GitHubAccessLive {
    fn fetch_env<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        remote_url: &'a str,
    ) -> BoxFut<'a, Env> {
        Box::pin(async move {
            self.gh
                .fetch_env(cwd, account, remote_url)
                .await
                .into_iter()
                .collect()
        })
    }

    fn pull_request<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        reference: &'a str,
        repo: Option<&'a str>,
    ) -> BoxFut<'a, Result<Option<PullRequestView>, GitHubUnavailable>> {
        Box::pin(async move {
            let mut args = vec!["pr".to_owned(), "view".to_owned(), reference.to_owned()];
            if let Some(r) = repo {
                args.push("--repo".into());
                args.push(r.to_owned());
            }
            args.push("--json".into());
            args.push(FIELDS.into());
            let options = GhCallOptions {
                cwd: Some(cwd.to_owned()),
                ..GhCallOptions::as_account(account.map(str::to_owned), Duration::from_secs(30))
            };
            let out = self
                .gh
                .gh(&args, &options)
                .await
                .map_err(|e| GitHubUnavailable { reason: e.message })?;
            if out.code == Some(0) {
                return huntaway_protocol::json_text::from_str::<PullRequestView>(&out.stdout)
                    .map(Some)
                    .map_err(|_| GitHubUnavailable {
                        reason: format!(
                            "unexpected answer from gh: {}",
                            js::js_trim(&out.stdout)
                                .chars()
                                .take(200)
                                .collect::<String>()
                        ),
                    });
            }
            if none_found(&out.stderr) {
                return Ok(None);
            }
            let err = js::js_trim(&out.stderr);
            Err(GitHubUnavailable {
                reason: if err.is_empty() {
                    format!(
                        "gh pr view exited with {}",
                        out.code.map_or("null".to_owned(), |c| c.to_string())
                    )
                } else {
                    err.to_owned()
                },
            })
        })
    }
}
