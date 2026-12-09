//! Images from an Antigravity account, whatever agent the task asking runs on (apps/server/src/images/ImageModel.ts;
//! HE-148, docs/plan/07-agents.md, Generated images). One turn of Antigravity through the board's ACP adapter
//! (`<launcher> acp-run`, as `AcpQueries` asks for its models), in a temp folder of its own, with no MCP servers; the
//! adapter refuses anything it asks permission for. The image is then read from the conversation's folder.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use huntaway_agents::acp::queries::{SIGNED_OUT, sign_in_reason};
use huntaway_agents::acp::spec::{AcpSpec, command_line, is_antigravity};
use huntaway_agents::config_env::{acp_home_env, config_dir};
use huntaway_agents::json::js_trim;
use huntaway_board::Fail;
use huntaway_board::tasks::repo as task_repo;
use huntaway_git::changes::utf16_slice;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::files::{error_message, on_path};
use huntaway_platform::proc::{Proc, ProcResult, RunOptions};
use huntaway_protocol::contracts::AspectRatio;
use huntaway_shared::acp::DEFAULT_ACP_ARGS;
use huntaway_store::datadir::attachments::MAX_BYTES;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::task::TaskRow;
use tokio::sync::Semaphore;

use super::ImageFailed;
use super::antigravity::{
    ImageFile, edit_prompt, image_extension, image_prompt, pick_image, read_turn, session_folders,
};

/// How long one image may take (some 30 seconds is usual; Antigravity tries up to three times).
const TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How many are made at a time on this host: each is an agent of its own.
const AT_ONCE: usize = 3;

/// The Antigravity account a task's images come from: a config of its project's or profile's, or the host's own CLI
/// (None).
type Account = Option<AgentConfigRow>;

/// An image's bytes and the extension they are told by: one that was made, or (HE-153) one staged in the turn's
/// working directory to be edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBytes {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

/// What the model reads of the server's configuration.
#[derive(Debug, Clone)]
pub struct ModelConfig {
    /// The launcher that runs `acp-run` (`HUNTAWAY_EXE`, else the server's own binary).
    pub exe: Option<String>,
    pub no_agents: bool,
    /// `HUNTAWAY_ANTIGRAVITY_BIN`: the host's own CLI, for a task with no Antigravity config.
    pub antigravity_bin: String,
    /// The server's `PATH`.
    pub path: String,
    pub home: PathBuf,
    pub tmp_dir: PathBuf,
    pub agent_env: Vec<(String, Option<String>)>,
}

impl ModelConfig {
    pub fn of(config: &ServerConfig) -> ModelConfig {
        ModelConfig {
            exe: config
                .exe
                .clone()
                .or_else(|| std::env::current_exe().ok())
                .map(|e| e.display().to_string()),
            no_agents: config.no_agents,
            antigravity_bin: config.antigravity_bin.clone(),
            path: config.path.clone(),
            home: config.home.clone(),
            tmp_dir: config.tmp_dir.clone(),
            agent_env: config.agent_env(),
        }
    }
}

pub struct ImageModel {
    config: ModelConfig,
    db: Arc<Db>,
    slots: Semaphore,
}

/// A temp folder only this user reads, gone when this is dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(parent: &Path) -> std::io::Result<TempDir> {
    let name = format!("huntaway-image-{}", uuid::Uuid::new_v4().simple());
    let dir = parent.join(name);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(TempDir(dir))
}

fn failed(reason: impl Into<String>) -> ImageFailed {
    ImageFailed::Reason(reason.into())
}

fn last_line(text: &str) -> String {
    utf16_slice(
        js_trim(js_trim(text).rsplit('\n').next().unwrap_or_default()),
        0,
        300,
    )
}

fn runs_antigravity(c: &AgentConfigRow) -> bool {
    is_antigravity(c.agent.as_str(), c.command.as_deref())
}

/// Whether a file's name ends as an image's does (`/\.(?:png|jpe?g|webp|gif)$/i`).
fn named_as_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        ["png", "jpg", "jpeg", "webp", "gif"]
            .iter()
            .any(|x| ext.eq_ignore_ascii_case(x))
    })
}

