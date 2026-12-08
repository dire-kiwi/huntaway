//! Text that breaks wherever its line ends (`break-all`), as the details show a path or a branch: GPUI's own wraps at
//! the last place a line may break (a slash, a hyphen), and only inside a word that's longer than the line.

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, ShapedLine, SharedString, Style, TextAlign, TextRun, Window,
    point, px, size,
};

use crate::a11y::{A11yExt as _, text_node};

/// `text` in its parent's style, broken anywhere, its first line `indent` px in (after an icon drawn there).
pub fn break_all(text: impl Into<SharedString>, indent: f32) -> impl IntoElement {
    let text = text.into();
    BreakAll {
        text: text.clone(),
        indent: px(indent),
    }
    .a11y(text_node(text))
}

struct BreakAll {
    text: SharedString,
    indent: Pixels,
}

/// The lines of a text whose characters start at `starts` (their places in it and how far along) and which ends at
/// `end`: as many in each as fit in `width`, one at least.
fn lines(starts: &[(usize, f32)], end: (usize, f32), width: f32, indent: f32) -> Vec<Range<usize>> {
    let mut out = vec![];
    let (mut from, mut from_x, mut room) = (0, 0., width - indent);
    for (i, &(at, x)) in starts.iter().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(end);
        // A hair over, as the widths are sums.
        if next.1 - from_x > room + 0.01 && (at > from || (out.is_empty() && indent > 0.)) {
            out.push(from..at);
            (from, from_x, room) = (at, x, width);
        }
    }
    out.push(from..end.0);
    out
}

/// What's laid out: the text in one line, its places, its runs and its lines' height.
pub struct Laid {
    whole: ShapedLine,
    starts: Vec<(usize, f32)>,
    run: TextRun,
    font_size: Pixels,
    line_height: Pixels,
}

impl Laid {
    fn end(&self, text: &str) -> (usize, f32) {
        (text.len(), f32::from(self.whole.width))
    }
}

impl Element for BreakAll {
    type RequestLayoutState = Laid;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Laid) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        // Whole lines, as GPUI's own text has them.
        let line_height = window.line_height();
        let run = style.to_run(self.text.len());
        let whole = window.text_system().shape_line(
            self.text.clone(),
            font_size,
            std::slice::from_ref(&run),
            None,
        );
        let starts: Vec<(usize, f32)> = self
            .text
            .char_indices()
            .map(|(i, _)| (i, f32::from(whole.x_for_index(i))))
            .collect();
        let laid = Laid {
            whole,
            starts,
            run,
            font_size,
            line_height,
        };
        let (places, end, indent) = (laid.starts.clone(), laid.end(&self.text), self.indent);
        let id = window.request_measured_layout(Style::default(), move |known, space, _, _| {
            let full = px(end.1) + indent;
            let width = known.width.unwrap_or(match space.width {
                AvailableSpace::Definite(w) => full.min(w),
                AvailableSpace::MinContent => px(0.),
                AvailableSpace::MaxContent => full,
            });
            // As wide as it's given, so that a fraction rounded off doesn't break its one line.
            let width = width.ceil();
            let n = lines(&places, end, f32::from(width), f32::from(indent)).len();
            size(width, line_height * n as f32)
        });
        (id, laid)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Laid,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        laid: &mut Laid,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let indent = self.indent;
        let all = lines(
            &laid.starts,
            laid.end(&self.text),
            f32::from(bounds.size.width),
            f32::from(indent),
        );
        for (i, range) in all.into_iter().enumerate() {
            let text = SharedString::from(self.text[range].to_owned());
            let run = TextRun {
                len: text.len(),
                ..laid.run.clone()
            };
            let line = window
                .text_system()
                .shape_line(text, laid.font_size, &[run], None);
            let x = if i == 0 { indent } else { px(0.) };
            let at = bounds.origin + point(x, laid.line_height * i as f32);
            if let Err(e) = line.paint(at, laid.line_height, TextAlign::Left, None, window, cx) {
                log::warn!("a line wasn't drawn: {e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of `text`, 10px a character, in `width`.
    fn broken(text: &str, width: f32, indent: f32) -> Vec<&str> {
        let starts: Vec<_> = text
            .char_indices()
            .enumerate()
            .map(|(n, (i, _))| (i, n as f32 * 10.))
            .collect();
        let end = (text.len(), starts.len() as f32 * 10.);
        lines(&starts, end, width, indent)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn breaks_where_the_line_ends() {
        assert_eq!(broken("a/long-path", 40., 0.), ["a/lo", "ng-p", "ath"]);
        assert_eq!(broken("a/long-path", 110., 0.), ["a/long-path"]);
        assert_eq!(broken("a/long-path", 49., 15.), ["a/l", "ong-", "path"]);
        assert_eq!(broken("né/é", 20., 0.), ["né", "/é"]);
        // No narrower than a character.
        assert_eq!(broken("abc", 5., 0.), ["a", "b", "c"]);
        assert_eq!(broken("", 40., 0.), [""]);
    }
}
