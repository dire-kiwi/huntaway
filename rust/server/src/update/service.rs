//! Running this host as a systemd user service, so that it starts with the computer.

use std::path::Path;
use std::time::Duration;

use crate::app::App;
use crate::contract::types::{RestartPhase, ServiceStatus};
use crate::error::{Res, unavailable};
use crate::platform::config::Config;
use crate::platform::data_dir::write_private;
use crate::platform::proc::{find_on_path, proc};
use crate::platform::text::head;

use super::restarts;

const NONE: &str = "this machine doesn't run systemd, so it can't run the host as a user service";

pub fn unit_name(port: u16) -> String {
    format!("huntaway-{port}.service")
}

/// The service a process runs in, from its `/proc/<pid>/cgroup`, and whether it is a user's.
pub fn service_of(cgroup: &str) -> Option<(String, bool)> {
    let line = cgroup.lines().find(|l| l.starts_with("0::")).or_else(|| cgroup.lines().find(|l| l.contains(":name=systemd:")))?;
    let path = line.splitn(3, ':').nth(2)?;
    let unit = path.rsplit('/').next().filter(|u| u.ends_with(".service"))?;
    let is_user = |part: &str| part.strip_prefix("user@").and_then(|p| p.strip_suffix(".service")).is_some_and(|n| n.parse::<u32>().is_ok());
    Some((unit.to_owned(), path.split('/').rev().skip(1).any(is_user)))
}

/// What of a server's environment a service of it keeps.
pub fn kept_env(env: &[(String, String)]) -> Vec<(String, String)> {
    const ONCE: [&str; 9] = [
        "HUNTAWAY_EXE",
        "HUNTAWAY_RESTART_FILE",
        "HUNTAWAY_SUPERVISOR_PID",
        "HUNTAWAY_SERVE_SIGNALS",
        "HUNTAWAY_MALLOC_MMAP",
        "HUNTAWAY_BUNDLED_SERVER",
        "HUNTAWAY_SKIP_DB_BACKUP_ONCE",
        "HUNTAWAY_CRASH_BACKOFF",
        "HUNTAWAY_TOOK_OVER",
    ];
    let mut kept: Vec<_> =
        env.iter().filter(|(k, _)| k.starts_with("HUNTAWAY_") && !ONCE.contains(&k.as_str()) && !k.starts_with("HUNTAWAY_DESKTOP_")).cloned().collect();
    kept.sort();
    kept
}

pub struct Spec {
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub shell: String,
    pub port: u16,
    pub cwd: String,
}
impl Spec {
    /// A server as this one was started, on this port.
    pub fn of(config: &Config, port: u16) -> Self {
        let mut args = vec!["serve".to_owned()];
        let mut given = config.args.iter();
        while let Some(arg) = given.next() {
            match arg.as_str() {
                "--port" => {
                    given.next();
                }
                a if a.starts_with("--port=") => {}
                a => args.push(a.to_owned()),
            }
        }
        args.extend(["--port".into(), port.to_string()]);
        Self {
            exe: config.bundled_server.clone().unwrap_or_else(|| config.exe.clone()),
            args,
            env: kept_env(&config.huntaway_env),
            shell: config.login_shell.clone(),
            port,
            cwd: config.cwd.clone(),
        }
    }

    pub fn unit(&self) -> Result<String, String> {
        let own = [&self.exe, &self.shell, &self.cwd].into_iter().chain(&self.args);
        if let Some(bad) = own.chain(self.env.iter().flat_map(|(k, v)| [k, v])).find(|s| s.contains(['\n', '\r', '\0'])) {
            return Err(format!("\"{}\" can't go in a unit file", bad.replace('"', "\\\"")));
        }
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"));
        let command = std::iter::once(&self.exe).chain(&self.args).map(|s| shell_quote(s)).collect::<Vec<_>>().join(" ");
        let env: String = self.env.iter().map(|(k, v)| format!("Environment={}\n", quoted(&format!("{k}={v}")))).collect();
        Ok(format!(
            "# Written by Huntaway (a host's page in Settings → Hosts, or `huntaway install-service`).\n\
             [Unit]\nDescription=Huntaway host on port {}\n\n\
             [Service]\n{env}WorkingDirectory=-{}\nExecStart={} -lc {}\nRestart=on-failure\nRestartSec=5\nKillMode=process\n\n\
             [Install]\nWantedBy=default.target\n",
            self.port,
            self.cwd.replace('%', "%%"),
            quoted(&self.shell).replace('$', "$$"),
            quoted(&format!("exec {command}")).replace('$', "$$"),
        ))
    }
}
/// Always quoted, for a unit that reads the same whatever is in it.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `systemctl`, `loginctl`: whether it did it, and what it said.
async fn ctl(config: &Config, program: &str, args: &[&str]) -> (bool, String) {
    let program = find_on_path(&config.path, program).unwrap_or_else(|| program.to_owned());
    let mut run = proc(&program).args(args.iter().copied()).limit(Duration::from_secs(30));
    if let Some(dir) = &config.runtime_dir {
        run = run.env("XDG_RUNTIME_DIR", dir);
    }
    match run.run().await {
        Ok(out) => (out.ok(), head([out.stderr.trim(), out.stdout.trim()].into_iter().find(|s| !s.is_empty()).unwrap_or_default(), 2000).to_owned()),
        Err(why) => (false, why),
    }
}
async fn systemctl(config: &Config, args: &[&str]) -> Result<(), String> {
    let (ok, said) = ctl(config, "systemctl", &[&["--user"], args].concat()).await;
    let args = args.join(" ");
    match (ok, said.is_empty()) {
        (true, _) => Ok(()),
        (false, true) => Err(format!("systemctl --user {args} failed")),
        (false, false) => Err(format!("systemctl --user {args} failed: {said}")),
    }
}