/// The images in a folder (not in those inside it), with when each was written, by name (as Node lists a folder).
fn images_in(folder: &str) -> Vec<ImageFile> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| named_as_image(n))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let path = format!("{folder}/{name}");
            let info = std::fs::metadata(&path).ok()?;
            let modified = info
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            Some(ImageFile {
                name,
                path,
                size: info.len(),
                modified,
            })
        })
        .collect()
}

impl ImageModel {
    pub fn new(config: ModelConfig, db: Arc<Db>) -> ImageModel {
        ImageModel {
            config,
            db,
            slots: Semaphore::new(AT_ONCE),
        }
    }

    fn runs_agents(&self) -> bool {
        self.config.exe.is_some() && !self.config.no_agents
    }

    fn host_has_cli(&self) -> bool {
        on_path(&self.config.path, &self.config.antigravity_bin)
    }

    /// The task's account; None when neither it nor the host has one.
    fn account_of(&self, task: &TaskRow) -> Result<Option<Account>, Fail> {
        let own = self.db.read(|c| {
            let project = match &task.project_id {
                Some(id) => task_repo::project(c, id)?,
                None => None,
            };
            for id in task_repo::configs(c, &task.profile_id, project.as_ref())? {
                if let Some(row) = agent_config::get(c, &id)?.filter(runs_antigravity) {
                    return Ok::<_, Fail>(Some(row));
                }
            }
            Ok(None)
        })?;
        Ok(match own {
            Some(row) => Some(Some(row)),
            None => self.host_has_cli().then_some(None),
        })
    }

    /// Whether `task` can have images made: its project or profile has an Antigravity config, or this host has the CLI.
    /// The agent it runs on doesn't matter.
    pub fn available(&self, task: &TaskRow) -> Result<bool, Fail> {
        Ok(self.runs_agents() && self.account_of(task)?.is_some())
    }

    /// Whether any task here might: what decides if runs get the server at all.
    pub fn installed(&self) -> Result<bool, Fail> {
        Ok(self.runs_agents()
            && (self.host_has_cli()
                || self
                    .db
                    .read(agent_config::list)?
                    .iter()
                    .any(runs_antigravity)))
    }

    /// One turn of Antigravity: what it printed. With `source`, the image is staged in the turn's temp dir first.
    async fn ask(
        &self,
        exe: &str,
        account: &Account,
        prompt: &str,
        aspect: Option<AspectRatio>,
        source: Option<&ImageBytes>,
    ) -> Result<ProcResult, String> {
        let dir = temp_dir(&self.config.tmp_dir).map_err(|e| {
            let parent = self.config.tmp_dir.to_string_lossy();
            error_message(
                "makeTempDirectoryScoped",
                &format!("{parent}/huntaway-image-"),
                &e,
            )
        })?;
        let cwd = dir.0.to_string_lossy().into_owned();
        let write = |path: &str, bytes: &[u8]| {
            std::fs::write(path, bytes).map_err(|e| error_message("writeFile", path, &e))
        };
        let text = match source {
            None => image_prompt(prompt, aspect),
            Some(s) => {
                let path = format!("{cwd}/source.{}", s.extension);
                write(&path, &s.bytes)?;
                edit_prompt(&path, prompt, aspect)
            }
        };
        let (program, args) = match account {
            None => (
                self.config.antigravity_bin.clone(),
                DEFAULT_ACP_ARGS.iter().map(|s| (*s).to_owned()).collect(),
            ),
            Some(row) => command_line(row.command.as_deref()),
        };
        let spec = AcpSpec {
            cwd: cwd.clone(),
            program,
            args,
            session_id: None,
            model: None,
            effort: None,
            mode: "default".into(),
            system_prompt: String::new(),
            input: false,
            requests_on_output: false,
            mcp_servers: vec![],
            approved_mcp: None,
        };
        let file = format!("{cwd}/spec.json");
        write(&file, crate::js::stringify(&spec.to_value()).as_bytes())?;
        let mut env = self.config.agent_env.clone();
        if let Some(row) = account {
            env.extend(
                acp_home_env(row, &self.config.home)
                    .into_iter()
                    .map(|(k, v)| (k, Some(v))),
            );
        }
        let out = Proc::new()
            .run(
                exe,
                &["acp-run", &file],
                RunOptions {
                    cwd: Some(dir.0.clone()),
                    timeout: Some(TIMEOUT),
                    env,
                    stdin: Some(text),
                },
            )
            .await
            .map_err(|e| e.reason);
        drop(dir);
        out
    }

