//! Selecting and copying text, and clicking links, in a window laid out by the real text system (cosmic-text, the
//! bundled fonts) with no renderer: mouse events in, the clipboard and the link callback out.

#![cfg(not(target_family = "wasm"))]

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, point, px, size,
};
use huntaway_markdown::{Copy, LinkTarget, Markdown, Options, SelectAll};

static APP_FONTS: &[&[u8]] = &[
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../../widgets/assets/fonts/JetBrainsMonoNerdFont-Regular.ttf"),
];

const TEXT: &str = "First paragraph here.\n\nSecond one with [a link](https://example.com/x) in it.\n\n- one\n- two";

fn open() -> (HeadlessAppContext, AnyWindowHandle, Entity<Markdown>) {
    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        huntaway_markdown::style::SANS,
    ));
    let mut cx = HeadlessAppContext::new(text_system);
    cx.update(|cx| {
        cx.text_system()
            .add_fonts(APP_FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())
            .unwrap();
        huntaway_markdown::load_fonts(cx).unwrap();
        huntaway_markdown::init(cx);
    });
    let window = cx
        .open_window(size(px(600.), px(400.)), |_, cx| {
            cx.new(|cx| Markdown::new(TEXT, Options::default(), cx))
        })
        .unwrap();
    let md = cx
        .update_window(window.into(), |root, _, _| {
            root.downcast::<Markdown>().unwrap()
        })
        .unwrap();
    draw(&mut cx, window.into());
    (cx, window.into(), md)
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn send(cx: &mut HeadlessAppContext, window: AnyWindowHandle, event: PlatformInput) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event, cx);
    })
    .unwrap();
    draw(cx, window);
}

fn down(at: Point<Pixels>, clicks: usize) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: clicks,
        first_mouse: false,
    })
}

fn up(at: Point<Pixels>, clicks: usize) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: clicks,
    })
}

fn drag_to(at: Point<Pixels>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: at,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    })
}

/// A point in block `block`'s first line, `x` from its left.
fn at(cx: &mut HeadlessAppContext, md: &Entity<Markdown>, block: usize, x: f32) -> Point<Pixels> {
    cx.update(|cx| {
        let (b, _) = md.read(cx).block(block).expect("the block was painted");
        point(b.origin.x + px(x), b.origin.y + px(8.))
    })
}

fn copied(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(Copy), cx);
    })
    .unwrap();
    cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()))
}

#[test]
fn dragging_selects_across_blocks_and_copies_their_text() {
    let (mut cx, window, md) = open();
    let from = at(&mut cx, &md, 0, 0.);
    let to = at(&mut cx, &md, 1, 30.);
    send(&mut cx, window, down(from, 1));
    send(&mut cx, window, drag_to(to));
    send(&mut cx, window, up(to, 1));
    let text = copied(&mut cx, window).expect("something was copied");
    assert!(text.starts_with("First paragraph here.\n\nSe"), "{text:?}");
    assert!(!text.contains("link"), "{text:?}");
}

#[test]
fn a_double_click_selects_a_word_and_select_all_everything() {
    let (mut cx, window, md) = open();
    let p = at(&mut cx, &md, 0, 50.);
    send(&mut cx, window, down(p, 1));
    send(&mut cx, window, up(p, 1));
    send(&mut cx, window, down(p, 2));
    send(&mut cx, window, up(p, 2));
    assert_eq!(copied(&mut cx, window).as_deref(), Some("paragraph"));

    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(SelectAll), cx)
    })
    .unwrap();
    assert_eq!(
        copied(&mut cx, window).as_deref(),
        Some("First paragraph here.\n\nSecond one with a link in it.\n\none\ntwo")
    );
}

#[test]
fn a_click_on_a_link_opens_it() {
    let (mut cx, window, md) = open();
    let opened: Rc<RefCell<Vec<LinkTarget>>> = Rc::default();
    let sink = opened.clone();
    cx.update(|cx| {
        md.update(cx, |md, _| {
            md.on_link(move |target, _, _| sink.borrow_mut().push(target.clone()))
        })
    });
    // "Second one with " is about 105px of 14px Liberation Sans: the link starts after it.
    let (bounds, text) = cx.update(|cx| {
        let (b, t) = md.read(cx).block(1).unwrap();
        (b, t.to_string())
    });
    assert_eq!(text, "Second one with a link in it.");
    let mut on_link = None;
    for x in (0..300).step_by(4) {
        let p = point(bounds.origin.x + px(x as f32), bounds.origin.y + px(8.));
        let hit = cx.update(|cx| md.read(cx).pos_at(p)).unwrap();
        if hit.offset >= "Second one with a".len() && hit.offset <= "Second one with a lin".len() {
            on_link = Some(p);
            break;
        }
    }
    let p = on_link.expect("a point over the link");
    send(&mut cx, window, down(p, 1));
    send(&mut cx, window, up(p, 1));
    assert_eq!(
        *opened.borrow(),
        [LinkTarget::Url("https://example.com/x".into())]
    );
    // A drag over it selects rather than opening it.
    send(&mut cx, window, down(p, 1));
    send(&mut cx, window, drag_to(p + point(px(40.), px(0.))));
    send(&mut cx, window, up(p + point(px(40.), px(0.)), 1));
    assert_eq!(opened.borrow().len(), 1);
}

