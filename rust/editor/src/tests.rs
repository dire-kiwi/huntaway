//! The views under GPUI's test platform: keystrokes through the key bindings, typing through the input handler, the
//! mouse on what was laid out. (Its text system gives every char the same width.)

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Point, TestAppContext, VisualTestContext, Window, point, px,
};

use crate::completion::{CompletionItem, Completions, ref_pick, ref_typed};
use crate::{InputEvent, InputStyle, Keys, Selection, Submit, TextArea, TextInput};

/// Ctrl, or Cmd on a Mac: how the shortcuts are written here.
const MOD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

fn keys(s: &str) -> String {
    s.replace("mod-", &format!("{MOD}-"))
}

/// A focused field made by `make`, with the keys bound, and the events it sent.
fn open(
    cx: &mut TestAppContext,
    make: impl FnOnce(&mut Window, &mut Context<TextInput>) -> TextInput + 'static,
) -> (
    Entity<TextInput>,
    &mut VisualTestContext,
    Entity<Vec<InputEvent>>,
) {
    cx.update(crate::bind_keys);
    let (input, cx) = cx.add_window_view(make);
    let events = cx.new(|_| Vec::new());
    cx.update(|window, cx| {
        let events = events.clone();
        cx.subscribe(&input, move |_, e: &InputEvent, cx| {
            events.update(cx, |v, _| v.push(e.clone()));
        })
        .detach();
        let focus = input.read(cx).focus_handle_ref().clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    (input, cx, events)
}

fn field(
    cx: &mut TestAppContext,
) -> (
    Entity<TextInput>,
    &mut VisualTestContext,
    Entity<Vec<InputEvent>>,
) {
    open(cx, TextInput::new)
}

fn text(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> String {
    input.read_with(cx, |i, _| i.text())
}

fn selection(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> std::ops::Range<usize> {
    input.read_with(cx, |i, _| i.selection().range())
}

/// Where the char boundary at `offset` is drawn on the window, mid-row.
fn position(
    input: &Entity<TextInput>,
    offset: usize,
    cx: &mut VisualTestContext,
) -> Point<gpui::Pixels> {
    input.read_with(cx, |i, _| {
        let l = i.layout.as_ref().expect("the input was painted");
        l.bounds.origin - l.scroll + l.point_for(offset) + point(px(0.), l.line_height / 2.)
    })
}

fn click(input: &Entity<TextInput>, offset: usize, count: usize, cx: &mut VisualTestContext) {
    let p = position(input, offset, cx);
    cx.simulate_event(MouseDownEvent {
        position: p,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: count,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position: p,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: count,
    });
}

#[gpui::test]
fn typing_moving_and_deleting(cx: &mut TestAppContext) {
    let (input, cx, events) = field(cx);
    cx.simulate_input("hello world");
    assert_eq!(text(&input, cx), "hello world");
    cx.simulate_keystrokes("left left shift-left shift-left");
    assert_eq!(selection(&input, cx), 7..9);
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&input, cx), "hello wld");
    cx.simulate_keystrokes("home delete end backspace");
    assert_eq!(text(&input, cx), "ello wl");
    assert!(events.read_with(cx, |e, _| e.contains(&InputEvent::Changed)));
}

#[gpui::test]
fn word_motions_and_deletes(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("one two.three four");
    cx.simulate_keystrokes(&keys("mod-left mod-left"));
    assert_eq!(selection(&input, cx), 8..8);
    cx.simulate_keystrokes(&keys("mod-shift-right"));
    assert_eq!(selection(&input, cx), 8..13);
    cx.simulate_keystrokes(&keys("right mod-backspace"));
    assert_eq!(text(&input, cx), "one two. four");
    cx.simulate_keystrokes(&keys("mod-a"));
    assert_eq!(selection(&input, cx), 0..13);
}

#[gpui::test]
fn undo_takes_back_a_run_of_typing(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("left");
    cx.simulate_input("xy");
    assert_eq!(text(&input, cx), "abxyc");
    cx.simulate_keystrokes(&keys("mod-z"));
    assert_eq!(text(&input, cx), "abc");
    cx.simulate_keystrokes(&keys("mod-z"));
    assert_eq!(text(&input, cx), "");
    cx.simulate_keystrokes(&keys("mod-shift-z mod-shift-z"));
    assert_eq!(text(&input, cx), "abxyc");
    assert_eq!(selection(&input, cx), 4..4);
}

#[gpui::test]
fn clipboard(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("cut me");
    cx.simulate_keystrokes(&keys("shift-home mod-x"));
    assert_eq!(text(&input, cx), "");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("cut me")
    );
    cx.simulate_keystrokes(&keys("mod-v mod-v"));
    assert_eq!(text(&input, cx), "cut mecut me");
    cx.simulate_keystrokes(&keys("mod-a mod-c"));
    cx.write_to_clipboard(ClipboardItem::new_string("two\nlines".into()));
    cx.simulate_keystrokes(&keys("end mod-v"));
    // A field has no line breaks.
    assert_eq!(text(&input, cx), "cut mecut metwolines");
}

#[gpui::test]
fn a_password_field_does_not_copy(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| TextInput::new(w, cx).with_password(true));
    cx.simulate_input("secret");
    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    cx.simulate_keystrokes(&keys("mod-a mod-c mod-x"));
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("before")
    );
    assert_eq!(text(&input, cx), "secret");
    assert_eq!(input.read_with(cx, |i, _| i.display_text()), "••••••");
    // Word motions go to the ends.
    cx.simulate_keystrokes(&keys("end mod-left"));
    assert_eq!(selection(&input, cx), 0..0);
}

