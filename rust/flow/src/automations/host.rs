//! What routines need of the profile's assistant (apps/server/src/automations/RoutineHost.ts). The assistant area
//! (6.7) isn't on the Rust host yet, so this is what the rows say, as the TypeScript's is until the assistant
//! registers: the profile's existing assistant thread (none is made: a routine fails "has no assistant yet"), its
//! folder as its workspace, no Google, and its `assistant_host`.

use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::Task;
use huntaway_store::rows::automation as rows;

pub struct RoutineHost {
    db: Arc<Db>,
    host_id: String,
    host_name: String,
}

impl RoutineHost {
    pub fn new(db: Arc<Db>, host_id: String, host_name: String) -> RoutineHost {
        RoutineHost {
            db,
            host_id,
            host_name,
        }
    }

    /// The profile's assistant; why not, as a run's detail says it.
    pub fn assistant(&self, profile: &str) -> Result<Task, String> {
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

    /// Where the assistant's Google server stands, for a routine's `{{google}}`: nothing to say on this host yet.
    pub fn google(&self, _profile: &str) -> Option<String> {
        None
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
