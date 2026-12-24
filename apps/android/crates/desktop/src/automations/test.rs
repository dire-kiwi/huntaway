//! A delivery that is sent to a webhook by hand (`TestDelivery` of
//! apps/web/src/components/settings/automations/AutomationRow.tsx).

use huntaway_client::logic::automations::{Automation, Run, Runs as Past};
use rune::{El, TextEdit, Tx, col, edit_access_opt, row, text};
use serde_json::{Value, json};

use super::{READS, result, task_of};
use crate::composer::growing;
use crate::form::{self, MONO};
use crate::reads::Got;
use crate::settings::{self, Dialog, Sheet, act, faint};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui;

const SEND: &str = "test/send";

pub struct Test {
    host: String,
    id: String,
    name: String,
    /// As they are written, once they were: until then they are those of the last delivery.
    event: Option<TextEdit>,
    body: Option<TextEdit>,
    wrong: bool,
    result: Option<Run>,
}

pub fn begin(s: &mut State, host: &str, a: &Automation) {
    s.automations.test = Some(Test { host: host.to_owned(), id: a.id.clone(), name: a.name.clone(), event: None, body: None, wrong: false, result: None });
    s.settings.acts.remove(SEND);
    settings::open(s, Dialog::TestDelivery);
}

fn example() -> Value {
    json!({ "action": "opened", "issue": { "number": 1, "title": "An issue", "body": "What it says", "labels": [] } })
}

/// The event and the body of the last delivery, or ones to begin with; none while they are asked for.
fn last(s: &State, t: &Test) -> Option<[String; 2]> {
    let got: Got<Past> = s.read_as(&t.host, "automations.runs", json!({ "id": t.id }), None);
    if matches!(got, Got::Asking) {
        return None;
    }
    let had = got.is().and_then(|past| past.latest_delivery.clone());
    let event = had.as_ref().map_or_else(|| Some("issues".to_owned()), |d| d.event.clone());
    let body = had.map_or_else(example, |d| d.body);
    Some([event.unwrap_or_default(), serde_json::to_string_pretty(&body).unwrap_or_default()])
}

fn edit_of(s: &mut State, body: bool) -> Option<&mut TextEdit> {
    let had = last(s, s.automations.test.as_ref()?)?;
    let t = s.automations.test.as_mut()?;
    Some(if body { &mut t.body } else { &mut t.event }.get_or_insert_with(|| TextEdit::new(&had[usize::from(body)])))
}

fn send(s: &mut State) {
    let Some(t) = &s.automations.test else { return };
    let Some([event, body]) = last(s, t) else { return };
    let said = |edit: &Option<TextEdit>, had: String| edit.as_ref().map_or(had, |e| e.text.clone());
    let (host, id, event, body) = (t.host.clone(), t.id.clone(), said(&t.event, event), said(&t.body, body));
    let body = serde_json::from_str::<Value>(&body);
    if let Some(t) = &mut s.automations.test {
        (t.wrong, t.result) = (body.is_err(), None);
    }
    let Ok(body) = body else { return };
    let of = id.clone();
    act(s, SEND, &host, "automations.run", json!({ "id": id, "payload": body, "event": event }), move |s, answer, _| {
        if let Some(t) = s.automations.test.as_mut().filter(|t| t.id == of) {
            t.result = answer.and_then(|a| serde_json::from_value(a).ok());
        }
        s.reread(&READS);
    });
}

pub fn view(s: &State, height: f32) -> El {
    let Some(t) = &s.automations.test else { return col() };
    let had = last(s, t);
    let [event, body] = had.clone().unwrap_or_default().map(|said| TextEdit::new(&said));
    let access = |body: bool| edit_access_opt(move |s: &mut State| edit_of(s, body));
    let event = form::input("test/event", "Event", "issues", t.event.as_ref().unwrap_or(&event)).on_edit_opt(access(false));
    let event = event.on_submit(|s: &mut State, _: &mut Tx| send(s));
    let field = ui::input("test/body", "Body", "", t.body.as_ref().unwrap_or(&body)).font(MONO).min_h(260.0).on_edit_opt(access(true));
    let about = "Runs it now with this delivery, through its filters (but not its secret, duplicate check or coalescing), whether or not it's on. It starts from the latest delivery it got.";
    let mut all = vec![
        faint(about),
        form::field("Event (X-GitHub-Event)", None, event),
        form::field("Body", None, growing(field, 8.0, (height - 420.0).max(200.0)).w_full()),
    ];
    all.extend(t.wrong.then(|| ui::error_text("The body isn't valid JSON.").key("wrong")));
    all.extend(t.result.as_ref().map(|run| {
        let why = run.detail.as_ref().filter(|d| !d.is_empty()).map(|d| text(d.clone()).key("detail").font(type_::SMALL).color(theme::faint()).shrink().wrap());
        row().key("result").role("status").w_full().items_center().gap(8.0).child(result(run)).children(task_of(&t.host, run, "test", true)).children(why)
    }));
    let left = Some(text("Ctrl+Enter to send").font(type_::SMALL).color(theme::faint()));
    let title = format!("Test {}", t.name);
    Sheet { key: "test", title: &title, width: 672.0, body: all, left, does: "Send test delivery", off: had.is_none(), act: SEND, save: send }
        .leaving("Close", s, height)
}
