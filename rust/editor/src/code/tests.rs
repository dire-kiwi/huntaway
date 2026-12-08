//! The code editor under GPUI's test platform: typing through the input handler and the keys through the bindings, as
//! Monaco types (rust/editor/parity/code-editor.mjs checks the same against Monaco in a browser).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AnyView, App, AppContext as _, Entity, Task, TestAppContext, VisualTestContext};

use super::{CodeEditor, CodeEvent, Diagnostic, Features, Severity};
use crate::{CompletionItem, Selection};

fn open<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    lang: &str,
) -> (
    Entity<CodeEditor>,
    &'a mut VisualTestContext,
    Entity<Vec<CodeEvent>>,
) {
    cx.update(|cx| {
        crate::bind_keys(cx);
        super::bind_code_keys(cx);
    });
    let (text, lang) = (text.to_owned(), lang.to_owned());
    let (editor, cx) =
        cx.add_window_view(move |window, cx| CodeEditor::new(&text, &lang, window, cx));
    let events = cx.new(|_| Vec::new());
    cx.update(|window, cx| {
        let events = events.clone();
        cx.subscribe(&editor, move |_, e: &CodeEvent, cx| {
            events.update(cx, |v, _| v.push(e.clone()));
        })
        .detach();
        let focus = editor.read(cx).focus_handle_ref().clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    (editor, cx, events)
}

fn text(e: &Entity<CodeEditor>, cx: &mut VisualTestContext) -> String {
    e.read_with(cx, |e, _| e.text())
}

fn caret_at(e: &Entity<CodeEditor>, at: usize, cx: &mut VisualTestContext) {
    e.update(cx, |e, cx| e.select(Selection::caret(at), cx));
}

#[gpui::test]
fn typing_closes_brackets_and_indents(cx: &mut TestAppContext) {
    let (e, cx, events) = open(cx, "int add(int a) {\n    return a;\n}\n", "c");
    // At the end of `    return a;`.
    caret_at(&e, 30, cx);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("if (a");
    cx.simulate_input(")");
    cx.simulate_input(" {");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("puts(\"x");
    cx.simulate_input("\"");
    cx.simulate_input(")");
    cx.simulate_input(";");
    assert_eq!(
        text(&e, cx),
        "int add(int a) {\n    return a;\n    if (a) {\n        puts(\"x\");\n    }\n}\n"
    );
    // Typed, so the owner keeps it.
    assert!(
        events
            .read_with(cx, |v, _| v.clone())
            .contains(&CodeEvent::Changed { typed: true })
    );
}

#[gpui::test]
fn tab_shift_tab_home_and_backspace(cx: &mut TestAppContext) {
    let (e, cx, _) = open(cx, "a\n  b\n", "typescript");
    // Two spaces of indentation detected: Tab puts two.
    caret_at(&e, 0, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&e, cx), "  a\n  b\n");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&e, cx), "a\n  b\n");
    // Home goes to the line's first character, then its start.
    caret_at(&e, 5, cx);
    cx.simulate_keystrokes("home");
    assert_eq!(e.read_with(cx, |e, _| e.selection().head), 4);
    cx.simulate_keystrokes("home");
    assert_eq!(e.read_with(cx, |e, _| e.selection().head), 2);
    // A pair closed for it goes with Backspace.
    caret_at(&e, 1, cx);
    cx.simulate_input("(");
    assert_eq!(text(&e, cx), "a()\n  b\n");
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&e, cx), "a\n  b\n");
    // Undo takes it all back.
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z cmd-z cmd-z cmd-z cmd-z"
    } else {
        "ctrl-z ctrl-z ctrl-z ctrl-z ctrl-z"
    });
    assert_eq!(text(&e, cx), "a\n  b\n");
}

#[gpui::test]
fn read_only_and_set_text(cx: &mut TestAppContext) {
    let (e, cx, events) = open(cx, "x", "c");
    e.update(cx, |e, cx| e.set_read_only(true, cx));
    caret_at(&e, 1, cx);
    cx.simulate_input("y");
    assert_eq!(text(&e, cx), "x");
    events.update(cx, |v, _| v.clear());
    e.update(cx, |e, cx| e.set_text("z\n", cx));
    assert_eq!(text(&e, cx), "z\n");
    // Put in by the owner: not typing.
    assert_eq!(
        events.read_with(cx, |v, _| v.clone()),
        vec![CodeEvent::Changed { typed: false }]
    );
}

