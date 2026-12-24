//! A hub and two hosts keeping their settings alike, as boards of one test.

use serde::de::DeserializeOwned;

use super::exchange::{Peer, exchange_with};
use super::*;
use crate::agents::tools;
use crate::contract::types::{GlobalAgentTools, Profile};
use crate::platform::changes::Actor;
use crate::profiles::configs;
use crate::settings::host;
use crate::tasks::pens;
use crate::testing::{Board, board_with};

fn of<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// A host of this id and name.
async fn named(id: &str) -> Board {
    board_with(|c| {
        c.name = Some(id.into());
        std::fs::create_dir_all(&c.data_dir).unwrap();
        std::fs::write(format!("{}/host_id", c.data_dir), id).unwrap();
        // No skills but what a test adds.
        c.skills_dir = Some(format!("{}/skills", c.home));
    })
    .await
}

/// What a host does, and that it was noted: at another time than anything else.
async fn noted<T>(b: &App, change: Res<T>) -> T {
    observe(b).await.unwrap();
    let now = time::now_ms();
    while time::now_ms() == now {
        tokio::task::yield_now().await;
    }
    change.unwrap()
}
async fn set(b: &App, patch: Value) {
    noted(b, host::update(b, &of(patch))).await;
}
async fn patch(b: &App, id: &str, patch: Value) {
    let done = profiles::update(b, id, &of(patch)).await;
    noted(b, done).await;
}
fn get(b: &App, key: &str) -> Option<String> {
    b.read(|t| store::get(t, key)).unwrap()
}
fn write(b: &App, key: &str, value: Option<&str>) {
    b.tx(|t| store::set(t, key, value)).unwrap();
}
async fn entry(b: &App, name: &str) -> Option<SyncEntry> {
    entries(b).await.unwrap().into_iter().find(|e| e.name == name)
}
async fn lost(b: &App, name: &str) -> Vec<String> {
    let say = |l: SyncLost| format!("{}@{}{}", l.value.as_str().unwrap_or_default(), l.by, if l.at.is_empty() { "@" } else { "" });
    entry(b, name).await.map(|e| e.lost).unwrap_or_default().into_iter().map(say).collect()
}
async fn nothing_lost(b: &App) {
    assert!(entries(b).await.unwrap().iter().all(|e| e.lost.is_empty()));
}
fn profile(b: &App, name: &str) -> Option<Profile> {
    b.read(|t| profiles::all(t)).unwrap().into_iter().find(|p| p.name == name)
}
fn names(b: &App) -> Vec<String> {
    let mut all: Vec<String> = b.read(|t| profiles::all(t)).unwrap().into_iter().map(|p| p.name).filter(|n| n != "Test").collect();
    all.sort();
    all
}
fn make(b: &App, profile: Value) -> Profile {
    profiles::create(b, &of(profile)).unwrap()
}

struct Mesh {
    hub: Board,
    a: Board,
    b: Board,
}
impl Mesh {
    async fn new() -> Self {
        Self::with([true; 3], "b", |_| ()).await
    }
    /// With sync on or off on each, after `before`.
    async fn with(on: [bool; 3], b: &str, before: impl FnOnce(&Self)) -> Self {
        let mesh = Self { hub: named("hub").await, a: named("a").await, b: named(b).await };
        before(&mesh);
        for (host, on) in mesh.all().into_iter().zip(on) {
            write(host, "settings_sync", (!on).then_some("false"));
            noted(host, Ok(())).await;
        }
        mesh
    }
    fn all(&self) -> [&App; 3] {
        [&self.hub, &self.a, &self.b]
    }
    /// The hub exchanges with these, until all have the same.
    async fn settle(&self, with: &[&Board]) {
        for _ in 0..3 {
            let peers: Vec<Peer> = with.iter().map(|b| Peer::Board(App::clone(b))).collect();
            exchange_with(&self.hub, &peers).await.unwrap();
        }
        let hubs = entries(&self.hub).await.unwrap();
        for host in with {
            assert_eq!(entries(host).await.unwrap(), hubs, "{}", host.identity.host_id);
        }
    }
    async fn sync(&self) {
        self.settle(&[&self.a, &self.b]).await;
    }
    fn each(&self, key: &str) -> [Option<String>; 3] {
        self.all().map(|b| get(b, key))
    }
}
#[allow(clippy::unnecessary_wraps, reason = "as what it is compared to")]
fn everywhere(value: &str) -> [Option<String>; 3] {
    [0; 3].map(|_| Some(value.to_owned()))
}
const NOWHERE: [Option<String>; 3] = [None, None, None];

