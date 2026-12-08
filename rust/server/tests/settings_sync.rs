//! Settings sync between hosts (apps/server/src/hosts/SettingsSync.test.ts, "a hub and two hosts", ported): three
//! boards in memory on one test clock, a hub and hosts `a` and `b`, the hub's exchange run with the other two as its
//! peers in process.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use huntaway_hosts::settings_sync::exchange::{BoxFuture, SyncPeer, exchange_with, takes_part};
use huntaway_hosts::settings_sync::{SettingsSync, SyncError};
use huntaway_platform::DataDir;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{LinkHello, SyncEntry};
use huntaway_protocol::domain::{HostSettingsPatch, NewProfile, Profile, ProfilePatch};
use huntaway_server::profiles::Profiles;
use huntaway_server::settings_sync::ServerFields;
use huntaway_store::rows::agent_tools::{self as tools, ToolTable};
use huntaway_store::rows::{profile, settings};
use serde_json::{Value, json};

/// The test clock all three boards read: milliseconds since the epoch.
#[derive(Clone)]
struct Clock(Arc<AtomicI64>);

impl Clock {
    fn new() -> Clock {
        Clock(Arc::new(AtomicI64::new(1_795_000_000_000)))
    }

    fn adjust(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }

    fn now(&self) -> String {
        chrono::DateTime::from_timestamp_millis(self.0.load(Ordering::SeqCst))
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    }
}

struct Board {
    id: String,
    db: Arc<Db>,
    sync: Arc<SettingsSync>,
    clock: Clock,
    home: tempfile::TempDir,
    data: tempfile::TempDir,
}

impl Board {
    fn new(id: &str, clock: &Clock) -> Board {
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let fields = ServerFields::new(home.path().to_path_buf(), DataDir::at(data.path()), vec![]);
        let c = clock.clone();
        let sync = SettingsSync::new(db.clone(), Arc::new(fields), id)
            .with_clock(Arc::new(move || c.now()));
        Board {
            id: id.into(),
            db,
            sync: Arc::new(sync),
            clock: clock.clone(),
            home,
            data,
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles {
            db: &self.db,
            home: self.home.path(),
            data: DataDir::at(self.data.path()),
            host_id: &self.id,
        }
    }

    fn observe(&self) {
        self.sync.observe().unwrap();
    }

    /// A setting changed as the board does it, noted as the observer would; changes made in one millisecond tie.
    fn set(&self, patch: Value) {
        let patch: HostSettingsPatch = serde_json::from_value(patch).unwrap();
        huntaway_server::settings::update(&self.db, &patch).unwrap_or_else(|_| panic!("update"));
        self.observe();
        self.clock.adjust(3);
    }

    fn get(&self, key: &str) -> Option<String> {
        self.db.read(|c| settings::get(c, key)).unwrap()
    }

    /// A setting written as from inside the server: no event, nothing noted.
    fn write(&self, key: &str, value: Option<&str>) {
        self.db.tx(|tx| settings::set(tx, key, value)).unwrap();
    }

    fn entries(&self) -> Vec<SyncEntry> {
        self.sync.entries().unwrap()
    }

    fn entry(&self, name: &str) -> Option<SyncEntry> {
        self.entries().into_iter().find(|e| e.name == name)
    }

    fn profile(&self, input: Value) -> Profile {
        let p = self
            .profiles()
            .create(&serde_json::from_value::<NewProfile>(input).unwrap())
            .unwrap_or_else(|_| panic!("create"));
        self.observe();
        p
    }

    fn patch(&self, id: &str, patch: Value) {
        self.profiles()
            .update(id, &serde_json::from_value::<ProfilePatch>(patch).unwrap())
            .unwrap_or_else(|_| panic!("update"));
        self.observe();
        self.clock.adjust(3);
    }

    fn profile_list(&self) -> Vec<profile::ProfileRow> {
        self.db.read(profile::list).unwrap()
    }

    fn by_name(&self, name: &str) -> Option<profile::ProfileRow> {
        self.profile_list().into_iter().find(|p| p.name == name)
    }

    fn row(&self, id: &str) -> profile::ProfileRow {
        self.db.read(|c| profile::get(c, id)).unwrap().unwrap()
    }

    /// The saved approval rules' text (null for the defaults).
    fn saved(&self, id: &str) -> Option<Value> {
        self.db
            .read(|c| huntaway_store::rows::approval_log::saved_rules(c, id))
            .unwrap()
            .flatten()
            .map(|t| serde_json::from_str(&t).unwrap())
    }

    /// A scratch task in the profile: something of the profile's on this host.
    fn task(&self, profile_id: &str) {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| {
                huntaway_store::rows::task::insert(
                    tx,
                    &huntaway_store::rows::task::TaskRow::new(
                        &id,
                        profile_id,
                        "Notes",
                        "2026-11-30T00:00:00.000Z",
                    ),
                )
            })
            .unwrap();
    }

