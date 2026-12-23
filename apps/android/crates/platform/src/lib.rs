//! What Rune has no part for on a phone: web views over its surface ([`web`]) and speech recognition ([`dictation`]).
//!
//! Both go over one narrow bridge to `nz.huntaway.rune.Bridge` (android/src): a named command with a number and a text
//! each way. Commands are sent from the UI thread; what comes back is queued here from any thread, wakes the app
//! ([`wake_with`]) and is read by its poll. Off Android nothing is there to answer and everything says so.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock, PoisonError};

pub mod dictation;
pub mod web;

#[cfg(target_os = "android")]
mod jni;

/// Something Kotlin told us.
#[derive(Debug, PartialEq, Eq)]
struct Event {
    what: String,
    id: i64,
    text: String,
}

/// More than a person could make happen between two frames: what a page sends past it is dropped.
const MOST_WAITING: usize = 1024;

struct Inbox(Mutex<VecDeque<Event>>);

impl Inbox {
    const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    fn put(&self, event: Event) {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.len() < MOST_WAITING {
            waiting.push_back(event);
        }
    }

    fn take(&self) -> VecDeque<Event> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

static WEB: Inbox = Inbox::new();
static DICTATION: Inbox = Inbox::new();
static NAME: OnceLock<String> = OnceLock::new();
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Has `wake` called whenever there is something new for a poll to take.
pub fn wake_with(wake: impl Fn() + Send + Sync + 'static) {
    let _again = WAKE.set(Box::new(wake));
}

/// What its owner calls this phone, which is what the board lists it as.
pub fn device_name() -> &'static str {
    NAME.get().map_or("Phone", String::as_str)
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn arrived(event: Event) {
    if event.what == "phone.name" {
        let _again = NAME.set(event.text);
        return;
    }
    if event.what.starts_with("dictation.") { &DICTATION } else { &WEB }.put(event);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// Sends a command to Kotlin. False when there is none to send it to.
fn send(what: &str, id: i64, text: &str) -> bool {
    #[cfg(target_os = "android")]
    return jni::send(what, id, text);
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(test)]
        tests::SENT.with_borrow_mut(|sent| sent.push(format!("{what} {id} {text}").trim_end().to_owned()));
        let _nobody = (what, id, text);
        false
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    thread_local! {
        pub static SENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
}
