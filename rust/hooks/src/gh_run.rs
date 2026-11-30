//! `gh-run <args>` (apps/server/src/hooks/ghRun.ts; docs/plan/inventory/03-mcp.md 2.13): gh in a wait's command, for
//! a task with a GitHub account. The command's PATH has `<data dir>/gh-shim/gh` first, a script that runs this, with
//! the account (`HUNTAWAY_GH_ACCOUNT`), the real gh (`HUNTAWAY_GH_BIN`) and where to make gh's config
//! (`HUNTAWAY_GH_CONFIG_ROOT`) in its environment. It refuses what the gh tools refuse and calls that would reach
//! another host, and runs the rest with the account's token, in a gh config folder of its own that goes once gh is
//! done. The shell never sees the token. Anything that goes wrong is said on stderr, with exit code 1: gh didn't run.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use huntaway_shared::gh::{
    ACCOUNT_ENV, Env, GH_BIN_ENV, GH_CONFIG_ROOT_ENV, GhAccount, STALE_CONFIG_MS, account_env,
    account_name, check_targets, hosts_yml, no_repo_commands, not_signed_in, parse_account, refuse,
    token_args, without_tokens,
};
use huntaway_shared::gh_targets::{CommandHelp, HELP_ENV, help_command, parse_help};

/// Why gh-run won't run gh (said on stderr, exit code 1), or how it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// What the TypeScript's `GhRunRefused` says, as it is.
    Refused(String),
    /// Anything else, said as "huntaway gh-run failed: …".
    Failed(String),
}

impl Refused {
    pub fn message(&self) -> String {
        match self {
            Refused::Refused(m) => m.clone(),
            Refused::Failed(m) => format!("huntaway gh-run failed: {m}"),
        }
    }
}

fn failed(e: std::io::Error) -> Refused {
    Refused::Failed(e.to_string())
}

/// The process's environment, as a full [`Env`].
pub fn process_env() -> Env {
    std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                Some(v.to_string_lossy().into_owned()),
            )
        })
        .collect()
}

fn get<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key)
        .and_then(Option::as_deref)
        .filter(|v| !v.is_empty())
}

/// `base` with `changes` over it: a change to none removes the variable.
fn merged(base: &Env, changes: &Env) -> Env {
    let mut out = base.clone();
    for (k, v) in changes {
        out.insert(k.clone(), v.clone());
    }
    out
}

