//! ConfigArchives.test.ts' cases: a config's login and settings exported from one folder and imported into another,
//! and (HE-87) a Mac's keychain, through a fake `security`.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_board::archives::{ConfigArchives, MAX_ARCHIVE, decode_archive};
use huntaway_board::claude_login::ClaudeLogins;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use sha2::{Digest, Sha256};

struct T {
    db: Arc<Db>,
    n: std::cell::Cell<u32>,
}

impl T {
    fn new() -> T {
        T {
            db: Arc::new(Db::memory(Arc::new(Events::new()))),
            n: Default::default(),
        }
    }

    fn config(&self, dir: &str, agent: Agent) -> String {
        self.n.set(self.n.get() + 1);
        let id = format!("cfg-{}", self.n.get());
        let mut row = AgentConfigRow::new(&id, &id, dir, "2026-01-01T00:00:00.000Z");
        row.agent = agent;
        self.db.tx(|tx| agent_config::insert(tx, &row)).unwrap();
        id
    }
}

fn tag<A: std::fmt::Debug>(r: Result<A, Fail>) -> String {
    match r {
        Err(Fail::Error(e)) => e.tag().to_owned(),
        other => panic!("expected an error, got {other:?}"),
    }
}

fn write(f: &str, text: &str) {
    if let Some(parent) = std::path::Path::new(f).parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(f, text).unwrap();
}

fn read(f: &str) -> String {
    std::fs::read_to_string(f).unwrap()
}

fn exists(f: &str) -> bool {
    std::path::Path::new(f).exists()
}

