//! Typing a saved sign-in into a Space's browser (apps/server/src/spaces/signInFill.ts, HE-48), after Cua's Keyvault:
//! a fixed sequence of the Space's own Cua Driver browser tools, checked on Cua's image (cua-driver 0.49.1).
//!
//! 1. The tab: the caller's (`session`, `target_id`, `tab_id` from its own `get_browser_state`, on the same MCP
//!    session), or a Chromium the driver owns, on a fresh profile and a driver session label of its own, opened on the
//!    sign-in page (`browser_prepare`, `list_windows`, `get_browser_state` with the window, `browser_navigate`).
//! 2. A snapshot (`get_browser_state`): the tab's URL must be on the sign-in's exact origin, or nothing is typed.
//! 3. The fields, from the snapshot's refs: the first password input, the username-like input before it, and the
//!    submit button after it.
//! 4. `browser_type` into each, then `browser_click` the button (in the foreground: on Linux, Chromium's trusted input
//!    activates its window, and the driver refuses it in the background).
//!
//! The password is only ever the text of one `browser_type`. Nothing returned has it: the driver's messages are
//! scrubbed of it, the tab's address after is told without its query and fragment, and when a form sent by GET put
//! the password in the address, the tab is taken to the same page without them.

use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_protocol::contracts::SignedIn;
use huntaway_protocol::errors::RpcError;
use serde_json::{Map, Value, json};

use super::driver_mcp::DriverAnswer;
use super::service::encode_uri_component;
use crate::desktop::cua::{CuaResult, texts_of};

/// A site's origin, `scheme://host[:port]` (lowercase, the default port left out), for an http(s) address.
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url.trim()).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization().to_lowercase())
}

/// A username as the agent is told it: its first character, then `***`, and an email's domain.
pub fn mask_username(username: &str) -> String {
    let units: Vec<u16> = username.encode_utf16().collect();
    let at = units
        .iter()
        .rposition(|&u| u == u16::from(b'@'))
        .filter(|&i| i > 0);
    let name = &units[..at.unwrap_or(units.len())];
    let first = String::from_utf16_lossy(&name[..name.len().min(1)]);
    let domain = at.map_or(String::new(), |i| String::from_utf16_lossy(&units[i..]));
    format!("{first}***{domain}")
}

/// `new URLSearchParams({p: secret}).toString().slice(2)`.
fn form_encoded(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// `text` with `secret` taken out, as typed and as an address (`encodeURIComponent`) or a form encodes it.
pub fn scrub(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    let form = form_encoded(secret);
    let uri = encode_uri_component(secret);
    let mut forms: Vec<String> = Vec::new();
    for f in [
        secret.to_owned(),
        uri.clone(),
        uri.replace("%20", "+"),
        form.clone(),
        form.replace('+', "%20"),
    ] {
        if !forms.contains(&f) {
            forms.push(f);
        }
    }
    forms.iter().fold(text.to_owned(), |t, f| {
        t.split(f.as_str()).collect::<Vec<_>>().join("***")
    })
}

/// Whether an address carries `secret` in its query or fragment: a form sent by GET puts the password there, encoded
/// as the browser chooses, so its parameters are decoded rather than matched by hand.
pub fn carries(url: &str, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    if scrub(url, secret) != url {
        return true;
    }
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    [u.query().unwrap_or(""), u.fragment().unwrap_or("")]
        .iter()
        .any(|part| url::form_urlencoded::parse(part.as_bytes()).any(|(_, v)| v.contains(secret)))
}

/// What the caller is told of an address: its origin and path only (never its query or fragment), scrubbed.
pub fn shown_address(url: &str, secret: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return if url.is_empty() {
            String::new()
        } else {
            scrub(url, secret)
        };
    };
    if matches!(u.scheme(), "http" | "https") {
        scrub(
            &format!("{}{}", u.origin().ascii_serialization(), u.path()),
            secret,
        )
    } else {
        scrub(url, secret)
    }
}

/// An input of a login form: its ref and its `type`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub r#ref: String,
    pub kind: String,
}

