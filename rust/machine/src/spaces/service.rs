//! Spaces (apps/server/src/spaces/Spaces.ts, HE-35; docs/plan/06-server.md, Spaces): Linux desktops in Docker, after
//! Cua Spaces. Each is a container of Huntaway's image (Cua's, which runs spacesd and Cua Driver on an XFCE desktop,
//! with Claude Code and Codex added), labelled as this host's. Making one pulls and builds the image when it isn't
//! there, starts the container, waits for spacesd and copies the chosen configs' sign-ins in: that runs in the
//! background, and the Space shows as `preparing` meanwhile (kept here, as the container may not exist yet) and as
//! `failed`, with why, if it fails.
//!
//! The board sees a Space's desktop in spacesd's own viewer. [`Spaces::view`] asks spacesd for a viewer ticket (which
//! only authorises a viewer's calls, and is never sent to a server: it goes in the URL's fragment) and gives a relay
//! ticket for this server's `/api/spaces/v/<ticket>/` (rust/server's `http.rs`), which passes the viewer's requests and
//! its media WebSocket to the container. spacesd's own token stays here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    NewSpace, Space, SpaceState, SpaceView, SpacesStatus, SpacesStatusDocker,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::columns::{now_timestamp, timestamp};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use huntaway_store::rows::settings;
use serde_json::Value;
use tokio::sync::watch;

use super::agent_files::{HomeFile, claude_files, claude_state, codex_files};
use super::containers::{
    DESKTOP_USER, Inspected, NAME_PREFIX, RunSpec, dockerfile, image_tag, is_space_id, js_trim,
    name_problem, port_of, run_args, to_space, token_of,
};
use super::docker::{Docker, DockerError};
use super::driver_mcp::{
    DriverAnswer, MCP_PATH, MCP_PROTOCOL, initialize, notification, parse_answer, request_body,
};
use super::spacesd::{
    CREATE_VIEWER_TICKET, POLICY_ALLOW_ACTIVATION, POLICY_VIEW_ONLY, TicketRequest, header_status,
    parse_viewer_ticket, viewer_ticket_request,
};
use super::{BashOutput, Endpoint, SpaceAccess};

/// How long a viewer's tickets last.
const VIEW_SECONDS: i64 = 3600;
/// How many times spacesd's health check is tried again, a second apart, once the container starts.
const HEALTHY_TRIES: u32 = 120;

/// The setting that gives this host's agents the `spaces` server (HE-37), off until the host's page turns it on.
pub const TOOLS_SETTING: &str = "spaces_tools";

/// The longest a command run in a Space ([`Spaces::bash`]) may take, in seconds.
pub const BASH_MAX_SECONDS: u64 = 600;

/// What the relay route reaches for a ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayTarget {
    pub id: String,
    pub port: u16,
}

fn unavailable(reason: impl Into<String>) -> RpcError {
    RpcError::Unavailable {
        what: "spaces".into(),
        reason: reason.into(),
    }
}

fn docker_failed(e: DockerError) -> RpcError {
    unavailable(e.0)
}

