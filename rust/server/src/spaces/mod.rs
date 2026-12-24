//! Spaces: Linux desktops in Docker on this host, for agents to use and for the user to watch (docs/plan/09-devices.md).
//! What there is, is what Docker has; what is kept here is only what is being done to one, and who may look at it.

pub mod agent_files;
pub mod docker;
pub mod fill;
pub mod relay;
pub mod sign_ins;
pub mod spacesd;
pub mod teleport;
pub mod tools;
mod wire;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use agent_files::HomeFile;
use docker::{Container, Docker, container_of, dockerfile, image_tag, is_space_id, name_problem, run_args};
use spacesd::Endpoint;

use crate::app::{App, Inner};
use crate::contract::types::{Agent, AgentConfig, NewSpace, Space, SpaceState, SpaceView, SpacesStatus, SpacesStatusDocker};
use crate::error::{Error, Res, defect, invalid, not_found, unavailable};
use crate::platform::lock::held;
use crate::platform::proc::Out;
use crate::platform::text::{head, random_hex, secs, uri_component};
use crate::platform::time;
use crate::profiles::configs;
use crate::settings::store;

/// How long a link to a desktop is good for.
const VIEW: Duration = Duration::from_secs(3600);
/// How long a new desktop is waited for, a try a second.
const TRIES: usize = 120;
const TOOLS_SETTING: &str = "spaces_tools";
pub const BASH_LIMIT: i64 = 600;

/// What is being done to a Space on its own.
struct Work {
    ends: AbortHandle,
    /// Closed once it is done.
    done: watch::Receiver<()>,
}
struct Relay {
    space: String,
    port: u16,
    until: Instant,
}
pub struct State {
    /// Those being made or started, and those that failed to be, as they are told of.
    pending: Mutex<HashMap<String, Space>>,
    work: Mutex<HashMap<String, Work>>,
    relays: Mutex<HashMap<String, Relay>>,
    /// Sessions with a Space's Cua Driver, one for each task.
    sessions: Mutex<HashMap<(String, String), String>>,
    /// For servers in Spaces: they aren't followed anywhere else, nor asked through a proxy.
    http: reqwest::Client,
}
impl Default for State {
    fn default() -> Self {
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap_or_default();
        Self { pending: Mutex::default(), work: Mutex::default(), relays: Mutex::default(), sessions: Mutex::default(), http }
    }
}
impl State {
    fn pending(&self, id: &str) -> Option<Space> {
        held(&self.pending).get(id).cloned()
    }
    fn settle(&self, id: &str) {
        held(&self.pending).remove(id);
    }
    /// Gives up what is being done to one.
    fn give_up(&self, id: &str) {
        if let Some(work) = held(&self.work).remove(id) {
            work.ends.abort();
        }
        self.settle(id);
    }
    fn relayed(&self, ticket: &str) -> Option<u16> {
        held(&self.relays).get(ticket).filter(|r| r.until > Instant::now()).map(|r| r.port)
    }
}

fn down(reason: impl Into<String>) -> Error {
    unavailable("spaces", reason)
}
fn image(app: &Inner) -> String {
    image_tag(&app.config.spaces_image)
}
async fn container(app: &Inner, id: &str) -> Res<Container> {
    let found = if is_space_id(id) { Docker(app).find(&container_of(id)).await.map_err(down)? } else { None };
    found.ok_or_else(|| not_found("space", id))
}
async fn running(app: &Inner, id: &str) -> Res<Container> {
    let c = container(app, id).await?;
    if c.is_running() { Ok(c) } else { Err(down("The Space isn't running.")) }
}
fn space_of(c: &Container) -> Res<Space> {
    c.space(None).ok_or_else(|| defect(format!("not a Space: {}", c.name)))
}
fn endpoint_of(c: &Container) -> Res<Endpoint> {
    let (port, token) = c.endpoint().ok_or_else(|| down("The Space's spacesd isn't reachable."))?;
    Ok(Endpoint { port, token })
}
async fn endpoint(app: &Inner, id: &str) -> Res<Endpoint> {
    endpoint_of(&running(app, id).await?)
}

