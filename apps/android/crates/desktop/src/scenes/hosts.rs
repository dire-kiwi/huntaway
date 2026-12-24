//! Settings' hosts and servers, a host's own page, and their dialogs.

use std::sync::Arc;

use serde_json::{Value, json};

use super::settings::{Tab, shown};
use super::{LAPTOP, STUDIO, ago};
use crate::page::Page;
use crate::settings::server::{Way, ask};
use crate::settings::{Dialog, open};
use crate::state::State;
use huntaway_client::model::{Host, TerminalTool};

fn release(phase: Option<&str>) -> Value {
    json!({
        "repo": "dire-kiwi/huntaway", "running": "1.4.0", "exe": "/opt/Huntaway/server/huntaway", "prereleases": false, "checked_at": ago(12), "error": null, "rate_limit_reset": null, "bundled_server": "1.3.0",
        "latest": { "version": "1.5.0", "prerelease": false, "published_at": ago(600), "notes": "## What's new\n\n- A desktop app drawn by Rune\n- Hosts update together\n\nThanks to everyone who tried it.", "url": "https://github.com/dire-kiwi/huntaway/releases/tag/v1.5.0", "asset": { "name": "a", "url": "", "size": 1, "sha256": null }, "newer": true },
        "shell": { "version": "1.3.0", "install": "pacman", "path": null, "outdated": true, "package": { "name": "huntaway.pkg.tar.zst", "url": "https://example.com/huntaway-1.5.0.pkg.tar.zst", "size": 1, "sha256": null } },
        "staged": if phase.is_none() { json!("1.5.0") } else { Value::Null },
        "download": phase.map(|phase| json!({ "version": "1.5.0", "phase": phase, "bytes": 42_000_000, "total": 96_000_000, "error": null })),
        "previous": "1.3.0", "bad": ["1.3.9"], "rollback_to": "1.3.0",
    })
}

fn checkout() -> Value {
    json!({
        "boot_id": "b-1", "started_at": ago(300), "version": "1.4.0", "updates_from": "checkout", "source_dir": "/home/me/code/huntaway", "running_commit": "8f2c1a9d77", "running_agents": 3, "restart": null,
        "source_commit": "c41d0be2aa", "source_branch": "try-rune", "dirty": true, "new_commits": ["c41d0be Say when a host is late", "77aa012 Draw the hosts"], "update_from": "work-hub",
        "deployed": { "commit": "99ab01cd22", "checked_at": ago(4), "error": null }, "deployed_commits": ["99ab01c Keep the log's end in view"],
    })
}

