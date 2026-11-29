//! agents/titles/text.test.ts, case for case.

use huntaway_agents::titles::text::{
    AGENT_CHARS, MESSAGE_CHARS, MESSAGES, RefreshTask, Refreshes, Steering, clean, new_title,
    refresh_input, worth_asking,
};

fn count(s: &str, w: &str) -> usize {
    s.matches(w).count()
}

fn steer(text: &str, from_agent: bool) -> Steering {
    Steering {
        text: text.into(),
        from_agent,
    }
}

type Replies = Vec<(Option<String>, String)>;

fn r(said: Option<&str>, text: &str) -> (Option<String>, String) {
    (said.map(str::to_owned), text.to_owned())
}

#[test]
fn refresh_input_has_the_users_messages_with_what_the_agent_asked() {
    let mut task = RefreshTask {
        title: "Fix login".into(),
        description: "The login page 500s".into(),
        steering: vec![
            steer("and the logout page", false),
            steer("from another agent", true),
        ],
        queued_user_text: Some("then deploy it".into()),
    };
    let question = format!("{}Should I fix the session too?", "x".repeat(400));
    let replies: Replies = vec![r(None, "Use the new API"), r(Some(&question), "Yes")];
    assert_eq!(
        refresh_input(&task, &replies, Some("Merged. What next?"), 0),
        format!(
            "<title>Fix login</title>\n\n<task>\nThe login page 500s\n</task>\n\n<message>\nUse the new API\n</message>\n\n<message>\n<agent>…{}Should I fix the session too?</agent>\nYes\n</message>\n\n<message>\n<agent>Merged. What next?</agent>\nand the logout page\n</message>\n\n<message>\nthen deploy it\n</message>\n",
            "x".repeat(AGENT_CHARS - 29)
        )
    );
    let many: Replies = (0..MESSAGES + 5)
        .map(|i| (None, format!("{i}{}", "y".repeat(MESSAGE_CHARS))))
        .collect();
    task.steering = vec![];
    task.queued_user_text = None;
    let input = refresh_input(&task, &many, None, 0);
    assert_eq!(refresh_input(&task, &many[5..], None, 5), input);
    assert!(
        input.contains("(5 earlier messages left out)")
            && !input.contains("\n4y")
            && input.contains("\n5y"),
        "{input}"
    );
    assert!(
        input.contains(&format!(
            "\n34{}…\n</message>",
            "y".repeat(MESSAGE_CHARS - 2)
        )),
        "{input}"
    );
}

#[test]
fn replies_keep_the_title_or_give_a_short_one() {
    assert_eq!(
        new_title("Add a logout button", "Fix login").as_deref(),
        Some("Add a logout button")
    );
    assert_eq!(new_title(&clean("KEEP"), "Fix login"), None);
    assert_eq!(new_title(&clean("Keep."), "Fix login"), None);
    assert_eq!(new_title(&clean("`KEEP`"), "Fix login"), None);
    assert_eq!(new_title("", "Fix login"), None);
    assert_eq!(
        new_title(
            "Agent-controlled project settings with approval gate, no delete and a sturdier update",
            "Fix login"
        ),
        None
    );
}

#[test]
fn a_sentence_saying_to_keep_the_title_keeps_it() {
    assert_eq!(
        clean("Keep the task title “Say hello”"),
        "Keep the task title “Say hello"
    );
    assert_eq!(
        new_title(&clean("Keep the task title “Say hello”."), "Say hello"),
        None
    );
    assert_eq!(
        new_title(&clean("Keep the task title “Say hello”"), "Say hello"),
        None
    );
    for r in [
        "KEEP: the title still fits",
        "KEEP — nothing changed",
        "Keep the current title",
        "Keep the task's title unchanged",
        "Keep it as is",
        "Keep “Say hello”",
        "Keep the title as “Say hello”",
        "Keep the existing title 'Say hello' unchanged",
        "The title still fits",
        "The current title is fine",
        "No change",
        "Keep “Say hello” as the title",
        "Keep the title unchanged: “Say hello”",
        "Keep the title as is: Say hello",
        "The title “Say hello” still fits",
        "Keep as is",
        "Keep unchanged",
        "Keep — nothing changed",
        "Title unchanged",
        "Unchanged",
        "No changes",
        "No changes needed",
        "No title change",
    ] {
        assert_eq!(new_title(&clean(r), "Say hello"), None, "{r}");
    }
    for (r, current) in [
        ("Keep sessions alive after logout", "Fix login"),
        ("Keep the title bar visible on scroll", "Fix the header"),
        (
            "Keep the task title in sync with the branch",
            "Rename branches",
        ),
        ("Keep dark mode in sync across tabs", "Dark mode"),
        ("Keep it simple", "Fix login"),
        ("Keeper of the logs", "Fix login"),
        ("Keep the task list sorted", "Say hello"),
        ("Say hello in French", "Say hello"),
    ] {
        assert_eq!(new_title(&clean(r), current).as_deref(), Some(r), "{r}");
    }
}

#[test]
fn links_and_attachments_alone_dont_ask_for_a_title() {
    assert!(!worth_asking("  https://example.com/shot.png\n"));
    assert!(!worth_asking(
        "Attached files:\n- /data/attachments/0123/shot.png"
    ));
    assert!(!worth_asking(""));
    assert!(worth_asking("see https://example.com/shot.png"));
    assert!(worth_asking(
        "Make it blue\n\nAttached files:\n- /data/attachments/0123/shot.png"
    ));
}

#[test]
fn a_refresh_that_ends_late_isnt_taken_for_a_later_one() {
    let mut s = Refreshes::default();
    let a = s.begin("t");
    let b = s.begin("t");
    assert!(s.end("t", b));
    let c = s.begin("t");
    assert!(!s.end("t", a), "A is out of date");
    assert!(s.end("t", c), "C is the latest");
    assert!(!s.end("t", c));
}

#[test]
fn a_message_sent_again_goes_once() {
    let mut task = RefreshTask {
        title: "Fix login".into(),
        description: String::new(),
        steering: vec![],
        queued_user_text: Some("wrong browser ".into()),
    };
    let input = refresh_input(&task, &[r(None, "wrong browser")], None, 0);
    assert_eq!(count(&input, "wrong browser"), 1, "{input}");
    let input = refresh_input(
        &task,
        &[r(None, "wrong browser"), r(None, "wrong browser")],
        None,
        0,
    );
    assert_eq!(count(&input, "wrong browser"), 1, "{input}");

    let replies: Replies = vec![
        r(Some("A: add a cache; B: add search"), "Use option B"),
        r(Some("A: keep the index; B: replace it"), "Use option B"),
    ];
    task.queued_user_text = None;
    let input = refresh_input(&task, &replies, None, 0);
    assert!(
        count(&input, "Use option B") == 2
            && input.contains("<agent>A: keep the index; B: replace it</agent>\nUse option B"),
        "{input}"
    );
    task.queued_user_text = Some("Use option B".into());
    let input = refresh_input(
        &task,
        &replies[..1],
        Some("A: keep the index; B: replace it"),
        0,
    );
    assert!(
        count(&input, "Use option B") == 2
            && input.contains("<agent>A: keep the index; B: replace it</agent>\nUse option B"),
        "{input}"
    );
}

#[test]
fn clean_strips_decoration() {
    assert_eq!(
        clean("\"Generate task titles with Haiku.\"\n"),
        "Generate task titles with Haiku"
    );
    assert_eq!(clean("Title: **Add login**"), "Add login");
    assert_eq!(
        clean("Wire the flow to call `claude -p` for the title."),
        "Wire the flow to call `claude -p` for the title"
    );
}
