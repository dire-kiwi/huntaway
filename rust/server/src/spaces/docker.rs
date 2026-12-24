//! Docker, through its CLI, and the containers that are Spaces: what they are run with, and what is read back of them.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;

use crate::app::Inner;
use crate::contract::types::{Space, SpaceState};
use crate::platform::json;
use crate::platform::proc::{Out, proc};
use crate::platform::text::{head, secs, some};

/// Of the image that is built on the base one: a higher number has it built again.
const IMAGE_REVISION: u32 = 2;
pub const DESKTOP_USER: &str = "cua";
const SPACESD_PORT: u16 = 3211;
const NAME_PREFIX: &str = "huntaway-space-";

const HOST: &str = "huntaway.host";
const NAME: &str = "huntaway.space";
const CLAUDE: &str = "huntaway.claude-config";
const CODEX: &str = "huntaway.codex-config";
const DIRECT: &str = "huntaway.direct";
const CREATED: &str = "huntaway.created";

pub fn container_of(id: &str) -> String {
    format!("{NAME_PREFIX}{id}")
}
pub fn dockerfile(base: &str) -> String {
    format!(
        "FROM {base}\nUSER root\nRUN npm install -g @anthropic-ai/claude-code @openai/codex && npm cache clean --force && ln -sf \"$(npm prefix -g)/bin/claude\" \"$(npm prefix -g)/bin/codex\" /usr/local/bin/\nLABEL huntaway.space-image=\"{IMAGE_REVISION}\"\n"
    )
}
pub fn image_tag(base: &str) -> String {
    let mut plain = String::new();
    for c in base.chars() {
        if c.is_ascii_alphanumeric() || "_.-".contains(c) {
            plain.push(c);
        } else if !plain.ends_with('\u{1}') {
            plain.push('\u{1}');
        }
    }
    let plain = plain.replace('\u{1}', "_");
    head(&format!("huntaway-space:{IMAGE_REVISION}-{}", plain.trim_start_matches(['.', '_', '-'])), 128).to_owned()
}
pub fn name_problem(name: &str) -> Option<&'static str> {
    match name.trim() {
        "" => Some("a Space needs a name"),
        n if n.chars().count() > 60 => Some("at most 60 characters"),
        n if n.chars().any(|c| c < ' ') => Some("no control characters"),
        _ => None,
    }
}
pub fn is_space_id(id: &str) -> bool {
    (4..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// What a new Space's container is run with.
pub fn run_args(space: &Space, host: &str, token: &str) -> Vec<String> {
    let mut args: Vec<String> = ["run", "--detach", "--name"].map(str::to_owned).into();
    args.push(container_of(&space.id));
    args.extend(["--hostname".into(), format!("space-{}", space.id)]);
    args.extend(["--shm-size=1g", "--restart=unless-stopped", "--add-host=host.docker.internal:host-gateway"].map(str::to_owned));
    args.extend(["--env".into(), format!("CUA_ENV_TOKEN={token}")]);
    args.extend(["--publish".into(), format!("{}:{SPACESD_PORT}", if space.direct { "" } else { "127.0.0.1:" })]);
    let labels = [
        (HOST, Some(host)),
        (NAME, Some(space.name.trim())),
        (DIRECT, Some(if space.direct { "1" } else { "0" })),
        (CREATED, Some(space.created_at.as_str())),
        (CLAUDE, space.claude_config_id.as_deref()),
        (CODEX, space.codex_config_id.as_deref()),
    ];
    for (label, value) in labels.into_iter().filter_map(|(l, v)| Some((l, v?))) {
        args.extend(["--label".into(), format!("{label}={value}")]);
    }
    args.push(space.image.clone());
    args
}

/// What Docker says of a container.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Container {
    pub name: String,
    pub status: String,
    error: Option<String>,
    created: Option<String>,
    image: String,
    env: Vec<String>,
    labels: HashMap<String, String>,
    port: Option<u16>,
}
impl Container {
    fn read(c: &Value) -> Option<Self> {
        let text = |v: &Value| v.as_str().and_then(some);
        let ports = c["NetworkSettings"]["Ports"][format!("{SPACESD_PORT}/tcp")].as_array();
        let labels = c["Config"]["Labels"].as_object();
        Some(Self {
            name: c["Name"].as_str()?.trim_start_matches('/').to_owned(),
            status: c["State"]["Status"].as_str()?.to_owned(),
            error: text(&c["State"]["Error"]),
            created: text(&c["Created"]),
            image: c["Config"]["Image"].as_str()?.to_owned(),
            env: c["Config"]["Env"].as_array().into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_owned())).collect(),
            labels: labels.into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect(),
            port: ports.into_iter().flatten().find_map(|b| text(&b["HostPort"])).and_then(|p| p.parse().ok()).filter(|p| *p > 0),
        })
    }
    pub fn is_running(&self) -> bool {
        self.status == "running"
    }
    /// Where its spacesd is on this computer, and the token it takes.
    pub fn endpoint(&self) -> Option<(u16, String)> {
        Some((self.port?, self.env.iter().find_map(|v| v.strip_prefix("CUA_ENV_TOKEN="))?.to_owned()))
    }
    pub fn port(&self) -> Option<u16> {
        self.port
    }
    /// The Space it is, if it is one.
    pub fn space(&self, detail: Option<&str>) -> Option<Space> {
        let id = self.name.strip_prefix(NAME_PREFIX)?;
        let label = |name: &str| self.labels.get(name).cloned();
        Some(Space {
            id: id.to_owned(),
            name: label(NAME).unwrap_or_else(|| id.to_owned()),
            image: self.image.clone(),
            state: match self.status.as_str() {
                "running" => SpaceState::Running,
                "created" | "restarting" => SpaceState::Preparing,
                "dead" => SpaceState::Failed,
                _ => SpaceState::Stopped,
            },
            detail: self.error.clone().or_else(|| detail.map(str::to_owned)),
            direct: label(DIRECT).as_deref() == Some("1"),
            claude_config_id: label(CLAUDE).filter(|v| !v.is_empty()),
            codex_config_id: label(CODEX).filter(|v| !v.is_empty()),
            created_at: label(CREATED).or_else(|| self.created.clone()).unwrap_or_default(),
        })
    }
}
fn containers(json: &str) -> Vec<Container> {
    let all: Vec<Value> = json::from_str(json.trim()).unwrap_or_default();
    all.iter().filter_map(Container::read).collect()
}

