//! The cases of apps/server/src/tasks/Attachments.test.ts (the pure ones the store's `datadir::attachments` doesn't
//! have already), on a database in memory and a temp data folder.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use super::*;

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "fedcba9876543210fedcba9876543210";
/// "Now": 12 November 2026.
const NOW: i64 = 1_794_441_600_000;
const HOUR: i64 = 60 * 60 * 1000;
const WEEK: i64 = 7 * 24 * HOUR;

fn areas() -> (tempfile::TempDir, Areas) {
    let dir = tempfile::tempdir().unwrap();
    let areas = Areas::test(dir.path());
    (dir, areas)
}

fn sql(a: &Areas, statement: &str, params: &[&str]) {
    a.db.tx(|tx| {
        tx.execute(statement, rusqlite::params_from_iter(params))?;
        Ok::<_, rusqlite::Error>(())
    })
    .unwrap();
}

/// A profile and a task row, with only what the table needs.
fn insert_task(a: &Areas, id: &str, description: &str) {
    sql(
        a,
        "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('me', 'me', '')",
        &[],
    );
    sql(
        a,
        "INSERT INTO tasks (id, profile_id, title, description, last_activity_at, created_at, updated_at)
          VALUES (?1, 'me', ?1, ?2, '', '', '')",
        &[id, description],
    );
}

/// An attachment's folder, last changed `age` ms before `NOW`.
fn folder(a: &Areas, id: &str, age: i64) -> std::path::PathBuf {
    let path = a.data.attachment(id);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("x.png"), "x").unwrap();
    let at = UNIX_EPOCH + Duration::from_millis((NOW - age) as u64);
    std::fs::File::open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(at))
        .unwrap();
    path
}

fn listed(id: &str) -> String {
    format!("Attached files:\n- /data/attachments/{id}/x.png")
}