#[gpui::test]
fn enter_and_escape_as_the_owner_chooses(cx: &mut TestAppContext) {
    let (input, cx, events) = field(cx);
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    assert!(events.read_with(cx, |e, _| e.contains(&InputEvent::Submit(Submit::Enter))));
    assert_eq!(text(&input, cx), "x");

    let (area, cx, events) = open(cx, |w, cx| TextArea::new(w, cx).with_keys(Keys::composer()));
    cx.simulate_input("a");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("b");
    assert_eq!(text(&area, cx), "a\nb");
    cx.simulate_keystrokes("enter alt-enter");
    let got = events.read_with(cx, |e, _| e.clone());
    assert!(got.contains(&InputEvent::Submit(Submit::Enter)));
    assert!(got.contains(&InputEvent::Submit(Submit::AltEnter)));
    assert_eq!(text(&area, cx), "a\nb");
    area.update(cx, |a, _| {
        a.set_keys(Keys {
            escape: crate::EnterKey::Emit,
            ..Keys::area()
        })
    });
    cx.simulate_keystrokes("enter escape");
    assert_eq!(text(&area, cx), "a\nb\n");
    assert!(events.read_with(cx, |e, _| e.contains(&InputEvent::Escape)));
}

#[gpui::test]
fn max_length_disabled_and_read_only(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| TextInput::new(w, cx).with_max_len(Some(3)));
    cx.simulate_input("abcdef");
    assert_eq!(text(&input, cx), "abc");

    let (ro, cx, _) = open(cx, |w, cx| {
        TextInput::new(w, cx)
            .with_text("fixed")
            .with_read_only(true)
    });
    cx.simulate_input("x");
    cx.simulate_keystrokes(&keys("backspace mod-a mod-c"));
    assert_eq!(text(&ro, cx), "fixed");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("fixed")
    );

    let (off, cx, _) = open(cx, |w, cx| TextInput::new(w, cx).with_disabled(true));
    cx.simulate_input("x");
    assert_eq!(text(&off, cx), "");
    assert!(!cx.update(|window, cx| off.read(cx).is_focused(window)));
}

#[gpui::test]
fn the_input_method_composes_and_commits(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("A");
    input.update_in(cx, |i, window, cx| {
        i.replace_and_mark_text_in_range(None, "k", None, window, cx);
        i.replace_and_mark_text_in_range(None, "か", Some(1..1), window, cx);
        assert_eq!(i.marked_text_range(window, cx), Some(1..2));
        assert_eq!(
            i.text_for_range(0..2, &mut None, window, cx).as_deref(),
            Some("Aか")
        );
        i.replace_text_in_range(None, "漢", window, cx);
        assert_eq!(i.marked_text_range(window, cx), None);
        assert_eq!(
            i.selected_text_range(false, window, cx).unwrap().range,
            2..2
        );
    });
    assert_eq!(text(&input, cx), "A漢");
    cx.simulate_keystrokes(&keys("mod-z"));
    assert_eq!(text(&input, cx), "A");
}

