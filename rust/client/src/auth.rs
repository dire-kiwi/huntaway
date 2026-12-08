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
    let asked = client
        .hub()
        .call_connecting("public.openToken", Value::Null);
    match asked.await {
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

/// The server a web page talks to (rust/web's `?server=`), and so which token it may use.
///
/// The token this browser keeps (`ia.token`) is its own host's: a `?server=` naming another one must not get it, nor
/// keep a token over it (a link `http://<board>/?server=https://evil.example` would hand the board's token away, and
/// that server could answer `public.openToken` with one of its own). The React app only talks to its own origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageServer {
    /// No server: the demo board (`?fixture`, or a page with nothing to connect to).
    Fixture,
    /// The page's own host (its origin, or a `?server=` naming it): the kept token, and a `?token=` is kept.
    Own(String),
    /// Another server: only the token `?token=` gives with it (or none, where the page has no http(s) origin of its
    /// own), never the kept one, and no token it signs in with is kept ([`Store::with_token_in_memory`]). How
    /// scripts/ui-compare.mjs points the build it serves itself at a test server. A host's page can't reach another
    /// server anyway: hosts serve this build with `connect-src 'self'`.
    Other(String),
}

impl PageServer {
    /// Picks the server for a page at `own` (its http(s) origin, if it has one) whose query asked for `server` with
    /// `token`; `fixture` when it asked for the demo board. A `?server=` of another origin with no `?token=`, on a page
    /// that has an origin, is ignored.
    pub fn pick(
        own: Option<&str>,
        server: Option<&str>,
        token: Option<&str>,
        fixture: bool,
    ) -> PageServer {
        let own = own.and_then(origin_of);
        if let Some(asked) = server.map(str::trim).filter(|s| !s.is_empty()) {
            if own.is_some() && own == origin_of(asked) {
                return PageServer::Own(asked.to_owned());
            }
            if own.is_none() || token.is_some_and(|t| !t.is_empty()) {
                return PageServer::Other(asked.to_owned());
            }
            log::warn!(
                "?server={asked} is ignored: a page talks to another server than its own only with that server's ?token="
            );
        }
        match own {
            Some(own) if !fixture => PageServer::Own(own),
            _ => PageServer::Fixture,
        }
    }

    /// The server's URL (none for the fixture).
    pub fn url(&self) -> Option<&str> {
        match self {
            PageServer::Fixture => None,
            PageServer::Own(url) | PageServer::Other(url) => Some(url),
        }
    }

    /// The storage the page keeps its token in: `store` for its own host, else `store` with the token apart, in memory.
    pub fn store(&self, store: &Store) -> Store {
        match self {
            PageServer::Other(_) => store.with_token_in_memory(),
            PageServer::Fixture | PageServer::Own(_) => store.clone(),
        }
    }
}

/// A URL's origin as `location.origin` writes it (`http://host:port`, the default port left out, lower case); a bare
/// `host:port` is `http://`'s, as `runtime::rpc_ws_url` takes it, and `ws(s)://` is `http(s)://`. None for another
/// scheme or a URL with credentials in it.
pub fn origin_of(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_owned(), url),
    };
    let (scheme, default_port) = match scheme.as_str() {
        "http" | "ws" => ("http", ":80"),
        "https" | "wss" => ("https", ":443"),
        _ => return None,
    };
    let authority = rest
        .split(['/', '?', '#', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
    Some(format!("{scheme}://{authority}"))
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
    fn a_page_talks_to_another_server_only_with_its_own_token_for_it() {
        let own = Some("http://board.example:7000");
        let pick = |server, token| PageServer::pick(own, server, token, false);
        // Its own host, however `?server=` writes it.
        assert_eq!(
            pick(None, None),
            PageServer::Own("http://board.example:7000".into())
        );
        for same in [
            "http://board.example:7000",
            "HTTP://Board.Example:7000/",
            "ws://board.example:7000/api/rpc",
            "board.example:7000",
        ] {
            assert_eq!(
                pick(Some(same), None),
                PageServer::Own(same.into()),
                "{same}"
            );
        }
        // Another one, with no token of its own for it: not asked at all (the board's own host is).
        for other in [
            "https://evil.example",
            "http://board.example:7001",
            "https://board.example:7000",
            "http://board.example:7000@evil.example",
            "http://evil.example/?x=http://board.example:7000",
        ] {
            assert_eq!(
                pick(Some(other), None),
                PageServer::Own("http://board.example:7000".into()),
                "{other}"
            );
            assert_eq!(
                pick(Some(other), Some("")),
                PageServer::Own("http://board.example:7000".into())
            );
            assert_eq!(
                pick(Some(other), Some("theirs")),
                PageServer::Other(other.into())
            );
        }
        // The default ports are no ports.
        assert_eq!(
            PageServer::pick(
                Some("https://b.example"),
                Some("wss://b.example:443"),
                None,
                false
            ),
            PageServer::Own("wss://b.example:443".into())
        );
        // The demo board, unless a server is asked for; a page with no origin of its own (a file) takes any server.
        assert_eq!(PageServer::pick(own, None, None, true), PageServer::Fixture);
        assert_eq!(
            PageServer::pick(None, None, None, false),
            PageServer::Fixture
        );
        assert_eq!(
            PageServer::pick(None, Some("http://h:1"), None, false),
            PageServer::Other("http://h:1".into())
        );
        assert_eq!(origin_of("ftp://board.example"), None);
    }

    #[test]
    fn another_servers_page_never_reads_nor_keeps_the_kept_token() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        // Another server answers with a token of its own.
        a.answer("public.openToken", |_| Ok(json!({"token": "theirs"})));
        let kept = Store::memory();
        TOKEN.set(&kept, Some("mine"));
        OPEN_BOARD.set(&kept, Some("0"));
        let page = PageServer::Other("http://host-a".into());
        let store = page.store(&kept);
        let token = initial_token(&store, Some("for-them"));
        assert_eq!(token.as_deref(), Some("for-them"));
        let c = client(&rt, &a, token);
        start(&c, &store);
        rt.run();
        assert_eq!(c.token().as_deref(), Some("theirs"));
        sign_in(&c, &store, "typed");
        // The browser's own token, and the rest of its keys, are as they were; other keys go through.
        assert_eq!(kept.raw("ia.token").as_deref(), Some("mine"));
        assert_eq!(kept.raw("ia.openBoard").as_deref(), Some("0"));
        store.set_raw("ia.boardView", Some("list"));
        assert_eq!(kept.raw("ia.boardView").as_deref(), Some("list"));
        // No request carried it.
        assert!(
            a.received()
                .iter()
                .all(|m| !m["headers"].to_string().contains("mine"))
        );
        // Its own host's page keeps its storage as it is.
        assert_eq!(
            TOKEN
                .get(&PageServer::Own("x".into()).store(&kept))
                .as_deref(),
            Some("mine")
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