fn in_json(id: &str) -> String {
    format!(r#"{{"text":"Attached files:\n- /data/attachments/{id}/x.png"}}"#)
}

#[test]
fn finds_the_ids_messages_refer_to_windows_paths_in_json_too() {
    let text = format!(
        "Attached files:\n- /home/me/.local/share/huntaway/attachments/{A}/x.png\n{{\"text\":\"C:\\\\data\\\\attachments\\\\{B}\\\\y.txt\"}}"
    );
    assert_eq!(ids_in(&text), [A, B]);
    assert!(ids_in("attachments/0123/x attachments attachments/").is_empty());
}

#[test]
fn cleans_names_into_one_safe_path_segment() {
    assert_eq!(
        clean_name("Screenshot 2026-10-24 at 10.00.png"),
        "Screenshot_2026-10-24_at_10.00.png"
    );
    assert_eq!(clean_name("../../etc/passwd"), "passwd");
    assert_eq!(clean_name("..\\x.txt"), "x.txt");
    assert_eq!(clean_name(".."), "file");
    assert_eq!(clean_name(".env"), "env");
    assert_eq!(clean_name("ü.png"), "_.png");
    let long = clean_name(&format!("{}.png", "a".repeat(200)));
    assert_eq!(long.len(), 100);
    assert!(long.ends_with(".png"));
}

#[test]
fn knows_a_files_type_by_its_extension() {
    assert_eq!(mime("voice-note-1.wav"), "audio/wav");
    assert_eq!(mime("memo.M4A"), "audio/mp4");
    assert_eq!(mime("x.caf"), "audio/x-caf");
    assert_eq!(mime("x.png"), "image/png");
    assert_eq!(mime("Makefile"), "application/octet-stream");
}

#[test]
fn takes_only_strict_base64() {
    assert_eq!(decode_strict_base64("aGk=").unwrap(), [104, 105]);
    // The unused bits of the last character aren't checked, as the browser's decoder doesn't.
    assert_eq!(decode_strict_base64("aGl=").unwrap(), [104, 105]);
    assert_eq!(decode_strict_base64("").unwrap(), Vec::<u8>::new());
    for bad in ["aGk", "aG-_", "aGk=\n", "a=Gk", "aGk===", "a==="] {
        assert!(decode_strict_base64(bad).is_err(), "{bad}");
    }
}

#[test]
fn saves_an_upload_under_a_clean_name_and_gives_it_back() {
    let (_dir, a) = areas();
    let saved = a
        .attachments_upload(
            "../My notes.txt",
            &format!(" {}\n", encode_base64(b"hello")),
        )
        .unwrap();
    assert!(
        saved.id.len() == 32
            && saved
                .id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(
        (
            saved.name.as_str(),
            saved.size,
            saved.mime.as_str(),
            saved.path.clone()
        ),
        (
            "My_notes.txt",
            5,
            "text/plain",
            format!("{}/My_notes.txt", a.data.attachment(&saved.id).display())
        )
    );
    let got = a.attachments_get(&saved.id, &saved.name).unwrap();
    assert_eq!(
        got,
        AttachmentData {
            name: "My_notes.txt".into(),
            size: 5,
            mime: "text/plain".into(),
            data: encode_base64(b"hello")
        }
    );
    // Only a saved file, by its id and its clean name.
    for (id, name) in [
        (saved.id.as_str(), "../My_notes.txt"),
        (saved.id.as_str(), "My notes.txt"),
        ("../x", saved.name.as_str()),
        (&saved.id[1..], saved.name.as_str()),
        (A, saved.name.as_str()),
    ] {
        assert_eq!(
            a.attachments_get(id, name).unwrap_err(),
            Fail::Error(RpcError::not_found("attachment", format!("{id}/{name}"))),
        );
    }
}

#[test]
fn refuses_data_that_isnt_strict_base64_and_a_file_over_10_mib() {
    let (_dir, a) = areas();
    assert_eq!(
        a.attachments_upload("x.txt", "aGk").unwrap_err(),
        Fail::Error(RpcError::invalid("data", "data must be base64"))
    );
    let ok = a
        .attachments_upload("ok.bin", &encode_base64(&vec![0; MAX_BYTES]))
        .unwrap();
    assert_eq!(ok.size as usize, MAX_BYTES);
    let over = a
        .attachments_upload("big.bin", &encode_base64(&vec![0; MAX_BYTES + 1]))
        .unwrap_err();
    assert_eq!(
        over,
        Fail::Error(RpcError::invalid("data", "big.bin is larger than 10 MB"))
    );
}

#[test]
fn finds_a_tasks_references_in_its_description_queued_and_steered_messages_and_thread() {
    let (_dir, a) = areas();
    let ids: Vec<String> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|c| c.repeat(32))
        .collect();
    insert_task(&a, "t", &listed(&ids[0]));
    sql(
        &a,
        "INSERT INTO task_queue (task_id, text, source, created_at) VALUES ('t', ?1, 'user', '')",
        &[&listed(&ids[1])],
    );
    sql(
        &a,
        "INSERT INTO task_steers (id, seq, task_id, run_id, text, source, created_at) VALUES ('s', 1, 't', 'r', ?1, 'user', '')",
        &[&listed(&ids[2])],
    );
    sql(
        &a,
        "INSERT INTO thread_items (task_id, id, pos, type, data, created_at, updated_at) VALUES ('t', 'i', 1, 'user', ?1, '', '')",
        &[&in_json(&ids[3])],
    );
    sql(
        &a,
        "INSERT INTO thread_requests (task_id, id, pos, type, open, data, created_at, updated_at) VALUES ('t', 'q', 1, 'question', 1, ?1, '', '')",
        &[&in_json(&ids[4])],
    );
    insert_task(&a, "other", "nothing attached");
    let all: BTreeSet<String> = ids.iter().cloned().collect();
    assert_eq!(a.db.read(|c| of_task(c, "t")).unwrap(), all);
    assert_eq!(a.db.read(referenced).unwrap(), all);
    assert!(a.db.read(|c| of_task(c, "other")).unwrap().is_empty());
}

#[test]
fn gives_an_agent_only_its_own_tasks_attachments_and_those_of_its_prompt() {
    let (_dir, a) = areas();
    let [mine, theirs, sent, gone] = ["a", "b", "c", "d"].map(|x| x.repeat(32));
    for id in [&mine, &theirs, &sent] {
        folder(&a, id, 0);
    }
    let at = |id: &str| {
        format!(
            "Attached files:\n- {}/x.png",
            a.data.attachment(id).display()
        )
    };
    insert_task(&a, "mine", &format!("{}\n{}", at(&mine), at(&gone)));
    insert_task(&a, "theirs", &at(&theirs));
    let mut dirs = a
        .attachments_dirs_for("mine", &format!("Look\n\n{}", at(&sent)))
        .unwrap();
    dirs.sort();
    assert_eq!(dirs, [a.data.attachment(&mine), a.data.attachment(&sent)]);
}

#[test]
fn removes_what_nothing_refers_to_after_a_task_goes_and_week_old_folders_when_pruning() {
    let (_dir, a) = areas();
    let old = folder(&a, A, WEEK + HOUR);
    let kept = folder(&a, B, WEEK + HOUR);
    let c = "c".repeat(32);
    let fresh = folder(&a, &c, WEEK - HOUR);
    insert_task(&a, "t", &format!("see attachments/{B}/x.png"));
    // A draft has a week to be sent; one a task refers to stays.
    assert_eq!(a.attachments_prune(NOW), 1);
    assert_eq!(
        [old.exists(), kept.exists(), fresh.exists()],
        [false, true, true]
    );
    // After a task is deleted, its files go at once unless another task refers to them.
    a.attachments_remove_unreferenced(&BTreeSet::from([B.to_owned(), c.clone()]))
        .unwrap();
    assert_eq!([kept.exists(), fresh.exists()], [true, false]);
}

#[tokio::test(start_paused = true)]
async fn prunes_when_the_server_starts_and_every_6_hours_after() {
    let (_dir, a) = areas();
    let a = Arc::new(a);
    // A week old less an hour: not yet.
    let draft = folder(&a, A, WEEK - HOUR);
    let clock = Arc::new(AtomicI64::new(NOW));
    let (tx, mut runs) = tokio::sync::mpsc::unbounded_channel();
    let tx = Mutex::new(tx);
    let now = clock.clone();
    tokio::spawn(a.clone().attachments_pruner(
        move || now.load(Ordering::SeqCst),
        move |n| {
            let _ = tx.lock().unwrap().send(n);
        },
    ));
    assert_eq!(runs.recv().await, Some(0));
    assert!(draft.exists());
    clock.fetch_add(6 * HOUR, Ordering::SeqCst);
    tokio::time::advance(PRUNE_EVERY).await;
    assert_eq!(runs.recv().await, Some(1));
    assert!(!draft.exists());
}
