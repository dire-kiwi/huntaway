//! The browser's side of notifications and Web Push (layout/notifier.ts' permission, layout/push.ts), for
//! huntaway-ui's `push::PushHost`: `Notification`'s permission and a notification shown, and the board's service
//! worker, the React app's `/sw.js` unchanged (registered at start; it shows the board's pushes and, when one is
//! tapped, posts `{type: "open-task", task_id}` or `{type: "open", url}` to the board's window, which opens it here),
//! with its `PushManager`'s subscription. build.sh copies sw.js and the icons it names into dist/ for a GPUI page served
//! on its own; a host serving the React app's folder has them already.

use std::rc::Rc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_ui::push::{PageEvent, Permission, PushHost, Subscription, Support};
use js_sys::{Promise, Reflect, Uint8Array};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

fn window() -> Option<web_sys::Window> {
    web_sys::window()
}

fn has(target: &JsValue, name: &str) -> bool {
    Reflect::has(target, &JsValue::from_str(name)).unwrap_or(false)
}

/// The desktop app's bridge (its preload), which notifies by itself and has no push service.
fn in_desktop_app() -> bool {
    window()
        .is_some_and(|w| Reflect::get(&w, &"huntawayDesktop".into()).is_ok_and(|b| b.is_object()))
}

/// A browser's error (a `DOMException`'s message, as push.ts' `errorText` shows it).
pub(crate) fn error_text(e: JsValue) -> String {
    if let Some(e) = e.dyn_ref::<js_sys::Error>() {
        return String::from(e.message());
    }
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

async fn wait(p: Promise) -> Result<JsValue, String> {
    JsFuture::from(p).await.map_err(error_text)
}

fn user_agent() -> String {
    window()
        .and_then(|w| w.navigator().user_agent().ok())
        .unwrap_or_default()
}

fn ipad_as_mac() -> bool {
    window().is_some_and(|w| {
        let n = w.navigator();
        n.platform().ok().as_deref() == Some("MacIntel") && n.max_touch_points() > 1
    })
}

/// Opened from the home screen (or as an installed app), not in a browser tab.
fn installed() -> bool {
    window().is_some_and(|w| {
        w.match_media("(display-mode: standalone)")
            .ok()
            .flatten()
            .is_some_and(|m| m.matches())
            || Reflect::get(&w.navigator(), &"standalone".into())
                .is_ok_and(|v| v.as_bool() == Some(true))
    })
}

/// The service worker's registration, if it's running (without waiting long for one that won't).
async fn registration() -> Option<web_sys::ServiceWorkerRegistration> {
    let w = window()?;
    if !has(&w.navigator(), "serviceWorker") {
        return None;
    }
    let ready = w.navigator().service_worker().ready().ok()?;
    let timeout = Promise::new(&mut |resolve, _| {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 5000);
    });
    let first = JsFuture::from(Promise::race(&js_sys::Array::of2(&ready, &timeout)))
        .await
        .ok()?;
    first.dyn_into::<web_sys::ServiceWorkerRegistration>().ok()
}

/// A browser's subscription as the board takes it (`toJSON()`'s endpoint and keys) and the key it was made with.
fn subscription_of(sub: &web_sys::PushSubscription) -> Subscription {
    let json: JsValue = sub.to_json().map(Into::into).unwrap_or(JsValue::NULL);
    let keys = Reflect::get(&json, &"keys".into()).unwrap_or(JsValue::NULL);
    let key = |name: &str| {
        Reflect::get(&keys, &name.into())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default()
    };
    Subscription {
        endpoint: sub.endpoint(),
        p256dh: key("p256dh"),
        auth: key("auth"),
        server_key: sub
            .options()
            .application_server_key()
            .ok()
            .flatten()
            .map(|b| Uint8Array::new(&b).to_vec()),
    }
}

