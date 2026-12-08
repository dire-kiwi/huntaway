//! Huntaway's Markdown in GPUI (HE-141, G1.3): text as the web's thread shows it (apps/web/src/components/task/thread/
//! MarkdownView.tsx: react-markdown, remark-gfm and the board's task keys, styled by `.prose-chat`), code highlighted as
//! its highlighter does (HighlightedCode, shiki's grammars and the board's theme), selectable across blocks and copied
//! as text, with links that call back.
//!
//! ```ignore
//! huntaway_markdown::init(cx); // the copy and select-all keys
//! huntaway_markdown::load_fonts(cx)?; // the italic faces (the app loads the regular and bold ones)
//! let md = cx.new(|cx| Markdown::new(text, Options::default(), cx));
//! md.update(cx, |md, _| md.on_link(|target, window, cx| { /* open it */ }));
//! ```
//!
//! Its assets (the fonts, the book icon of a document's link) are [`asset`]'s, under `markdown/`: the app's asset source
//! answers them from here.
//!
//! How it's checked against the React app (`cargo test -p huntaway-markdown`, and by eye with scripts/ui-compare.mjs on
//! apps/web/dev/markdown.html and rust/web's `?page=markdown`): parse.rs's tree against react-markdown's
//! (fixtures/hast.json, tools/hast.mjs), highlight.rs's tokens against shiki's (fixtures/tokens.json, tools/tokens.mjs),
//! the blocks' places against Chromium's (fixtures/layout.json, tools/layout.mjs, tests/layout.rs), and selecting,
//! copying and clicking links by mouse events (tests/selection.rs).
//!
//! [`select`] is the page's selection, which any other text is selected with too (a tool's output, a diff, a file).
//!
//! Not done: a selection that runs on from one document into another (a thread's rows); the scrollbar of a code block wider than its box (it
//! scrolls sideways by wheel or trackpad, but draws no bar, and Chromium's thin bar makes the React one 11px or so
//! taller); Mermaid and GuideMarkdown's other fences, which the thread's Markdown doesn't
//! draw either.

use std::borrow::Cow;

use gpui::App;

pub mod block;
mod build;
pub mod demo;
pub mod highlight;
pub mod inline;
pub mod links;
pub mod parse;
pub mod select;
pub mod style;
mod view;

pub use select::Pos;
pub use view::{
    Copy, LinkAttrsOf, LinkTarget, Markdown, OnLink, Options, ResolveTask, SelectAll, TaskLink,
    default_link_attrs, init, opens_new_tab,
};

/// assets/, embedded by build.rs: `(path, bytes)`.
static ASSETS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// An asset of this crate's, by its path under `markdown/` (`markdown/icons/book-open.svg`).
pub fn asset(path: &str) -> Option<Cow<'static, [u8]>> {
    let rel = path.strip_prefix("markdown/")?;
    // The view names its icon by its file name.
    let rel = if rel == "book-open.svg" {
        "icons/book-open.svg"
    } else {
        rel
    };
    ASSETS
        .iter()
        .find(|(p, _)| *p == rel)
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
}

/// Loads the faces Markdown needs that the app's own fonts lack: the sans's italic and bold italic, and the mono's
/// italic (highlighted comments).
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    let fonts = ASSETS
        .iter()
        .filter(|(p, _)| p.ends_with(".ttf"))
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
        .collect();
    cx.text_system().add_fonts(fonts)
}
