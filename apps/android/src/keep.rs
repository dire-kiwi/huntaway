//! What the phone keeps between launches: the board's link and the picked profile, as one secret in the system's store.
//!
//! The store can take a while, so nothing here runs on the UI thread.

use std::sync::{Mutex, MutexGuard, PoisonError};

use huntaway_client::BoardLink;
use rune::credentials::Credentials;
use rune::task;
use serde_json::{Value, json};

const SERVICE: &str = "nz.dire.huntaway.board";
const ACCOUNT: &str = "phone";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub link: Option<BoardLink>,
    pub profile: Option<String>,
}

/// The newest thing to keep, and the lock its writer holds: two saves in a row leave the second, whichever thread is quicker.
static NEWEST: Mutex<Option<Kept>> = Mutex::new(None);
static WRITING: Mutex<()> = Mutex::new(());

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads what was kept and hands it to `then`, on another thread.
pub fn read(then: impl FnOnce(Kept) + Send + 'static) {
    let _started = task::spawn("kept-read", move || then(Credentials::system().read(SERVICE).ok().flatten().map_or_else(Kept::default, |c| parse(c.secret()))));
}

pub fn write(kept: Kept) {
    *lock(&NEWEST) = Some(kept);
    let _started = task::spawn("kept-write", || {
        let _writing = lock(&WRITING);
        let Some(kept) = lock(&NEWEST).take() else { return };
        let store = Credentials::system();
        // A phone that can't keep the link asks for it again at the next launch.
        let _kept = if kept == Kept::default() { store.delete(SERVICE).map(|_| ()) } else { store.write(SERVICE, ACCOUNT, said(&kept).as_bytes()) };
    });
}

fn said(kept: &Kept) -> String {
    let link = kept.link.as_ref().map(|l| json!({ "url": l.url, "token": l.token }));
    json!({ "link": link, "profile": kept.profile }).to_string()
}

fn parse(secret: &[u8]) -> Kept {
    let said: Value = serde_json::from_slice(secret).unwrap_or_default();
    let text = |v: &Value| v.as_str().map(str::to_owned);
    let link = &said["link"];
    Kept { link: text(&link["url"]).zip(text(&link["token"])).map(|(url, token)| BoardLink { url, token }), profile: text(&said["profile"]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_what_it_wrote_and_nothing_from_rubbish() {
        let kept = Kept { link: Some(BoardLink { url: "http://10.0.0.2:7879".into(), token: "a\"b".into() }), profile: Some("Work".into()) };
        assert_eq!(parse(said(&kept).as_bytes()), kept);
        assert_eq!(parse(said(&Kept::default()).as_bytes()), Kept::default());
        assert_eq!(parse(b"\xff not json"), Kept::default());
    }
}
