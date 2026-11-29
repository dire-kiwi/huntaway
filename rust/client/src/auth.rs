//! The board token (apps/web/src/state/auth.ts): from `?token=` once (how the desktop shell and shared links sign in,
//! and how `scripts/ui-compare.mjs` opens the GPUI page), else the one this browser keeps (`ia.token`), else, on a
//! board started with `--open-token` (PR previews, test servers), the one it hands out (`public.openToken`). A token
//! turned down shows the token screen, unless the board hands out a new one.

use std::cell::Cell;
use std::rc::Rc;

use futures::StreamExt;
use serde_json::Value;

use crate::client::Client;
use crate::runtime::spawn;
use crate::storage::{OPEN_BOARD, Store, TOKEN};

/// Signs in with `token`: kept, and every session reconnects with it.
pub fn sign_in(client: &Client, store: &Store, token: &str) {
    TOKEN.set(store, Some(token));
    client.set_token(Some(token.to_owned()));
}

/// Forgets the token: the token screen shows.
pub fn sign_out(client: &Client, store: &Store) {
    TOKEN.set(store, None);
    client.set_token(Some(String::new()));
}

/// Whether this board hands out its token (its agents and demo tasks would notify alongside the user's own board).
pub fn is_open_board(store: &Store) -> bool {
    OPEN_BOARD.get(store).as_deref() == Some("1")
}

/// Asks the board for the token it hands out, if it does; whether that changed the token.
pub async fn fetch_open_token(client: &Client, store: &Store) -> bool {
    match client.call_hub("public.openToken", Value::Null).await {
        Err(e) => {
            // Not offered: not asked again on the next load with a token.
            if e.is_tagged("NotFound") {
                OPEN_BOARD.set(store, Some("0"));
            }
            false
        }
        Ok(answer) => {
            OPEN_BOARD.set(store, Some("1"));
            match answer.get("token").and_then(Value::as_str) {
                Some(t) if !t.is_empty() && client.token().as_deref() != Some(t) => {
                    sign_in(client, store, t);
                    true
                }
                _ => false,
            }
        }
    }
}

/// The token a client starts with: `?token=` (kept, for the page to take off its URL), else the kept one.
pub fn initial_token(store: &Store, from_url: Option<&str>) -> Option<String> {
    if let Some(t) = from_url.filter(|t| !t.is_empty()) {
        TOKEN.set(store, Some(t));
    }
    TOKEN.get(store)
}

/// Before the first draw: with no token, a board that hands out its own is asked first, and the board is held meanwhile
/// so the token screen doesn't flash; with one, the board shows at once and the open token is checked behind it,
/// unless this board didn't hand one out last time. A token turned down later is asked for again the same way.
pub fn start(client: &Client, store: &Store) {
    let rt = client.hub().runtime().clone();
    let had = TOKEN.get(store);
    if had.is_none() {
        client.set_token(Some(String::new()));
        client.set_token_pending(true);
    }
    let (c, s) = (client.clone(), store.clone());
    spawn(&*rt, async move {
        if had.is_none() {
            fetch_open_token(&c, &s).await;
            c.set_token_pending(false);
        } else if OPEN_BOARD.get(&s).as_deref() != Some("0") {
            fetch_open_token(&c, &s).await;
        }
        let refused = Rc::new(Cell::new(false));
        let mut changes = c.board().changes();
        while changes.next().await.is_some() {
            let now = c.board().with(|b| b.authed == Some(false));
            if now && !refused.get() && OPEN_BOARD.get(&s).as_deref() != Some("0") {
                fetch_open_token(&c, &s).await;
            }
            refused.set(now);
        }
    })
    .detach();
}

/// Another tab signed in or out (the browser's `storage` event for `ia.token`).
pub fn token_changed_elsewhere(client: &Client, store: &Store) {
    client.set_token(Some(TOKEN.get(store).unwrap_or_default()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientOptions;
    use crate::testing::{FakeHost, FakeNetwork, TestRuntime};
    use serde_json::json;

    fn client(rt: &Rc<TestRuntime>, a: &FakeHost, token: Option<String>) -> Client {
        Client::new(
            rt.clone(),
            Rc::new(FakeNetwork(vec![a.clone()])),
            ClientOptions {
                server_url: "ws://host-a/api/rpc".into(),
                token,
                http: None,
            },
        )
    }

    #[test]
    fn takes_the_token_an_open_board_hands_out_holding_the_board_meanwhile() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.answer("public.openToken", |_| Ok(json!({"token": "open"})));
        let store = Store::memory();
        let c = client(&rt, &a, initial_token(&store, None));
        start(&c, &store);
        rt.run();
        assert_eq!(store.raw("ia.token").as_deref(), Some("open"));
        assert_eq!(store.raw("ia.openBoard").as_deref(), Some("1"));
        assert_eq!(c.token().as_deref(), Some("open"));
        assert!(c.board().with(|b| b.loaded));
        // The board was subscribed to once, with the token it handed out.
        let watches: Vec<_> = a
            .received()
            .into_iter()
            .filter(|m| m["tag"] == "board.watch")
            .collect();
        assert_eq!(
            watches.last().unwrap()["headers"],
            json!([["authorization", "Bearer open"]])
        );
    }

    #[test]
    fn a_token_from_the_url_is_kept_and_a_board_that_hands_none_out_isnt_asked_again() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.answer("public.openToken", |_| {
            Err(json!({"_tag": "NotFound", "what": "open token", "id": ""}))
        });
        let store = Store::memory();
        let token = initial_token(&store, Some("from-url"));
        assert_eq!(store.raw("ia.token").as_deref(), Some("from-url"));
        let c = client(&rt, &a, token);
        start(&c, &store);
        rt.run();
        assert_eq!(store.raw("ia.openBoard").as_deref(), Some("0"));
        assert_eq!(c.token().as_deref(), Some("from-url"));
        let asked = a
            .calls()
            .iter()
            .filter(|(m, _)| m == "public.openToken")
            .count();
        a.refuse();
        rt.run();
        assert_eq!(
            a.calls()
                .iter()
                .filter(|(m, _)| m == "public.openToken")
                .count(),
            asked
        );
    }
}
