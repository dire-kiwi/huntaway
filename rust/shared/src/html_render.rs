//! HE-78: agents' HTML pages in the thread, as T3 Code shows them (its html_render and html_preview tools). An agent
//! writes a self-contained page and calls the board's `html_render`, which keeps it as an attachment; the thread shows
//! it in place of the call, in a sandboxed frame as tall as the page, in the board's theme. `html_preview` loads a page
//! in the host's headless Chrome as the board would show it, and answers with a screenshot, the page's height and its
//! console. What both sides share is here: the page's theme and base styles, and the checks of what it may use.
//!
//! Positions in a page (`LocalImage`'s `start` and `end`) are UTF-8 byte offsets, where the TypeScript's are UTF-16.

use std::collections::HashMap;
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{self, WS, WS_ITEMS, ascii_ci};

pub const HTML_RENDER_TOOL: &str = "html_render";
pub const HTML_PREVIEW_TOOL: &str = "html_preview";

macro_rules! column_width {
    () => {
        760
    };
}

/// The reply column's width on a desktop's thread, about: what a preview is taken at unless told.
pub const HTML_RENDER_COLUMN_WIDTH: u32 = column_width!();
/// The frame's height while the page hasn't said its own, and the least it gets.
pub const HTML_RENDER_MIN_HEIGHT: u32 = 40;
/// The most a frame grows to fit its page. Only a page that grows with its frame gets there, since viewport units are
/// refused (`viewport_height_unit`).
pub const HTML_RENDER_MAX_HEIGHT: u32 = 20_000;
pub const HTML_RENDER_MAX_TITLE: usize = 200;

/// The page's file name, from its title (as attachments keep it: letters, digits, `.`, `-` and `_`).
pub fn html_render_file_name(title: &str) -> String {
    let mut base = String::new();
    let mut in_run = false;
    for c in js::trim(title).chars() {
        if c.is_ascii_alphanumeric() || "._-".contains(c) {
            base.push(c);
            in_run = false;
        } else if !in_run {
            base.push('-');
            in_run = true;
        }
    }
    let base = base.trim_start_matches(['-', '.']).trim_end_matches('-');
    // ASCII only by now, so 80 bytes are 80 characters.
    let base = &base[..base.len().min(80)];
    format!("{}.html", if base.is_empty() { "page" } else { base })
}

/// Where a page is kept, as `html_render`'s answer names it: `attachments/<id>/<name>.html`.
static KEPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"attachments[/\\]+([0-9A-Fa-f]{32})[/\\]+([A-Za-z0-9._-]+\.html)(?![A-Za-z0-9_])")
        .expect("KEPT")
});

/// The attachment an `html_render` call's answer says it kept the page as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptPage {
    pub id: String,
    pub name: String,
}

/// The attachment an `html_render` call's answer says it kept the page as.
pub fn html_render_attachment(answer: &str) -> Option<KeptPage> {
    let m = KEPT.captures(answer).ok()??;
    Some(KeptPage {
        id: m.get(1)?.as_str().to_owned(),
        name: m.get(2)?.as_str().to_owned(),
    })
}

