//! Spaces' plain parts (apps/server/src/spaces/containers.ts, HE-35): the containers' names and labels, the `docker
//! run` that makes one, the image Huntaway builds on Cua's, and a Space as `docker inspect` describes it. No I/O here.
//!
//! A Space is a container named `huntaway-space-<id>`, labelled with the host it belongs to (so test servers and other
//! data folders on the same Docker never see each other's), its name, the configs it was given and when it was made.
//! The container is the record: there is no table, and a Space deleted with `docker rm` is gone from the board too.

use std::collections::BTreeMap;

use huntaway_protocol::contracts::{Space, SpaceState};
use serde::Deserialize;

/// Bumped when [`dockerfile`] changes, so hosts build the new image.
pub const IMAGE_REVISION: u32 = 2;

/// The user the desktop runs as in Cua's image, whose home the sign-ins go in.
pub const DESKTOP_USER: &str = "cua";

/// spacesd's port in the container: gRPC, gRPC-Web, the viewer and the media WebSocket.
pub const SPACESD_PORT: u16 = 3211;

pub const NAME_PREFIX: &str = "huntaway-space-";

pub mod label {
    pub const HOST: &str = "huntaway.host";
    pub const NAME: &str = "huntaway.space";
    pub const CLAUDE: &str = "huntaway.claude-config";
    pub const CODEX: &str = "huntaway.codex-config";
    pub const DIRECT: &str = "huntaway.direct";
    pub const CREATED: &str = "huntaway.created";
}

/// Huntaway's image on `base`: Cua's, with Claude Code and Codex.
pub fn dockerfile(base: &str) -> String {
    [
        format!("FROM {base}"),
        "USER root".to_owned(),
        // npm's global bin folder in Cua's image isn't on PATH: the two are linked into one that is.
        r#"RUN npm install -g @anthropic-ai/claude-code @openai/codex && npm cache clean --force && ln -sf "$(npm prefix -g)/bin/claude" "$(npm prefix -g)/bin/codex" /usr/local/bin/"#.to_owned(),
        format!("LABEL huntaway.space-image=\"{IMAGE_REVISION}\""),
        String::new(),
    ]
    .join("\n")
}

/// The tag of Huntaway's image on `base`.
pub fn image_tag(base: &str) -> String {
    // `[^A-Za-z0-9_.-]+` → `_`, then leading `[._-]+` dropped.
    let mut replaced = String::new();
    let mut in_run = false;
    for c in base.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
            replaced.push(c);
            in_run = false;
        } else if !in_run {
            replaced.push('_');
            in_run = true;
        }
    }
    let trimmed = replaced.trim_start_matches(['.', '_', '-']);
    let tag = format!("huntaway-space:{IMAGE_REVISION}-{trimmed}");
    // `slice(0, 128)`: the tag is ASCII.
    tag.chars().take(128).collect()
}

/// JavaScript's `String.prototype.trim` (Unicode white space and line terminators).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// A name a Space may have: what the board shows, so anything printable up to 60 characters.
pub fn name_problem(name: &str) -> Option<&'static str> {
    let n = js_trim(name);
    if n.is_empty() {
        return Some("a Space needs a name");
    }
    if n.encode_utf16().count() > 60 {
        return Some("at most 60 characters");
    }
    if n.encode_utf16().any(|c| c < 32) {
        return Some("no control characters");
    }
    None
}