async fn current_subscription() -> Result<Option<web_sys::PushSubscription>, String> {
    let Some(reg) = registration().await else {
        return Ok(None);
    };
    let manager = reg.push_manager().map_err(error_text)?;
    let had = wait(manager.get_subscription().map_err(error_text)?).await?;
    // Read as a subscription by its members, not its class, as the React app's code reads it (a test's stand-in, a
    // polyfill's).
    Ok((!had.is_null() && !had.is_undefined())
        .then(|| had.unchecked_into::<web_sys::PushSubscription>()))
}

/// The web build's [`PushHost`].
pub struct WebPush {
    store: Store,
    /// Whether this tab holds the `ia.notifications` lock (or, without Web Locks, the freshest heartbeat).
    leader: Rc<Leader>,
}

/// Which tab of the browser notifies (notifier.ts's `lead`): the first to ask holds the `ia.notifications` Web Lock
/// for as long as it's open; pages without locks (not secure) take turns by a heartbeat in `ia.notifyLeader`.
pub struct Leader {
    tab: String,
    held: std::cell::Cell<bool>,
    locks: bool,
}

const LEADER_KEY: &str = "ia.notifyLeader";

thread_local! {
    static LEADER: std::cell::RefCell<Option<Rc<Leader>>> = const { std::cell::RefCell::new(None) };
}

impl Leader {
    /// The page's one, started the first time it's asked for.
    fn page() -> Rc<Leader> {
        LEADER.with(|l| l.borrow_mut().get_or_insert_with(Leader::start).clone())
    }

    fn start() -> Rc<Leader> {
        let tab: String = (0..8)
            .map(|_| format!("{:02x}", (js_sys::Math::random() * 256.) as u8))
            .collect();
        let locks = window()
            .map(|w| Reflect::get(&w.navigator(), &"locks".into()).unwrap_or(JsValue::UNDEFINED))
            .filter(|l| !l.is_undefined() && !l.is_null());
        let leader = Rc::new(Leader {
            tab,
            held: std::cell::Cell::new(false),
            locks: locks.is_some(),
        });
        if let Some(locks) = locks {
            // Held until the page goes: the promise it's given never settles.
            let held = leader.clone();
            let take = Closure::<dyn FnMut() -> js_sys::Promise>::new(move || {
                held.held.set(true);
                js_sys::Promise::new(&mut |_, _| {})
            });
            if let Ok(request) = Reflect::get(&locks, &"request".into())
                && let Ok(request) = request.dyn_into::<js_sys::Function>()
            {
                let _ = request.call2(&locks, &"ia.notifications".into(), take.as_ref());
            }
            take.forget();
        } else {
            leader.beat();
            let beat = leader.clone();
            let every = Closure::<dyn FnMut()>::new(move || {
                beat.beat();
            });
            if let Some(w) = window() {
                let _ = w.set_interval_with_callback_and_timeout_and_arguments_0(
                    every.as_ref().unchecked_ref(),
                    2_000,
                );
            }
            every.forget();
            // Given back as the page goes, so another tab takes it over at once.
            let gone = leader.clone();
            on_event(&["pagehide"], move || {
                if let Some(s) = window().and_then(|w| w.local_storage().ok().flatten())
                    && gone.held_by(&s).as_deref() == Some(gone.tab.as_str())
                {
                    let _ = s.remove_item(LEADER_KEY);
                }
            });
        }
        leader
    }

    /// The tab whose heartbeat is kept.
    fn held_by(&self, storage: &web_sys::Storage) -> Option<String> {
        let raw = storage.get_item(LEADER_KEY).ok().flatten()?;
        let v = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
        v["tab"].as_str().map(Into::into)
    }

    /// Takes the heartbeat over where it has gone stale (or is this tab's), and says whether it's this tab's.
    fn beat(&self) -> bool {
        let Some(storage) = window().and_then(|w| w.local_storage().ok().flatten()) else {
            return true;
        };
        let read = || {
            storage
                .get_item(LEADER_KEY)
                .ok()
                .flatten()
                .and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        };
        let now = js_sys::Date::now();
        let stale = read().is_none_or(|v| {
            v["tab"].as_str() == Some(self.tab.as_str())
                || now - v["at"].as_f64().unwrap_or(0.) > 6_000.
        });
        if stale {
            let _ = storage.set_item(
                LEADER_KEY,
                &serde_json::json!({"tab": self.tab, "at": now}).to_string(),
            );
        }
        read().is_some_and(|v| v["tab"].as_str() == Some(self.tab.as_str()))
    }