/// A command with exactly `env`'s variables that are set.
fn command(program: &str, args: &[String], env: &Env) -> Command {
    let mut c = Command::new(program);
    c.args(args).env_clear();
    for (k, v) in env {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    c
}

/// What a command printed and how it ended (None: killed, or it ran out of time), as `spawnSync` gives them.
struct Ran {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `c` to its end, or kills it after `limit`, reading its output as it goes.
fn run_for(mut c: Command, limit: Duration, stderr: bool) -> std::io::Result<Ran> {
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = c.spawn()?;
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = vec![];
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s.code();
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        // shortcut: std has no wait with a timeout; gh's help and token answer in tens of milliseconds.
        std::thread::sleep(Duration::from_millis(2));
    };
    Ok(Ran {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Where the private gh config folders go: the server's root, else `$XDG_CACHE_HOME` (or `~/.cache`)
/// `/huntaway/gh-account`.
pub fn config_root(env: &Env) -> PathBuf {
    if let Some(given) = get(env, GH_CONFIG_ROOT_ENV) {
        return given.into();
    }
    let cache = match env.get("XDG_CACHE_HOME").and_then(Option::as_deref) {
        Some(x) if x.starts_with('/') => x.to_owned(),
        _ => format!(
            "{}/.cache",
            env.get("HOME").and_then(Option::as_deref).unwrap_or("/tmp")
        ),
    };
    format!("{cache}/huntaway/gh-account").into()
}

/// The account's token from gh's logins on its host (none from the environment).
fn token(gh: &str, a: &GhAccount, env: &Env) -> Result<String, Refused> {
    let ran = run_for(
        command(gh, &token_args(a), &merged(env, &without_tokens())),
        Duration::from_secs(30),
        true,
    )
    .map_err(|e| {
        Refused::Refused(format!(
            "couldn't get a token for the GitHub account {}: couldn't run gh ({e})",
            account_name(a)
        ))
    })?;
    let tok = ran.stdout.trim();
    if ran.status != Some(0) || tok.is_empty() {
        return Err(Refused::Refused(not_signed_in(a, &ran.stderr)));
    }
    Ok(tok.to_owned())
}

/// gh's help for the command `args` runs, if gh has it (the fallback heuristics hold without).
fn help_for(gh: &str, args: &[String], env: &Env) -> Option<CommandHelp> {
    let c = help_command(args)?;
    let help_env: Env = HELP_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    let ran = run_for(
        command(gh, &c.argv, &merged(env, &help_env)),
        Duration::from_secs(30),
        false,
    )
    .ok()?;
    if ran.status != Some(0) {
        return None;
    }
    parse_help(&ran.stdout)
}

/// A random version 4 UUID, from the system's random source.
fn uuid_v4() -> std::io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        hex[0..4].concat(),
        hex[4..6].concat(),
        hex[6..8].concat(),
        hex[8..10].concat(),
        hex[10..16].concat()
    ))
}

/// A config folder of the account's own (its login only, readable by this user only), with stale ones removed.
pub fn account_config(root: &Path, a: &GhAccount, tok: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::create_dir_all(root)?;
    // Left behind by a process that was killed while gh ran.
    let stale = SystemTime::now()
        .checked_sub(Duration::from_millis(STALE_CONFIG_MS))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            let path = e.path();
            // `statSync` follows a link, as `metadata` does.
            if std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|m| m < stale)
            {
                let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
            }
        }
    }
    let dir = root.join(uuid_v4()?);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("hosts.yml"))
        .and_then(|mut f| f.write_all(hosts_yml(a, tok).as_bytes()));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// Runs gh with `args` as the account in `env`: gh's exit code, or what it won't run.
pub fn gh_run(args: &[String], env: &Env) -> Result<i32, Refused> {
    let Some(name) = get(env, ACCOUNT_ENV) else {
        return Err(Refused::Refused(format!("{ACCOUNT_ENV} isn't set")));
    };
    let Some(a) = parse_account(name) else {
        return Err(Refused::Refused(format!(
            "the GitHub account {name} isn't one gh can use"
        )));
    };
    let gh = get(env, GH_BIN_ENV).unwrap_or("gh").to_owned();
    let repo = get(env, "GH_REPO").map(str::to_owned);
    if let Some(why) = refuse(args) {
        return Err(Refused::Refused(why));
    }
    if let Some(elsewhere) =
        check_targets(&a, args, repo.as_deref(), help_for(&gh, args, env).as_ref())
    {
        return Err(Refused::Refused(elsewhere));
    }
    let tok = token(&gh, &a, env)?;
    let dir = account_config(&config_root(env), &a, &tok).map_err(failed)?;
    let ran = (|| {
        let mut run_env = no_repo_commands(&merged(
            env,
            &account_env(&a, &dir.to_string_lossy(), cfg!(target_os = "linux")),
        ));
        if let Some(r) = &repo {
            run_env.insert("GH_REPO".to_owned(), Some(r.clone()));
        }
        // gh's own stdin, stdout and stderr: the command's.
        let status = command(&gh, args, &run_env)
            .status()
            .map_err(|e| Refused::Refused(format!("couldn't run gh: {e}")))?;
        // Killed by a signal: 1, as Node's `close` gives null.
        Ok(status.code().unwrap_or(1))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    ran
}

/// `gh-run`'s entry: its exit code, having said on `err` why gh didn't run.
pub fn main(args: &[String], err: &mut impl Write) -> i32 {
    match gh_run(args, &process_env()) {
        Ok(code) => code,
        Err(r) => {
            let _ = writeln!(err, "{}", r.message());
            1
        }
    }
}

/// An [`Env`] of the given variables, for tests.
pub fn env_of(vars: &[(&str, &str)]) -> Env {
    vars.iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect::<BTreeMap<_, _>>()
}