/// The theme a page gets, as CSS custom properties on :root: the board's colours (the dark theme, and the profile's
/// tint where the board has one), with the names an <ia-html> in a plan has, so an agent learns one set.
pub const HTML_RENDER_THEME: &[(&str, &str)] = &[
    ("--bg", "#0b0b0e"),
    ("--panel", "#111116"),
    ("--panel-2", "#16161d"),
    ("--raised", "#1c1c25"),
    ("--line", "#24242e"),
    ("--line-strong", "#33333f"),
    ("--fg", "#e6e6ec"),
    ("--heading", "#f4f4f8"),
    ("--muted", "#9a9aab"),
    ("--faint", "#6b6b7b"),
    ("--accent", "#7c7cf8"),
    ("--accent-bg", "#1d1d3c"),
    ("--ok", "#6fd49a"),
    ("--ok-bg", "#173527"),
    ("--warn", "#f2c46b"),
    ("--warn-bg", "#3a2e14"),
    ("--danger", "#ff8f97"),
    ("--danger-bg", "#3d1c20"),
    ("--info", "#8fb8f5"),
    ("--info-bg", "#1b2a45"),
    ("--chart-1", "#7c7cf8"),
    ("--chart-2", "#2dd4bf"),
    ("--chart-3", "#fbbf24"),
    ("--chart-4", "#f472b6"),
    ("--chart-5", "#a3e635"),
    ("--chart-6", "#60a5fa"),
    ("--radius", "8px"),
    (
        "--font-sans",
        "\"Inter\", ui-sans-serif, system-ui, -apple-system, \"Segoe UI\", sans-serif",
    ),
    (
        "--font-mono",
        "\"JetBrains Mono\", ui-monospace, \"SFMono-Regular\", Menlo, monospace",
    ),
];

/// Whether `k` is a custom property's name the theme may set: `--` and lowercase letters, digits and `-`.
fn theme_name(k: &str) -> bool {
    k.strip_prefix("--").is_some_and(|n| {
        !n.is_empty()
            && n.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    })
}

/// The styles a page starts with, before its own (which win): the theme's variables (`HTML_RENDER_THEME` unless
/// given), the page on the thread's own background in the board's type, no margin on the body, which holds what's in it
/// (its margins and what's positioned absolutely: the frame is sized to the body), and no scrollbar of its own.
pub fn html_render_style(theme: &[(&str, &str)]) -> String {
    let vars: String = theme
        .iter()
        .filter(|(k, _)| theme_name(k))
        .map(|(k, v)| format!("{k}:{};", v.replace([';', '{', '}', '<', '>'], "")))
        .collect();
    let mut css = format!(":root{{color-scheme:dark;{vars}}}");
    css.push_str(concat!(
        "html{background:transparent;color:var(--fg);font:14px/1.55 var(--font-sans);-webkit-font-smoothing:antialiased;scrollbar-width:none}",
        "html::-webkit-scrollbar{display:none}",
        "body{margin:0;position:relative;display:flow-root}",
        "code,kbd,pre,samp{font-family:var(--font-mono)}"
    ));
    css
}

/// The page as its frame loads it, after the policy and the board's own scripts: the theme first (`HTML_RENDER_THEME`
/// when none is given), then the page.
pub fn html_render_page(html: &str, theme: Option<&[(&str, &str)]>) -> String {
    format!(
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><style id=\"ia-theme\">{}</style>\n{html}",
        html_render_style(theme.unwrap_or(HTML_RENDER_THEME))
    )
}

// Only stylesheets and style attributes are looked at, so text that mentions a unit passes; comments match first so
// what's in them is skipped. An unclosed comment, tag or quote runs to the end, which keeps both patterns linear.
static CSS_SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    let style = ascii_ci("style");
    let pattern = format!(
        concat!(
            r"<!--(?s:.)*?(?:-->|$)",
            r"|<{style}(?![A-Za-z0-9_])[^>]*(?:>|$)((?s:.)*?)(?:</{style}{ws}*>|$)",
            r#"|{ws}{style}{ws}*={ws}*(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$)|([^{wsi}>]+))"#
        ),
        style = style,
        ws = WS,
        wsi = WS_ITEMS
    );
    Regex::new(&pattern).expect("CSS_SOURCE")
});

// The lookbehind skips base64, such as an inlined image that happens to hold "1vh".
static VIEWPORT_HEIGHT_UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?<![A-Za-z0-9_.+/])(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)[sSlLdD]?[vV][hH](?![A-Za-z0-9_-])",
    )
    .expect("VIEWPORT_HEIGHT_UNIT")
});

