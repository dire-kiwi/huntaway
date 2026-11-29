//! The primitives' keyboard and focus, as the React ones have them (Select.tsx, ContextMenu.tsx, Modal.tsx): driven by
//! keystrokes in GPUI's test platform, and checked by what they pick and where the focus is.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, Entity, FocusHandle, IntoElement, Modifiers, Render, SharedString, TestAppContext,
    VisualTestContext, Window, div, point, prelude::*, px,
};
use huntaway_widgets::controls::Button;
use huntaway_widgets::menu::{ContextMenu, MenuClosed, MenuItem};
use huntaway_widgets::modal::Modal;
use huntaway_widgets::select::{Select, SelectOption};

type Log = Rc<RefCell<Vec<String>>>;

fn init(cx: &mut TestAppContext) {
    cx.update(huntaway_widgets::init);
}

struct SelectHarness {
    value: SharedString,
    log: Log,
}

impl Render for SelectHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let log = self.log.clone();
        div().size_full().child(
            Select::new(
                "fruit",
                self.value.clone(),
                vec![
                    SelectOption::new("apple", "Apple"),
                    SelectOption::new("banana", "Banana").disabled(),
                    SelectOption::new("cherry", "Cherry"),
                    SelectOption::new("cranberry", "Cranberry"),
                ],
            )
            .on_change(move |v, _, cx| {
                log.borrow_mut().push(v.to_string());
                let v = v.clone();
                this.update(cx, |h, cx| {
                    h.value = v;
                    cx.notify();
                });
            })
            .w(px(200.))
            .h(px(32.)),
        )
    }
}

fn select(cx: &mut TestAppContext) -> (Log, &mut VisualTestContext) {
    init(cx);
    let log: Log = Rc::default();
    let l = log.clone();
    let (_, cx) = cx.add_window_view(|_, _| SelectHarness {
        value: "apple".into(),
        log: l,
    });
    // A click on the button opens the list and focuses the button.
    cx.simulate_click(point(px(20.), px(16.)), Modifiers::none());
    cx.run_until_parked();
    (log, cx)
}

#[gpui::test]
fn select_arrows_skip_disabled_options_and_enter_picks(cx: &mut TestAppContext) {
    let (log, cx) = select(cx);
    cx.simulate_keystrokes("down enter");
    assert_eq!(*log.borrow(), ["cherry"]);
    // Closed, Enter opens it again (picking nothing), End goes to the last, Space picks it.
    cx.simulate_keystrokes("enter end space");
    assert_eq!(*log.borrow(), ["cherry", "cranberry"]);
    // Home goes to the first that can be picked.
    cx.simulate_keystrokes("down home enter");
    assert_eq!(*log.borrow(), ["cherry", "cranberry", "apple"]);
}

#[gpui::test]
fn select_escape_closes_without_picking(cx: &mut TestAppContext) {
    let (log, cx) = select(cx);
    cx.simulate_keystrokes("down escape");
    assert!(log.borrow().is_empty());
    // Closed: Enter opens it on the picked option, and Enter picks that, which changes nothing.
    cx.simulate_keystrokes("enter enter");
    assert!(log.borrow().is_empty());
}

#[gpui::test]
fn select_typing_finds_an_option(cx: &mut TestAppContext) {
    let (log, cx) = select(cx);
    cx.simulate_keystrokes("escape");
    // Closed, typing picks: "c" the first option starting with it, "c" again the next.
    cx.simulate_keystrokes("c");
    assert_eq!(*log.borrow(), ["cherry"]);
    cx.simulate_keystrokes("c");
    assert_eq!(*log.borrow(), ["cherry", "cranberry"]);
}

struct MenuHarness {
    menu: Option<Entity<ContextMenu>>,
    closed: usize,
}

impl Render for MenuHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.menu.as_ref().map(|m| ContextMenu::overlay(m, cx)))
    }
}

fn menu(cx: &mut TestAppContext) -> (Log, Entity<MenuHarness>, &mut VisualTestContext) {
    init(cx);
    let log: Log = Rc::default();
    let item = |label: &'static str| {
        let log = log.clone();
        MenuItem::new(label).on_select(move |_, _| log.borrow_mut().push(label.to_string()))
    };
    let items = vec![
        MenuItem::new("Move to").submenu(vec![
            item("To do"),
            item("In progress").checked(true),
            item("In review"),
        ]),
        item("Copy link"),
        item("Rename"),
        item("Delete").divider().danger(),
    ];
    let (harness, cx) = cx.add_window_view(move |window, cx| {
        let menu = cx.new(|cx| ContextMenu::new(point(px(10.), px(10.)), None, items, window, cx));
        cx.subscribe(&menu, |h: &mut MenuHarness, _, _: &MenuClosed, cx| {
            h.menu = None;
            h.closed += 1;
            cx.notify();
        })
        .detach();
        MenuHarness {
            menu: Some(menu),
            closed: 0,
        }
    });
    cx.run_until_parked();
    (log, harness, cx)
}