    /// A global skill added as the board adds one, and noted.
    fn add_skill(&self, name: &str, content: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| {
                tools::insert_skill(
                    tx,
                    &id,
                    None,
                    name,
                    content,
                    true,
                    "2026-11-30T00:00:00.000Z",
                )
            })
            .unwrap();
        self.observe();
        self.clock.adjust(3);
        id
    }

    fn skills(&self) -> Vec<(String, String, bool)> {
        self.db
            .read(|c| tools::skills(c, None))
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.content, s.enabled))
            .collect()
    }

    fn servers(&self) -> Vec<(String, Value, bool)> {
        self.db
            .read(|c| tools::servers(c, None))
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.config["url"].clone(), s.auto_allow))
            .collect()
    }

    fn peer(&self) -> Arc<dyn SyncPeer> {
        Arc::new(Peer {
            id: self.id.clone(),
            sync: self.sync.clone(),
        })
    }
}

struct Peer {
    id: String,
    sync: Arc<SettingsSync>,
}

impl SyncPeer for Peer {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.id
    }
    fn get(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            self.sync
                .status()
                .map(|s| serde_json::to_value(s).unwrap())
                .map_err(|e| format!("{e:?}"))
        })
    }
    fn merge(&self, entries: Vec<SyncEntry>) -> BoxFuture<'_, Result<(), String>> {
        // As the TS test's peer: a merge that fails is ignored.
        Box::pin(async move {
            let _ = self.sync.merge(&entries);
            Ok(())
        })
    }
}

/// A hub and hosts `a` and `b` (or `b_id`), syncing unless `on` says otherwise; `before` runs before sync starts.
struct T {
    hub: Board,
    a: Board,
    b: Board,
    clock: Clock,
    linked: Mutex<Vec<&'static str>>,
}

#[derive(Default)]
struct On {
    hub: Option<bool>,
    a: Option<bool>,
    b: Option<bool>,
    b_id: Option<&'static str>,
}

impl T {
    fn new(on: On, before: impl FnOnce(&Board, &Board, &Board)) -> T {
        let clock = Clock::new();
        let t = T {
            hub: Board::new("hub", &clock),
            a: Board::new("a", &clock),
            b: Board::new(on.b_id.unwrap_or("b"), &clock),
            clock,
            linked: Mutex::new(vec!["a", "b"]),
        };
        before(&t.hub, &t.a, &t.b);
        for (host, sw) in [(&t.hub, on.hub), (&t.a, on.a), (&t.b, on.b)] {
            host.write(
                "settings_sync",
                if sw == Some(false) {
                    Some("false")
                } else {
                    None
                },
            );
            host.observe();
        }
        t
    }

    fn of(on: On) -> T {
        T::new(on, |_, _, _| {})
    }

    async fn exchange(&self) {
        let linked = self.linked.lock().unwrap().clone();
        let peers: Vec<Arc<dyn SyncPeer>> = linked
            .iter()
            .map(|h| {
                if *h == "a" {
                    self.a.peer()
                } else {
                    self.b.peer()
                }
            })
            .collect();
        exchange_with(&self.hub.sync, &peers).await;
    }

    /// Exchanges until nothing moves, and checks that the hosts that sync then have the same entries.
    async fn settle(&self, hosts: &[&Board]) {
        for _ in 0..3 {
            self.exchange().await;
        }
        let Some((first, rest)) = hosts.split_first() else {
            return;
        };
        let theirs = first.entries();
        for h in rest {
            assert_eq!(h.entries(), theirs, "{} and {}", h.id, first.id);
        }
    }

    async fn settle_all(&self) {
        self.settle(&[&self.hub, &self.a, &self.b]).await
    }

    fn unlink(&self, h: &'static str) {
        self.linked.lock().unwrap().retain(|x| *x != h);
    }

    fn link(&self, h: &'static str) {
        self.linked.lock().unwrap().push(h);
    }
}

