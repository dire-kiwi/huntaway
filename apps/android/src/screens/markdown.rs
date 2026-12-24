//! Markdown in Huntaway's look (`st` of apps/mobile/src/components/markdown.tsx), over Rune's kit.

use rune::tok::TextStyle;
use rune::{Color, El, Tx};
use rune_kit::markdown::MissingImage;
use rune_kit::{Markdown, MarkdownStyle};

use crate::screens::page;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui;

fn style() -> MarkdownStyle {
    let heading = |size: f32| TextStyle::new(size, 700.0).lh(23.0);
    ui::with_kit(MarkdownStyle::from_kit)
        .text(theme::fg())
        .muted(theme::muted())
        .body_font(type_::MESSAGE)
        .paragraph_margin(0.0, 8.0)
        .heading_font(1, heading(18.0))
        .heading_font(2, heading(18.0))
        .heading_font(3, heading(16.0))
        .heading_margin(1, 12.0, 8.0)
        .heading_margin(2, 12.0, 8.0)
        .heading_margin(3, 12.0, 8.0)
        .heading_color(theme::fg())
        .strong_weight(700.0)
        .link(theme::accent())
        .link_underline(theme::accent())
        .inline_code_bg(theme::raised())
        .inline_code_text(Color::srgb(0xe5c07b))
        .inline_code_font(0.875, 400.0)
        .shortcut_keycaps(false)
        .code_block(theme::raised(), theme::line())
        .code_block_font(type_::CODE)
        .code_block_text(theme::fg())
        .code_block_padding(10.0, 10.0)
        .code_block_radius(6.0)
        .code_margin(8.0, 8.0)
        .quote(theme::line(), 3.0, 10.0, theme::fg())
        .rule(theme::line())
        .list(20.0, 4.0)
        .table(theme::line(), theme::raised())
        .table_font(TextStyle::new(13.0, 400.0).lh(18.0))
        .table_cell_padding(6.0, 6.0)
        .table_radius(4.0)
        .table_margin(8.0, 8.0)
}

thread_local! {
    static STYLE: MarkdownStyle = style();
}

/// `text` in a column `width` points wide. `streaming` while more of it is still to come.
pub fn view(text: &str, width: f32, streaming: bool) -> El {
    let look = STYLE.with(|s| s.clone().text_width(width));
    let body = Markdown::new(text)
        .style(look)
        .streaming(streaming)
        .hard_breaks(true)
        .html_as_text(true)
        .missing_image(MissingImage::AltText)
        .scroll_wide(true)
        .wrap_anywhere(true)
        .selectable(true)
        .on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| {
            page::open_message_link(s, url, tx);
        });
    ui::with_kit(|k| body.build(k)).w_full()
}
