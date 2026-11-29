//! What routines need of the profile's assistant (apps/server/src/automations/RoutineHost.ts). The assistant area
//! (`huntaway-assistant`, R7.5) is above this crate, so it registers what it offers here when the composition root
//! builds it (`register`): the profile's assistant, made if it has none, its checked workspace, and `{{google}}`.
//! Until it does (and in tests that build no assistant) routines use what the rows say: the profile's existing
//! assistant thread (none is made: a routine fails "has no assistant yet"), its folder as its workspace, no Google,
//! and its `assistant_host`.

use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::Task;
use huntaway_store::rows::automation as rows;

/// What the assistant area offers routines (`AssistantAccess`). Each answers why not, as a run's detail says it.
pub trait AssistantAccess: Send + Sync + 'static {
    /// The profile's assistant, made if it has none.
    fn assistant(&self, profile: &str) -> Result<Task, String>;
    /// The assistant's workspace, checked: where a routine's precheck runs.
    fn workspace(&self, assistant: &Task) -> Result<String, String>;
    /// Where the assistant's Google server stands, for a routine's `{{google}}`; None for nothing to say.
    fn google(&self, profile: &str) -> Option<String>;
}

pub struct RoutineHost {
    db: Arc<Db>,
    host_id: String,
    host_name: String,
    access: std::sync::RwLock<Option<Arc<dyn AssistantAccess>>>,
}

impl RoutineHost {
    pub fn new(db: Arc<Db>, host_id: String, host_name: String) -> RoutineHost {
        RoutineHost {
            db,
            host_id,
            host_name,
            access: std::sync::RwLock::new(None),
        }
    }

    /// The assistant area's, from now on.
    pub fn register(&self, access: Arc<dyn AssistantAccess>) {
        *self.access.write().unwrap_or_else(|e| e.into_inner()) = Some(access);
    }

    fn access(&self) -> Option<Arc<dyn AssistantAccess>> {
        self.access
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The profile's assistant; why not, as a run's detail says it.
    pub fn assistant(&self, profile: &str) -> Result<Task, String> {
        if let Some(a) = self.access() {
            return a.assistant(profile);
        }
        let found = self
            .db
            .read(|c| -> Result<Option<Task>, Fail> {
                match rows::assistant_of(c, profile)? {
                    Some(id) => huntaway_board::tasks::repo::get(c, &id),
                    None => Ok(None),
                }
            })
            .map_err(|e| format!("{e:?}"))?;
        found.ok_or_else(|| "the profile has no assistant on this host yet".to_owned())
    }

    /// The assistant's workspace, checked (not one that's become a symlink): where a routine's precheck runs.
    pub fn workspace(&self, assistant: &Task) -> Result<String, String> {
        if let Some(a) = self.access() {
            return a.workspace(assistant);
        }
        let Some(dir) = &assistant.work_dir else {
            return Err("the assistant's workspace: it has none".into());
        };
        let path = std::path::Path::new(dir);
        if std::fs::read_link(path).is_ok() {
            return Err(format!("the assistant's workspace: {dir} is a symlink"));
        }
        if !path.is_dir() {
            return Err(format!("the assistant's workspace: {dir} isn't a folder"));
        }
        Ok(dir.clone())
    }

    /// Where the assistant's Google server stands, for a routine's `{{google}}`: nothing to say until the assistant
    /// area registers.
    pub fn google(&self, profile: &str) -> Option<String> {
        self.access().and_then(|a| a.google(profile))
    }

    /// Why routines on this host don't wake the profile's assistant (it runs on another host), as the user is told;
    /// None when they do.
    pub fn elsewhere(&self, profile: &str) -> Result<Option<String>, Fail> {
        let Some(p) = self
            .db
            .read(|c| huntaway_store::rows::profile::get(c, profile))?
        else {
            return Ok(None);
        };
        let Some(host) = p.assistant_host.filter(|h| *h != self.host_id) else {
            return Ok(None);
        };
        let name = self.db.read(|c| rows::link_name(c, &host))?.unwrap_or(host);
        Ok(Some(format!(
            "{}'s assistant runs on {name}, so routines on {} don't wake it: make this one on {name}, in its assistant's Routines tab there",
            p.name, self.host_name
        )))
    }
}