    fn leading(&self) -> bool {
        if self.locks {
            self.held.get()
        } else {
            self.beat()
        }
    }
}

/// Calls `f` on each of the window's `events`, for the page's life.
fn on_event(events: &[&str], f: impl Fn() + 'static) {
    let Some(w) = window() else { return };
    let listener = Closure::<dyn FnMut()>::new(f);
    for e in events {
        let _ = w.add_event_listener_with_callback(e, listener.as_ref().unchecked_ref());
    }
    listener.forget();
}

/// The page's sound (notifier.ts's `sound`): its audio, made in the first click or key that wants it, and when it last
/// chimed.
#[derive(Default)]
struct Sound {
    audio: Option<web_sys::AudioContext>,
    chimed: f64,
}

thread_local! {
    static SOUND: std::cell::RefCell<Sound> = std::cell::RefCell::default();
}

/// Two notes of 0.45 s, 0.16 s apart.
fn play(audio: &web_sys::AudioContext, notes: [f32; 2]) -> Result<(), JsValue> {
    for (i, f) in notes.into_iter().enumerate() {
        let at = audio.current_time() + 0.02 + i as f64 * 0.16;
        let osc = audio.create_oscillator()?;
        let gain = audio.create_gain()?;
        osc.set_type(web_sys::OscillatorType::Sine);
        osc.frequency().set_value(f);
        let g = gain.gain();
        g.set_value_at_time(0.0001, at)?;
        g.exponential_ramp_to_value_at_time(0.25, at + 0.015)?;
        g.exponential_ramp_to_value_at_time(0.0001, at + 0.45)?;
        osc.connect_with_audio_node(&gain)?
            .connect_with_audio_node(&audio.destination())?;
        osc.start_with_when(at)?;
        osc.stop_with_when(at + 0.5)?;
    }
    Ok(())
}

impl PushHost for WebPush {
    fn permission(&self) -> Permission {
        // A PR preview's agents and demo tasks would notify alongside the user's own board.
        if huntaway_client::auth::is_open_board(&self.store) {
            return Permission::Preview;
        }
        let Some(w) = window() else {
            return Permission::Unsupported;
        };
        if !w.is_secure_context() {
            return Permission::Insecure;
        }
        if !has(&w, "Notification") {
            return Permission::Unsupported;
        }
        match web_sys::Notification::permission() {
            web_sys::NotificationPermission::Granted => Permission::Granted,
            web_sys::NotificationPermission::Denied => Permission::Denied,
            _ => Permission::Default,
        }
    }

