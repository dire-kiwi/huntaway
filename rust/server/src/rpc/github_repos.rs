//! `profiles.githubAccounts` and `profiles.githubRepos` (apps/server/src/rpc/githubRepos.ts; 6.11, R5.3): the accounts
//! gh is signed in to and the repositories an account can clone, gh's failures the lists' `error`. `projects.clone`
//! and `projects.createOnGithub` (cloning and creating, with their folder locks and rollbacks) are R7.14's: the
//! catalog answers them `Unavailable` until then.

use huntaway_protocol::rpc::github_repos as g;

use super::{Registry, answer, success};
use crate::profiles::checks::check_github_account;

pub fn register(r: &mut Registry) {
    r.method::<g::ProfilesGithubAccounts, _, _>(|call, ()| async move {
        success(call.server.git().github.repos.accounts().await)
    });
    r.method::<g::ProfilesGithubRepos, _, _>(|call, p| async move {
        let account = match check_github_account(p.account.flatten().as_deref()) {
            Ok(a) => a,
            Err(e) => return answer::<()>(Err(e)),
        };
        let q = p.q.flatten();
        success(
            call.server
                .git()
                .github
                .repos
                .list(account.as_deref(), q.as_deref())
                .await,
        )
    });
}
