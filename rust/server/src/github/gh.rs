//! Running `gh` as an account: with its token, in a config folder of its own that goes once `gh` is done.

use std::collections::HashMap;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;

use super::accounts::{self, Account, Env, GH_FIXED_ENV, GIT_TOKEN_ENV, Help, git_config, help_command, no_repo_commands, set};
use super::commands::{Command, clip, command, merges, pr_from_url, trimmed};
use crate::app::Inner;
use crate::git::run::git;
use crate::platform::json;
use crate::platform::proc::{Out, find_on_path, proc};
use crate::platform::text::{secs, uuid};
use crate::warn;

/// How long an agent's command may run.
const TIMEOUT: Duration = secs(600);
const STALE_CONFIG: Duration = secs(24 * 3600);
const MERGE_POLL: Duration = secs(2);
const MERGE_FOR: Duration = secs(600);

/// A folder that only this user reads, and that goes with this.
pub struct Private(String);
impl Private {
    pub fn path(&self) -> &str {
        &self.0
    }
}
impl Drop for Private {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
/// A config folder with the account's login, where nothing else of the user's `gh` is.
pub fn account_config(root: &str, a: &Account, token: &str) -> Result<Private, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("couldn't create {root}: {e}"))?;
    // Left behind by a process that was killed while gh ran.
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE_CONFIG));
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let dir = Private(format!("{root}/{}", uuid()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir.0).map_err(|e| format!("couldn't create {}: {e}", dir.0))?;
    let file = format!("{}/hosts.yml", dir.0);
    let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file);
    written.and_then(|mut f| std::io::Write::write_all(&mut f, a.hosts_yml(token).as_bytes())).map_err(|e| format!("couldn't write {file}: {e}"))?;
    Ok(dir)
}
fn config_root(app: &Inner) -> String {
    format!("{}/huntaway/gh-account", app.config.cache_dir)
}

fn fixed() -> Env {
    GH_FIXED_ENV.iter().map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))).collect()
}

/// An account's token, from `gh`'s logins and not from the environment.
pub async fn token(app: &Inner, a: &Account) -> Result<String, String> {
    let out = proc(&app.config.gh_bin).args(a.token_args()).envs(app.config.agent_env()).envs(accounts::without_tokens()).limit(secs(30)).run().await;
    let out = out.map_err(|e| format!("couldn't get a token for the GitHub account {}: couldn't run gh ({e})", a.name()))?;
    let token = out.stdout.trim();
    if out.ok() && !token.is_empty() { Ok(token.to_owned()) } else { Err(a.not_signed_in(&out.stderr)) }
}

fn named(name: &str) -> Result<Account, String> {
    Account::parse(name).ok_or_else(|| format!("the GitHub account {name} isn't one gh can use"))
}

#[derive(Clone, Copy, Default)]
pub struct Call<'a> {
    pub cwd: Option<&'a str>,
    pub account: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub limit: Option<Duration>,
    /// Whether git may run what the repository's settings say.
    pub plain: bool,
}
/// Runs `gh` for the board itself.
pub async fn gh(app: &Inner, args: &[&str], call: Call<'_>) -> Result<Out, String> {
    let mut p = proc(&app.config.gh_bin).args(args.iter().copied()).envs(app.config.agent_env()).envs(fixed());
    let login = match call.account {
        Some(name) => {
            let a = named(name)?;
            Some((account_config(&config_root(app), &a, &token(app, &a).await?)?, a))
        }
        None => None,
    };
    if let Some((dir, a)) = &login {
        p = p.envs(a.env(dir.path()));
    }
    if !call.plain {
        p = p.envs(no_repo_commands());
    }
    p = p.envs([("GH_REPO".to_owned(), call.repo.map(str::to_owned))]);
    if let Some(cwd) = call.cwd {
        p = p.cwd(cwd);
    }
    p.limit(call.limit.unwrap_or(secs(60))).run().await.map_err(|e| format!("couldn't run gh: {e}"))
}