    fn request_permission(&self) -> LocalBoxFuture<'static, Permission> {
        // Asked now, in the click: browsers only ask from one.
        let asked = window()
            .filter(|w| has(w, "Notification"))
            .and_then(|_| web_sys::Notification::request_permission().ok());
        async move {
            let Some(p) = asked else {
                return Permission::Denied;
            };
            match JsFuture::from(p).await {
                Ok(v) => Permission::of(&v.as_string().unwrap_or_default()),
                Err(_) => Permission::Denied,
            }
        }
        .boxed_local()
    }

    fn on_permission_change(&self, f: Box<dyn Fn()>) {
        let Some(w) = window() else { return };
        let Ok(permissions) = w.navigator().permissions() else {
            return;
        };
        let descriptor = js_sys::Object::new();
        let _ = Reflect::set(&descriptor, &"name".into(), &"notifications".into());
        let Ok(query) = permissions.query(&descriptor) else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            let Ok(status) = JsFuture::from(query).await else {
                return;
            };
            let Ok(status) = status.dyn_into::<web_sys::PermissionStatus>() else {
                return;
            };
            let changed = Closure::<dyn FnMut()>::new(f);
            let _ =
                status.add_event_listener_with_callback("change", changed.as_ref().unchecked_ref());
            // For the page's life, as the settings page's listener is.
            changed.forget();
        });
    }

    fn support(&self) -> Support {
        // The desktop app notifies by itself, and Electron has no push service.
        if in_desktop_app() {
            return Support::Desktop;
        }
        let Some(w) = window() else {
            return Support::Unsupported;
        };
        // Service workers and push are only for secure pages: HTTPS, and localhost.
        if !w.is_secure_context() {
            return Support::Insecure;
        }
        if !has(&w.navigator(), "serviceWorker")
            || !has(&w, "PushManager")
            || !has(&w, "Notification")
        {
            let ua = user_agent();
            let ios = ua.contains("iPhone")
                || ua.contains("iPad")
                || ua.contains("iPod")
                || ipad_as_mac();
            // iOS and iPadOS only push to the board added to the home screen.
            return if ios && !installed() {
                Support::Install
            } else {
                Support::Unsupported
            };
        }
        Support::Ok
    }

    fn device_name(&self) -> String {
        huntaway_ui::push::device_name(&user_agent(), ipad_as_mac(), installed())
    }

    fn hostname(&self) -> String {
        window()
            .and_then(|w| w.location().hostname().ok())
            .unwrap_or_default()
    }

    fn current(&self) -> LocalBoxFuture<'static, Result<Option<Subscription>, String>> {
        async { Ok(current_subscription().await?.map(|s| subscription_of(&s))) }.boxed_local()
    }

    fn subscribe(&self, public_key: &str) -> LocalBoxFuture<'static, Result<Subscription, String>> {
        let key = huntaway_ui::push::from_b64(public_key);
        async move {
            let key = key.ok_or("The board's key doesn't read.")?;
            let reg = registration().await.ok_or(
                "The board's service worker isn't running in this browser; reload the page and try again.",
            )?;
            let manager = reg.push_manager().map_err(error_text)?;
            let options = web_sys::PushSubscriptionOptionsInit::new();
            options.set_user_visible_only(true);
            options.set_application_server_key(&Uint8Array::from(key.as_slice()));
            let sub = wait(manager.subscribe_with_options(&options).map_err(error_text)?).await?;
            if sub.is_null() || sub.is_undefined() {
                return Err("The browser gave no subscription.".into());
            }
            let sub = sub.unchecked_into::<web_sys::PushSubscription>();
            Ok(subscription_of(&sub))
        }
        .boxed_local()
    }

    fn unsubscribe(&self) -> LocalBoxFuture<'static, Result<(), String>> {
        async {
            if let Some(sub) = current_subscription().await? {
                wait(sub.unsubscribe().map_err(error_text)?).await?;
            }
            Ok(())
        }
        .boxed_local()
    }

    fn show_task_notification(
        &self,
        title: &str,
        body: &str,
        on_click: Box<dyn Fn()>,
    ) -> Option<Rc<dyn Fn()>> {
        if self.permission() != Permission::Granted {
            return None;
        }
        // Silent: the sound is a setting of its own.
        let options = web_sys::NotificationOptions::new();
        options.set_body(body);
        options.set_icon("/icon.svg");
        options.set_silent(Some(true));
        // Some browsers have the API but only let service workers show them (Chrome on Android).
        let n = web_sys::Notification::new_with_options(title, &options).ok()?;
        let shown = n.clone();
        let click = Closure::<dyn FnMut()>::new(move || {
            shown.close();
            if let Some(w) = window() {
                let _ = w.focus();
            }
            desktop_call("focus");
            on_click();
        });
        let _ = n.add_event_listener_with_callback("click", click.as_ref().unchecked_ref());
        click.forget();
        let close = n.clone();
        Some(Rc::new(move || close.close()))
    }

    fn leading(&self) -> bool {
        self.leader.leading()
    }

    fn focused(&self) -> bool {
        window().and_then(|w| w.document()).is_some_and(|d| {
            d.visibility_state() == web_sys::VisibilityState::Visible
                && d.has_focus().unwrap_or(false)
        })
    }

    fn unlock_sound(&self) {
        if !window().is_some_and(|w| has(&w, "AudioContext")) {
            return;
        }
        SOUND.with_borrow_mut(|s| {
            if s.audio.is_none() {
                s.audio = web_sys::AudioContext::new().ok();
            }
            if let Some(a) = &s.audio
                && a.state() != web_sys::AudioContextState::Running
                && let Ok(resumed) = a.resume()
            {
                // Refused until the user has clicked or typed on the page: the next one asks again.
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = JsFuture::from(resumed).await;
                });
            }
        });
    }

    fn chime(&self, falling: bool) {
        self.unlock_sound();
        SOUND.with_borrow_mut(|s| {
            let now = js_sys::Date::now();
            let Some(audio) = &s.audio else { return };
            if audio.state() == web_sys::AudioContextState::Closed || now - s.chimed < 1_000. {
                return;
            }
            s.chimed = now;
            let _ = play(audio, if falling { [880., 660.] } else { [660., 880.] });
        });
    }

    fn on_page_event(&self, f: Box<dyn Fn(PageEvent)>) {
        let f: Rc<dyn Fn(PageEvent)> = f.into();
        for (events, e) in [
            (&["focus", "blur"][..], PageEvent::Focus),
            (&["pagehide"], PageEvent::Gone),
        ] {
            let f = f.clone();
            on_event(events, move || f(e.clone()));
        }
        if let Some(d) = window().and_then(|w| w.document()) {
            let shown = f.clone();
            let shown = Closure::<dyn FnMut()>::new(move || shown(PageEvent::Focus));
            let _ = d.add_event_listener_with_callback(
                "visibilitychange",
                shown.as_ref().unchecked_ref(),
            );
            shown.forget();
            let gesture = f.clone();
            let gesture = Closure::<dyn FnMut()>::new(move || gesture(PageEvent::Gesture));
            for e in ["pointerdown", "keydown"] {
                // Before the page's own listeners, which may stop it.
                let _ = d.add_event_listener_with_callback_and_bool(
                    e,
                    gesture.as_ref().unchecked_ref(),
                    true,
                );
            }
            gesture.forget();
        }
        crate::storage::on_change_elsewhere(move |key| {
            if let Some(key) = key {
                f(PageEvent::Stored(key));
            }
        });
    }

    fn show_notification(&self, title: &str, body: &str) {
        if self.permission() != Permission::Granted {
            return;
        }
        // Silent: the sound is a setting of its own.
        let options = web_sys::NotificationOptions::new();
        options.set_body(body);
        options.set_icon("/icon.svg");
        options.set_silent(Some(true));
        // Some browsers have the API but only let service workers show them (Chrome on Android).
        if let Ok(n) = web_sys::Notification::new_with_options(title, &options) {
            let shown = n.clone();
            let click = Closure::<dyn FnMut()>::new(move || {
                shown.close();
                if let Some(w) = window() {
                    let _ = w.focus();
                }
                desktop_call("focus");
            });
            n.set_onclick(Some(click.as_ref().unchecked_ref()));
            click.forget();
        }
    }
}