#[tokio::test]
async fn a_change_reaches_the_others() {
    let m = Mesh::new().await;
    m.sync().await;
    set(&m.a, json!({"default_model": "sonnet"})).await;
    m.sync().await;
    let e = entry(&m.b, "global/default_model").await.unwrap();
    assert_eq!((m.each("default_model"), e.value, e.changed_by.as_str(), e.lost.len()), (everywhere("sonnet"), json!("sonnet"), "a", 0));

    // What is changed while a host is away is no conflict.
    for model in ["haiku", "fable"] {
        set(&m.a, json!({"default_model": model})).await;
    }
    set(&m.b, json!({"default_effort": "low"})).await;
    m.settle(&[&m.a]).await;
    assert_eq!(get(&m.b, "default_model").as_deref(), Some("sonnet"));
    m.sync().await;
    assert_eq!((m.each("default_model"), m.each("default_effort")), (everywhere("fable"), everywhere("low")));
    nothing_lost(&m.hub).await;
    set(&m.b, json!({"default_model": null})).await;
    m.sync().await;
    assert_eq!(m.each("default_model"), NOWHERE);
}

#[tokio::test]
async fn the_later_of_two_wins_and_the_other_can_be_picked() {
    let m = Mesh::new().await;
    set(&m.a, json!({"default_model": "sonnet"})).await;
    m.sync().await;
    set(&m.b, json!({"default_model": "haiku"})).await;
    set(&m.a, json!({"default_model": "fable"})).await;
    m.sync().await;
    assert_eq!((m.each("default_model"), lost(&m.b, "global/default_model").await), (everywhere("fable"), vec!["haiku@b".to_owned()]));
    let vv = entry(&m.b, "global/default_model").await.unwrap().vv;
    assert_eq!((vv["a"], vv["b"]), (3, 2));
    resolve(&m.a, "global/default_model", Some(&json!("haiku"))).await.unwrap();
    m.sync().await;
    assert_eq!((m.each("default_model"), lost(&m.hub, "global/default_model").await.len()), (everywhere("haiku"), 0));

    // Dismissed, it is forgotten everywhere.
    set(&m.a, json!({"default_effort": "low"})).await;
    set(&m.b, json!({"default_effort": "max"})).await;
    m.sync().await;
    assert_eq!(lost(&m.a, "global/default_effort").await, ["low@a"]);
    resolve(&m.hub, "global/default_effort", None).await.unwrap();
    m.sync().await;
    assert_eq!(m.each("default_effort"), everywhere("max"));
    nothing_lost(&m.a).await;
    let bad = resolve(&m.a, "global/default_effort", Some(&json!("enormous"))).await.unwrap_err();
    assert!(bad.text().starts_with("global/default_effort must be one of low"), "{bad}");
    assert!(resolve(&m.a, "global/nothing", None).await.is_err());
    assert_eq!(entry(&m.a, "global/default_effort").await.unwrap().value, "max");
}