#[tokio::test]
async fn copies_a_configs_login_and_settings_and_nothing_else_into_another_configs_folder() {
    let t = T::new();
    let home = tempfile::tempdir().unwrap();
    let archives = ConfigArchives::new(
        t.db.clone(),
        &home.path().to_string_lossy(),
        ClaudeLogins::new(
            "linux-x64",
            "ivy",
            &home.path().to_string_lossy(),
            "no-security",
        ),
    );
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().into_owned();
    let (from, to) = (format!("{dir}/from"), format!("{dir}/to/nested"));
    for (f, text) in [
        (".credentials.json", "{}"),
        ("settings.json", "{}"),
        ("skills/s/SKILL.md", "skill"),
        ("history.jsonl", "secret history"),
        ("projects/p/session.jsonl", "a conversation"),
    ] {
        write(&format!("{from}/{f}"), text);
    }
    let a = t.config(&from, Agent::Claude);
    let b = t.config(&to, Agent::Claude);

    let out = archives.export_archive(&a).await.unwrap();
    assert_eq!(out.files, [".credentials.json", "settings.json", "skills"]);
    assert!(out.bytes > 0);
    assert_eq!(
        archives
            .import_archive(&b, &out.archive, false)
            .await
            .unwrap()
            .dir,
        to
    );
    assert_eq!(read(&format!("{to}/skills/s/SKILL.md")), "skill");
    assert!(
        !exists(&format!("{to}/history.jsonl")),
        "history stays behind"
    );
    assert!(
        !exists(&format!("{to}/projects")),
        "conversations stay behind"
    );
    assert_eq!(
        std::fs::metadata(&to).unwrap().permissions().mode() & 0o777,
        0o700
    );

    // A login there already is replaced only when asked.
    match archives.import_archive(&b, &out.archive, false).await {
        Err(Fail::Error(RpcError::Conflict { detail, .. })) => {
            assert!(detail.contains("already has a login"), "{detail}")
        }
        other => panic!("{other:?}"),
    }
    archives
        .import_archive(&b, &out.archive, true)
        .await
        .unwrap();

    // What isn't base64 or a tar is refused; a folder with nothing to copy has no archive.
    for bad in ["not base64!", "aGVsbG8="] {
        assert_eq!(tag(archives.import_archive(&b, bad, true).await), "Invalid");
    }
    let empty = t.config(&format!("{dir}/empty"), Agent::Claude);
    assert_eq!(tag(archives.export_archive(&empty).await), "Invalid");
    // A Codex config's own entries.
    write(&format!("{dir}/codex/auth.json"), "{}");
    write(&format!("{dir}/codex/settings.json"), "{}");
    let codex = t.config(&format!("{dir}/codex"), Agent::Codex);
    assert_eq!(
        archives.export_archive(&codex).await.unwrap().files,
        ["auth.json"]
    );
    // An ACP agent's (Antigravity's home), its sign-in in a folder of its own.
    for f in [
        "antigravity-acp/acp_token.json",
        "antigravity-acp/tmp/x",
        "settings.json",
        "history.jsonl",
    ] {
        write(&format!("{dir}/gemini/{f}"), "{}");
    }
    let acp = t.config(&format!("{dir}/gemini"), Agent::Acp);
    let acp_out = archives.export_archive(&acp).await.unwrap();
    assert_eq!(
        acp_out.files,
        ["antigravity-acp/acp_token.json", "settings.json"]
    );
    let acp_to = t.config(&format!("{dir}/gemini2"), Agent::Acp);
    archives
        .import_archive(&acp_to, &acp_out.archive, false)
        .await
        .unwrap();
    assert!(exists(&format!(
        "{dir}/gemini2/antigravity-acp/acp_token.json"
    )));
    assert_eq!(
        tag(archives
            .import_archive(&acp_to, &acp_out.archive, false)
            .await),
        "Conflict"
    );
    // HE-104: one that packs to more than another host takes in one call is refused.
    std::fs::create_dir_all(format!("{dir}/big/skills")).unwrap();
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let noise: Vec<u8> = (0..MAX_ARCHIVE + 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    std::fs::write(format!("{dir}/big/skills/noise"), noise).unwrap();
    write(&format!("{dir}/big/.credentials.json"), "{}");
    let big = t.config(&format!("{dir}/big"), Agent::Claude);
    match archives.export_archive(&big).await {
        Err(Fail::Error(RpcError::Invalid { reason, .. })) => {
            assert!(reason.contains("more than"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
}

/// HE-87: a Mac keeps Claude Code's logins in the keychain; this fake `security` keeps each item as a file in
/// `<home>/keychain`, read with `find-generic-password -a <account> -w -s <service>` and written through `-i`.
fn fake_security(home: &str) -> String {
    format!(
        r#"#!/usr/bin/env bash
items='{home}/keychain'
if [ "$1" = "find-generic-password" ]; then
  [ -f "$items/$6" ] || exit 44
  cat "$items/$6"; echo; exit 0
fi
if [ "$1" = "-i" ]; then
  read -r line
  service=$(printf '%s' "$line" | cut -d'"' -f4)
  data=$(printf '%s' "$line" | cut -d'"' -f6 | sed 's/../\\x&/g')
  printf "$data" > "$items/$service"
fi
exit 0
"#
    )
}

#[tokio::test]
async fn on_a_mac_copies_a_claude_login_out_of_the_keychain_and_into_it() {
    let t = T::new();
    let h = tempfile::tempdir().unwrap();
    let home = h.path().to_string_lossy().into_owned();
    let security = format!("{home}/security");
    huntaway_platform::proc::write_executable(&security, fake_security(&home)).unwrap();
    let archives = ConfigArchives::new(
        t.db.clone(),
        &home,
        ClaudeLogins::new("mac-arm64", "ivy", &home, &security),
    );
    let item = |dir: Option<&str>| match dir {
        None => format!("{home}/keychain/Claude Code-credentials"),
        Some(d) => {
            let sum: String = Sha256::digest(d.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            format!("{home}/keychain/Claude Code-credentials-{}", &sum[..8])
        }
    };
    let login = r#"{"claudeAiOauth":{"accessToken":"new"}}"#;

    // The work config's login is only in the keychain, as Claude Code keeps it on a Mac.
    std::fs::create_dir_all(format!("{home}/keychain")).unwrap();
    write(&item(Some(&format!("{home}/.claude-work"))), login);
    write(
        &format!("{home}/.claude-work/.claude.json"),
        r#"{"oauthAccount":{"emailAddress":"me@work"},"hasCompletedOnboarding":true,"projects":{"w":1}}"#,
    );
    write(&format!("{home}/.claude-work/settings.json"), "{}");
    let work = t.config("~/.claude-work", Agent::Claude);
    let out = archives.export_archive(&work).await.unwrap();
    assert_eq!(
        out.files,
        [".credentials.json", ".claude.json", "settings.json"]
    );

    // Into ~/.claude, whose keychain item a plain `claude` in a terminal reads (it has an old login), and its agents'.
    write(&item(None), r#"{"claudeAiOauth":{"accessToken":"old"}}"#);
    write(
        &format!("{home}/.claude.json"),
        r#"{"oauthAccount":{"emailAddress":"old@home"},"projects":{"mine":1}}"#,
    );
    let main = t.config("~/.claude", Agent::Claude);
    assert_eq!(
        tag(archives.import_archive(&main, &out.archive, false).await),
        "Conflict",
        "the keychain's login is a login there"
    );
    archives
        .import_archive(&main, &out.archive, true)
        .await
        .unwrap();
    assert_eq!(read(&item(None)), login);
    assert_eq!(read(&item(Some(&format!("{home}/.claude")))), login);
    assert!(
        !exists(&format!("{home}/.claude/.credentials.json")),
        "the login is in the keychain, not the file"
    );
    assert!(read(&format!("{home}/.claude/.claude.json")).contains("me@work"));
    let terminal = read(&format!("{home}/.claude.json"));
    assert!(
        terminal.contains(r#""emailAddress":"me@work""#),
        "{terminal}"
    );
    assert!(terminal.contains(r#""hasCompletedOnboarding":true"#));
    assert!(
        terminal.contains(r#""mine":1"#),
        "the rest of it is this host's own"
    );
    assert!(!terminal.contains(r#""w":1"#));

    // A config in a folder of its own has one item, its agents'; a terminal's claude and its .claude.json are left
    // alone.
    let other = t.config(&format!("{home}/other"), Agent::Claude);
    archives
        .import_archive(&other, &out.archive, false)
        .await
        .unwrap();
    assert_eq!(read(&item(Some(&format!("{home}/other")))), login);
    assert_eq!(read(&format!("{home}/.claude.json")), terminal);

    // A keychain that won't take it (locked, say) fails the copy, and says so.
    write(&security, "#!/bin/sh\nexit 44\n");
    match archives.import_archive(&other, &out.archive, true).await {
        Err(Fail::Error(RpcError::Unavailable { reason, .. })) => {
            assert!(reason.contains("keychain"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
}

/// A copied login's account goes into `~/.claude.json`, which holds the user's projects and settings: whatever is in it,
/// the rest of it is still there afterwards.
#[tokio::test]
async fn a_copied_login_never_costs_the_user_their_claude_json() {
    let t = T::new();
    let h = tempfile::tempdir().unwrap();
    let home = h.path().to_string_lossy().into_owned();
    let archives = ConfigArchives::new(
        t.db.clone(),
        &home,
        ClaudeLogins::new("linux-x64", "ivy", &home, "security"),
    );
    write(&format!("{home}/from/.credentials.json"), "{}");
    write(
        &format!("{home}/from/.claude.json"),
        r#"{"oauthAccount":{"emailAddress":"me@work","name":"cut \ud83d"},"hasCompletedOnboarding":true,"projects":{"w":1}}"#,
    );
    let from = t.config(&format!("{home}/from"), Agent::Claude);
    let out = archives.export_archive(&from).await.unwrap();
    let main = t.config("~/.claude", Agent::Claude);
    let file = format!("{home}/.claude.json");
    let import = || archives.import_archive(&main, &out.archive, true);
    let account = r#""oauthAccount":{"emailAddress":"me@work","name":"cut \ud83d"}"#;
    let mode = |f: &str| std::fs::metadata(f).unwrap().permissions().mode() & 0o777;

    // None there: one with the account, the user's own.
    import().await.unwrap();
    assert_eq!(
        read(&file),
        format!(r#"{{{account},"hasCompletedOnboarding":true}}"#)
    );
    assert_eq!(mode(&file), 0o600);

    // Half an emoji in it, numbers a double doesn't hold, its keys' order, its mode: all as they were.
    let projects = r#"{ "/b": {"last": "cut \ud83d", "n": 1.0, "big": 123456789012345678901234567890}, "/a": {} }"#;
    let odd = r#"{"z\ud83d":1}"#;
    write(
        &file,
        &format!(
            r#"{{"projects": {projects}, "oauthAccount": {{"emailAddress":"old"}}, "odd": {odd}, "a": 1e2}}"#
        ),
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    import().await.unwrap();
    assert_eq!(
        read(&file),
        format!(
            r#"{{"projects":{projects},{account},"odd":{odd},"a":1e2,"hasCompletedOnboarding":true}}"#
        )
    );
    assert_eq!(mode(&file), 0o640);

    // A byte that isn't UTF-8, a byte order mark, and half an emoji in a key of its own: only those are replaced.
    std::fs::write(
        &file,
        b"\xef\xbb\xbf{\"projects\":{\"/p\":\"caf\xe9\"},\"k\\ud83d\":[1]}",
    )
    .unwrap();
    import().await.unwrap();
    let text = read(&file);
    assert!(
        text.starts_with("{\"projects\":{\"/p\":\"caf\u{fffd}\"},\"k\u{fffd}\":[1],"),
        "{text}"
    );
    assert!(text.contains("me@work"));

    // Kept elsewhere and linked to: the file it leads to is changed, the link stays.
    write(&format!("{home}/dotfiles/claude.json"), r#"{"mine":1}"#);
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("dotfiles/claude.json", &file).unwrap();
    import().await.unwrap();
    assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
    assert!(read(&format!("{home}/dotfiles/claude.json")).starts_with(r#"{"mine":1,"#));
    std::fs::remove_file(&file).unwrap();

    // Not an object, or cut short: it is left as it is, and the copy says so.
    for broken in [r#"{"projects":{"/p":{}},"#, "[1]"] {
        write(&file, broken);
        match import().await {
            Err(Fail::Error(RpcError::Unavailable { reason, .. })) => {
                assert!(
                    reason.contains("~/.claude.json: it isn't a JSON object")
                        && reason.contains("left as it is"),
                    "{reason}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(read(&file), broken);
    }
    // One that can't be read at all.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(tag(import().await), "Unavailable");
    assert!(std::path::Path::new(&file).is_dir());
    let left: Vec<String> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("huntaway-copy"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A login file with a byte that isn't UTF-8 is still one: not replaced unless asked.
#[tokio::test]
async fn a_login_with_a_bad_byte_is_a_login_there() {
    let t = T::new();
    let h = tempfile::tempdir().unwrap();
    let home = h.path().to_string_lossy().into_owned();
    let archives = ConfigArchives::new(
        t.db.clone(),
        &home,
        ClaudeLogins::new("linux-x64", "ivy", &home, "security"),
    );
    write(&format!("{home}/from/.credentials.json"), "{}");
    let from = t.config(&format!("{home}/from"), Agent::Claude);
    let out = archives.export_archive(&from).await.unwrap();
    let to = t.config(&format!("{home}/to"), Agent::Claude);
    std::fs::create_dir(format!("{home}/to")).unwrap();
    std::fs::write(format!("{home}/to/.credentials.json"), b"{\"a\":\"\xff\"}").unwrap();
    assert_eq!(
        tag(archives.import_archive(&to, &out.archive, false).await),
        "Conflict"
    );
}

#[test]
fn takes_standard_base64_with_its_padding_only() {
    assert!(decode_archive("aGk=").is_ok());
    for bad in ["aGk", "a-k=", "aGk=="] {
        assert!(decode_archive(bad).is_err(), "{bad}");
    }
}
