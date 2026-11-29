//! The sidebar's usage panel (settings/Usage.tsx): what's left of the plans of the configs a profile uses that are set
//! to show it. `UsagePanel::new(app, profile, cx)`: `profile` is the sidebar's profile (by name), none for every
//! profile's. The sidebar mounts it (rust/ui/src/sidebar.rs).

use gpui::{Context, Entity, IntoElement, Render, Window, div};

use crate::app::AppState;

pub struct UsagePanel {
    pub app: Entity<AppState>,
    pub profile: Option<String>,
}

impl UsagePanel {
    pub fn new(app: Entity<AppState>, profile: Option<String>, _cx: &mut Context<Self>) -> Self {
        Self { app, profile }
    }
}

impl Render for UsagePanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
