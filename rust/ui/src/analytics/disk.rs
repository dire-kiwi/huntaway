//! The Disk tab (settings/DiskUsage.tsx, settings/disk.ts): what the profile's projects take up on each host.
//!
//! The page makes a [`DiskUsage`] for the profile shown (`DiskUsage::new(app, profile, cx)`: `profile` by name, none
//! for every profile's) and a new one when the profile changes; it draws everything under the page's header (the Disk
//! tab has no filter row: it fills the rest of the page and scrolls itself) and does its own `analytics.diskUsage`
//! reads through `app.read(cx).client`.

use gpui::{Context, Entity, IntoElement, ParentElement, Render, Window, div};

use crate::app::AppState;

pub struct DiskUsage {
    pub app: Entity<AppState>,
    pub profile: Option<String>,
}

impl DiskUsage {
    pub fn new(app: Entity<AppState>, profile: Option<String>, _cx: &mut Context<Self>) -> Self {
        Self { app, profile }
    }
}

impl Render for DiskUsage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Disk")
    }
}
