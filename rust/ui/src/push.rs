//! This browser's system notifications and Web Push (layout/notifier.ts's permission, layout/push.ts), for Settings →
//! Notifications and the page's start: the browser's side is a [`PushHost`] the web build sets (huntaway-web's
//! `push.rs`, over web-sys: `Notification`, the service worker `/sw.js`, its `PushManager`); natively there is none,
//! and the page says this browser can't have either. What is decided with the board (turning push on and off, sending
//! a replaced subscription again) is here, as push.ts has it, over the client's `hub.push.*` calls.

use std::rc::Rc;

use base64::Engine as _;
use futures::future::LocalBoxFuture;
use gpui::App;
use huntaway_client::Client;
use huntaway_client::storage::Store;
use huntaway_client::wire::CallError;
use serde_json::{Value, json};

/// Why system notifications can or can't be shown here (`NotifyPermission`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Granted,
    Default,
    Denied,
    /// Not a secure page (HTTPS or localhost).
    Insecure,
    Unsupported,
    /// A PR preview's open board, which doesn't notify.
    Preview,
}

impl Permission {
    /// The browser's `Notification.permission`.
    pub fn of(text: &str) -> Permission {
        match text {
            "granted" => Permission::Granted,
            "denied" => Permission::Denied,
            _ => Permission::Default,
        }
    }

    /// Shown in amber: notifications can't work here as things are.
    pub fn unavailable(self) -> bool {
        matches!(
            self,
            Permission::Insecure
                | Permission::Unsupported
                | Permission::Denied
                | Permission::Preview
        )
    }
}

/// Whether this browser can have push, and if not why (`PushSupport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Ok,
    /// Not a secure page.
    Insecure,
    /// iOS: only for the board added to the home screen.
    Install,
    /// The desktop app, which notifies by itself.
    Desktop,
    Unsupported,
}

/// A browser's push subscription (`PushSubscription.toJSON()`), and the key it was made with.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Subscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    /// `options.applicationServerKey`'s bytes, if it has one.
    pub server_key: Option<Vec<u8>>,
}

impl Subscription {
    /// Whether it was made for the board's key `public_key` (base64url); the board's data may have been made again.
    pub fn same_key(&self, public_key: &str) -> bool {
        match (&self.server_key, from_b64(public_key)) {
            (Some(a), Some(b)) => *a == b,
            _ => false,
        }
    }
}

/// URL-safe base64 with or without padding (push.ts' `fromB64`).
pub fn from_b64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .ok()
}

/// What this device is ("Chrome on Android"), as push.ts' `deviceName` says.
pub fn device_name(ua: &str, ipad: bool, installed: bool) -> String {
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("SamsungBrowser/") {
        "Samsung Internet"
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "Browser"
    };
    let os = if ua.contains("iPhone") {
        "iPhone"
    } else if ua.contains("iPad") || ipad {
        "iPad"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
        "macOS"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    let who = if installed { "Huntaway" } else { browser };
    if os.is_empty() {
        who.to_string()
    } else {
        format!("{who} on {os}")
    }
}

/// The browser's side: rust/web's, over web-sys.
pub trait PushHost {
    /// Where system notifications stand here.
    fn permission(&self) -> Permission;
    /// Asks the browser (only from a click); its answer.
    fn request_permission(&self) -> LocalBoxFuture<'static, Permission>;
    /// Calls `f` when the permission changes in the browser's own site settings.
    fn on_permission_change(&self, f: Box<dyn Fn()>);
    fn support(&self) -> Support;
    /// What this device is, to tell it from the others ("Chrome on Linux").
    fn device_name(&self) -> String;
    /// The page's host name, which the notes name.
    fn hostname(&self) -> String;
    /// This browser's subscription, if it has one.
    fn current(&self) -> LocalBoxFuture<'static, Result<Option<Subscription>, String>>;
    /// A new subscription with the board's key (base64url).
    fn subscribe(&self, public_key: &str) -> LocalBoxFuture<'static, Result<Subscription, String>>;
    /// Ends this browser's subscription, if it has one.
    fn unsubscribe(&self) -> LocalBoxFuture<'static, Result<(), String>>;
    /// Shows a system notification (Try it).
    fn show_notification(&self, title: &str, body: &str);
    /// Shows a task's notification (the notifier's), `on_click` when it's clicked (after the window is focused); what
    /// closes it, or None where none was shown.
    fn show_task_notification(
        &self,
        _title: &str,
        _body: &str,
        _on_click: Box<dyn Fn()>,
    ) -> Option<Rc<dyn Fn()>> {
        None
    }
    /// Whether this tab is the one that notifies, of all of the browser's tabs on this board.
    fn leading(&self) -> bool {
        true
    }
    /// Whether the page is shown and has the focus.
    fn focused(&self) -> bool {
        true
    }
    /// Lets the page play sound (`unlockSound`): browsers only let it once the user has clicked or typed on it, so it's
    /// called from a click or a key.
    fn unlock_sound(&self) {}
    /// Two notes (`chime`), `falling` for attention and rising otherwise. Several at once play once.
    fn chime(&self, _falling: bool) {}
    /// Calls `f` with what happens to the page that the notifier follows, as it happens, for the page's life.
    fn on_page_event(&self, _f: Box<dyn Fn(PageEvent)>) {}
}

/// What the notifier follows of the page (notifier.ts's `startNotifications`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageEvent {
    /// The window got or lost the focus, or was shown or hidden.
    Focus,
    /// The page goes away (`pagehide`).
    Gone,
    /// The user clicked or typed on it.
    Gesture,
    /// Another tab changed this key of the browser's storage.
    Stored(String),
}