fn tag(e: SyncError) -> String {
    match e {
        SyncError::Error(e) => serde_json::to_value(e).unwrap()["_tag"]
            .as_str()
            .unwrap()
            .to_owned(),
        SyncError::Defect(d) => panic!("a defect: {d}"),
    }
}

fn lost_of(e: Option<SyncEntry>) -> Vec<(Value, String, String)> {
    e.map(|e| e.lost.into_iter().map(|l| (l.value, l.by, l.at)).collect())
        .unwrap_or_default()
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

#[tokio::test]
async fn a_change_on_one_host_reaches_the_others_and_one_made_while_away_isnt_a_conflict() {
    let t = T::of(On::default());
    t.settle_all().await;
    t.a.set(json!({ "default_model": "sonnet" }));
    t.settle_all().await;
    assert_eq!(t.b.get("default_model"), s("sonnet"));
    assert_eq!(t.hub.get("default_model"), s("sonnet"));
    let e = t.b.entry("global/default_model").unwrap();
    assert_eq!(
        (e.value, e.changed_by.as_str(), e.lost.len()),
        (json!("sonnet"), "a", 0)
    );

    t.unlink("b");
    t.a.set(json!({ "default_model": "haiku" }));
    t.a.set(json!({ "default_model": "fable" }));
    t.b.set(json!({ "default_effort": "low" }));
    t.settle(&[&t.hub, &t.a]).await;
    assert_eq!(t.b.get("default_model"), s("sonnet"));
    t.link("b");
    t.settle_all().await;
    assert_eq!(t.b.get("default_model"), s("fable"));
    assert_eq!(t.a.get("default_effort"), s("low"));
    assert!(t.hub.entries().iter().all(|x| x.lost.is_empty()));
    // Clearing a setting syncs too.
    t.b.set(json!({ "default_model": null }));
    t.settle_all().await;
    assert_eq!(t.a.get("default_model"), None);
}

#[tokio::test]
async fn the_same_setting_changed_apart_the_later_wins_and_the_other_can_be_picked() {
    let t = T::of(On::default());
    t.a.set(json!({ "default_model": "sonnet" }));
    t.settle_all().await;
    t.unlink("b");
    t.b.set(json!({ "default_model": "haiku" }));
    t.a.set(json!({ "default_model": "fable" }));
    t.settle(&[&t.hub, &t.a]).await;
    t.link("b");
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_model"), s("fable"));
    }
    let e = t.b.entry("global/default_model").unwrap();
    let lost: Vec<(Value, String)> = e
        .lost
        .iter()
        .map(|l| (l.value.clone(), l.by.clone()))
        .collect();
    assert_eq!(lost, vec![(json!("haiku"), "b".to_owned())]);
    assert_eq!((e.vv["a"], e.vv["b"]), (3, 2));

    t.a.sync
        .resolve("global/default_model", Some(json!("haiku")))
        .unwrap();
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_model"), s("haiku"));
    }
    assert!(t.hub.entry("global/default_model").unwrap().lost.is_empty());
}

#[tokio::test]
async fn dismissing_a_lost_value_keeps_the_winner_and_clears_it_on_every_host() {
    let t = T::of(On::default());
    t.settle_all().await;
    t.unlink("b");
    t.a.set(json!({ "default_effort": "low" }));
    t.b.set(json!({ "default_effort": "max" }));
    t.link("b");
    t.settle_all().await;
    let lost: Vec<(Value, String)> = lost_of(t.a.entry("global/default_effort"))
        .into_iter()
        .map(|(v, by, _)| (v, by))
        .collect();
    assert_eq!(lost, vec![(json!("low"), "a".to_owned())]);
    t.hub.sync.resolve("global/default_effort", None).unwrap();
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_effort"), s("max"));
        assert!(h.entry("global/default_effort").unwrap().lost.is_empty());
    }
    // A value no host can take isn't one to pick.
    let e =
        t.a.sync
            .resolve("global/default_effort", Some(json!("enormous")))
            .unwrap_err();
    assert_eq!(tag(e), "Invalid");
    assert_eq!(
        tag(t.a.sync.resolve("global/nothing", None).unwrap_err()),
        "Invalid"
    );
    assert_eq!(t.a.get("default_effort"), s("max"));
    assert_eq!(
        t.a.entry("global/default_effort").unwrap().value,
        json!("max")
    );
}