#[gpui::test]
fn the_ime_asks_where_text_is(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("abcd");
    cx.run_until_parked();
    input.update_in(cx, |i, window, cx| {
        let bounds = i.layout.as_ref().unwrap().bounds;
        let r = i.bounds_for_range(1..3, bounds, window, cx).unwrap();
        assert!(r.size.width > px(0.));
        assert!(r.origin.x > bounds.origin.x);
        let mid = r.center();
        assert_eq!(i.character_index_for_point(mid, window, cx), Some(2));
    });
}

#[gpui::test]
fn clicks_select_a_word_then_a_line(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("say hello world");
    cx.run_until_parked();
    click(&input, 2, 1, cx);
    assert_eq!(selection(&input, cx), 2..2);
    click(&input, 6, 2, cx);
    assert_eq!(selection(&input, cx), 4..9);
    click(&input, 6, 3, cx);
    assert_eq!(selection(&input, cx), 0..15);
}

#[gpui::test]
fn dragging_selects(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("drag across this");
    cx.run_until_parked();
    let (from, to) = (position(&input, 2, cx), position(&input, 10, cx));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(selection(&input, cx), 2..10);
    assert!(input.read_with(cx, |i, _| !i.selection().reversed()));
    cx.simulate_mouse_down(to, MouseButton::Left, Modifiers::shift());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::shift());
}

#[gpui::test]
fn a_text_area_grows_to_its_greatest_height_then_scrolls(cx: &mut TestAppContext) {
    let style = InputStyle {
        min_lines: 1,
        max_height: Some(px(19.5 * 4. + 16. + 2.)),
        ..InputStyle::textarea()
    };
    let (area, cx, _) = open(cx, move |w, cx| TextArea::new(w, cx).with_style(style));
    let height = |cx: &mut VisualTestContext| {
        area.read_with(cx, |a, _| a.layout.as_ref().unwrap().bounds.size.height)
    };
    assert_eq!(height(cx), px(20.)); // 19.5, in whole pixels
    cx.simulate_input("1\n2\n3");
    cx.run_until_parked();
    assert_eq!(height(cx), px((19.5_f32 * 3.).round()));
    cx.simulate_input("\n4\n5\n6");
    cx.run_until_parked();
    assert_eq!(height(cx), px(19.5 * 4.));
    // The caret's row, the sixth, is in view.
    assert_eq!(area.read_with(cx, |a, _| a.scroll.y), px(19.5 * 2.));
    cx.simulate_keystrokes(&keys("mod-home"));
    cx.run_until_parked();
    assert_eq!(area.read_with(cx, |a, _| a.scroll.y), px(0.));
    // Up and Down go by rows, keeping to the x they started from.
    cx.simulate_keystrokes("down down");
    assert_eq!(selection(&area, cx), 4..4);
    cx.simulate_keystrokes("end shift-up");
    assert_eq!(selection(&area, cx), 3..5);
}

#[gpui::test]
fn soft_wrapped_rows(cx: &mut TestAppContext) {
    let (area, cx, _) = open(cx, |w, cx| {
        TextArea::new(w, cx).with_style(InputStyle {
            min_lines: 1,
            ..InputStyle::textarea()
        })
    });
    cx.simulate_input(&"word ".repeat(400));
    cx.simulate_keystrokes(&keys("mod-home"));
    cx.run_until_parked();
    let rows = area.read_with(cx, |a, _| a.layout.as_ref().unwrap().rows.clone());
    assert!(rows.len() > 1, "the text wraps");
    // End stays on the first row, before the space it wrapped at; Down goes to the second.
    cx.simulate_keystrokes("end");
    let end = selection(&area, cx).start;
    assert!(end < rows[1].start && end > 0);
    cx.simulate_keystrokes("home down");
    assert_eq!(selection(&area, cx), rows[1].start..rows[1].start);
}