#[tokio::test]
async fn a_host_that_joins_takes_the_boards() {
    let rules = json!({"rules": [{"tool": "Bash", "decision": "never"}], "expiry_minutes": 5});
    let m = Mesh::with([true, true, false], "zz", |m| {
        for b in [&m.hub, &m.a] {
            write(b, "default_permission_mode", Some("plan"));
            let work = make(b, json!({"name": "work"})).id;
            approvals::set(b, &work, &of(rules.clone())).unwrap();
        }
        write(&m.b, "default_permission_mode", Some("bypassPermissions"));
        write(&m.b, "default_model", Some("haiku"));
        make(&m.b, json!({"name": "work"}));
    })
    .await;
    m.settle(&[&m.a]).await;
    let refused = merge(&m.b, entries(&m.a).await.unwrap()).await.unwrap_err();
    assert_eq!((refused.text().contains("sync is off"), entries(&m.b).await.unwrap().len()), (true, 0));
    set(&m.b, json!({"settings_sync": true})).await;
    m.sync().await;
    assert_eq!((m.each("default_permission_mode"), m.each("default_model")), (everywhere("plan"), NOWHERE));
    for b in m.all() {
        let work = profile(b, "work").unwrap().id;
        let saved = b.read(|t| approvals::saved(t, &work)).unwrap().unwrap();
        assert_eq!((saved.rules[0].tool.as_str(), saved.expiry_minutes), ("Bash", 5));
    }
    assert_eq!(lost(&m.hub, "global/default_permission_mode").await, ["bypassPermissions@zz@"]);
    assert_eq!(lost(&m.hub, "global/default_model").await, ["haiku@zz@"]);
    resolve(&m.b, "global/default_model", Some(&json!("haiku"))).await.unwrap();
    m.sync().await;
    assert_eq!(m.each("default_model"), everywhere("haiku"));

    // What is changed while it is off doesn't win once it is on again.
    set(&m.b, json!({"settings_sync": false})).await;
    set(&m.b, json!({"default_model": "opus", "default_effort": "low"})).await;
    set(&m.a, json!({"default_model": "fable", "public_url": "https://a.example.com"})).await;
    m.settle(&[&m.a]).await;
    assert_eq!(get(&m.b, "default_model").as_deref(), Some("opus"));
    set(&m.b, json!({"settings_sync": true})).await;
    m.sync().await;
    assert_eq!((m.each("default_model"), m.each("default_effort")), (everywhere("fable"), NOWHERE));
    assert_eq!(lost(&m.a, "global/default_effort").await, ["low@zz@"]);
    set(&m.b, json!({"default_effort": "max"})).await;
    m.sync().await;
    assert_eq!((m.each("default_effort"), get(&m.b, "public_url")), (everywhere("max"), None));
}

#[tokio::test]
async fn nothing_is_exchanged_while_it_is_off() {
    let m = Mesh::with([false, true, true], "b", |_| ()).await;
    set(&m.a, json!({"default_model": "sonnet"})).await;
    exchange_with(&m.hub, &[Peer::Board(App::clone(&m.a)), Peer::Board(App::clone(&m.b))]).await.unwrap();
    assert_eq!((get(&m.hub, "default_model"), get(&m.b, "default_model")), (None, None));

    set(&m.a, json!({"settings_sync": false})).await;
    assert_eq!(status(&m.a).await.unwrap(), SettingsSyncStatus { enabled: false, host_id: "a".into(), entries: vec![] });
    assert!(resolve(&m.a, "global/default_model", None).await.is_err());
    // Once on, what it has is from before it synced.
    set(&m.a, json!({"settings_sync": true})).await;
    let all = status(&m.a).await.unwrap().entries;
    assert!(all.iter().all(|e| e.changed_at.is_empty() && e.vv.keys().eq(["a"])) && all.iter().any(|e| e.name == "global/default_permission_mode"));
}