#[tokio::test]
async fn a_host_that_joins_with_settings_of_its_own_takes_the_boards_and_its_own_are_lost() {
    let t = T::of(On {
        b: Some(false),
        ..On::default()
    });
    t.settle(&[&t.hub, &t.a]).await;
    t.b.set(json!({ "default_model": "haiku", "default_effort": "low" }));
    t.a.set(json!({ "default_model": "sonnet" }));
    t.settle(&[&t.hub, &t.a]).await;
    assert_eq!(t.b.get("default_model"), s("haiku"));
    assert_eq!(t.a.get("default_effort"), None);
    assert_eq!(t.b.entries(), vec![]);
    assert_eq!(
        tag(t.b.sync.merge(&t.a.entries()).unwrap_err()),
        "Unavailable"
    );

    t.b.set(json!({ "settings_sync": true }));
    t.settle_all().await;
    assert_eq!(t.b.get("default_model"), s("sonnet"));
    assert_eq!(
        lost_of(t.a.entry("global/default_model")),
        vec![(json!("haiku"), "b".into(), "".into())]
    );
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_effort"), None);
    }
    assert_eq!(
        lost_of(t.a.entry("global/default_effort")),
        vec![(json!("low"), "b".into(), "".into())]
    );
    // What's the host's own never moves.
    t.a.set(json!({ "public_url": "https://a.example.com" }));
    t.settle_all().await;
    assert_eq!(t.b.get("public_url"), None);
    let own = [
        "public_url",
        "scratch_host",
        "settings_sync",
        "telemetry",
        "vapid",
    ];
    assert!(
        !t.a.entries()
            .iter()
            .any(|e| own.iter().any(|o| e.name.contains(o)))
    );
}

#[tokio::test]
async fn a_joining_host_whose_id_sorts_last_still_takes_the_boards_values() {
    let rules = json!([{ "tool": "Bash", "decision": "never" }]);
    let t = T::new(
        On {
            b: Some(false),
            b_id: Some("zz"),
            ..On::default()
        },
        |hub, a, b| {
            for h in [hub, a] {
                h.write("default_permission_mode", Some("plan"));
                let work = h.profile(json!({ "name": "work" }));
                let rules_svc = huntaway_runs::permissions::rules::ApprovalRules::new(h.db.clone());
                let update =
                    serde_json::from_value(json!({ "rules": rules, "expiry_minutes": 5 })).unwrap();
                rules_svc
                    .set(&work.id, &update)
                    .unwrap_or_else(|_| panic!("rules"));
                h.observe();
            }
            b.write("default_permission_mode", Some("bypassPermissions"));
            b.write("default_model", Some("haiku"));
            b.profile(json!({ "name": "work" }));
        },
    );
    t.settle(&[&t.hub, &t.a]).await;
    t.clock.adjust(3);
    t.b.set(json!({ "settings_sync": true }));
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_permission_mode"), s("plan"));
        assert_eq!(h.get("default_model"), None);
        let work = &h.profile_list()[0];
        assert_eq!(
            h.saved(&work.id),
            Some(json!({ "rules": rules, "expiry_minutes": 5 })),
            "{}",
            h.id
        );
    }
    assert_eq!(
        lost_of(t.hub.entry("global/default_permission_mode")),
        vec![(json!("bypassPermissions"), "zz".into(), "".into())]
    );
    assert_eq!(
        lost_of(t.hub.entry("global/default_model")),
        vec![(json!("haiku"), "zz".into(), "".into())]
    );
    t.b.sync
        .resolve("global/default_model", Some(json!("haiku")))
        .unwrap();
    t.settle_all().await;
    assert_eq!(t.hub.get("default_model"), s("haiku"));
}

#[tokio::test]
async fn a_setting_changed_while_sync_was_off_doesnt_win_when_it_comes_back_on() {
    let t = T::of(On {
        b_id: Some("zz"),
        ..On::default()
    });
    t.a.set(json!({ "default_model": "sonnet" }));
    t.settle_all().await;
    t.b.set(json!({ "settings_sync": false }));
    t.b.set(json!({ "default_model": "haiku", "default_effort": "low" }));
    t.a.set(json!({ "default_model": "fable" }));
    t.settle(&[&t.hub, &t.a]).await;
    assert_eq!(t.b.get("default_model"), s("haiku"));
    t.b.set(json!({ "settings_sync": true }));
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_model"), s("fable"));
        assert_eq!(h.get("default_effort"), None);
    }
    assert_eq!(
        lost_of(t.a.entry("global/default_model")),
        vec![(json!("haiku"), "zz".into(), "".into())]
    );
    t.b.set(json!({ "default_effort": "max" }));
    t.settle_all().await;
    assert_eq!(t.a.get("default_effort"), s("max"));
}