    /// Generates an image for `task`, or edits `source` (HE-153), with its account; at most [`AT_ONCE`] at a time here.
    pub async fn make(
        &self,
        task: &TaskRow,
        prompt: &str,
        aspect: Option<AspectRatio>,
        source: Option<&ImageBytes>,
    ) -> Result<ImageBytes, ImageFailed> {
        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|e| ImageFailed::Board(Fail::Defect(e.to_string())))?;
        let account = self.account_of(task)?;
        let (Some(exe), Some(account), false) = (&self.config.exe, account, self.config.no_agents)
        else {
            return Err(failed(
                "This host has no Antigravity CLI (agy) to generate images with.",
            ));
        };
        let out = self
            .ask(exe, &account, prompt, aspect, source)
            .await
            .map_err(|e| failed(format!("Antigravity couldn't be asked: {e}")))?;
        if out.code == SIGNED_OUT {
            let command = account.as_ref().and_then(|row| row.command.as_deref());
            return Err(failed(format!(
                "{} on the board's host.",
                sign_in_reason(command)
            )));
        }
        let turn = read_turn(&out.stdout);
        let session = match (out.code, turn.error, turn.session) {
            (0, None, Some(session)) => session,
            (code, error, _) => {
                let why = error.unwrap_or_else(|| match last_line(&out.stderr) {
                    said if said.is_empty() => format!("it exited with {code}"),
                    said => said,
                });
                return Err(failed(format!("Antigravity failed: {why}")));
            }
        };
        let own = format!("{}/.gemini", self.config.home.to_string_lossy());
        let homes = match &account {
            None => vec![own],
            Some(row) => vec![config_dir(row, &self.config.home), own],
        };
        let files = session_folders(&session, &homes)
            .iter()
            .flat_map(|f| images_in(f))
            .collect();
        let Some(file) = pick_image(files, &turn.reply) else {
            let said = match utf16_slice(&turn.reply, 0, 500) {
                s if s.is_empty() => "(nothing)".to_owned(),
                s => s,
            };
            return Err(failed(format!(
                "Antigravity made no image. It said: {said}"
            )));
        };
        if file.size > MAX_BYTES as u64 {
            return Err(failed(format!(
                "The image is larger than {} MB.",
                MAX_BYTES / 1024 / 1024
            )));
        }
        let bytes = std::fs::read(&file.path).map_err(|e| {
            failed(format!(
                "The image couldn't be read: {}",
                error_message("readFile", &file.path, &e)
            ))
        })?;
        let Some(extension) = image_extension(&bytes) else {
            return Err(failed(format!(
                "What Antigravity saved ({}) isn't an image.",
                file.name
            )));
        };
        Ok(ImageBytes { bytes, extension })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_looked_for_by_its_names_end_in_any_case() {
        for name in ["a.png", "b.JPG", "c.jpeg", "d.webp", "e.x.gif"] {
            assert!(named_as_image(name), "{name}");
        }
        for name in ["png", "a.png.txt", "a.svg", "a.jpgg"] {
            assert!(!named_as_image(name), "{name}");
        }
    }

    #[test]
    fn the_last_line_it_said_cut_in_utf16_units() {
        assert_eq!(last_line("one\n  two  \n\n"), "two");
        assert_eq!(last_line(" \n"), "");
        assert_eq!(last_line(&"x".repeat(400)).len(), 300);
    }
}