/// What git needs to fetch from a remote as an account: nothing, unless it is on the account's host.
pub async fn fetch_env(app: &Inner, dir: &str, account: Option<&str>, remote: &str) -> Env {
    let url = remote.trim();
    let Some(a) = account.and_then(Account::parse) else { return vec![] };
    if !url.to_ascii_lowercase().starts_with("https://") || accounts::url_host(url).as_deref() != Some(&a.host) {
        return vec![];
    }
    let resets = header_resets(app, dir).await;
    let token = match a.check_git_urls(&[url.to_owned()]) {
        Some(why) => Err(why),
        None => token(app, &a).await,
    };
    match token {
        Ok(token) => {
            let mut env = git_config(&[resets, a.git_credentials().to_vec()].concat());
            set(&mut env, GIT_TOKEN_ENV, token);
            env
        }
        Err(why) => {
            warn!("github", "a fetch from {url} as {} gets no credentials: {why}", a.name());
            git_config(&[resets, vec![format!("credential.https://{}.helper=", a.host)]].concat())
        }
    }
}
async fn header_resets(app: &Inner, dir: &str) -> Vec<String> {
    let set = git(app, dir).run(&["config", "--get-regexp", r"^http\..*extraheader$"]).await;
    accounts::header_resets(&set.map(|o| o.stdout).unwrap_or_default())
}

/// What a command of an agent's is given for its own `gh` to act as the account. The shell never sees the token.
pub async fn shell_env(app: &Inner, account: Option<&str>) -> Result<Env, String> {
    let Some(name) = account else { return Ok(vec![]) };
    let a = named(name)?;
    token(app, &a).await?;
    let shims = app.dir.file("gh-shim");
    let shim_dir = shims.to_string_lossy().into_owned();
    let path: Vec<&str> = app.config.path.split(':').filter(|d| *d != shim_dir && !d.is_empty()).collect();
    let real = if app.config.gh_bin.contains('/') { Some(app.config.gh_bin.clone()) } else { find_on_path(&path.join(":"), &app.config.gh_bin) };
    let real = real.ok_or("gh isn't installed")?;
    write_shim(&shims, &accounts::shim_script(&app.config.exe)).map_err(|e| format!("couldn't write {shim_dir}/gh: {e}"))?;
    let mut env = Env::new();
    set(&mut env, "PATH", [&[shim_dir.as_str()], &path[..]].concat().join(":"));
    set(&mut env, accounts::ACCOUNT_ENV, a.name());
    set(&mut env, accounts::GH_BIN_ENV, real);
    set(&mut env, accounts::GH_CONFIG_ROOT_ENV, config_root(app));
    Ok(env)
}
fn write_shim(dir: &Path, script: &str) -> std::io::Result<()> {
    let shim = dir.join("gh");
    if std::fs::read_to_string(&shim).is_ok_and(|now| now == script) {
        return Ok(());
    }
    let tmp = dir.join(format!(".gh-{}", uuid()));
    std::fs::create_dir_all(dir)?;
    std::fs::write(&tmp, script)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&tmp, &shim)
}

/// Where a tool's call runs, and as whom.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub cwd: Option<&'a str>,
    pub account: Option<&'a Account>,
}
/// What a tool answers, and whether that is a failure.
pub type Answer = (String, bool);

async fn help_for(app: &Inner, args: &[String]) -> Option<Help> {
    static KNOWN: LazyLock<Mutex<HashMap<String, Option<Help>>>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let argv = help_command(args)?;
    let key = argv.join(" ");
    if let Some(help) = known().get(&key) {
        return help.clone();
    }
    let env = [("GH_NO_UPDATE_NOTIFIER", "1"), ("NO_COLOR", "1")].map(|(k, v)| (k.to_owned(), Some(v.to_owned())));
    let out = proc(&app.config.gh_bin).args(argv).envs(app.config.agent_env()).envs(env).limit(secs(30)).run().await;
    let help = out.ok().filter(Out::ok).and_then(|o| Help::parse(&o.stdout));
    known().insert(key, help.clone());
    help
}

async fn push_urls(app: &Inner, dir: &str, remote: &str) -> Option<Vec<String>> {
    let listed = git(app, dir).ok(&["remote", "get-url", "--push", "--all", "--", remote]).await.ok()?;
    let urls: Vec<String> = listed.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
    (!urls.is_empty()).then_some(urls)
}