#[tokio::test]
async fn a_host_that_synced_alone_switched_off_and_joins_later_takes_the_boards_values() {
    let t = T::new(
        On {
            hub: Some(false),
            a: Some(false),
            b: Some(false),
            b_id: Some("zz"),
        },
        |_, _, b| {
            b.write("default_permission_mode", Some("bypassPermissions"));
            b.write("default_model", Some("haiku"));
        },
    );
    t.b.set(json!({ "settings_sync": true }));
    t.b.set(json!({ "default_effort": "low" }));
    t.exchange().await;
    t.b.set(json!({ "settings_sync": false }));
    t.hub.set(json!({ "settings_sync": true }));
    t.a.set(json!({ "settings_sync": true }));
    t.settle(&[&t.hub, &t.a]).await;
    t.b.set(json!({ "settings_sync": true }));
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.get("default_permission_mode"), None);
        assert_eq!(h.get("default_model"), None);
        assert_eq!(h.get("default_effort"), None);
    }
    for (name, value) in [
        ("global/default_permission_mode", "bypassPermissions"),
        ("global/default_model", "haiku"),
        ("global/default_effort", "low"),
    ] {
        assert_eq!(
            lost_of(t.hub.entry(name)),
            vec![(json!(value), "zz".into(), "".into())]
        );
    }
}

#[tokio::test]
async fn a_hub_with_sync_off_exchanges_nothing_and_only_hosts_that_can_take_part() {
    let off = T::of(On {
        hub: Some(false),
        ..On::default()
    });
    off.a.set(json!({ "default_model": "sonnet" }));
    off.exchange().await;
    assert_eq!(off.b.get("default_model"), None);
    assert_eq!(off.hub.get("default_model"), None);

    let hello = |caps: Vec<&str>, protocol: i64| -> LinkHello {
        serde_json::from_value(json!({
            "host_id": "b", "name": "b", "protocol": protocol, "version": "1", "capabilities": caps,
            "commit": null, "agents": true, "updates_from": null,
        }))
        .unwrap()
    };
    let p = huntaway_protocol::host::PROTOCOL;
    assert!(takes_part(&hello(vec!["settings_sync"], p)));
    assert!(!takes_part(&hello(vec![], p)));
    assert!(!takes_part(&hello(vec!["settings_sync"], p + 1)));
}

#[tokio::test]
async fn a_profiles_settings_go_by_its_name_and_a_profile_one_host_has_is_made_on_the_others() {
    let t = T::of(On::default());
    let pa = t.a.profile(json!({ "name": "work" }));
    let other = t.a.profile(json!({ "name": "personal" }));
    let pb = t.b.profile(json!({ "name": "work" }));
    assert_ne!(pa.id, pb.id);
    t.settle_all().await;
    t.a.patch(
        &pa.id,
        json!({ "limit_wait": true, "default_model": "opus", "agent_access": ["personal"], "tint": "#7c7cf8" }),
    );
    t.a.patch(&other.id, json!({ "merge_approval": true }));
    let rules = json!([{ "tool": "Bash", "decision": "never" }]);
    let svc = huntaway_runs::permissions::rules::ApprovalRules::new(t.a.db.clone());
    svc.set(
        &pa.id,
        &serde_json::from_value(json!({ "rules": rules, "expiry_minutes": 5 })).unwrap(),
    )
    .unwrap_or_else(|_| panic!("rules"));
    t.a.observe();
    t.settle_all().await;
    let work = t.b.row(&pb.id);
    assert_eq!(
        (
            work.limit_wait,
            work.default_model.as_deref(),
            work.agent_access.clone(),
            work.tint.as_deref()
        ),
        (
            true,
            Some("opus"),
            vec!["personal".to_owned()],
            Some("#7c7cf8")
        )
    );
    assert_eq!(
        t.b.saved(&pb.id),
        Some(json!({ "rules": rules, "expiry_minutes": 5 }))
    );
    let own = [
        "claude_config_ids",
        "clone_dir",
        "asana_token",
        "asana_user",
        "assistant_host",
    ];
    assert!(
        !t.b.entries()
            .iter()
            .any(|e| own.iter().any(|o| e.name.contains(o)))
    );

    for h in [&t.hub, &t.b] {
        assert!(h.by_name("personal").unwrap().merge_approval, "{}", h.id);
    }
    assert!(t.hub.entries().iter().all(|e| e.lost.is_empty()));

    // Renamed on a: renamed everywhere, the same profile with its work.
    let personal_on_b = t.b.by_name("personal").unwrap();
    t.b.task(&personal_on_b.id);
    t.a.patch(
        &other.id,
        json!({ "name": "home", "merge_approval": false }),
    );
    t.settle_all().await;
    for h in [&t.hub, &t.b] {
        let mut names: Vec<String> = h.profile_list().into_iter().map(|p| p.name).collect();
        names.sort();
        assert_eq!(names, vec!["home", "work"], "{}", h.id);
    }
    let home_on_b = t.b.by_name("home").unwrap();
    assert_eq!(
        (home_on_b.id.as_str(), home_on_b.merge_approval),
        (personal_on_b.id.as_str(), false)
    );
    assert_eq!(
        t.b.entry("profile/personal/exists").unwrap().value,
        json!({ "renamed_to": "home" })
    );
    t.a.patch(&other.id, json!({ "name": "house" }));
    t.settle_all().await;
    assert_eq!(t.b.row(&personal_on_b.id).name, "house");
    assert!(t.hub.entries().iter().all(|e| e.lost.is_empty()));
}