struct Host(Rc<dyn PushHost>);

impl gpui::Global for Host {}

/// Sets the browser's side (the web build's, at start).
pub fn set_host(cx: &mut App, host: Rc<dyn PushHost>) {
    cx.set_global(Host(host));
}

/// The browser's side, where there is one.
pub fn host(cx: &App) -> Option<Rc<dyn PushHost>> {
    cx.try_global::<Host>().map(|h| h.0.clone())
}

/// The endpoint of the subscription this browser last sent the board.
pub const SENT_KEY: &str = "ia.push.endpoint";

fn note_sent(store: &Store, endpoint: Option<&str>) {
    store.set_raw(SENT_KEY, endpoint);
}

/// The events this browser notifies of (`notifySettings().events`): a new device's to start with.
pub fn notify_events(store: &Store) -> Value {
    let p = crate::settings::notifications::Prefs::parse(
        store.raw(crate::settings::notifications::KEY).as_deref(),
    );
    json!({"attention": p.events[0], "review": p.events[1], "merge": p.events[2], "done": p.events[3]})
}

/// What a failed call says (mutation.ts' `errorText`): a tagged error's own words, else what the client says.
pub fn error_text(e: &CallError) -> String {
    let CallError::Failed(v) = e else {
        return e.to_string();
    };
    let field = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let (what, id, name, reason, detail) = (
        field("what"),
        field("id"),
        field("field"),
        field("reason"),
        field("detail"),
    );
    match field("_tag").unwrap_or_default() {
        "NotFound" => format!(
            "No {}{} here.",
            what.unwrap_or("such thing"),
            id.map(|i| format!(" {i}")).unwrap_or_default()
        ),
        "Invalid" => match name {
            Some(f) => format!("{f}: {}", reason.unwrap_or("not valid")),
            None => reason.unwrap_or("Not valid.").to_string(),
        },
        "Conflict" => detail
            .or(reason)
            .unwrap_or("It conflicts with the board as it is now.")
            .to_string(),
        "Unavailable" => {
            let what = what
                .map(|w| {
                    let mut c = w.chars();
                    c.next().map_or(String::new(), |f| {
                        format!("{}{}: ", f.to_uppercase(), c.as_str())
                    })
                })
                .unwrap_or_default();
            format!("{what}{}", reason.unwrap_or("not available"))
        }
        tag => field("message").or(reason).or(detail).map_or_else(
            || {
                if tag.is_empty() {
                    e.to_string()
                } else {
                    tag.to_string()
                }
            },
            str::to_string,
        ),
    }
}