async fn exec(app: &Inner, c: &Command, a: &Value, at: Place<'_>) -> Result<Answer, String> {
    let program = if c.git { "git" } else { &app.config.gh_bin };
    let given = trimmed(a, "dir").or_else(|| at.cwd.map(str::to_owned)).map(|d| app.config.expand(&d));
    let dir = given.as_deref().unwrap_or(".");
    let mut env: Env = app.config.agent_env();
    let (mut before, mut login) = (vec![], None);
    if let Some(account) = at.account {
        if c.git {
            let remote = c.args.iter().position(|x| x == "-u").and_then(|u| c.args.get(u + 1)).map_or("origin", String::as_str);
            let urls = push_urls(app, dir, remote).await.ok_or_else(|| {
                format!("there's no remote named {remote}: with a GitHub account set, git_push takes a remote's name (add one with git remote add)")
            })?;
            if let Some(why) = account.check_git_urls(&urls) {
                return Err(why);
            }
            let settings = [header_resets(app, dir).await, account.git_credentials().to_vec()].concat();
            before = settings.into_iter().flat_map(|s| ["-c".to_owned(), s]).collect();
            if urls.iter().any(|u| u.to_ascii_lowercase().starts_with("https://")) {
                set(&mut env, GIT_TOKEN_ENV, token(app, account).await?);
            }
        } else {
            if let Some(why) = account.check_targets(&c.args, c.repo.as_deref(), help_for(app, &c.args).await.as_ref()) {
                return Err(why);
            }
            let config = account_config(&config_root(app), account, &token(app, account).await?)?;
            env.extend(account.env(config.path()));
            login = Some(config);
        }
    }
    env.extend(fixed().into_iter().chain(no_repo_commands()));
    set(&mut env, "GH_REPO", c.repo.clone());
    let mut p = proc(program).args(before).args(c.args.iter().cloned()).envs(env).limit(TIMEOUT);
    if let Some(dir) = &given {
        if !Path::new(dir).is_dir() {
            return Err(format!("{dir} is not a directory"));
        }
        let listed = git(app, dir).run(&["config", "--show-scope", "--list"]).await.map(|o| o.stdout).unwrap_or_default();
        if let Some(why) = accounts::repo_commands_refusal(&accounts::repo_commands(&listed)) {
            return Err(why);
        }
        p = p.cwd(dir);
    }
    let name = if c.git { "git" } else { "gh" };
    let out = p.run().await.map_err(|e| {
        if e.contains("timed out") { format!("{name} timed out after {} seconds", TIMEOUT.as_secs()) } else { format!("couldn't run {name}: {e}") }
    })?;
    drop(login);
    let failed = !c.ok_codes.contains(&out.code);
    let parts: Vec<&str> = [&out.stdout, &out.stderr].into_iter().map(|s| s.trim_end()).filter(|s| !s.trim().is_empty()).collect();
    let mut text = parts.join("\n\n");
    if failed {
        text += &format!("\n\n({name} exited with exit status: {})", out.code);
    } else if text.is_empty() {
        text = "Done.".into();
    }
    Ok((clip(text.trim_start()), failed))
}

/// The number and repository of the pull request a call is about.
async fn resolve_pr(app: &Inner, a: &Value, at: Place<'_>) -> Result<Value, String> {
    let mut args = vec!["pr".to_owned(), "view".to_owned()];
    if let Some(pr) = trimmed(a, "pr") {
        if pr.starts_with('-') {
            return Err(format!("bad pr: {pr}"));
        }
        args.push(pr);
    }
    args.extend(["--json=url".to_owned(), "--jq=.url".to_owned()]);
    let (text, failed) = exec(app, &Command { git: false, args, ok_codes: &[0], repo: trimmed(a, "repo") }, a, at).await?;
    if failed {
        return Err(format!("couldn't find the pull request: {text}"));
    }
    let (number, repo) = pr_from_url(&text).ok_or_else(|| format!("unexpected pull request URL {text}"))?;
    let mut a = a.clone();
    (a["pr"], a["repo"]) = (number.into(), repo.into());
    Ok(a)
}

