//! A text of the page that can be selected, in the style of what it's in.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, SharedString, StyledText, Window, div, prelude::*,
};

use super::{Area, Text, untabbed};

/// [`text`]'s element.
pub struct Plain {
    id: ElementId,
    text: SharedString,
}

/// `text` with its lines kept and wrapped (`whitespace-pre-wrap`), and a text node of it, that can be selected. `id`:
/// its own in the nearest element with one.
pub fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Plain {
    Plain {
        id: id.into(),
        text: text.into(),
    }
}

impl Element for Plain {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let id = id.map(ToString::to_string).unwrap_or_default();
        let area = Area::new(format!("text:{id}"), Text::new(self.text.clone()));
        let line = |i, l: &str| {
            let text = StyledText::new(SharedString::from(untabbed(l).into_owned()));
            area.line(i, text).silent()
        };
        let mut child = if self.text.contains('\n') {
            let height = window.line_height();
            let lines = self.text.split('\n').enumerate();
            let lines = lines.map(|(i, l)| div().min_h(height).child(line(i, l)));
            area.wrap(div().children(lines)).into_any_element()
        } else {
            area.wrap(line(0, &self.text)).into_any_element()
        };
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        if huntaway_a11y::enabled() {
            huntaway_a11y::leaf(huntaway_a11y::text_node(self.text.clone()), bounds, window);
        }
        child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}