/// A message from the service worker: a tapped notification's task or page, to open in this window (`opened`).
fn opened(router: &Router, data: &JsValue) {
    if !data.is_object() {
        return;
    }
    let get = |k: &str| {
        Reflect::get(data, &k.into())
            .ok()
            .and_then(|v| v.as_string())
    };
    match get("type").as_deref() {
        Some("open-task") => {
            if let Some(id) = get("task_id").filter(|id| !id.is_empty()) {
                router.open_task(&id, None, false);
            }
        }
        Some("open") => {
            if let Some(path) = get("url")
                .and_then(|u| web_sys::Url::new(&u).ok())
                .map(|u| u.pathname())
            {
                router.navigate(&path, false);
            }
        }
        _ => {}
    }
}

/// The page's [`WebPush`], for huntaway-ui's settings.
pub fn host(store: &Store) -> Rc<WebPush> {
    Rc::new(WebPush {
        store: store.clone(),
        leader: Leader::page(),
    })
}

/// Calls the desktop app's bridge's `name` (its preload's), where it has it.
fn desktop_call(name: &str) {
    desktop_call_with(name, &js_sys::Array::new());
}

/// The count on the desktop app's badge (`setBadgeCount`).
pub fn set_badge_count(n: usize) {
    desktop_call_with("setBadgeCount", &js_sys::Array::of1(&(n as f64).into()));
}

