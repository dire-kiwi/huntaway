//! The Docs tab (apps/mobile/src/app/(tabs)/docs.tsx): the shown profile's documents, as the docs plugin's page has them.

use huntaway_client::logic::board::shown_profile;
use huntaway_client::model::Host;
use rune::{Cx, El, col, row};

use super::page::{self, Listed};
use crate::state::{PageRef, State};
use crate::{icons, theme, ui};

#[derive(Debug, Default)]
pub struct Ui {
    /// The host picked, when several have the shown profile.
    host: Option<String>,
}

/// The connected hosts that have the shown profile, each with its id for it.
fn homes(s: &State) -> Vec<(&Host, &str)> {
    let shown = shown_profile(&s.board.profiles, s.picked_profile.as_deref());
    let host = |id: &str| s.board.hosts.iter().find(|h| h.id == id && h.connected);
    s.board.profiles.iter().filter(|p| Some(p.name.as_str()) == shown).filter_map(|p| Some((host(&p.host_id)?, p.id.as_str()))).collect()
}

/// The host whose documents are shown and the profile's id there.
pub fn home(s: &State) -> Option<(String, String)> {
    let homes = homes(s);
    let picked = homes.iter().find(|(h, _)| Some(&h.id) == s.docs.host.as_ref());
    let (host, profile) = picked.or_else(|| homes.iter().find(|(h, _)| h.local)).or_else(|| homes.first())?;
    Some((host.id.clone(), (*profile).to_owned()))
}

/// The page the tab shows, once its host is known to have documents.
pub fn shown(s: &State) -> Option<(String, PageRef)> {
    let (host, profile) = home(s)?;
    let Listed::Plugins(plugins) = page::plugins(s, &host) else { return None };
    let runs = plugins.iter().any(|p| p.id == "docs" && p.error.is_none());
    runs.then(|| (host, PageRef { plugin: "docs".into(), path: profile, search: String::new() }))
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some((host, _)) = home(s) else {
        return if s.board.loaded {
            ui::empty("No host with this profile is connected.", None, Some(icons::DOCUMENT_TEXT_OUTLINE))
        } else {
            ui::empty("Loading the board…", None, None)
        };
    };
    let homes = homes(s);
    let hosts = (homes.len() > 1).then(|| {
        let chips = homes.iter().map(|(h, _)| {
            let id = h.id.clone();
            ui::chip(format!("docs/host/{id}"), &h.name, id == host, Some(icons::HARDWARE_CHIP_OUTLINE))
                .on_press(move |s: &mut State| s.docs.host = Some(id.clone()))
        });
        row().key("docs/hosts").w_full().gap(theme::space::SM).px(theme::space::MD).pb(theme::space::SM).scroll_x().children(chips)
    });
    col().w_full().grow(1.0).min_h(0.0).children(hosts).child(docs_of(s, &host))
}

fn docs_of(s: &State, host: &str) -> El {
    let plugins = match page::plugins(s, host) {
        Listed::Failed => return ui::empty("This host's documents can't be read.", None, Some(icons::CLOUD_OFFLINE_OUTLINE)),
        Listed::Loading => return col().w_full().items_center().pt(32.0).child(ui::spinner(24.0, theme::accent())),
        Listed::Plugins(plugins) => plugins,
    };
    match plugins.iter().find(|p| p.id == "docs").map(|p| &p.error) {
        None => ui::empty("This board has no documents.", Some("Its server was built without the docs plugin."), Some(icons::DOCUMENT_TEXT_OUTLINE)),
        Some(Some(error)) => ui::empty("Docs isn't running.", Some(error), Some(icons::ALERT_CIRCLE_OUTLINE)),
        Some(None) => match shown(s) {
            Some((host, page)) => page::frame(s, &host, &page),
            None => col(),
        },
    }
}
