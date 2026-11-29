//! The Calendar tab (analytics/Calendar.tsx): a month's grid or a week's, and the picked day's detail.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Window, div};

use super::Analytics;
use super::model::{Range, View};

pub(super) fn calendar(
    _page: &mut Analytics,
    _view: &View,
    _range: Range,
    _window: &mut Window,
    _cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    vec![div().child("Calendar").into_any_element()]
}