#[tokio::test]
async fn a_rename_that_changes_only_the_case_is_taken_with_what_follows_it() {
    let t = T::of(On::default());
    let p = t.a.profile(json!({ "name": "test" }));
    t.settle_all().await;
    let on_b = t.b.by_name("test").unwrap();
    t.a.patch(&p.id, json!({ "name": "Test" }));
    t.settle_all().await;
    t.a.patch(&p.id, json!({ "tint": "#336699" }));
    t.settle_all().await;
    let now = t.b.row(&on_b.id);
    assert_eq!(
        (now.name.as_str(), now.tint.as_deref()),
        ("Test", Some("#336699"))
    );
    let names: Vec<String> = t.b.profile_list().into_iter().map(|p| p.name).collect();
    assert_eq!(names, vec!["Test"]);
}

#[tokio::test]
async fn a_profile_removed_on_one_host_is_removed_on_the_others_but_never_where_it_holds_work() {
    let t = T::of(On::default());
    let pa = t.a.profile(json!({ "name": "side" }));
    t.settle_all().await;
    let on_b = t.b.by_name("side").expect("made on b");
    // Its folder was made, as `Profiles.folders` makes it.
    assert!(
        DataDir::at(t.b.data.path())
            .profile_dir(&on_b.id)
            .join("scratch")
            .is_dir()
    );
    t.b.task(&on_b.id);
    t.a.profiles()
        .delete(&pa.id)
        .unwrap_or_else(|_| panic!("delete"));
    t.a.observe();
    t.settle(&[&t.hub, &t.a]).await;
    assert!(t.hub.by_name("side").is_none());
    assert!(t.b.by_name("side").is_some());
    t.b.observe();
    t.settle(&[&t.hub, &t.a]).await;
    assert!(t.a.by_name("side").is_none());

    // The task gone, the removal waiting on b is taken, and the profile's folder goes after it.
    t.b.db
        .tx(|tx| tx.execute("DELETE FROM tasks WHERE profile_id = ?1", [&on_b.id]))
        .unwrap();
    t.settle_all().await;
    assert!(t.b.by_name("side").is_none());
    assert!(!DataDir::at(t.b.data.path()).profile_dir(&on_b.id).exists());
}

#[tokio::test]
async fn a_removal_that_was_rolled_back_takes_no_folder() {
    let t = T::of(On::default());
    let pa = t.a.profile(json!({ "name": "side" }));
    let other = t.a.profile(json!({ "name": "other" }));
    t.settle_all().await;
    let on_b = t.b.by_name("side").expect("made on b");
    let notes = DataDir::at(t.b.data.path())
        .profile_dir(&on_b.id)
        .join("scratch/notes.md");
    std::fs::write(&notes, "mine").unwrap();
    // Removed on a, it waits on b for its task to go.
    t.b.task(&on_b.id);
    t.a.profiles()
        .delete(&pa.id)
        .unwrap_or_else(|_| panic!("delete"));
    t.a.observe();
    t.settle_all().await;
    assert!(t.b.by_name("side").is_some());

    // The task gone, a resolve removes the profile and then fails, which undoes that; and it's given work again.
    t.b.db
        .tx(|tx| tx.execute("DELETE FROM tasks WHERE profile_id = ?1", [&on_b.id]))
        .unwrap();
    assert!(t.b.sync.resolve("no such setting", None).is_err());
    assert!(t.b.by_name("side").is_some());
    t.b.task(&on_b.id);

    // The next pass that changes a profile leaves it alone.
    t.a.patch(&other.id, json!({ "tint": "#336699" }));
    t.settle_all().await;
    assert_eq!(
        t.b.by_name("other").unwrap().tint.as_deref(),
        Some("#336699")
    );
    assert!(t.b.by_name("side").is_some());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "mine");
}

