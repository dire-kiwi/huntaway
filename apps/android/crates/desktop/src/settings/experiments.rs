//! What is still being tried (`ExperimentsPanel` of apps/web/src/components/settings/panels.tsx).

use huntaway_client::logic::experiments::EXPERIMENTS;
use rune::{El, row};
use serde_json::json;

use super::{Heading, help, panel as page};
use crate::action::{self, Action};
use crate::state::State;
use crate::{form, ui};

#[derive(Default)]
pub struct Ui {
    action: Action,
    /// What is on once the host has said so.
    saving: Option<Vec<String>>,
}

pub fn on(s: &State) -> Vec<String> {
    let hub = s.board.local_host_id.as_deref().and_then(|id| s.host(id));
    s.settings.experiments.saving.clone().or_else(|| hub.map(|h| h.settings.experiments.clone())).unwrap_or_default()
}

fn turn(s: &mut State, id: &'static str) {
    let Some(host) = s.board.local_host_id.clone() else { return };
    let mut next = on(s);
    let had = next.len();
    next.retain(|e| e != id);
    if next.len() == had {
        next.push(id.into());
    }
    s.settings.experiments.saving = Some(next.clone());
    let payload = json!({ "patch": { "experiments": next } });
    action::run(
        s,
        &host,
        "host.updateSettings",
        payload,
        |s| &mut s.settings.experiments.action,
        |s, _, _| {
            // An older answer isn't the last word.
            if !s.settings.experiments.action.busy() {
                s.settings.experiments.saving = None;
            }
        },
    );
}

pub fn panel(s: &State) -> El {
    let on = on(s);
    let line = |e: &'static huntaway_client::logic::experiments::Experiment| {
        let switch = form::switch(format!("experiment/{}", e.id), e.name, on.iter().any(|o| o == e.id), true).on_press(move |s: &mut State| turn(s, e.id));
        row().key(e.id).items_center().gap(6.0).child(switch).child(help(e.name, e.description))
    };
    let why = s.settings.experiments.action.error.as_deref().map(|why| ui::error_text(why).key("why"));
    let about = "Features that are still being tried, each off until you switch it on, for the whole board. They may change or go away.";
    page(Heading { title: "Experiments", about: about.into(), ..Heading::default() }, EXPERIMENTS.iter().map(line).chain(why).collect())
}