/// Merges a pull request that is in a stack on GitHub, which has its own way; nothing for one that isn't.
async fn merge_stacked(app: &Inner, a: &Value, at: Place<'_>) -> Result<Option<Answer>, String> {
    let (repo, number) = (trimmed(a, "repo").unwrap_or_default(), trimmed(a, "pr").unwrap_or_default());
    let parts: Vec<&str> = repo.split('/').collect();
    let host = if parts.len() == 3 { Some(parts[0]) } else { None };
    let path = format!("repos/{}", parts[parts.len().saturating_sub(2)..].join("/"));
    let api = async |more: &[&str]| -> Result<Result<Value, String>, String> {
        let host = host.map(|h| vec!["--hostname", h]).unwrap_or_default();
        let args = [&["api"], &host[..], more].concat().into_iter().map(str::to_owned).collect();
        let (text, failed) = exec(app, &Command { git: false, args, ok_codes: &[0], repo: None }, a, at).await?;
        if failed {
            return Ok(Err(text));
        }
        if text.trim().is_empty() || text == "Done." {
            return Ok(Ok(Value::Null));
        }
        Ok(json::from_str(&text).map_err(|_| format!("unexpected answer from GitHub: {text}")))
    };
    let failed = |text: String| Ok(Some((text, true)));
    let pr = api(&[&format!("{path}/pulls/{number}")]).await?.unwrap_or_default();
    let Some(stack) = pr["stack"]["number"].as_i64() else { return Ok(None) };
    if a["auto"] == true {
        return failed(format!("#{number} is in a stack on GitHub (#{stack}), and GitHub doesn't auto-merge those yet: merge it once its checks pass"));
    }
    let whole = match api(&[&format!("{path}/stacks/{stack}")]).await? {
        Ok(whole) => whole,
        Err(why) => return failed(format!("couldn't read #{number}'s stack on GitHub (#{stack}): {why}")),
    };
    let prs = whole["pull_requests"].as_array().into_iter().flatten();
    let below: Vec<String> =
        prs.take_while(|p| p["number"].as_i64() != number.parse().ok()).filter(|p| p["merged_at"].is_null()).map(|p| format!("#{}", p["number"])).collect();
    if !below.is_empty() {
        let (are, them, those) = if below.len() == 1 { ("isn't", "it", "that") } else { ("aren't", "them", "those") };
        return failed(format!(
            "{}, below #{number} in its stack on GitHub, {are} merged yet, and GitHub would merge {them} with it: merge {those} first",
            below.join(", ")
        ));
    }
    let method = trimmed(a, "method").unwrap_or_else(|| "merge".into());
    let merge = format!("{path}/pulls/{number}/merge-async");
    let mut now = match api(&["-X", "PUT", &merge, "-f", &format!("merge_method={method}")]).await? {
        Ok(sent) => sent,
        Err(why) => return failed(format!("GitHub didn't take the merge of #{number} (in a stack there, #{stack}): {why}")),
    };
    if let Some(id) = now["details"]["uuid"].as_str().map(str::to_owned) {
        let until = tokio::time::Instant::now() + MERGE_FOR;
        while now["status"] == "pending" {
            if tokio::time::Instant::now() > until {
                return failed(format!("#{number}'s merge (in a stack on GitHub, #{stack}) is still pending: look at it again later"));
            }
            tokio::time::sleep(MERGE_POLL).await;
            now = match api(&[&format!("{merge}/{id}")]).await? {
                Ok(now) => now,
                Err(why) => return failed(format!("couldn't read how #{number}'s merge went: {why}")),
            };
        }
    }
    let kept = if a["delete_branch"] == true { " Its branch was kept: GitHub retargets the pull requests stacked on it." } else { "" };
    Ok(Some(match now["status"].as_str() {
        Some("merged") => (format!("Merged #{number} (in a stack on GitHub, #{stack}, with its merge-async API).{kept}"), false),
        Some("enqueued") => (format!("#{number} (in a stack on GitHub, #{stack}) was added to the merge queue.{kept}"), false),
        _ => {
            let why = now["details"]["message"].as_str().map_or_else(|| now.to_string(), str::to_owned);
            (format!("GitHub couldn't merge #{number} (in a stack there, #{stack}): {why}"), true)
        }
    }))
}

/// Runs a tool of the `gh` server's. `gate` says why nothing may be merged now, if so.
pub async fn tool(app: &Inner, tool: &str, a: &Value, at: Place<'_>, gate: impl AsyncFnOnce() -> Option<String>) -> Result<Answer, String> {
    if merges(tool, a)
        && let Some(why) = gate().await
    {
        return Ok((why, true));
    }
    if tool != "pr_merge" {
        return exec(app, &command(tool, a)?, a, at).await;
    }
    let a = resolve_pr(app, a, at).await?;
    if let Some(stacked) = merge_stacked(app, &a, at).await? {
        return Ok(stacked);
    }
    exec(app, &command(tool, &a)?, &a, at).await
}
