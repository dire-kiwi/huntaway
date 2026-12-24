//! Settings' hosts, a host's page and its server.

use serde_json::json;

use super::*;
use crate::page::Page;
use crate::settings::Dialog;
use crate::settings::server;

/// What a board has to answer, by method.
type AtHand = Vec<(&'static str, Value)>;

/// A board that answers `reads` with what is at hand, and agrees to the rest. What is at hand can be changed.
fn standing(rt: &mut Runtime<State>, reads: AtHand) -> (Calls, Arc<Mutex<AtHand>>) {
    let had = Arc::new(Mutex::new(reads));
    let of = had.clone();
    let calls = answering(rt, move |method| Ok(of.lock().unwrap().iter().find(|(m, _)| *m == method).map_or(Value::Null, |(_, v)| v.clone())));
    (calls, had)
}

fn status(boot: &str, restart: Value) -> Value {
    json!({ "boot_id": boot, "started_at": "", "version": "1.4.0", "source_dir": "/src", "source_commit": "c41d0be2aa", "running_commit": "8f2c1a9d77", "running_agents": 0, "restart": restart })
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

const YEAR: i64 = 365 * 86_400_000;
/// Later than any test runs.
const LATER: i64 = 200 * YEAR;

/// Asks for `reads` again, as time does.
fn again(rt: &mut Runtime<State>, reads: &[&str]) {
    rt.state.reread(reads);
    settle(rt);
    settle(rt);
}

#[test]
fn hosts_are_updated_together_and_followed_until_they_are_back() {
    let mut rt = app("settings-hosts");
    let (calls, had) = standing(&mut rt, vec![("admin.status", status("b-1", Value::Null))]);
    click(&mut rt, &format!("host/{LAPTOP}/update"));
    let mut sent: Vec<_> = called(&calls, "hub.hosts.pushUpdate").iter().map(|p| p["id"].as_str().unwrap().to_owned()).collect();
    sent.sort();
    assert_eq!(sent, [LAPTOP, "old"], "the one that is offline is updated too, as it speaks another protocol");
    assert!(shows(&rt, "starting…") && !there(&rt, &format!("host/{LAPTOP}/update")));
    had.lock().unwrap()[0].1 = status("b-1", json!({ "phase": "building_server", "log": "", "error": null }));
    again(&mut rt, &["admin.status"]);
    assert!(shows(&rt, "building server…"));
    had.lock().unwrap()[0].1 = status("b-2", Value::Null);
    again(&mut rt, &["admin.status"]);
    assert!(!shows(&rt, "building server…"), "it is another start of its server");
}

#[test]
fn an_update_that_fails_says_why() {
    let mut rt = app("settings-hosts");
    let calls = answering(&mut rt, |method| match method {
        "hub.hosts.pushUpdate" => Err(refused("Its checkout has changes.")),
        "admin.status" => Ok(status("b-1", Value::Null)),
        _ => Ok(Value::Null),
    });
    click(&mut rt, &format!("host/{LAPTOP}/update"));
    assert_eq!(called(&calls, "hub.hosts.pushUpdate").len(), 2);
    assert!(shows(&rt, "Couldn't update it: Its checkout has changes."));
    assert!(there(&rt, &format!("host/{LAPTOP}/update")), "it can be tried again");
}

#[test]
fn a_host_is_named_allowed_things_and_taken_off() {
    let mut rt = app("settings-hosts");
    let calls = agreeing(&mut rt);
    click(&mut rt, &format!("host/{LAPTOP}/rename"));
    rt.state.settings.acts.clear();
    press(&mut rt, Key::Escape, Mods::default());
    assert!(called(&calls, "hub.hosts.update").is_empty() && !there(&rt, "host/name"));
    click(&mut rt, &format!("host/{LAPTOP}/rename"));
    write(&mut rt, " two");
    press(&mut rt, Key::Enter, Mods::default());
    click(&mut rt, &format!("host/{LAPTOP}/uplink"));
    let sent = called(&calls, "hub.hosts.update");
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0]["name"].as_str().unwrap().contains("two") && sent[1] == json!({ "id": LAPTOP, "uplink": false }));
    click(&mut rt, &format!("host/{LAPTOP}/remove"));
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "hub.hosts.remove"), [json!({ "id": LAPTOP })]);
}

