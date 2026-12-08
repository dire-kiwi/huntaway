//! The plugin host's process, kept running: one that stops is started again after a moment, then after twice as long
//! each time it stops soon after ([`RESTART_FIRST`] up to [`RESTART_MOST`]), so one that can't stay up isn't started
//! over and over. The plugins' parts ask through a [`Line`], whichever process is at its other end; what was asked of
//! one that stops fails at once, and so does what's asked until the next is up.
//!
//! The TypeScript server has its plugins in its own process, so they're up as long as it is.

use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use huntaway_platform::lines::TextLines;
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::sync::watch;
use tokio::time::Instant;

use super::peer::{Failure, Peer};
use super::{HostCommand, HostFacts, Services, Started, define_server};
use crate::servers::McpServers;

/// How long after it stops the plugin host is started again, the first time.
pub const RESTART_FIRST: Duration = Duration::from_secs(1);
/// And at most, however often it stops.
pub const RESTART_MOST: Duration = Duration::from_secs(5 * 60);
/// One that ran this long was well: when it stops it's started again as if for the first time.
const STEADY: Duration = Duration::from_secs(60);
/// How long a process that closed its line has to end, and the answers of one that ended to be read.
const ENDING: Duration = Duration::from_secs(1);

/// The line to the plugin host, whichever process that is now.
#[derive(Default)]
pub struct Line(watch::Sender<End>);

/// What's at the line's other end.
#[derive(Default)]
struct End {
    /// The plugin host's, while there's one.
    peer: Option<Arc<Peer>>,
    pid: Option<u32>,
    /// How many have started the plugins.
    started: u64,
}

impl Line {
    /// Asks the plugin host `method` with `params`: at once a failure while there's none.
    pub async fn ask(&self, method: &str, params: Value) -> Result<Value, Failure> {
        let peer = self.0.borrow().peer.clone();
        match peer {
            Some(peer) => peer.ask(method, params).await,
            None => Err(Failure::new(
                "unavailable",
                "the plugin host stopped and is being started again: try again in a moment",
            )),
        }
    }

    /// The plugin host's process, while there's one.
    pub fn pid(&self) -> Option<u32> {
        self.0.borrow().pid
    }

    /// Waits until `times` plugin hosts have started the plugins, the last still there or not.
    pub async fn started(&self, times: u64) {
        // It can't fail: the sender is ours.
        let _ = self.0.subscribe().wait_for(|e| e.started >= times).await;
    }

    fn up(&self, peer: &Arc<Peer>, pid: Option<u32>) {
        self.0.send_modify(|e| {
            e.peer = Some(peer.clone());
            e.pid = pid;
            e.started += 1;
        });
    }

    fn down(&self) {
        self.0.send_modify(|e| {
            e.peer = None;
            e.pid = None;
        });
    }
}

/// The plugins as the plugin host last started them.
pub type Running = Arc<RwLock<Arc<Vec<Started>>>>;

/// Has the plugin host at `peer` start the plugins.
async fn start_plugins(peer: &Peer, facts: &HostFacts) -> Result<Vec<Started>, String> {
    let asked = json!({
        "root": facts.root.display().to_string(),
        "host_id": facts.host_id,
        "host_name": facts.host_name,
    });
    let answer = peer.ask("start", asked).await.map_err(|f| f.message)?;
    serde_json::from_value(answer).map_err(|e| e.to_string())
}

/// A plugin host that started its plugins.
struct Process {
    child: Child,
    peer: Arc<Peer>,
    since: Instant,
}

/// Keeps a plugin host running.
pub struct Keeper {
    pub command: HostCommand,
    pub facts: HostFacts,
    pub services: Arc<Services>,
    pub servers: Arc<McpServers>,
    pub line: Arc<Line>,
    pub started: Running,
}

