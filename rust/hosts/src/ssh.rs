//! Hosts linked over SSH (apps/server/src/hosts/Ssh.ts; docs/plan/08-hosts.md; inventory 05 §2.2, §5, §9): the hub's own
//! key (`ssh/id_ed25519`, made on first use), host keys trusted on first use (`ssh/known_hosts`), the target's forced
//! command (`huntaway ssh-host`, which prints its host's details and token), and a tunnel from a free local port to the
//! host's port there. The argument list is the specification. A target never starts with `-` (`-oProxyCommand=…`),
//! checked on input and again here. Every ssh process runs under the watchdog in its own process group, killed when the
//! pipe only this server holds closes, so a tunnel dies with the server however it ends; and the group is killed when
//! what started it is done with it.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use huntaway_platform::proc::{Proc, RunOptions, WATCHDOG};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::link::SshTarget;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, Command};

/// What `huntaway ssh-host` prints: the host's info, the port it listens on, and its board token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SshHostDetails {
    pub info: SshHostInfo,
    pub port: i64,
    #[serde(deserialize_with = "huntaway_protocol::json::required")]
    pub started: Option<bool>,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SshHostInfo {
    pub host_id: String,
    pub host_name: String,
}

/// `user@host`, checked as the old `Target_from_json` and `add_ssh_host` did: the target trimmed, or why not.
pub fn check_target(given: &str) -> Result<String, RpcError> {
    let target = given.trim();
    if target.starts_with('-') {
        return Err(RpcError::invalid(
            "target",
            "a user@host can't start with -",
        ));
    }
    if !target.contains('@') {
        return Err(RpcError::invalid("target", "enter the target as user@host"));
    }
    if target.chars().any(char::is_whitespace) {
        return Err(RpcError::invalid("target", "a user@host has no spaces"));
    }
    Ok(target.to_owned())
}

