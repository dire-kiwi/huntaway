//! The Docker CLI, for Spaces (apps/server/src/spaces/Docker.ts, HE-35): the server's `HUNTAWAY_DOCKER` (else `docker`
//! on PATH), run through `Proc`. Only what Spaces need of it. Tests give it `fake-docker` (this crate's binary,
//! packages/testing/bin/fake-docker.ts ported), which keeps its containers in a folder and runs nothing.

use std::time::Duration;

use huntaway_platform::proc::{Proc, ProcResult, RunOptions};

use super::containers::{Inspected, label, parse_inspect, parse_status_lines};

/// Docker failed, or isn't there: its reason is what the board shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerError(pub String);

/// A container with its status line ("Up 3 minutes").
#[derive(Debug, Clone)]
pub struct Listed {
    pub container: Inspected,
    pub status: Option<String>,
}

/// The last lines of what a failed command said.
fn said(r: &ProcResult) -> String {
    let out = if r.stderr.trim().is_empty() {
        r.stdout.trim()
    } else {
        r.stderr.trim()
    };
    let lines: Vec<&str> = out.split('\n').collect();
    let last = lines[lines.len().saturating_sub(3)..].join(" / ");
    // `slice(0, 400)`, in UTF-16 units.
    let units: Vec<u16> = last.encode_utf16().take(400).collect();
    String::from_utf16_lossy(&units)
}

const MINUTE: Duration = Duration::from_secs(60);

pub struct Docker {
    bin: String,
    proc: Proc,
}

impl Docker {
    pub fn new(bin: impl Into<String>) -> Docker {
        Docker {
            bin: bin.into(),
            proc: Proc::new(),
        }
    }

    async fn docker(
        &self,
        args: &[&str],
        timeout: Duration,
        stdin: Option<&str>,
    ) -> Result<ProcResult, DockerError> {
        self.proc
            .run(
                &self.bin,
                args,
                RunOptions {
                    timeout: Some(timeout),
                    stdin: stdin.map(str::to_owned),
                    ..RunOptions::default()
                },
            )
            .await
            .map_err(|e| DockerError(format!("docker {}: {}", args[0], e.reason)))
    }

    /// Run it and fail with what it said unless it exits 0.
    async fn ok(
        &self,
        args: &[&str],
        timeout: Duration,
        stdin: Option<&str>,
    ) -> Result<ProcResult, DockerError> {
        let r = self.docker(args, timeout, stdin).await?;
        if r.code == 0 {
            Ok(r)
        } else {
            Err(DockerError(format!("docker {}: {}", args[0], said(&r))))
        }
    }

    /// The engine's version, or why it can't be reached.
    pub async fn version(&self) -> Result<String, String> {
        match self
            .docker(
                &["version", "--format", "{{.Server.Version}}"],
                Duration::from_secs(15),
                None,
            )
            .await
        {
            Ok(r) if r.code == 0 && !r.stdout.trim().is_empty() => Ok(r.stdout.trim().to_owned()),
            Ok(r) => {
                let s = said(&r);
                Err(if s.is_empty() {
                    "Docker isn't running".into()
                } else {
                    s
                })
            }
            Err(e) => Err(e.0),
        }
    }

    async fn inspect_all(&self, names: &[String]) -> Result<Vec<Inspected>, DockerError> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        let mut args = vec!["inspect"];
        args.extend(names.iter().map(String::as_str));
        let r = self.docker(&args, MINUTE, None).await?;
        Ok(parse_inspect(&r.stdout))
    }

    /// The containers labelled as this host's Spaces.
    pub async fn list(&self, host_id: &str) -> Result<Vec<Listed>, DockerError> {
        let filter = format!("label={}={host_id}", label::HOST);
        let r = self
            .ok(
                &[
                    "ps",
                    "--all",
                    "--no-trunc",
                    "--filter",
                    &filter,
                    "--format",
                    "{{.Names}}\t{{.Status}}",
                ],
                MINUTE,
                None,
            )
            .await?;
        let statuses = parse_status_lines(&r.stdout);
        let names: Vec<String> = statuses.iter().map(|(n, _)| n.clone()).collect();
        let found = self.inspect_all(&names).await?;
        Ok(found
            .into_iter()
            .map(|container| {
                let status = statuses
                    .iter()
                    .find(|(n, _)| n == container.bare_name())
                    .map(|(_, s)| s.clone());
                Listed { container, status }
            })
            .collect())
    }

    /// One container, or None if there's none of that name.
    pub async fn inspect(&self, name: &str) -> Result<Option<Inspected>, DockerError> {
        Ok(self
            .inspect_all(&[name.to_owned()])
            .await?
            .into_iter()
            .next())
    }

    pub async fn image_exists(&self, reference: &str) -> Result<bool, DockerError> {
        let r = self
            .docker(
                &["image", "inspect", "--format", "{{.Id}}", reference],
                MINUTE,
                None,
            )
            .await?;
        Ok(r.code == 0)
    }

    pub async fn pull(&self, reference: &str) -> Result<(), DockerError> {
        self.ok(&["pull", "--quiet", reference], 60 * MINUTE, None)
            .await
            .map(drop)
    }

    /// Build `tag` from a Dockerfile given as text (no context).
    pub async fn build(&self, tag: &str, dockerfile: &str) -> Result<(), DockerError> {
        self.ok(
            &["build", "--quiet", "--tag", tag, "-"],
            30 * MINUTE,
            Some(dockerfile),
        )
        .await
        .map(drop)
    }

    /// `docker run` with these arguments; the new container's id.
    pub async fn run(&self, args: &[String]) -> Result<String, DockerError> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = self.ok(&args, 2 * MINUTE, None).await?;
        Ok(r.stdout.trim().to_owned())
    }

    pub async fn start(&self, name: &str) -> Result<(), DockerError> {
        self.ok(&["start", name], MINUTE, None).await.map(drop)
    }

    pub async fn stop(&self, name: &str) -> Result<(), DockerError> {
        self.ok(
            &["stop", "--time", "10", name],
            Duration::from_secs(45),
            None,
        )
        .await
        .map(drop)
    }

    /// Remove it, running or not, with its anonymous volumes.
    pub async fn remove(&self, name: &str) -> Result<(), DockerError> {
        self.ok(&["rm", "--force", "--volumes", name], MINUTE, None)
            .await
            .map(drop)
    }

    /// Run `argv` in it as `user`, with `stdin`; its exit code and output (a non-zero exit is a result).
    pub async fn exec(
        &self,
        name: &str,
        user: &str,
        argv: &[&str],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<ProcResult, DockerError> {
        let mut args = vec!["exec"];
        if stdin.is_some() {
            args.push("--interactive");
        }
        args.extend(["--user", user, name]);
        args.extend_from_slice(argv);
        self.docker(&args, timeout.unwrap_or(MINUTE), stdin).await
    }
}
