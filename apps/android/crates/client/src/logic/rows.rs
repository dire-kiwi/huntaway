//! The rows of a list that changes, each with the version it last changed in: what draws a row is kept until the row's
//! version is another.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ThreadView;

/// The next list's version. No two lists of the app share one: what a list's rows drew is kept for a while after it is
/// gone, and must not pass for the same rows when the list is made again.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A row that can tell whether another draws the very same thing.
pub trait Drawn {
    fn same(&self, other: &Self) -> bool;
}

#[derive(Clone, Debug)]
pub struct Rows<R> {
    pub rows: Vec<(R, u64)>,
    /// Another one whenever any row is.
    pub version: u64,
}

impl<R: Drawn> Rows<R> {
    /// `rows` after `was`. Those that draw what they drew keep their version.
    pub fn next(rows: Vec<R>, was: Option<&Self>) -> Self {
        let version = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut rows: Vec<(R, u64)> = rows.into_iter().map(|r| (r, version)).collect();
        if let Some(was) = was {
            // Threads change at their foot, and grow at their top when older items load: what is in between is new.
            let keep = |(new, old): (&mut (R, u64), &(R, u64))| {
                let same = new.0.same(&old.0);
                if same {
                    new.1 = old.1;
                }
                same
            };
            let head = rows.iter_mut().zip(&was.rows).map(keep).take_while(|same| *same).count();
            let _tail = rows[head..].iter_mut().rev().zip(was.rows[head..].iter().rev()).map(keep).take_while(|same| *same).count();
        }
        Self { rows, version }
    }
}

/// Whether both hold the very same items and requests.
pub fn same_thread(a: &ThreadView, b: &ThreadView) -> bool {
    fn same<T>(a: &[Arc<T>], b: &[Arc<T>]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
    }
    same(&a.items, &b.items) && same(&a.requests, &b.requests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct R(&'static str);

    impl Drawn for R {
        fn same(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    fn versions(rows: &Rows<R>) -> Vec<u64> {
        rows.rows.iter().map(|r| r.1).collect()
    }

    #[test]
    fn a_row_keeps_its_version_until_it_draws_something_else() {
        let first = Rows::next(vec![R("a"), R("b"), R("c")], None);
        let one = first.version;
        assert_eq!(versions(&first), [one; 3]);
        let grown = Rows::next(vec![R("a"), R("b"), R("c+"), R("d")], Some(&first));
        let two = grown.version;
        assert_eq!(versions(&grown), [one, one, two, two]);
        let older = Rows::next(vec![R("z"), R("a"), R("b"), R("c+"), R("d")], Some(&grown));
        assert_eq!(versions(&older), [older.version, one, one, two, two], "older rows leave the ones under them alone");
        let again = Rows::next(vec![R("a")], None);
        assert!([one, two, older.version].iter().all(|v| *v != again.version), "a list made again draws anew");
    }
}