impl Config {
    fn system(&self, path: &str) -> String {
        format!("{}{path}", self.system_root)
    }
    fn has_systemd(&self) -> bool {
        cfg!(target_os = "linux") && self.desktop_version.is_none() && Path::new(&self.system("/run/systemd/system")).exists()
    }
    fn lingers(&self) -> bool {
        Path::new(&self.system(&format!("/var/lib/systemd/linger/{}", self.user))).exists()
    }
    fn unit_dir(&self) -> String {
        format!("{}/systemd/user", self.config_home)
    }
}

pub fn status(config: &Config, port: u16) -> Option<ServiceStatus> {
    if port == 0 || !config.has_systemd() {
        return None;
    }
    let (unit, dir) = (unit_name(port), config.unit_dir());
    let own = std::fs::read_to_string(config.system("/proc/self/cgroup")).ok().and_then(|text| service_of(&text));
    let running = own.as_ref().is_some_and(|(name, is_user)| *is_user && *name == unit);
    Some(ServiceStatus {
        path: format!("{dir}/{unit}"),
        installed: Path::new(&format!("{dir}/{unit}")).exists(),
        enabled: Path::new(&format!("{dir}/default.target.wants/{unit}")).exists(),
        running,
        other: own.filter(|_| !running).map(|(name, is_user)| if is_user { name } else { format!("{name} (system)") }),
        linger: config.lingers(),
        user: config.user.clone(),
        unit,
    })
}

pub async fn install(config: &Config, spec: &Spec, say: &(dyn Fn(&str) + Sync)) -> Result<ServiceStatus, String> {
    if !config.has_systemd() {
        return Err(NONE.into());
    }
    let (unit, dir, user) = (unit_name(spec.port), config.unit_dir(), &config.user);
    let (path, text) = (format!("{dir}/{unit}"), spec.unit()?);
    std::fs::create_dir_all(&dir).and_then(|()| write_private(Path::new(&path), text)).map_err(|e| format!("writing {path}: {e}"))?;
    say(&format!("wrote {path}"));
    if !config.lingers() {
        let (ok, said) = ctl(config, "loginctl", &["enable-linger"]).await;
        say(&if ok {
            format!("turned lingering on for {user}, so the service starts at boot")
        } else {
            format!("couldn't turn lingering on ({said}), so the service starts when {user} logs in; `sudo loginctl enable-linger {user}` starts it at boot")
        });
    }
    // A user's systemd that lingering just started takes a moment to answer.
    let mut tries = 0;
    while let Err(why) = systemctl(config, &["daemon-reload"]).await {
        tries += 1;
        if tries > 20 {
            return Err(why);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    systemctl(config, &["enable", &unit]).await?;
    say(&format!("enabled {unit}"));
    status(config, spec.port).ok_or_else(|| NONE.into())
}

/// `huntaway install-service`: installs it, and starts it unless a host is on that port already.
pub async fn install_and_start(config: &Config, spec: &Spec, listening: impl Future<Output = bool>) -> Result<(), String> {
    let say = |line: &str| println!("{line}");
    let unit = install(config, spec, &say).await?.unit;
    let (is_active, _) = ctl(config, "systemctl", &["--user", "is-active", &unit]).await;
    let verb = match is_active {
        true => "restart",
        false if listening.await => {
            let port = spec.port;
            say(&format!("A host is running on port {port} already, so {unit} isn't started: stop that one, then run `systemctl --user start {unit}`."));
            return Ok(());
        }
        false => "start",
    };
    systemctl(config, &[verb, &unit]).await?;
    say(&format!("{verb}ed {unit}"));
    say(&format!("Its log: journalctl --user -u {unit}"));
    Ok(())
}

/// Has the service take over from this server, once it has gone; or start again, when this server is the service.
async fn hand_over(app: &App, status: &ServiceStatus) {
    let (own, unit) = (std::process::id().to_string(), &status.unit);
    #[cfg(test)]
    {
        let how = if status.running { "restart" } else { "start" };
        let next = restarts::Next { exe: "systemctl".into(), args: vec![how.into(), unit.clone()], env: vec![] };
        crate::platform::lock::held(&app.update.became).push(next);
        let _ = own;
    }
    #[cfg(not(test))]
    {
        let script = if status.running {
            r#"exec systemctl --user restart "$2""#
        } else {
            r#"i=0; while kill -0 "$1" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; exec systemctl --user start "$2""#
        };
        let mut run = proc("sh").args(["-c", r#"setsid sh -c "$0" "$@" </dev/null >/dev/null 2>&1 &"#, script, "sh", &own, unit]);
        if let Some(dir) = &app.config.runtime_dir {
            run = run.env("XDG_RUNTIME_DIR", dir);
        }
        let started = run.run().await;
        if started.is_ok() && !status.running {
            crate::platform::proc::signal(std::process::id(), libc::SIGTERM);
        }
    }
}

pub fn install_and_switch(app: &App) -> Res<()> {
    let config = &app.config;
    if !config.has_systemd() {
        return Err(unavailable("service", NONE));
    }
    if config.port == 0 {
        return Err(unavailable("service", "this server listens on a port picked at random: start it with --port N first"));
    }
    let own = app.clone();
    restarts::begin(app, async move {
        let app = &own;
        let status = install(&app.config, &Spec::of(&app.config, app.config.port), &|line| restarts::log(app, line)).await?;
        restarts::phase(app, RestartPhase::Restarting, None);
        tokio::time::sleep(Duration::from_millis(300)).await;
        hand_over(app, &status).await;
        Ok(())
    })
}
