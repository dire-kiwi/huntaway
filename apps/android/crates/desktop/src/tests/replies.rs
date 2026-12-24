//! Interactive replies: filled in, checked, sent, refused, and as the thread goes on.

use serde_json::json;

use super::profiles::rewrite;
use super::*;

const FORM: &str = "reply/release";

/// Puts a line after what the thread of the scene has.
fn goes_on(rt: &mut Runtime<State>, line: Value) {
    news(rt, |view| view.items.push(Arc::new(serde_json::from_value(line).expect("a line"))));
    settle(rt);
}

fn reply(id: &str, text: &str) -> Value {
    json!({ "id": id, "type": "assistant_message", "text": text })
}

fn sent(calls: &Calls) -> Vec<Value> {
    called(calls, "tasks.send")
}

#[test]
fn a_form_in_a_reply_is_filled_in_and_sent_once() {
    let mut rt = app("reply-form");
    let (calls, answer) = answering_late(&mut rt, "tasks.send");
    news(&mut rt, |_| {});
    rewrite(&mut rt, &format!("{FORM}/title"), "Rune 1.0");
    for part in ["channel/option/stable", "platforms/option/mac", "signed"] {
        click(&mut rt, &format!("{FORM}/{part}"));
    }
    // What is said meanwhile takes nothing of it away.
    goes_on(&mut rt, reply("legacy:50", "Take your time."));
    assert!(shows(&rt, "Take your time.") && shows(&rt, "Rune 1.0"));
    click(&mut rt, &format!("{FORM}/save"));
    assert!(shows(&rt, "Sending to the agent…"));
    click(&mut rt, &format!("{FORM}/later"));
    let all = sent(&calls);
    assert_eq!(all.len(), 1, "one click for each surface");
    let action = r#"{"surfaceId":"release","name":"release","sourceComponentId":"save","context":{"title":"Rune 1.0","channel":["stable"],"share":25}}"#;
    assert_eq!(all[0], json!({ "id": TASK, "text": format!("Clicked “Release it”\n\n```a2ui-action\n{action}\n```") }));

    // One that didn't get there can be sent again, as it was filled in.
    answer.send(Err(refused("The host is away."))).unwrap();
    settle(&mut rt);
    assert!(shows(&rt, "The host is away.") && shows(&rt, "Rune 1.0") && !shows(&rt, "Sending to the agent…"));
    click(&mut rt, &format!("{FORM}/save"));
    assert_eq!(sent(&calls).len(), 2);
    let text = sent(&calls)[1]["text"].clone();
    goes_on(&mut rt, json!({ "id": "legacy:51", "type": "user_message", "text": text }));
    assert!(shows(&rt, "Sent to the agent") && shows(&rt, "Clicked “Release it”") && !shows(&rt, "Sending to the agent…"));

    // Drawn again, it is open again and starts from what the agent wrote.
    let again = "<a2ui>\nsurface(\"release\", update=true)\n$/form/title = \"Rune 1.1\"\ntitle = TextField(\"Title\", $/form/title)\nsave = Button(Text(\"Go\"), \"primary\", Event(\"go\", {title: $/form/title}))\nroot = Column([title, save])\n</a2ui>";
    goes_on(&mut rt, reply("legacy:52", again));
    assert!(shows(&rt, "Interactive reply updated below") && shows(&rt, "Rune 1.1") && !shows(&rt, "Rune 1.0"));
    click(&mut rt, &format!("{FORM}/save"));
    assert!(sent(&calls)[2]["text"].as_str().is_some_and(|text| text.contains(r#""title":"Rune 1.1""#)));
}

#[test]
fn a_field_that_fails_its_check_says_so_and_keeps_the_rest_open() {
    let mut rt = app("reply-form");
    let calls = agreeing(&mut rt);
    rewrite(&mut rt, &format!("{FORM}/title"), "");
    assert!(shows(&rt, "Give it a title"));
    write(&mut rt, "It");
    assert!(!shows(&rt, "Give it a title"));
    rewrite(&mut rt, &format!("{FORM}/when"), "2026-13-01");
    assert!(shows(&rt, "Write it as YYYY-MM-DDTHH:MM."));
    rewrite(&mut rt, &format!("{FORM}/when"), "2026-12-01T08:15");
    assert!(!shows(&rt, "Write it as"));
    assert_eq!(sent(&calls).len(), 0);
}

#[test]
fn what_a_reply_opens_is_used_there() {
    let mut rt = app("reply-cards");
    let calls = agreeing(&mut rt);
    assert!(shows(&rt, "failed on hosts") && !shows(&rt, "Asked a minute ago"));
    click_named(&mut rt, "About");
    assert!(shows(&rt, "Asked a minute ago") && !shows(&rt, "failed on hosts"));
    click_named(&mut rt, "What failed");
    assert!(shows(&rt, "lost its socket"));
    escape(&mut rt);
    assert!(!shows(&rt, "lost its socket") && rt.state.open.is_some());
    click_named(&mut rt, "What failed");
    click_named(&mut rt, "Run it again");
    assert!(rt.state.over.is_none(), "it closes with what it sent");
    assert!(sent(&calls)[0]["text"].as_str().is_some_and(|text| text.starts_with("Clicked “Run it again”") && text.contains(r#""test":"hosts""#)));
}

/// Clicks the button of a reply that says `said`.
fn click_named(rt: &mut Runtime<State>, said: &str) {
    let all = shown(rt);
    let button = all.iter().find(|e| e.accessible_name.as_deref() == Some(said) && e.key.as_deref().is_some_and(|k| k.starts_with("reply/")));
    let key = button.and_then(|e| e.key.clone()).unwrap_or_else(|| panic!("no {said}"));
    click(rt, &key);
}

#[test]
fn a_block_says_how_it_stands() {
    let mut rt = app("reply-stands");
    for said in ["Sent to the agent", "squash: true", "Interactive reply updated below", "Interactive reply removed", "'Crad' is not defined"] {
        assert!(shows(&rt, said), "{said}");
    }
    click(&mut rt, "click/legacy:42#0");
    assert!(!shows(&rt, "squash: true"));
    assert!(!shows(&rt, "root = Crad"));
    click(&mut rt, "legacy:45@0/source");
    assert!(shows(&rt, "root = Crad"));
}

#[test]
fn a_block_that_updates_an_earlier_reply_asks_for_what_came_before() {
    let mut rt = app("reply-form");
    let update = "<a2ui>\nsurface(\"before\", update=true)\nroot = Text(\"Hi\")\n</a2ui>";
    news(&mut rt, |view| view.older = true);
    goes_on(&mut rt, reply("legacy:50", update));
    assert!(shows(&rt, "This changes an interactive reply from earlier in the thread."));
    news(&mut rt, |view| view.older = false);
    settle(&mut rt);
    assert!(shows(&rt, "This interactive reply couldn't be drawn"));
}