/// An id as `spaces.*` take it: lowercase letters and digits, as the server makes them.
pub fn is_space_id(id: &str) -> bool {
    (4..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// What a Space's `docker run` is made from.
pub struct RunSpec<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub image: &'a str,
    pub host_id: &'a str,
    /// spacesd's token, which the container is given in its environment.
    pub token: &'a str,
    pub direct: bool,
    pub claude: Option<&'a str>,
    pub codex: Option<&'a str>,
    pub created_at: &'a str,
}

/// `docker run`'s arguments for a Space. spacesd's port is published on a port Docker picks, on 127.0.0.1 unless
/// `direct`. Its token is what lets the host's server (and nobody else) drive it. Shared memory is raised for the
/// browsers in it, as Cua's own instructions do.
pub fn run_args(s: &RunSpec<'_>) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "run".into(),
        "--detach".into(),
        "--name".into(),
        format!("{NAME_PREFIX}{}", s.id),
        "--hostname".into(),
        format!("space-{}", s.id),
        "--shm-size=1g".into(),
        "--restart=unless-stopped".into(),
        // A proxy on the host's loopback is reached as host.docker.internal (`Spaces` rewrites its address).
        "--add-host=host.docker.internal:host-gateway".into(),
        "--env".into(),
        format!("CUA_ENV_TOKEN={}", s.token),
        "--publish".into(),
        format!(
            "{}:{SPACESD_PORT}",
            if s.direct { "" } else { "127.0.0.1:" }
        ),
        "--label".into(),
        format!("{}={}", label::HOST, s.host_id),
        "--label".into(),
        format!("{}={}", label::NAME, js_trim(s.name)),
        "--label".into(),
        format!("{}={}", label::DIRECT, if s.direct { "1" } else { "0" }),
        "--label".into(),
        format!("{}={}", label::CREATED, s.created_at),
    ];
    if let Some(c) = s.claude {
        args.extend(["--label".into(), format!("{}={c}", label::CLAUDE)]);
    }
    if let Some(c) = s.codex {
        args.extend(["--label".into(), format!("{}={c}", label::CODEX)]);
    }
    args.push(s.image.to_owned());
    args
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PortBinding {
    #[serde(rename = "HostIp", default)]
    pub host_ip: Option<String>,
    #[serde(rename = "HostPort", default)]
    pub host_port: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InspectedState {
    #[serde(rename = "Status")]
    pub status: String,
    #[serde(rename = "Running", default)]
    pub running: Option<bool>,
    #[serde(rename = "StartedAt", default)]
    pub started_at: Option<String>,
    #[serde(rename = "Error", default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InspectedConfig {
    #[serde(rename = "Image")]
    pub image: String,
    #[serde(rename = "Env", default)]
    pub env: Option<Vec<String>>,
    #[serde(rename = "Labels", default)]
    pub labels: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InspectedNetwork {
    #[serde(rename = "Ports", default)]
    pub ports: Option<BTreeMap<String, Option<Vec<PortBinding>>>>,
}

/// What is read of one container in `docker inspect`'s output.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Inspected {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Created", default)]
    pub created: Option<String>,
    #[serde(rename = "State")]
    pub state: InspectedState,
    #[serde(rename = "Config")]
    pub config: InspectedConfig,
    #[serde(rename = "NetworkSettings", default)]
    pub network: Option<InspectedNetwork>,
}

impl Inspected {
    /// Its name without Docker's leading `/`.
    pub fn bare_name(&self) -> &str {
        self.name.strip_prefix('/').unwrap_or(&self.name)
    }

    fn label(&self, key: &str) -> Option<&str> {
        self.config.labels.as_ref()?.get(key).map(String::as_str)
    }
}

/// `docker inspect`'s output, the containers it could read (none if any of them doesn't read).
pub fn parse_inspect(stdout: &str) -> Vec<Inspected> {
    let text = if js_trim(stdout).is_empty() {
        "[]"
    } else {
        stdout
    };
    huntaway_protocol::json_text::from_str(text).unwrap_or_default()
}

/// The id of a Space's container, from its name; None for a container that isn't one.
pub fn space_id_of(c: &Inspected) -> Option<&str> {
    c.bare_name().strip_prefix(NAME_PREFIX)
}

/// spacesd's token, from the container's environment.
pub fn token_of(c: &Inspected) -> Option<String> {
    c.config
        .env
        .as_ref()?
        .iter()
        .find_map(|v| v.strip_prefix("CUA_ENV_TOKEN=").map(str::to_owned))
}

/// The host port spacesd is published on, while the container runs.
pub fn port_of(c: &Inspected) -> Option<u16> {
    let bindings = c
        .network
        .as_ref()?
        .ports
        .as_ref()?
        .get(&format!("{SPACESD_PORT}/tcp"))?
        .as_ref()?;
    let port = bindings
        .iter()
        .find_map(|b| b.host_port.as_deref().filter(|p| !p.is_empty()))?;
    // `Number(…)`, then an integer above 0.
    let n: f64 = js_trim(port).parse().ok()?;
    (n.fract() == 0.0 && n > 0.0 && n <= f64::from(u16::MAX)).then_some(n as u16)
}

/// Docker's state as a Space's. A container that was made but never ran, or is restarting, is still being prepared.
fn state_of(status: &str) -> SpaceState {
    match status {
        "running" => SpaceState::Running,
        "created" | "restarting" => SpaceState::Preparing,
        "dead" => SpaceState::Failed,
        _ => SpaceState::Stopped,
    }
}

fn as_config(v: Option<&str>) -> Option<String> {
    v.filter(|v| !v.is_empty()).map(str::to_owned)
}

/// A Space as its container says, with `detail` (Docker's own status line) when there is one.
pub fn to_space(c: &Inspected, detail: Option<&str>) -> Option<Space> {
    let id = space_id_of(c)?;
    let error = c.state.error.as_deref().filter(|e| !e.is_empty());
    Some(Space {
        id: id.to_owned(),
        name: c.label(label::NAME).unwrap_or(id).to_owned(),
        image: c.config.image.clone(),
        state: state_of(&c.state.status),
        detail: error.or(detail).map(str::to_owned),
        direct: c.label(label::DIRECT) == Some("1"),
        claude_config_id: as_config(c.label(label::CLAUDE)),
        codex_config_id: as_config(c.label(label::CODEX)),
        created_at: c
            .label(label::CREATED)
            .or(c.created.as_deref())
            .unwrap_or("")
            .to_owned(),
    })
}

/// `docker ps --format '{{.Names}}\t{{.Status}}'`'s lines: each container's name and its status line.
pub fn parse_status_lines(stdout: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in stdout.split('\n') {
        let mut parts = line.split('\t');
        let (Some(name), Some(status)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(n, _)| n == name) {
            Some(there) => there.1 = status.to_owned(),
            None => out.push((name.to_owned(), status.to_owned())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // plain.test.ts, "a Space's container".
    fn spec() -> RunSpec<'static> {
        RunSpec {
            id: "ab12c",
            name: " Research ",
            image: "huntaway-space:2-x",
            host_id: "host-1",
            token: "tok",
            direct: false,
            claude: Some("cfg-1"),
            codex: None,
            created_at: "2026-11-01T00:00:00.000Z",
        }
    }

    #[test]
    fn is_run_with_its_token_a_loopback_port_unless_direct_and_its_labels() {
        let args = run_args(&spec());
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--env" && w[1] == "CUA_ENV_TOKEN=tok")
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--publish" && w[1] == "127.0.0.1::3211")
        );
        assert!(args.contains(&"huntaway.space=Research".to_owned()));
        assert!(args.contains(&"huntaway.claude-config=cfg-1".to_owned()));
        assert!(!args.iter().any(|a| a.starts_with("huntaway.codex-config")));
        assert_eq!(args.last().map(String::as_str), Some("huntaway-space:2-x"));
        let direct = run_args(&RunSpec {
            direct: true,
            ..spec()
        });
        assert!(direct.contains(&":3211".to_owned()));
        assert!(direct.contains(&"huntaway.direct=1".to_owned()));
    }

    #[test]
    fn is_read_back_from_docker_inspect() {
        let out = r#"[{"Name":"/huntaway-space-ab12c","Created":"2026-11-01T00:00:01Z","State":{"Status":"running","Running":true},
          "Config":{"Image":"img","Env":["PATH=/bin","CUA_ENV_TOKEN=secret"],"Labels":{"huntaway.space":"Research","huntaway.direct":"0","huntaway.claude-config":"cfg-1","huntaway.created":"2026-11-01T00:00:00.000Z"}},
          "NetworkSettings":{"Ports":{"3211/tcp":[{"HostIp":"127.0.0.1","HostPort":"49153"}]}}},
          {"Name":"/someone-else","State":{"Status":"exited"},"Config":{"Image":"x","Env":null,"Labels":null}}]"#;
        let found = parse_inspect(out);
        assert_eq!(found.len(), 2);
        assert_eq!(token_of(&found[0]).as_deref(), Some("secret"));
        assert_eq!(port_of(&found[0]), Some(49153));
        let s = to_space(&found[0], Some("Up 3 minutes")).expect("a Space");
        assert_eq!(s.id, "ab12c");
        assert_eq!(s.name, "Research");
        assert_eq!(s.state, SpaceState::Running);
        assert_eq!(s.detail.as_deref(), Some("Up 3 minutes"));
        assert_eq!(s.claude_config_id.as_deref(), Some("cfg-1"));
        assert_eq!(s.codex_config_id, None);
        assert_eq!(s.created_at, "2026-11-01T00:00:00.000Z");
        assert!(to_space(&found[1], None).is_none());
        assert_eq!(port_of(&found[1]), None);
        assert!(parse_inspect("").is_empty());
        assert!(parse_inspect("not json").is_empty());
        assert_eq!(
            parse_status_lines("a\tUp 1 second\n\nb\tExited (0)\n"),
            vec![
                ("a".to_owned(), "Up 1 second".to_owned()),
                ("b".to_owned(), "Exited (0)".to_owned())
            ]
        );
    }

    #[test]
    fn has_a_name_the_board_can_show_and_an_image_tag_docker_takes() {
        assert_eq!(name_problem("  "), Some("a Space needs a name"));
        assert_eq!(name_problem(&"x".repeat(61)), Some("at most 60 characters"));
        assert_eq!(name_problem("a\u{7}b"), Some("no control characters"));
        assert_eq!(name_problem("Résumé ✓"), None);
        assert_eq!(
            image_tag("ghcr.io/trycua/linux:24.04"),
            "huntaway-space:2-ghcr.io_trycua_linux_24.04"
        );
        assert!(is_space_id("ab12c"));
        assert!(!is_space_id("AB12C"));
        assert!(!is_space_id("ab"));
        assert!(dockerfile("base:1").starts_with("FROM base:1\nUSER root\n"));
    }
}
