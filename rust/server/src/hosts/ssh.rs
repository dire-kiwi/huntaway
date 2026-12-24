//! Hosts reached over SSH, with a key of the hub's own that may run one command there (`huntaway ssh-host`).

use std::net::TcpListener;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, Command};

use super::repo::Target;
use crate::app::App;
use crate::error::{Error, Res, invalid, unavailable};
use crate::platform::data_dir::private_dir;
use crate::platform::json;
use crate::platform::lock::Lock;
use crate::platform::proc::{Group, code, proc, set_env};
use crate::servers::forward::WATCHDOG;

const LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize)]
pub struct Info {
    pub host_id: String,
    pub host_name: String,
}
/// What the command there says of its host.
#[derive(Debug, Deserialize)]
pub struct Details {
    pub info: Info,
    pub port: u16,
    pub started: Option<bool>,
    pub token: String,
}

fn no(reason: impl Into<String>) -> Error {
    unavailable("ssh", reason)
}

pub fn check_target(given: &str) -> Res<String> {
    let target = given.trim();
    if target.starts_with('-') {
        return Err(invalid("target", "a user@host can't start with -"));
    }
    if !target.contains('@') {
        return Err(invalid("target", "enter the target as user@host"));
    }
    if target.contains(char::is_whitespace) {
        return Err(invalid("target", "a user@host has no spaces"));
    }
    Ok(target.to_owned())
}

fn args(dir: &str, t: &Target, more: &[&str]) -> Res<Vec<String>> {
    // Whatever is kept, it is never taken for an option.
    let target = check_target(&t.target)?;
    let mut args = vec!["-i".into(), format!("{dir}/id_ed25519")];
    let hosts = format!("UserKnownHostsFile={dir}/known_hosts");
    let options = [
        "IdentitiesOnly=yes",
        "BatchMode=yes",
        "ConnectTimeout=10",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        &hosts,
        "StrictHostKeyChecking=accept-new",
    ];
    args.extend(options.iter().flat_map(|o| ["-o".to_owned(), (*o).to_owned()]));
    args.extend(["-p".into(), t.ssh_port.to_string(), target]);
    args.extend(more.iter().map(|m| (*m).to_owned()));
    Ok(args)
}

fn dir(app: &App) -> String {
    app.dir.file("ssh").to_string_lossy().into_owned()
}

/// The hub's own public key, made when there is none yet.
pub async fn public_key(app: &App) -> Res<String> {
    let dir = dir(app);
    let key = format!("{dir}/id_ed25519");
    let _one = app.lock(Lock::SshKey, "").await;
    if !std::path::Path::new(&key).exists() {
        private_dir(std::path::Path::new(&dir)).map_err(|e| no(e.to_string()))?;
        let comment = format!("huntaway-hub@{}", app.identity.host_name);
        let made = proc("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f", &key]).run().await;
        let made = made.map_err(|_| no("ssh-keygen not found (the hub needs openssh-client)"))?;
        if !made.ok() {
            return Err(no(format!("ssh-keygen failed: {}", made.stderr.trim())));
        }
    }
    Ok(std::fs::read_to_string(format!("{key}.pub")).map_err(|e| no(e.to_string()))?.trim().to_owned())
}

/// `ssh`, which goes when this or the board does.
struct Running {
    child: Child,
    _group: Group,
    _held: Option<ChildStdin>,
}
fn spawn(app: &App, t: &Target, more: &[&str]) -> Res<Running> {
    let mut command = Command::new("bash");
    command.args(["-c", WATCHDOG, "huntaway-ssh", &app.config.ssh_bin]).args(args(&dir(app), t, more)?);
    command.process_group(0).kill_on_drop(true).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    set_env(&mut command, app.config.agent_env());
    let mut child = command.spawn().map_err(|e| no(format!("couldn't start ssh: {e}")))?;
    Ok(Running { _group: Group::of(child.id()), _held: child.stdin.take(), child })
}