/// A viewport height unit the page's CSS uses (`100vh`), if any. The frame grows to fit the page, so a size that
/// follows the viewport makes it grow again and again: the tools refuse such a page.
pub fn viewport_height_unit(html: &str) -> Option<String> {
    for m in CSS_SOURCE.captures_iter(html) {
        let Ok(m) = m else { break };
        let source = (1..=4).find_map(|g| m.get(g)).map_or("", |g| g.as_str());
        if let Ok(Some(found)) = VIEWPORT_HEIGHT_UNIT.find(source) {
            return Some(found.as_str().to_owned());
        }
    }
    None
}

pub const IMAGE_TYPES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("ico", "image/x-icon"),
];

static LOCAL_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    let extensions = IMAGE_TYPES
        .iter()
        .map(|(e, _)| ascii_ci(e))
        .collect::<Vec<_>>()
        .join("|");
    let pattern = format!(
        concat!(
            r#"(["'`])(/(?!/)(?:(?!\1)[^\r\n]){{0,2048}}?\.(?:{ext}))\1"#,
            r#"|{url}\({ws}*(/(?!/)[^{wsi}"'`()]{{0,2048}}?\.(?:{ext})){ws}*\)"#
        ),
        ext = extensions,
        url = ascii_ci("url"),
        ws = WS,
        wsi = WS_ITEMS
    );
    Regex::new(&pattern).expect("LOCAL_IMAGE")
});

/// A local image a page names by its absolute path, in a quoted string or a CSS `url()`: where the path is in the page
/// (UTF-8 byte offsets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalImage {
    pub start: usize,
    pub end: usize,
    pub path: String,
}

/// The local images a page names by absolute path (`src="/tmp/shot.png"`, `url(/x/bg.webp)`, a script's string).
/// (`{0,2048}` counts characters here, UTF-16 code units in the TypeScript.)
pub fn local_images(html: &str) -> Vec<LocalImage> {
    LOCAL_IMAGE
        .captures_iter(html)
        .map_while(Result::ok)
        .filter_map(|m| {
            let span = m.get(2).or_else(|| m.get(3))?;
            Some(LocalImage {
                start: span.start(),
                end: span.end(),
                path: span.as_str().to_owned(),
            })
        })
        .collect()
}

/// The type an image's data URI says, by its path's extension.
pub fn image_type(path: &str) -> &'static str {
    let ext = path
        .rfind('.')
        .map_or(path, |i| &path[i + 1..])
        .to_lowercase();
    IMAGE_TYPES
        .iter()
        .find(|(e, _)| *e == ext)
        .map_or("application/octet-stream", |(_, t)| t)
}

/// `html` with each of `images` (from `local_images`) whose path `uris` has swapped for its data URI.
pub fn inline_images(html: &str, images: &[LocalImage], uris: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    for image in images {
        let Some(uri) = uris.get(&image.path) else {
            continue;
        };
        out.push_str(html.get(at..image.start).unwrap_or(""));
        out.push_str(uri);
        at = image.end;
    }
    out.push_str(html.get(at..).unwrap_or(""));
    out
}

/// JavaScript's `\s` on a byte read as Latin-1.
fn latin1_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | b' ' | 0xA0)
}