fn text(e: CallError) -> String {
    error_text(&e)
}

/// The board's key and devices (`hub.push.info` on the page's own server).
async fn info(client: &Client) -> Result<Value, String> {
    client
        .call_hub("hub.push.info", Value::Null)
        .await
        .map_err(text)
}

/// A change on the page's own server (`onHub`): its `hub` queries are read again once it has run.
async fn on_hub(client: &Client, method: &str, payload: Value) -> Result<Value, String> {
    match client.local_host_id().get() {
        Some(host) => client.mutate(&host, method, payload).await.map_err(text),
        None => client.call_hub(method, payload).await.map_err(text),
    }
}

/// Sends subscription `sub` to the board, with `events` to start with if given (`send`).
async fn send(
    client: &Client,
    store: &Store,
    host: &dyn PushHost,
    sub: &Subscription,
    events: Option<Value>,
) -> Result<Value, String> {
    let mut payload = json!({
        "endpoint": sub.endpoint,
        "keys": {"p256dh": sub.p256dh, "auth": sub.auth},
        "name": host.device_name(),
    });
    if let Some(e) = events {
        payload["events"] = e;
    }
    let device = on_hub(client, "hub.push.subscribe", payload).await?;
    note_sent(store, Some(&sub.endpoint));
    Ok(device)
}

/// Turns push on for this device (`subscribe`), with the events this browser notifies of. `asked` is the browser's
/// answer to the permission asked for in the click.
pub async fn turn_on(
    client: Client,
    store: Store,
    host: Rc<dyn PushHost>,
    asked: Permission,
) -> Result<Value, String> {
    if asked != Permission::Granted {
        return Err("The browser wasn't allowed to show the board's notifications.".into());
    }
    let info = info(&client).await?;
    let public_key = info["public_key"].as_str().unwrap_or_default().to_string();
    let had = host.current().await?;
    let kept = match had {
        Some(s) if !s.same_key(&public_key) => {
            host.unsubscribe().await?;
            None
        }
        other => other,
    };
    let sub = match kept {
        Some(s) => s,
        None => host.subscribe(&public_key).await?,
    };
    send(&client, &store, &*host, &sub, Some(notify_events(&store))).await
}

/// Turns push off for this device: the browser's subscription, and the board's copy of it (`device`).
pub async fn turn_off(
    client: Client,
    store: Store,
    host: Rc<dyn PushHost>,
    device: Option<String>,
) -> Result<(), String> {
    host.unsubscribe().await?;
    note_sent(&store, None);
    if let Some(id) = device {
        on_hub(&client, "hub.push.unsubscribe", json!({"id": id})).await?;
    }
    Ok(())
}

/// What [`resend`] does about this browser's subscription, given the board's devices (pure, for tests).
#[derive(Debug, PartialEq)]
pub enum Resend {
    /// The board has it.
    Nothing,
    /// The push service replaced the one the board had (`old`, its id and events): send the new one with those.
    Again { old: Option<(String, Value)> },
    /// The board dropped it (removed from another device): turn it off here too.
    Drop,
}

