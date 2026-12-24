//! A host as a systemd service of its user (`HostService` of apps/web/src/components/settings/server/RemoteServer.tsx).

use rune::{El, row, spacer};
use serde_json::Value;

use super::server::{self, Service};
use super::{Dialog, act, busy, going, open, part, refused, shut, warning};
use crate::state::State;
use crate::ui::{self, Kind, Look};

fn key(host: &str) -> String {
    format!("service/{host}")
}

fn install(s: &mut State, host: &str) {
    let of = host.to_owned();
    act(s, key(host), host, "admin.installService", Value::Null, move |s, answer, _| {
        if answer.is_some() {
            server::watch(s, &of);
            shut(s, &Dialog::Service(of));
        }
    });
}

fn how(svc: &Service) -> String {
    if svc.running {
        let when = match (svc.enabled, svc.linger) {
            (true, true) => ", started at boot.".to_owned(),
            (true, false) => format!(", started when {} logs in.", svc.user),
            (false, _) => ", which isn't enabled.".into(),
        };
        format!("Runs as the user service {}{when}", svc.unit)
    } else if let Some(other) = &svc.other {
        format!("Runs as the systemd service {other}, which keeps it running.")
    } else if svc.installed {
        format!("{} is installed, but this server was started some other way. Restart it under the service to have systemd keep it running.", svc.unit)
    } else {
        "Run this host as a user systemd service, so it starts at boot and comes back if it stops. A hub that links it over SSH needs it running.".into()
    }
}

pub fn section(s: &State, host: &str) -> Option<El> {
    let st = server::status(s, host, 30).is()?.clone();
    let svc = st.service.as_ref()?;
    let watched = server::is_watched(s, host);
    let of = host.to_owned();
    let look = Look { disabled: watched, ..Look::default() };
    let title = if svc.installed { "Restart under the service" } else { "Install service" };
    let button = (!svc.running && svc.other.is_none())
        .then(|| ui::button("service/install", title, Kind::Secondary, look).on_press(move |s: &mut State| open(s, Dialog::Service(of.clone()))));
    let mut body = vec![ui::prose(how(svc))];
    if svc.running && !svc.linger {
        let user = &svc.user;
        body.push(warning(format!("Lingering is off for {user}: sudo loginctl enable-linger {user} on that machine starts it at boot.")));
    }
    if watched {
        body.push(going("The server restarts…"));
    }
    Some(part("Service", "", button.into_iter().collect(), body))
}

pub fn view(s: &State, host: &str) -> El {
    let status = server::status(s, host, 30);
    let svc = status.is().and_then(|st| st.service.clone()).unwrap_or_default();
    let title = if svc.installed { format!("Restart under {}", svc.unit) } else { "Install service".into() };
    let mut body = vec![
        ui::prose(format!(
            "This writes {} to run this server with the flags and settings it has now, enables it, turns lingering on for {} (so it starts at boot), and restarts the host under it.",
            svc.path, svc.user
        )),
        ui::prose("Agents keep running through the restart, and stopping or restarting the service later leaves them running too."),
    ];
    body.extend(refused(s, &key(host)));
    let of = host.to_owned();
    let look = Look { busy: busy(s, &key(host)), ..Look::default() };
    let go = if svc.installed { "Restart under it" } else { "Install & restart" };
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("service/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("service/go", go, Kind::Primary, look).on_press(move |s: &mut State| install(s, &of)));
    ui::dialog("service", &title, 480.0, body, foot, State::close_over)
}
