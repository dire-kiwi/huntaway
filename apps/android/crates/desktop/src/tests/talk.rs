//! What an agent does beside its own words, in its thread.

use super::*;
use crate::scenes::AGENT;
use crate::task::{Here, Shared};

fn t() -> TaskRef {
    task_ref(TASK)
}

#[test]
fn a_subagent_unfolds_among_the_calls_that_started_it() {
    let mut rt = app("thread-agents");
    assert!(shows(&rt, "Find the routes") && shows(&rt, "Reading src/route.rs"));
    assert!(!shows(&rt, "I start with"), "what it says isn't the agent's");
    click(&mut rt, &format!("tool/{AGENT}"));
    assert!(shows(&rt, "I start with") && shows(&rt, "haiku · 3 tool uses") && shows(&rt, "Count them"));
    assert!(!shows(&rt, "Say which are unused."), "its prompt is folded");
    click(&mut rt, &format!("{AGENT}/prompt/fold"));
    assert!(shows(&rt, "Say which are unused."));
    click(&mut rt, "tool/legacy:31:s2");
    assert!(shows(&rt, "The notes are short."), "what one that is done reported");
    click(&mut rt, "tool/legacy:31:s3");
    assert!(shows(&rt, "No such command: lint"));
}

#[test]
fn a_subagents_thread_is_read_in_place_of_the_tasks() {
    let mut rt = app("thread-agents");
    click(&mut rt, &format!("agent/open/{AGENT}"));
    assert!(shows(&rt, "I start with") && !shows(&rt, "Look into the routes") && shows(&rt, "Main thread"));
    click(&mut rt, "agent/open/legacy:33:s4");
    assert!(shows(&rt, "Count the routes.") && shows(&rt, "grep -c route src"));
    // Out of it level by level, then out of the task.
    escape(&mut rt);
    assert_eq!(rt.state.thread.viewing(&t()), Some(AGENT));
    escape(&mut rt);
    assert_eq!(rt.state.thread.viewing(&t()), None);
    assert!(rt.state.open.is_some() && shows(&rt, "Look into the routes"));
    escape(&mut rt);
    assert_eq!(rt.state.open, None);
}

#[test]
fn a_subagent_is_shown_where_it_is_in_the_thread() {
    let mut rt = app("thread-agent");
    click(&mut rt, "agent/open/legacy:33:s4");
    click(&mut rt, "agent/find");
    assert_eq!(rt.state.thread.viewing(&t()), None);
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("tool/legacy:33:s4")), "the one around it is unfolded");
}

#[test]
fn the_subagents_are_listed_beside_the_thread_or_under_a_button() {
    let mut rt = app("thread-agents");
    assert!(shows(&rt, "2 running · 2 done"));
    click(&mut rt, "agents/legacy:31:s2");
    assert_eq!(rt.state.thread.viewing(&t()), Some("legacy:31:s2"));

    let mut rt = app("thread-agents-menu");
    click(&mut rt, "agents/legacy:33:s4");
    assert_eq!((rt.state.over.clone(), rt.state.thread.viewing(&t())), (None, Some("legacy:33:s4")));
}

#[test]
fn a_finished_turn_is_one_line_until_it_is_unfolded() {
    let mut rt = app("thread-folded");
    assert!(shows(&rt, "Worked for 4m 12s · 2 steps · $0.412") && shows(&rt, "The routes are in"));
    assert!(shows(&rt, "· Interrupted") && !shows(&rt, "Turn complete"));
    assert!(!shown(&rt).iter().any(|e| e.key.as_deref() == Some("tool/legacy:11:c1")));
    click(&mut rt, "turn:legacy:11:c1/fold");
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("tool/legacy:11:c1")) && shows(&rt, "Turn complete"));
    // Without the experiment every step shows.
    std::sync::Arc::make_mut(&mut rt.state.board).hosts[0].settings.experiments.clear();
    settle(&mut rt);
    assert!(!shows(&rt, "Worked for") && shown(&rt).iter().any(|e| e.key.as_deref() == Some("tool/legacy:21:c3")));
}