/// Where `needle` is in `hay` from `from`, if it is.
fn find_from(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

/// How long a doctype (`<!doctype …>`, with an internal subset in `[…]`) at the start of `b` is, if one is.
fn doctype_len(b: &[u8]) -> Option<usize> {
    if b.len() < 9 || !b[..9].eq_ignore_ascii_case(b"<!doctype") {
        return None;
    }
    let mut i = 9 + b[9..]
        .iter()
        .take_while(|&&c| c != b'>' && c != b'[')
        .count();
    let close = |i: usize| {
        let j = i + b.get(i..)?.iter().take_while(|&&c| latin1_ws(c)).count();
        (b.get(j) == Some(&b'>')).then_some(j + 1)
    };
    if b.get(i) == Some(&b'[') {
        // The first `]` after which the doctype closes.
        let mut from = i + 1;
        while let Some(end) = find_from(b, from, b"]") {
            if let Some(len) = close(end + 1) {
                return Some(len);
            }
            from = end + 1;
        }
        return None;
    }
    i = close(i)?;
    Some(i)
}

/// Whether a file's bytes are an image, whatever it's called, so a renamed file or a link can't carry anything else (a
/// key, say) into a page.
pub fn is_image_bytes(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(12)];
    if head.starts_with(b"\x89PNG")
        || head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"GIF8")
        || head.starts_with(b"\0\0\x01\0")
        || (head.starts_with(b"BM") && head.get(6..10) == Some(b"\0\0\0\0"))
        || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
        || matches!(
            head.get(4..12),
            Some(b"ftypavif" | b"ftypavis" | b"ftypmif1")
        )
    {
        return true;
    }
    // An SVG: its root element, after any XML declaration, comments and doctype.
    let text = &bytes[..bytes.len().min(4096)];
    let mut i = 0;
    loop {
        let rest = &text[i..];
        let skip = if rest.first().is_some_and(|&c| latin1_ws(c)) {
            Some(rest.iter().take_while(|&&c| latin1_ws(c)).count())
        } else if rest.starts_with(b"<?") {
            find_from(rest, 2, b"?>").map(|e| e + 2)
        } else if rest.starts_with(b"<!--") {
            find_from(rest, 4, b"-->").map(|e| e + 3)
        } else {
            doctype_len(rest)
        };
        match skip {
            Some(n) => i += n,
            None => break,
        }
    }
    let rest = &text[i..];
    rest.starts_with(b"<svg")
        && rest
            .get(4)
            .is_some_and(|&c| latin1_ws(c) || c == b'/' || c == b'>')
}

/// What the tools tell agents a page may use, and how it's shown (in both tools' descriptions).
pub const HTML_RENDER_PAGE_RULES: &str = concat!(
    "Write one self-contained page, with its CSS in <style> and its scripts in <script>. Local images named by absolute path ",
    "(src=\"/abs/shot.png\", CSS url(/abs/bg.webp), or a string in a script) are put into the page when it is kept, so it keeps ",
    "working after the files go. Nothing else from outside loads (no remote images, requests or frames) except scripts, styles ",
    "and fonts from cdnjs, jsDelivr, unpkg and Google Fonts. The board sets its theme as CSS custom properties on :root: ",
    "--bg (the thread's background), --panel, --panel-2, --raised, --line, --line-strong, --fg, --heading, --muted, --faint, ",
    "--accent (with --accent-bg), --ok, --warn, --danger and --info (each with its -bg, a tinted background), --chart-1 to ",
    "--chart-6 (series colours for charts), --radius, --font-sans and --font-mono; the base style sets the page's colour and font ",
    "from them and the body's margin to 0. The page sits on the thread's own background, as part of your reply: leave html and ",
    "body without a background, use a fluid width with no outer padding, card, border or title banner; give a box with a ",
    "background of its own at least 16px of padding and var(--radius) corners. The frame is as wide as the reply column (about ",
    column_width!(),
    "px on a desktop, 360px on a phone) and grows to fit the page, so let the content set the height: ",
    "give charts fixed pixel heights, don't use vh, svh, lvh or dvh units (the tools refuse them) or height:100% on html or body."
);