async fn list(app: &Inner) -> Vec<Space> {
    let mut all = Docker(app).list().await.unwrap_or_default();
    let pending = held(&app.spaces.pending).clone();
    for (id, space) in pending {
        match all.iter_mut().find(|s| s.id == id) {
            Some(slot) => *slot = space,
            None => all.push(space),
        }
    }
    all.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    all
}
pub fn tools_enabled(app: &Inner) -> Res<bool> {
    Ok(app.read(|t| store::get(t, TOOLS_SETTING))?.as_deref() == Some("true"))
}
/// Whether runs are given the spaces server. Docker isn't asked while the user hasn't turned it on.
pub async fn are_available(app: &Inner) -> bool {
    tools_enabled(app).unwrap_or(false) && Docker(app).version().await.is_ok()
}
pub async fn status(app: &Inner) -> Res<SpacesStatus> {
    let agent_tools = tools_enabled(app)?;
    let (docker, spaces) = match Docker(app).version().await {
        Ok(version) => (SpacesStatusDocker { available: true, version: Some(version), reason: None }, list(app).await),
        Err(reason) => (SpacesStatusDocker { available: false, version: None, reason: Some(reason) }, vec![]),
    };
    Ok(SpacesStatus { docker, agent_tools, base_image: app.config.spaces_image.clone(), spaces })
}
pub async fn set_agent_tools(app: &Inner, on: bool) -> Res<SpacesStatus> {
    app.tx(|t| store::set(t, TOOLS_SETTING, on.then_some("true")))?;
    status(app).await
}

/// The Space of this id or name.
pub async fn find(app: &Inner, asked: &str) -> Res<Space> {
    let asked = asked.trim();
    let all = list(app).await;
    if let Some(space) = all.iter().find(|s| s.id == asked.to_lowercase()) {
        return Ok(space.clone());
    }
    let mut named: Vec<&Space> = all.iter().filter(|s| s.name == asked).collect();
    if named.is_empty() {
        named = all.iter().filter(|s| s.name.to_lowercase() == asked.to_lowercase()).collect();
    }
    match named[..] {
        [] => Err(not_found("space", asked)),
        [one] => Ok(one.clone()),
        _ => {
            let ids = named.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ");
            Err(invalid("space", format!("{} Spaces are named {asked}: name one by its id ({ids})", named.len())))
        }
    }
}

// What is done on its own.

/// Says how far what is being done to a Space is.
struct Steps {
    app: App,
    space: Space,
}
impl Steps {
    fn at(&self, state: SpaceState, detail: impl Into<String>) {
        let space = Space { state, detail: Some(detail.into()), ..self.space.clone() };
        held(&self.app.spaces.pending).insert(space.id.clone(), space);
    }
    fn step(&self, detail: impl Into<String>) {
        self.at(SpaceState::Preparing, detail);
    }
    async fn ready(&self) -> Res<()> {
        let app = &self.app;
        self.step("Waiting for its desktop");
        let mut tries = 0;
        while let Err(e) = healthy(app, &self.space.id).await {
            tries += 1;
            if tries > TRIES {
                return Err(e);
            }
            tokio::time::sleep(secs(1)).await;
        }
        self.step("Copying sign-ins");
        copy_agents(app, &self.space).await
    }
    async fn made(&self, token: &str) -> Res<()> {
        let (docker, base, image) = (Docker(&self.app), &self.app.config.spaces_image, &self.space.image);
        if !docker.has_image(image).await.map_err(down)? {
            if !docker.has_image(base).await.map_err(down)? {
                self.step(format!("Pulling {base}"));
                docker.pull(base).await.map_err(down)?;
            }
            self.step("Building Huntaway's image (Claude Code and Codex)");
            docker.build(image, &dockerfile(base)).await.map_err(down)?;
        }
        self.step("Starting the container");
        docker.run(&run_args(&self.space, &self.app.identity.host_id, token)).await.map_err(down)?;
        self.ready().await
    }
}
fn work_on<F: Future<Output = Res<()>> + Send>(app: &App, space: &Space, body: impl FnOnce(std::sync::Arc<Steps>) -> F + Send + 'static) {
    let steps = std::sync::Arc::new(Steps { app: app.clone(), space: space.clone() });
    steps.step("Starting");
    let (sender, done) = watch::channel(());
    let work = tokio::spawn(async move {
        let _done = sender;
        let id = &steps.space.id;
        match body(steps.clone()).await {
            Ok(()) => steps.app.spaces.settle(id),
            Err(e) => {
                let why = match e {
                    Error::NotFound { .. } => "Its container went.".into(),
                    Error::Unavailable { reason, .. } => reason,
                    other => other.text(),
                };
                crate::warn!("spaces", "space {id}: {why}");
                steps.at(SpaceState::Failed, why);
            }
        }
    });
    if let Some(before) = held(&app.spaces.work).insert(space.id.clone(), Work { ends: work.abort_handle(), done }) {
        before.ends.abort();
    }
}

async fn healthy(app: &Inner, id: &str) -> Res<()> {
    let c = container(app, id).await?;
    if !c.is_running() {
        return Err(down(format!("the container is {}", c.status)));
    }
    let port = c.port().ok_or_else(|| down("spacesd's port isn't published"))?;
    Endpoint { port, token: String::new() }.is_healthy(&app.spaces.http).await.map_err(down)
}

