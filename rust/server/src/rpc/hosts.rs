//! Other hosts and devices: those this one is linked to, what they ask of it, and the settings kept alike.

use serde_json::Value;

use super::session::{Kind, Session};
use super::{Answer, Headers, arg, one};
use crate::app::App;
use crate::contract::types::{HubHostsSshKeyAnswer, LinkTicketPayload, SettingsSyncMergeAnswer, SettingsSyncMergePayload};
use crate::error::{Res, defect, invalid};
use crate::hosts::{connections, copy_config, devices, discovery, links, relay, ssh, sync, uplink};

pub fn is_here(name: &str) -> bool {
    ["hub.devices.", "hub.hosts.", "link.", "settingsSync.", "tools."].iter().any(|of| name.starts_with(of))
}

pub async fn call(app: &App, session: &Session, headers: &Headers, name: &str, payload: Value) -> Res<Answer> {
    let nothing = || one(&Value::Null);
    let word = |name: &str| payload[name].as_str().unwrap_or_default().to_owned();
    match name {
        "hub.devices.list" => one(&devices::list(app, session.device_id.clone())?),
        "hub.devices.startPairing" => one(&devices::start_pairing(app)),
        "hub.devices.stopPairing" => {
            devices::stop_pairing(app);
            nothing()
        }
        "hub.devices.revoke" => one(&devices::revoke(app, &word("id"))?),
        "hub.devices.unpair" => {
            let own = session.device_id.as_ref().filter(|_| session.kind == Kind::Device && session.via_link.is_none());
            let id = own.ok_or_else(|| invalid("session", "only a device paired with this board unpairs itself"))?;
            one(&devices::revoke(app, id)?)
        }

        "hub.hosts.list" => one(&links::list(app)?),
        "hub.hosts.watch" => Ok(links::watch(app)),
        "hub.hosts.add" => one(&links::add(app, &word("url"), &word("token")).await?),
        "hub.hosts.addSsh" => one(&links::add_ssh(app, &arg(payload)?).await?),
        "hub.hosts.sshKey" => one(&HubHostsSshKeyAnswer { public_key: ssh::public_key(app).await? }),
        "hub.hosts.join" => one(&links::join(app, &word("url"))),
        "hub.hosts.discover" => one(&discovery::discover(app).await?),
        "hub.hosts.update" => {
            links::update(app, &arg(payload)?)?;
            nothing()
        }
        "hub.hosts.remove" => {
            links::remove(app, &word("id"))?;
            nothing()
        }
        "hub.hosts.copyConfig" => one(&copy_config::copy(app, &arg(payload)?).await?),
        "hub.hosts.pushUpdate" => one(&links::push_update(app, &word("id")).await?),
        "hub.hosts.openRelay" => one(&relay::open(app, session, &arg(payload)?)?),

        "link.hello" => one(&links::greet(app, &arg(payload)?)?),
        "link.attach" => connections::attach(app, arg(payload)?, session, headers.connection),
        "link.ticket" => {
            let p: LinkTicketPayload = arg(payload)?;
            one(&relay::for_dial_in(app, headers.connection, &p.path, &p.session)?)
        }
        "link.upcalls" => uplink::offer(app, arg(payload)?, session),
        "link.upcallResult" => {
            uplink::answered(app, session, arg(payload)?);
            nothing()
        }
        "tools.call" => one(&uplink::call(app, session, headers.connection, arg(payload)?).await?),

        "settingsSync.get" => one(&sync::status(app).await?),
        "settingsSync.merge" => {
            let p: SettingsSyncMergePayload = arg(payload)?;
            let merged = i64::try_from(sync::merge(app, p.entries).await?).unwrap_or(i64::MAX);
            one(&SettingsSyncMergeAnswer { merged })
        }
        "settingsSync.resolve" => one(&sync::resolve(app, &word("name"), payload.get("value")).await?),

        _ => Err(defect(format!("Unknown request tag: {name}"))),
    }
}
