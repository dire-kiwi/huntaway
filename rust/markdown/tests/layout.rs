//! The fixtures laid out where Chromium lays out the React page (fixtures/layout.json, tools/layout.mjs): each heading
//! and paragraph at the same distance from the document's top, to a 64th of a pixel. Text rasterizes differently in
//! the two; the boxes don't.

#![cfg(not(target_family = "wasm"))]

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{AppContext as _, HeadlessAppContext, px, size};
use huntaway_markdown::{Markdown, demo};

static APP_FONTS: &[&[u8]] = &[
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../../widgets/assets/fonts/JetBrainsMonoNerdFont-Regular.ttf"),
];

#[test]
fn blocks_are_where_chromium_puts_them() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/layout.json")).unwrap();
    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        huntaway_markdown::style::SANS,
    ));
    let mut cx = HeadlessAppContext::new(text_system);
    cx.update(|cx| {
        cx.text_system()
            .add_fonts(APP_FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())
            .unwrap();
        huntaway_markdown::load_fonts(cx).unwrap();
    });
    let mut failures = Vec::new();
    for (name, want) in fixture.as_object().unwrap() {
        let (text, code) = demo::fixture(name);
        // The React page's document is 712px wide (760 less its padding).
        let window = cx
            .open_window(size(px(712.), px(1200.)), move |_, cx| {
                cx.new(|cx| Markdown::new(text, demo::options(code), cx))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
        let md = cx
            .update_window(window.into(), |root, _, _| {
                root.downcast::<Markdown>().unwrap()
            })
            .unwrap();
        // Each block's text and top, in document order.
        let blocks: Vec<(String, f32)> = cx.update(|cx| {
            let md = md.read(cx);
            (0..)
                .map_while(|i| md.block(i))
                .map(|(b, t)| (t.replace(['\u{201c}', '\u{201d}'], ""), b.origin.y.as_f32()))
                .collect()
        });
        let mut from = 0;
        for b in want["blocks"].as_array().unwrap() {
            let (tag, start, top) = (
                b[0].as_str().unwrap(),
                b[1].as_str().unwrap(),
                b[2].as_f64().unwrap() as f32,
            );
            let Some(i) = blocks[from..]
                .iter()
                .position(|(t, _)| t.starts_with(start))
            else {
                failures.push(format!("{name}: no block starting {start:?}"));
                continue;
            };
            let (_, got) = &blocks[from + i];
            from += i + 1;
            if (got - top).abs() > 0.01 {
                failures.push(format!("{name}: {tag} {start:?} at {got}, Chromium {top}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
