//! What a dialog would lose if it closed (ui/Modal.tsx's `hasDraft`): its text fields changed since each first had the
//! keyboard, and what a view marks as unsaved (`data-draft`).
//!
//! A field (huntaway-editor's `TextInput`) keeps its [`Draft`] up to date; a dialog (huntaway-widgets' `Modal`) asks
//! [`within`] its own focus handle, so only what's drawn in it counts, as only its DOM does on the React page. Neither
//! crate knows the other.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gpui::{FocusHandle, WeakFocusHandle, Window};

struct Entry {
    focus: WeakFocusHandle,
    unsaved: Weak<Cell<bool>>,
}

thread_local! {
    static DRAFTS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// Whether one field (found by its focus handle) holds something unsaved; gone when dropped.
pub struct Draft(Rc<Cell<bool>>);

impl Draft {
    pub fn new(focus: &FocusHandle) -> Self {
        let unsaved = Rc::new(Cell::new(false));
        DRAFTS.with_borrow_mut(|d| {
            d.retain(|e| e.unsaved.strong_count() > 0);
            d.push(Entry {
                focus: focus.downgrade(),
                unsaved: Rc::downgrade(&unsaved),
            });
        });
        Self(unsaved)
    }

    pub fn set(&self, unsaved: bool) {
        self.0.set(unsaved);
    }
}

/// Whether something drawn inside `focus` (a dialog's) holds something unsaved.
pub fn within(focus: &FocusHandle, window: &Window) -> bool {
    DRAFTS.with_borrow(|d| {
        d.iter().any(|e| {
            e.unsaved.upgrade().is_some_and(|u| u.get())
                && e.focus
                    .upgrade()
                    .is_some_and(|f| focus.contains(&f, window))
        })
    })
}