#[tokio::test]
async fn profiles_go_by_their_names() {
    let m = Mesh::new().await;
    let (work, other) = (make(&m.a, json!({"name": "work"})), make(&m.a, json!({"name": "personal"})));
    let there = make(&m.b, json!({"name": "work"})).id;
    m.sync().await;
    patch(&m.a, &work.id, json!({"limit_wait": true, "default_model": "opus", "agent_access": ["personal"], "tint": "#7c7cf8"})).await;
    patch(&m.a, &other.id, json!({"merge_approval": true})).await;
    m.sync().await;
    let now = profile(&m.b, "work").unwrap();
    assert_eq!(
        (now.id.as_str(), now.limit_wait, now.default_model.as_deref(), now.tint.as_deref(), now.agent_access),
        (there.as_str(), true, Some("opus"), Some("#7c7cf8"), vec!["personal".to_owned()])
    );
    let own = ["claude_config_ids", "clone_dir", "asana_token", "assistant_host"];
    assert!(entries(&m.b).await.unwrap().iter().all(|e| !own.iter().any(|o| e.name.ends_with(o))));
    let made = profile(&m.b, "personal").unwrap();
    assert!(made.merge_approval && profile(&m.hub, "personal").unwrap().merge_approval);
    assert!(m.b.dir.profile(&made.id).join("scratch").is_dir());

    // Renamed, it stays the same one.
    patch(&m.a, &other.id, json!({"name": "home", "merge_approval": false})).await;
    m.sync().await;
    assert_eq!((names(&m.hub), names(&m.b)), (vec!["home".to_owned(), "work".into()], vec!["home".to_owned(), "work".into()]));
    let home = profile(&m.b, "home").unwrap();
    assert_eq!((home.id, home.merge_approval), (made.id.clone(), false));
    assert_eq!(entry(&m.b, "profile/personal/exists").await.unwrap().value, json!({"renamed_to": "home"}));
    patch(&m.a, &other.id, json!({"name": "Home"})).await;
    m.sync().await;
    patch(&m.a, &other.id, json!({"tint": "#336699"})).await;
    m.sync().await;
    let home = profile(&m.b, "Home").unwrap();
    assert_eq!((home.id, home.tint.as_deref()), (made.id.clone(), Some("#336699")));
    nothing_lost(&m.hub).await;

    // The name it left is taken again, and that one goes.
    let again = make(&m.a, json!({"name": "personal"})).id;
    m.sync().await;
    assert_eq!(names(&m.b), ["Home", "personal", "work"]);
    noted(&m.a, profiles::delete(&m.a, &again)).await;
    m.sync().await;
    assert_eq!(names(&m.b), ["Home", "work"]);
    assert_eq!(profile(&m.b, "Home").unwrap().id, made.id);
}

#[tokio::test]
async fn a_profile_that_holds_work_isnt_deleted_from_afar() {
    let m = Mesh::new().await;
    let side = make(&m.a, json!({"name": "side"})).id;
    patch(&m.a, &side, json!({"default_model": "sonnet", "limit_wait": true})).await;
    m.sync().await;
    let there = profile(&m.b, "side").unwrap().id;
    let pen = pens::create(&m.b, &of(json!({"profile_id": there, "name": "Ideas"}))).unwrap().id;
    noted(&m.a, profiles::delete(&m.a, &side)).await;
    m.sync().await;
    let folder = m.b.dir.profile(&there);
    let kept = profile(&m.b, "side").unwrap();
    assert_eq!((names(&m.hub).len(), kept.limit_wait, kept.default_model.as_deref(), folder.is_dir()), (0, true, Some("sonnet"), true));
    pens::delete(&m.b, &pen, Actor::User).await.unwrap();
    m.sync().await;
    assert_eq!((names(&m.b).len(), folder.exists()), (0, false));
}

#[tokio::test]
async fn a_value_a_host_cant_take_stays_out_of_its_settings() {
    let m = Mesh::new().await;
    m.sync().await;
    let e = entry(&m.a, "global/default_effort").await.unwrap();
    let mut vv = e.vv.clone();
    vv.extend([("z".into(), 1), ("a".into(), 5)]);
    let newer = SyncEntry { value: json!("galactic"), vv, changed_at: "2030-01-01T00:00:00.000Z".into(), changed_by: "z".into(), ..e };
    assert_eq!((merge(&m.a, vec![newer.clone()]).await.unwrap(), get(&m.a, "default_effort")), (1, None));
    m.sync().await;
    assert_eq!(entry(&m.b, "global/default_effort").await.unwrap(), newer);
    set(&m.a, json!({"default_effort": "low"})).await;
    m.sync().await;
    let vv = entry(&m.b, "global/default_effort").await.unwrap().vv;
    assert_eq!((m.each("default_effort"), vv["z"], vv["a"]), (everywhere("low"), 1, 6));
}