fn not_found(id: &str) -> RpcError {
    RpcError::NotFound {
        what: "space".into(),
        id: id.to_owned(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn iso_ms(ms: i64) -> String {
    timestamp(chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default())
}

/// `bytes` random bytes as lowercase hex.
fn hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The Space a container of ours is.
fn space_of(c: &Inspected, detail: Option<&str>) -> Result<Space, RpcError> {
    to_space(c, detail).ok_or_else(|| RpcError::Unavailable {
        what: "spaces".into(),
        reason: format!("not a Space: {}", c.name),
    })
}

/// The config folder, with the agent's default for an empty one, `~` expanded against `home` (agents/configEnv.ts).
fn config_dir(cfg: &AgentConfigRow, home: &Path) -> PathBuf {
    let d = cfg.config_dir.trim();
    let dir = if d.is_empty() {
        match cfg.agent {
            Agent::Codex => "~/.codex",
            Agent::Acp => "~/.gemini",
            _ => "~/.claude",
        }
    } else {
        d
    };
    if dir == "~" {
        home.to_path_buf()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(dir)
    }
}

/// What a `claude` started with this config gets to go through its proxy (agents/configEnv.ts `apiEnv`).
fn api_env(cfg: &AgentConfigRow) -> Vec<(String, String)> {
    let Some(url) = cfg
        .api_url
        .as_deref()
        .filter(|u| cfg.agent == Agent::Claude && !u.trim().is_empty())
    else {
        return vec![];
    };
    vec![
        (
            "ANTHROPIC_BASE_URL".into(),
            url.trim().trim_end_matches('/').to_owned(),
        ),
        (
            "ANTHROPIC_AUTH_TOKEN".into(),
            cfg.api_key.clone().unwrap_or_default(),
        ),
        ("ANTHROPIC_API_KEY".into(), String::new()),
    ]
}

/// A loopback proxy in the host's address becomes Docker's host gateway (`//127.0.0.1` or `//localhost` before `:`,
/// `/` or the end).
fn via_host_gateway(url: &str) -> String {
    for host in ["//127.0.0.1", "//localhost"] {
        if let Some(at) = url.find(host) {
            let after = &url[at + host.len()..];
            if after.is_empty() || after.starts_with([':', '/']) {
                return format!("{}//host.docker.internal{after}", &url[..at]);
            }
        }
    }
    url.to_owned()
}

/// The background work on a Space (`FiberMap`): what stops it, and what says it has ended.
struct Work {
    generation: u64,
    abort: tokio::task::AbortHandle,
    done: watch::Receiver<bool>,
}

struct Relay {
    id: String,
    port: u16,
    expires: i64,
}

#[derive(Default)]
struct State {
    /// Spaces being made or started, or that failed to be, by id: shown over what Docker says of them.
    pending: Vec<(String, Space)>,
    work: HashMap<String, Work>,
    generation: u64,
    relays: HashMap<String, Relay>,
    /// The driver's MCP sessions, by `<space id>/<key>`.
    sessions: HashMap<String, String>,
}

impl State {
    fn set_pending(&mut self, id: &str, space: Option<Space>) {
        match space {
            None => self.pending.retain(|(k, _)| k != id),
            Some(s) => match self.pending.iter_mut().find(|(k, _)| k == id) {
                Some(there) => there.1 = s,
                None => self.pending.push((id.to_owned(), s)),
            },
        }
    }

    fn pending(&self, id: &str) -> Option<&Space> {
        self.pending.iter().find(|(k, _)| k == id).map(|(_, s)| s)
    }

    /// `FiberMap.remove`: the work going on the Space is interrupted.
    fn stop_work(&mut self, id: &str) {
        if let Some(w) = self.work.remove(id) {
            w.abort.abort();
        }
    }
}

/// What a POST to `/mcp` answered.
struct Posted {
    status: u16,
    session: Option<String>,
    content_type: String,
    text: String,
}

/// What the area is made of.
pub struct SpacesParts {
    pub db: Arc<Db>,
    pub host_id: String,
    /// `HUNTAWAY_SPACES_IMAGE`: the image Spaces are built on.
    pub base_image: String,
    /// `HUNTAWAY_DOCKER`.
    pub docker_bin: String,
    pub home: PathBuf,
}

pub struct Spaces {
    db: Arc<Db>,
    docker: Docker,
    host_id: String,
    base: String,
    image: String,
    home: PathBuf,
    /// What answers on a Space's port is the Space's to choose: the server never follows it somewhere else.
    http: reqwest::Client,
    state: Mutex<State>,
}

impl Spaces {
    pub fn new(parts: SpacesParts) -> Arc<Spaces> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::custom(|a| {
                a.error("a Space's answers aren't followed")
            }))
            .no_proxy()
            .build()
            .expect("an HTTP client");
        Arc::new(Spaces {
            db: parts.db,
            docker: Docker::new(parts.docker_bin),
            host_id: parts.host_id,
            image: image_tag(&parts.base_image),
            base: parts.base_image,
            home: parts.home,
            http,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn ready(&self) -> Result<(), RpcError> {
        match self.docker.version().await {
            Ok(_) => Ok(()),
            Err(reason) => Err(unavailable(format!("Docker isn't available: {reason}"))),
        }
    }

    /// The Space's container, running or not; NotFound if it has none.
    async fn container(&self, id: &str) -> Result<Inspected, RpcError> {
        if !is_space_id(id) {
            return Err(not_found(id));
        }
        self.docker
            .inspect(&format!("{NAME_PREFIX}{id}"))
            .await
            .map_err(docker_failed)?
            .ok_or_else(|| not_found(id))
    }

    async fn list(&self) -> Vec<Space> {
        let listed = self.docker.list(&self.host_id).await.unwrap_or_default();
        let from_docker: Vec<Space> = listed
            .iter()
            .filter_map(|l| to_space(&l.container, l.status.as_deref()))
            .collect();
        let held = self.lock().pending.clone();
        let mut all: Vec<Space> = from_docker
            .iter()
            .map(|s| {
                held.iter()
                    .find(|(k, _)| *k == s.id)
                    .map_or_else(|| s.clone(), |(_, h)| h.clone())
            })
            .collect();
        all.extend(
            held.into_iter()
                .filter(|(k, _)| !from_docker.iter().any(|s| s.id == *k))
                .map(|(_, s)| s),
        );
        // `localeCompare` of ISO timestamps is their order.
        all.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        all
    }

    /// Whether the host's page has given its agents the `spaces` server.
    pub fn tools_enabled(&self) -> bool {
        self.db
            .read(|c| settings::get(c, TOOLS_SETTING))
            .ok()
            .flatten()
            .as_deref()
            == Some("true")
    }

    pub async fn status(&self) -> SpacesStatus {
        let v = self.docker.version().await;
        let agent_tools = self.tools_enabled();
        let (docker, spaces) = match v {
            Ok(version) => (
                SpacesStatusDocker {
                    available: true,
                    version: Some(version),
                    reason: None,
                },
                self.list().await,
            ),
            Err(reason) => (
                SpacesStatusDocker {
                    available: false,
                    version: None,
                    reason: Some(reason),
                },
                vec![],
            ),
        };
        SpacesStatus {
            docker,
            agent_tools,
            base_image: self.base.clone(),
            spaces,
        }
    }

    /// A config the Space is given, checked to be the agent's (an ACP agent's config gives a Space nothing: HE-69).
    fn config_for(
        &self,
        id: Option<&str>,
        agent: Agent,
        field: &str,
    ) -> Result<Option<AgentConfigRow>, RpcError> {
        let Some(id) = id else { return Ok(None) };
        let cfg = self
            .db
            .read(|c| agent_config::get(c, id))
            .map_err(|e: huntaway_store::Error| unavailable(e.to_string()))?
            .ok_or_else(|| RpcError::NotFound {
                what: "agent config".into(),
                id: id.to_owned(),
            })?;
        if cfg.agent != agent {
            let kind = match cfg.agent {
                Agent::Codex => "a Codex",
                Agent::Acp => "an ACP agent's",
                _ => "a Claude Code",
            };
            return Err(RpcError::Invalid {
                field: field.to_owned(),
                reason: format!("{} is {kind} config", cfg.name),
            });
        }
        Ok(Some(cfg))
    }

    fn config(&self, id: Option<&str>) -> Option<AgentConfigRow> {
        let id = id?;
        self.db.read(|c| agent_config::get(c, id)).ok().flatten()
    }

    /// The files a Space's configs give it. A proxy on the host's loopback is reached through Docker's host gateway.
    fn home_files(&self, claude: Option<&str>, codex: Option<&str>) -> Vec<HomeFile> {
        let read = |p: PathBuf| huntaway_platform::files::read_text(p).ok();
        let mut out = Vec::new();
        if let Some(cfg) = self.config(claude) {
            let dir = config_dir(&cfg, &self.home);
            let proxy: Vec<(String, String)> = api_env(&cfg)
                .into_iter()
                .map(|(k, v)| {
                    let v = if k == "ANTHROPIC_BASE_URL" {
                        via_host_gateway(&v)
                    } else {
                        v
                    };
                    (k, v)
                })
                .collect();
            out.extend(claude_files(
                read(dir.join(".credentials.json")).as_deref(),
                read(dir.join("settings.json")).as_deref(),
                read(dir.join("CLAUDE.md")).as_deref(),
                &proxy,
            ));
        }
        if let Some(cfg) = self.config(codex) {
            let dir = config_dir(&cfg, &self.home);
            out.extend(codex_files(
                read(dir.join("auth.json")).as_deref(),
                read(dir.join("config.toml")).as_deref(),
            ));
        }
        out
    }

    /// Write `files` in the desktop user's home in the container (`only_new`: unless it is there already).
    async fn write_home(
        &self,
        name: &str,
        files: &[HomeFile],
        only_new: bool,
    ) -> Result<(), RpcError> {
        for f in files {
            let script = format!(
                r#"set -e; h=$(getent passwd "$(id -un)" | cut -d: -f6); f="${{h:-$HOME}}/$1"; {}mkdir -p "$(dirname "$f")"; {}cat > "$f.tmp"; mv "$f.tmp" "$f""#,
                if only_new {
                    r#"[ -e "$f" ] && exit 0; "#
                } else {
                    ""
                },
                if f.secret { "umask 077; " } else { "" },
            );
            let r = self
                .docker
                .exec(
                    name,
                    DESKTOP_USER,
                    &["sh", "-c", &script, "sh", &f.path],
                    Some(&f.contents),
                    None,
                )
                .await
                .map_err(docker_failed)?;
            if r.code != 0 {
                let units: Vec<u16> = r.stderr.trim().encode_utf16().take(200).collect();
                let said = String::from_utf16_lossy(&units);
                return Err(unavailable(format!(
                    "couldn't write ~/{} in the Space: {said}",
                    f.path
                )));
            }
        }
        Ok(())
    }

    async fn copy_agents(&self, space: &Space) -> Result<(), RpcError> {
        let name = format!("{NAME_PREFIX}{}", space.id);
        let files = self.home_files(
            space.claude_config_id.as_deref(),
            space.codex_config_id.as_deref(),
        );
        self.write_home(&name, &files, false).await?;
        if space.claude_config_id.is_some() {
            let state = HomeFile {
                path: ".claude.json".into(),
                contents: claude_state(),
                secret: false,
            };
            self.write_home(&name, &[state], true).await?;
        }
        Ok(())
    }

    /// One try of spacesd's health check: its port.
    async fn health(&self, id: &str) -> Result<u16, RpcError> {
        let c = self.container(id).await?;
        if c.state.status != "running" {
            return Err(unavailable(format!("the container is {}", c.state.status)));
        }
        let Some(port) = port_of(&c) else {
            return Err(unavailable("spacesd's port isn't published"));
        };
        let r = self
            .http
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .map_err(|_| unavailable("spacesd isn't answering"))?;
        let status = r.status().as_u16();
        if status != 204 && status != 200 {
            return Err(unavailable(format!(
                "spacesd answered its health check with {status}"
            )));
        }
        Ok(port)
    }

    /// Waits for the container's spacesd to answer its health check; its port.
    async fn healthy(&self, id: &str) -> Result<u16, RpcError> {
        let mut tries = 0;
        loop {
            match self.health(id).await {
                Ok(port) => return Ok(port),
                Err(e) if tries >= HEALTHY_TRIES => return Err(e),
                Err(_) => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// Run `body` for the Space in the background, showing it as preparing (its steps' details) until it's done,
    /// failed if it fails.
    fn in_background<F>(self: &Arc<Self>, space: &Space, body: F)
    where
        F: FnOnce(Arc<Spaces>, Step) -> BoxFuture<'static, Result<(), RpcError>>,
    {
        let step = Step {
            spaces: Arc::downgrade(self),
            space: space.clone(),
        };
        step.set("Starting");
        let (tx, rx) = watch::channel(false);
        let me = self.clone();
        let space = space.clone();
        let mut state = self.lock();
        state.stop_work(&space.id);
        state.generation += 1;
        let generation = state.generation;
        let id = space.id.clone();
        let work = body(me.clone(), step);
        let task = tokio::spawn(async move {
            match work.await {
                Ok(()) => me.lock().set_pending(&space.id, None),
                Err(e) => {
                    let detail = match &e {
                        RpcError::NotFound { .. } => "Its container went.".to_owned(),
                        RpcError::Unavailable { reason, .. } | RpcError::Invalid { reason, .. } => {
                            reason.clone()
                        }
                        other => format!("{other:?}"),
                    };
                    let said = if matches!(e, RpcError::NotFound { .. }) {
                        "its container went".to_owned()
                    } else {
                        detail.clone()
                    };
                    tracing::warn!(module = "spaces", "space {}: {said}", space.id);
                    let failed = Space {
                        state: SpaceState::Failed,
                        detail: Some(detail),
                        ..space.clone()
                    };
                    me.lock().set_pending(&space.id, Some(failed));
                }
            }
            let mut state = me.lock();
            if state
                .work
                .get(&space.id)
                .is_some_and(|w| w.generation == generation)
            {
                state.work.remove(&space.id);
            }
            drop(state);
            let _ = tx.send(true);
        });
        state.work.insert(
            id,
            Work {
                generation,
                abort: task.abort_handle(),
                done: rx,
            },
        );
    }

    pub async fn create(self: &Arc<Self>, input: NewSpace) -> Result<Space, RpcError> {
        if let Some(problem) = name_problem(&input.name) {
            return Err(RpcError::Invalid {
                field: "name".into(),
                reason: problem.into(),
            });
        }
        let claude = self.config_for(
            input.claude_config_id.flatten().as_deref(),
            Agent::Claude,
            "claude_config_id",
        )?;
        let codex = self.config_for(
            input.codex_config_id.flatten().as_deref(),
            Agent::Codex,
            "codex_config_id",
        )?;
        self.ready().await?;
        let id = hex(5);
        let space = Space {
            id: id.clone(),
            name: js_trim(&input.name).to_owned(),
            image: self.image.clone(),
            state: SpaceState::Preparing,
            detail: Some("Starting".into()),
            direct: input.direct == Some(true),
            claude_config_id: claude.map(|c| c.id),
            codex_config_id: codex.map(|c| c.id),
            created_at: now_timestamp(),
        };
        let token = hex(24);
        let made = space.clone();
        self.in_background(&space, move |me, step| {
            Box::pin(async move {
                let image = me.image.clone();
                let base = me.base.clone();
                if !me
                    .docker
                    .image_exists(&image)
                    .await
                    .map_err(docker_failed)?
                {
                    if !me.docker.image_exists(&base).await.map_err(docker_failed)? {
                        step.set(&format!("Pulling {base}"));
                        me.docker.pull(&base).await.map_err(docker_failed)?;
                    }
                    step.set("Building Huntaway's image (Claude Code and Codex)");
                    me.docker
                        .build(&image, &dockerfile(&base))
                        .await
                        .map_err(docker_failed)?;
                }
                step.set("Starting the container");
                let args = run_args(&RunSpec {
                    id: &made.id,
                    name: &made.name,
                    image: &image,
                    host_id: &me.host_id,
                    token: &token,
                    direct: made.direct,
                    claude: made.claude_config_id.as_deref(),
                    codex: made.codex_config_id.as_deref(),
                    created_at: &made.created_at,
                });
                me.docker.run(&args).await.map_err(docker_failed)?;
                step.set("Waiting for its desktop");
                me.healthy(&made.id).await?;
                step.set("Copying sign-ins");
                me.copy_agents(&made).await
            })
        });
        Ok(space)
    }

    pub async fn start(self: &Arc<Self>, id: &str) -> Result<Space, RpcError> {
        let c = self.container(id).await?;
        let space = space_of(&c, None)?;
        // A running Space is started again only if getting it ready failed (its sign-ins weren't copied, say).
        let held = self.lock().pending(id).cloned();
        let failed = held.as_ref().is_some_and(|h| h.state == SpaceState::Failed);
        if c.state.status == "running" && !failed {
            return Ok(held.unwrap_or(space));
        }
        if c.state.status != "running" {
            self.docker
                .start(c.bare_name())
                .await
                .map_err(docker_failed)?;
        }
        let made = space.clone();
        self.in_background(&space, move |me, step| {
            Box::pin(async move {
                step.set("Waiting for its desktop");
                me.healthy(&made.id).await?;
                step.set("Copying sign-ins");
                me.copy_agents(&made).await
            })
        });
        Ok(Space {
            state: SpaceState::Preparing,
            detail: Some("Starting".into()),
            ..space
        })
    }

    pub async fn stop(&self, id: &str) -> Result<Space, RpcError> {
        let c = self.container(id).await?;
        {
            let mut state = self.lock();
            state.stop_work(id);
            state.set_pending(id, None);
        }
        self.docker
            .stop(c.bare_name())
            .await
            .map_err(docker_failed)?;
        space_of(&self.container(id).await?, None)
    }

    pub async fn remove(&self, id: &str) -> Result<(), RpcError> {
        if !is_space_id(id) {
            return Err(not_found(id));
        }
        let held = {
            let mut state = self.lock();
            let held = state.pending(id).is_some();
            state.stop_work(id);
            state.set_pending(id, None);
            state.relays.retain(|_, r| r.id != id);
            let prefix = format!("{id}/");
            state.sessions.retain(|k, _| !k.starts_with(&prefix));
            held
        };
        let c = self
            .docker
            .inspect(&format!("{NAME_PREFIX}{id}"))
            .await
            .map_err(docker_failed)?;
        match c {
            None if held => Ok(()),
            None => Err(not_found(id)),
            Some(c) => self
                .docker
                .remove(c.bare_name())
                .await
                .map_err(docker_failed),
        }
    }

    async fn running(&self, id: &str) -> Result<Inspected, RpcError> {
        let c = self.container(id).await?;
        if c.state.status != "running" {
            return Err(unavailable("The Space isn't running."));
        }
        Ok(c)
    }

    /// Copy its configs' sign-ins in again.
    pub async fn sync_agents(&self, id: &str) -> Result<Space, RpcError> {
        let c = self.running(id).await?;
        let space = space_of(&c, None)?;
        self.copy_agents(&space).await?;
        // Its sign-ins are in now, whatever failed before.
        let mut state = self.lock();
        if state
            .pending(id)
            .is_some_and(|s| s.state == SpaceState::Failed)
        {
            state.set_pending(id, None);
        }
        Ok(space)
    }

    pub async fn view(&self, id: &str, interactive: bool) -> Result<SpaceView, RpcError> {
        let c = self.running(id).await?;
        let (Some(port), Some(token)) = (port_of(&c), token_of(&c)) else {
            return Err(unavailable("The Space's spacesd isn't reachable."));
        };
        let body = viewer_ticket_request(&TicketRequest {
            ttl_seconds: VIEW_SECONDS as u64,
            policy: if interactive {
                POLICY_ALLOW_ACTIVATION
            } else {
                POLICY_VIEW_ONLY
            },
            clipboard: interactive,
            files_root: if interactive { "~" } else { "" },
        });
        let answer = async {
            let r = self
                .http
                .post(format!("http://127.0.0.1:{port}{CREATE_VIEWER_TICKET}"))
                .header("authorization", format!("Bearer {token}"))
                .header("x-grpc-web", "1")
                .header("accept", "application/grpc-web+proto")
                .header("content-type", "application/grpc-web+proto")
                .body(body)
                .send()
                .await?;
            let status = r.status().as_u16();
            let header = |k: &str| {
                r.headers()
                    .get(k)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let refused = header_status(
                header("grpc-status").as_deref(),
                header("grpc-message").as_deref(),
            );
            let bytes = r.bytes().await?;
            Ok::<_, reqwest::Error>(match refused {
                Some(why) => Err(why),
                None if status == 200 => parse_viewer_ticket(&bytes),
                None => Err(format!("spacesd answered {status}")),
            })
        }
        .await
        .map_err(|_| unavailable("spacesd isn't answering"))?;
        let ticket = answer.map_err(unavailable)?;
        let (relay, expires) = self.open_relay(id, port);
        Ok(SpaceView {
            relay_path: format!("/api/spaces/v/{relay}/viewer/"),
            direct_port: space_of(&c, None)?.direct.then_some(i64::from(port)),
            fragment: format!("#ticket={}", encode_uri_component(&ticket.ticket)),
            expires_at: iso_ms(expires),
        })
    }

    /// A relay ticket for Space `id`'s spacesd on `port`, for an hour (and many requests: the viewer makes many), with
    /// when it expires (ms). `view` makes one once spacesd has given a viewer ticket.
    pub fn open_relay(&self, id: &str, port: u16) -> (String, i64) {
        let relay = hex(24);
        let now = now_ms();
        let expires = now + VIEW_SECONDS * 1000;
        let mut state = self.lock();
        state.relays.retain(|_, r| r.expires > now);
        state.relays.insert(
            relay.clone(),
            Relay {
                id: id.to_owned(),
                port,
                expires,
            },
        );
        (relay, expires)
    }

    /// Waits for what is being done to the Space in the background (making or starting it) to end; the Space then.
    pub async fn settled(&self, id: &str) -> Result<Space, RpcError> {
        let done = self.lock().work.get(id).map(|w| w.done.clone());
        if let Some(mut done) = done {
            let _ = done.wait_for(|d| *d).await;
        }
        let held = self.lock().pending(id).cloned();
        match held {
            Some(s) => Ok(s),
            None => space_of(&self.container(id).await?, None),
        }
    }

    /// The Space a relay ticket opens, while it lasts.
    pub fn relay_target(&self, ticket: &str) -> Option<RelayTarget> {
        let now = now_ms();
        self.lock()
            .relays
            .get(ticket)
            .filter(|r| r.expires > now)
            .map(|r| RelayTarget {
                id: r.id.clone(),
                port: r.port,
            })
    }

    /// HE-37: give this host's agents the `spaces` server (from their next run), or not.
    pub async fn set_agent_tools(&self, on: bool) -> SpacesStatus {
        let _ = self
            .db
            .tx(|tx| settings::set(tx, TOOLS_SETTING, on.then_some("true")));
        self.status().await
    }

    /// Whether a run launched now gets the `spaces` server: the host's page turned it on, and Docker answers. Off (the
    /// default), Docker isn't asked: a launch then costs nothing.
    pub async fn tools_available(&self) -> bool {
        self.tools_enabled() && self.docker.version().await.is_ok()
    }

    /// A Space by its id, or by its name (NotFound when none has it, Invalid when several do).
    pub async fn find(&self, reference: &str) -> Result<Space, RpcError> {
        let r = js_trim(reference);
        let all = self.list().await;
        let lower = r.to_lowercase();
        if let Some(s) = all.iter().find(|s| s.id == lower) {
            return Ok(s.clone());
        }
        let named: Vec<&Space> = all.iter().filter(|s| s.name == r).collect();
        let matched: Vec<&Space> = if named.is_empty() {
            all.iter()
                .filter(|s| s.name.to_lowercase() == lower)
                .collect()
        } else {
            named
        };
        if matched.len() > 1 {
            return Err(RpcError::Invalid {
                field: "space".into(),
                reason: format!(
                    "{} Spaces are named {r}: name one by its id ({})",
                    matched.len(),
                    matched
                        .iter()
                        .map(|s| s.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
        matched
            .first()
            .map(|s| (*s).clone())
            .ok_or_else(|| not_found(r))
    }

    /// Run `command` with `bash -l` in a running Space, as its desktop user in its home, for at most `seconds`
    /// ([`BASH_MAX_SECONDS`]); its exit code (124 when it timed out) and output.
    pub async fn bash(
        &self,
        id: &str,
        command: &str,
        seconds: f64,
    ) -> Result<BashOutput, RpcError> {
        let c = self.running(id).await?;
        let limit = (seconds.round() as i64).clamp(1, BASH_MAX_SECONDS as i64) as u64;
        // `docker exec --user` keeps the image's HOME (/root), so the user's own is looked up; `timeout` stops the
        // command in the container, where Docker's CLI going away wouldn't.
        let script = r#"h=$(getent passwd "$(id -un)" | cut -d: -f6); export HOME="${h:-$HOME}"; cd "$HOME" 2>/dev/null; exec bash -lc "$1""#;
        let limit_text = limit.to_string();
        let r = self
            .docker
            .exec(
                c.bare_name(),
                DESKTOP_USER,
                &[
                    "timeout",
                    "--kill-after=5",
                    &limit_text,
                    "sh",
                    "-c",
                    script,
                    "sh",
                    command,
                ],
                None,
                Some(Duration::from_secs(limit + 30)),
            )
            .await
            .map_err(docker_failed)?;
        Ok(BashOutput {
            code: r.code,
            stdout: r.stdout,
            stderr: r.stderr,
        })
    }

    /// One POST to the Space's `/mcp`, in MCP session `session` if there is one.
    async fn post(
        &self,
        port: u16,
        token: &str,
        body: String,
        session: Option<&str>,
    ) -> Result<Posted, RpcError> {
        let send = async {
            let mut request = self
                .http
                .post(format!("http://127.0.0.1:{port}{MCP_PATH}"))
                .header("authorization", format!("Bearer {token}"))
                .header("accept", "application/json, text/event-stream")
                .header("mcp-protocol-version", MCP_PROTOCOL)
                .header("content-type", "application/json")
                .body(body);
            if let Some(s) = session {
                request = request.header("mcp-session-id", s);
            }
            let r = request.send().await?;
            let header = |k: &str| {
                r.headers()
                    .get(k)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let status = r.status().as_u16();
            let session = header("mcp-session-id");
            let content_type = header("content-type").unwrap_or_default();
            let text = r.text().await?;
            Ok::<_, reqwest::Error>(Posted {
                status,
                session,
                content_type,
                text,
            })
        };
        match tokio::time::timeout(Duration::from_secs(180), send).await {
            Ok(Ok(p)) => Ok(p),
            _ => Err(unavailable("spacesd isn't answering")),
        }
    }

    /// A new MCP session with the Space's driver (`initialize`, then `initialized`); None if spacesd keeps none.
    async fn open_session(&self, port: u16, token: &str) -> Result<Option<String>, RpcError> {
        let init = self
            .post(
                port,
                token,
                request_body(1, "initialize", &initialize()),
                None,
            )
            .await?;
        if init.status == 401 {
            return Err(unavailable("spacesd refused the Space's token"));
        }
        if init.status != 200 {
            return Err(unavailable(format!("spacesd answered {}", init.status)));
        }
        if let Some(s) = &init.session {
            self.post(
                port,
                token,
                notification("notifications/initialized"),
                Some(s),
            )
            .await?;
        }
        Ok(init.session)
    }

    /// One MCP request (`tools/list`, `tools/call`) to a running Space's Cua Driver, through spacesd's `/mcp`, in the
    /// MCP session kept for `key` (a task's, or `board`): the driver ties what it saw (a window's screenshot, which
    /// pixel clicks are measured on) to its session, so one caller's requests share one.
    pub async fn driver(
        &self,
        id: &str,
        key: &str,
        method: &str,
        params: &Value,
    ) -> Result<DriverAnswer, RpcError> {
        let c = self.running(id).await?;
        let (Some(port), Some(token)) = (port_of(&c), token_of(&c)) else {
            return Err(unavailable("The Space's spacesd isn't reachable."));
        };
        let at = format!("{id}/{key}");
        let body = request_body(2, method, params);
        let known = self.lock().sessions.get(&at).cloned();
        let mut session = match &known {
            Some(s) => Some(s.clone()),
            None => self.open_session(port, &token).await?,
        };
        let mut r = self
            .post(port, &token, body.clone(), session.as_deref())
            .await?;
        // A session spacesd forgot (it restarted, or let it go): a new one, once.
        if known.is_some() && (r.status == 404 || r.status == 400) {
            session = self.open_session(port, &token).await?;
            r = self.post(port, &token, body, session.as_deref()).await?;
        }
        if let Some(s) = session {
            self.lock().sessions.insert(at, s);
        }
        if r.status == 401 {
            return Ok(DriverAnswer::Error(
                "spacesd refused the Space's token".into(),
            ));
        }
        if r.status != 200 {
            return Ok(DriverAnswer::Error(format!(
                "spacesd answered {}",
                r.status
            )));
        }
        Ok(parse_answer(&r.content_type, &r.text, 2))
    }

    /// A running Space's spacesd endpoint (its published port on loopback and its token), for a direct gRPC-Web call.
    pub async fn endpoint(&self, id: &str) -> Result<Endpoint, RpcError> {
        let c = self.running(id).await?;
        match (port_of(&c), token_of(&c)) {
            (Some(port), Some(token)) => Ok(Endpoint { port, token }),
            _ => Err(unavailable("The Space's spacesd isn't reachable.")),
        }
    }
}

/// A Space's background work's steps: each shows as its detail while it's preparing.
pub struct Step {
    spaces: std::sync::Weak<Spaces>,
    space: Space,
}

impl Step {
    fn set(&self, detail: &str) {
        if let Some(spaces) = self.spaces.upgrade() {
            let s = Space {
                state: SpaceState::Preparing,
                detail: Some(detail.to_owned()),
                ..self.space.clone()
            };
            spaces.lock().set_pending(&self.space.id, Some(s));
        }
    }
}

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl SpaceAccess for Spaces {
    fn find<'a>(&'a self, space: &'a str) -> BoxFuture<'a, Result<Space, RpcError>> {
        Box::pin(Spaces::find(self, space))
    }

    fn endpoint<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Endpoint, RpcError>> {
        Box::pin(Spaces::endpoint(self, id))
    }

    fn bash<'a>(
        &'a self,
        id: &'a str,
        command: &'a str,
        seconds: u64,
    ) -> BoxFuture<'a, Result<BashOutput, RpcError>> {
        Box::pin(Spaces::bash(self, id, command, seconds as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loopback_proxy_goes_through_the_host_gateway() {
        assert_eq!(
            via_host_gateway("http://127.0.0.1:8080/v1"),
            "http://host.docker.internal:8080/v1"
        );
        assert_eq!(
            via_host_gateway("http://localhost"),
            "http://host.docker.internal"
        );
        assert_eq!(
            via_host_gateway("http://localhost.example.com"),
            "http://localhost.example.com"
        );
        assert_eq!(encode_uri_component("v1.a b/c"), "v1.a%20b%2Fc");
    }
}
