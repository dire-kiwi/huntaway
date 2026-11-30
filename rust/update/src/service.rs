//! Running a host as a systemd user service (apps/server/src/update/Service.ts, Systemd.ts; inventory 05 §2.6, §3.6,
//! §9). The unit runs `huntaway serve` with this server's flags and configuring variables, through the user's login
//! shell, with `KillMode=process`, so stopping or restarting the service leaves agents and terminals running.
//! Lingering is turned on, so it starts at boot. Not offered under the desktop app. Everything asked of the machine
//! goes through [`Systemd`], which tests replace: no test runs systemctl or touches this machine's units.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_platform::config::ServerConfig;
use huntaway_protocol::contracts::update::{RestartPhase, ServiceStatus};
use huntaway_protocol::errors::RpcError;

use crate::restarts::{JobFailed, Restarts};
use crate::supervisor::{quoted, restart_args, sh_quote};

/// The unit for a host on `port`: `huntaway-<port>.service`.
pub fn unit_name(port: u16) -> String {
    format!("huntaway-{port}.service")
}

/// Where user units go: `$XDG_CONFIG_HOME/systemd/user`.
pub fn unit_dir(config_home: &Path) -> PathBuf {
    config_home.join("systemd/user")
}

/// The systemd service a process is in, from its `/proc/<pid>/cgroup`: the unit, and whether it is a user one.
pub fn service_of(cgroup: &str) -> Option<(String, bool)> {
    let line = cgroup
        .split('\n')
        .find(|l| l.starts_with("0::"))
        .or_else(|| cgroup.split('\n').find(|l| l.contains(":name=systemd:")))?;
    let first = line.find(':')?;
    let second = line[first + 1..].find(':')? + first + 1;
    let path = &line[second + 1..];
    let last = path.rsplit('/').next().unwrap_or("");
    if !last.ends_with(".service") {
        return None;
    }
    // `/user@<n>.service/` somewhere in it.
    let user = path.match_indices("/user@").any(|(at, _)| {
        let rest = &path[at + 6..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with(".service/")
    });
    Some((last.to_owned(), user))
}

/// Variables a single start is given, which a unit leaves out.
const ONCE: &[&str] = &[
    "HUNTAWAY_EXE",
    "HUNTAWAY_RESTART_FILE",
    "HUNTAWAY_SUPERVISOR_PID",
    "HUNTAWAY_SERVE_SIGNALS",
    "HUNTAWAY_MALLOC_MMAP",
    "HUNTAWAY_BUNDLED_SERVER",
    "HUNTAWAY_SKIP_DB_BACKUP_ONCE",
    // A Rust release's launcher sets these to its own files each start (scripts/package-rust.sh): a unit that kept
    // them would run a later release with the plugin host and Node of the one it was installed from.
    "HUNTAWAY_PLUGIN_HOST",
    "HUNTAWAY_NODE",
];

/// The `HUNTAWAY_*` variables a unit keeps: those that configure the server, not the desktop app's nor one start's.
pub fn kept_env(env: &[(String, String)]) -> Vec<(String, String)> {
    let mut kept: Vec<(String, String)> = env
        .iter()
        .filter(|(k, _)| {
            k.starts_with("HUNTAWAY_")
                && !ONCE.contains(&k.as_str())
                && !k.starts_with("HUNTAWAY_DESKTOP_")
        })
        .cloned()
        .collect();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    kept
}

/// What a unit runs: `exe` with `args` (`serve …`), `env` on top of the user manager's, through `shell`, in `cwd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub shell: String,
    pub port: u16,
    pub cwd: String,
}

/// `args` without `--port N` (or `--port=N`), and with `--port <port>` at the end.
pub fn with_port(args: &[String], port: u16) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--port" {
            i += 1;
        } else if !a.starts_with("--port=") {
            out.push(a.clone());
        }
        i += 1;
    }
    out.push("--port".into());
    out.push(port.to_string());
    out
}

/// The spec that runs this server again: the release it was installed as, its flags with `serve` named, on `port`.
pub fn this_server(config: &ServerConfig, exe: &str, port: u16) -> Spec {
    let args = restart_args(&config.args);
    let args = if args.first().map(String::as_str) == Some("serve") {
        args
    } else {
        let mut a = vec!["serve".to_owned()];
        a.extend(args);
        a
    };
    Spec {
        exe: config
            .bundled_server
            .clone()
            .unwrap_or_else(|| exe.to_owned()),
        args: with_port(&args, port),
        env: kept_env(&config.huntaway_env),
        shell: config.login_shell.clone(),
        port,
        cwd: config.cwd.display().to_string(),
    }
}