#[gpui::test]
fn find_lights_the_matches(cx: &mut TestAppContext) {
    let (e, cx, _) = open(cx, "add add\nADD", "c");
    let find = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    cx.simulate_keystrokes(find);
    cx.simulate_input("add");
    cx.run_until_parked();
    assert_eq!(e.read_with(cx, |e, _| e.find_matches()), Some(3));
    cx.simulate_keystrokes("enter");
    assert_eq!(e.read_with(cx, |e, _| e.selection().range()), 4..7);
    cx.simulate_keystrokes("escape");
    assert_eq!(e.read_with(cx, |e, _| e.find_matches()), None);
}

/// A language server played by the test: completions offered, a hover and a definition asked for.
struct Fake {
    asked: Rc<RefCell<Vec<String>>>,
}

impl Features for Fake {
    fn hover(&self, _: &str, offset: usize, cx: &mut App) -> Task<Option<AnyView>> {
        self.asked.borrow_mut().push(format!("hover {offset}"));
        let v: AnyView = cx.new(|_| gpui::Empty).into();
        Task::ready(Some(v))
    }
    fn completions(
        &self,
        _: &str,
        offset: usize,
        trigger: Option<char>,
        _: &mut App,
    ) -> Task<Vec<CompletionItem>> {
        self.asked
            .borrow_mut()
            .push(format!("complete {offset} {trigger:?}"));
        Task::ready(vec![
            CompletionItem::new("printf", "", "printf"),
            CompletionItem::new("puts", "", "puts"),
        ])
    }
    fn definition(&self, _: &str, offset: usize, _: &mut gpui::Window, _: &mut App) {
        self.asked.borrow_mut().push(format!("definition {offset}"));
    }
}

#[gpui::test]
fn completions_narrow_as_typed_and_pick(cx: &mut TestAppContext) {
    let (e, cx, _) = open(cx, "", "c");
    let asked = Rc::new(RefCell::new(Vec::new()));
    e.update(cx, |e, _| {
        e.set_features(Some(Rc::new(Fake {
            asked: asked.clone(),
        })))
    });
    cx.simulate_input("p");
    cx.run_until_parked();
    assert_eq!(
        e.read_with(cx, |e, _| e.completion_items().map(|i| i.len())),
        Some(2)
    );
    cx.simulate_input("u");
    cx.run_until_parked();
    assert_eq!(
        e.read_with(cx, |e, _| e.completion_items().map(|i| i.len())),
        Some(1)
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&e, cx), "puts");
    cx.simulate_keystrokes("f12");
    assert_eq!(
        asked.borrow().clone(),
        vec!["complete 1 None", "definition 4"]
    );
    // Diagnostics are the owner's to give.
    e.update(cx, |e, cx| {
        e.set_diagnostics(
            vec![Diagnostic {
                range: 0..4,
                severity: Severity::Error,
                message: "unknown".into(),
                source: None,
            }],
            cx,
        )
    });
    assert_eq!(e.read_with(cx, |e, _| e.diagnostics().len()), 1);
}

/// The mouse moves over a line changed since it was painted, before it's painted again.
#[gpui::test]
fn the_text_under_the_mouse_is_the_text_there_now(cx: &mut TestAppContext) {
    let (e, cx, _) = open(cx, "a long line of text\n", "c");
    e.update(cx, |e, cx| {
        let layout = e.layout.as_ref().expect("painted");
        let x = layout.bounds.left() + layout.text_left + layout.char_width * 15.5;
        let p = gpui::point(
            x,
            layout.bounds.top() + layout.padding + layout.line_height / 2.,
        );
        assert_eq!(layout.text_offset_at(&e.buffer, p), Some(15));
        e.set_text("é\n", cx);
        let layout = e.layout.as_ref().expect("painted");
        assert_eq!(layout.text_offset_at(&e.buffer, p), None);
        e.set_text("日本語の文章です\n", cx);
        let layout = e.layout.as_ref().expect("painted");
        let at = layout.text_offset_at(&e.buffer, p).expect("over it");
        assert!(e.text().is_char_boundary(at));
    });
}
