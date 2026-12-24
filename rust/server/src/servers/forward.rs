//! A task's server shared with others by tailcat, for as long as the task has it.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;

use super::{on_localhost, server, show};
use crate::app::{App, Inner};
use crate::contract::types::{PortForward, TaskServer};
use crate::error::{Error, Res, unavailable};
use crate::platform::json;
use crate::platform::lock::{Lock, held};
use crate::platform::proc::{Group, code, proc, set_env};
use crate::platform::row::Rows;
use crate::platform::text::some;
use crate::platform::time;
use crate::tasks::repo;
use crate::{info, warn};

const START: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(5);
const ASK: Duration = Duration::from_secs(10);
/// Ends what it runs when the board does: its input is one of ours. What waits for that holds no output open.
pub const WATCHDOG: &str = r#"exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) >/dev/null 2>&1 & exec 3<&-; exec "$@""#;

/// What is shared now, by its task and port.
pub type State = Mutex<HashMap<String, PortForward>>;

fn no(reason: impl Into<String>) -> Error {
    unavailable("tailcat", reason)
}
fn address_in(line: &str) -> Option<String> {
    let said: Value = json::from_str(line.trim()).ok()?;
    let address = said["listenAddr"].as_str()?;
    let rest = address.strip_prefix("tc").filter(|r| !r.is_empty())?;
    rest.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)).then(|| address.to_owned())
}
fn why_not(code: Option<i32>, stderr: &str, bin: &str) -> String {
    if code == Some(127) {
        return format!("tailcat isn't installed on this host (looked for {bin}): see https://tailscale.com/tailcat");
    }
    match stderr.lines().rev().find_map(|l| some(l.trim_start_matches('#'))) {
        Some(last) => format!("tailcat: {last}"),
        None => format!("tailcat stopped{} before it printed an address", code.map(|c| format!(" with exit code {c}")).unwrap_or_default()),
    }
}
fn target(port: i64, address: &str) -> String {
    match address {
        a if on_localhost(a) => port.to_string(),
        a if a.contains(':') => format!("{port}:[{a}]:{port}"),
        a => format!("{port}:{a}:{port}"),
    }
}
fn has_mappings(help: &str) -> bool {
    static SAYS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bport mappings?\b").expect("a pattern"));
    SAYS.is_match(help)
}

async fn ask(app: &Inner, args: &[&str]) -> Res<String> {
    let bin = &app.config.tailcat_bin;
    if crate::platform::proc::find_on_path(&app.config.path, bin).is_none() {
        return Err(no(why_not(Some(127), "", bin)));
    }
    let out = proc(bin).args(args.iter().copied()).envs(app.config.agent_env()).limit(ASK).run().await;
    out.map(|o| o.stdout).map_err(|e| no(format!("tailcat {}: {e}", args.join(" "))))
}
/// What tailcat is told to serve: an older one can't do another address than localhost.
async fn target_of(app: &Inner, port: i64, address: &str) -> Res<String> {
    let target = target(port, address);
    if on_localhost(address) || has_mappings(&ask(app, &["serve", "--help"]).await?) {
        return Ok(target);
    }
    let version = ask(app, &["version"]).await.ok().and_then(|v| some(&v)).unwrap_or_else(|| "here".into());
    Err(no(format!("listens only on {address}; tailcat {version} can only share servers on localhost")))
}

/// Marks a port as shared since then, or not.
fn mark(app: &App, task: &str, port: Option<i64>, since: Option<&str>, only: Option<&str>) -> Res<()> {
    show(app, task, |before| {
        let mut servers = before.to_vec();
        let of = |s: &&mut TaskServer| port.is_none_or(|p| p == s.port) && only.is_none_or(|o| s.forwarded.as_deref() == Some(o));
        servers.iter_mut().filter(of).for_each(|s| s.forwarded = since.map(str::to_owned));
        (servers != before).then_some(servers)
    })
}
/// None is shared any more once the board has started again.
pub fn reset(app: &App) -> Res<()> {
    let ids: Vec<String> = app.read(|t| t.list("SELECT id FROM tasks WHERE servers LIKE '%\"forwarded\"%'", []))?;
    ids.iter().try_for_each(|id| mark(app, id, None, None, None))
}