/// The Docker of this computer. What goes wrong is told as text, as nothing here can act on it.
pub struct Docker<'a>(pub &'a Inner);
type Done<T> = Result<T, String>;

fn said(r: &Out) -> String {
    let all = some(&r.stderr).unwrap_or_else(|| r.stdout.trim().to_owned());
    let lines: Vec<&str> = all.lines().collect();
    head(&lines[lines.len().saturating_sub(3)..].join(" / "), 400).to_owned()
}
const fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

impl Docker<'_> {
    async fn ask(&self, args: &[&str], stdin: Option<&str>, limit: Duration) -> Done<Out> {
        let mut docker = proc(&self.0.config.docker_bin).args(args.iter().copied()).limit(limit);
        if let Some(text) = stdin {
            docker = docker.stdin(text);
        }
        // Its command isn't told, as a Space's token is in it.
        docker.run().await.map_err(|e| {
            let why = e.rsplit(": ").next().unwrap_or(&e);
            format!("docker {}: {why}", args[0])
        })
    }
    async fn ok(&self, args: &[&str], stdin: Option<&str>, limit: Duration) -> Done<String> {
        let r = self.ask(args, stdin, limit).await?;
        if r.ok() { Ok(r.stdout) } else { Err(format!("docker {}: {}", args[0], said(&r))) }
    }

    /// Its version, or why it can't be used.
    pub async fn version(&self) -> Done<String> {
        let r = self.ask(&["version", "--format", "{{.Server.Version}}"], None, secs(15)).await?;
        some(&r.stdout).filter(|_| r.ok()).ok_or_else(|| some(&said(&r)).unwrap_or_else(|| "Docker isn't running".into()))
    }
    async fn inspected(&self, names: &[&str]) -> Done<Vec<Container>> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        Ok(containers(&self.ask(&[&["inspect"], names].concat(), None, minutes(1)).await?.stdout))
    }
    /// The Spaces that are this host's.
    pub async fn list(&self) -> Done<Vec<Space>> {
        let ours = format!("label={HOST}={}", self.0.identity.host_id);
        let shown = self.ok(&["ps", "--all", "--no-trunc", "--filter", &ours, "--format", "{{.Names}}\t{{.Status}}"], None, minutes(1)).await?;
        let statuses: HashMap<&str, &str> = shown.lines().filter_map(|l| l.split_once('\t')).filter(|(name, _)| !name.is_empty()).collect();
        let names: Vec<&str> = statuses.keys().copied().collect();
        let found = self.inspected(&names).await?;
        Ok(found.iter().filter_map(|c| c.space(statuses.get(c.name.as_str()).copied())).collect())
    }
    pub async fn find(&self, name: &str) -> Done<Option<Container>> {
        Ok(self.inspected(&[name]).await?.into_iter().next())
    }
    pub async fn has_image(&self, image: &str) -> Done<bool> {
        Ok(self.ask(&["image", "inspect", "--format", "{{.Id}}", image], None, minutes(1)).await?.ok())
    }
    pub async fn pull(&self, image: &str) -> Done<()> {
        self.ok(&["pull", "--quiet", image], None, minutes(60)).await.map(drop)
    }
    pub async fn build(&self, tag: &str, dockerfile: &str) -> Done<()> {
        self.ok(&["build", "--quiet", "--tag", tag, "-"], Some(dockerfile), minutes(30)).await.map(drop)
    }
    pub async fn run(&self, args: &[String]) -> Done<()> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.ok(&args, None, minutes(2)).await.map(drop)
    }
    pub async fn start(&self, name: &str) -> Done<()> {
        self.ok(&["start", name], None, minutes(1)).await.map(drop)
    }
    pub async fn stop(&self, name: &str) -> Done<()> {
        self.ok(&["stop", "--time", "10", name], None, secs(45)).await.map(drop)
    }
    pub async fn remove(&self, name: &str) -> Done<()> {
        self.ok(&["rm", "--force", "--volumes", name], None, minutes(1)).await.map(drop)
    }
    /// Runs something in a container, as the desktop's user.
    pub async fn exec(&self, name: &str, argv: &[&str], stdin: Option<&str>, limit: Duration) -> Done<Out> {
        let mut args = vec!["exec"];
        args.extend(stdin.map(|_| "--interactive"));
        args.extend(["--user", DESKTOP_USER, name]);
        args.extend(argv);
        self.ask(&args, stdin, limit).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_space_is_read_back_as_it_was_run() {
        let mut space = Space {
            id: "abc123".into(),
            name: " Tests ".into(),
            image: "img:1".into(),
            claude_config_id: Some("cfg-1".into()),
            created_at: "2026-11-15T00:00:00.000Z".into(),
            ..Space::default()
        };
        let args = run_args(&space, "h1", "tok");
        for one in ["huntaway-space-abc123", "CUA_ENV_TOKEN=tok", "127.0.0.1::3211", "huntaway.host=h1", "huntaway.space=Tests", "huntaway.claude-config=cfg-1"]
        {
            assert!(args.iter().any(|a| a == one), "{one}");
        }
        assert!(args.last().unwrap() == "img:1" && !args.join(" ").contains(CODEX));
        space.direct = true;
        assert!(run_args(&space, "h1", "tok").contains(&":3211".to_owned()));

        let labels = json!({NAME: "Tests", CLAUDE: "cfg-1", DIRECT: "0", CREATED: "2026"});
        let inspected = json!([
            {
                "Name": "/huntaway-space-abc123", "State": {"Status": "running"},
                "Config": {"Image": "img:1", "Env": ["PATH=/bin", "CUA_ENV_TOKEN=tok"], "Labels": labels},
                "NetworkSettings": {"Ports": {"3211/tcp": [{"HostIp": "127.0.0.1", "HostPort": "40123"}], "3212/udp": null}},
            },
            {"Name": "/something-else", "State": {"Status": "exited"}, "Config": {"Image": "x"}},
        ]);
        let found = containers(&inspected.to_string());
        assert_eq!((found[0].endpoint(), found[1].space(None)), (Some((40123, "tok".into())), None));
        let read = found[0].space(Some("Up 2 minutes")).unwrap();
        let expected =
            Space { name: "Tests".into(), state: SpaceState::Running, detail: Some("Up 2 minutes".into()), direct: false, created_at: "2026".into(), ..space };
        assert_eq!(read, expected);
        assert!(containers("nonsense").is_empty());
    }

    #[test]
    fn names_and_tags() {
        assert_eq!((name_problem("Browser tests"), name_problem("  ")), (None, Some("a Space needs a name")));
        assert_eq!((name_problem("a\u{7}b"), name_problem(&"a".repeat(61))), (Some("no control characters"), Some("at most 60 characters")));
        assert_eq!(image_tag("ghcr.io/trycua/linux:24.04"), "huntaway-space:2-ghcr.io_trycua_linux_24.04");
        assert!(is_space_id("0a1b") && !is_space_id("abc") && !is_space_id("ABCD") && !is_space_id("a/../b"));
    }
}
