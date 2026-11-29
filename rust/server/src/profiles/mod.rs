//! Profiles and agent configs (apps/server/src/profiles; docs/plan/06-server.md, Profiles): [`Profiles`], one person's
//! board on this host (`Profiles.ts`), the [`checks`] of their fields, and [`configs`], the agent CLIs and config
//! folders their threads use (`AgentConfigs.ts`). Their reads are the board's (`crate::board`); the writes are here,
//! with the same SQL effects and events as the TS server's. They move to `huntaway-board::profiles` with the board's
//! crate.
//!
//! Asana (`Asana.ts`) is `huntaway_board::asana`: a token is checked with it before it is kept
//! ([`Profiles::update_checked`]) and a profile's search is [`Profiles::asana_tasks`]. Usage is `huntaway_board::usage`
//! and config archives `huntaway_board::archives`.
//! `Profiles.folders`, which makes and removes the scratch folders of profiles settings sync made or removed in a
//! transaction, comes with settings sync: here a profile's folder is made when it is and removed when it is deleted.

pub mod checks;
pub mod configs;

use std::path::Path;

use huntaway_board::asana::{self, Asana, asana_label};
use huntaway_platform::DataDir;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::domain::{NewProfile, Profile, ProfilePatch, Reviewer};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::asana::AsanaTask;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::{agent_config, profile};
use serde_json::Value;

use crate::board::{self, Fail};
use crate::rpc::Server;
use checks::{
    ReviewerCheck, blank, check_agent_access, check_clone_dir, check_config_ids,
    check_github_account, check_profile_name, check_thread_config, check_tint, given, invalid,
    path_starts_with, refuse_while_running, reviewers_value,
};

/// What the profiles' and configs' writes work over: the database, the home folder `~` stands for, the data folder
/// and this host's id.
pub struct Profiles<'a> {
    pub db: &'a Db,
    pub home: &'a Path,
    pub data: DataDir,
    pub host_id: &'a str,
}