async fn write_home(app: &Inner, id: &str, files: &[HomeFile], only_new: bool) -> Res<()> {
    let name = container_of(id);
    for f in files {
        let there = if only_new { "[ -e \"$f\" ] && exit 0; " } else { "" };
        let private = if f.is_secret { "umask 077; " } else { "" };
        let script = format!(
            "set -e; h=$(getent passwd \"$(id -un)\" | cut -d: -f6); f=\"${{h:-$HOME}}/$1\"; {there}mkdir -p \"$(dirname \"$f\")\"; {private}cat > \"$f.tmp\"; mv \"$f.tmp\" \"$f\""
        );
        let r = Docker(app).exec(&name, &["sh", "-c", &script, "sh", f.path], Some(&f.contents), secs(60)).await.map_err(down)?;
        if !r.ok() {
            return Err(down(format!("couldn't write ~/{} in the Space: {}", f.path, head(r.stderr.trim(), 200))));
        }
    }
    Ok(())
}
/// The API's environment, for a Space: what is on this computer is on another to it.
fn for_a_space(env: Vec<(String, Option<String>)>) -> Vec<(String, String)> {
    let there = |url: String| {
        for own in ["//127.0.0.1", "//localhost"] {
            if let Some((scheme, rest)) = url.split_once(own)
                && (rest.is_empty() || rest.starts_with([':', '/']))
            {
                return format!("{scheme}//host.docker.internal{rest}");
            }
        }
        url
    };
    let each = env.into_iter().filter_map(|(k, v)| Some((k, v?)));
    each.map(|(k, v)| if k == "ANTHROPIC_BASE_URL" { (k, there(v)) } else { (k, v) }).collect()
}
async fn copy_agents(app: &Inner, space: &Space) -> Res<()> {
    let (claude, api, codex) = app.read(|t| {
        let get = |id: &Option<String>| id.as_deref().map_or(Ok(None), |id| configs::get(t, id));
        let claude = get(&space.claude_config_id)?;
        let api = crate::runs::launch::api_env(t, claude.as_ref())?;
        Ok((claude, api, get(&space.codex_config_id)?))
    })?;
    let reader = |config: AgentConfig, or: &str| {
        let dir = if config.config_dir.trim().is_empty() { or } else { &config.config_dir };
        let dir = app.config.expand(dir.trim());
        move |file: &str| std::fs::read_to_string(Path::new(&dir).join(file)).ok()
    };
    let mut files = claude.map(|c| agent_files::claude(reader(c, "~/.claude"), for_a_space(api))).unwrap_or_default();
    files.extend(codex.into_iter().flat_map(|c| agent_files::codex(reader(c, "~/.codex"))));
    write_home(app, &space.id, &files, false).await?;
    if space.claude_config_id.is_some() {
        write_home(app, &space.id, &[agent_files::claude_state()], true).await?;
    }
    Ok(())
}

// What is asked of one.

