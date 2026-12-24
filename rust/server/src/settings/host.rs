//! The host's settings (`host.settings`).

use rusqlite::Connection;
use serde_json::json;

use super::store;
use crate::app::Inner;
use crate::contract::types::{
    EXPERIMENTS, HostEffort, HostRole, HostSettings, HostSettingsPatch, HostSettingsPatchTerminalTool as ToolInput, ImageGenerator, PermissionMode,
    TerminalTool,
};
use crate::error::{Res, invalid};
use crate::platform::json;
use crate::platform::row::Rows;
use crate::platform::text::{some, uuid};

pub fn get(c: &Connection) -> Res<HostSettings> {
    let all = store::all(c)?;
    let text = |key: &str| all.get(key).map(String::as_str);
    let own = |key: &str| text(key).map(str::to_owned);
    Ok(HostSettings {
        default_model: own("default_model"),
        default_effort: text("default_effort").and_then(HostEffort::read),
        default_permission_mode: text("default_permission_mode").and_then(PermissionMode::read),
        image_generator: text("image_generator").and_then(ImageGenerator::read),
        scratch_host: own("scratch_host"),
        terminal_tools: text("terminal_tools").and_then(|t| json::from_str(t).ok()).unwrap_or_default(),
        public_url: own("public_url"),
        release_prereleases: text("release_prereleases") == Some("true"),
        socks_proxy: own("socks_proxy"),
        settings_sync: text("settings_sync") != Some("false"),
        experiments: Some(EXPERIMENTS.iter().filter(|id| text(&format!("experiment_{id}")) == Some("true")).map(|id| (*id).to_owned()).collect()),
        role: Some(text("host_role").and_then(HostRole::read).unwrap_or(HostRole::Projects)),
    })
}

pub fn has_experiment(c: &Connection, id: &str) -> Res<bool> {
    Ok(store::get(c, &format!("experiment_{id}"))?.as_deref() == Some("true"))
}

pub fn terminal_tools(given: &[ToolInput]) -> Res<Vec<TerminalTool>> {
    let valid = |id: &str| (1..=32).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    let mut out: Vec<TerminalTool> = Vec::new();
    for tool in given {
        let (Some(name), Some(command)) = (some(&tool.name), some(&tool.command)) else {
            return Err(invalid("terminal_tools", "each terminal tool needs a name and a command"));
        };
        let id = tool.id.as_deref().map(str::trim).filter(|id| valid(id) && !out.iter().any(|t| t.id == *id));
        out.push(TerminalTool { id: id.map_or_else(|| uuid()[..8].to_owned(), str::to_owned), name, command });
    }
    Ok(out)
}

pub fn public_url(given: &str) -> Res<Option<String>> {
    let url = given.trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(None);
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(char::is_whitespace) || url.len() > 500 {
        return Err(invalid("public_url", "public_url must be an http(s) URL, like https://board.example.com"));
    }
    Ok(Some(url.to_owned()))
}

pub fn socks_proxy(given: &str) -> Res<Option<String>> {
    let text = given.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let no = |why: &str| Err(invalid("socks_proxy", why));
    let Some(url) =
        reqwest::Url::parse(text).ok().filter(|u| ["socks5", "socks5h", "socks"].contains(&u.scheme()) && u.host_str().is_some_and(|h| !h.is_empty()))
    else {
        return no("give a SOCKS5 proxy's address, like socks5://127.0.0.1:1080");
    };
    if !url.username().is_empty() || url.password().is_some() {
        return no("no user or password: the browser can't sign in to a SOCKS proxy");
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return no("a host and port only, like socks5://127.0.0.1:1080");
    }
    Ok(Some(format!("socks5://{}:{}", url.host_str().unwrap_or_default(), url.port().unwrap_or(1080))))
}

pub fn update(app: &Inner, patch: &HostSettingsPatch) -> Res<HostSettings> {
    let url = patch.public_url.clone().map(|u| u.map_or(Ok(None), |u| public_url(&u))).transpose()?;
    let proxy = patch.socks_proxy.clone().map(|u| u.map_or(Ok(None), |u| socks_proxy(&u))).transpose()?;
    let tools = patch.terminal_tools.as_deref().map(terminal_tools).transpose()?;
    app.tx(|t| {
        if let Some(Some(host)) = &patch.scratch_host
            && let Some(host) = some(host)
            && t.count("SELECT COUNT(*) FROM links WHERE id = ?", [&host])? == 0
        {
            return Err(invalid("scratch_host", "scratch_host must be a linked host"));
        }
        let word = |s: &Option<&'static str>| s.map(str::to_owned);
        let given = [
            ("default_model", patch.default_model.clone()),
            ("default_effort", patch.default_effort.map(|e| word(&e.map(|e| e.as_str())))),
            ("default_permission_mode", patch.default_permission_mode.map(|e| word(&e.map(|e| e.as_str())))),
            ("image_generator", patch.image_generator.map(|e| word(&e.map(|e| e.as_str())))),
            ("scratch_host", patch.scratch_host.clone()),
            ("public_url", url),
            ("socks_proxy", proxy),
            ("terminal_tools", tools.map(|t| if t.is_empty() { None } else { crate::platform::row::json(&t) })),
            ("release_prereleases", patch.release_prereleases.map(|on| on.then(|| "true".to_owned()))),
            ("settings_sync", patch.settings_sync.map(|on| (!on).then(|| "false".to_owned()))),
            ("host_role", patch.role.map(|r| (r == HostRole::Access).then(|| "access".to_owned()))),
        ];
        for (key, value) in given {
            if let Some(value) = value {
                store::set(t, key, value.as_deref())?;
            }
        }
        if let Some(on) = &patch.experiments {
            for id in EXPERIMENTS {
                store::set(t, &format!("experiment_{id}"), on.iter().any(|x| x.as_str() == *id).then_some("true"))?;
            }
        }
        let settings = get(t)?;
        t.emit(json!({"type": "settings_changed", "settings": settings}));
        Ok(settings)
    })
}