fn skill(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {name} for the fleet.\n---\n\n{body}\n")
}
fn tools_of(b: &App) -> (Vec<String>, Vec<String>) {
    let GlobalAgentTools { skills, mcp_servers, .. } = tools::global(b).unwrap();
    let skills = skills.into_iter().map(|s| format!("{}|{}|{}", s.name, s.content.trim_end().lines().last().unwrap_or_default(), s.enabled));
    (skills.collect(), mcp_servers.into_iter().map(|s| format!("{}|{}", s.name, s.auto_allow)).collect())
}

#[tokio::test]
async fn global_skills_and_servers_are_everywhere() {
    let m = Mesh::with([true, true, false], "b", |m| {
        tools::add_skill(&m.b, None, &of(json!({"content": skill("release", "Theirs.")}))).unwrap();
        tools::add_server(&m.b, None, &of(json!({"name": "local", "config": {"command": "local-mcp"}}))).unwrap();
        tools::add_skill(&m.a, None, &of(json!({"content": skill("release", "Ours.")}))).unwrap();
    })
    .await;
    m.settle(&[&m.a]).await;
    set(&m.b, json!({"settings_sync": true})).await;
    m.sync().await;
    for b in m.all() {
        assert_eq!(tools_of(b), (vec!["release|Ours.|true".to_owned()], vec!["local|false".to_owned()]));
    }
    let id = tools::global(&m.b).unwrap().skills[0].id.clone();
    noted(&m.b, tools::update_skill(&m.b, None, &id, &of(json!({"content": skill("release", "Use the script."), "enabled": false})))).await;
    m.sync().await;
    assert_eq!(tools_of(&m.a).0, ["release|Use the script.|false"]);
    let (skill_id, server) = (tools::global(&m.a).unwrap().skills[0].id.clone(), tools::global(&m.hub).unwrap().mcp_servers[0].id.clone());
    noted(&m.a, tools::remove_skill(&m.a, None, &skill_id)).await;
    noted(&m.hub, tools::update_server(&m.hub, None, &server, &of(json!({"auto_allow": true})))).await;
    m.sync().await;
    for b in m.all() {
        assert_eq!(tools_of(b), (vec![], vec!["local|true".to_owned()]));
    }

    // One it can't take stays out of it, and one it never had isn't made from nothing.
    let from_x = |name: &str, value: Value| SyncEntry {
        name: name.into(),
        value,
        vv: BTreeMap::from([("x".into(), 1)]),
        changed_at: "2026-11-16T00:00:00.000Z".into(),
        changed_by: "x".into(),
        ..SyncEntry::default()
    };
    let odd = [
        from_x("skill/deploy", json!({"content": skill("other", ""), "enabled": true})),
        from_x("mcp_server/odd", json!({"config": {}, "enabled": true, "auto_allow": false})),
        from_x("skill/gone", Value::Null),
    ];
    merge(&m.b, odd.to_vec()).await.unwrap();
    assert_eq!((tools_of(&m.b).0.len(), tools_of(&m.b).1.len()), (0, 1));
    assert_eq!(entry(&m.b, "skill/gone").await.unwrap().changed_by, "x");
}