/// A double-quoted word for a unit file: C escapes for `\` and `"`, `%` doubled, and `$` too where `dollar`.
fn unit_quote(s: &str, dollar: bool) -> String {
    let q = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{}\"", if dollar { q.replace('$', "$$") } else { q })
}

/// The unit file for `spec`, or why it can't be written (a newline or NUL in a value).
pub fn unit_text(spec: &Spec) -> Result<String, String> {
    let mut all: Vec<&str> = vec![&spec.exe, &spec.shell, &spec.cwd];
    all.extend(spec.args.iter().map(String::as_str));
    for (k, v) in &spec.env {
        all.push(k);
        all.push(v);
    }
    if let Some(bad) = all.iter().find(|s| s.contains(['\n', '\r', '\0'])) {
        return Err(format!("{} can't go in a unit file", quoted(bad)));
    }
    let mut words = vec![sh_quote(&spec.exe)];
    words.extend(spec.args.iter().map(|a| sh_quote(a)));
    let command = format!("exec {}", words.join(" "));
    let mut lines = vec![
        "# Written by Huntaway (a host's page in Settings → Hosts, or `huntaway install-service`)."
            .to_owned(),
        "[Unit]".into(),
        format!("Description=Huntaway host on port {}", spec.port),
        String::new(),
        "[Service]".into(),
    ];
    for (k, v) in &spec.env {
        lines.push(format!(
            "Environment={}",
            unit_quote(&format!("{k}={v}"), false)
        ));
    }
    lines.push(format!("WorkingDirectory=-{}", spec.cwd.replace('%', "%%")));
    lines.push(format!(
        "ExecStart={} -lc {}",
        unit_quote(&spec.shell, true),
        unit_quote(&command, true)
    ));
    lines.extend(
        [
            "Restart=on-failure",
            "RestartSec=5",
            "KillMode=process",
            "",
            "[Install]",
            "WantedBy=default.target",
            "",
        ]
        .map(str::to_owned),
    );
    Ok(lines.join("\n"))
}

/// What a `systemctl`/`loginctl` call came to: whether it succeeded, and what it said (stderr, else stdout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CtlResult {
    pub success: bool,
    pub out: String,
}

/// Everything the service install asks of the machine.
pub trait Systemd: Send + Sync {
    /// This machine runs systemd (`/run/systemd/system`).
    fn booted(&self) -> bool;
    /// `systemctl --user <args>`.
    fn systemctl(&self, args: &[&str]) -> CtlResult;
    /// `loginctl <args>`.
    fn loginctl(&self, args: &[&str]) -> CtlResult;
    /// This process's `/proc/self/cgroup`.
    fn cgroup(&self) -> Option<String>;
    /// Lingering is on for `user`.
    fn lingering(&self, user: &str) -> bool;
    /// Hand over to `unit` in a process that outlives this server: `restart` it now, or `start` it once `pid` has
    /// gone, after stopping that process.
    fn hand_over(&self, unit: &str, restart: bool, pid: u32);
}

/// systemd, as this machine has it.
pub struct RealSystemd {
    /// The user manager's runtime folder, for a server started outside a login session.
    pub runtime_dir: Option<PathBuf>,
}

impl RealSystemd {
    fn ctl(&self, program: &str, args: &[&str]) -> CtlResult {
        let mut c = std::process::Command::new(program);
        c.args(args).stdin(std::process::Stdio::null());
        if let Some(d) = &self.runtime_dir {
            c.env("XDG_RUNTIME_DIR", d);
        }
        match c.output() {
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_owned();
                let out = if err.is_empty() {
                    String::from_utf8_lossy(&o.stdout).trim().to_owned()
                } else {
                    err
                };
                CtlResult {
                    success: o.status.success(),
                    out: out.chars().take(2000).collect(),
                }
            }
            Err(e) => CtlResult {
                success: false,
                out: e.to_string(),
            },
        }
    }
    fn detached(&self, script: &str, args: &[String]) {
        let mut c = std::process::Command::new("sh");
        c.arg("-c")
            .arg(r#"setsid sh -c "$0" "$@" </dev/null >/dev/null 2>&1 &"#)
            .arg(script)
            .args(args);
        if let Some(d) = &self.runtime_dir {
            c.env("XDG_RUNTIME_DIR", d);
        }
        let _ = c.status();
    }
}

