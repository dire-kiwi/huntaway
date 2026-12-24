//! A board that has no profile yet (apps/web/src/components/settings/Onboarding.tsx), and the strip of one that is only
//! a rehearsal (layout/RehearsalBanner.tsx).

use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::logic::sidebar::default_agent_host;
use rune::{El, Tx, col, row, text};

use crate::icons;
use crate::settings::{hosts, profiles};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

const FIRST: &str = "Create a profile to get started: a board of its own for each kind of work (work, personal). Its agents use a Claude config directory, e.g. ~/.claude-work; more, Codex and ACP agents among them, can be added under Settings → Agent configs.";
const NO_AGENTS: &str = "This board doesn't run agents itself. Connect a machine that can, for example your workstation over SSH, then create a profile on it.";

/// Whether there is nothing to show a board of.
pub fn is_new(s: &State) -> bool {
    s.board.loaded && !s.board.hosts.is_empty() && s.board.profiles.is_empty()
}

pub fn view(s: &State, width: f32) -> El {
    let host = default_agent_host(&s.board.hosts).filter(|h| can_run_agents(h)).map(|h| h.id.clone());
    let title = text("Welcome to Huntaway").role("heading").font(type_::TITLE).color(theme::fg());
    let does = host.clone().map(|host| {
        ui::button("welcome/profile", "Create a profile", Kind::Primary, Look { icon: Some(&icons::PLUS), ..Look::default() })
            .self_start()
            .on_press(move |s: &mut State, tx: &mut Tx| profiles::begin(s, &host, None, None, tx))
    });
    let card = col()
        .key("card")
        .w(if host.is_some() { 460.0 } else { 700.0_f32.min(width - 48.0) })
        .padding(24.0)
        .gap(14.0)
        .radius(16.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(title)
        .child(ui::prose(if host.is_some() { FIRST } else { NO_AGENTS }))
        .children(does)
        .children(host.is_none().then(|| hosts::panel(s)));
    let body = ui::scroller("welcome").w_full().h_full().child(col().w_full().py(48.0).items_center().child(card));
    col().w(width).h_full().fill(theme::bg()).child(body)
}

/// Says that this board is a copy which can't be changed, over every page of it.
pub fn rehearsal(s: &State) -> Option<El> {
    let host = s.board.hosts.iter().find(|h| h.local && h.read_only)?;
    let (from, then) = match &host.rehearsal {
        Some(r) => (r.from.as_str(), format!(", imported {}", s.zone.date_time(&r.imported_at))),
        None => ("an imported board", String::new()),
    };
    let said = format!("A read-only rehearsal of {from}{then}: it shows the board as it would be after the switch, and changes nothing.");
    Some(
        row()
            .key("rehearsal")
            .role("status")
            .w_full()
            .h(28.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .justify_center()
            .fill(theme::tint(theme::bg(), theme::accent(), 0.15))
            .child(ui::icon(&icons::EYE, 13.0, theme::accent()))
            .child(text(said).font(type_::SMALL).color(theme::fg()).shrink().truncate()),
    )
}
