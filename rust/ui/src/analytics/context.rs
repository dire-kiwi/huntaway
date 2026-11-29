//! The Context tab (task/ContextStats.tsx): how big threads' contexts get, and when they're compacted.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Window, div};

use super::Analytics;
use super::context_data::ContextData;

pub(super) fn context(
    _page: &mut Analytics,
    _data: &ContextData,
    _window: &mut Window,
    _cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    vec![div().child("Context").into_any_element()]
}
