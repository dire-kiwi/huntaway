//! The launcher's side of a restart (apps/server/src/update/Supervisor.ts; inventory 05 §9, Update). `bin/huntaway`
//! runs the server as its child and holds the process id service managers, the desktop app and test scripts go by: to
//! restart, or to start a release in its place, the server writes what to exec to the launcher's restart file and exits
//! with [`EXEC_CODE`], and the launcher sources the file and execs it. The Rust server is run by the same launcher
//! (`HUNTAWAY_IMPL=rust`), so it restarts the same way rather than exec'ing itself.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The exit code with which a server asks `bin/huntaway` to exec what it wrote to its restart file.
pub const EXEC_CODE: i32 = 75;

/// Why an exec fails in a server the launcher did not start.
pub const NOT_SUPERVISED: &str = "not started by bin/huntaway, which execs for this server";

/// The serve flags a restart leaves out (asked for once). None today, as in the TypeScript.
pub const ONE_SHOT_ARGS: &[&str] = &[];

/// This server's arguments, for a restart: without [`ONE_SHOT_ARGS`].
pub fn restart_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !ONE_SHOT_ARGS.contains(&a.as_str()))
        .cloned()
        .collect()
}

/// An argument for `sh`, single-quoted.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A value in a message, in double quotes.
pub fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\\\""))
}

/// What the launcher sources: the program to exec, its arguments, and variables to add to its environment.
pub fn restart_script(exe: &str, args: &[String], env: &[(String, String)]) -> String {
    let mut lines = vec![
        format!("next={}", sh_quote(exe)),
        format!(
            "set -- {}",
            args.iter()
                .map(|a| sh_quote(a))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for (k, v) in env {
        lines.push(format!("{k}={}; export {k}", sh_quote(v)));
    }
    lines.join("\n") + "\n"
}

/// An exec this server could not ask for: `failed to exec <exe>: <reason>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecFailed {
    pub exe: String,
    pub reason: String,
}

impl std::fmt::Display for ExecFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "failed to exec {}: {}", self.exe, self.reason)
    }
}

fn is_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `bin/huntaway`, as this server sees it.
#[derive(Debug, Clone, Default)]
pub struct Supervisor {
    /// The launcher's process id, when it started this server: the server's process as a service manager sees it.
    pub pid: Option<u32>,
    /// Its restart file.
    pub file: Option<PathBuf>,
    /// Instead of exiting, for tests: what the exec would have been is recorded and it fails as unsupervised.
    #[doc(hidden)]
    pub record: Option<std::sync::Arc<std::sync::Mutex<Vec<ExecCall>>>>,
}

/// An exec asked for: what `bin/huntaway` would run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecCall {
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Supervisor {
    /// The launcher of `config` (its pid, its restart file), if it started this server.
    pub fn of(config: &huntaway_platform::config::ServerConfig) -> Supervisor {
        match &config.supervisor {
            Some(s) => Supervisor {
                pid: Some(s.pid),
                file: s.file.clone(),
                record: None,
            },
            None => Supervisor::default(),
        }
    }

    /// For tests: unsupervised, recording what it would have exec'd.
    pub fn recording() -> (Supervisor, std::sync::Arc<std::sync::Mutex<Vec<ExecCall>>>) {
        let record = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        (
            Supervisor {
                pid: None,
                file: None,
                record: Some(record.clone()),
            },
            record,
        )
    }

    /// Tell the launcher the server is up: `started` beside the restart file. From then on the launcher starts it
    /// again if it crashes; one that exits before then is not started again.
    pub fn started(&self) {
        let (Some(_), Some(file)) = (self.pid, &self.file) else {
            return;
        };
        let dir = file.parent().unwrap_or(Path::new("/"));
        if let Err(e) = std::fs::write(dir.join("started"), format!("{}\n", std::process::id())) {
            tracing::warn!(
                module = "supervisor",
                "telling bin/huntaway the server is up: {e}"
            );
        }
    }

    /// Writes the restart file for `exe` (its arguments, and `env` on top of this environment) and exits with
    /// [`EXEC_CODE`]. Only returns on failure.
    pub fn exec(&self, exe: &str, args: &[String], env: &[(String, String)]) -> ExecFailed {
        let failed = |reason: String| ExecFailed {
            exe: exe.to_owned(),
            reason: reason.chars().take(500).collect(),
        };
        if let Some(record) = &self.record {
            record
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(ExecCall {
                    exe: exe.to_owned(),
                    args: args.to_vec(),
                    env: env.to_vec(),
                });
        }
        let (Some(_), Some(file)) = (self.pid, &self.file) else {
            return failed(NOT_SUPERVISED.into());
        };
        let meta = match std::fs::metadata(exe) {
            Ok(m) => m,
            Err(e) => return failed(format!("{e}")),
        };
        if !meta.is_file() {
            return failed("Permission denied (not a file)".into());
        }
        if meta.permissions().mode() & 0o111 == 0 {
            return failed("Permission denied (not executable)".into());
        }
        if let Some((bad, _)) = env.iter().find(|(k, _)| !is_variable(k)) {
            return failed(format!("{} isn't a variable name", quoted(bad)));
        }
        let tmp = PathBuf::from(format!("{}.{}.tmp", file.display(), std::process::id()));
        let written = (|| {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(restart_script(exe, args, env).as_bytes())?;
            std::fs::rename(&tmp, file)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return failed(format!("writing {}: {e}", file.display()));
        }
        tracing::info!(module = "supervisor", "re-executing {exe}");
        // The launcher sources the file and execs it, as this server's process.
        std::process::exit(EXEC_CODE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_restart_file_sources_back_to_the_same_program_arguments_and_variables() {
        let dir = tempfile::tempdir().unwrap();
        let args: Vec<String> = [
            "serve",
            "--name",
            "it's \"mine\" $HOME `x` 100%",
            "--data-dir",
            "/a b/c",
            "",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let file = dir.path().join("next");
        std::fs::write(
            &file,
            restart_script(
                "/opt/it's/huntaway",
                &args,
                &[("HUNTAWAY_BUNDLED_SERVER".into(), "/a'b/$c".into())],
            ),
        )
        .unwrap();
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#". "$1"; printf '%s\n' "$next" "$HUNTAWAY_BUNDLED_SERVER" "$#" "$@""#)
            .arg("sh")
            .arg(&file)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut lines: Vec<&str> = text.split('\n').collect();
        lines.pop();
        let mut want = vec![
            "/opt/it's/huntaway".to_owned(),
            "/a'b/$c".into(),
            args.len().to_string(),
        ];
        want.extend(args.iter().cloned());
        assert_eq!(lines, want);
    }

    #[test]
    fn a_restart_keeps_every_argument() {
        let a: Vec<String> = ["serve", "--port", "7879", "--demo"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(restart_args(&a), a);
    }

    #[test]
    fn a_server_the_launcher_didnt_start_cant_exec() {
        let s = Supervisor::default();
        assert_eq!(s.pid, None);
        assert_eq!(
            s.exec("/bin/true", &[], &[]).to_string(),
            format!("failed to exec /bin/true: {NOT_SUPERVISED}")
        );
    }
}