#[test]
fn a_host_is_added_over_ssh_or_by_its_address() {
    let mut rt = app("settings-hosts");
    let calls = agreeing(&mut rt);
    click(&mut rt, "hosts/add");
    write(&mut rt, "me");
    let _off = rt.try_click("add/go");
    assert!(called(&calls, "hub.hosts.addSsh").is_empty());
    click(&mut rt, "add/target");
    press(&mut rt, Key::End, Mods::default());
    write(&mut rt, "@box");
    click(&mut rt, "add/go");
    assert_eq!(called(&calls, "hub.hosts.addSsh"), [json!({ "target": "me@box", "ssh_port": 22, "remote_port": 7879 })]);
    assert_eq!(rt.state.over, None);
    click(&mut rt, "hosts/add");
    assert_eq!(rt.state.over, Some(Over::Settings(Dialog::AddHost)));
    click(&mut rt, "add/how/url");
    rt.state.settings.acts.clear();
    click(&mut rt, "add/url");
    press(&mut rt, Key::End, Mods::default());
    write(&mut rt, "box:1");
    click(&mut rt, "add/token");
    typed(&mut rt, "secret");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(called(&calls, "hub.hosts.add"), [json!({ "url": "http://box:1", "token": "secret" })]);
}

#[test]
fn a_restart_is_followed_until_the_server_is_another() {
    let mut rt = app("settings-server-restart");
    let (calls, had) = standing(&mut rt, vec![("admin.status", status("b-1", Value::Null))]);
    click(&mut rt, "restart/rebuild");
    click(&mut rt, "restart/go");
    assert_eq!(called(&calls, "admin.restart"), [json!({ "rebuild": false })]);
    assert!(there(&rt, "progress") && !there(&rt, "restart/close"), "it stays while the server is on its way");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.over.is_some());
    // The server that is late may be left.
    server::follow(&mut rt.state, LATER);
    had.lock().unwrap()[0].1 = status("b-1", json!({ "phase": "restarting", "log": "", "error": null }));
    again(&mut rt, &["admin.status"]);
    server::follow(&mut rt.state, LATER);
    settle(&mut rt);
    assert!(there(&rt, "late") && there(&rt, "restart/close"));
    had.lock().unwrap()[0].1 = status("b-2", Value::Null);
    again(&mut rt, &["admin.status"]);
    assert_eq!(rt.state.over, None);
    assert!(!server::is_watched(&rt.state, STUDIO));
}

#[test]
fn a_restart_that_fails_can_be_tried_again() {
    let mut rt = app("settings-server-restart");
    let failed = |why: &str| status("b-1", json!({ "phase": "failed", "log": "no such file", "error": why }));
    let (calls, had) = standing(&mut rt, vec![("admin.status", failed("An old one."))]);
    again(&mut rt, &["admin.status"]);
    assert!(!there(&rt, "restart/still") && shows(&rt, "Rebuild before restarting"), "what failed before isn't of this dialog");
    click(&mut rt, "restart/go");
    assert!(there(&rt, "progress"), "what the server still says is from before");
    had.lock().unwrap()[0].1 = failed("The build failed.");
    again(&mut rt, &["admin.status"]);
    assert!(shows(&rt, "The build failed.") && shows(&rt, "The server is still running the previous build."));
    click(&mut rt, "restart/go");
    assert_eq!(called(&calls, "admin.restart").len(), 2);
}

#[test]
fn another_hosts_restart_is_followed_on_its_page() {
    let mut rt = app("settings-host-remote");
    let there_is = json!({ "boot_id": "b-9", "started_at": "", "version": "1.4.0", "running_agents": 0, "restart": null, "release": { "repo": "a/b", "running": "1.4.0", "staged": "1.5.0" } });
    let (calls, had) = standing(&mut rt, vec![("admin.status", there_is.clone())]);
    server::ask(&mut rt.state, "hub", server::Way::Release);
    settle(&mut rt);
    click(&mut rt, "restart/go");
    assert_eq!(called(&calls, "admin.updateRelease"), [json!({ "version": "1.5.0" })]);
    assert!(rt.state.over.is_none() && server::is_watched(&rt.state, "hub"));
    let mut back = there_is;
    back["boot_id"] = "b-10".into();
    had.lock().unwrap()[0].1 = back;
    again(&mut rt, &["admin.status"]);
    assert!(!server::is_watched(&rt.state, "hub"));
}

