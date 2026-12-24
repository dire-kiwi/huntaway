//! Typing a saved sign-in into a page of a Space's browser: only on the site it is for, and without its password showing
//! up in anything that is told to an agent.

use std::time::Duration;

use reqwest::Url;
use serde_json::{Map, Value, json};

use crate::app::Inner;
use crate::contract::types::SignedIn;
use crate::desktop::cua;
use crate::error::{Error, Res, invalid, unavailable};
use crate::platform::text::uri_component;

fn is_web(u: &Url) -> bool {
    u.scheme() == "http" || u.scheme() == "https"
}
/// The site an address is of.
pub fn origin_of(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok().filter(is_web)?;
    Some(url.origin().ascii_serialization())
}
pub fn masked(username: &str) -> String {
    let (name, at) = username.rfind('@').filter(|at| *at > 0).map_or((username, ""), |at| username.split_at(at));
    format!("{}***{at}", name.chars().next().map(String::from).unwrap_or_default())
}
/// How a form sends it.
fn in_a_form(secret: &str) -> String {
    let url = Url::parse_with_params("x:/", [("p", secret)]);
    url.ok().and_then(|u| Some(u.query()?.get(2..)?.to_owned())).unwrap_or_default()
}
/// Text without the password, however it is written there.
fn scrubbed(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    let (uri, form) = (uri_component(secret), in_a_form(secret));
    let all = [secret.to_owned(), uri.replace("%20", "+"), uri, form.replace('+', "%20"), form];
    all.iter().filter(|f| !f.is_empty()).fold(text.to_owned(), |t, f| t.replace(f, "***"))
}
/// Whether an address has the password in it, as when a site sends its form by GET.
fn carries(url: &str, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    let has = |part: Option<&str>| {
        let read = Url::parse("x:/").map(|mut u| {
            u.set_query(part);
            u.query_pairs().any(|(_, v)| v.contains(secret))
        });
        read.unwrap_or(false)
    };
    scrubbed(url, secret) != url || Url::parse(url).is_ok_and(|u| has(u.query()) || has(u.fragment()))
}
fn without_query(u: &Url) -> String {
    format!("{}{}", u.origin().ascii_serialization(), u.path())
}
fn shown(url: &str, secret: &str) -> String {
    let plain = Url::parse(url).ok().filter(is_web).map(|u| without_query(&u));
    scrubbed(plain.as_deref().unwrap_or(url), secret)
}

#[derive(Debug, PartialEq)]
struct Fields {
    /// With what kind of field it is.
    username: Option<(String, String)>,
    password: String,
    submit: Option<String>,
}
/// The fields of a sign-in form among what a page has, in its order.
fn login_fields(refs: &[Value]) -> Option<Fields> {
    struct Part<'a> {
        at: &'a str,
        node: String,
        kind: Option<&'a str>,
    }
    fn read(r: &Value) -> Option<Part<'_>> {
        let kind = r["label"].as_str().unwrap_or_default().split_whitespace().find_map(|kv| kv.strip_prefix("type="));
        Some(Part { at: r["ref"].as_str()?, node: r["node"].as_str()?.to_lowercase(), kind })
    }
    let parts: Vec<Part<'_>> = refs.iter().filter_map(read).collect();
    let is = |p: &Part<'_>, node: &str| p.node == node;
    let at = parts.iter().position(|p| is(p, "input") && p.kind == Some("password"))?;
    let (before, after) = (&parts[..at], &parts[at + 1..]);
    let names = ["text", "email", "tel", "username"];
    let username = before.iter().rev().find(|p| is(p, "input") && names.contains(&p.kind.unwrap_or("text")));
    let submits = after.iter().find(|p| (is(p, "button") || is(p, "input")) && p.kind == Some("submit"));
    let submit = submits.or_else(|| after.iter().find(|p| is(p, "button") && p.kind != Some("button")));
    Some(Fields {
        username: username.map(|p| (p.at.to_owned(), p.kind.unwrap_or("text").to_owned())),
        password: parts[at].at.to_owned(),
        submit: submit.map(|p| p.at.to_owned()),
    })
}