// packages/shared's htmlRender.test.ts.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_viewport_height_unit_in_a_stylesheet_or_a_style_attribute() {
        assert_eq!(
            viewport_height_unit("<style>main{min-height:100vh}</style>").as_deref(),
            Some("100vh")
        );
        assert_eq!(
            viewport_height_unit("<div style=\"height: 50dvh\">x</div>").as_deref(),
            Some("50dvh")
        );
        assert_eq!(
            viewport_height_unit("<div style=height:.5svh>x</div>").as_deref(),
            Some(".5svh")
        );
    }

    #[test]
    fn passes_text_comments_widths_and_base64_that_only_look_like_one() {
        assert_eq!(
            viewport_height_unit("<p>Use 100vh for full height</p>"),
            None
        );
        assert_eq!(
            viewport_height_unit(
                "<style>/* ok */ .a{width:100vw}</style><!-- <style>a{height:1vh}</style> -->"
            ),
            None
        );
        assert_eq!(
            viewport_height_unit(
                "<style>.a{background:url(data:image/png;base64,AAA+1vhB)}</style>"
            ),
            None
        );
    }

    #[test]
    fn finds_absolute_paths_to_images_in_quotes_and_css_url_and_puts_data_uris_in_their_place() {
        let html = r#"<img src="/tmp/a.png"><div style="background:url(/x/b.webp)"></div><script>const s = '/tmp/a.png'</script><img src="//cdn/x.png"><img src="rel.png">"#;
        let found = local_images(html);
        assert_eq!(
            found.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["/tmp/a.png", "/x/b.webp", "/tmp/a.png"]
        );
        let uris = HashMap::from([(
            "/tmp/a.png".to_owned(),
            "data:image/png;base64,AA==".to_owned(),
        )]);
        assert_eq!(
            inline_images(html, &found, &uris),
            r#"<img src="data:image/png;base64,AA=="><div style="background:url(/x/b.webp)"></div><script>const s = 'data:image/png;base64,AA=='</script><img src="//cdn/x.png"><img src="rel.png">"#
        );
    }

    /// A string's characters as bytes, as the TypeScript's `bytes` (each below U+0100).
    fn bytes(s: &str) -> Vec<u8> {
        s.chars()
            .map(|c| u8::try_from(u32::from(c)).expect("Latin-1"))
            .collect()
    }

    #[test]
    fn knows_images_by_their_bytes_not_their_names() {
        assert!(is_image_bytes(&bytes("\u{89}PNG\r\n\x1a\n....")));
        assert!(is_image_bytes(&bytes("\u{ff}\u{d8}\u{ff}\u{e0}....")));
        assert!(is_image_bytes(&bytes("RIFF....WEBPVP8 ")));
        assert!(is_image_bytes(&bytes(
            "<?xml version=\"1.0\"?>\n<!-- a -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        )));
        assert!(!is_image_bytes(&bytes(
            "-----BEGIN OPENSSH PRIVATE KEY-----"
        )));
        assert!(!is_image_bytes(&bytes("<html><svg></svg></html>")));
        // Not in the TypeScript's tests: a doctype with an internal subset.
        assert!(is_image_bytes(
            b"<!DOCTYPE svg [ <!ENTITY a \"b\"> ] >\n<svg>"
        ));
    }

    #[test]
    fn is_named_from_its_title_and_found_again_from_html_renders_answer() {
        assert_eq!(
            html_render_file_name("Test results: May / June"),
            "Test-results-May-June.html"
        );
        assert_eq!(html_render_file_name("…"), "page.html");
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            html_render_attachment(&format!(
                "The user sees the page.\n(Kept as /data/attachments/{id}/Chart.html.)"
            )),
            Some(KeptPage {
                id: id.to_owned(),
                name: "Chart.html".to_owned()
            })
        );
        assert_eq!(
            html_render_attachment("These local images couldn't be read"),
            None
        );
    }

    #[test]
    fn starts_with_the_themes_variables_and_drops_what_could_end_the_rule() {
        let css = html_render_style(&[
            ("--bg", "#000"),
            ("--fg", "red;}</style><script>"),
            ("bad name", "x"),
        ]);
        assert!(
            css.contains(":root{color-scheme:dark;--bg:#000;--fg:red/stylescript;}"),
            "{css}"
        );
        assert!(!css.contains("bad name"));
        // Not in the TypeScript's tests: the rules name the column's width.
        assert!(HTML_RENDER_PAGE_RULES.contains("about 760px on a desktop"));
        assert!(html_render_page("<p>x</p>", None).ends_with("</style>\n<p>x</p>"));
    }
}