fn desktop_call_with(name: &str, args: &js_sys::Array) {
    let Some(w) = window() else { return };
    let Ok(bridge) = Reflect::get(&w, &"huntawayDesktop".into()) else {
        return;
    };
    if !bridge.is_object() {
        return;
    }
    if let Ok(f) = Reflect::get(&bridge, &name.into())
        && let Ok(f) = f.dyn_into::<js_sys::Function>()
    {
        let _ = f.apply(&bridge, args);
    }
}

/// Registers the service worker, which shows push notifications, and opens the task a notification is for when it's
/// tapped while the board is open (`startPush`). Once per page.
pub fn start(router: &Router) {
    let Some(w) = window() else { return };
    if !has(&w.navigator(), "serviceWorker") || !w.is_secure_context() || in_desktop_app() {
        return;
    }
    let container = w.navigator().service_worker();
    // Whatever fails here is tried again on the next load.
    let registered = container.register("/sw.js");
    wasm_bindgen_futures::spawn_local(async move {
        let _ = JsFuture::from(registered).await;
    });
    let router = router.clone();
    let message =
        Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
            opened(&router, &e.data())
        });
    let _ = container.add_event_listener_with_callback("message", message.as_ref().unchecked_ref());
    message.forget();
}

/// The desktop app's own update (Releases.tsx's `shellUpdater`): its preload's `shellUpdateKind` and `updateShell`.
pub struct DesktopShell;

impl huntaway_ui::settings::ShellUpdater for DesktopShell {
    fn kind(&self) -> Option<String> {
        let w = window()?;
        let bridge = Reflect::get(&w, &"huntawayDesktop".into())
            .ok()
            .filter(|b| b.is_object())?;
        let f = Reflect::get(&bridge, &"shellUpdateKind".into())
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        f.call0(&bridge)
            .ok()?
            .as_string()
            .filter(|k| k == "appimage" || k == "pacman")
    }

    fn update(
        &self,
        on_progress: Rc<dyn Fn(serde_json::Value)>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        // Started now, in the click, as the React page's is; what it gives is awaited after.
        let started = (|| -> Result<JsValue, String> {
            let w = window().ok_or("no window")?;
            let bridge = Reflect::get(&w, &"huntawayDesktop".into()).map_err(error_text)?;
            let f = Reflect::get(&bridge, &"updateShell".into())
                .map_err(error_text)?
                .dyn_into::<js_sys::Function>()
                .map_err(|_| "This app can't update itself.".to_string())?;
            let progress = Closure::<dyn FnMut(JsValue)>::new(move |p: JsValue| {
                let v = js_sys::JSON::stringify(&p)
                    .ok()
                    .and_then(|s| s.as_string())
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null);
                on_progress(v);
            });
            let promise = f.call1(&bridge, progress.as_ref()).map_err(error_text)?;
            progress.forget();
            Ok(promise)
        })();
        async move {
            let promise = started?;
            JsFuture::from(js_sys::Promise::resolve(&promise))
                .await
                .map(|_| ())
                .map_err(|e| {
                    Reflect::get(&e, &"message".into())
                        .ok()
                        .and_then(|m| m.as_string())
                        .unwrap_or_else(|| error_text(e))
                })
        }
        .boxed_local()
    }
}