impl Systemd for RealSystemd {
    fn booted(&self) -> bool {
        cfg!(target_os = "linux") && Path::new("/run/systemd/system").exists()
    }
    fn systemctl(&self, args: &[&str]) -> CtlResult {
        let mut all = vec!["--user"];
        all.extend_from_slice(args);
        self.ctl("systemctl", &all)
    }
    fn loginctl(&self, args: &[&str]) -> CtlResult {
        self.ctl("loginctl", args)
    }
    fn cgroup(&self) -> Option<String> {
        std::fs::read_to_string("/proc/self/cgroup").ok()
    }
    fn lingering(&self, user: &str) -> bool {
        Path::new("/var/lib/systemd/linger").join(user).exists()
    }
    fn hand_over(&self, unit: &str, restart: bool, pid: u32) {
        if restart {
            self.detached(r#"exec systemctl --user restart "$1""#, &[unit.to_owned()]);
        } else {
            self.detached(
                r#"i=0; while kill -0 "$1" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; exec systemctl --user start "$2""#,
                &[pid.to_string(), unit.to_owned()],
            );
            // SAFETY: a signal to a process id; nothing of this process's memory is touched.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
    }
}

const UNAVAILABLE: &str =
    "this machine doesn't run systemd, so it can't run the host as a user service";

/// What the service area reads of the server's configuration.
#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub config_home: PathBuf,
    pub user: String,
    pub desktop_version: Option<String>,
}

impl ServiceConfig {
    pub fn of(config: &ServerConfig) -> ServiceConfig {
        ServiceConfig {
            config_home: config.config_home.clone(),
            user: config.user.clone(),
            desktop_version: config.desktop_version.clone(),
        }
    }
}

fn available(c: &ServiceConfig, systemd: &dyn Systemd) -> bool {
    c.desktop_version.is_none() && systemd.booted()
}

/// The service status of a host on `port`, where user services can run.
pub fn status_of(c: &ServiceConfig, systemd: &dyn Systemd, port: u16) -> Option<ServiceStatus> {
    if !available(c, systemd) {
        return None;
    }
    let unit = unit_name(port);
    let dir = unit_dir(&c.config_home);
    let own = service_of(&systemd.cgroup().unwrap_or_default());
    let running = own.as_ref().is_some_and(|(u, user)| *user && *u == unit);
    Some(ServiceStatus {
        path: dir.join(&unit).display().to_string(),
        installed: dir.join(&unit).exists(),
        enabled: dir.join("default.target.wants").join(&unit).exists(),
        running,
        other: match &own {
            None => None,
            Some(_) if running => None,
            Some((u, true)) => Some(u.clone()),
            Some((u, false)) => Some(format!("{u} (system)")),
        },
        linger: systemd.lingering(&c.user),
        user: c.user.clone(),
        unit,
    })
}

/// Writes the unit for `spec` (0600), turns lingering on and enables it; `say` hears what's done. It doesn't start it.
pub fn install(
    c: &ServiceConfig,
    systemd: &dyn Systemd,
    spec: &Spec,
    say: &mut dyn FnMut(&str),
) -> Result<ServiceStatus, String> {
    if !available(c, systemd) {
        return Err(UNAVAILABLE.into());
    }
    let unit = unit_name(spec.port);
    let dir = unit_dir(&c.config_home);
    let path = dir.join(&unit);
    let text = unit_text(spec)?;
    let tmp = PathBuf::from(format!("{}.{}.tmp", path.display(), std::process::id()));
    let written = (|| {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::create_dir_all(&dir)?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", path.display()));
    }
    say(&format!("wrote {}", path.display()));
    if !systemd.lingering(&c.user) {
        let o = systemd.loginctl(&["enable-linger"]);
        say(&if o.success {
            format!(
                "turned lingering on for {}, so the service starts at boot",
                c.user
            )
        } else {
            format!(
                "couldn't turn lingering on ({}), so the service starts when {} logs in; `sudo loginctl enable-linger {}` starts it at boot",
                o.out, c.user, c.user
            )
        });
    }
    let user = |args: &[&str]| -> Result<(), String> {
        let o = systemd.systemctl(args);
        if o.success {
            Ok(())
        } else {
            Err(format!(
                "systemctl --user {} failed{}",
                args.join(" "),
                if o.out.is_empty() {
                    String::new()
                } else {
                    format!(": {}", o.out)
                }
            ))
        }
    };
    // Lingering starts the user manager, if it wasn't running: give it a few seconds.
    let mut reloaded = user(&["daemon-reload"]);
    for _ in 0..20 {
        if reloaded.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        reloaded = user(&["daemon-reload"]);
    }
    reloaded?;
    user(&["enable", &unit])?;
    say(&format!("enabled {unit}"));
    status_of(c, systemd, spec.port).ok_or_else(|| UNAVAILABLE.into())
}

/// `huntaway install-service [serve flags…]`: install the unit, and start it, or restart it if it runs already. A host
/// running on the port some other way is left alone.
pub fn install_from_cli(
    c: &ServiceConfig,
    systemd: &dyn Systemd,
    spec: &Spec,
    listening: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let status = install(c, systemd, spec, say)?;
    let start = |verb: &str, say: &mut dyn FnMut(&str)| -> Result<(), String> {
        let o = systemd.systemctl(&[verb, &status.unit]);
        if o.success {
            say(&format!("{verb}ed {}", status.unit));
            Ok(())
        } else {
            Err(format!(
                "systemctl --user {verb} {} failed: {}",
                status.unit, o.out
            ))
        }
    };
    if systemd.systemctl(&["is-active", &status.unit]).success {
        start("restart", say)?;
    } else if listening() {
        say(&format!(
            "A host is running on port {} already, so {} isn't started: stop that one, then run `systemctl --user start {}`.",
            spec.port, status.unit, status.unit
        ));
        return Ok(());
    } else {
        start("start", say)?;
    }
    say(&format!("Its log: journalctl --user -u {}", status.unit));
    Ok(())
}

/// The service area of a running server: `admin.status`'s `service`, and `admin.installService`.
pub struct Service {
    pub config: ServiceConfig,
    pub systemd: Arc<dyn Systemd>,
    /// The port it listens on as given (0: one picked at random, which no unit is for).
    pub port: u16,
    /// What `this_server` makes the unit from.
    pub server: ServerConfig,
    pub restarts: Arc<Restarts>,
}

impl Service {
    /// `admin.status`'s `service`: none where user services can't run, or on a port picked at random.
    pub fn status(&self) -> Option<ServiceStatus> {
        if self.port == 0 {
            return None;
        }
        status_of(&self.config, self.systemd.as_ref(), self.port)
    }

    /// Installs this server's unit and hands over to it, as a restart job.
    pub fn install_and_switch(&self) -> Result<(), RpcError> {
        let unavailable = |reason: &str| RpcError::Unavailable {
            what: "service".into(),
            reason: reason.into(),
        };
        if !available(&self.config, self.systemd.as_ref()) {
            return Err(unavailable(UNAVAILABLE));
        }
        let (Some(pid), Some(exe)) = (self.restarts.supervisor.pid, self.server.exe.as_ref())
        else {
            return Err(unavailable(
                "this server wasn't started by bin/huntaway, so it can't hand over to a service",
            ));
        };
        if self.port == 0 {
            return Err(unavailable(
                "this server listens on a port picked at random: start it with --port N first",
            ));
        }
        let spec = this_server(&self.server, &exe.display().to_string(), self.port);
        let (config, systemd, restarts) = (
            self.config.clone(),
            self.systemd.clone(),
            self.restarts.clone(),
        );
        self.restarts.begin(async move {
            let r = restarts.clone();
            let status = tokio::task::spawn_blocking(move || {
                install(&config, systemd.as_ref(), &spec, &mut |l| r.log(l)).map(|s| (s, systemd))
            })
            .await
            .map_err(|e| JobFailed(e.to_string()))?
            .map_err(JobFailed)?;
            restarts.phase(RestartPhase::Restarting, None);
            tokio::time::sleep(crate::restarts::LAST_EVENTS).await;
            let (status, systemd) = status;
            systemd.hand_over(&status.unit, status.running, pid);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