/// The fields of a login form a snapshot shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginFields {
    pub username: Option<Field>,
    pub password: Field,
    pub submit: Option<String>,
}

const USERNAME_TYPES: [&str; 4] = ["text", "email", "tel", "username"];

/// An attribute of a ref's label (`name=pw id=pw type=password`).
fn attr<'a>(label: Option<&'a str>, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    label
        .unwrap_or("")
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix(prefix.as_str()))
}

struct RefRow<'a> {
    r#ref: &'a str,
    label: Option<&'a str>,
    node: String,
}

/// The password input, the username-like input before it and the submit control after it, from a `dom_refs_v1`
/// snapshot's `refs`; None when there is no password input.
pub fn pick_login_fields(refs: &[Value]) -> Option<LoginFields> {
    let rows: Vec<RefRow<'_>> = refs
        .iter()
        .filter_map(|r| {
            let o = r.as_object()?;
            let label = match o.get("label")? {
                Value::Null => None,
                Value::String(s) => Some(s.as_str()),
                _ => return None,
            };
            Some(RefRow {
                r#ref: o.get("ref")?.as_str()?,
                label,
                node: o.get("node")?.as_str()?.to_lowercase(),
            })
        })
        .collect();
    let pw = rows
        .iter()
        .position(|r| r.node == "input" && attr(r.label, "type") == Some("password"))?;
    let found = &rows[pw];
    let user = rows[..pw].iter().rev().find(|r| {
        r.node == "input" && USERNAME_TYPES.contains(&attr(r.label, "type").unwrap_or("text"))
    });
    let after = &rows[pw + 1..];
    let submit = after
        .iter()
        .find(|r| {
            (r.node == "button" || r.node == "input") && attr(r.label, "type") == Some("submit")
        })
        .or_else(|| {
            after
                .iter()
                .find(|r| r.node == "button" && attr(r.label, "type") != Some("button"))
        });
    Some(LoginFields {
        username: user.map(|u| Field {
            r#ref: u.r#ref.to_owned(),
            kind: attr(u.label, "type").unwrap_or("text").to_owned(),
        }),
        password: Field {
            r#ref: found.r#ref.to_owned(),
            kind: "password".into(),
        },
        submit: submit.map(|s| s.r#ref.to_owned()),
    })
}

/// A driver tool's call (`tools/call`), as `Spaces::driver` makes it on the caller's MCP session.
pub type DriverCall<'a> =
    &'a (dyn Fn(String, Value) -> BoxFuture<'static, Result<DriverAnswer, RpcError>> + Send + Sync);

/// What to sign in with, and where.
#[derive(Debug, Clone, Default)]
pub struct Fill {
    pub url: String,
    pub origin: String,
    pub username: String,
    pub password: String,
    /// A new driver session label, for a fill in a browser of the server's own.
    pub fresh: String,
    /// The caller's tab, if it names one (`target_id` and `tab_id` both, or neither).
    pub session: Option<String>,
    pub target_id: Option<String>,
    pub tab_id: Option<String>,
}

fn unavailable(reason: String) -> RpcError {
    RpcError::Unavailable {
        what: "space".into(),
        reason,
    }
}

fn invalid(reason: String) -> RpcError {
    RpcError::Invalid {
        field: "page".into(),
        reason,
    }
}

fn field<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v?.as_object()?.get(key)
}

fn str_of(v: Option<&Value>, key: &str) -> Option<String> {
    field(v, key)?.as_str().map(str::to_owned)
}

fn int_of(v: Option<&Value>, key: &str) -> Option<i64> {
    let n = field(v, key)?;
    n.as_i64()
        .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
}