pub(super) fn hosts(s: &mut State) {
    shown(s, Tab::Hosts);
    let host = |id: &str, name: &str, more: Value| -> Host {
        let mut v = json!({ "id": id, "name": name, "connected": true, "status": "connected", "protocol": 1, "version": "1.4.0", "commit": "8f2c1a9d77", "updates_from": "checkout", "capabilities": ["settings_sync"] });
        if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
            v.extend(more);
        }
        serde_json::from_value(v).unwrap_or_default()
    };
    let own = Arc::make_mut(&mut s.board);
    let had = own.hosts.clone();
    own.hosts = vec![
        host(STUDIO, "Studio", json!({ "local": true, "mode": "local", "commit": "c41d0be2aa" })),
        host(LAPTOP, "Laptop", json!({ "mode": "ssh", "url": "ssh://me@laptop", "mesh": true, "uplink": true })),
        host(
            "hub",
            "Work hub",
            json!({ "mode": "inbound", "url": "http://hub:7879", "uplink": true, "mesh": false, "agents": false, "updates_from": "releases", "role": "access" }),
        ),
        host(
            "old",
            "Old server",
            json!({ "mode": "outbound", "connected": false, "status": "needs_update", "protocol": 0, "commit": "1111111aa", "last_seen": ago(90) }),
        ),
        host(
            "attic",
            "Attic",
            json!({ "mode": "mesh", "through": LAPTOP, "connected": false, "status": "offline", "status_reason": "no route", "last_seen": ago(9000) }),
        ),
    ];
    for h in &mut own.hosts {
        h.settings = had.iter().find(|x| x.id == h.id).map(|h| h.settings.clone()).unwrap_or_default();
    }
    let studio = &mut own.hosts[0].settings;
    studio.default_model = Some("opus".into());
    studio.default_effort = Some("high".into());
    studio.terminal_tools = vec![TerminalTool { id: "t-1".into(), name: "git".into(), command: "lazygit".into() }];
    let put = |host: &str, method, value| s.reads.put(host, method, Value::Null, value);
    put(STUDIO, "admin.status", checkout());
    put(
        "hub",
        "admin.status",
        json!({ "boot_id": "b-9", "started_at": ago(9000), "version": "1.4.0", "updates_from": "releases", "source_dir": null, "running_commit": "8f2c1a9d77", "running_agents": 0, "restart": null, "release": release(None),
            "service": { "unit": "huntaway.service", "path": "~/.config/systemd/user/huntaway.service", "installed": true, "enabled": true, "running": true, "other": null, "linger": false, "user": "me" } }),
    );
    put(
        STUDIO,
        "hub.hosts.discover",
        json!({ "tailscale": true, "hosts": [
            { "host_id": "n-1", "name": "Build box", "url": "http://buildbox:7879", "via": "tailscale", "version": "1.4.0", "protocol": 1, "capabilities": [], "linked": false },
            { "host_id": LAPTOP, "name": "Laptop", "url": "http://laptop:7879", "via": "lan", "version": "1.4.0", "protocol": 1, "capabilities": [], "linked": true },
        ] }),
    );
    put(STUDIO, "hub.hosts.sshKey", json!({ "public_key": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIexample huntaway" }));
    s.reads.put(
        STUDIO,
        "hub.hosts.join",
        json!({ "url": s.link.url.trim_end_matches('/') }),
        json!({ "hub_token": "h", "host_token": "t", "command": "huntaway serve --hub http://studio:7879 --hub-token h" }),
    );
}

/// The page of a host that has something of everything.
pub(super) fn host(s: &mut State) {
    hosts(s);
    let put = |method, value| s.reads.put(STUDIO, method, Value::Null, value);
    put(
        "settingsSync.get",
        json!({ "enabled": true, "host_id": STUDIO, "entries": [
            { "name": "profile/My%20work/default_model", "value": "opus", "vv": {}, "changed_at": ago(5), "changed_by": LAPTOP, "since": "", "lost": [{ "value": "sonnet", "by": STUDIO, "at": ago(7) }] },
        ] }),
    );
    put(
        "admin.telemetry",
        json!({ "url": "http://192.168.1.10:8123", "database": "huntaway", "user": "studio", "has_password": true, "logs": "warn", "agents": true, "flag_url": null, "from": "settings", "state": "retrying",
            "queued": { "runs": 3, "events": 40 }, "sent": 5120, "dropped": 0, "last_ok_at": ago(6), "last_error": "Connection refused", "last_error_at": ago(1), "next_attempt_at": ago(-3) }),
    );
    put(
        "desktop.status",
        json!({ "enabled": true, "platform": "linux-x64", "release": { "version": "0.5.1", "bytes": 1 }, "installed": { "path": "~/.local/bin/cua-driver", "source": "installed", "version": "0.5.0" },
            "install": null, "driver": { "state": "running", "version": "0.5.0", "error": null, "started_at": ago(20), "last_call_at": ago(2), "tools": 9, "stderr": "" }, "session": "wayland", "locked": false, "in_use_by": { "task_id": "t-177", "title": "Port the desktop UI" } }),
    );
    put(
        "spaces.status",
        json!({ "docker": { "available": true, "version": "27", "reason": null }, "agent_tools": false, "base_image": "ghcr.io/trycua/desktop", "spaces": [
            { "id": "sp-1", "name": "Browser tests", "image": "i", "state": "running", "detail": null, "direct": false, "claude_config_id": "c-1", "codex_config_id": null, "created_at": ago(500) },
            { "id": "sp-2", "name": "Scratch", "image": "i", "state": "preparing", "detail": "Pulling the image…", "direct": false, "claude_config_id": null, "codex_config_id": null, "created_at": ago(1) },
        ] }),
    );
    s.visit(Page::Host(STUDIO.into()));
}

/// The dialog that brings a browser's sign-ins into a Space.
pub(super) fn bring(s: &mut State) {
    host(s);
    s.reads.put(
        STUDIO,
        "teleport.sources",
        Value::Null,
        json!([{ "key": "chrome", "kind": "chromium", "label": "Chrome", "profiles": [{ "id": "Default", "label": "Sam" }] }]),
    );
    let site = |site: &str, signed_in: bool, provider: bool| json!({ "site": site, "cookie_count": 12, "storage_count": 2, "signed_in": signed_in, "identity_provider": provider });
    s.reads.put(
        STUDIO,
        "teleport.sites",
        json!({ "browser": "chrome", "profile": "Default" }),
        json!({ "browser": "chrome", "kind": "chromium", "profile": "Default", "sites": [site("github.com", true, false), site("accounts.example.com", true, true), site("news.example.com", false, false)] }),
    );
    s.reads.put(
        STUDIO,
        "teleport.imports",
        json!({ "id": "sp-1" }),
        json!([{ "import_id": "im-1", "space_id": "sp-1", "app": "chrome", "label": "Chrome · Sam", "site_count": 2, "expires_at": null, "created_at": ago(80) }]),
    );
    open(s, Dialog::Bring { host: STUDIO.into(), space: "sp-1".into() });
}

pub(super) fn server(s: &mut State) {
    hosts(s);
    s.visit(Page::Settings(Tab::Server));
}

/// A server of releases, one of which is on its way.
pub(super) fn releases(s: &mut State) {
    server(s);
    s.reads.put(
        STUDIO,
        "admin.status",
        Value::Null,
        json!({ "boot_id": "b-1", "started_at": ago(300), "version": "1.4.0", "running_commit": null, "running_agents": 0, "restart": null, "source_dir": null, "release": release(Some("downloading")) }),
    );
}

pub(super) fn update(s: &mut State) {
    server(s);
    s.reads.put(
        STUDIO,
        "admin.status",
        Value::Null,
        json!({ "boot_id": "b-1", "started_at": ago(300), "version": "1.4.0", "running_commit": null, "running_agents": 2, "restart": null, "source_dir": null, "release": release(None) }),
    );
    ask(s, STUDIO, Way::Release);
}

pub(super) fn restart(s: &mut State) {
    server(s);
    ask(s, STUDIO, Way::Restart);
}

/// The same, while it builds.
pub(super) fn restarting(s: &mut State) {
    server(s);
    let mut status = checkout();
    status["restart"] = json!({ "phase": "building_server", "log": "vite v8.0.0 building for production…\n✓ 2841 modules transformed.\n✓ built in 9.1s\n   Compiling ia-shim v1.4.0", "error": null });
    s.reads.put(STUDIO, "admin.status", Value::Null, status);
    ask(s, STUDIO, Way::Restart);
}