#[test]
fn a_message_can_be_gone_back_to_from_its_bubble() {
    let mut rt = app("thread-folded");
    assert!(shows(&rt, "rewound"), "a rewind went back over the second");
    click(&mut rt, "rewind/10");
    assert_eq!(rt.state.over, Some(Over::Rewind(t())));
    assert!(shows(&rt, "Move the routes into a file of their own"));
}

#[test]
fn what_goes_on_in_the_background_is_stopped_from_over_the_composer() {
    let mut rt = app("thread-background");
    let calls = agreeing(&mut rt);
    assert!(shows(&rt, "The agent has ended its turn") && shows(&rt, "Watch the tests") && shows(&rt, "· running 42m") && shows(&rt, "Waiting on:"));
    assert!(shows(&rt, "localhost:5173") && shows(&rt, "· outlives its run") && shows(&rt, "tailcat forward abcdef0123456789 8080"));
    click(&mut rt, "background/stop/bash_1");
    assert_eq!(called(&calls, "tasks.stopBackground"), [json!({ "id": TASK, "background_id": "bash_1" })]);
    click(&mut rt, "server/stop/5173");
    assert_eq!(called(&calls, "tasks.stopServer"), [json!({ "id": TASK, "port": 5173 })]);
}

#[test]
fn a_server_on_another_computer_is_shared_with_this_one() {
    let mut rt = app("thread-background");
    let calls = answering(&mut rt, |m| Ok(if m == "tasks.forwardServer" { json!({ "address": "feed", "port": 5173 }) } else { Value::Null }));
    rt.state.link.url = "http://studio.local:4000".into();
    change(&mut rt.state, TASK, |t| t.servers[0].forwarded = Some("feed".into()));
    settle(&mut rt);
    click(&mut rt, "server/forward/5173");
    assert_eq!(called(&calls, "tasks.forwardServer"), [json!({ "id": TASK, "port": 5173 })]);
    assert_eq!(rt.state.task.shared, Some(Shared { port: 5173, command: "tailcat forward feed 5173".into(), here: Here::Not }));
    // The board has said that it is shared.
    rt.state.client = None;
    change(&mut rt.state, TASK, |t| t.servers[0].forwarded = Some("feed".into()));
    rt.state.task.shared = Some(Shared { port: 5173, command: String::new(), here: Here::At("http://127.0.0.1:5173/".into()) });
    settle(&mut rt);
    assert!(shows(&rt, "Forwarded here with tailcat:") && shows(&rt, "http://127.0.0.1:5173/"));
    // One that listens on every address is reached where the board is; one that doesn't isn't.
    let servers = &rt.state.task(&t()).unwrap().servers;
    let at: Vec<String> = servers.iter().map(|s| crate::background::address(s, &rt.state.link.url)).collect();
    assert_eq!(at, ["http://localhost:5173", "http://studio.local:8080"]);
}