/// `ssh`'s arguments to reach `t` with the hub's key in `dir`, then `more` (the specification). Panics for a target
/// that starts with `-`, which is refused on input.
pub fn ssh_args(dir: &str, t: &SshTarget, more: &[&str]) -> Vec<String> {
    assert!(
        !t.target.trim().starts_with('-'),
        "the ssh target {} starts with -",
        t.target
    );
    let mut args: Vec<String> = [
        "-i",
        &format!("{dir}/id_ed25519"),
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-o",
        &format!("UserKnownHostsFile={dir}/known_hosts"),
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-p",
        &t.ssh_port.to_string(),
        &t.target,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(more.iter().map(|s| s.to_string()));
    args
}

fn unavailable(reason: impl Into<String>) -> RpcError {
    RpcError::Unavailable {
        what: "ssh".into(),
        reason: reason.into(),
    }
}

/// The last line of `stdout` that looks like JSON.
fn last_json_line(stdout: &str) -> Option<&str> {
    stdout
        .split('\n')
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
}

/// An ssh process in a process group of its own, under the watchdog: the group is killed when it is dropped.
pub struct SshProcess {
    child: Child,
    /// The pipe the watchdog reads: held while the process lasts.
    _stdin: Option<ChildStdin>,
    pgid: Option<i32>,
}

/// All a pipe gives, as text. A banner in another encoding is read too, not dropped with all that comes with it.
async fn text_from(pipe: Option<impl tokio::io::AsyncRead + Unpin>) -> String {
    let mut bytes = vec![];
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes).await;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl SshProcess {
    /// Waits for ssh to end: why.
    pub async fn exited(&mut self) -> String {
        match self.child.wait().await {
            Ok(status) => match status.code() {
                Some(code) => format!("ssh exited with {code}"),
                None => "ssh ended".into(),
            },
            Err(_) => "ssh ended".into(),
        }
    }

    fn kill(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            // SAFETY: kill(2) with a negative pid signals the group; a group that is gone gives ESRCH, ignored.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

impl Drop for SshProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A tunnel from `port` on 127.0.0.1 here to the host's port on the target, while it is held.
pub struct Tunnel {
    pub port: u16,
    pub process: SshProcess,
}

#[derive(Clone)]
pub struct Ssh {
    /// The data folder's `ssh/`.
    pub dir: PathBuf,
    pub host_name: String,
    /// The ssh command (`HUNTAWAY_SSH_BIN`, else `ssh`).
    pub ssh_bin: String,
    /// What ssh's environment changes from the server's (the agents' environment).
    pub env: Vec<(String, Option<String>)>,
}

impl Ssh {
    fn key(&self) -> PathBuf {
        self.dir.join("id_ed25519")
    }

    /// The hub's public key line, made on first use.
    pub async fn public_key(&self) -> Result<String, RpcError> {
        let key = self.key();
        if !key.exists() {
            std::fs::create_dir_all(&self.dir).map_err(|e| unavailable(e.to_string()))?;
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
            let comment = format!("huntaway-hub@{}", self.host_name);
            let key_path = key.to_string_lossy().into_owned();
            let made = Proc::new()
                .run(
                    "ssh-keygen",
                    &[
                        "-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f", &key_path,
                    ],
                    RunOptions::default(),
                )
                .await
                .map_err(|_| unavailable("ssh-keygen not found (the hub needs openssh-client)"))?;
            if made.code != 0 {
                return Err(unavailable(format!(
                    "ssh-keygen failed: {}",
                    made.stderr.trim()
                )));
            }
        }
        let public = std::fs::read_to_string(self.dir.join("id_ed25519.pub"))
            .map_err(|e| unavailable(e.to_string()))?;
        Ok(public.trim().to_owned())
    }

    /// `ssh` with `args` under the watchdog, in a process group of its own.
    fn spawn(&self, args: &[String]) -> Result<SshProcess, RpcError> {
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(WATCHDOG)
            .arg("huntaway-ssh")
            .arg(&self.ssh_bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        for (k, v) in &self.env {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| unavailable(format!("couldn't start ssh: {e}")))?;
        let pgid = child.id().map(|id| id as i32);
        let stdin = child.stdin.take();
        Ok(SshProcess {
            child,
            _stdin: stdin,
            pgid,
        })
    }

    /// Runs the target's forced command (`link` while adding: it does not wait for a host that is down).
    pub async fn details(&self, t: &SshTarget, adding: bool) -> Result<SshHostDetails, RpcError> {
        self.public_key().await?;
        let dir = self.dir.to_string_lossy().into_owned();
        let mut p = self.spawn(&ssh_args(
            &dir,
            t,
            &[if adding { "link" } else { "ensure" }],
        ))?;
        let out = tokio::spawn(text_from(p.child.stdout.take()));
        let err = tokio::spawn(text_from(p.child.stderr.take()));
        let code = tokio::time::timeout(Duration::from_secs(60), p.child.wait()).await;
        // ssh is done: the watchdog left in its group holds the pipes open until the group goes.
        p.kill();
        let Ok(code) = code else {
            return Err(unavailable(format!("ssh {} took too long", t.target)));
        };
        let code = code.ok().and_then(|s| s.code()).unwrap_or(-1);
        let stdout = out.await.unwrap_or_default();
        let stderr = err.await.unwrap_or_default();
        if code == 0
            && let Some(line) = last_json_line(&stdout)
            && let Ok(details) = huntaway_protocol::json_text::from_str::<SshHostDetails>(line)
        {
            return Ok(details);
        }
        let e = stderr.trim();
        if e.contains("Permission denied") {
            return Err(unavailable(format!(
                "{} refused the hub's key; add the authorized_keys line shown in Settings → Hosts",
                t.target
            )));
        }
        let said = if !e.is_empty() {
            e.to_owned()
        } else if !stdout.trim().is_empty() {
            stdout.trim().to_owned()
        } else {
            format!("exit {code}")
        };
        Err(unavailable(format!("ssh {} failed: {said}", t.target)))
    }

    /// A tunnel from a free port on 127.0.0.1 to `port` on the target: the local port once the host answers through it.
    pub async fn tunnel(&self, t: &SshTarget, port: i64) -> Result<Tunnel, RpcError> {
        let local = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|e| unavailable(format!("no free port: {e}")))?
            .port();
        let dir = self.dir.to_string_lossy().into_owned();
        let forward = format!("127.0.0.1:{local}:127.0.0.1:{port}");
        let mut process = self.spawn(&ssh_args(
            &dir,
            t,
            &["-N", "-o", "ExitOnForwardFailure=yes", "-L", &forward],
        ))?;
        // Up when the host answers through it (100 tries, 100 ms apart), or ssh gave up.
        let health = format!("http://127.0.0.1:{local}/api/health");
        let up = async {
            let client = huntaway_platform::http::client();
            for _ in 0..=100 {
                let tried = client
                    .get(&health)
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                if tried.is_ok() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            false
        };
        tokio::select! {
            ok = up => if !ok {
                return Err(unavailable(format!("the tunnel to {} didn't come up", t.target)));
            },
            why = process.exited() => return Err(unavailable(why)),
        }
        Ok(Tunnel {
            port: local,
            process,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_banner_in_another_encoding_doesnt_hide_the_details() {
        let said = text_from(Some(&b"Willkommen, sch\xf6n\n{\"a\":1}\n"[..])).await;
        assert_eq!(last_json_line(&said), Some("{\"a\":1}"));
    }

    fn target(t: &str, port: i64) -> SshTarget {
        SshTarget {
            target: t.into(),
            ssh_port: port,
            remote_port: 7879,
        }
    }

    // Ssh.test.ts's cases (HA-341: a target starting with `-` went to ssh as an option).
    #[test]
    fn a_target_is_never_an_option() {
        let refused = check_target("-oProxyCommand=touch /tmp/x@y").unwrap_err();
        assert!(
            matches!(refused, RpcError::Invalid { reason, .. } if reason.contains("can't start with -"))
        );
        let args = ssh_args("/d", &target("me@box", 22), &["true"]);
        assert_eq!(&args[args.len() - 2..], ["me@box", "true"]);
    }

    #[test]
    #[should_panic(expected = "starts with -")]
    fn ssh_args_refuse_a_target_that_is_an_option() {
        ssh_args("/d", &target("-oProxyCommand=x@y", 22), &[]);
    }

    #[test]
    fn a_target_is_user_at_host_trimmed() {
        assert_eq!(check_target("  me@box ").unwrap(), "me@box");
        assert!(check_target("box").is_err());
        assert!(check_target("me@box; rm").is_err());
    }

    #[test]
    fn reached_with_the_hubs_key_and_known_hosts_in_batch_mode_on_its_port() {
        assert_eq!(
            ssh_args("/data/ssh", &target("me@box", 2222), &["link"]),
            [
                "-i",
                "/data/ssh/id_ed25519",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "UserKnownHostsFile=/data/ssh/known_hosts",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-p",
                "2222",
                "me@box",
                "link",
            ]
        );
    }

    #[test]
    fn the_details_are_the_last_json_line() {
        let out = "motd\n{\"info\":{\"host_id\":\"h\",\"host_name\":\"n\"},\"port\":1,\"started\":false,\"token\":\"t\"}\n";
        let line = last_json_line(out).unwrap();
        let d: SshHostDetails = serde_json::from_str(line).unwrap();
        assert_eq!(
            (d.info.host_id.as_str(), d.port, d.token.as_str()),
            ("h", 1, "t")
        );
    }
}