fn list_of(v: Option<&Value>, key: &str) -> Vec<Value> {
    field(v, key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn with(base: &Map<String, Value>, more: Value) -> Value {
    let mut out = base.clone();
    if let Value::Object(m) = more {
        out.extend(m);
    }
    Value::Object(out)
}

/// Types the sign-in into its page and submits it. See the top of the file.
pub async fn fill_sign_in(call: DriverCall<'_>, fill: &Fill) -> Result<SignedIn, RpcError> {
    let secret = fill.password.as_str();

    // A tool's structured answer, or its refusal (its message, scrubbed).
    let reply = |tool: &'static str, args: Value| {
        let fut = call(tool.to_owned(), args);
        async move {
            let a = fut.await.map_err(|e| match e {
                RpcError::Unavailable { reason, .. } => unavailable(scrub(&reason, secret)),
                other => other,
            })?;
            let result = match a {
                DriverAnswer::Error(e) => return Err(unavailable(scrub(&e, secret))),
                DriverAnswer::Result(r) => r,
            };
            let Some(r) = CuaResult::decode(&result) else {
                return Err(unavailable(format!(
                    "Cua Driver's answer to {tool} didn't parse"
                )));
            };
            let sc = r.structured.clone();
            let refused = r.failed()
                || str_of(sc.as_ref(), "status").as_deref() == Some("refused")
                || str_of(sc.as_ref(), "effect").as_deref() == Some("refused");
            if refused {
                let said = texts_of(r.content());
                let message = scrub(
                    &format!(
                        "Cua Driver's {tool} refused: {}",
                        if said.is_empty() {
                            "no reason given"
                        } else {
                            &said
                        }
                    ),
                    secret,
                );
                return Err(unavailable(message));
            }
            Ok(sc)
        }
    };

    if fill.target_id.is_none() != fill.tab_id.is_none() {
        return Err(RpcError::Invalid {
            field: "tab_id".into(),
            reason: "Name both the tab's target_id and tab_id, or neither.".into(),
        });
    }
    // The caller's session label, else a new one: the driver's browser tools need a label, and the driver ties a label
    // to the MCP session that first used it, refusing it on any other.
    let label = fill.session.clone().unwrap_or_else(|| fill.fresh.clone());
    let mut session = Map::new();
    session.insert("session".into(), json!(label));
    let mut target = fill.target_id.clone().unwrap_or_default();
    let mut tab = fill.tab_id.clone().unwrap_or_default();
    if fill.target_id.is_none() {
        // A Chromium of the driver's own, on a fresh throwaway profile, on the sign-in page.
        let prepared = reply(
            "browser_prepare",
            with(
                &session,
                json!({"allow_launch": true, "profile": {"mode": "isolated_new"}}),
            ),
        )
        .await?;
        let Some(pid) = int_of(prepared.as_ref(), "prepared_pid") else {
            return Err(unavailable(
                "Cua Driver's browser_prepare gave no browser".into(),
            ));
        };
        let mut window: Option<i64> = None;
        for i in 0..40 {
            if window.is_some() {
                break;
            }
            if i > 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let ws = reply("list_windows", Value::Object(session.clone())).await?;
            window = list_of(ws.as_ref(), "windows")
                .iter()
                .filter(|w| int_of(Some(w), "pid") == Some(pid))
                .find_map(|w| int_of(Some(w), "window_id"));
        }
        let Some(window) = window else {
            return Err(unavailable(
                "The browser Cua Driver opened never showed a window.".into(),
            ));
        };
        let bound = reply(
            "get_browser_state",
            with(&session, json!({"pid": pid, "window_id": window})),
        )
        .await?;
        let tabs = list_of(bound.as_ref(), "tabs");
        let active = tabs
            .iter()
            .find(|t| field(Some(t), "active") == Some(&Value::Bool(true)))
            .or(tabs.first());
        target = str_of(bound.as_ref(), "target_id").unwrap_or_default();
        tab = str_of(active, "tab_id").unwrap_or_default();
        if target.is_empty() || tab.is_empty() {
            return Err(unavailable(
                "Cua Driver found no tab in the browser it opened.".into(),
            ));
        }
        reply(
            "browser_navigate",
            with(
                &session,
                json!({"target_id": target, "tab_id": tab, "url": fill.url}),
            ),
        )
        .await?;
    }
    let ids = match with(&session, json!({"target_id": target, "tab_id": tab})) {
        Value::Object(m) => m,
        _ => Map::new(),
    };

    // The page must be on the sign-in's own origin, with a password field: a page still loading gets a few reads.
    let mut page: Option<String> = None;
    let mut fields: Option<LoginFields> = None;
    for i in 0..20 {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let snap = reply("get_browser_state", Value::Object(ids.clone())).await?;
        page = origin_of(&str_of(snap.as_ref(), "url").unwrap_or_default());
        fields = pick_login_fields(&list_of(snap.as_ref(), "refs"));
        if page.as_deref() == Some(fill.origin.as_str()) && fields.is_some() {
            break;
        }
    }
    if page.as_deref() != Some(fill.origin.as_str()) {
        return Err(invalid(format!(
            "The tab is on {}, not {}: a sign-in is typed only on its own site.",
            page.as_deref().unwrap_or("no web page"),
            fill.origin
        )));
    }
    let Some(fields) = fields else {
        return Err(invalid(format!(
            "There's no password field on the page: open {}'s sign-in page first.",
            fill.origin
        )));
    };

    if let Some(user) = &fields.username
        && !fill.username.is_empty()
    {
        // The driver's select-and-replace doesn't apply to an email input.
        reply(
            "browser_type",
            with(
                &ids,
                json!({"ref": user.r#ref, "text": fill.username, "replace": user.kind != "email"}),
            ),
        )
        .await?;
    }
    reply(
        "browser_type",
        with(
            &ids,
            json!({"ref": fields.password.r#ref, "text": secret, "replace": true}),
        ),
    )
    .await?;
    if let Some(submit) = &fields.submit {
        reply(
            "browser_click",
            with(&ids, json!({"ref": submit, "delivery_mode": "foreground"})),
        )
        .await?;
    }

    // Where the tab went (it may still be on its way): until the password field has gone.
    let mut after = String::new();
    for i in 0..8 {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let Ok(snap) = reply("get_browser_state", Value::Object(ids.clone())).await else {
            continue;
        };
        if let Some(u) = str_of(snap.as_ref(), "url") {
            after = u;
        }
        if fields.submit.is_none() || pick_login_fields(&list_of(snap.as_ref(), "refs")).is_none() {
            break;
        }
    }
    // A form sent by GET left the password in the tab's address: the tab goes to the same page without its query and
    // fragment.
    let leaked = carries(&after, secret);
    if leaked && let Ok(u) = url::Url::parse(&after) {
        let bare = format!("{}{}", u.origin().ascii_serialization(), u.path());
        let _ = reply("browser_navigate", with(&ids, json!({"url": bare}))).await;
    }
    Ok(SignedIn {
        origin: fill.origin.clone(),
        username_hint: mask_username(&fill.username),
        submitted: fields.submit.is_some(),
        page_url: shown_address(&after, secret),
        password_in_address: leaked,
        session: label,
        target_id: target,
        tab_id: tab,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    // signInFill.test.ts: the sign-in sequence over a scripted Cua Driver.

    /// With what a form encodes and `encodeURIComponent` doesn't: `!` `'` `(` `)` `~`.
    const SECRET: &str = "s3cret Pa55&!'(~)";

    fn login_refs() -> Vec<Value> {
        serde_json::from_value(json!([
            {"frame": "main", "label": null, "node": "label", "ref": "p1:0"},
            {"frame": "main", "label": "name=email id=email type=email", "node": "input", "ref": "p1:1"},
            {"frame": "main", "label": "name=pw id=pw type=password", "node": "input", "ref": "p1:3"},
            {"frame": "main", "label": "type=button", "node": "button", "ref": "p1:4"},
            {"frame": "main", "label": "type=submit", "node": "button", "ref": "p1:5"}
        ]))
        .unwrap()
    }

    fn ok(sc: Value) -> DriverAnswer {
        let mut s = json!({"status": "ok"});
        if let (Some(o), Value::Object(m)) = (s.as_object_mut(), sc) {
            o.extend(m);
        }
        DriverAnswer::Result(json!({"content": [], "structuredContent": s}))
    }

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;

    /// A driver whose one tab is at `url`, recording the calls it gets; `type_answer` replaces `browser_type`'s answer.
    fn scripted(
        url: &str,
        type_answer: Option<Value>,
    ) -> (
        impl Fn(String, Value) -> BoxFuture<'static, Result<DriverAnswer, RpcError>> + Send + Sync,
        Calls,
    ) {
        let calls: Calls = Arc::default();
        let tab = Arc::new(Mutex::new(url.to_owned()));
        let log = calls.clone();
        let call = move |tool: String, args: Value| {
            log.lock().unwrap().push((tool.clone(), args.clone()));
            let mut tab = tab.lock().unwrap();
            let answer = match tool.as_str() {
                "browser_prepare" => ok(json!({"prepared_pid": 42})),
                "list_windows" => ok(json!({"windows": [{"pid": 42, "window_id": 7}]})),
                "get_browser_state" if !args["pid"].is_null() => {
                    ok(json!({"target_id": "bt-1", "tabs": [{"tab_id": "tab-1", "active": true}]}))
                }
                "get_browser_state" => {
                    let refs = if tab.ends_with("/login") {
                        login_refs()
                    } else {
                        vec![]
                    };
                    ok(json!({"url": *tab, "refs": refs}))
                }
                "browser_navigate" => {
                    *tab = args["url"].as_str().unwrap_or("").to_owned();
                    ok(json!({}))
                }
                "browser_type" => match &type_answer {
                    None => ok(json!({})),
                    Some(a) => DriverAnswer::Result(a.clone()),
                },
                "browser_click" => {
                    // As a browser sends a GET form.
                    let origin = url::Url::parse(&tab)
                        .unwrap()
                        .origin()
                        .ascii_serialization();
                    *tab = format!("{origin}/home?pw={}#x", form_encoded(SECRET));
                    ok(json!({}))
                }
                other => DriverAnswer::Error(format!("no tool {other}")),
            };
            Box::pin(async move { Ok(answer) }) as BoxFuture<'static, _>
        };
        (call, calls)
    }

    fn fill(over: impl FnOnce(&mut Fill)) -> Fill {
        let mut f = Fill {
            url: "https://login.example.test/login".into(),
            origin: "https://login.example.test".into(),
            username: "ada@example.test".into(),
            password: SECRET.into(),
            fresh: "huntaway-sign-in-1".into(),
            ..Fill::default()
        };
        over(&mut f);
        f
    }

    fn tools(calls: &Calls) -> Vec<String> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(t, _)| t.clone())
            .collect()
    }

    #[test]
    fn reads_origins_masks_usernames_and_scrubs_a_secret_as_typed_and_as_encoded() {
        assert_eq!(
            origin_of("HTTPS://Login.Example.test:443/a?b").as_deref(),
            Some("https://login.example.test")
        );
        assert_eq!(
            origin_of("http://site.test:8000/x").as_deref(),
            Some("http://site.test:8000")
        );
        assert_eq!(origin_of("file:///etc/passwd"), None);
        assert_eq!(origin_of("not a url"), None);
        assert_eq!(mask_username("ada@example.test"), "a***@example.test");
        assert_eq!(mask_username("ada"), "a***");
        let form = form_encoded(SECRET);
        assert_eq!(
            scrub(
                &format!("a {SECRET} b {} c {form}", encode_uri_component(SECRET)),
                SECRET
            ),
            "a *** b *** c ***"
        );
        assert_eq!(scrub("pw=Passw0rd%21", "Passw0rd!"), "pw=***");
        assert!(carries(
            "https://x.test/done?user=a&pw=its%28me%29%7E",
            "its(me)~"
        ));
        assert!(carries("https://x.test/done#pw=Hunter2%21", "Hunter2!"));
        assert!(!carries("https://x.test/done?user=a", "Hunter2!"));
        assert_eq!(
            shown_address(&format!("https://x.test/done?pw={form}#t"), SECRET),
            "https://x.test/done"
        );
    }

    #[test]
    fn picks_the_password_input_the_username_input_before_it_and_the_submit_button_after_it() {
        assert_eq!(
            pick_login_fields(&login_refs()),
            Some(LoginFields {
                username: Some(Field {
                    r#ref: "p1:1".into(),
                    kind: "email".into()
                }),
                password: Field {
                    r#ref: "p1:3".into(),
                    kind: "password".into()
                },
                submit: Some("p1:5".into()),
            })
        );
        assert_eq!(pick_login_fields(&login_refs()[..2]), None);
    }

    #[tokio::test]
    async fn opens_its_own_browser_on_the_page_types_both_fields_and_submits() {
        let (call, calls) = scripted("about:blank", None);
        let done = fill_sign_in(&call, &fill(|_| {})).await.unwrap();
        assert_eq!(
            tools(&calls)[..5],
            [
                "browser_prepare",
                "list_windows",
                "get_browser_state",
                "browser_navigate",
                "get_browser_state"
            ]
        );
        let all = calls.lock().unwrap().clone();
        assert_eq!(
            all[0].1,
            json!({"session": "huntaway-sign-in-1", "allow_launch": true, "profile": {"mode": "isolated_new"}})
        );
        let typed: Vec<Value> = all
            .iter()
            .filter(|(t, _)| t == "browser_type")
            .map(|(_, a)| json!([a["ref"], a["text"], a["replace"]]))
            .collect();
        assert_eq!(
            typed,
            [
                json!(["p1:1", "ada@example.test", false]),
                json!(["p1:3", SECRET, true])
            ]
        );
        let click = all.iter().find(|(t, _)| t == "browser_click").unwrap();
        assert_eq!(click.1["delivery_mode"], "foreground");
        // The tab is taken off the address the GET form put the password in.
        assert_eq!(
            all.last().unwrap(),
            &(
                "browser_navigate".to_owned(),
                json!({"session": "huntaway-sign-in-1", "target_id": "bt-1", "tab_id": "tab-1", "url": "https://login.example.test/home"})
            )
        );
        assert_eq!(
            serde_json::to_value(&done).unwrap(),
            json!({
                "origin": "https://login.example.test",
                "username_hint": "a***@example.test",
                "submitted": true,
                "page_url": "https://login.example.test/home",
                "password_in_address": true,
                "session": "huntaway-sign-in-1",
                "target_id": "bt-1",
                "tab_id": "tab-1",
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn fills_the_callers_tab_but_types_nothing_on_another_origin() {
        let tab = |f: &mut Fill| {
            f.session = Some("mine".into());
            f.target_id = Some("bt-9".into());
            f.tab_id = Some("tab-9".into());
        };
        let (own, own_calls) = scripted("https://login.example.test/login", None);
        assert_eq!(
            fill_sign_in(&own, &fill(tab)).await.unwrap().tab_id,
            "tab-9"
        );
        assert!(!tools(&own_calls).contains(&"browser_prepare".to_owned()));

        let (look, look_calls) = scripted("https://login.example.test.evil.test/login", None);
        match fill_sign_in(&look, &fill(tab)).await {
            Err(RpcError::Invalid { reason, .. }) => {
                assert!(reason.contains("login.example.test.evil.test"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
        assert!(!tools(&look_calls).contains(&"browser_type".to_owned()));

        let half = fill_sign_in(&own, &fill(|f| f.target_id = Some("bt-9".into()))).await;
        assert!(matches!(half, Err(RpcError::Invalid { .. })));
    }

    #[tokio::test]
    async fn a_driver_refusal_is_told_without_the_password() {
        let refusal = json!({"content": [{"type": "text", "text": format!("could not type {SECRET}")}],
            "structuredContent": {"status": "refused"}, "isError": true});
        let (call, _) = scripted("https://login.example.test/login", Some(refusal));
        let e = fill_sign_in(
            &call,
            &fill(|f| {
                f.session = Some("s".into());
                f.target_id = Some("bt-1".into());
                f.tab_id = Some("tab-1".into());
            }),
        )
        .await;
        match e {
            Err(RpcError::Unavailable { reason, .. }) => {
                assert!(reason.contains("could not type ***"), "{reason}");
                assert!(!reason.contains("s3cret"));
            }
            other => panic!("{other:?}"),
        }
    }
}