fn has(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// Scrolls the thread until `key` is there, and clicks it with the pointer: `try_click` brings the
/// thread back to its end first.
fn reach(rt: &mut Runtime<State>, key: &str) {
    let list = crate::thread::list_key(&t());
    let (x, y) = middle(rt, &list);
    let [_, top, _, height] = shown(rt).iter().find(|e| e.key.as_deref() == Some(&list)).expect("the thread").rect;
    for _ in 0..60 {
        let at = shown(rt).iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
        match at {
            Some([left, at, w, h]) if at > top && at + h < top + height => {
                let (x, y) = (left + w / 2.0, at + h / 2.0);
                rt.pointer_move(x, y);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                return settle(rt);
            }
            Some([_, at, ..]) if at > y => rt.wheel(x, y, -90.0),
            _ => rt.wheel(x, y, 90.0),
        }
        settle(rt);
    }
    panic!("{key} isn't in the thread");
}

#[test]
fn a_change_of_the_board_is_approved_or_kept_off() {
    let mut rt = app("thread-approvals");
    let calls = agreeing(&mut rt);
    assert!(shows(&rt, "To look at the mail each morning"), "what a settled one was for");
    reach(&mut rt, "a4/allow");
    reach(&mut rt, "a2/deny");
    assert!(shows(&rt, "Security review") && shows(&rt, "issues → Send to the task's agent"));
    reach(&mut rt, "a1/allow");
    let said = |id: &str, decision: &str| json!({ "id": id, "answer": { "decision": decision } });
    assert_eq!(called(&calls, "permissions.answer"), [said("p-a4", "allow"), said("p-a2", "deny"), said("p-a1", "allow")]);
}

#[test]
fn a_mail_is_changed_before_it_goes() {
    let mut rt = app("thread-services");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "m1/edit");
    reach(&mut rt, "m1/subject");
    write(&mut rt, " tomorrow");
    assert!(shows(&rt, "Edited: it goes as you see it here."));
    reach(&mut rt, "m1/allow");
    let sent = &called(&calls, "permissions.answer")[0];
    assert_eq!(
        (&sent["id"], &sent["answer"]["input"]["subject"], &sent["answer"]["input"]["to"]),
        (&json!("p-m1"), &json!("Lunch tomorrow"), &json!("sam@example.com"))
    );
    assert_eq!(sent["answer"]["input"]["attachments"], json!(["menu.pdf"]), "what isn't shown goes along");
}

#[test]
fn an_event_says_when_and_with_whom() {
    let mut rt = app("thread-services");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "e1/allow");
    assert_eq!(called(&calls, "permissions.answer"), [json!({ "id": "p-e1", "answer": { "decision": "allow" } })]);
    assert!(shows(&rt, "Thu 24 Dec 2026, 12:00 – 13:00 (Pacific/Auckland)") && shows(&rt, "Google Meet"));
    // Without the experiment it is a tool like any other.
    std::sync::Arc::make_mut(&mut rt.state.board).hosts[0].settings.experiments.clear();
    settle(&mut rt);
    assert!(!shows(&rt, "Google Meet"));
}

#[test]
fn only_the_ticked_sign_ins_are_brought() {
    let mut rt = app("thread-services");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "s1/site/id.example.com");
    reach(&mut rt, "s1/site/shop.example.com");
    assert!(shows(&rt, "Bring 1 site"));
    reach(&mut rt, "s1/allow");
    let input = &called(&calls, "permissions.answer")[0]["answer"]["input"];
    assert_eq!((&input["sites"], &input["space_name"]), (&json!(["id.example.com"]), &json!("Shopping")));
}

#[test]
fn a_connection_is_looked_for_again_or_skipped() {
    let mut rt = app("thread-services");
    let calls = answering(&mut rt, |m| Ok(if m == "threads.checkConnection" { json!({ "connected": false, "problem": "Still nobody" }) } else { Value::Null }));
    reach(&mut rt, "legacy:44/check");
    assert!(shows(&rt, "Still nobody") && shows(&rt, "Still not connected."));
    reach(&mut rt, "legacy:44/skip");
    assert_eq!(called(&calls, "threads.skipConnection"), [json!({ "task_id": TASK, "request_id": "legacy:44" })]);
}

#[test]
fn a_quiz_is_answered_with_a_pick_words_or_code() {
    let mut rt = app("thread-quiz");
    let marks = json!({ "questions": [{ "id": "q1", "mark": "partly", "feedback": "Almost." }] });
    let calls = answering(&mut rt, move |m| Ok(if m == "learning.subject" { marks.clone() } else { Value::Null }));
    reach(&mut rt, "legacy:42/answer");
    assert!(called(&calls, "threads.answerQuestion").is_empty());
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert!(called(&calls, "threads.answerQuestion").is_empty(), "what it starts with is no answer");
    press(&mut rt, Key::Tab, Mods::NONE);
    write(&mut rt, "// done");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    let sent = &called(&calls, "threads.answerQuestion")[0];
    assert!(sent["text"].as_str().unwrap().contains("  // done") && sent["choices"] == json!([]));
    reach(&mut rt, "legacy:41/option/`f(&s)`");
    reach(&mut rt, "legacy:41/send");
    assert_eq!(called(&calls, "threads.answerQuestion")[1], json!({ "task_id": TASK, "request_id": "legacy:41", "choices": ["`f(&s)`"], "text": null }));
    let (x, y) = middle(&rt, &crate::thread::list_key(&t()));
    rt.wheel(x, y, 5000.0);
    settle(&mut rt);
    assert!(shows(&rt, "partly right") && shows(&rt, "Almost."));
}

