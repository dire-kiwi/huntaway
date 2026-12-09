//! `profiles.githubAccounts` and `profiles.githubRepos` (apps/server/src/rpc/githubRepos.ts; 6.11, R5.3): the accounts
//! gh is signed in to and the repositories an account can clone, gh's failures the lists' `error`. `projects.clone`
//! and `projects.createOnGithub` (R7.14): cloning and creating, with their folder locks and rollbacks
//! (`huntaway_git::github::clone`).

use huntaway_protocol::rpc::github_repos as g;

use super::pens::board_fail;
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
    r.method::<g::ProjectsClone, _, _>(|call, p| async move {
        let repos = call.server.git().github.repos.clone();
        answer(repos.clone_project(&p.clone).await.map_err(board_fail))
    });
    r.method::<g::ProjectsCreateOnGithub, _, _>(|call, p| async move {
        let repos = call.server.git().github.repos.clone();
        answer(repos.create_project(&p.project).await.map_err(board_fail))
    });
}
