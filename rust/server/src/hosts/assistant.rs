//! A profile's assistant that runs on another host: it is asked for there, in the profile of the same name.

use std::sync::Arc;

use serde_json::json;

use super::connections::{self, Live};
use super::{peer, repo};
use crate::app::App;
use crate::assistant::{self, Owner};
use crate::contract::types::{AssistantTask, ConflictReason, PROTOCOL, Profile};
use crate::error::{Error, Res, conflict, unavailable};
use crate::profiles;
use crate::rpc::{Answer, one};

struct There {
    live: Arc<Live>,
    /// The profile's id there.
    profile: String,
    whose: String,
}
fn unreachable(whose: &str, e: &Error) -> Error {
    unavailable("assistant host", format!("{whose}, which couldn't be reached ({})", peer::tag(e)))
}

async fn elsewhere(app: &App, owner: &Owner, local: bool) -> Res<Option<There>> {
    if local || owner.project.is_some() {
        return Ok(None);
    }
    let profile = app.read(|t| profiles::need(t, &owner.profile))?;
    let Some(host) = assistant::elsewhere(app, &profile) else { return Ok(None) };
    let name = app.read(|t| repo::get(t, &host))?.map_or_else(|| host.clone(), |l| l.name);
    let whose = format!("{}'s assistant runs on {name}", profile.name);
    let live = connections::live(app, &host).map_err(|_| unavailable("assistant host", format!("{whose}, which is offline")))?;
    if live.hello.protocol != PROTOCOL {
        return Err(unavailable("assistant host", format!("{whose}, which needs an update")));
    }
    let there: Vec<Profile> = live.call(app, "profiles.list", ()).await.map_err(|e| unreachable(&whose, &e))?;
    match there.into_iter().find(|p| p.name == profile.name) {
        Some(there) => Ok(Some(There { live, profile: there.id, whose })),
        None => Err(conflict(ConflictReason::NoProfile, format!("{name} has no profile named {}, for its assistant; add one there", profile.name))),
    }
}
impl There {
    async fn ask(&self, app: &App, name: &str, payload: serde_json::Value) -> Res<Answer> {
        let asked = self.live.call::<AssistantTask>(app, name, payload).await;
        one(&asked.map_err(|e| match peer::tag(&e).as_str() {
            "RpcClientError" | "Unauthorized" | "Forbidden" | "HostOffline" | "Defect" => unreachable(&self.whose, &e),
            _ => e,
        })?)
    }
}

pub async fn get(app: &App, owner: &Owner, local: bool) -> Res<Answer> {
    if let Some(there) = elsewhere(app, owner, local).await? {
        return there.ask(app, "assistant.get", json!({"profile_id": there.profile, "here": true})).await;
    }
    one(&assistant::wire(app, &assistant::get(app, owner, true).await?)?)
}
pub async fn send(app: &App, owner: &Owner, text: &str, local: bool) -> Res<Answer> {
    if let Some(there) = elsewhere(app, owner, local).await? {
        return there.ask(app, "assistant.send", json!({"profile_id": there.profile, "text": text, "here": true})).await;
    }
    one(&assistant::wire(app, &assistant::send(app, owner, text, true).await?)?)
}
