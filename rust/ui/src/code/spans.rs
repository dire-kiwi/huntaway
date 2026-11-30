//! A line of code's pieces in the accessibility mirror (HE-141): the React page draws a highlighted line as `<span>`s
//! with their colours (DiffLines.tsx's and FileView.tsx's `Code`), which checks read (`span[style*="color"]`) and click
//! into (a word's place, found from the text nodes' boxes). GPUI draws the line as one `StyledText`, so this element
//! (laid out over it as nothing) records a span for each piece, at its columns of the mono: a highlighted run with its
//! colour, else each word and each run of other characters, so a word's first character is where its span starts.

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels,
    SharedString, Window, point, px, size,
};
use huntaway_a11y::{Node, Role};
use huntaway_markdown::highlight::{DEFAULT_FG, Run};

/// A piece: its text, the column it starts at, how many columns it takes, and its CSS colour where it's highlighted.
type Piece = (SharedString, usize, usize, Option<SharedString>);

fn push(pieces: &mut Vec<Piece>, s: &str, style: Option<SharedString>, col: &mut usize) {
    if s.is_empty() {
        return;
    }
    let start = *col;
    for c in s.chars() {
        *col = if c == '\t' {
            *col + 4 - *col % 4
        } else {
            *col + 1
        };
    }
    pieces.push((s.to_string().into(), start, *col - start, style));
}

/// Each word of `s`, and each run of the other characters, as a piece.
fn words(pieces: &mut Vec<Piece>, s: &str, col: &mut usize) {
    let mut start = 0;
    let mut word = None;
    for (i, c) in s.char_indices() {
        let w = c.is_alphanumeric() || c == '_' || c == '$';
        if word != Some(w) {
            if i > start {
                push(pieces, &s[start..i], None, col);
            }
            start = i;
            word = Some(w);
        }
    }
    push(pieces, &s[start..], None, col);
}

/// The spans of `text` (tabs to stops of 4), from `runs` where it's highlighted, `ch` pixels a column.
pub fn code_spans(text: &str, runs: Option<&[Run]>, ch: f32) -> CodeSpans {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut col = 0;
    match runs {
        Some(runs) => {
            let mut at = 0;
            for r in runs {
                let end = (at + r.len).min(text.len());
                let Some(piece) = text.get(at..end) else {
                    break;
                };
                if r.color == DEFAULT_FG && !r.bold && !r.italic {
                    words(&mut pieces, piece, &mut col);
                } else {
                    let style = format!(
                        "color: #{:06x}{}{}",
                        r.color,
                        if r.italic { "; font-style: italic" } else { "" },
                        if r.bold { "; font-weight: 600" } else { "" }
                    );
                    push(&mut pieces, piece, Some(style.into()), &mut col);
                }
                at = end;
            }
            if let Some(rest) = text.get(at..) {
                words(&mut pieces, rest, &mut col);
            }
        }
        None => words(&mut pieces, text, &mut col),
    }
    CodeSpans { pieces, ch }
}

/// [`code_spans`]' element: lays out as nothing over its parent (`absolute`, `inset-0`), and records its pieces under
/// the nearest node as it's laid out.
pub struct CodeSpans {
    pieces: Vec<Piece>,
    ch: f32,
}

impl Element for CodeSpans {
    type RequestLayoutState = ();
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
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui::Style {
            position: gpui::Position::Absolute,
            inset: gpui::Edges::all(px(0.).into()),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        if !huntaway_a11y::enabled() {
            return;
        }
        // As tall a line as the row's, so a character's box (a check's `Range`) is in the middle of it, as it is on the
        // React page, rather than at its top edge.
        // And each character about a column wide (the mirror's 1px font is about 0.6px a character), so its box's
        // middle is the middle of the character drawn.
        let line = format!(
            "line-height: {}px; letter-spacing: {:.2}px",
            f32::from(bounds.size.height),
            (self.ch - 0.6).max(0.)
        );
        for (text, col, cols, style) in self.pieces.drain(..) {
            let node = Node::new(Role::Text).text(text).attr(
                "style",
                match style {
                    Some(s) => format!("{line}; {s}"),
                    None => line.clone(),
                },
            );
            let at = Bounds::new(
                point(bounds.origin.x + px(col as f32 * self.ch), bounds.origin.y),
                size(px(cols as f32 * self.ch), bounds.size.height),
            );
            huntaway_a11y::leaf(node, at, window);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &CodeSpans) -> Vec<(&str, usize, usize, bool)> {
        s.pieces
            .iter()
            .map(|(t, c, n, st)| (t.as_ref(), *c, *n, st.is_some()))
            .collect()
    }

    #[test]
    fn words_and_runs_are_their_own_spans() {
        let plain = code_spans("export function helper(s)", None, 7.);
        assert_eq!(
            texts(&plain),
            [
                ("export", 0, 6, false),
                (" ", 6, 1, false),
                ("function", 7, 8, false),
                (" ", 15, 1, false),
                ("helper", 16, 6, false),
                ("(", 22, 1, false),
                ("s", 23, 1, false),
                (")", 24, 1, false),
            ]
        );
        let run = |len, color| Run {
            len,
            color,
            italic: false,
            bold: false,
        };
        let lit = code_spans(
            "export x",
            Some(&[run(6, 0xff0000), run(2, DEFAULT_FG)]),
            7.,
        );
        assert_eq!(
            texts(&lit),
            [
                ("export", 0, 6, true),
                (" ", 6, 1, false),
                ("x", 7, 1, false)
            ]
        );
        assert_eq!(lit.pieces[0].3.as_deref(), Some("color: #ff0000"));
    }
}
