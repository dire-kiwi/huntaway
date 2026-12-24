use std::io::Write;

use serde_json::json;

use super::super::subagents::{INVOKE, MANAGE, SEND};
use super::*;
use crate::agents::codex::items::text_of;

/// Antigravity's folder, which goes when this is dropped.
struct Home(String);
impl Home {
    fn new() -> Self {
        Self(format!("{}/huntaway-test-{}", std::env::temp_dir().display(), crate::platform::text::uuid()))
    }
    fn log(&self, id: &str, file: &str) -> String {
        format!("{}/antigravity-cli/brain/{id}/.system_generated/logs/{file}", self.0)
    }
    fn write(&self, id: &str, file: &str, text: &str) {
        let path = self.log(id, file);
        std::fs::create_dir_all(path.rsplit_once('/').unwrap().0).unwrap();
        std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }
    fn add(&self, id: &str, steps: &[(i64, Value)]) {
        for (n, step) in steps {
            let mut step = step.clone();
            step["step_index"] = json!(n);
            self.write(id, "transcript_full.jsonl", &format!("{step}\n"));
        }
    }
    fn watcher(&self) -> Watcher {
        Watcher::new("r1", "main", vec![self.0.clone()])
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn planned(content: &str, calls: &[(&str, Value)]) -> Value {
    let calls: Vec<Value> = calls.iter().map(|(name, args)| json!({"name": name, "args": args})).collect();
    json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": content, "tool_calls": calls})
}
fn done(content: &str) -> Value {
    json!({"type": "GENERIC", "status": "DONE", "content": content})
}
fn made(id: &str) -> Value {
    done(&format!("Created At: t\nCompleted At: t\nCreated the following subagent:\n{}\n", json!({"conversationId": id})))
}
fn message(from: &str, text: &str) -> Value {
    json!({"type": "SYSTEM_MESSAGE", "status": "DONE", "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={from} content={text}\n</SYSTEM_MESSAGE>")})
}
fn invoked(role: &str, prompt: &str) -> (&'static str, Value) {
    (INVOKE, json!({"Role": role, "Prompt": prompt}))
}
fn input(role: &str, prompt: &str) -> Input {
    Input::read(&json!({"Role": role, "Prompt": prompt}))
}
/// What the lines say of subagents' ends, and how many others there are.
fn ends(lines: &[Value]) -> Vec<String> {
    let of = |l: &Value| {
        let states = l["params"]["item"]["agentsStates"].as_object();
        let state = states.and_then(|s| s.iter().next()).map(|(id, s)| format!("{id} {} {}", text_of(s, "status"), text_of(s, "message")).trim().to_owned());
        state.or_else(|| (l["method"] == "thread/closed").then(|| format!("{} closed", text_of(&l["params"], "threadId"))))
    };
    lines.iter().filter_map(of).collect()
}

#[test]
fn a_subagent_is_followed_while_it_waits_and_after() {
    let home = Home::new();
    home.add("main", &[(1, planned("", &[invoked("Checker", "Run the check.")])), (2, made("c"))]);
    let mut w = home.watcher();
    assert_eq!(w.started("1", "r1:sub:1", input("Checker", "Run the check.")), (Some("c".into()), vec![]));
    let command = ("run_command", json!({"CommandLine": "vp check"}));
    home.add("c", &[(1, planned("", &[command])), (2, done("Tool is running as a background task with task id: c/task-2"))]);
    home.add("c", &[(3, planned("Waiting for it.", &[]))]);
    // Half a line is no line yet.
    home.write("c", "transcript_full.jsonl", "{\"step_index\": 4,");
    assert_eq!((ends(&w.poll().0), w.interval()), (vec![], Some(Duration::from_millis(200))));
    home.write("c", "transcript_full.jsonl", " \"type\": \"OTHER\"}\n");
    home.add("c", &[(5, message("c/task-2", "finished")), (6, planned("", &[(SEND, json!({"Recipient": "main", "Message": "It passed."}))]))]);
    home.add("c", &[(7, done("sent")), (8, planned("Reported.", &[]))]);
    assert_eq!((ends(&w.poll().0), w.interval()), (vec!["c completed It passed.".into()], Some(Duration::from_secs(1))));

    w.wake("c");
    assert_eq!(w.interval(), Some(Duration::from_millis(200)));
    home.add("c", &[(9, message("main", "And now?")), (10, planned("Still fine.", &[]))]);
    assert_eq!(ends(&w.poll().0), ["c running", "c completed Still fine."]);
    home.add("main", &[(3, message("c", "A last word"))]);
    assert_eq!((ends(&w.poll().0), ends(&w.finish(false).0)), (vec!["c completed A last word".into()], vec![]));
}

#[test]
fn calls_find_their_subagents_whichever_comes_first() {
    let home = Home::new();
    let mut w = home.watcher();
    let long = |c: &str| format!("Audit {c}:\n{}\nEnd.", c.repeat(2600));
    // Nothing is known yet, so it goes by a name of ours until it is found.
    assert_eq!(w.started("a", "r1:sub:a", input("Auditor", &long("A"))), (None, vec![]));
    assert_eq!(w.interval(), Some(Duration::from_millis(200)));
    let cut = |c: &str| {
        let text = json!(long(c)).to_string();
        json!({"Role": "\"Auditor\"", "Prompt": format!("{}\n<truncated 900 bytes>", &text[..1800])})
    };
    let steps = [planned("", &[(INVOKE, cut("A")), (INVOKE, cut("B"))]), made("sub-a"), made("sub-b")];
    for (n, mut step) in steps.into_iter().enumerate() {
        step["step_index"] = json!(n);
        home.write("main", "transcript.jsonl", &format!("{step}\n"));
    }
    assert_eq!(w.started("b", "r1:sub:b", input("Auditor", &long("B"))), (Some("sub-b".into()), vec![("a".into(), "sub-a".into())]));
    home.add("sub-a", &[(1, planned("Fine.", &[]))]);
    assert_eq!(ends(&w.poll().0), ["r1:sub:a completed Fine."]);
    assert_eq!(ends(&w.finish(true).0), ["sub-b errored"]);
}

#[test]
fn subagents_of_subagents_end_with_them() {
    let home = Home::new();
    home.add("main", &[(1, planned("", &[invoked("Lead", "Lead it.")])), (2, made("lead"))]);
    let mut w = home.watcher();
    w.started("1", "x", input("Lead", "Lead it."));
    home.add("lead", &[(1, planned("", &[invoked("One", "1"), invoked("Two", "2")])), (2, made("one")), (3, made("two"))]);
    home.add("one", &[(1, planned("", &[("read_file", json!({"Path": "/a"}))]))]);
    let begun: Vec<String> = w.poll().0.iter().filter(|l| l["method"] == "thread/started").map(|l| text_of(&l["params"]["thread"], "id").to_owned()).collect();
    assert_eq!(begun, ["one", "two"]);
    home.add("lead", &[(4, planned("", &[(MANAGE, json!({"Action": "kill", "ConversationIds": ["one"]}))]))]);
    assert_eq!(ends(&w.poll().0), ["one closed"]);
    assert_eq!(ends(&w.killed(Some(&["lead"]))), ["lead closed", "two closed"]);
    assert_eq!((ends(&w.killed(None)), ends(&w.finish(false).0)), (vec![], vec![]));
}

#[test]
fn what_an_earlier_run_did_is_not_said_again() {
    let home = Home::new();
    home.add("main", &[(1, planned("", &[invoked("Old", "Old.")])), (2, made("old")), (3, message("old", "Done long ago"))]);
    home.add("old", &[(1, planned("", &[invoked("Older", "Older.")])), (2, made("older")), (3, message("older", "ok")), (4, planned("Done.", &[]))]);
    home.add("older", &[(1, planned("Done too.", &[]))]);
    let mut w = home.watcher();
    w.skip_existing();
    assert_eq!((w.poll().0, w.tracked.len()), (vec![], 2));
    home.add("main", &[(4, message("old", "One more thing"))]);
    assert_eq!(ends(&w.poll().0).len(), 1);
}
