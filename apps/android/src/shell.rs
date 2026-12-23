//! What is around the screens: the header, the tab bar, the open screen and the sheet over them.

use rune::{Cx, El, col, text};

use crate::state::State;
use crate::{icons, theme, ui};

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let _tab = s.tab;
    col()
        .w_full()
        .h_full()
        .center()
        .gap(16.0)
        .fill(theme::bg())
        .child(ui::icon(icons::SPARKLES, 40.0, theme::accent()))
        .child(text("Huntaway").font(theme::type_::HEADER).color(theme::fg()))
        .child(ui::spinner(24.0, theme::accent()))
        .child(ui::button("go", "Connect", ui::Kind::Primary, ui::Look { icon: Some(icons::PLAY), ..Default::default() }))
        .child(ui::pill("In review", theme::status_color(huntaway_client::model::Status::InReview), ui::Mark::Dot))
}