pub fn resend_plan(sub: &Subscription, info: &Value, sent: Option<&str>) -> Resend {
    let devices = info["subscriptions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if devices
        .iter()
        .any(|d| d["endpoint"] == sub.endpoint.as_str())
    {
        return Resend::Nothing;
    }
    let public_key = info["public_key"].as_str().unwrap_or_default();
    match sent {
        Some(sent) if !sent.is_empty() && sent != sub.endpoint && sub.same_key(public_key) => {
            let old = devices.iter().find(|d| d["endpoint"] == sent).map(|d| {
                (
                    d["id"].as_str().unwrap_or_default().to_string(),
                    d["events"].clone(),
                )
            });
            Resend::Again { old }
        }
        _ => Resend::Drop,
    }
}

/// When the page opens, sends the board this browser's subscription if its push service replaced the one it had (see
/// sw.js), with that one's events; one the board dropped otherwise is turned off here too (`resend`).
pub async fn resend(client: Client, store: Store, host: Rc<dyn PushHost>) -> Result<(), String> {
    if host.support() != Support::Ok || host.permission() != Permission::Granted {
        return Ok(());
    }
    let Some(sub) = host.current().await? else {
        return Ok(());
    };
    let info = info(&client).await?;
    match resend_plan(&sub, &info, store.raw(SENT_KEY).as_deref()) {
        Resend::Nothing => {}
        Resend::Again { old } => {
            let events = old
                .as_ref()
                .map_or_else(|| notify_events(&store), |(_, e)| e.clone());
            send(&client, &store, &*host, &sub, Some(events)).await?;
            if let Some((id, _)) = old {
                on_hub(&client, "hub.push.unsubscribe", json!({"id": id})).await?;
            }
        }
        Resend::Drop => {
            host.unsubscribe().await?;
            note_sent(&store, None);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(endpoint: &str, key: &[u8]) -> Subscription {
        Subscription {
            endpoint: endpoint.into(),
            p256dh: "p".into(),
            auth: "a".into(),
            server_key: Some(key.to_vec()),
        }
    }

    #[test]
    fn keys_compare_as_bytes_with_or_without_padding() {
        let s = sub("https://push/1", &[1, 2, 3, 4]);
        assert!(s.same_key("AQIDBA"));
        assert!(s.same_key("AQIDBA=="));
        assert!(!s.same_key("AQIDBQ"));
        assert!(!Subscription::default().same_key("AQIDBA"));
    }

    #[test]
    fn a_replaced_subscription_is_sent_again_and_a_dropped_one_ended() {
        let info = json!({"public_key": "AQIDBA", "subscriptions": [
            {"id": "d1", "endpoint": "https://push/old", "events": {"merge": true}},
        ]});
        // The board has it.
        assert_eq!(
            resend_plan(
                &sub("https://push/old", &[1, 2, 3, 4]),
                &info,
                Some("https://push/old")
            ),
            Resend::Nothing
        );
        // Replaced by its push service: sent again with the old one's events, the old one removed.
        assert_eq!(
            resend_plan(
                &sub("https://push/new", &[1, 2, 3, 4]),
                &info,
                Some("https://push/old")
            ),
            Resend::Again {
                old: Some(("d1".into(), json!({"merge": true})))
            }
        );
        // Made for another key, or never sent from here: dropped.
        assert_eq!(
            resend_plan(
                &sub("https://push/new", &[9]),
                &info,
                Some("https://push/old")
            ),
            Resend::Drop
        );
        assert_eq!(
            resend_plan(&sub("https://push/new", &[1, 2, 3, 4]), &info, None),
            Resend::Drop
        );
    }

    #[test]
    fn devices_are_named_as_push_ts_names_them() {
        let chrome_linux = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
        assert_eq!(device_name(chrome_linux, false, false), "Chrome on Linux");
        assert_eq!(device_name(chrome_linux, false, true), "Huntaway on Linux");
        let edge = "Mozilla/5.0 (Windows NT 10.0) Chrome/131.0 Safari/537.36 Edg/131.0";
        assert_eq!(device_name(edge, false, false), "Edge on Windows");
        let safari_ipad =
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15) Version/17 Safari/605.1.15";
        assert_eq!(device_name(safari_ipad, true, false), "Safari on iPad");
        assert_eq!(device_name("curl/8", false, false), "Browser");
    }

    #[test]
    fn call_errors_read_as_mutation_ts_says() {
        let failed = |v: Value| error_text(&CallError::Failed(v));
        assert_eq!(
            failed(
                json!({"_tag": "External", "service": "push", "reason": "the push service answered 410"})
            ),
            "the push service answered 410"
        );
        assert_eq!(
            failed(json!({"_tag": "NotFound", "what": "subscription", "id": "s1"})),
            "No subscription s1 here."
        );
        assert_eq!(
            failed(
                json!({"_tag": "Invalid", "field": "endpoint", "reason": "endpoint must be an https: URL"})
            ),
            "endpoint: endpoint must be an https: URL"
        );
        assert_eq!(
            failed(json!({"_tag": "Unavailable", "what": "push", "reason": "not here"})),
            "Push: not here"
        );
    }
}