#[gpui::test]
fn menu_arrows_move_and_enter_picks(cx: &mut TestAppContext) {
    let (log, harness, cx) = menu(cx);
    // The focus starts on the first item; Down twice is Rename.
    cx.simulate_keystrokes("down down enter");
    assert_eq!(*log.borrow(), ["Rename"]);
    cx.read(|cx| assert_eq!(harness.read(cx).closed, 1));
}

#[gpui::test]
fn menu_wraps_round_and_end_and_home(cx: &mut TestAppContext) {
    let (log, _, cx) = menu(cx);
    // Up from the first is the last; Home the first, End the last.
    cx.simulate_keystrokes("up home end enter");
    assert_eq!(*log.borrow(), ["Delete"]);
}

#[gpui::test]
fn menu_right_opens_a_submenu_on_its_checked_item(cx: &mut TestAppContext) {
    let (log, _, cx) = menu(cx);
    cx.simulate_keystrokes("right down enter");
    assert_eq!(*log.borrow(), ["In review"]);
}

#[gpui::test]
fn menu_left_goes_back_from_a_submenu(cx: &mut TestAppContext) {
    let (log, _, cx) = menu(cx);
    cx.simulate_keystrokes("right left down enter");
    assert_eq!(*log.borrow(), ["Copy link"]);
}

#[gpui::test]
fn menu_escape_closes_without_picking(cx: &mut TestAppContext) {
    let (log, harness, cx) = menu(cx);
    cx.simulate_keystrokes("escape");
    assert!(log.borrow().is_empty());
    cx.read(|cx| assert_eq!(harness.read(cx).closed, 1));
}

struct ModalHarness {
    /// The page's own focus, as a window's root view has it, which had it before the dialog opened.
    root: FocusHandle,
    open: bool,
    outside: FocusHandle,
    closes: usize,
    submits: usize,
}

impl Render for ModalHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let submit = this.clone();
        huntaway_widgets::focus::tab_navigation(
            div()
                .size_full()
                .track_focus(&self.root)
                .child(
                    div()
                        .id("outside")
                        .track_focus(&self.outside)
                        .tab_index(0)
                        .child("Outside"),
                )
                .when(self.open, |d| {
                    d.child(
                        Modal::new("modal", "A dialog", move |_, cx| {
                            this.update(cx, |h, cx| {
                                h.closes += 1;
                                h.open = false;
                                cx.notify();
                            })
                        })
                        .on_submit(move |_, cx| submit.update(cx, |h, _| h.submits += 1))
                        .child(Button::new("one").label("One"))
                        .child(Button::new("two").label("Two")),
                    )
                }),
        )
    }
}

#[gpui::test]
fn modal_keeps_tab_inside_and_escape_closes(cx: &mut TestAppContext) {
    init(cx);
    let (harness, cx) = cx.add_window_view(|window, cx| ModalHarness {
        root: {
            let root = cx.focus_handle();
            window.focus(&root, cx);
            root
        },
        open: true,
        outside: cx.focus_handle().tab_stop(true),
        closes: 0,
        submits: 0,
    });
    cx.run_until_parked();
    let outside = cx.read(|cx| harness.read(cx).outside.clone());
    // The focus went into the dialog as it opened; Tab and Shift+Tab go round its buttons, never outside it.
    for keys in [
        "tab",
        "tab",
        "tab",
        "tab",
        "shift-tab",
        "shift-tab",
        "shift-tab",
        "shift-tab",
    ] {
        cx.simulate_keystrokes(keys);
        cx.update(|window, _| assert!(!outside.is_focused(window), "{keys} left the dialog"));
        cx.update(|window, cx| assert!(window.focused(cx).is_some(), "{keys}: nothing focused"));
    }
    cx.simulate_keystrokes("ctrl-enter");
    cx.read(|cx| assert_eq!(harness.read(cx).submits, 1));
    cx.simulate_keystrokes("escape");
    cx.read(|cx| assert_eq!(harness.read(cx).closes, 1));
    // Closed, the focus is back on the page, and Tab reaches its first stop.
    cx.update(|window, cx| assert!(harness.read(cx).root.is_focused(window)));
    cx.simulate_keystrokes("tab");
    cx.update(|window, _| assert!(outside.is_focused(window)));
}