#[tokio::test]
async fn a_skill_source_is_cloned_everywhere() {
    let m = Mesh::new().await;
    m.sync().await;
    let repo = format!("{}/repo", m.a.config.home);
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(format!("{repo}/SKILL.md"), skill("lint-rules", "Lint.")).unwrap();
    let git = "git init -q -b main && git add -A && git -c user.name=t -c user.email=t@t commit -q -m init";
    assert!(std::process::Command::new("sh").args(["-c", git]).current_dir(&repo).status().unwrap().success());
    let added = tools::add_source(&m.a, &repo, None, None).await;
    let source = noted(&m.a, added).await.source.id;
    m.sync().await;
    assert_eq!(tools::global(&m.b).unwrap().skill_sources[0].commit.as_deref(), Some(""));
    tools::catch_up(&m.b).await.unwrap();
    let there = tools::global(&m.b).unwrap();
    let clone = m.b.dir.file("skill-sources").join(&there.skill_sources[0].id);
    assert_eq!((there.skills[0].name.as_str(), clone.is_dir(), entry(&m.b, "skill/lint-rules").await), ("lint-rules", true, None));
    assert_ne!(there.skill_sources[0].commit.as_deref(), Some(""));
    let gone = tools::remove_source(&m.a, &source).await;
    noted(&m.a, gone).await;
    m.sync().await;
    assert_eq!((tools::global(&m.b).unwrap().skill_sources.len(), tools_of(&m.b).0.len()), (0, 0));
    tools::catch_up(&m.b).await.unwrap();
    assert!(!clone.exists());
}

#[tokio::test]
async fn a_profiles_configs_go_by_name() {
    let m = Mesh::new().await;
    let config = |b: &App, name: &str| configs::create(b, &of(json!({"name": name, "config_dir": format!("/{name}/claude")}))).unwrap().id;
    let (on_a, on_b) = (config(&m.a, "main"), config(&m.b, "main"));
    config(&m.hub, "other");
    let work = make(&m.a, json!({"name": "work", "claude_config_ids": [on_a]})).id;
    let deploy = noted(&m.a, tools::add_skill(&m.a, None, &of(json!({"content": skill("deploy", "Go.")})))).await.id;
    m.sync().await;
    patch(&m.a, &work, json!({"reviewers": [{"claude_config_id": on_a, "model": "opus", "effort": null}]})).await;
    noted(&m.a, tools::set_switch(&m.a, &of(json!({"scope": "profile", "scope_id": work, "item_id": deploy, "enabled": true})))).await;
    noted(&m.a, configs::update(&m.a, &on_a, &of(json!({"show_usage": false, "restart_window": true, "api_url": "http://localhost:8317"})))).await;
    m.sync().await;

    let there = profile(&m.b, "work").unwrap();
    assert_eq!((&there.claude_config_ids, there.reviewers[0].claude_config_id.as_ref()), (&vec![on_b.clone()], Some(&on_b)));
    let tools_there = tools::global(&m.b).unwrap();
    assert!(tools_there.profile_switches[&there.id][&tools_there.skills[0].id]);
    let main = configs::list(&m.b).unwrap().into_iter().find(|c| c.id == on_b).unwrap();
    assert_eq!((main.show_usage, main.restart_window, main.config_dir.as_str(), main.api_url), (false, true, "/main/claude", None));
    // The hub has no config of that name: it has none, and the others keep theirs.
    assert!(profile(&m.hub, "work").unwrap().claude_config_ids.is_empty());
    assert_eq!(profile(&m.a, "work").unwrap().claude_config_ids, std::slice::from_ref(&on_a));
    nothing_lost(&m.a).await;

    let (extra, laptop) = (config(&m.a, "extra"), config(&m.b, "laptop"));
    patch(&m.a, &work, json!({"claude_config_ids": [on_a, extra]})).await;
    patch(&m.b, &there.id, json!({"claude_config_ids": [on_b, laptop], "assistant_config_id": on_b})).await;
    m.sync().await;
    assert_eq!(profile(&m.b, "work").unwrap().claude_config_ids, [on_b.clone(), laptop.clone()]);
    patch(&m.a, &work, json!({"claude_config_ids": [extra]})).await;
    m.sync().await;
    let now = profile(&m.b, "work").unwrap();
    assert_eq!((now.claude_config_ids, now.assistant_config_id), (vec![laptop], None));
}
