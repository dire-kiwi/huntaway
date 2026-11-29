//! The Report tab (analytics/Report.tsx): tiles, active time per day (or the day's timeline), the task table, the
//! prompt log.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Window, div};

use super::Analytics;
use super::model::View;

pub(super) fn report(
    _page: &mut Analytics,
    _view: &View,
    _window: &mut Window,
    _cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    vec![div().child("Report").into_any_element()]
}
