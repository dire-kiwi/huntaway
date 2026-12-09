//! The host's settings (apps/server/src/settings; docs/plan/06-server.md, Settings): [`HostSettings`], typed over the
//! `settings` table (`HostSettings.ts`), and [`folders`], the folder browser (`Folders.ts`). Their reads are the
//! board's (`crate::board`); the writes are here. They move to `huntaway-board::settings` with the board's crate.

pub mod folders;

use huntaway_platform::db::{Db, Tx};
use huntaway_platform::socks::check_socks_proxy;
use huntaway_protocol::domain::{
    HostRole, HostSettings as Settings, HostSettingsPatch, TerminalTool,
};
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::host::UpdateSettings;
use huntaway_store::rows::settings::{EXPERIMENTS, experiment_key, set};
use rusqlite::OptionalExtension;

use crate::board::{Fail, host_settings};
use huntaway_protocol::errors::RpcError;

/// The `settings` keys these settings are kept under (docs/plan/inventory/09-data-model.md, section 3d).
mod key {
    pub const DEFAULT_MODEL: &str = "default_model";
    pub const DEFAULT_EFFORT: &str = "default_effort";
    pub const DEFAULT_PERMISSION_MODE: &str = "default_permission_mode";
    pub const SCRATCH_HOST: &str = "scratch_host";
    pub const TERMINAL_TOOLS: &str = "terminal_tools";
    pub const PUBLIC_URL: &str = "public_url";
    pub const SOCKS_PROXY: &str = "socks_proxy";
    pub const RELEASE_PRERELEASES: &str = "release_prereleases";
    pub const SETTINGS_SYNC: &str = "settings_sync";
    pub const ROLE: &str = "host_role";
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

/// A tool id ends up in tmux session names.
fn valid_tool_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The given terminal tools (`HostSettingsPatch`'s items), checked and tidied (`checkTerminalTools`): a name and a
/// command each, trimmed; a tool without a usable id, or with one an earlier tool has, gets `new_id()`.
pub fn check_terminal_tools(
    given: &[huntaway_protocol::domain::HostSettingsPatchTerminalToolsItem],
    mut new_id: impl FnMut() -> String,
) -> Result<Vec<TerminalTool>, Fail> {
    let mut out: Vec<TerminalTool> = vec![];
    for tool in given {
        let name = tool.name.trim();
        let command = tool.command.trim();
        if name.is_empty() || command.is_empty() {
            return Err(invalid(
                "terminal_tools",
                "each terminal tool needs a name and a command",
            ));
        }
        let asked = tool.id.as_deref().map(str::trim).unwrap_or("");
        let id = if valid_tool_id(asked) && !out.iter().any(|t| t.id == asked) {
            asked.to_owned()
        } else {
            new_id()
        };
        out.push(TerminalTool {
            id,
            name: name.to_owned(),
            command: command.to_owned(),
        });
    }
    Ok(out)
}

/// Whether a character is one JavaScript's `\s` (with `u`) matches.
pub fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The public URL as stored (`checkPublicUrl`): trimmed, without trailing slashes, http(s), no spaces, at most 500
/// bytes. Blank is none.
pub fn check_public_url(given: &str) -> Result<Option<String>, Fail> {
    let url = given.trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(None);
    }
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(js_space)
        || url.len() > 500
    {
        return Err(invalid(
            "public_url",
            "public_url must be an http(s) URL, like https://board.example.com",
        ));
    }
    Ok(Some(url.to_owned()))
}

/// Whether `id` is a linked host (a `links` row): what a setting naming one must be.
pub fn link_exists(conn: &rusqlite::Connection, id: &str) -> Result<bool, Fail> {
    Ok(conn
        .query_row("SELECT 1 FROM links WHERE id = ?1", [id], |_| Ok(()))
        .optional()?
        .is_some())
}

/// A patch's text field: absent (`None`), null (`Some(None)`) or given.
fn text(field: &Option<Option<String>>) -> Option<Option<&str>> {
    field.as_ref().map(|v| v.as_deref())
}

/// `settings_changed`, with all of them (inside the transaction, after the writes).
pub fn emit_changed(tx: &mut Tx<'_>, settings: &Settings) -> Result<(), Fail> {
    let value = serde_json::to_value(settings)
        .map_err(|e| Fail::Defect(format!("settings don't encode: {e}")))?;
    tx.emit("settings_changed", [("settings".to_owned(), value)]);
    Ok(())
}

/// `host.updateSettings` (`HostSettings.update`): each field given is set; null or blank text clears it. Everything is
/// checked before anything is written. Emits `settings_changed`.
pub fn update(
    db: &Db,
    patch: &HostSettingsPatch,
) -> Result<<UpdateSettings as Method>::Success, Fail> {
    // The scratch host must be a linked host.
    if let Some(Some(host)) = &patch.scratch_host
        && !host.trim().is_empty()
        && !db.read(|c| link_exists(c, host.trim()))?
    {
        return Err(invalid(
            "scratch_host",
            "scratch_host must be a linked host",
        ));
    }
    let public_url = match text(&patch.public_url) {
        Some(Some(u)) => Some(check_public_url(u)?),
        other => other.map(|_| None),
    };
    let socks_proxy = match text(&patch.socks_proxy) {
        Some(Some(p)) => Some(check_socks_proxy(p).map_err(|why| invalid("socks_proxy", why))?),
        other => other.map(|_| None),
    };
    let tools = match &patch.terminal_tools {
        Some(given) => Some(check_terminal_tools(given, || {
            uuid::Uuid::new_v4().to_string()[..8].to_owned()
        })?),
        None => None,
    };
    let tools_text = tools.map(|t| {
        (!t.is_empty()).then(|| serde_json::to_string(&t).expect("terminal tools encode"))
    });
    db.tx(|tx| {
        let owned = |v: Option<Option<&str>>| v.map(|v| v.map(str::to_owned));
        let strings: [(&str, Option<Option<String>>); 7] = [
            (key::DEFAULT_MODEL, owned(text(&patch.default_model))),
            (
                key::DEFAULT_EFFORT,
                owned(patch.default_effort.map(|v| v.map(|e| e.as_str()))),
            ),
            (
                key::DEFAULT_PERMISSION_MODE,
                owned(patch.default_permission_mode.map(|v| v.map(|e| e.as_str()))),
            ),
            (key::SCRATCH_HOST, owned(text(&patch.scratch_host))),
            (key::PUBLIC_URL, public_url.clone()),
            (key::SOCKS_PROXY, socks_proxy.clone()),
            (key::TERMINAL_TOOLS, tools_text.clone()),
        ];
        for (key, value) in strings {
            if let Some(value) = value {
                set(tx, key, value.as_deref())?;
            }
        }
        if let Some(on) = patch.release_prereleases {
            set(tx, key::RELEASE_PRERELEASES, on.then_some("true"))?;
        }
        if let Some(on) = patch.settings_sync {
            set(tx, key::SETTINGS_SYNC, (!on).then_some("false"))?;
        }
        if let Some(role) = patch.role {
            set(
                tx,
                key::ROLE,
                (role == HostRole::Access).then_some("access"),
            )?;
        }
        if let Some(on) = &patch.experiments {
            for id in EXPERIMENTS {
                let wanted = on.iter().any(|e| e.as_str() == *id);
                set(tx, &experiment_key(id), wanted.then_some("true"))?;
            }
        }
        let settings = host_settings(tx)?;
        emit_changed(tx, &settings)?;
        Ok(settings)
    })
}

#[cfg(test)]
mod tests;