/// The tab to sign in on, with the Cua Driver session it is known in; a new browser's when there is none.
#[derive(Clone, Debug, Default)]
pub struct Tab {
    pub session: Option<String>,
    pub target: Option<String>,
    pub tab: Option<String>,
}
/// What is typed where.
pub struct Fill<'a> {
    pub url: &'a str,
    pub origin: &'a str,
    pub username: &'a str,
    pub password: &'a str,
}
/// A Space's Cua Driver, in the session with it that is `key`'s.
pub struct Browser<'a> {
    pub app: &'a Inner,
    pub space: &'a str,
    pub key: &'a str,
}

const POLL: Duration = Duration::from_millis(250);

impl Browser<'_> {
    async fn ask(&self, secret: &str, tool: &str, args: Value) -> Res<Value> {
        let broken = |why: String| unavailable("space", scrubbed(&why, secret));
        let said = super::driver(self.app, self.space, self.key, "tools/call", &json!({"name": tool, "arguments": args})).await;
        let mut r = match said {
            Ok(said) => said.map_err(broken)?,
            Err(Error::Unavailable { reason, .. }) => return Err(broken(reason)),
            Err(e) => return Err(e),
        };
        let done = r["structuredContent"].take();
        if r["isError"] == true || done["status"] == "refused" || done["effect"] == "refused" {
            let why = crate::platform::text::some(&cua::texts(&r)).unwrap_or_else(|| "no reason given".into());
            return Err(broken(format!("Cua Driver's {tool} refused: {why}")));
        }
        Ok(done)
    }

    /// Signs in. A tab that is given must be on the sign-in page already.
    pub async fn sign_in(&self, fill: &Fill<'_>, at: Tab, fresh: String) -> Res<SignedIn> {
        let broken = |why: &str| unavailable("space", why);
        let session = at.session.unwrap_or(fresh);
        let with = |more: Value| -> Value {
            let mut args = Map::from_iter([("session".to_owned(), Value::from(session.clone()))]);
            args.extend(more.as_object().cloned().unwrap_or_default());
            args.into()
        };
        let ask = |tool: &'static str, args: Value| self.ask(fill.password, tool, args);

        let (target, tab) = match (at.target, at.tab) {
            (Some(target), Some(tab)) => (target, tab),
            (None, None) => {
                let made = ask("browser_prepare", with(json!({"allow_launch": true, "profile": {"mode": "isolated_new"}}))).await?;
                let pid = made["prepared_pid"].as_i64().ok_or_else(|| broken("Cua Driver's browser_prepare gave no browser"))?;
                let mut window = None;
                for n in 0..40 {
                    if n > 0 {
                        tokio::time::sleep(POLL).await;
                    }
                    let all = ask("list_windows", with(json!({}))).await?;
                    window = all["windows"].as_array().into_iter().flatten().filter(|w| w["pid"] == pid).find_map(|w| w["window_id"].as_i64());
                    if window.is_some() {
                        break;
                    }
                }
                let window = window.ok_or_else(|| broken("The browser Cua Driver opened never showed a window."))?;
                let bound = ask("get_browser_state", with(json!({"pid": pid, "window_id": window}))).await?;
                let tabs = bound["tabs"].as_array().map(Vec::as_slice).unwrap_or_default();
                let tab = tabs.iter().find(|t| t["active"] == true).or(tabs.first()).and_then(|t| t["tab_id"].as_str());
                let found = bound["target_id"].as_str().zip(tab).filter(|(a, b)| !a.is_empty() && !b.is_empty());
                let (target, tab) = found.ok_or_else(|| broken("Cua Driver found no tab in the browser it opened."))?;
                ask("browser_navigate", with(json!({"target_id": target, "tab_id": tab, "url": fill.url}))).await?;
                (target.to_owned(), tab.to_owned())
            }
            _ => return Err(invalid("tab_id", "Name both the tab's target_id and tab_id, or neither.")),
        };
        let here = |more: Value| -> Value {
            let mut args = with(json!({"target_id": target, "tab_id": tab}));
            for (k, v) in more.as_object().into_iter().flatten() {
                args[k] = v.clone();
            }
            args
        };
        let refs = |snap: &Value| login_fields(snap["refs"].as_array().map(Vec::as_slice).unwrap_or_default());

        let (mut page, mut fields) = (None, None);
        for n in 0..20 {
            if n > 0 {
                tokio::time::sleep(POLL).await;
            }
            let snap = ask("get_browser_state", here(json!({}))).await?;
            page = origin_of(snap["url"].as_str().unwrap_or_default());
            fields = refs(&snap).filter(|_| page.as_deref() == Some(fill.origin));
            if fields.is_some() {
                break;
            }
        }
        if page.as_deref() != Some(fill.origin) {
            let page = page.as_deref().unwrap_or("no web page");
            return Err(invalid("page", format!("The tab is on {page}, not {}: a sign-in is typed only on its own site.", fill.origin)));
        }
        let Some(fields) = fields else {
            return Err(invalid("page", format!("There's no password field on the page: open {}'s sign-in page first.", fill.origin)));
        };

        if let Some((at, kind)) = &fields.username
            && !fill.username.is_empty()
        {
            ask("browser_type", here(json!({"ref": at, "text": fill.username, "replace": kind != "email"}))).await?;
        }
        ask("browser_type", here(json!({"ref": fields.password, "text": fill.password, "replace": true}))).await?;
        if let Some(submit) = &fields.submit {
            ask("browser_click", here(json!({"ref": submit, "delivery_mode": "foreground"}))).await?;
        }

        let mut after = String::new();
        for n in 0..8 {
            if n > 0 {
                tokio::time::sleep(POLL).await;
            }
            let Ok(snap) = ask("get_browser_state", here(json!({}))).await else { continue };
            if let Some(url) = snap["url"].as_str() {
                url.clone_into(&mut after);
            }
            if fields.submit.is_none() || refs(&snap).is_none() {
                break;
            }
        }
        let leaked = carries(&after, fill.password);
        if leaked && let Ok(u) = Url::parse(&after) {
            let _ = ask("browser_navigate", here(json!({"url": without_query(&u)}))).await;
        }
        Ok(SignedIn {
            origin: fill.origin.to_owned(),
            username_hint: masked(fill.username),
            submitted: fields.submit.is_some(),
            page_url: shown(&after, fill.password),
            password_in_address: leaked,
            session: session.clone(),
            target_id: target.clone(),
            tab_id: tab.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cret Pa55&!'(~)";

    #[test]
    fn a_site_and_who_signs_in() {
        let of = ["HTTPS://Login.Example.test:443/a?b", "http://site.test:8000/x", "file:///etc/passwd", "not a url"].map(origin_of);
        assert_eq!(of, [Some("https://login.example.test".into()), Some("http://site.test:8000".into()), None, None]);
        assert_eq!((masked("ada@example.test"), masked("ada")), ("a***@example.test".into(), "a***".into()));
    }

    #[test]
    fn a_password_never_shows() {
        let form = in_a_form(SECRET);
        let text = format!("a {SECRET} b {} c {form}", uri_component(SECRET));
        assert_eq!(scrubbed(&text, SECRET), "a *** b *** c ***");
        assert_eq!(scrubbed("pw=Passw0rd%21", "Passw0rd!"), "pw=***");
        assert!(carries("https://x.test/done?user=a&pw=its%28me%29%7E", "its(me)~") && carries("https://x.test/done#pw=Hunter2%21", "Hunter2!"));
        assert!(!carries("https://x.test/done?user=a", "Hunter2!"));
        assert_eq!(shown(&format!("https://x.test/done?pw={form}#t"), SECRET), "https://x.test/done");
    }

    #[test]
    fn a_forms_fields() {
        let part = |at: &str, node: &str, label: Value| json!({"ref": at, "node": node, "label": label});
        let all = [
            part("0", "label", Value::Null),
            part("1", "input", "name=email id=email type=email".into()),
            part("3", "input", "name=pw type=password".into()),
            part("4", "button", "type=button".into()),
            part("5", "button", "type=submit".into()),
        ];
        let found = Fields { username: Some(("1".into(), "email".into())), password: "3".into(), submit: Some("5".into()) };
        assert_eq!(login_fields(&all), Some(found));
        assert_eq!(login_fields(&all[..2]), None);
        let plain = login_fields(&[part("a", "input", Value::Null), part("b", "input", "type=password".into()), part("c", "button", Value::Null)]).unwrap();
        assert_eq!((plain.username.unwrap().1.as_str(), plain.submit.as_deref()), ("text", Some("c")));
    }
}