impl<'a> Profiles<'a> {
    pub fn of(server: &'a Server) -> Profiles<'a> {
        Profiles {
            db: &server.db,
            home: &server.config.home,
            data: DataDir::at(&server.config.data_dir),
            host_id: &server.identity.host_id,
        }
    }

    fn home_text(&self) -> String {
        self.home.to_string_lossy().into_owned()
    }

    /// `profiles_changed`, with every profile and config as they are now (`AgentConfigs.emitChanged`), inside the
    /// transaction.
    pub fn emit_changed(&self, tx: &mut Tx<'_>) -> Result<(), Fail> {
        let profiles = board::profiles(tx)?;
        let configs = board::wire_configs(&agent_config::list(tx)?, Some(self.home))?;
        tx.emit(
            "profiles_changed",
            [
                ("profiles".to_owned(), encode(&profiles)?),
                ("configs".to_owned(), encode(&configs)?),
            ],
        );
        Ok(())
    }

    /// The linked host its assistant runs on (a `links` row), or this host (None).
    fn check_assistant_host(&self, v: Option<&str>) -> Result<Option<String>, Fail> {
        let Some(id) = blank(v) else {
            return Ok(None);
        };
        if id == self.host_id {
            return Ok(None);
        }
        if self.db.read(|c| crate::settings::link_exists(c, &id))? {
            Ok(Some(id))
        } else {
            Err(invalid(
                "assistant_host",
                "assistant_host must be a linked host",
            ))
        }
    }

    /// Its folder for scratch tasks, made when it is (the old `profile_scratch_dir`). Best effort.
    fn make_scratch(&self, id: &str) {
        let _ = std::fs::create_dir_all(self.data.profile_dir(id).join("scratch"));
    }

    /// `profiles.create` (`Profiles.create`). Emits `profiles_changed`.
    pub fn create(&self, input: &NewProfile) -> Result<Profile, Fail> {
        let github_account = check_github_account(given(&input.github_account))?;
        let clone_dir = check_clone_dir(given(&input.clone_dir), &self.home_text())?;
        let tint = check_tint(given(&input.tint))?;
        let assistant_host = self.check_assistant_host(given(&input.assistant_host))?;
        let id = uuid::Uuid::new_v4().to_string();
        let made = self.db.tx(|tx| {
            let names = names(tx)?;
            let name = check_profile_name(&input.name, None, &names)?;
            let known = config_ids(tx)?;
            let ids = check_config_ids(input.claude_config_ids.as_deref().unwrap_or(&[]), &known)?;
            let list = |summarizers| ReviewerCheck {
                saved: &[],
                configs: &known,
                summarizers,
            };
            let mut row = ProfileRow::new(&id, &name, now_timestamp());
            row.claude_config_ids = ids.clone();
            row.default_model = blank(given(&input.default_model));
            row.default_output_style = blank(given(&input.default_output_style));
            row.agent_access =
                check_agent_access(&name, input.agent_access.as_deref().unwrap_or(&[]));
            row.github_account = github_account.clone();
            row.clone_dir = clone_dir.clone();
            row.asana_enabled = input.asana_enabled.unwrap_or(true);
            row.limit_wait = input.limit_wait.unwrap_or(false);
            row.limit_switch = input.limit_switch.unwrap_or(false);
            row.reviewers = to_store(reviewers_value(
                input.reviewers.as_ref().and_then(|r| r.as_deref()),
                &list(false),
                true,
            )?)?;
            row.summarizers = to_store(reviewers_value(
                input.summarizers.as_ref().and_then(|r| r.as_deref()),
                &list(true),
                true,
            )?)?;
            row.merge_approval = input.merge_approval.unwrap_or(false);
            row.require_pr_approval = input.require_pr_approval.unwrap_or(false);
            row.assistant_host = assistant_host.clone();
            row.assistant_config_id = check_thread_config(
                "assistant_config_id",
                given(&input.assistant_config_id),
                &ids,
            )?;
            row.threads_config_id =
                check_thread_config("threads_config_id", given(&input.threads_config_id), &ids)?;
            row.tint = tint.clone();
            profile::insert(tx, &row)?;
            self.emit_changed(tx)?;
            wire(tx, &id)
        })?;
        self.make_scratch(&id);
        Ok(made)
    }

    /// `profiles.update` (`Profiles.update`): each field given is set. Emits `profiles_changed`. A token is checked
    /// with Asana first, which names who it's for (`Invalid` `asana_token` with Asana's words when it's turned down);
    /// null or blank disconnects.
    pub async fn update_checked(
        &self,
        asana: &Asana,
        id: &str,
        patch: &ProfilePatch,
    ) -> Result<Profile, Fail> {
        let user = asana_user_of(asana, patch).await?;
        self.apply(id, patch, user)
    }

    /// `profiles.update` with no Asana token to check: one given is refused (`Unavailable`), as only
    /// [`Profiles::update_checked`] reaches Asana.
    pub fn update(&self, id: &str, patch: &ProfilePatch) -> Result<Profile, Fail> {
        if let Some(Some(_)) = patch.asana_token.as_ref().map(|t| blank(t.as_deref())) {
            return Err(Fail::Error(RpcError::Unavailable {
                what: "asana".into(),
                reason: "a token is checked with Asana (Profiles::update_checked)".into(),
            }));
        }
        self.apply(id, patch, None)
    }

    /// The update, `asana_user` being who a given token is for (checked already).
    fn apply(
        &self,
        id: &str,
        patch: &ProfilePatch,
        asana_user: Option<String>,
    ) -> Result<Profile, Fail> {
        let asana_token = patch.asana_token.as_ref().map(|t| blank(t.as_deref()));
        let assistant_host = match &patch.assistant_host {
            Some(v) => Some(self.check_assistant_host(v.as_deref())?),
            None => None,
        };
        let github_account = match &patch.github_account {
            Some(v) => Some(check_github_account(v.as_deref())?),
            None => None,
        };
        let clone_dir = match &patch.clone_dir {
            Some(v) => Some(check_clone_dir(v.as_deref(), &self.home_text())?),
            None => None,
        };
        let tint = match &patch.tint {
            Some(v) => Some(check_tint(v.as_deref())?),
            None => None,
        };
        self.db.tx(|tx| {
            let mut row = profile::get(tx, id)?.ok_or_else(|| not_found(id))?;
            let current = wire(tx, id)?;
            let known = config_ids(tx)?;
            // Its name unchanged passes even if another profile has it in another case (allowed before HA-37), as
            // the profile form sends it with every save.
            let name = match &patch.name {
                None => None,
                Some(n) if n.trim() == current.name => Some(current.name.clone()),
                Some(n) => Some(check_profile_name(n, Some(id), &names(tx)?)?),
            };
            // A config deleted since it was saved may still be named, as the forms send them unchanged with every
            // save.
            let saved: Vec<Reviewer> = current
                .reviewers
                .iter()
                .chain(&current.summarizers)
                .cloned()
                .collect();
            let list = |summarizers| ReviewerCheck {
                saved: &saved,
                configs: &known,
                summarizers,
            };
            let ids = match &patch.claude_config_ids {
                Some(ids) => Some(check_config_ids(ids, &known)?),
                None => None,
            };
            let has = ids
                .clone()
                .unwrap_or_else(|| current.claude_config_ids.clone());
            if let Some(n) = &name {
                row.name = n.clone();
            }
            if let Some(v) = &patch.default_model {
                row.default_model = blank(v.as_deref());
            }
            if let Some(v) = &patch.default_output_style {
                row.default_output_style = blank(v.as_deref());
            }
            if let Some(access) = &patch.agent_access {
                row.agent_access =
                    check_agent_access(name.as_deref().unwrap_or(&current.name), access);
            }
            if let Some(v) = github_account.clone() {
                row.github_account = v;
            }
            if let Some(v) = clone_dir.clone() {
                row.clone_dir = v;
            }
            if let Some(token) = &asana_token {
                row.asana_user = token.as_ref().and(asana_user.clone());
                row.asana_token = token.clone();
            }
            set(&mut row.asana_enabled, patch.asana_enabled);
            set(&mut row.limit_wait, patch.limit_wait);
            set(&mut row.limit_switch, patch.limit_switch);
            set(&mut row.merge_approval, patch.merge_approval);
            set(&mut row.require_pr_approval, patch.require_pr_approval);
            set(&mut row.telemetry, patch.telemetry);
            set(&mut row.telemetry_titles, patch.telemetry_titles);
            if let Some(r) = &patch.reviewers {
                row.reviewers = to_store(reviewers_value(r.as_deref(), &list(false), true)?)?;
            }
            if let Some(s) = &patch.summarizers {
                row.summarizers = to_store(reviewers_value(s.as_deref(), &list(true), true)?)?;
            }
            if let Some(ids) = ids {
                row.claude_config_ids = ids;
            }
            if let Some(v) = assistant_host.clone() {
                row.assistant_host = v;
            }
            // The configs its assistant and threads start with are among those it has: one it no longer has goes
            // back to the default.
            let thread_config =
                |field: &str, patched: &Option<Option<String>>, current: &Option<String>| {
                    match patched {
                        Some(v) => check_thread_config(field, v.as_deref(), &has).map(Some),
                        None => Ok(match current {
                            Some(c) if !has.contains(c) => Some(None),
                            _ => None,
                        }),
                    }
                };
            if let Some(v) = thread_config(
                "assistant_config_id",
                &patch.assistant_config_id,
                &current.assistant_config_id,
            )? {
                row.assistant_config_id = v;
            }
            if let Some(v) = thread_config(
                "threads_config_id",
                &patch.threads_config_id,
                &current.threads_config_id,
            )? {
                row.threads_config_id = v;
            }
            if let Some(v) = tint.clone() {
                row.tint = v;
            }
            profile::save(tx, &row, name.is_some())?;
            if name.as_ref().is_some_and(|n| *n != current.name) {
                profile::renamed(tx, id, &current.name)?;
            }
            self.emit_changed(tx)?;
            wire(tx, id)
        })
    }

    /// `profiles.asanaTasks` (`Profiles.asanaTasks`): the Asana tasks the profile's token finds for `q` (a search, or
    /// a task's URL: none for one the token can't see). `Unavailable` (`asana`) while Asana is off for it or it isn't
    /// connected; `External` (`Asana`) for Asana's failures.
    pub async fn asana_tasks(
        &self,
        asana: &Asana,
        id: &str,
        q: &str,
    ) -> Result<Vec<AsanaTask>, Fail> {
        let row = self
            .db
            .read(|c| profile::get(c, id))?
            .ok_or_else(|| not_found(id))?;
        let off = |reason: String| {
            Fail::Error(RpcError::Unavailable {
                what: "asana".into(),
                reason,
            })
        };
        if !row.asana_enabled {
            return Err(off(format!(
                "Asana is turned off for the {} profile (Settings → Profiles)",
                row.name
            )));
        }
        let Some(token) = row.asana_token else {
            return Err(off(format!(
                "the {} profile isn't connected to Asana",
                row.name
            )));
        };
        match asana.search(&token, q).await {
            Ok(found) => Ok(found),
            // A task's URL that the token can't see finds nothing.
            Err(e) if e.kind == asana::Kind::NotFound && asana::task_gid(q.trim()).is_some() => {
                Ok(vec![])
            }
            Err(e) => Err(Fail::Error(RpcError::External {
                service: "Asana".into(),
                reason: e.message,
            })),
        }
    }

    /// `profiles.delete` (`Worktrees.deleteProfile`, then `Profiles.delete`): the profile with its projects, its tasks
    /// and their threads, then its and its projects' folders in the data folder (unless something still in use is
    /// inside). Refused while one of its agents runs. Emits `project_deleted` for each project, `task_deleted` for
    /// each task in no project, then `profiles_changed`.
    ///
    /// The TS server first removes its projects' tasks' worktrees and start refs from their repositories, with git;
    /// this server doesn't run git for them yet, so a profile with any is `Unavailable` here, rather than leaving them
    /// in the repositories.
    pub fn delete(&self, id: &str) -> Result<(), Fail> {
        let running = |n: i64| {
            format!(
                "{n} of the profile's agents {} running; stop them first",
                if n == 1 { "is" } else { "are" }
            )
        };
        refuse_while_running(self.db.read(|c| profile::running(c, id))?, running)?;
        if self.db.read(|c| profile::worktrees(c, id))? > 0 {
            return Err(Fail::Error(RpcError::Unavailable {
                what: "profiles.delete on the Rust host".into(),
                reason: "removing its tasks' worktrees isn't ported to the Rust host yet".into(),
            }));
        }
        let deleted = self.db.tx(|tx| {
            if profile::get(tx, id)?.is_none() {
                return Err(not_found(id));
            }
            refuse_while_running(profile::running(tx, id)?, running)?;
            let gone = profile::delete(tx, id)?;
            for project in &gone.projects {
                tx.emit(
                    "project_deleted",
                    [("id".to_owned(), Value::from(project.as_str()))],
                );
            }
            for task in &gone.tasks {
                tx.emit(
                    "task_deleted",
                    [
                        ("id".to_owned(), Value::from(task.as_str())),
                        ("project_id".to_owned(), Value::Null),
                    ],
                );
            }
            self.emit_changed(tx)?;
            Ok(gone)
        })?;
        let used = self.db.read(profile::used_paths)?;
        for project in &deleted.projects {
            remove_unused_dir(&self.data.project_dir(project), &used, "project");
        }
        remove_unused_dir(&self.data.profile_dir(id), &used, "profile");
        Ok(())
    }
}

/// Who a patch's Asana token is for ("Name (email)"), checked with Asana; None when it gives none or a blank one.
async fn asana_user_of(asana: &Asana, patch: &ProfilePatch) -> Result<Option<String>, Fail> {
    let Some(Some(token)) = patch.asana_token.as_ref().map(|t| blank(t.as_deref())) else {
        return Ok(None);
    };
    match asana.me(&token).await {
        Ok(user) => Ok(Some(asana_label(&user))),
        Err(e) => Err(invalid("asana_token", e.message)),
    }
}

/// `NotFound("profile", id)` (the RPC's for `ProfileNotFound`).
pub fn not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("profile", id))
}