#[test]
fn the_sidebar_offers_what_the_server_could_run() {
    let mut rt = app("settings-server");
    settle(&mut rt);
    assert!(shows(&rt, "1 new commit · Update"));
    click(&mut rt, "server/offered");
    assert_eq!(rt.state.over, Some(Over::Settings(Dialog::Restart(STUDIO.into()))));
    press(&mut rt, Key::Escape, Mods::default());
    click(&mut rt, &format!("open-host/{LAPTOP}"));
    assert_eq!(rt.state.page, Page::Host(LAPTOP.into()));
    click(&mut rt, "host/back");
    assert!(matches!(rt.state.page, Page::Settings(_)));
}

#[test]
fn a_hosts_page_saves_what_was_changed() {
    let mut rt = app("settings-host");
    let calls = agreeing(&mut rt);
    let sent = |calls: &Calls| called(calls, "host.updateSettings").iter().map(|p| p["patch"].clone()).collect::<Vec<_>>();
    click(&mut rt, "host/default/default_effort");
    click(&mut rt, "pick/max");
    click(&mut rt, "host/default/default_model");
    click(&mut rt, "pick/\u{0}other");
    click(&mut rt, "host/model");
    press(&mut rt, Key::End, Mods::default());
    write(&mut rt, "-next");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(sent(&calls), [json!({ "default_effort": "max" }), json!({ "default_model": "opus-next" })]);

    // A look at a field changes nothing.
    rt.wheel(700.0, 500.0, -640.0);
    settle(&mut rt);
    click(&mut rt, "host/tool/0/command");
    assert!(!there(&rt, "host/tools/save"));
    press(&mut rt, Key::End, Mods::default());
    write(&mut rt, " -a");
    click(&mut rt, "host/tools/cancel");
    assert!(!there(&rt, "host/tools/save"));
    rt.wheel(700.0, 500.0, -200.0);
    settle(&mut rt);
    click(&mut rt, "host/tools/add");
    write(&mut rt, "top");
    click(&mut rt, "host/tool/1/command");
    write(&mut rt, "htop");
    click(&mut rt, "host/tools/save");
    let tools = json!([{ "id": "t-1", "name": "git", "command": "lazygit" }, { "id": "", "name": "top", "command": "htop" }]);
    assert_eq!(sent(&calls)[2], json!({ "terminal_tools": tools }));
    assert!(!there(&rt, "host/tools/save"));
}

#[test]
fn telemetry_is_saved_with_a_password_only_when_one_was_written() {
    let mut rt = app("settings-host");
    let had = rt.state.read(STUDIO, "admin.telemetry", Value::Null, None).value().cloned().unwrap();
    let calls = answering(&mut rt, move |method| Ok(if method == "admin.telemetry" { had.clone() } else { json!({ "ok": false, "error": "No such table." }) }));
    rt.wheel(700.0, 500.0, -9000.0);
    settle(&mut rt);
    click(&mut rt, "telemetry/user");
    press(&mut rt, Key::End, Mods::default());
    write(&mut rt, "-2");
    click(&mut rt, "telemetry/test");
    assert!(shows(&rt, "No such table."));
    click(&mut rt, "telemetry/save");
    click(&mut rt, "telemetry/password");
    typed(&mut rt, "hush");
    click(&mut rt, "telemetry/save");
    let sent = called(&calls, "admin.updateTelemetry");
    let patch = json!({ "url": "http://192.168.1.10:8123", "database": "huntaway", "user": "studio-2", "logs": "warn", "agents": true });
    assert_eq!((sent.len(), &sent[0]), (2, &json!({ "patch": patch })));
    assert_eq!(sent[1]["patch"]["password"], "hush");
    click(&mut rt, "telemetry/off");
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "admin.updateTelemetry")[2], json!({ "patch": { "url": null } }));
}

#[test]
fn the_picked_sites_sign_ins_go_into_a_space() {
    let mut rt = app("settings-host-bring");
    let had: AtHand = [
        ("teleport.sources", Value::Null),
        ("teleport.sites", json!({ "browser": "chrome", "profile": "Default" })),
        ("teleport.imports", json!({ "id": "sp-1" })),
        ("spaces.status", Value::Null),
    ]
    .map(|(m, payload)| (m, rt.state.read(STUDIO, m, payload, None).value().cloned().unwrap()))
    .to_vec();
    let (calls, _) = standing(&mut rt, had);
    click(&mut rt, "site/accounts.example.com");
    click(&mut rt, "site/news.example.com");
    click(&mut rt, "space/bring/go");
    let sent = json!({ "id": "sp-1", "browser": "chrome", "profile": "Default", "sites": ["github.com", "news.example.com"], "wipe_after": "never" });
    assert_eq!(called(&calls, "teleport.bring"), [sent]);
    assert_eq!(rt.state.over, None);
}
