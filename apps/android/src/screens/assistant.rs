//! The shown profile's assistant (apps/mobile/src/app/(tabs)/assistant.tsx): a thread with its host's own task.

use std::collections::HashMap;

use huntaway_client::logic::board::shown_profile;
use huntaway_client::logic::thread::{AssistantHome, assistant_home};
use rune::{Cx, El, col};
use serde_json::{Value, json};

use crate::screens::composer::{self, Bar};
use crate::screens::{task, thread};
use crate::state::{State, Tab, TaskRef};
use crate::{icons, ui};

#[derive(Default)]
pub struct Ui {
    /// The assistant's task of each host and profile asked for: none until it answers, else its id or why not.
    pub tasks: HashMap<(String, String), Option<Result<String, String>>>,
}

fn home(s: &State) -> Option<AssistantHome> {
    let name = shown_profile(&s.board.profiles, s.picked_profile.as_deref())?;
    assistant_home(&s.board.profiles, &s.board.hosts, name)
}

/// The assistant's task in the shown profile, once known.
pub fn thread(s: &State) -> Option<TaskRef> {
    let AssistantHome::At { host, profile } = home(s)? else { return None };
    let id = s.assistant.tasks.get(&(host.clone(), profile))?.as_ref()?.as_ref().ok()?.clone();
    Some(TaskRef { host, id })
}

/// Asks the shown profile's host for its assistant while its tab shows, and again on coming back to one that failed.
pub fn ask(s: &mut State) {
    if s.tab != Tab::Assistant {
        s.assistant.tasks.retain(|_, answer| !matches!(answer, Some(Err(_))));
        return;
    }
    let Some(AssistantHome::At { host, profile }) = home(s) else { return };
    let key = (host, profile);
    if s.assistant.tasks.contains_key(&key) {
        return;
    }
    let Some(client) = s.client.clone() else { return };
    let answer = client.call(&key.0, "assistant.get", json!({ "profile_id": key.1, "here": true }));
    s.assistant.tasks.insert(key.clone(), None);
    s.when(answer, move |s, answer, _| {
        let id = answer
            .map_err(|e| e.text)
            .and_then(|task| task.get("id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| "Its host answered with no task.".to_owned()));
        s.assistant.tasks.insert(key, Some(id));
    });
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let page = || col().w_full().h_full().min_h(0.0);
    let opening = || page().child(ui::empty("Opening your assistant…", None, Some(icons::SPARKLES_OUTLINE)));
    let key = match home(s) {
        None if s.board.profiles.is_empty() => return page().child(ui::empty("Loading the board…", None, None)),
        None => return page().child(ui::empty("No host has this profile.", None, None)),
        Some(AssistantHome::Offline) => return page().child(ui::empty("Your assistant's host is offline.", None, None)),
        Some(AssistantHome::NoProfile) => return page().child(ui::empty("Your assistant's host has no profile of this name.", None, None)),
        Some(AssistantHome::At { host, profile }) => (host, profile),
    };
    if let Some(Some(Err(why))) = s.assistant.tasks.get(&key) {
        return page().child(ui::empty("Your assistant can't be opened.", Some(why), Some(icons::ALERT_CIRCLE_OUTLINE)));
    }
    let Some(t) = thread(s) else { return opening() };
    let Some(task) = task::of(s, &t) else { return opening() };
    let bar = Bar { running: task.running, queued: task.queued_message.as_deref(), queueable: false, placeholder: "Ask your assistant" };
    page().child(thread::view(s, &t, task, "Ask your assistant anything.", cx)).child(composer::view(s, &t, &bar))
}