#[test]
fn code_wider_than_its_box_scrolls_sideways() {
    let (mut cx, window, md) = open();
    let long = format!("```\n{}\n```", "x".repeat(200));
    cx.update(|cx| md.update(cx, |md, cx| md.set_source(long, cx)));
    draw(&mut cx, window);
    let left =
        |cx: &mut HeadlessAppContext| cx.update(|cx| md.read(cx).block(0).unwrap().0.origin.x);
    let before = left(&mut cx);
    let over = at(&mut cx, &md, 0, 20.);
    let scroll = |dx: f32| {
        PlatformInput::Scroll(gpui::ScrollEvent {
            position: over,
            delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
            ..Default::default()
        })
    };
    send(&mut cx, window, scroll(-100.));
    assert_eq!(left(&mut cx), before - px(100.));
    // Not past its end, nor back past its start.
    send(&mut cx, window, scroll(-10_000.));
    let end = left(&mut cx);
    assert!(
        end > before - px(1500.) && end < before - px(100.),
        "{end:?}"
    );
    send(&mut cx, window, scroll(10_000.));
    assert_eq!(left(&mut cx), before);
}

/// Hebrew in a line that runs left to right: its words, and the letters of each, from right to left.
const HEBREW: &str = "One \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}, two.";

#[test]
fn hebrew_is_laid_out_and_selected_from_right_to_left() {
    let (mut cx, window, md) = open();
    cx.update(|cx| md.update(cx, |md, cx| md.set_source(HEBREW, cx)));
    draw(&mut cx, window);
    let (first, second) = (
        HEBREW.find('\u{5e9}').unwrap(),
        HEBREW.find('\u{5e2}').unwrap(),
    );
    let after = HEBREW.find(',').unwrap();
    // What's under the mouse from the line's left to its right.
    let mut seen: Vec<usize> = vec![];
    for x in 0..300 {
        let p = at(&mut cx, &md, 0, x as f32);
        let hit = cx.update(|cx| md.read(cx).pos_at(p)).unwrap().offset;
        assert!(HEBREW.is_char_boundary(hit));
        if seen.last() != Some(&hit) {
            seen.push(hit);
        }
    }
    let place = |i: usize| seen.iter().position(|s| *s == i);
    // "One", then the second word and the first, then ", two.".
    assert!(place(1) < place(second + 2), "{seen:?}");
    assert!(place(second + 2) < place(second), "{seen:?}");
    assert!(place(second) < place(first + 2), "{seen:?}");
    assert!(place(first + 2) < place(after + 1), "{seen:?}");
    assert_eq!(seen.last(), Some(&HEBREW.len()));

    // A double click takes the word under it.
    let over = (0..300)
        .find_map(|x| {
            let p = at(&mut cx, &md, 0, x as f32);
            let hit = cx.update(|cx| md.read(cx).pos_at(p)).unwrap().offset;
            (hit == first + 4).then_some(p)
        })
        .expect("a point over the first word");
    send(&mut cx, window, down(over, 1));
    send(&mut cx, window, up(over, 1));
    send(&mut cx, window, down(over, 2));
    send(&mut cx, window, up(over, 2));
    assert_eq!(
        copied(&mut cx, window).as_deref(),
        Some(&HEBREW[first..second - 1])
    );
}

/// Text of each kind that runs from right to left, wrapped in each place text is, under the mouse everywhere.
#[test]
fn text_from_right_to_left_wraps() {
    let (mut cx, window, md) = open();
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} (abc 12) ".repeat(12);
    let arabic =
        "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645} "
            .repeat(12);
    let long = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}".repeat(60);
    for t in [&hebrew, &arabic, &long] {
        let t = t.trim();
        let source = format!(
            "{t}\n\n# {t}\n\n- a **{t}** `{t}` [{t}](https://example.com)\n\n```\n{t}\n\t{t}\n```\n\n| a | {t} |\n|---|---|\n| {t} | b |\n"
        );
        cx.update(|cx| md.update(cx, |md, cx| md.set_source(source, cx)));
        draw(&mut cx, window);
        let from = at(&mut cx, &md, 0, 4.);
        send(&mut cx, window, down(from, 1));
        for y in (0..400).step_by(9) {
            for x in (0..600).step_by(97) {
                send(&mut cx, window, drag_to(point(px(x as f32), px(y as f32))));
            }
        }
        send(&mut cx, window, up(point(px(500.), px(390.)), 1));
        assert!(copied(&mut cx, window).is_some());
    }
}
