//! The GitHub repository a task's pull request goes to, from its repository's remotes
//! (apps/server/src/git/worktree/remote.ts; inventory 04, section 2.11).

use std::time::Duration;

use huntaway_platform::proc::{Proc, RunOptions};

use crate::git::Git;
use crate::paths::lines;

/// The GitHub repository a task's pull request goes to: the remote to push to, and the repository's `OWNER/REPO`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Github {
    pub remote: String,
    pub repo: String,
}

/// Whether a remote's host is github.com's (its web, or SSH over HTTPS's port).
pub fn is_github_com(host: &str) -> bool {
    matches!(host, "github.com" | "www.github.com" | "ssh.github.com")
}

/// The host (lowercase) and `OWNER/REPO` of a remote URL with a path of that shape, on any host:
/// `git@github.com:o/r.git`, `https://github.com/o/r`, `ssh://git@ssh.github.com:443/o/r.git` and the like.
pub fn remote_repo(url: &str) -> Option<(String, String)> {
    let (host, path) = if let Some(scheme) = url.find("://") {
        let rest = &url[scheme + 3..];
        let slash = rest.find('/')?;
        (&rest[..slash], &rest[slash + 1..])
    } else {
        // scp-like `[user@]host:path`; a local path has a slash before any colon.
        let colon = url.find(':')?;
        let host = &url[..colon];
        if host.contains('/') {
            return None;
        }
        (host, &url[colon + 1..])
    };
    let host = host
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let mut path = path.trim_matches('/');
    if let Some(p) = path.strip_suffix(".git") {
        path = p;
    }
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [owner, name] if !owner.is_empty() && !name.is_empty() => {
            Some((host, format!("{owner}/{name}")))
        }
        _ => None,
    }
}

/// Whether a remote URL is an SSH one whose host may be an alias in the SSH config (`git@github-work:o/r.git`).
pub fn ssh_alias(url: &str, host: &str) -> bool {
    let ssh = !url.contains("://")
        || ["ssh://", "git+ssh://", "ssh+git://"]
            .iter()
            .any(|p| url.starts_with(p));
    ssh && !is_github_com(host)
        && !host.starts_with('-')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The host an SSH alias stands for, as `ssh -G` has it (with `config`, else the user's SSH config); the host as it
/// is when ssh can't say.
pub async fn ssh_hostname(config: Option<&str>, host: &str) -> String {
    let mut args: Vec<&str> = Vec::new();
    if let Some(c) = config {
        args.extend(["-F", c]);
    }
    args.extend(["-G", "--", host]);
    let out = Proc::new()
        .run(
            "ssh",
            &args,
            RunOptions {
                timeout: Some(Duration::from_secs(5)),
                ..Default::default()
            },
        )
        .await;
    match out {
        Ok(o) if o.code == 0 => {
            let name = lines(&o.stdout)
                .into_iter()
                .find_map(|l| l.strip_prefix("hostname "))
                .map(|n| n.trim().to_lowercase());
            match name {
                Some(n) if !n.is_empty() => n,
                _ => host.to_owned(),
            }
        }
        _ => host.to_owned(),
    }
}

/// The remote [`github`] picks for a task branched from `base`, and its push URL.
pub async fn push_remote(g: &Git, repo: &str, base: Option<&str>) -> Option<(String, String)> {
    let listed = g.run(repo, &["remote"]).await.ok()?;
    if !listed.ok {
        return None;
    }
    let remotes: Vec<&str> = lines(&listed.stdout)
        .into_iter()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    let upstream = match base {
        None | Some("") => None,
        Some(b) => g
            .run(repo, &["config", &format!("branch.{b}.remote")])
            .await
            .ok()
            .map(|o| o.stdout.trim().to_owned()),
    };
    let remote = match upstream {
        Some(u) if remotes.contains(&u.as_str()) => u,
        _ if remotes.contains(&"origin") => "origin".to_owned(),
        _ if remotes.len() == 1 => remotes[0].to_owned(),
        _ => return None,
    };
    let url = g
        .ok(repo, &["remote", "get-url", "--push", &remote])
        .await
        .ok()?;
    Some((remote, url.trim().to_owned()))
}

/// The host and `OWNER/REPO` that a task branched from `base` in `repo` pushes to, as [`github`] picks the remote, on
/// any host.
pub async fn push_repo(
    g: &Git,
    ssh_config: Option<&str>,
    repo: &str,
    base: Option<&str>,
) -> Option<(String, String)> {
    let (_, url) = push_remote(g, repo, base).await?;
    let (host, r) = remote_repo(&url)?;
    let host = if ssh_alias(&url, &host) {
        ssh_hostname(ssh_config, &host).await
    } else {
        host
    };
    Some((host, r))
}

/// Where a task branched from `base` in `repo` opens its pull request, if that's on GitHub: `base`'s upstream remote,
/// or else `origin` (or the only remote), going by where it pushes to.
pub async fn github(
    g: &Git,
    ssh_config: Option<&str>,
    repo: &str,
    base: Option<&str>,
) -> Option<Github> {
    let (remote, url) = push_remote(g, repo, base).await?;
    let (host, r) = remote_repo(&url)?;
    let host = if ssh_alias(&url, &host) {
        ssh_hostname(ssh_config, &host).await
    } else {
        host
    };
    is_github_com(&host).then_some(Github { remote, repo: r })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `OWNER/REPO` from a remote URL on github.com.
    fn github_repo(url: &str) -> Option<String> {
        remote_repo(url).and_then(|(h, r)| is_github_com(&h).then_some(r))
    }

    // TaskBase.test.ts: reads GitHub remotes.
    #[test]
    fn reads_github_remotes() {
        for url in [
            "git@github.com:o/r.git",
            "github.com:o/r",
            "https://github.com/o/r",
            "https://github.com/o/r.git/",
            "https://x:token@github.com/o/r.git",
            "ssh://git@ssh.github.com:443/o/r.git",
            "git://GitHub.com/o/r",
        ] {
            assert_eq!(github_repo(url).as_deref(), Some("o/r"), "{url}");
        }
        for url in [
            "git@gitlab.com:o/r.git",
            "https://example.com/github.com/o/r",
            "/srv/git/o/r.git",
            "./github.com:o/r",
            "https://github.com/o",
            "https://github.com/o/r/pull/1",
        ] {
            assert_eq!(github_repo(url), None, "{url}");
        }
    }
}