fn set(field: &mut bool, value: Option<bool>) {
    if let Some(v) = value {
        *field = v;
    }
}

/// Every profile's (id, name).
fn names(c: &rusqlite::Connection) -> Result<Vec<(String, String)>, Fail> {
    Ok(profile::list(c)?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect())
}

/// The ids of every agent config.
fn config_ids(c: &rusqlite::Connection) -> Result<Vec<String>, Fail> {
    Ok(agent_config::list(c)?.into_iter().map(|c| c.id).collect())
}

/// The profile as the wire has it.
pub fn wire(c: &rusqlite::Connection, id: &str) -> Result<Profile, Fail> {
    board::profiles(c)?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| not_found(id))
}

/// Reviewers as the column keeps them.
fn to_store(
    list: Option<Vec<Reviewer>>,
) -> Result<Option<Vec<huntaway_store::rows::json::Reviewer>>, Fail> {
    list.map(|l| {
        serde_json::to_value(l)
            .and_then(serde_json::from_value)
            .map_err(|e| Fail::Defect(format!("reviewers don't encode: {e}")))
    })
    .transpose()
}

/// Removes a deleted project's or profile's folder in the data folder (`removeUnusedDir`, the old
/// `remove_unused_dir`), unless something still on this host lies inside it: a repository, a worktree, or a folder a
/// project or task points at (`used`). Through a symbolic link a used path that does not exist yet can only match the
/// folder as it is named, so both the folder's real path and its name are compared. What can't be removed is logged
/// and left.
pub fn remove_unused_dir(dir: &Path, used: &[String], what: &str) {
    if !dir.is_dir() {
        return;
    }
    let canonical = |p: &Path| {
        std::fs::canonicalize(p)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_else(|_| p.to_string_lossy().into_owned())
    };
    let name = dir.to_string_lossy().into_owned();
    let roots = [canonical(dir), name.clone()];
    for p in used {
        if !p.starts_with('/') {
            continue;
        }
        let real = canonical(Path::new(p));
        if roots
            .iter()
            .any(|root| path_starts_with(&real, root) || path_starts_with(p, root))
        {
            tracing::warn!(
                module = "profiles",
                "keeping {name} after deleting its {what}: {p} is in it"
            );
            return;
        }
    }
    if let Err(e) = std::fs::remove_dir_all(dir) {
        tracing::warn!(
            module = "profiles",
            "removing {name} after deleting its {what}: {e}"
        );
    }
}

/// A value of a wire type as JSON.
pub fn encode(value: &impl serde::Serialize) -> Result<Value, Fail> {
    serde_json::to_value(value).map_err(|e| Fail::Defect(format!("doesn't encode: {e}")))
}

#[cfg(test)]
mod tests;
