//! Text written down the page, as CSS's `writing-mode: vertical-rl` draws a line of Latin text: turned a quarter turn
//! clockwise. GPUI can't turn text, so the word is drawn as an SVG of its glyphs' outlines, from the bundled sans
//! (theme::SANS, Regular), served by the asset source as `vertical/<size>/<line height>/<word>.svg` and drawn in the
//! element's text colour.

use std::fmt::Write as _;

use ttf_parser::{Face, OutlineBuilder};

fn face() -> Option<Face<'static>> {
    let bytes = huntaway_widgets::asset("fonts/LiberationSans-Regular.ttf")?;
    Face::parse(bytes, 0).ok()
}

/// The asset path of `word` at `size` px in a line `line_height` px tall.
pub fn path(word: &str, size: f32, line_height: f32) -> String {
    format!("vertical/{size}/{line_height}/{word}.svg")
}

/// How big `word` is turned: the line's height across, its advance down.
pub fn size(word: &str, size: f32, line_height: f32) -> (f32, f32) {
    let advance = face().map_or(0., |face| {
        let scale = size / f32::from(face.units_per_em());
        word.chars()
            .filter_map(|c| face.glyph_index(c))
            .map(|g| f32::from(face.glyph_hor_advance(g).unwrap_or(0)) * scale)
            .sum()
    });
    (line_height, advance)
}

/// The SVG for an asset path from [`path`], or `None` if it isn't one.
pub fn svg(asset_path: &str) -> Option<String> {
    let mut parts = asset_path.strip_prefix("vertical/")?.splitn(3, '/');
    let size: f32 = parts.next()?.parse().ok()?;
    let line_height: f32 = parts.next()?.parse().ok()?;
    let word = parts.next()?.strip_suffix(".svg")?;
    let face = face()?;
    let scale = size / f32::from(face.units_per_em());
    let ascent = f32::from(face.ascender()) * scale;
    let descent = -f32::from(face.descender()) * scale;
    // Where the baseline is across the turned line: the line's top (now its right edge) less the half-leading and ascent.
    let baseline_from_top = (line_height - (ascent + descent)) / 2. + ascent;
    let (width, height) = self::size(word, size, line_height);
    let mut pen = Pen {
        d: String::new(),
        scale,
        x0: line_height - baseline_from_top,
        y0: 0.,
    };
    for c in word.chars() {
        let Some(glyph) = face.glyph_index(c) else {
            continue;
        };
        face.outline_glyph(glyph, &mut pen);
        pen.y0 += f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * scale;
    }
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><path d="{}"/></svg>"#,
        pen.d
    ))
}

/// Writes a glyph's outline as SVG path data, turned: the glyph's x (along the line) goes down, its y (up from the
/// baseline) goes right.
struct Pen {
    d: String,
    scale: f32,
    /// Where the baseline is across.
    x0: f32,
    /// How far down the line the glyph starts.
    y0: f32,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x0 + y * self.scale, self.y0 + x * self.scale)
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        let _ = write!(self.d, "M{x} {y}");
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        let _ = write!(self.d, "L{x} {y}");
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.at(x1, y1);
        let (x, y) = self.at(x, y);
        let _ = write!(self.d, "Q{x1} {y1} {x} {y}");
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.at(x1, y1);
        let (x2, y2) = self.at(x2, y2);
        let (x, y) = self.at(x, y);
        let _ = write!(self.d, "C{x1} {y1} {x2} {y2} {x} {y}");
    }
    fn close(&mut self) {
        self.d.push('Z');
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn draws_a_word_down() {
        let (w, h) = super::size("Backlog", 12.5, 18.75);
        assert_eq!(w, 18.75);
        // Chromium lays "Backlog" out 44.5px long in Liberation Sans at 12.5px.
        assert!((h - 44.5).abs() < 0.5, "{h}");
        let svg = super::svg(&super::path("Backlog", 12.5, 18.75)).unwrap();
        assert!(svg.starts_with("<svg") && svg.contains("<path d=\"M"));
        assert!(super::svg("icons/plus.svg").is_none());
    }
}
