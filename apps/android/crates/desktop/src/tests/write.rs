//! What goes with a message as it is written: commands, references, files, the model, and speech.

use huntaway_client::logic::{base64, speech};
use rune::ClipboardContent;

use super::*;

/// What the host answers for a file.
const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#;

const CTRL: Mods = Mods { cmd: true, ctrl: true, ..Mods::NONE };

fn t() -> TaskRef {
    task_ref(TASK)
}

fn said(rt: &Runtime<State>) -> &str {
    rt.state.composer.text(&t())
}

/// The scene with the message's field focused, its caret at the end.
fn writing(scene: &str) -> Runtime<State> {
    let mut rt = app(scene);
    click(&mut rt, &composer::owner(&t()));
    let edit = &mut rt.state.composer.draft(&t()).edit;
    edit.set_caret(edit.text.len());
    settle(&mut rt);
    rt
}

fn lit(rt: &Runtime<State>) -> Option<String> {
    let line = |e: &ElementInfo| e.role == "option" && e.fill == crate::theme::hover();
    shown(rt).into_iter().find(line).and_then(|e| e.key)
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

/// Wakes as the window would when something came for the app.
fn waking(rt: &mut Runtime<State>) -> Receiver<()> {
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    wakes
}

/// A folder of the test's own.
fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("huntaway-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn uploads(method: &str) -> Result<Value, CallError> {
    Ok(if method == "attachments.upload" { json!({ "id": "f1", "name": "notes.txt", "path": "/data/attachments/f1/notes.txt" }) } else { Value::Null })
}

#[test]
fn a_command_is_picked_with_the_keys_or_the_mouse() {
    let mut rt = writing("composer-commands");
    assert!(there(&rt, "command//deploy") && lit(&rt).as_deref() == Some("command//compact"));
    press(&mut rt, Key::Down, Mods::NONE);
    assert_eq!(lit(&rt).as_deref(), Some("command//plan"));
    press(&mut rt, Key::Up, Mods::NONE);
    press(&mut rt, Key::Up, Mods::NONE);
    assert_eq!(lit(&rt).as_deref(), Some("command//review"), "it goes round");
    write(&mut rt, "da");
    assert_eq!(lit(&rt).as_deref(), Some("command//dataviz"), "what is written starts the list again");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(said(&rt), "/dataviz ");
    assert!(shows(&rt, "Charts, graphs and dashboards") && !there(&rt, "command//dataviz"), "it says what the command is");

    let mut rt = writing("composer-commands");
    click(&mut rt, "command//plan");
    write(&mut rt, "it");
    assert_eq!(said(&rt), "/plan it", "the field has the keyboard again");
}

#[test]
fn a_closed_list_of_commands_stays_closed_until_another_is_written() {
    let mut rt = writing("composer-commands");
    escape(&mut rt);
    assert!(!there(&rt, "command//deploy") && rt.state.open.is_some(), "Escape closed the list alone");
    write(&mut rt, "de");
    assert!(!there(&rt, "command//deploy"));
    write(&mut rt, " it");
    press(&mut rt, Key::Command('a'), CTRL);
    write(&mut rt, "/");
    assert!(there(&rt, "command//deploy"));
}

#[test]
fn a_command_written_out_is_sent() {
    let mut rt = writing("composer-commands");
    let calls = agreeing(&mut rt);
    write(&mut rt, "deploy");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(called(&calls, "tasks.send")[0]["text"], "/deploy");
}

#[test]
fn an_output_style_is_picked_by_its_name() {
    let mut rt = writing("composer-commands");
    write(&mut rt, "output-style ");
    assert!(shows(&rt, "current") && there(&rt, "command/Terse"));
    write(&mut rt, "te");
    press(&mut rt, Key::Tab, Mods::NONE);
    assert_eq!(said(&rt), "/output-style Terse");
}

#[test]
fn a_project_or_a_task_is_named_by_its_key() {
    let mut rt = writing("composer-named");
    assert!(there(&rt, "mention/HE-165"));
    let first = lit(&rt).expect("a line of the list");
    press(&mut rt, Key::Down, Mods::NONE);
    assert_ne!(lit(&rt).as_ref(), Some(&first));
    press(&mut rt, Key::Up, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(said(&rt), "Look at HE-165 and LAP, then HE ");
    write(&mut rt, "@word");
    click(&mut rt, "ref/studio:t-165");
    write(&mut rt, "now");
    assert_eq!(said(&rt), "Look at HE-165 and LAP, then HE HE-165 now");
    write(&mut rt, " @HE");
    escape(&mut rt);
    assert!(lit(&rt).is_none() && rt.state.open.is_some());
    write(&mut rt, "-1");
    assert!(lit(&rt).is_some(), "writing on asks again");
}

#[test]
fn files_are_picked_dropped_or_pasted_and_go_with_the_message() {
    let dir = folder("sent");
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let mut rt = writing("task");
    let wakes = waking(&mut rt);
    let calls = answering(&mut rt, uploads);
    let owner = composer::owner(&t());
    let come = |rt: &mut Runtime<State>| {
        until(rt, &wakes, "file", |rt| there(rt, "download/f1"));
    };

    click(&mut rt, &format!("{owner}/attach"));
    assert!(rt.file_dialog_multiple());
    rt.resolve_file_dialog_files(Some(vec![notes.clone()])).unwrap();
    come(&mut rt);
    assert_eq!(called(&calls, "attachments.upload"), [json!({ "name": "notes.txt", "data": base64::encode(b"hello") })]);
    click(&mut rt, "file/f1/remove");
    assert!(!there(&rt, "download/f1"));

    let at = middle(&rt, &owner);
    rt.drop_files(vec![notes.clone()], Some(at));
    come(&mut rt);
    click(&mut rt, "file/f1/remove");

    click(&mut rt, &owner);
    rt.paste_content(ClipboardContent::new(notes.to_string_lossy()).with_files([notes]));
    come(&mut rt);
    assert_eq!((said(&rt), called(&calls, "attachments.upload").len()), ("", 3), "a file's path isn't pasted beside it");

    write(&mut rt, "Read this");
    press(&mut rt, Key::Enter, Mods::NONE);
    let sent = called(&calls, "tasks.send")[0]["text"].as_str().unwrap().to_owned();
    assert!(sent.starts_with("Read this") && sent.contains("/data/attachments/f1/notes.txt"), "{sent}");
    assert!(!there(&rt, "download/f1") && said(&rt).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_picture_is_pasted_as_a_file() {
    let mut rt = writing("task");
    let wakes = waking(&mut rt);
    let calls = answering(&mut rt, uploads);
    let png = rune::ClipboardImage::from_rgba(1, 1, &[255, 0, 0, 255]).unwrap();
    rt.paste_content(ClipboardContent::new("").with_image(png));
    until(&mut rt, &wakes, "picture", |rt| there(rt, "download/f1"));
    let name = called(&calls, "attachments.upload")[0]["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("pasted-20") && name.ends_with(".png") && !name.contains(':'), "{name}");
}

#[test]
fn a_file_that_cant_go_says_why() {
    let dir = folder("large");
    let large = dir.join("video.mp4");
    std::fs::File::create(&large).unwrap().set_len((10 << 20) + 1).unwrap();
    let mut rt = writing("task");
    let wakes = waking(&mut rt);
    let calls = answering(&mut rt, |_| Err(refused("The host is full.")));
    let at = middle(&rt, &composer::owner(&t()));
    rt.drop_files(vec![large], Some(at));
    until(&mut rt, &wakes, "refusal", |rt| shows(rt, "video.mp4 is larger than 10 MB"));
    rt.drop_files(vec![dir.clone()], Some(at));
    until(&mut rt, &wakes, "refusal", |rt| shows(rt, "is a folder"));
    assert!(called(&calls, "attachments.upload").is_empty());
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    rt.drop_files(vec![dir.join("a.txt")], Some(at));
    until(&mut rt, &wakes, "refusal", |rt| shows(rt, "The host is full."));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_queued_message_comes_back_with_its_files() {
    let mut rt = app("composer-files");
    rt.state.composer.draft(&t()).files = crate::attach::Files::default();
    let queued = rt.state.task(&t()).unwrap().queued_message.clone();
    answering(&mut rt, move |method| Ok(if method == "tasks.dropQueued" { json!({ "queued_message": queued }) } else { Value::Null }));
    click(&mut rt, &format!("{}/unqueue", composer::owner(&t())));
    assert_eq!(said(&rt), "And read the log");
    assert!(there(&rt, "file/0af2/remove"));
}

#[test]
fn a_file_is_looked_at_and_saved() {
    let dir = folder("saved");
    let mut rt = app("composer-files");
    answering(&mut rt, |method| Ok(if method == "attachments.get" { json!({ "data": base64::encode(SVG) }) } else { Value::Null }));
    click(&mut rt, "file/0af2/remove");
    click(&mut rt, "download/0af2");
    assert_eq!(rt.file_dialog().unwrap().1.file_name.as_deref(), Some("server.log"));
    rt.resolve_file_dialog(Some(dir.join("server.log"))).unwrap();
    settle(&mut rt);
    assert_eq!(std::fs::read(dir.join("server.log")).unwrap(), SVG);

    click(&mut rt, "file/0af1/remove");
    click(&mut rt, "picture/0af1");
    assert!(there(&rt, "picture"));
    click(&mut rt, "picture/download");
    rt.resolve_file_dialog(Some(dir.join("board.svg"))).unwrap();
    settle(&mut rt);
    assert_eq!(std::fs::read(dir.join("board.svg")).unwrap(), SVG);
    escape(&mut rt);
    assert!(!there(&rt, "picture") && rt.state.open.is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_model_and_an_effort_are_picked_for_the_thread() {
    let mut rt = app("task");
    let calls = agreeing(&mut rt);
    let patches = |calls: &Calls| called(calls, "tasks.update").into_iter().map(|c| c["patch"].clone()).collect::<Vec<_>>();
    click(&mut rt, "model-trigger");
    click(&mut rt, "model/haiku");
    click(&mut rt, "effort-trigger");
    click(&mut rt, "effort/high");
    click(&mut rt, "model-trigger");
    click(&mut rt, "model/none");
    assert_eq!(patches(&calls), [json!({ "model": "haiku" }), json!({ "effort": "high" }), json!({ "model": null })]);

    click(&mut rt, "model-trigger");
    click(&mut rt, "model/other");
    press(&mut rt, Key::Command('a'), CTRL);
    write(&mut rt, "claude-opus-5-5");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(patches(&calls)[3], json!({ "model": "claude-opus-5-5" }));
    click(&mut rt, "model-trigger");
    click(&mut rt, "model/other");
    write(&mut rt, "nothing");
    escape(&mut rt);
    assert!(there(&rt, "model-trigger") && patches(&calls).len() == 4, "Escape keeps what it was");
}

#[test]
fn codexs_models_are_the_ones_it_lists() {
    let mut rt = app("task");
    change(&mut rt.state, TASK, |t| (t.claude_config_id, t.model) = (Some("c-codex".into()), None));
    let all = json!([{ "id": "sol", "name": "Sol", "is_default": true, "efforts": ["low", "high"] }, { "id": "luna", "name": "Luna", "efforts": ["low"] }]);
    let calls = answering(&mut rt, move |method| Ok(if method == "configs.models" { all.clone() } else { Value::Null }));
    settle(&mut rt);
    assert!(shows(&rt, "Default model (sol)"));
    click(&mut rt, "model-trigger");
    assert!(there(&rt, "model/luna") && !there(&rt, "model/opus"));
    click(&mut rt, "model/luna");
    assert_eq!(called(&calls, "tasks.update")[0]["patch"], json!({ "model": "luna" }));
    click(&mut rt, "effort-trigger");
    assert!(there(&rt, "effort/low") && !there(&rt, "effort/max"));
}

#[test]
fn a_model_that_stands_in_for_the_picked_one_is_named() {
    let mut rt = app("task");
    let stands_in = serde_json::from_value(json!({ "from": "opus", "to": "sonnet", "reason": "refusal", "at": "2026-01-01T00:00:00.000Z" })).unwrap();
    change(&mut rt.state, TASK, |t| t.model_fallback = Some(stands_in));
    settle(&mut rt);
    assert!(there(&rt, "fallback") && shows(&rt, "sonnet"));
}

/// The app as it may be dictated to, with what was said written down as `words`.
fn dictated(words: &'static str) -> (Runtime<State>, Receiver<()>, Calls) {
    let mut rt = writing("composer-files");
    let wakes = waking(&mut rt);
    let calls = answering(&mut rt, move |method| Ok(if method == "speech.transcribe" { json!({ "text": words }) } else { Value::Null }));
    (rt, wakes, calls)
}

fn listens(rt: &mut Runtime<State>, wakes: &Receiver<()>) {
    until(rt, wakes, "recording", |rt| rt.state.dictation.is_recording());
}

/// Two seconds of a voice.
fn speak(rt: &Runtime<State>) {
    rt.state.dictation.hear(&vec![0.25; speech::RATE as usize * 2]);
}

#[test]
fn what_is_said_is_written_where_the_caret_is() {
    let (mut rt, wakes, calls) = dictated("the board");
    write(&mut rt, "Look at now");
    for _ in 0..4 {
        press(&mut rt, Key::Left, Mods::NONE);
    }
    click(&mut rt, &format!("{}/dictate", composer::owner(&t())));
    listens(&mut rt, &wakes);
    speak(&rt);
    click(&mut rt, "dictate/finish");
    let audio = called(&calls, "speech.transcribe")[0]["audio"].as_str().unwrap().to_owned();
    assert!(base64::decode(&audio).unwrap().len() >= speech::RATE as usize * 4, "16 bits a sample");
    assert_eq!(said(&rt), "Look at the board now");
    write(&mut rt, ",");
    assert_eq!(said(&rt), "Look at the board, now", "the caret is after it");
}

#[test]
fn a_recording_is_ended_with_the_shortcut_and_dropped_with_escape() {
    let (mut rt, wakes, calls) = dictated("hello");
    let shortcut = KeyEvent { key: Key::Command('d'), mods: Mods { shift: true, ..CTRL } };
    let tap = |rt: &mut Runtime<State>| {
        rt.key(shortcut.clone());
        settle(rt);
    };
    // However slow this computer is between the two.
    let lets_go_after = |rt: &mut Runtime<State>, long: bool| {
        rt.state.dictation.down_for(long);
        rt.key_up(shortcut.clone());
        settle(rt);
    };
    let lets_go = |rt: &mut Runtime<State>| lets_go_after(rt, false);
    tap(&mut rt);
    lets_go(&mut rt);
    listens(&mut rt, &wakes);
    speak(&rt);
    escape(&mut rt);
    assert!(!rt.state.dictation.is_recording() && called(&calls, "speech.transcribe").is_empty() && rt.state.open.is_some());

    tap(&mut rt);
    lets_go(&mut rt);
    listens(&mut rt, &wakes);
    speak(&rt);
    tap(&mut rt);
    assert_eq!(said(&rt), "hello");
    lets_go(&mut rt);
    assert_eq!(called(&calls, "speech.transcribe").len(), 1);

    // Held down while speaking: letting go ends it.
    tap(&mut rt);
    listens(&mut rt, &wakes);
    tap(&mut rt);
    assert!(rt.state.dictation.is_recording(), "the key repeats while it is held");
    speak(&rt);
    lets_go_after(&mut rt, true);
    assert_eq!(called(&calls, "speech.transcribe").len(), 2);

    // Too short to have said anything.
    tap(&mut rt);
    lets_go(&mut rt);
    listens(&mut rt, &wakes);
    tap(&mut rt);
    assert_eq!(called(&calls, "speech.transcribe").len(), 2);
}

#[test]
fn escape_then_shift_tab_leaves_the_field() {
    let mut rt = writing("task-streaming");
    let calls = agreeing(&mut rt);
    write(&mut rt, "@HE");
    escape(&mut rt);
    escape(&mut rt);
    if rt.state.open.is_some() {
        press(&mut rt, Key::Tab, Mods::SHIFT);
    }
    assert!(called(&calls, "tasks.update").is_empty());
}
