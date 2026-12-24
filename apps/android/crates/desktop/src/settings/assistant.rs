//! What each profile's assistant reaches beyond the board (`AssistantsPanel` of apps/web/src/components/settings/panels.tsx).

use huntaway_client::logic::board::profile_names;
use huntaway_client::logic::sidebar::assistant_home;
use rune::{El, row, text};

use super::{Heading, faint, panel as page};
use crate::state::State;
use crate::theme::{self, type_};
use crate::{form, google};

fn card(s: &State, name: &str) -> Option<El> {
    let home = assistant_home(&s.board, name)?;
    let own = s.board.hosts.iter().find(|h| h.local).map_or("this board", |h| &h.name);
    let away = s.host(&home.host).filter(|h| !h.local);
    let title = row()
        .child(text(name.to_owned()).font(type_::TITLE).color(theme::fg()))
        .children(away.map(|h| text(format!(" · on {}", h.name)).font(type_::TITLE).color(theme::faint())));
    let access = away.map(|h| {
        let said = if h.uplink {
            format!("Its agents can use {own}'s projects and tasks, with the access their profile has here.")
        } else {
            format!("Its agents can't use {own}'s projects and tasks. Let them in Settings → Hosts ({}).", h.name)
        };
        faint(said).key("access")
    });
    let google = match &home.profile {
        Ok(id) => google::card(s, &google::Of { host: home.host.clone(), profile: id.clone(), asked: None }).key("google"),
        Err(_) => faint(crate::page::unavailable(s, name, &home)).key("away"),
    };
    let heads = home.profile.is_ok().then(|| form::section_title("Google").key("title"));
    let label = format!("{name}'s assistant");
    Some(form::section(&format!("assistant/{name}")).role("group").label(label).padding(16.0).child(title).children(access).children(heads).child(google))
}

pub fn panel(s: &State) -> El {
    let about = "What each profile's assistant reaches beyond the board: its Google account (Gmail, Calendar and Drive).";
    let cards = profile_names(&s.board.profiles).into_iter().filter_map(|name| card(s, name)).collect();
    page(Heading { title: "Assistant", about: about.into(), ..Heading::default() }, cards)
}
