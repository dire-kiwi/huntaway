//! Says that a task needs someone, with a notification of the system's and a sound, and counts those that do on the
//! window's title (apps/web/src/components/layout/notifier.ts).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use huntaway_client::Board;
use huntaway_client::logic::notify::{self, Event, MOVED, REVIEW_GRACE};
use huntaway_client::logic::stacks::is_ready_to_check;
use huntaway_client::model::{Session, Status, Task};
use rune::{AppHandle, AudioOutput, AudioOutputSpec, SampleFormat, Tx};
use rune_notify::{Click, Identity, Notification};
use serde_json::Value;

use crate::state::{State, TaskRef};
use crate::windows;

use crate::ID as APP;
/// At most one sound in so many milliseconds.
const QUIET: i64 = 1_000;

#[derive(Default)]
pub struct Ui {
    /// This computer shows notifications.
    pub can: bool,
    /// Where tasks were moved to from here, and when.
    moved: HashMap<TaskRef, (Status, i64)>,
    /// The tasks that became ready to review, and when that is news.
    pub waits: HashMap<TaskRef, i64>,
    /// What each task's notification is about.
    pub shown: HashMap<TaskRef, Event>,
    /// When the last sound was made.
    pub chimed: i64,
    pub title: String,
}

/// Gets ready to notify, once the app has its window.
pub fn begin(s: &mut State, handle: AppHandle<State>) {
    // Without it the system names them after something else, if it shows them.
    let _named = rune_notify::register(&Identity::new(APP, "Huntaway").icon_name(APP));
    s.notify.can = rune_notify::available();
    rune_notify::on_click(move |click| {
        handle.show();
        match click.activation_token() {
            Some(token) => handle.activate(token),
            None => handle.focus(),
        }
        handle.update(move |s, _| clicked(s, &click));
    });
}

fn clicked(s: &mut State, click: &Click) {
    let (Some(host), Some(id)) = (click.get("host"), click.get("task")) else { return };
    let t = TaskRef { host: host.to_owned(), id: id.to_owned() };
    s.notify.shown.remove(&t);
    if s.task(&t).is_some() {
        s.top.clear();
        s.open_task(t);
    }
}

fn name(t: &TaskRef) -> String {
    format!("{}:{}", t.host, t.id)
}

fn post(s: &State, n: &Notification) {
    if s.launched {
        rune_notify::post(n);
    }
}

fn close(s: &mut State, t: &TaskRef) {
    if s.notify.shown.remove(t).is_some() && s.launched {
        rune_notify::remove(&[&name(t)]);
    }
}

fn chime(s: &mut State, e: Event) {
    let now = crate::now();
    if now - s.notify.chimed < QUIET {
        return;
    }
    s.notify.chimed = now;
    if !s.launched {
        return;
    }
    // A computer without a speaker stays quiet.
    let _started = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let sound = notify::chime(e, 48_000);
        let Ok(out) = AudioOutput::open(AudioOutputSpec::new(SampleFormat::F32, 48_000, 1).buffer_duration(Duration::from_secs(2))) else { return };
        if out.push_f32(&sound).is_ok() {
            out.finish();
            // It plays for as long as the output is there.
            std::thread::sleep(Duration::from_millis(1_500));
        }
    });
}

/// Shows and plays what the person would get, as they have it set.
pub fn try_it(s: &mut State) {
    let mode = s.prefs.notify.mode;
    if mode.sounds() {
        chime(s, Event::Attention);
    }
    if mode.shows() {
        post(s, &Notification::new("try", "Huntaway").body("Notifications are on. Tasks that need you will show like this."));
    }
}

/// `t` is being changed from here.
pub fn note_move(s: &mut State, t: &TaskRef, patch: &Value) {
    let to = patch.get("status").and_then(|to| serde_json::from_value::<Status>(to.clone()).ok());
    if let Some(to) = to {
        let now = crate::now();
        s.notify.moved.retain(|_, (_, at)| now - *at < MOVED);
        s.notify.moved.insert(t.clone(), (to, now));
    }
}

fn present(s: &mut State, t: &TaskRef, task: &Task, e: Event) {
    let set = s.prefs.notify;
    let looked_at = s.focused && s.open.as_ref() == Some(t);
    let moved = s.notify.moved.get(t).is_some_and(|(to, at)| *to == e.status() && crate::now() - at < MOVED);
    if !set.wants(e) || looked_at || moved || !windows::speaks(s) {
        return;
    }
    if set.mode.sounds() {
        chime(s, e);
    }
    if set.mode.shows() {
        let (title, body) = notify::words(e, task);
        post(s, &Notification::new(name(t), title).body(body).info("host", &t.host).info("task", &t.id));
        s.notify.shown.insert(t.clone(), e);
    }
}

/// Takes the news of the board that takes the place of `before`. What changed while its host was away isn't news.
pub fn observe(s: &mut State, before: &Board) {
    if !before.loaded {
        return;
    }
    let board = s.board.clone();
    let live = |b: &Board, host: &str| b.sessions.get(host) == Some(&Session::Live);
    for (key, task) in &board.tasks {
        let Some(was) = before.tasks.get(key).filter(|was| !Arc::ptr_eq(was, task)) else { continue };
        let t = TaskRef::of(task);
        if s.notify.shown.get(&t).is_some_and(|e| !e.applies(task)) {
            close(s, &t);
        }
        if !is_ready_to_check(task) {
            s.notify.waits.remove(&t);
        }
        match notify::event(was, task).filter(|_| live(before, &key.0) && live(&board, &key.0)) {
            None => {}
            Some(Event::Review) => {
                s.notify.waits.entry(t).or_insert_with(|| crate::now() + REVIEW_GRACE);
            }
            Some(e) => present(s, &t, task, e),
        }
    }
}

/// Says what has stayed so for long enough, and puts away what is being looked at.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) {
    let due: Vec<TaskRef> = s.notify.waits.iter().filter(|(_, at)| **at <= now).map(|(t, _)| t.clone()).collect();
    for t in due {
        s.notify.waits.remove(&t);
        if let Some(task) = s.task(&t).filter(|task| is_ready_to_check(task)).cloned() {
            present(s, &t, &task, Event::Review);
        }
    }
    if let Some(next) = s.notify.waits.values().min() {
        tx.wake_after(Duration::from_millis((next - now).max(0).unsigned_abs()));
    }
    if let Some(open) = s.open.clone().filter(|_| s.focused) {
        close(s, &open);
    }
    let count = if s.prefs.notify.count { notify::count(&s.board) } else { 0 };
    let whose = s.profile().map_or_else(|| "Huntaway".to_owned(), |name| format!("{name} · Huntaway"));
    let title = if count > 0 { format!("({count}) {whose}") } else { whose };
    if s.notify.title != title {
        if s.launched {
            tx.set_title(title.clone());
            // Only macOS has one for the app; elsewhere Rune badges a window, and has no way to name the first one.
            let _badged = rune::taskbar::set_app_badge(u32::try_from(count).ok().filter(|n| *n > 0));
        }
        s.notify.title = title;
    }
}
