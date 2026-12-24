//! The assistant's Google server (Gmail, Calendar and Drive): whether it is set up and signed in on this host.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

use serde_json::json;

use super::google_text::*;
use super::{Owner, here};
use crate::agents::tools;
use crate::app::Inner;
use crate::contract::types::*;
use crate::error::{Error, Res};
use crate::platform::json;
use crate::platform::proc::on_path;
use crate::platform::text::{secs, some};

pub async fn token_request(http: &reqwest::Client, uri: &str, form: &[(&str, &str)]) -> Result<TokenAnswer, String> {
    let asked = http.post(uri).header("accept", "application/json").form(form).timeout(secs(30)).send().await;
    let answer = asked.map_err(|e| {
        let why = if e.is_timeout() { "it took too long to answer".into() } else { crate::error::request(&e) };
        format!("reaching {uri}: {why}")
    })?;
    let status = answer.status();
    let said: Option<TokenAnswer> = answer.text().await.ok().and_then(|text| json::from_str(&text).ok());
    match said {
        Some(said) if status.is_success() => Ok(said),
        said => Err(token_error(status.as_u16(), said.as_ref())),
    }
}

fn mode_of(path: &str) -> Option<u32> {
    std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).map(|m| m.permissions().mode())
}
fn file_state(path: String) -> GoogleFile {
    let private = std::fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o077 == 0);
    GoogleFile { exists: mode_of(&path).is_some(), private, path }
}
fn read_credentials(file: &str) -> Option<Credentials> {
    json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}
fn accounts(dir: &str) -> Vec<GoogleAccount> {
    let names = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    let found = names.filter_map(|name| {
        let (email, file) = (account_of(&name)?, format!("{dir}/{name}"));
        let mode = mode_of(&file)?;
        let credentials = read_credentials(&file);
        Some(account(email, file, mode & 0o077 == 0, credentials.as_ref()))
    });
    let mut all: Vec<GoogleAccount> = found.collect();
    all.sort_by(|a, b| a.email.cmp(&b.email));
    all
}

fn server_of(app: &Inner, profile: &str) -> Res<(Option<McpServer>, bool)> {
    let all = tools::global(app)?;
    let server = all.mcp_servers.into_iter().find(|s| s.name == SERVER);
    let on = server.as_ref().is_some_and(|s| all.profile_switches.get(profile).and_then(|p| p.get(&s.id)) == Some(&true));
    Ok((server, on))
}
fn read(app: &Inner, profile: &str) -> Res<GoogleStatus> {
    let home = &app.config.home;
    let (server, on) = server_of(app, profile)?;
    let config = server.as_ref().map(|s| json!(s.config)).unwrap_or_default();
    let env: BTreeMap<String, String> =
        config["env"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect();
    let path = |name: &str, or: String| env.get(name).and_then(|v| some(v)).map_or(or, |p| app.config.expand(&p));
    let client_secret = path(CLIENT_SECRET_ENV, default_client_secret(home));
    let credentials_dir = path(CREDENTIALS_ENV, default_credentials_dir(home));
    let server = server.map(|s| {
        let command = config["command"].as_str().unwrap_or_default().to_owned();
        let named = command.trim();
        let command_found = match named {
            "" => false,
            n if n.contains('/') => mode_of(&app.config.expand(n)).is_some_and(|m| m & 0o111 != 0),
            n => on_path(&app.config.path, n),
        };
        GoogleServer { id: s.id, enabled: s.enabled, on, command, command_found }
    });
    let host = app.identity.host_name.clone();
    let accounts = accounts(&credentials_dir);
    Ok(status_of(Facts { server, env, client_secret: file_state(client_secret), credentials_dir, accounts, host }))
}

/// Has Google take the refresh token that an account has.
async fn verify(app: &Inner, file: &str, client_secret: Option<&str>) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("reading {file}: {e}"))?;
    let kept: Credentials = json::from_str(&text).unwrap_or_default();
    let refresh = kept.refresh_token.ok_or("its credentials have no refresh token")?;
    let client = client_secret.and_then(|f| read_client(&std::fs::read_to_string(f).ok()?).ok());
    let id = kept.client_id.or_else(|| client.as_ref().map(|c| c.id.clone())).ok_or("no client id")?;
    let secret = kept.client_secret.or_else(|| client.map(|c| c.secret)).ok_or("no client secret")?;
    let uri = kept.token_uri.unwrap_or_else(|| TOKEN_URI.into());
    let form = [("refresh_token", &*refresh), ("client_id", &id), ("client_secret", &secret), ("grant_type", "refresh_token")];
    let asked = token_request(&app.http, &uri, &form).await;
    asked.map(drop).map_err(|e| format!("Google turned its refresh token away: sign in again: {e}"))
}

/// Whether it works; `check` asks Google too.
pub async fn status(app: &Inner, profile: &str, check: bool) -> Res<GoogleStatus> {
    here(app, &Owner::profile(profile))?;
    let mut st = read(app, profile)?;
    if !check || !st.connected {
        return Ok(st);
    }
    let file = st.accounts.iter().find(|a| Some(&a.email) == st.account.as_ref()).map(|a| a.file.clone());
    let secret = st.client_secret.exists.then_some(&*st.client_secret.path);
    let tried = match file {
        Some(file) => verify(app, &file, secret).await.map_err(Some),
        None => Err(None),
    };
    st.verified = Some(tried.is_ok());
    st.verify_error = tried.err().flatten();
    Ok(st)
}
/// Adds the server, when it isn't there, and switches it on for the profile.
pub fn setup(app: &Inner, profile: &str) -> Res<GoogleStatus> {
    here(app, &Owner::profile(profile))?;
    let server = match server_of(app, profile)?.0 {
        Some(server) => server,
        None => {
            let home = &app.config.home;
            let signed_in: Vec<GoogleAccount> = accounts(&default_credentials_dir(home)).into_iter().filter(|a| a.refresh_token).collect();
            let email = if let [only] = &signed_in[..] { Some(&*only.email) } else { None };
            let input = McpServerInput { name: Some(SERVER.into()), config: Some(server_config(home, email)), ..McpServerInput::default() };
            tools::add_server(app, None, &input)?
        }
    };
    let switch = AgentToolSwitch { scope: SwitchScope::Profile, scope_id: profile.into(), item_id: Some(server.id), source_id: None, enabled: Some(true) };
    tools::set_switch(app, &switch)?;
    read(app, profile)
}

/// What a routine's `{{google}}` says.
pub fn line(app: &Inner, profile: &str) -> String {
    read(app, profile).map_or_else(|_: Error| "not connected: its status couldn't be read".into(), |st| status_line(&st))
}