fn config_for(app: &Inner, id: Option<&str>, agent: Agent, field: &str) -> Res<Option<String>> {
    let Some(id) = id else { return Ok(None) };
    let config = app.read(|t| configs::get(t, id))?.ok_or_else(|| not_found("agent config", id))?;
    if config.agent == agent {
        return Ok(Some(config.id));
    }
    let is = match config.agent {
        Agent::Codex => "a Codex",
        Agent::Acp => "an ACP agent's",
        Agent::Claude => "a Claude Code",
    };
    Err(invalid(field, format!("{} is {is} config", config.name)))
}
pub async fn create(app: &App, asked: NewSpace) -> Res<Space> {
    if let Some(problem) = name_problem(&asked.name) {
        return Err(invalid("name", problem));
    }
    let claude_config_id = config_for(app, asked.claude_config_id.flatten().as_deref(), Agent::Claude, "claude_config_id")?;
    let codex_config_id = config_for(app, asked.codex_config_id.flatten().as_deref(), Agent::Codex, "codex_config_id")?;
    Docker(app).version().await.map_err(|e| down(format!("Docker isn't available: {e}")))?;
    let space = Space {
        id: random_hex(5),
        name: asked.name.trim().to_owned(),
        image: image(app),
        state: SpaceState::Preparing,
        detail: Some("Starting".into()),
        direct: asked.direct == Some(true),
        claude_config_id,
        codex_config_id,
        created_at: time::now(),
    };
    let token = random_hex(24);
    work_on(app, &space, |steps| async move { steps.made(&token).await });
    Ok(space)
}
pub async fn start(app: &App, id: &str) -> Res<Space> {
    let c = container(app, id).await?;
    let space = space_of(&c)?;
    let pending = app.spaces.pending(id);
    let failed = pending.as_ref().is_some_and(|p| p.state == SpaceState::Failed);
    if c.is_running() && !failed {
        return Ok(pending.unwrap_or(space));
    }
    if !c.is_running() {
        Docker(app).start(&c.name).await.map_err(down)?;
    }
    work_on(app, &space, |steps| async move { steps.ready().await });
    Ok(Space { state: SpaceState::Preparing, detail: Some("Starting".into()), ..space })
}
pub async fn stop(app: &Inner, id: &str) -> Res<Space> {
    let c = container(app, id).await?;
    app.spaces.give_up(id);
    Docker(app).stop(&c.name).await.map_err(down)?;
    space_of(&container(app, id).await?)
}
pub async fn remove(app: &Inner, id: &str) -> Res<()> {
    if !is_space_id(id) {
        return Err(not_found("space", id));
    }
    let was_pending = app.spaces.pending(id).is_some();
    app.spaces.give_up(id);
    held(&app.spaces.relays).retain(|_, r| r.space != id);
    held(&app.spaces.sessions).retain(|(space, _), _| space != id);
    match Docker(app).find(&container_of(id)).await.map_err(down)? {
        Some(c) => Docker(app).remove(&c.name).await.map_err(down)?,
        None if was_pending => {}
        None => return Err(not_found("space", id)),
    }
    app.tx(|t| teleport::forget_space(t, id))
}
/// Copies the agents' logins into it again.
pub async fn sync_agents(app: &Inner, id: &str) -> Res<Space> {
    let space = space_of(&running(app, id).await?)?;
    copy_agents(app, &space).await?;
    if app.spaces.pending(id).is_some_and(|p| p.state == SpaceState::Failed) {
        app.spaces.settle(id);
    }
    Ok(space)
}
/// It once what is being done to it is done.
pub async fn settled(app: &Inner, id: &str) -> Res<Space> {
    let done = held(&app.spaces.work).get(id).map(|w| w.done.clone());
    if let Some(mut done) = done {
        let _ = done.changed().await;
    }
    match app.spaces.pending(id) {
        Some(space) => Ok(space),
        None => space_of(&container(app, id).await?),
    }
}

/// A link to its desktop, for the browser of who asks.
pub async fn view(app: &Inner, id: &str, interactive: bool) -> Res<SpaceView> {
    let c = running(app, id).await?;
    let at = endpoint_of(&c)?;
    let ticket = at.viewer_ticket(&app.spaces.http, VIEW.as_secs(), interactive).await.map_err(down)?;
    let relay = random_hex(24);
    let now = Instant::now();
    let mut relays = held(&app.spaces.relays);
    relays.retain(|_, r| r.until > now);
    relays.insert(relay.clone(), Relay { space: id.to_owned(), port: at.port, until: now + VIEW });
    Ok(SpaceView {
        relay_path: format!("{}{relay}/viewer/", relay::PREFIX),
        direct_port: space_of(&c)?.direct.then(|| at.port.into()),
        fragment: format!("#ticket={}", uri_component(&ticket)),
        expires_at: time::iso(time::now_ms() + 3_600_000),
    })
}

/// Runs a command as the desktop's user, with `timeout` ending it in the container too.
pub async fn bash(app: &Inner, id: &str, command: &str, seconds: i64) -> Res<Out> {
    let c = running(app, id).await?;
    let limit = seconds.clamp(1, BASH_LIMIT);
    let script = r#"h=$(getent passwd "$(id -un)" | cut -d: -f6); export HOME="${h:-$HOME}"; cd "$HOME" 2>/dev/null; exec bash -lc "$1""#;
    let argv = ["timeout", "--kill-after=5", &limit.to_string(), "sh", "-c", script, "sh", command];
    Docker(app).exec(&c.name, &argv, None, secs(limit.unsigned_abs() + 30)).await.map_err(down)
}
/// Asks its Cua Driver, in the session that is `key`'s. The inner error is what the driver itself says is wrong.
pub async fn driver(app: &Inner, id: &str, key: &str, method: &str, params: &Value) -> Res<Result<Value, String>> {
    let at = endpoint(app, id).await?;
    let key = (id.to_owned(), key.to_owned());
    let mut session = held(&app.spaces.sessions).get(&key).cloned();
    let answer = at.driver(&app.spaces.http, &mut session, method, params).await;
    if let Some(session) = session {
        held(&app.spaces.sessions).insert(key, session);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests;