#[gpui::test]
fn completions_open_at_the_at_and_pick(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| {
        TextArea::new(w, cx)
            .with_keys(Keys::composer())
            .with_completions(Box::new(|text, caret| {
                let (range, query) = ref_typed(text, caret)?;
                let items = ["HA-1", "HA-12", "HB"]
                    .into_iter()
                    .filter(|k| k.to_lowercase().starts_with(&query.to_lowercase()))
                    .map(|k| {
                        let (insert, _) = ref_pick(text, &range, k);
                        CompletionItem::new(k, format!("Task {k}"), insert)
                    })
                    .collect();
                Some(Completions {
                    range,
                    items,
                    title: None,
                    width: px(416.),
                    caret: None,
                    below_line: false,
                    name: None,
                    enter_breaks: false,
                })
            }))
    });
    cx.simulate_input("see @h");
    let open_items = |cx: &mut VisualTestContext| {
        input.read_with(cx, |i, _| {
            i.completions().map(|(c, lit)| (c.items.len(), lit))
        })
    };
    assert_eq!(open_items(cx), Some((3, 0)));
    cx.simulate_input("a");
    assert_eq!(open_items(cx), Some((2, 0)));
    cx.simulate_keystrokes("down down up");
    assert_eq!(open_items(cx), Some((2, 1)));
    // Enter picks rather than sends.
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&input, cx), "see HA-12 ");
    assert_eq!(selection(&input, cx), 10..10);
    assert_eq!(open_items(cx), None);
    // Escape closes it until the text changes.
    cx.simulate_input("@");
    assert_eq!(open_items(cx), Some((3, 0)));
    cx.simulate_keystrokes("escape");
    assert_eq!(open_items(cx), None);
    cx.simulate_keystrokes("left right");
    assert_eq!(open_items(cx), None);
    cx.simulate_input("H");
    assert_eq!(open_items(cx), Some((3, 0)));
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&input, cx), "see HA-12 HA-1 ");
    // A pick is undone on its own.
    cx.simulate_keystrokes(&keys("mod-z"));
    assert_eq!(text(&input, cx), "see HA-12 @H");
}

#[gpui::test]
fn the_owner_sets_and_selects(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    input.update(cx, |i, cx| {
        i.set_text("set by owner", cx);
        i.select(Selection::new(4, 6), cx);
    });
    assert_eq!(selection(&input, cx), 4..6);
    cx.simulate_input("XY");
    assert_eq!(text(&input, cx), "set XY owner");
    // A long line scrolls to keep the caret in view.
    cx.simulate_input(&"x".repeat(2000));
    cx.run_until_parked();
    assert!(input.read_with(cx, |i, _| i.scroll.x) > px(0.));
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    assert_eq!(input.read_with(cx, |i, _| i.scroll.x), px(0.));
}

#[gpui::test]
fn the_gallery_opens_its_completion(cx: &mut TestAppContext) {
    cx.update(crate::bind_keys);
    let (page, cx) = cx.add_window_view(|window, cx| {
        crate::gallery::InputsPage::new(crate::gallery::PageState::Completion, window, cx)
    });
    cx.run_until_parked();
    let open = page.read_with(cx, |p, cx| {
        p.input(3)
            .read(cx)
            .completions()
            .map(|(c, _)| c.items.len())
    });
    assert_eq!(open, Some(4));
}

gpui::actions!(host, [HostSubmit, HostClose]);

/// A dialog around a field, with its own Ctrl+Enter and Escape.
struct Host {
    input: Entity<TextInput>,
    got: Vec<&'static str>,
}

impl gpui::Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement};
        gpui::div()
            .key_context("Host")
            .on_action(cx.listener(|this, _: &HostSubmit, _, _| this.got.push("submit")))
            .on_action(cx.listener(|this, _: &HostClose, _, _| this.got.push("close")))
            .child(self.input.clone())
    }
}