#[tokio::test]
async fn a_change_the_server_makes_itself_is_a_change_and_a_value_a_host_cant_take_stays_out() {
    let t = T::of(On::default());
    t.settle_all().await;
    t.a.write("default_model", Some("sonnet"));
    t.settle_all().await;
    assert_eq!(t.b.get("default_model"), s("sonnet"));

    // From a newer host: an effort this one doesn't know.
    let e = t.a.entry("global/default_effort").unwrap();
    let mut vv = e.vv.clone();
    vv.insert("z".into(), 1);
    vv.insert("a".into(), 5);
    let newer = SyncEntry {
        name: e.name.clone(),
        value: json!("galactic"),
        vv,
        changed_at: "2030-01-01T00:00:00.000Z".into(),
        changed_by: "z".into(),
        since: e.since.clone(),
        lost: e.lost.clone(),
    };
    assert_eq!(t.a.sync.merge(std::slice::from_ref(&newer)).unwrap(), 1);
    assert_eq!(t.a.get("default_effort"), None);
    t.settle_all().await;
    let on_b = t.b.entry("global/default_effort").unwrap();
    assert_eq!(
        huntaway_hosts::settings_sync::merge::canon_of(&on_b),
        huntaway_hosts::settings_sync::merge::canon_of(&newer)
    );
    t.a.set(json!({ "default_effort": "low" }));
    t.settle_all().await;
    assert_eq!(t.b.get("default_effort"), s("low"));
    let after = t.b.entry("global/default_effort").unwrap();
    assert_eq!((after.vv["z"], after.vv["a"]), (1, 6));
}

#[tokio::test]
async fn a_host_says_whether_sync_is_on_and_once_on_its_entries_are_its_values_from_before() {
    let clock = Clock::new();
    let h = Board::new("h", &clock);
    assert!(h.sync.status().unwrap().enabled);
    h.set(json!({ "settings_sync": false }));
    let off = h.sync.status().unwrap();
    assert_eq!(
        (off.enabled, off.host_id.as_str(), off.entries.len()),
        (false, "h", 0)
    );
    h.set(json!({ "settings_sync": true }));
    let got = h.sync.status().unwrap();
    assert!(got.enabled);
    assert!(
        got.entries
            .iter()
            .any(|e| e.name == "global/default_permission_mode")
    );
    assert!(
        got.entries
            .iter()
            .all(|e| e.changed_at.is_empty() && e.vv.keys().collect::<Vec<_>>() == vec!["h"])
    );
    h.set(json!({ "settings_sync": false }));
    assert_eq!(h.sync.status().unwrap().entries, vec![]);
    assert!(h.sync.resolve("global/default_model", None).is_err());
}

fn skill(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {name} for the fleet.\n---\n\n{body}\n")
}

#[tokio::test]
async fn a_skill_or_server_added_changed_or_removed_on_one_host_is_the_same_on_the_others() {
    let t = T::of(On::default());
    t.settle_all().await;
    let added = t.a.add_skill("deploy", &skill("deploy", "Do it this way."));
    let server = uuid::Uuid::new_v4().to_string();
    t.b.db
        .tx(|tx| {
            tools::insert_server(
                tx,
                &server,
                None,
                "docs",
                r#"{"type":"http","url":"https://docs.example.com/mcp"}"#,
                true,
                false,
                "2026-11-30T00:00:00.000Z",
            )
        })
        .unwrap();
    t.b.observe();
    t.clock.adjust(3);
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(
            h.skills(),
            vec![("deploy".into(), skill("deploy", "Do it this way."), true)],
            "{}",
            h.id
        );
        assert_eq!(
            h.servers(),
            vec![("docs".into(), json!("https://docs.example.com/mcp"), false)],
            "{}",
            h.id
        );
    }
    let on_b = t.b.db.read(|c| tools::skills(c, None)).unwrap()[0]
        .id
        .clone();
    t.b.db
        .tx(|tx| {
            tools::update_skill(
                tx,
                &on_b,
                "deploy",
                &skill("deploy", "Use the script."),
                false,
                "x",
            )
        })
        .unwrap();
    t.b.observe();
    t.clock.adjust(3);
    t.settle_all().await;
    assert_eq!(
        t.a.skills(),
        vec![("deploy".into(), skill("deploy", "Use the script."), false)]
    );

    t.a.db
        .tx(|tx| tools::remove(tx, ToolTable::Skills, None, &added))
        .unwrap();
    t.a.observe();
    t.clock.adjust(3);
    t.settle_all().await;
    for h in [&t.hub, &t.a, &t.b] {
        assert_eq!(h.skills(), vec![], "{}", h.id);
    }
}

