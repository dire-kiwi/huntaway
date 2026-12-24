//! Where a repository's branches are pushed to, and whether that is GitHub.

use crate::app::Inner;
use crate::platform::proc::proc;
use crate::platform::text::{secs, some};
use crate::prompts::code_task::Github;

use super::run::git;

pub fn is_github(host: &str) -> bool {
    ["github.com", "www.github.com", "ssh.github.com"].contains(&host)
}

/// A remote's host and `owner/name`.
pub fn parse(url: &str) -> Option<(String, String)> {
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => url.split_once(':').filter(|(host, _)| !host.contains('/'))?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then(|| (host, path.to_owned()))
}

/// Whether a remote's host may be a name in the user's ssh config, which stands for another.
fn is_alias(url: &str, host: &str) -> bool {
    let ssh = !url.contains("://") || ["ssh://", "git+ssh://", "ssh+git://"].iter().any(|p| url.starts_with(p));
    ssh && !is_github(host) && !host.starts_with('-') && host.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

async fn ssh_host(app: &Inner, host: &str) -> String {
    let said = proc(&app.config.ssh_bin).args(["-G", "--", host]).envs(app.config.agent_env()).limit(secs(5)).run().await;
    let name = said.ok().and_then(|o| o.stdout.lines().find_map(|l| l.strip_prefix("hostname ")).and_then(some));
    name.map_or_else(|| host.to_owned(), |n| n.to_lowercase())
}

/// The remote a branch off `base` is pushed to, and its URL.
pub async fn push_remote(app: &Inner, repo: &str, base: Option<&str>) -> Option<(String, String)> {
    let git = git(app, repo);
    let listed = git.ok(&["remote"]).await.ok()?;
    let remotes: Vec<&str> = listed.lines().map(str::trim).filter(|r| !r.is_empty()).collect();
    let upstream = match base.filter(|b| !b.is_empty()) {
        Some(base) => git.says(&["config", &format!("branch.{base}.remote")]).await,
        None => None,
    };
    let upstream = upstream.filter(|u| remotes.contains(&u.as_str()));
    let remote = upstream.or_else(|| remotes.contains(&"origin").then(|| "origin".into())).or_else(|| match remotes[..] {
        [only] => Some(only.to_owned()),
        _ => None,
    })?;
    let url = git.ok(&["remote", "get-url", "--push", &remote]).await.ok()?;
    Some((remote, url.trim().to_owned()))
}

/// The host and repository a branch off `base` is pushed to.
pub async fn push_repo(app: &Inner, repo: &str, base: Option<&str>) -> Option<(String, String)> {
    let (_, url) = push_remote(app, repo, base).await?;
    resolved(app, &url).await
}
async fn resolved(app: &Inner, url: &str) -> Option<(String, String)> {
    let (host, name) = parse(url)?;
    Some((if is_alias(url, &host) { ssh_host(app, &host).await } else { host }, name))
}

/// The repository on GitHub that a branch off `base` is pushed to.
pub async fn github(app: &Inner, repo: &str, base: Option<&str>) -> Option<Github> {
    let (remote, url) = push_remote(app, repo, base).await?;
    let (host, repo) = resolved(app, &url).await?;
    is_github(&host).then_some(Github { remote, repo })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remotes_repository_is_read_from_its_url() {
        let gh = |repo: &str| Some(("github.com".to_owned(), repo.to_owned()));
        assert_eq!(parse("https://github.com/o/r.git"), gh("o/r"));
        assert_eq!(parse("https://me:secret@GitHub.com:443/o/r/"), gh("o/r"));
        assert_eq!(parse("git@github.com:o/r.git"), gh("o/r"));
        assert_eq!(parse("ssh://git@github.com:22/o/r"), gh("o/r"));
        for none in ["/srv/r.git", "./a/b:c/d", "https://github.com", "https://github.com/o", "https://github.com/a/b/c", "git@github.com:r"] {
            assert_eq!(parse(none), None, "{none}");
        }
    }

    #[test]
    fn only_an_ssh_name_may_stand_for_another() {
        assert!(is_alias("git@work:o/r", "work") && is_alias("ssh://git@work/o/r", "work"));
        assert!(!is_alias("https://work/o/r", "work") && !is_alias("git@github.com:o/r", "github.com") && !is_alias("git@-x:o/r", "-x"));
    }
}