impl Keeper {
    /// The plugin host's process and the line to it, its log logged here.
    fn spawn(&self) -> std::io::Result<(Child, Arc<Peer>)> {
        let mut child = tokio::process::Command::new(&self.command.node)
            .arg("--disable-warning=ExperimentalWarning")
            .arg(&self.command.program)
            .args(&self.command.args)
            .current_dir(&self.command.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(std::io::Error::other("it has no pipes"));
        };
        tokio::spawn(async move {
            let mut lines = TextLines::new(BufReader::new(stderr));
            while let Some(line) = lines.next().await {
                tracing::info!(module = "plugins", "{line}");
            }
        });
        let peer = Peer::over(BufReader::new(stdout), stdin, self.services.clone());
        Ok((child, peer))
    }

    /// The plugins started in a new process, their servers defined and the line given to it; None (logged) when they
    /// couldn't be, with no process left.
    async fn begin(&self, (mut child, peer): (Child, Arc<Peer>)) -> Option<Process> {
        let started = tokio::select! {
            started = start_plugins(&peer, &self.facts) => started,
            Ok(status) = child.wait() => Err(format!("it stopped ({status})")),
        };
        match started {
            Ok(started) => {
                self.take_up(&peer, child.id(), started);
                Some(Process {
                    child,
                    peer,
                    since: Instant::now(),
                })
            }
            Err(e) => {
                tracing::error!(
                    module = "plugins",
                    "the plugin host didn't start the plugins: {e}"
                );
                let _ = child.kill().await;
                None
            }
        }
    }

    /// `peer` has started the plugins `started`: their servers are defined, and what's asked goes to it.
    fn take_up(&self, peer: &Arc<Peer>, pid: Option<u32>, started: Vec<Started>) {
        for s in started.iter().filter(|s| s.running()) {
            if let Some(mcp) = &s.mcp {
                define_server(
                    &self.servers,
                    &self.line,
                    &self.services.db,
                    &s.info.id,
                    mcp,
                );
            }
        }
        *self.started.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(started);
        self.line.up(peer, pid);
    }

    /// Starts the plugin host, then keeps it running on a task of its own, which is returned; Err when its program
    /// can't be run at all.
    pub async fn start(self) -> std::io::Result<tokio::task::JoinHandle<()>> {
        let process = self.begin(self.spawn()?).await;
        Ok(tokio::spawn(self.keep(process)))
    }

    async fn keep(self, mut process: Option<Process>) {
        let mut wait = RESTART_FIRST;
        loop {
            if let Some(mut p) = process.take() {
                let status = ended(&mut p).await;
                // What it was asked and hadn't answered fails now.
                self.line.down();
                if p.since.elapsed() >= STEADY {
                    wait = RESTART_FIRST;
                }
                let how = status.map_or("it closed its line".into(), |s| s.to_string());
                tracing::error!(module = "plugins", "the plugin host stopped ({how})");
            }
            tracing::info!(
                module = "plugins",
                "starting the plugin host again in {} s",
                wait.as_secs()
            );
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(RESTART_MOST);
            process = match self.spawn() {
                Ok(new) => self.begin(new).await,
                Err(e) => {
                    tracing::error!(
                        module = "plugins",
                        "the plugin host ({}) didn't start: {e}",
                        self.command.node.display()
                    );
                    None
                }
            };
        }
    }
}

/// Waits until `p` ends or closes its line, and leaves neither: the next one opens the same databases. How it ended,
/// unless it had to be killed.
async fn ended(p: &mut Process) -> Option<ExitStatus> {
    let status = tokio::select! {
        status = p.child.wait() => {
            // Its last answers are still read; a process it left may hold the pipe open.
            let _ = tokio::time::timeout(ENDING, p.peer.ended()).await;
            status.ok()
        }
        () = p.peer.ended() => match tokio::time::timeout(ENDING, p.child.wait()).await {
            Ok(status) => status.ok(),
            Err(_) => None,
        },
    };
    p.peer.close();
    if status.is_none() {
        let _ = p.child.kill().await;
    }
    status
}
