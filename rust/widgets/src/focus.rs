//! Tab and Shift+Tab, as a browser moves the keyboard's focus: through the window's tab stops in order
//! ([`tab_navigation`] on a window's root), and round a dialog's alone while it's open ([`trap`]).

use gpui::{App, FocusHandle, InteractiveElement, StatefulInteractiveElement, Window, actions};

use crate::controls::focus_ring;

actions!(widgets, [FocusNext, FocusPrev]);

/// Moves the focus on to the next (or previous) tab stop, as the browser's Tab does: put on a window's root view.
pub fn tab_navigation<E: InteractiveElement>(el: E) -> E {
    el.on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
        .on_action(|_: &FocusPrev, window, cx| window.focus_prev(cx))
}

/// Moves the focus to the next (`forward`) or previous tab stop inside `within`, round to its first (or last) past
/// its end: the window's tab order, with the stops outside it skipped.
pub fn cycle(within: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let start = window.focused(cx);
    // At most once round the window's tab stops.
    for _ in 0..512 {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let now = window.focused(cx);
        if now
            .as_ref()
            .is_some_and(|f| f != within && within.contains(f, window))
        {
            return;
        }
        if now == start {
            return;
        }
    }
}

/// The focus of a button drawn by hand (an element with an id and `on_click`), as a `<button>` has it: a press gives it
/// the focus, with no ring, Tab stops at it, with one, and Enter and Space press it.
pub fn button<E: StatefulInteractiveElement>(el: E) -> E {
    el.tab_index(0).focus_visible(focus_ring)
}

/// Keeps Tab and Shift+Tab inside `within`'s element: put on a dialog's box (Modal.tsx's Tab handling).
pub fn trap<E: InteractiveElement>(el: E, within: &FocusHandle) -> E {
    let next = within.clone();
    let prev = within.clone();
    el.on_action(move |_: &FocusNext, window, cx| {
        cx.stop_propagation();
        cycle(&next, true, window, cx);
    })
    .on_action(move |_: &FocusPrev, window, cx| {
        cx.stop_propagation();
        cycle(&prev, false, window, cx);
    })
}