#[test]
fn a_hint_can_be_asked_for() {
    let mut rt = app("thread-quiz");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "legacy:42/hint");
    assert_eq!(called(&calls, "threads.answerQuestion"), [json!({ "task_id": TASK, "request_id": "legacy:42", "choices": ["Hint"], "text": null })]);
}

#[test]
fn a_suggestion_is_taken_once_it_is_meant() {
    let mut rt = app("thread-suggested");
    let calls = answering(&mut rt, |m| Ok(if m == "tasks.unmerged" { json!({ "unmerged": true }) } else { Value::Null }));
    let acted = |calls: &Calls| called(calls, "threads.actOnSuggestion");
    assert!(shows(&rt, "2 to go") && shows(&rt, "Sent to merge") && shows(&rt, "Is this still wanted?"));
    click(&mut rt, "legacy:9/1/remind");
    assert_eq!(acted(&calls), [json!({ "task_id": TASK, "item_id": "legacy:9", "index": 1, "choice": "remind" })]);
    click(&mut rt, "legacy:9/0/delete");
    assert!(shows(&rt, "Really delete?") && acted(&calls).len() == 1);
    click(&mut rt, "legacy:9/0/done");
    assert!(shows(&rt, "Its work isn't merged. Move it anyway?") && acted(&calls).len() == 1);
    click(&mut rt, "legacy:9/0/done");
    assert_eq!(acted(&calls)[1]["choice"], "done");
}

#[test]
fn an_answer_that_comes_late_goes_as_a_message() {
    let mut rt = app("thread-late");
    let calls = agreeing(&mut rt);
    assert!(shows(&rt, "answered by message") && shows(&rt, "with lines"));
    assert!(shows(&rt, "Your answers go to it as your message.") && !has(&rt, "l2/dismiss"));
    assert!(shows(&rt, "Fewer lines, please") && shows(&rt, "Your approval rule Bash(rm *) asks first") && !has(&rt, "l4/always"));
    reach(&mut rt, "l2/q/Cards");
    assert_eq!(called(&calls, "permissions.answer"), [json!({ "id": "p-l2", "answer": { "decision": "allow", "answers": [["Cards"]] } })]);
    assert!(shows(&rt, "| a  |"), "what a pick looks like");
}

#[test]
fn a_subagents_request_leads_to_its_thread() {
    let mut rt = app("thread-agents");
    click(&mut rt, "legacy:35/from");
    assert_eq!(rt.state.thread.viewing(&t()), Some("legacy:33:s4"));
}

/// Clicks a link in the thread's words.
fn follow(rt: &mut Runtime<State>, words: &str) {
    let link = shown(rt).into_iter().find(|e| e.role == "link" && e.accessible_name.as_deref() == Some(words)).unwrap_or_else(|| panic!("no link {words}"));
    let [x, y, w, h] = link.rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(rt);
}

#[test]
fn a_task_that_is_named_opens() {
    let mut rt = app("thread-made");
    let links: Vec<String> = shown(&rt).into_iter().filter(|e| e.role == "link").filter_map(|e| e.accessible_name).collect();
    assert!(
        links.ends_with(&["HE-165", "Work:RN-9", "HE-178", "the document", "https://example.com/rune"].map(str::to_owned)),
        "{links:?}: not one that is code or that isn't there"
    );
    follow(&mut rt, "HE-178");
    assert_eq!(rt.state.open, Some(task_ref("t-178")));
    let mut rt = app("thread-made");
    follow(&mut rt, "Work:RN-9");
    assert_eq!(rt.state.open.as_ref().map(|t| t.host.as_str()), Some(crate::scenes::LAPTOP));
}