async fn share(app: &App, task: &str, port: i64, target: &str, ready: oneshot::Sender<Res<PortForward>>) -> Res<String> {
    let bin = &app.config.tailcat_bin;
    let mut command = Command::new("bash");
    command.args(["-c", WATCHDOG, "huntaway-tailcat", bin, "--json", "serve", "--key=new", target]);
    command.process_group(0).kill_on_drop(true).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    set_env(&mut command, app.config.agent_env());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = ready.send(Err(no(format!("couldn't start tailcat: {e}"))));
            return Ok("it didn't start".into());
        }
    };
    let _group = Group::of(child.id());
    let _held = child.stdin.take();
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else { return Ok("it has no output".into()) };
    let errors = tokio::spawn(async move {
        let mut all = String::new();
        let _ = stderr.read_to_string(&mut all).await;
        all
    });
    let mut lines = BufReader::new(stdout).lines();
    let address = loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if let Some(address) = address_in(&line) {
                    break Some(address);
                }
            }
            _ => break None,
        }
    };
    let Some(address) = address else {
        let code = child.wait().await.ok().map(code);
        let _ = ready.send(Err(no(why_not(code, &errors.await.unwrap_or_default(), bin))));
        return Ok("it printed no address".into());
    };
    let since = time::now();
    let made = PortForward { address, port, since: Some(since.clone()) };
    held(&app.servers.forwards).insert(format!("{task}:{port}"), made.clone());
    mark(app, task, Some(port), Some(&since), None)?;
    info!("servers", "task {task}: sharing its server on port {port} with tailcat");
    if ready.send(Ok(made)).is_err() {
        return Ok("nobody waits for it".into());
    }
    let reading = async { while let Ok(Some(_)) = lines.next_line().await {} };
    let gone = async {
        loop {
            tokio::time::sleep(EVERY).await;
            if !app.read(|t| Ok(repo::get(t, task)?.is_some_and(|t| t.servers.iter().any(|s| s.port == port))))? {
                return Ok::<_, Error>("its server is gone".to_owned());
            }
            mark(app, task, Some(port), Some(&since), None)?;
        }
    };
    let ended = async { tokio::join!(child.wait(), reading).0 };
    let why = tokio::select! {
        why = gone => why?,
        status = ended => status.map_or_else(|e| e.to_string(), |s| format!("tailcat exited with {}", code(s))),
    };
    mark(app, task, Some(port), None, Some(&since))?;
    Ok(why)
}

/// Shares a task's server, or says where it is shared already.
pub async fn forward(app: &App, id: &str, port: i64) -> Res<PortForward> {
    let (_, server) = server(app, id, port)?;
    let key = format!("{id}:{port}");
    let _one = app.lock(Lock::Forward, &key).await;
    let have = held(&app.servers.forwards).get(&key).cloned();
    if let Some(have) = have {
        mark(app, id, Some(port), have.since.as_deref(), None)?;
        return Ok(have);
    }
    let target = target_of(app, port, &server.address).await?;
    let (send, ready) = oneshot::channel();
    let sharing = {
        let (app, id) = (app.clone(), id.to_owned());
        tokio::spawn(async move {
            match share(&app, &id, port, &target, send).await {
                Ok(why) => info!("servers", "task {id}: no longer sharing port {port}: {why}"),
                Err(e) => warn!("servers", "task {id}: sharing port {port} with tailcat: {e}"),
            }
            held(&app.servers.forwards).remove(&key);
        })
    };
    match tokio::time::timeout(START, ready).await {
        Ok(made) => made.unwrap_or_else(|_| Err(no("tailcat stopped"))),
        Err(_) => {
            sharing.abort();
            Err(no("tailcat didn't print an address in time"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_tailcat_says() {
        assert_eq!(address_in("{\"listenAddr\":\"tcpGFwWCAniKg-_x9\"}\n").as_deref(), Some("tcpGFwWCAniKg-_x9"));
        assert_eq!((address_in("# listening: tcX"), address_in("{\"listenAddr\":\"not an address\"}")), (None, None));
        assert!(why_not(Some(127), "", "tailcat").contains("isn't installed on this host"));
        assert_eq!(why_not(Some(1), "# Selected region\n2026 couldn't reach the relay\n\n", "t"), "tailcat: 2026 couldn't reach the relay");
        assert_eq!(why_not(Some(2), "", "t"), "tailcat stopped with exit code 2 before it printed an address");
    }

    #[test]
    fn another_address_is_mapped() {
        assert_eq!([target(5173, "::"), target(5173, "192.168.1.5"), target(5173, "fd7a::1")], ["5173", "5173:192.168.1.5:5173", "5173:[fd7a::1]:5173"]);
        assert!(has_mappings("port numbers, port ranges, port mappings, Unix") && !has_mappings("port numbers and names"));
    }
}