#[gpui::test]
fn keys_the_field_leaves_reach_the_dialog(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::bind_keys(cx);
        cx.bind_keys([
            gpui::KeyBinding::new(keys("mod-enter").leak(), HostSubmit, Some("Host")),
            gpui::KeyBinding::new("escape", HostClose, Some("Host")),
        ]);
    });
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        input: cx.new(|cx| TextArea::new(window, cx)),
        got: Vec::new(),
    });
    cx.update(|window, cx| {
        let focus = host.read(cx).input.read(cx).focus_handle_ref().clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("a");
    cx.simulate_keystrokes(&keys("enter mod-enter escape"));
    let input = host.read_with(cx, |h, _| h.input.clone());
    assert_eq!(text(&input, cx), "a\n");
    assert_eq!(
        host.read_with(cx, |h, _| h.got.clone()),
        vec!["submit", "close"]
    );
}

#[test]
fn a_code_box_indents_as_the_quiz_card_does() {
    use crate::indented;
    // At the caret: two spaces.
    assert_eq!(indented("ab", 1, 1, false), Some(("a  b".into(), 3, 3)));
    // The selected lines, and back.
    let (t, s, e) = indented("a\nb", 0, 3, false).unwrap();
    assert_eq!((t.as_str(), s, e), ("  a\n  b", 2, 7));
    let (t, s, e) = indented(&t, s, e, true).unwrap();
    assert_eq!((t.as_str(), s, e), ("a\nb", 0, 3));
    // A tab, or one or two spaces, off.
    assert_eq!(indented("\tx", 1, 1, true).unwrap().0, "x");
    assert_eq!(indented(" x", 1, 1, true).unwrap().0, "x");
}

#[gpui::test]
fn tab_indents_a_code_box(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| TextArea::new(w, cx).with_tab_indent(true));
    cx.simulate_input("a");
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&input, cx), "a  ");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&input, cx), "a  ");
    input.update(cx, |i, cx| i.select(Selection::new(0, 3), cx));
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&input, cx), "  a  ");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&input, cx), "a  ");
}

#[gpui::test]
fn a_numbers_field_takes_a_number_and_follows_its_value(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| {
        TextInput::new(w, cx).with_a11y_attr("type", "number")
    });
    cx.simulate_input("$2a.");
    assert_eq!(text(&input, cx), "2.");
    // The same number stays as it's typed.
    input.update(cx, |i, cx| i.follow("2", cx));
    cx.simulate_input("50");
    input.update(cx, |i, cx| i.follow("2.5", cx));
    assert_eq!(text(&input, cx), "2.50");
    input.update(cx, |i, cx| i.follow("1", cx));
    assert_eq!(text(&input, cx), "1");
    // One the owner read no number in shows the value it has.
    input.update(cx, |i, cx| i.set_text("-", cx));
    input.update(cx, |i, cx| i.follow("1", cx));
    assert_eq!(text(&input, cx), "1");
}

#[gpui::test]
fn a_followed_value_is_not_an_edit(cx: &mut TestAppContext) {
    let (input, cx, events) = open(cx, |w, cx| TextInput::new(w, cx).with_text("zero"));
    let changes = |cx: &mut VisualTestContext| {
        events.read_with(cx, |e, _| {
            e.iter().filter(|e| **e == InputEvent::Changed).count()
        })
    };
    for v in ["one", "two"] {
        input.update(cx, |i, cx| i.follow(v, cx));
        assert_eq!(text(&input, cx), v);
    }
    // As the field holds it: a value it can't hold doesn't set it again at every look.
    input.update(cx, |i, cx| i.follow("tw\no", cx));
    cx.run_until_parked();
    assert_eq!(changes(cx), 0);
    cx.simulate_input("!");
    assert_eq!((text(&input, cx).as_str(), changes(cx)), ("two!", 1));
    // As the owner changes it, it's an edit.
    input.update(cx, |i, cx| i.set_text("TWO!", cx));
    cx.run_until_parked();
    assert_eq!(changes(cx), 2);
}

#[gpui::test]
fn an_edited_field_keeps_its_text_until_the_edit_is_put_back(cx: &mut TestAppContext) {
    let (input, cx, _) = open(cx, |w, cx| TextInput::new(w, cx).with_text("zero"));
    let follow = |v: &str, cx: &mut VisualTestContext| {
        input.update(cx, |i, cx| i.follow_unedited(v, cx));
        text(&input, cx)
    };
    for v in ["zero", "one", "two"] {
        assert_eq!(follow(v, cx), v);
    }
    cx.simulate_input("!");
    assert_eq!(follow("two", cx), "two!");
    assert_eq!(follow("three", cx), "two!");
    // Saved as it is, it follows again.
    assert_eq!(follow("two!", cx), "two!");
    assert_eq!(follow("four", cx), "four");
}