#[test]
fn a_link_to_a_document_opens_on_this_board() {
    let mut rt = app("thread-made");
    follow(&mut rt, "the document");
    follow(&mut rt, "https://example.com/rune");
    assert_eq!(rt.take_url_requests(), [format!("{}/docs/work/d/plan", rt.state.link.url), "https://example.com/rune".to_owned()]);
}

#[test]
fn what_an_agent_made_stands_for_its_call() {
    let mut rt = app("thread-made");
    assert!(shows(&rt, "The board, drawn") && shows(&rt, "Edited an image"), "a call that goes on is a call");
    click(&mut rt, &format!("picture/{:032x}", 1));
    assert!(matches!(&rt.state.over, Some(Over::Picture(_, f)) if f.name == "dog.png"));
    escape(&mut rt);
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    let calls = answering(&mut rt, |_| Ok(json!({ "data": huntaway_client::logic::base64::encode(b"<p>Hi</p>") })));
    click(&mut rt, "page/p1/open");
    let mut opened = Vec::new();
    until(&mut rt, &wakes, "page", |rt| {
        opened.extend(rt.take_path_requests());
        !opened.is_empty()
    });
    assert_eq!(called(&calls, "attachments.get").last().unwrap()["name"], "board.html");
    let opened = opened.remove(0).path;
    let page = std::fs::read_to_string(&opened).unwrap();
    assert!(page.contains("&lt;p&gt;Hi&lt;/p&gt;") && page.contains("The board, drawn"));
    std::fs::remove_dir_all(opened.parent().unwrap()).unwrap();
}

#[test]
fn the_pull_request_an_agent_waits_for_opens() {
    let mut rt = app("thread-made");
    assert!(shows(&rt, "Waiting: CI on the pull request"));
    click(&mut rt, "wait/pr");
    assert_eq!(rt.take_url_requests(), ["https://github.com/dire-kiwi/huntaway/pull/156"]);
}

#[test]
fn googles_set_up_is_gone_through_and_the_request_looks_again() {
    let mut rt = app("thread-services");
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "assistant.google" => json!({ "connected": false, "host": "studio", "consent_port": 8000, "client_secret": { "path": "~/secret.json" } }),
            "assistant.setupGoogle" => json!({ "connected": true, "account": "sam@example.com", "server": { "on": true }, "host": "studio" }),
            _ => json!({ "connected": true }),
        })
    });
    settle(&mut rt);
    let key = shown(&rt).into_iter().filter_map(|e| e.key).find(|k| k.ends_with("/setup")).expect("a way to set it up");
    reach(&mut rt, &key);
    assert!(shows(&rt, "Not connected") && shows(&rt, "chmod 600 ~/secret.json"));
    click(&mut rt, "google/setup");
    assert!(shows(&rt, "Connected as sam@example.com") && !shows(&rt, "How to connect"));
    click(&mut rt, "google/check");
    assert_eq!(called(&calls, "assistant.google").last().unwrap()["check"], true);
    click(&mut rt, "google/settings");
    assert_eq!(called(&calls, "threads.checkConnection"), [json!({ "task_id": TASK, "request_id": "legacy:44" })]);
    assert_eq!((&rt.state.page, &rt.state.over), (&crate::page::Page::Settings(crate::settings::Tab::Assistant), &None));
}

#[test]
fn a_tasks_pictures_are_in_its_details() {
    let mut rt = app("task-details");
    let calls = answering(&mut rt, |method| {
        Ok(if method == "images.ofTask" { json!([{ "id": "g1", "name": "dog.png", "title": "A sheepdog" }]) } else { Value::Null })
    });
    rt.state.reread(&["images.ofTask"]);
    settle(&mut rt);
    assert_eq!(called(&calls, "images.ofTask")[0], json!({ "task_id": rt.state.open.as_ref().unwrap().id }));
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("picture/g1")));
}
