//! Settings, with something of each tab to show.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{LAPTOP, NOW, STUDIO, ago, board};
use crate::page::Page;
pub(super) use crate::settings::Tab;
use crate::state::State;
use huntaway_client::logic::board::iso;
use huntaway_client::logic::notify::Mode;
use huntaway_client::model::Project;

pub(crate) fn shown(s: &mut State, tab: Tab) {
    board(s);
    let own = Arc::make_mut(&mut s.board);
    let old = |host: &str, id: &str, name: &str, key: &str, at: i64| Project {
        host_id: host.into(),
        id: id.into(),
        profile_id: "work".into(),
        name: name.into(),
        key: key.into(),
        archived_at: Some(ago(at)),
        ..Project::default()
    };
    own.archived = vec![old(STUDIO, "p-old", "Old site", "OLD", 90_000), old(LAPTOP, "p-try", "A try-out", "TRY", 300)];
    own.hosts[0].settings.experiments = vec!["fold_turns".into()];
    s.prefs.notify.mode = Mode::Both;
    s.prefs.keys.insert("task.new".into(), "n".into());
    let put = |method, value| s.reads.put(STUDIO, method, Value::Null, value);
    let events =
        |prompts: &str| json!({ "attention": true, "review": true, "merge": false, "done": false, "prompts": prompts, "replies": true, "reports": false });
    put(
        "hub.push.info",
        json!({ "public_key": "", "subscriptions": [
            { "id": "d-1", "endpoint": "", "kind": "expo", "name": "Pixel", "events": events("all"), "created_at": ago(9000), "last_sent_at": ago(12), "last_error": null },
            { "id": "d-2", "endpoint": "", "kind": "web", "name": "Safari on a phone", "events": events("assistant"), "created_at": ago(700), "last_sent_at": null, "last_error": "The push service refused it." },
        ] }),
    );
    put(
        "speech.status",
        json!({
            "unsupported": null, "active": "base", "failed": null, "downloading": { "model": "large", "phase": "downloading", "received": 700_000_000, "total": 1_600_000_000 },
            "models": [
                { "id": "base", "name": "Whisper base", "description": "Quick, and good enough for most", "size": 148_000_000, "languages": ["en"], "recommended": true, "installed": true },
                { "id": "small", "name": "Whisper small", "description": "Slower and better", "size": 488_000_000, "languages": ["en", "de", "fr"], "recommended": false, "installed": true },
                { "id": "large", "name": "Whisper large", "description": "The best, and the slowest", "size": 1_600_000_000, "languages": ["a", "b", "c", "d", "e"], "recommended": false, "installed": false },
                { "id": "tiny", "name": "Whisper tiny", "description": "For slow computers", "size": 78_000_000, "languages": ["en"], "recommended": false, "installed": false },
            ],
        }),
    );
    put("host.info", json!({ "hostname": "studio.local" }));
    put(
        "hub.devices.list",
        json!({
            "current": null, "pairing": { "pin": "123456", "expires_at": iso(NOW + 252_000), "tries_left": 4 },
            "devices": [{ "id": "phone", "name": "Pixel", "created_at": ago(9000), "last_used_at": ago(3) }],
        }),
    );
    put(
        "plugins.list",
        json!([
            { "id": "notes", "name": "Notes", "version": "1.2.0", "description": "Notes beside the board.", "nav": { "title": "Notes" }, "settings": { "title": "Notes" }, "task": false, "error": null, "mcp": { "tools": ["add_note", "find_notes"] } },
            { "id": "broken", "name": "Weather", "version": "0.1.0", "description": null, "nav": null, "settings": null, "task": false, "error": "It needs a key.", "mcp": null },
        ]),
    );
    s.reads.put(
        STUDIO,
        "assistant.google",
        json!({ "profile_id": "work" }),
        json!({ "connected": true, "account": "sam@example.com", "problem": null, "warnings": [], "server": { "on": true }, "client_secret": { "path": "~/google.json" }, "consent_command": "", "host": "Studio", "consent_port": 8000 }),
    );
    s.reads.put(
        STUDIO,
        "assistant.google",
        json!({ "profile_id": "home" }),
        json!({ "connected": false, "account": null, "problem": null, "warnings": [], "server": null, "client_secret": { "path": "~/google.json" }, "consent_command": "huntaway google consent", "host": "Studio", "consent_port": 8000 }),
    );
    s.visit(Page::Settings(tab));
}
