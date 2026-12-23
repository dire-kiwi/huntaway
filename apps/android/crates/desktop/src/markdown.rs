//! Markdown in the web board's look (the `prose` rules of apps/web/src/styles.css), over Rune's kit.

use std::cell::RefCell;

use rune::tok::TextStyle;
use rune::{El, Tx};
use rune_kit::markdown::MissingImage;
use rune_kit::{Markdown, MarkdownStyle};

use crate::state::State;
use crate::theme::{self, type_};
use crate::ui;

fn style() -> MarkdownStyle {
    let heading = |size: f32| TextStyle::new(size, 600.0).lh(size * 1.4);
    MarkdownStyle::from_kit(&ui::kit())
        .text(theme::fg())
        .muted(theme::muted())
        .body_font(type_::MESSAGE)
        .paragraph_margin(0.0, 10.0)
        .heading_font(1, heading(17.0))
        .heading_font(2, heading(16.0))
        .heading_font(3, heading(14.5))
        .heading_margin(1, 16.0, 8.0)
        .heading_margin(2, 16.0, 8.0)
        .heading_margin(3, 14.0, 6.0)
        .heading_color(theme::heading())
        .strong_weight(600.0)
        .link(theme::accent())
        .link_underline(theme::accent())
        .inline_code_bg(theme::hover())
        .inline_code_text(theme::inline_code())
        .inline_code_font(0.9, 400.0)
        .shortcut_keycaps(false)
        .code_block(theme::pre_bg(), theme::line())
        .code_block_font(TextStyle::new(12.5, 400.0).lh(19.0).mono())
        .code_block_text(theme::pre())
        .code_block_padding(12.0, 10.0)
        .code_block_radius(8.0)
        .code_margin(8.0, 12.0)
        .quote(theme::line_strong(), 3.0, 12.0, theme::muted())
        .rule(theme::line())
        .list(20.0, 4.0)
        .table(theme::line(), theme::raised())
        .table_font(type_::BODY)
        .table_cell_padding(10.0, 6.0)
        .table_radius(6.0)
        .table_margin(8.0, 12.0)
}

thread_local! {
    /// The look in light and in dark, once each is used.
    static STYLES: RefCell<[Option<MarkdownStyle>; 2]> = const { RefCell::new([None, None]) };
}

/// `text` in a column `width` points wide. `streaming` while more of it is still to come.
pub fn view(text: &str, width: f32, streaming: bool) -> El {
    let look = STYLES.with(|all| all.borrow_mut()[usize::from(theme::dark())].get_or_insert_with(style).clone().text_width(width));
    Markdown::new(text)
        .style(look)
        .streaming(streaming)
        .hard_breaks(true)
        .html_as_text(true)
        .missing_image(MissingImage::AltText)
        .scroll_wide(true)
        .wrap_anywhere(true)
        .selectable(true)
        .on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| open(s, url, tx))
        .build(&ui::kit())
        // The text is selected on with what is around it: a message is a part of its thread.
        .selection_group(false)
        .w_full()
}

/// A link in a message: a task of the board opens here, the web in the browser, and nothing else does.
fn open(s: &mut State, url: &str, tx: &mut Tx) {
    let path = url.strip_prefix(s.link.url.trim_end_matches('/')).unwrap_or(url);
    if let Some(id) = path.strip_prefix("/t/") {
        let id = id.split(['?', '#', '/']).next().unwrap_or(id);
        let here = s.open.as_ref().map(|t| t.host.clone());
        let found = s.board.tasks.values().filter(|t| t.id == id).max_by_key(|t| Some(&t.host_id) == here.as_ref());
        if let Some(t) = found.map(|t| crate::state::TaskRef::of(t)) {
            s.open_task(t);
            return;
        }
    }
    let whole = if path.starts_with('/') { format!("{}{path}", s.link.url.trim_end_matches('/')) } else { url.to_owned() };
    if whole.starts_with("http://") || whole.starts_with("https://") {
        let _opened = tx.open_url(&whole);
    }
}
