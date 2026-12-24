//! What each method does. One that isn't here yet is answered as a method this host doesn't know, which the clients say.

use serde_json::{Value, json};

use super::{Answer, Headers, Session, arg, one};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, not_found, unavailable};
use crate::git::{relocation, worktrees};
use crate::hosts::devices;
use crate::platform::config::Config;
use crate::profiles::{self, archives, configs};
use crate::prompts::project_defaults::{DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START};
use crate::settings::{about, folders, host};
use crate::tasks::{pens, refs};
use crate::{agents, asana, board, projects, push, tasks, threads};

fn local(config: &Config, host: &str) -> bool {
    let name = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(name, _)| name);
    let four = |s: &str| s.starts_with("127.") && s.split('.').count() == 4 && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    !config.is_loopback() || name.eq_ignore_ascii_case("localhost") || name == "[::1]" || four(name)
}

#[allow(clippy::too_many_lines, clippy::wildcard_imports)] // A table of the methods, each with its own payload.
pub async fn call(app: &App, session: &Session, headers: &Headers, name: &str, payload: Value) -> Res<Answer> {
    let nothing = || one(&Value::Null);
    // The payload was checked against the contract, so what must be there is.
    let word = |key: &str| payload[key].as_str().unwrap_or_default().to_owned();
    let id = word("id");
    match name {
        "public.health" => one(&app.about.health),
        "public.openToken" => {
            if app.config.open_token && local(&app.config, headers.get("host").unwrap_or_default()) {
                one(&json!({"token": app.identity.token}))
            } else {
                Err(not_found("route", "public.openToken"))
            }
        }
        "public.pair" => {
            let p: PublicPairPayload = arg(payload)?;
            one(&devices::pair(app, &p.pin, &p.name)?)
        }
        "board.watch" => Ok(board::watch(app, arg(payload)?)),

        "host.info" => one(&app.read(|t| about::info(app, t))?),
        "host.settings" => one(&app.read(|t| host::get(t))?),
        "host.updateSettings" => {
            let p: HostUpdateSettingsPayload = arg(payload)?;
            one(&host::update(app, &p.patch)?)
        }
        "host.defaultPrompts" => one(&json!({"start_prompt": DEFAULT_START, "review_prompt": DEFAULT_REVIEW, "merge_prompt": DEFAULT_MERGE})),
        "host.listDirs" => one(&folders::list(&app.config.home, payload["path"].as_str())?),
        "devices.list" => one(&devices::list(app, session.device_id.clone())?),
        "devices.startPairing" => one(&devices::start_pairing(app)),
        "devices.stopPairing" => {
            devices::stop_pairing(app);
            nothing()
        }
        "devices.revoke" => one(&devices::revoke(app, &id)?),

        "profiles.list" => one(&app.read(|t| profiles::all(t))?),
        "profiles.create" => {
            let p: ProfilesCreatePayload = arg(payload)?;
            one(&profiles::create(app, &p.profile)?)
        }
        "profiles.update" => {
            let p: ProfilesUpdatePayload = arg(payload)?;
            one(&profiles::update(app, &p.id, &p.patch).await?)
        }
        "profiles.delete" => {
            worktrees::delete_profile(app, &id).await?;
            nothing()
        }
        "profiles.asanaTasks" => {
            let p: ProfilesAsanaTasksPayload = arg(payload)?;
            one(&asana::search(app, &p.profile_id, &p.q).await?)
        }
        "configs.list" => one(&configs::list(app)?),
        "configs.create" => {
            let p: ConfigsCreatePayload = arg(payload)?;
            one(&configs::create(app, &p.config)?)
        }
        "configs.update" => {
            let p: ConfigsUpdatePayload = arg(payload)?;
            one(&configs::update(app, &p.id, &p.patch)?)
        }
        "configs.exportArchive" => one(&archives::export(app, payload["id"].as_str().unwrap_or_default()).await?),
        "configs.importArchive" => {
            let p: ConfigsImportArchivePayload = arg(payload)?;
            one(&archives::import(app, &p.id, &p.archive, p.overwrite == Some(true)).await?)
        }
        "configs.models" => {
            let config = app.read(|t| configs::get(t, &id))?.ok_or_else(|| not_found("agent config", &id))?;
            let what = if config.agent == Agent::Acp { ("ACP agent", "the agent's") } else { ("Codex", "Codex") };
            let all = agents::offered(app, &config).await;
            one(&all.map_err(|why| unavailable(what.0, format!("couldn't list {} models: {why}", what.1)))?)
        }
        "configs.delete" => {
            configs::delete(app, &id).await?;
            nothing()
        }

        "projects.list" => {
            let p: ProjectsListPayload = arg(payload)?;
            one(&projects::list(app, &p.profile_id, p.archived.unwrap_or(false))?)
        }
        "projects.get" => one(&projects::refresh_git(app, &id).await?),
        "projects.create" => {
            let p: ProjectsCreatePayload = arg(payload)?;
            one(&projects::create(app, &p.project).await?)
        }
        "projects.update" => {
            let p: ProjectsUpdatePayload = arg(payload)?;
            one(&relocation::update(app, &p.id, &p.patch).await?)
        }
        "projects.delete" => {
            worktrees::delete_project(app, &id).await?;
            nothing()
        }

        "pens.list" => one(&pens::list(app, &word("profile_id"))?),
        "pens.create" => {
            let p: PensCreatePayload = arg(payload)?;
            one(&pens::create(app, &p.pen)?)
        }
        "pens.update" => {
            let p: PensUpdatePayload = arg(payload)?;
            one(&pens::update(app, &p.id, &p.patch).await?)
        }
        "pens.delete" => {
            pens::delete(app, &id, session.actor()).await?;
            nothing()
        }
        "pens.thread" => one(&pens::root_thread(app, &word("profile_id"))?),
        "pens.penThread" => one(&pens::pen_thread(app, &id)?),

        "threads.watch" => {
            let p: ThreadsWatchPayload = arg(payload)?;
            Ok(threads::watch(app, p.task_id, p.limit, p.since))
        }
        "threads.page" => {
            let p: ThreadsPagePayload = arg(payload)?;
            one(&threads::page(app, &p.task_id, p.before, p.limit)?)
        }

        "tasks.list" => {
            let p: TasksListPayload = arg(payload)?;
            one(&tasks::list(app, &p.filter)?)
        }
        "tasks.get" => one(&app.read(|t| refs::resolve(t, &id))?),
        "tasks.update" => {
            let p: TasksUpdatePayload = arg(payload)?;
            if let Some(status) = p.patch.status {
                push::note_move(app, &p.id, status);
            }
            one(&tasks::update(app, &p.id, &p.patch, &session.actor()).await?)
        }
        _ => Box::pin(super::threads::call(app, session, name, payload)).await,
    }
}