/// Which host is there, and how to call it.
pub async fn details(app: &App, t: &Target, adding: bool) -> Res<Details> {
    public_key(app).await?;
    let mut ssh = spawn(app, t, &[if adding { "link" } else { "ensure" }])?;
    let (Some(mut stdout), Some(mut stderr)) = (ssh.child.stdout.take(), ssh.child.stderr.take()) else { return Err(no("ssh has no output")) };
    let (mut out, mut err) = (vec![], vec![]);
    let all = async { tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err), ssh.child.wait()).2 };
    let Ok(status) = tokio::time::timeout(LIMIT, all).await else { return Err(no(format!("ssh {} took too long", t.target))) };
    let (out, err) = (String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
    let code = status.map_or(-1, code);
    let said = out.lines().rev().find(|l| l.trim_start().starts_with('{')).and_then(|l| json::from_str(l).ok());
    if let (0, Some(details)) = (code, said) {
        return Ok(details);
    }
    let err = err.trim();
    if err.contains("Permission denied") {
        return Err(no(format!("{} refused the hub's key; add the authorized_keys line shown in Settings → Hosts", t.target)));
    }
    let exited = format!("exit {code}");
    let why = [err, out.trim(), &exited].into_iter().find(|w| !w.is_empty()).unwrap_or_default().to_owned();
    Err(no(format!("ssh {} failed: {why}", t.target)))
}

/// A port here that is the host's there, while this is held.
pub struct Tunnel {
    pub port: u16,
    ssh: Running,
}
impl Tunnel {
    pub async fn exited(&mut self) -> String {
        self.ssh.child.wait().await.map_or_else(|_| "ssh ended".into(), |s| format!("ssh exited with {}", code(s)))
    }
}
pub async fn tunnel(app: &App, t: &Target, port: u16) -> Res<Tunnel> {
    let free = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| no(format!("no free port: {e}")))?.port();
    let mut ssh = spawn(app, t, &["-N", "-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{free}:127.0.0.1:{port}")])?;
    // Nobody reads what it says, which mustn't hold it up.
    let outputs: [Option<Output>; 2] = [ssh.child.stdout.take().map(|o| Box::pin(o) as Output), ssh.child.stderr.take().map(|o| Box::pin(o) as Output)];
    for mut output in outputs.into_iter().flatten() {
        tokio::spawn(async move { tokio::io::copy(&mut output, &mut tokio::io::sink()).await });
    }
    let mut tunnel = Tunnel { port: free, ssh };
    let up = async {
        for _ in 0..=100 {
            let health = app.http.get(format!("http://127.0.0.1:{free}/api/health")).timeout(Duration::from_secs(2)).send().await;
            if health.is_ok() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    };
    tokio::select! {
        true = up => Ok(tunnel),
        why = tunnel.exited() => Err(no(why)),
        else => Err(no(format!("the tunnel to {} didn't come up", t.target))),
    }
}
type Output = std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_never_an_option() {
        assert_eq!(check_target("  me@box ").unwrap(), "me@box");
        for (bad, why) in [("-oProxyCommand=touch /tmp/x@y", "can't start with -"), ("box", "user@host"), ("me@box; rm", "no spaces")] {
            assert!(check_target(bad).unwrap_err().text().contains(why), "{bad}");
            assert!(args("/d", &Target { target: bad.into(), ssh_port: 22, remote_port: 7879 }, &[]).is_err());
        }
        let t = Target { target: "me@box".into(), ssh_port: 2222, remote_port: 7879 };
        let all = args("/data/ssh", &t, &["link"]).unwrap().join(" ");
        assert_eq!(
            all,
            "-i /data/ssh/id_ed25519 -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o UserKnownHostsFile=/data/ssh/known_hosts -o StrictHostKeyChecking=accept-new -p 2222 me@box link"
        );
    }
}
