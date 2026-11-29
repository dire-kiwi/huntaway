//! The board (packages/client/src/board): one host's, folded from its `board.watch` stream ([`host`]); the subscription
//! that keeps it ([`watch`]); every host's merged into what the views read ([`merge`]); and the changes shown before
//! the host's event for them comes ([`optimistic`]).
//!
//! Objects are shared (`Arc`) and an object that didn't change keeps its identity through every fold and merge, so a
//! view can tell what changed with `Arc::ptr_eq`, as the React app's selectors do with `===`.

pub mod host;
pub mod merge;
pub mod optimistic;
pub mod watch;

pub use host::{HostBoard, PluginEventState, RestartState, apply_board_event};
pub use merge::{Board, HostItem, HostPart, merge_boards, sort_projects};
pub use optimistic::{
    Marks, PendingMarks, PendingMove, with_marks, with_patch, with_pending_marks,
};
pub use watch::{FIRST_BACKOFF, MOST_BACKOFF, watch_board};

use std::sync::Arc;

/// `next`, or `prev` when it is equal, so an unchanged object keeps its identity.
pub(crate) fn keep<T: PartialEq>(prev: Option<&Arc<T>>, next: T) -> Arc<T> {
    match prev {
        Some(p) if **p == next => p.clone(),
        _ => Arc::new(next),
    }
}

/// `next`, or `prev` when every element is the same object in the same place.
pub(crate) fn keep_list<T>(prev: &Arc<Vec<Arc<T>>>, next: Vec<Arc<T>>) -> Arc<Vec<Arc<T>>> {
    if prev.len() == next.len() && prev.iter().zip(&next).all(|(a, b)| Arc::ptr_eq(a, b)) {
        prev.clone()
    } else {
        Arc::new(next)
    }
}
