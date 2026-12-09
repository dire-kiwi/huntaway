//! A field laid out by the real text system (cosmic-text, the bundled font), which GPUI's test platform's isn't: text
//! that runs from right to left, whose glyphs go back through it.

#![cfg(not(target_family = "wasm"))]

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{
    AppContext as _, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, point, px, size,
};
use huntaway_editor::TextArea;

#[test]
fn text_from_right_to_left_wraps_under_the_mouse() {
    let mut cx = HeadlessAppContext::new(Arc::new(
        gpui_wgpu::CosmicTextSystem::new_without_system_fonts("Liberation Sans"),
    ));
    cx.update(|cx| {
        cx.text_system()
            .add_fonts(vec![Cow::Borrowed(include_bytes!(
                "../../widgets/assets/fonts/LiberationSans-Regular.ttf"
            ))])
            .unwrap();
        huntaway_editor::bind_keys(cx);
    });
    // A stretch of it longer than a row, in a line that starts with Latin: its words are drawn last to first.
    let hebrew = format!(
        "a {} b",
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} ".repeat(40)
    );
    let window = cx
        .open_window(size(px(300.), px(400.)), |window, cx| {
            cx.new(|cx| {
                let mut input = TextArea::new(window, cx);
                input.set_text(&hebrew, cx);
                input
            })
        })
        .unwrap();
    let mut send = |event: PlatformInput| {
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.dispatch_event(event, cx);
        })
        .unwrap();
    };
    for y in (0..400).step_by(7) {
        for x in (0..300).step_by(41) {
            let position = point(px(x as f32), px(y as f32));
            send(PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }));
            send(PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(150.), px(60.)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }));
            send(PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }));
        }
    }
}
