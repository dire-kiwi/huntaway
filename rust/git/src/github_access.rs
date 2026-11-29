//! What the git area needs of GitHub (apps/server/src/git/GitHubAccess.ts), which sits below it in the dependency
//! order: an HTTPS fetch authenticated as a task's GitHub account (the old `authenticate_fetch`), and a pull request
//! read as that account (a task starting from a pull request). The interface is the git area's; the live one is the
//! github area's (`gh`, R5.3). 4.8's `restacked`, `retarget` and `linkStacks` come with `Restack` (R5.5).

use std::future::Future;
use std::pin::Pin;

use crate::git::Env;

/// A boxed future, for the traits other areas implement.
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// gh couldn't be run, the account isn't signed in to it, or GitHub didn't answer: `reason` says which.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct GitHubUnavailable {
    pub reason: String,
}

/// A pull request as `gh pr view --json state,headRefName,baseRefName,headRefOid,isCrossRepository,url` gives it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestView {
    pub state: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub head_ref_oid: String,
    pub is_cross_repository: bool,
    pub url: String,
}

pub trait GitHubAccess: Send + Sync {
    /// The environment for a fetch from `remote_url` (as git resolves the remote, `insteadOf` applied) in `cwd`,
    /// authenticated as `account` over HTTPS on its host (`GIT_CONFIG_*` settings and the token). Empty with no
    /// account, and for SSH, local and other hosts' remotes (git's own authentication).
    fn fetch_env<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        remote_url: &'a str,
    ) -> BoxFut<'a, Env>;

    /// `gh pr view <ref> [--repo R] --json state,headRefName,baseRefName,headRefOid,isCrossRepository,url` in `cwd` as
    /// `account` (gh's active account with none); None when there is no such pull request.
    fn pull_request<'a>(
        &'a self,
        cwd: &'a str,
        account: Option<&'a str>,
        reference: &'a str,
        repo: Option<&'a str>,
    ) -> BoxFut<'a, Result<Option<PullRequestView>, GitHubUnavailable>>;
}

/// No gh (`GitHubAccess.layerNone`): fetches use git's own authentication, and no pull request can be read.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGitHub;

impl GitHubAccess for NoGitHub {
    fn fetch_env<'a>(&'a self, _: &'a str, _: Option<&'a str>, _: &'a str) -> BoxFut<'a, Env> {
        Box::pin(async { Vec::new() })
    }

    fn pull_request<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
        _: &'a str,
        _: Option<&'a str>,
    ) -> BoxFut<'a, Result<Option<PullRequestView>, GitHubUnavailable>> {
        Box::pin(async {
            Err(GitHubUnavailable {
                reason: "GitHub isn't available on this server".into(),
            })
        })
    }
}
