//! A value that changes, and the futures that wait for it to: the client's counterpart of an atom. A UI follows one with
//! [`Observable::changes`] (huntaway-ui turns each change into a GPUI `notify`); the client's own loops wait with
//! [`Observable::wait_until`]. Everything is on one thread (the UI's), as atoms are.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use futures::Stream;

struct Inner<T> {
    value: RefCell<T>,
    version: Cell<u64>,
    wakers: RefCell<Vec<Waker>>,
}

/// A shared, observed value. Clones are the same value.
pub struct Observable<T> {
    inner: Rc<Inner<T>>,
}

impl<T> Clone for Observable<T> {
    fn clone(&self) -> Self {
        Observable {
            inner: self.inner.clone(),
        }
    }
}

impl<T: Default> Default for Observable<T> {
    fn default() -> Self {
        Observable::new(T::default())
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Observable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Observable")
            .field(&*self.inner.value.borrow())
            .finish()
    }
}

impl<T> Observable<T> {
    pub fn new(value: T) -> Self {
        Observable {
            inner: Rc::new(Inner {
                value: RefCell::new(value),
                version: Cell::new(0),
                wakers: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Reads the value without copying it.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.inner.value.borrow())
    }

    /// How many times it has changed.
    pub fn version(&self) -> u64 {
        self.inner.version.get()
    }

    /// Replaces the value, and wakes what waits on it.
    pub fn set(&self, value: T) {
        *self.inner.value.borrow_mut() = value;
        self.changed();
    }

    /// Changes the value in place; `f` says whether it changed anything (only then is it a change).
    pub fn update(&self, f: impl FnOnce(&mut T) -> bool) {
        let changed = f(&mut self.inner.value.borrow_mut());
        if changed {
            self.changed();
        }
    }

    fn changed(&self) {
        self.inner.version.set(self.inner.version.get() + 1);
        let wakers = std::mem::take(&mut *self.inner.wakers.borrow_mut());
        for w in wakers {
            w.wake();
        }
    }

    fn park(&self, cx: &Context<'_>) {
        let mut wakers = self.inner.wakers.borrow_mut();
        if !wakers.iter().any(|w| w.will_wake(cx.waker())) {
            wakers.push(cx.waker().clone());
        }
    }

    /// A stream that yields once for every change after now (several changes between two polls are one).
    pub fn changes(&self) -> Changes<T> {
        Changes {
            of: self.clone(),
            seen: self.version(),
        }
    }

    /// Resolves with what `f` picks from the value once it picks something (at once if it does now).
    pub fn wait_until<R, F: FnMut(&T) -> Option<R>>(&self, f: F) -> WaitUntil<T, F> {
        WaitUntil {
            of: self.clone(),
            f: Box::new(f),
        }
    }
}

impl<T: Clone> Observable<T> {
    pub fn get(&self) -> T {
        self.inner.value.borrow().clone()
    }
}

impl<T: PartialEq> Observable<T> {
    /// Sets the value unless it is equal to what it is.
    pub fn set_if_changed(&self, value: T) {
        if *self.inner.value.borrow() != value {
            self.set(value);
        }
    }
}

/// See [`Observable::changes`].
pub struct Changes<T> {
    of: Observable<T>,
    seen: u64,
}

impl<T> Stream for Changes<T> {
    type Item = ();

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<()>> {
        let now = self.of.version();
        if now != self.seen {
            self.seen = now;
            return Poll::Ready(Some(()));
        }
        self.of.park(cx);
        Poll::Pending
    }
}

/// See [`Observable::wait_until`].
pub struct WaitUntil<T, F> {
    of: Observable<T>,
    // Boxed, so the future is `Unpin` whatever `f` is.
    f: Box<F>,
}

impl<T, R, F: FnMut(&T) -> Option<R>> Future for WaitUntil<T, F> {
    type Output = R;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<R> {
        let this = &mut *self;
        if let Some(r) = this.of.with(&mut *this.f) {
            return Poll::Ready(r);
        }
        this.of.park(cx);
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;

    #[test]
    fn waits_for_a_change_and_coalesces_them() {
        let mut pool = LocalPool::new();
        let n = Observable::new(0);
        let seen = Rc::new(Cell::new(0));
        let (n2, seen2) = (n.clone(), seen.clone());
        pool.spawner()
            .spawn_local(async move {
                let mut changes = n2.changes();
                while changes.next().await.is_some() {
                    seen2.set(seen2.get() + 1);
                }
            })
            .unwrap();
        pool.run_until_stalled();
        assert_eq!(seen.get(), 0);
        n.set(1);
        n.set(2);
        pool.run_until_stalled();
        assert_eq!(seen.get(), 1);
        n.update(|_| false);
        pool.run_until_stalled();
        assert_eq!(seen.get(), 1);
        n.set_if_changed(2);
        n.set_if_changed(3);
        pool.run_until_stalled();
        assert_eq!(seen.get(), 2);
    }

    #[test]
    fn wait_until_resolves_with_what_it_picks() {
        let mut pool = LocalPool::new();
        let n = Observable::new(0);
        let got = Rc::new(Cell::new(None));
        let (n2, got2) = (n.clone(), got.clone());
        pool.spawner()
            .spawn_local(async move {
                let v = n2.wait_until(|v| (*v > 1).then_some(*v * 10)).await;
                got2.set(Some(v));
            })
            .unwrap();
        n.set(1);
        pool.run_until_stalled();
        assert_eq!(got.get(), None);
        n.set(5);
        pool.run_until_stalled();
        assert_eq!(got.get(), Some(50));
    }
}
