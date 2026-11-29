//! Settings → Experiments (Experiments.tsx): a switch for each feature still being tried, all off at first. They are
//! the page's own host's settings (`host.updateSettings`'s `experiments`), so they hold in every browser.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};
use huntaway_client::board::Board;
use huntaway_protocol::domain::experiments::EXPERIMENTS;
use huntaway_widgets::controls::{Toggle, toggle_field};
use huntaway_widgets::help::Help;
use serde_json::json;

use super::SettingsPage;
use super::parts::{error_line, panel_heading};

/// G6.3 (docs/plan/rust/06-switch.md): what goes back to the React app, where there is one (the web build sets it:
/// the `huntaway_ui=react` cookie and a reload).
static OLD_UI: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Offers Experiments.tsx's "Use the new UI" switch, on here, which `back` switches off (the web build's).
pub fn offer_old_ui(back: fn()) {
    let _ = OLD_UI.set(back);
}

/// The switch's row, where there is a way back.
fn old_ui_switch() -> Option<AnyElement> {
    let back = *OLD_UI.get()?;
    let label = "Use the new UI";
    Some(
        toggle_field(
            Toggle::new("experiment-new-ui", true, label).on_change(move |on, _, _| {
                if !on {
                    back();
                }
            }),
            Help::new("experiment-help-new-ui", label).child(div().child(huntaway_a11y::text(
                "The board drawn by the new UI (GPUI, in WebAssembly), in this browser only. Switch it off for the old \
                 one (React), which is kept for one release.",
            ))),
        )
        .h_full()
        .into_any_element(),
    )
}

impl SettingsPage {
    pub(super) fn render_experiments(
        &mut self,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = board.local_host_id.clone();
        let on = board.experiments();
        let shown = self.local.experiments_saving.clone().unwrap_or(on);
        let error = self.action("experiments").error;
        let this = cx.entity().downgrade();
        div()
            .child(panel_heading(
                "Experiments",
                Some(
                    "Features that are still being tried, each off until you switch it on, for the whole board. They \
                     may change or go away."
                        .into(),
                ),
                None,
                false,
                vec![],
            ))
            .child(
                div()
                    .mt(px(20.))
                    // `space-y-4` of switches on a 19.5px line: placed where Chromium snaps them.
                    .child(super::parts::stack(0.5, 16., EXPERIMENTS.iter().map(|e| {
                        let id = e.id.as_str();
                        let checked = shown.iter().any(|s| s == id);
                        let (this, host, shown) = (this.clone(), host.clone(), shown.clone());
                        let row = toggle_field(
                            Toggle::new(SharedString::from(format!("experiment-{id}")), checked, huntaway_a11y::text(e.name))
                                .on_change(move |value, _, cx| {
                                    let Some(host) = host.clone() else { return };
                                    let mut next: Vec<String> =
                                        shown.iter().filter(|s| *s != id).cloned().collect();
                                    if value {
                                        next.push(id.to_string());
                                    }
                                    let _ = this.update(cx, |p, cx| {
                                        p.local.experiments_saving = Some(next.clone());
                                        p.mutate(
                                            "experiments",
                                            &host,
                                            "host.updateSettings",
                                            json!({"patch": {"experiments": next}}),
                                            |p, _, _| p.local.experiments_saving = None,
                                            cx,
                                        );
                                    });
                                }),
                            Help::new(SharedString::from(format!("experiment-help-{id}")), e.name)
                                .child(div().child(huntaway_a11y::text(e.description))),
                        )
                        .h_full();
                        (19.5, row.into_any_element())
                    }).chain(old_ui_switch().map(|row| (19.5, row))).collect()))
                    .children(error.map(|e| error_line(e).mt(px(16.)).text_size(px(12.5)))),
            )
            .into_any_element()
    }
}
