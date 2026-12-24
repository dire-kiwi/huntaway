//! The host's own calls: what its profiles did, dictation, and the server itself.

use serde_json::Value;

use super::session::Session;
use super::{Answer, arg, one};
use crate::app::App;
use crate::error::{Res, defect};
use crate::{analytics, plugins, speech};

pub async fn call(app: &App, session: &Session, name: &str, payload: Value) -> Res<Answer> {
    let word = |name: &str| payload[name].as_str().unwrap_or_default().to_owned();
    match name {
        "analytics.report" => one(&analytics::report(app, &arg(payload)?)?),
        "analytics.contextStats" => one(&analytics::context(app, &arg(payload)?)?),
        "analytics.tokenStats" => one(&analytics::tokens(app, &arg(payload)?)?),
        "analytics.diskUsage" => one(&analytics::disk::report(app, &word("profile_id")).await?),

        "speech.status" => one(&speech::status(app)?),
        "speech.download" => one(&speech::download(app, &word("model"))?),
        "speech.cancel" => one(&speech::cancel(app).await?),
        "speech.remove" => one(&speech::remove(app, &word("model"))?),
        "speech.select" => one(&speech::select(app, &word("model"))?),
        "speech.transcribe" => one(&speech::transcribe(app, &word("audio")).await?),

        "plugins.list" => one(&plugins::list(app).await),
        "plugins.page" => one(&plugins::page(app, &arg(payload)?, session).await?),
        "plugins.call" => one(&plugins::call(app, arg(payload)?, session).await?),

        _ => Err(defect(format!("Unknown request tag: {name}"))),
    }
}
