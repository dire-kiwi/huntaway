//! The host's own calls: what its profiles did, dictation, and the server itself.

use serde_json::Value;

use super::session::Session;
use super::{Answer, arg, one};
use crate::app::App;
use crate::contract::types::BrowserRole;
use crate::error::{Res, defect};
use crate::spaces::{sign_ins, teleport};
use crate::{analytics, browser, desktop, plugins, spaces, speech, telemetry, update};

pub async fn call(app: &App, session: &Session, name: &str, payload: Value) -> Res<Answer> {
    let nothing = || one(&Value::Null);
    let word = |name: &str| payload[name].as_str().unwrap_or_default().to_owned();
    match name {
        "analytics.report" => one(&analytics::report(app, &arg(payload)?)?),
        "analytics.contextStats" => one(&analytics::context(app, &arg(payload)?)?),
        "analytics.tokenStats" => one(&analytics::tokens(app, &arg(payload)?)?),
        "analytics.diskUsage" => one(&analytics::disk::report(app, &word("profile_id")).await?),

        "admin.status" => one(&update::status(app).await?),
        "admin.restart" => {
            update::restart(app, payload["rebuild"] == true)?;
            nothing()
        }
        "admin.update" => one(&update::update(app, &arg(payload)?).await?),
        "admin.telemetry" => one(&telemetry::status(app)?),
        "admin.updateTelemetry" => one(&telemetry::update(app, &arg(payload["patch"].clone())?)?),
        "admin.testTelemetry" => one(&telemetry::test(app, &arg(payload["patch"].clone())?).await?),
        "admin.eventLoop" => one(&app.telemetry.lag.report(app.config.lag_log_ms, payload["reset"] == true)),
        "admin.checkRelease" => {
            update::releases::check(app).await?;
            one(&update::status(app).await?)
        }
        "admin.updateRelease" => {
            update::releases::update(app, &word("version"))?;
            nothing()
        }
        "admin.rollback" => {
            update::releases::rollback(app)?;
            nothing()
        }
        "admin.installService" => {
            update::service::install_and_switch(app)?;
            nothing()
        }

        "speech.status" => one(&speech::status(app)?),
        "speech.download" => one(&speech::download(app, &word("model"))?),
        "speech.cancel" => one(&speech::cancel(app).await?),
        "speech.remove" => one(&speech::remove(app, &word("model"))?),
        "speech.select" => one(&speech::select(app, &word("model"))?),
        "speech.transcribe" => one(&speech::transcribe(app, &word("audio")).await?),

        "browser.open" => one(&browser::ticket(app, BrowserRole::View, arg(payload)?)?),
        "browser.pane" => one(&browser::ticket(app, BrowserRole::Desktop, arg(payload)?)?),
        "browser.status" => one(&browser::status(app, &word("task_id"))?),

        "desktop.status" => one(&desktop::status(app).await),
        "desktop.setEnabled" => one(&desktop::set_enabled(app, payload["enabled"] == true).await?),
        "desktop.install" => one(&desktop::install(app).await?),
        "desktop.uninstall" => one(&desktop::uninstall(app).await?),
        "desktop.stop" => one(&desktop::stop(app).await),
        "desktop.check" => one(&desktop::check(app).await?),
        "desktop.frame" => one(&desktop::frame(app, arg(payload)?).await),
        "desktop.ops" => one(&desktop::ops(app, &word("task_id"))?),

        "spaces.status" => one(&spaces::status(app).await?),
        "spaces.create" => one(&spaces::create(app, arg(payload)?).await?),
        "spaces.start" => one(&spaces::start(app, &word("id")).await?),
        "spaces.stop" => one(&spaces::stop(app, &word("id")).await?),
        "spaces.delete" => {
            spaces::remove(app, &word("id")).await?;
            nothing()
        }
        "spaces.syncAgents" => one(&spaces::sync_agents(app, &word("id")).await?),
        "spaces.setAgentTools" => one(&spaces::set_agent_tools(app, payload["enabled"] == true).await?),
        "spaces.view" => one(&spaces::view(app, &word("id"), payload["interactive"] != false).await?),
        "spaces.signIn" => one(&sign_ins::sign_in(app, &word("id"), "board", &word("sign_in_id"), None, Default::default()).await?),
        "signIns.list" => one(&app.read(|t| sign_ins::list(t, payload["profile_id"].as_str()))?),
        "signIns.create" => one(&sign_ins::create(app, &arg(payload)?)?),
        "signIns.update" => one(&sign_ins::update(app, &arg(payload)?)?),
        "signIns.delete" => {
            sign_ins::remove(app, &word("id"))?;
            nothing()
        }
        "teleport.sources" => one(&teleport::sources(app).await?),
        "teleport.sites" => one(&teleport::sites(app, &word("browser"), &word("profile")).await?),
        "teleport.bring" => one(&teleport::bring(app, arg(payload)?).await?),
        "teleport.imports" => one(&app.read(|t| teleport::imports(t, &word("id")))?),
        "teleport.remove" => {
            teleport::remove(app, &word("import_id")).await?;
            nothing()
        }

        "plugins.list" => one(&plugins::list(app).await),
        "plugins.page" => one(&plugins::page(app, &arg(payload)?, session).await?),
        "plugins.call" => one(&plugins::call(app, arg(payload)?, session).await?),

        _ => Err(defect(format!("Unknown request tag: {name}"))),
    }
}