#[tokio::test]
async fn a_skill_a_host_cant_take_stays_as_it_is_and_one_it_lacks_isnt_made_from_nothing() {
    let t = T::of(On::default());
    t.settle_all().await;
    let entry = |name: &str, value: Value| SyncEntry {
        name: name.into(),
        value,
        vv: [("x".to_owned(), 1)].into_iter().collect(),
        changed_at: "2026-11-16T00:00:00.000Z".into(),
        changed_by: "x".into(),
        since: "".into(),
        lost: vec![],
    };
    t.b.sync
        .merge(&[
            entry(
                "skill/deploy",
                json!({ "content": skill("other", "Do it this way."), "enabled": true }),
            ),
            entry(
                "mcp_server/odd",
                json!({ "config": {}, "enabled": true, "auto_allow": false }),
            ),
        ])
        .unwrap();
    assert_eq!(t.b.skills(), vec![]);
    assert_eq!(t.b.servers(), vec![]);
    t.a.sync.merge(&[entry("skill/gone", Value::Null)]).unwrap();
    assert_eq!(t.a.entry("skill/gone").unwrap().changed_by, "x");
}

#[tokio::test]
async fn a_profiles_configs_reviewers_and_options_go_by_name() {
    let t = T::of(On::default());
    let config = |b: &Board, name: &str, dir: &str| {
        b.profiles()
            .create_config(
                &serde_json::from_value(json!({ "name": name, "config_dir": dir })).unwrap(),
            )
            .unwrap_or_else(|_| panic!("config"))
    };
    let main_a = config(&t.a, "main", "/a/claude");
    let main_b = config(&t.b, "main", "/b/claude");
    config(&t.hub, "other", "/hub/claude");
    let work =
        t.a.profile(json!({ "name": "work", "claude_config_ids": [main_a.id] }));
    t.settle_all().await;
    t.a.patch(
        &work.id,
        json!({ "reviewers": [{ "claude_config_id": main_a.id, "model": "opus", "effort": null }] }),
    );
    t.a.profiles()
        .update_config(
            &main_a.id,
            &serde_json::from_value(json!({ "show_usage": false, "restart_window": true }))
                .unwrap(),
        )
        .unwrap_or_else(|_| panic!("config"));
    t.a.observe();
    t.clock.adjust(3);
    t.settle_all().await;

    let on_b = t.b.by_name("work").unwrap();
    assert_eq!(on_b.claude_config_ids, vec![main_b.id.clone()]);
    let reviewers: Vec<(Option<String>, Option<String>)> = on_b
        .reviewers
        .unwrap()
        .into_iter()
        .map(|r| (r.claude_config_id, r.model))
        .collect();
    assert_eq!(reviewers, vec![(Some(main_b.id.clone()), s("opus"))]);
    let b_main =
        t.b.db
            .read(|c| huntaway_store::rows::agent_config::get(c, &main_b.id))
            .unwrap()
            .unwrap();
    assert_eq!(
        (
            b_main.show_usage,
            b_main.restart_window,
            b_main.config_dir.as_str()
        ),
        (false, true, "/b/claude")
    );

    // The hub has no config of that name: its "work" waits with none, and sends nothing back as a change.
    assert_eq!(
        t.hub.by_name("work").unwrap().claude_config_ids,
        Vec::<String>::new()
    );
    assert_eq!(
        t.a.by_name("work").unwrap().claude_config_ids,
        vec![main_a.id.clone()]
    );
    assert!(t.a.entries().iter().all(|e| e.lost.is_empty()));
}
