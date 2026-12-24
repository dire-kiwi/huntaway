//! Linux desktops in Docker on a host, for agents and people (apps/web/src/components/settings/HostSpaces.tsx). What a
//! Space shows opens in the browser: its viewer is a page, which Rune doesn't draw.

use std::time::Duration;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::model::Host;
use rune::tok::TextStyle;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Dialog, act, boxed, browse, busy, change, faint, open, part, refused, shut};
use crate::confirm::{self, Confirm};
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

const READ: &str = "spaces.status";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Docker {
    available: bool,
    reason: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Space {
    id: String,
    name: String,
    /// `preparing`, `running`, `stopped` or `failed`.
    state: String,
    detail: Option<String>,
    claude_config_id: Option<String>,
    codex_config_id: Option<String>,
    created_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    docker: Docker,
    agent_tools: bool,
    base_image: String,
    spaces: Vec<Space>,
}

#[derive(Default)]
pub struct Ui {
    name: TextEdit,
    claude: String,
    codex: String,
    direct: bool,
    bring: Bring,
}

/// Which sites' sign-ins go into a Space, and from where.
#[derive(Default)]
struct Bring {
    browser: String,
    profile: String,
    /// The picked sites; the ones that are signed in to until some are picked.
    sites: Option<Vec<String>>,
    /// `never`, `hour` or `day`.
    wipe: Option<String>,
}

fn logins(s: &State, host: &str, agent: &str) -> Vec<(String, String)> {
    s.board.configs.iter().filter(|c| c.host_id == host && c.agent == agent).map(|c| (c.id.clone(), c.name.clone())).collect()
}

fn begin(s: &mut State, host: &str, tx: &mut Tx) {
    let first = |agent: &str| logins(s, host, agent).into_iter().next().map_or_else(String::new, |(id, _)| id);
    let ui = Ui { claude: first("claude"), codex: first("codex"), ..Ui::default() };
    s.settings.spaces = ui;
    s.settings.acts.remove(NEW);
    open(s, Dialog::NewSpace(host.to_owned()));
    tx.focus_when_shown("space/name", true);
}

/// Shows a Space's desktop in the browser: through the board's server, or `straight` from its container.
fn look_at(s: &mut State, host: &str, id: &str, straight: bool) {
    let of = host.to_owned();
    act(s, format!("space/{id}"), host, "spaces.view", json!({ "id": id }), move |s, answer, tx| {
        let Some(view) = answer else { return };
        let Some(origin) = origin(s, &of) else { return s.say("That host has no address the browser can open.".into()) };
        let part = |what: &str| view[what].as_str().unwrap_or_default().to_owned();
        let url = match view["direct_port"].as_u64().filter(|_| straight) {
            Some(port) => format!("http://{}:{port}/viewer/{}", hostname(&origin), part("fragment")),
            None => format!("{origin}{}{}", part("relay_path"), part("fragment")),
        };
        browse(s, &url, tx);
    });
}

/// Where a host's own pages are, without a path.
fn origin(s: &State, host: &str) -> Option<String> {
    let own = s.board.local_host_id.as_deref() == Some(host);
    let url = if own { s.link.url.clone() } else { s.host(host)?.url.clone()? };
    let (scheme, rest) = url.split_once("://")?;
    Some(format!("{scheme}://{}", rest.split('/').next()?))
}

fn hostname(origin: &str) -> &str {
    let at = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    // An address of IPv6 has colons of its own.
    if let Some(end) = at.find(']') { &at[..=end] } else { at.split(':').next().unwrap_or(at) }
}

fn line(s: &State, host: &str, it: &Space) -> El {
    let key = format!("space/{}", it.id);
    let off = busy(s, &key);
    let look = |glyph| Look { icon: Some(glyph), busy: false, disabled: off };
    let press = |what: &str, title: &str, glyph, method: &'static str| {
        let (key, host, id) = (key.clone(), host.to_owned(), it.id.clone());
        ui::button(format!("{key}/{what}"), title, Kind::Ghost, look(glyph))
            .on_press(move |s: &mut State| change(s, key.clone(), &host, method, json!({ "id": id }), &[READ]))
    };
    let mut right = Vec::new();
    if it.state == "running" {
        let (of, id) = (host.to_owned(), it.id.clone());
        right
            .push(ui::button(format!("{key}/open"), "Open", Kind::Secondary, look(&icons::MONITOR)).on_press(move |s: &mut State| look_at(s, &of, &id, false)));
        if it.claude_config_id.is_some() || it.codex_config_id.is_some() {
            right.push(
                press("sync", "Sign-ins", &icons::REFRESH_CW, "spaces.syncAgents")
                    .help("Copy the configs' sign-ins in again (they go in without refresh tokens, so they expire)"),
            );
        }
        let (of, id) = (host.to_owned(), it.id.clone());
        right.push(
            ui::button(format!("{key}/bring"), "Bring sign-ins", Kind::Ghost, look(&icons::IMPORT))
                .help("Bring your own sign-ins from a browser on this host into the Space")
                .on_press(move |s: &mut State| {
                    s.settings.spaces.bring = Bring::default();
                    s.settings.acts.remove(BRING);
                    open(s, Dialog::Bring { host: of.clone(), space: id.clone() });
                }),
        );
        let to = Dialog::SignInTo { host: host.to_owned(), space: it.id.clone() };
        right.push(
            ui::button(format!("{key}/sign-in"), "Sign in", Kind::Ghost, look(&icons::KEY_ROUND))
                .help("Sign in to a site in the Space with a username and password the board keeps")
                .on_press(move |s: &mut State| {
                    s.settings.signins.begin_space();
                    open(s, to.clone());
                }),
        );
        right.push(press("stop", "Stop", &icons::SQUARE, "spaces.stop"));
    } else if it.state != "preparing" {
        right.push(press("start", "Start", &icons::PLAY, "spaces.start"));
    }
    let (of, id, name) = (host.to_owned(), it.id.clone(), it.name.clone());
    right.push(ui::icon_button(format!("{key}/delete"), &format!("Delete {}", it.name), &icons::TRASH_2, 28.0).disabled(off).on_press(move |s: &mut State| {
        let asked = Confirm {
            title: format!("Delete {name}"),
            body: format!("Delete the Space “{name}” and everything in it? This can't be undone."),
            does: "Delete",
            host: of.clone(),
            method: "spaces.delete",
            payload: json!({ "id": id }),
            then: Box::new(|s, _| s.reread(&[READ])),
        };
        confirm::ask(s, asked);
    }));
    let ink = match it.state.as_str() {
        "running" => theme::green(),
        "failed" => theme::red(),
        "preparing" => theme::amber(),
        _ => theme::line_strong(),
    };
    let preparing = it.state == "preparing";
    let made = if preparing || it.created_at.is_empty() { String::new() } else { format!(" · made {}", time_ago(&it.created_at, s.now)) };
    let about = row()
        .w_full()
        .items_center()
        .gap(5.0)
        .children((preparing || off).then(|| ui::spinner(11.0, theme::faint())))
        .child(faint(format!("{}{made}", it.detail.as_ref().unwrap_or(&it.state))).w(0.0).grow(1.0));
    let name = row().items_center().gap(8.0).child(ui::dot(7.0, ink)).child(text(it.name.clone()).font(type_::NAV).color(theme::fg()));
    let top = row().w_full().items_center().child(name).child(spacer().key("space")).children(right).gap(4.0);
    col().key(key.clone()).w_full().px(16.0).py(10.0).gap(4.0).child(top).child(about).children(refused(s, &key))
}

pub fn name_of(s: &State, host: &str, id: &str) -> Option<String> {
    let st = s.read_as::<Status>(host, READ, Value::Null, Some(Duration::from_secs(15)));
    st.is()?.spaces.iter().find(|it| it.id == id).map(|it| it.name.clone())
}

pub fn section(s: &State, h: &Host) -> Option<El> {
    let host = &h.id;
    let read = |seconds| s.read_as::<Status>(host, READ, Value::Null, Some(Duration::from_secs(seconds)));
    let st = read(15).is()?.clone();
    if st.spaces.iter().any(|it| it.state == "preparing") {
        read(2);
    }
    let of = host.clone();
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let new =
        st.docker.available.then(|| ui::button("space/new", "New Space", Kind::Secondary, look).on_press(move |s: &mut State, tx: &mut Tx| begin(s, &of, tx)));
    let mut body = Vec::new();
    if !st.docker.available {
        let why = st.docker.reason.as_ref().map_or_else(|| ".".to_owned(), |why| format!(": {why}"));
        body.push(faint(format!("Docker isn't available on this host{why}")));
    } else if st.spaces.is_empty() {
        body.push(faint(format!("No Spaces yet. The first one pulls {} (about 1.4 GB) and builds on it.", st.base_image)));
    } else {
        body.push(boxed("spaces", st.spaces.iter().map(|it| line(s, host, it)).collect()));
    }
    if st.docker.available {
        let (of, on) = (host.clone(), !st.agent_tools);
        let label = "Let agents on this host make and use Spaces (from their next run)";
        let switch = form::switch("space/agents", label, st.agent_tools, true).disabled(busy(s, "space/agents"));
        body.push(row().key("agents").child(switch.on_press(move |s: &mut State| {
            change(s, "space/agents", &of, "spaces.setAgentTools", json!({ "enabled": on }), &[READ]);
        })));
    }
    body.extend(refused(s, "space/agents"));
    let about = "Linux desktops in Docker with Cua Driver, Claude Code and Codex, that you watch in the browser and use from the board.";
    Some(part("Spaces", about, new.into_iter().collect(), body))
}

const NEW: &str = "space/make";

fn make(s: &mut State, host: &str) {
    let ui = &s.settings.spaces;
    let name = ui.name.text.trim();
    if name.is_empty() {
        return;
    }
    let login = |id: &String| if id.is_empty() { Value::Null } else { id.as_str().into() };
    let payload = json!({ "name": name, "claude_config_id": login(&ui.claude), "codex_config_id": login(&ui.codex), "direct": ui.direct });
    let of = Dialog::NewSpace(host.to_owned());
    act(s, NEW, host, "spaces.create", payload, move |s, answer, _| {
        if answer.is_some() {
            shut(s, &of);
            s.reread(&[READ]);
        }
    });
}

pub fn new_view(s: &State, host: &str) -> El {
    let ui = &s.settings.spaces;
    let as_whom = |key: &str, label: &str, agent: &str, now: &str, set: fn(&mut Ui, &str)| {
        let none = (String::new(), "Not signed in".to_owned());
        let lines = std::iter::once(none).chain(logins(s, host, agent)).collect();
        form::field(label, None, form::select(key, label, lines, now, move |s, to| set(&mut s.settings.spaces, to)))
    };
    let to = host.to_owned();
    let name = form::input("space/name", "Name", "Browser tests", &ui.name)
        .on_edit(|s: &mut State| &mut s.settings.spaces.name)
        .on_submit(move |s: &mut State, _: &mut Tx| make(s, &to));
    let direct = form::switch("space/direct", "Direct link: reachable on this host's network, not only through the board", ui.direct, true)
        .on_press(|s: &mut State| s.settings.spaces.direct = !s.settings.spaces.direct);
    let mut body = vec![
        form::field("Name", None, name),
        as_whom("space/claude", "Claude Code signed in as", "claude", &ui.claude, |ui, to| ui.claude = to.to_owned()),
        as_whom("space/codex", "Codex signed in as", "codex", &ui.codex, |ui, to| ui.codex = to.to_owned()),
        row().key("direct").child(direct),
    ];
    body.extend(refused(s, NEW));
    let to = host.to_owned();
    let look = Look { icon: None, busy: busy(s, NEW), disabled: ui.name.text.trim().is_empty() };
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("space/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("space/go", "Create", Kind::Primary, look).on_press(move |s: &mut State| make(s, &to)));
    ui::dialog("new-space", "New Space", 440.0, body, foot, State::close_over)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Labelled {
    id: String,
    label: String,
}

/// `BrowserSource` in packages/contracts/src/teleport.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Source {
    key: String,
    label: String,
    profiles: Vec<Labelled>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Site {
    site: String,
    cookie_count: u32,
    storage_count: u32,
    signed_in: bool,
    identity_provider: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Sites {
    sites: Vec<Site>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Brought {
    import_id: String,
    label: String,
    site_count: u32,
    expires_at: Option<String>,
    created_at: String,
}

const BRING: &str = "space/bringing";

fn many(n: u32, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn picked(bring: &Bring, sites: &[Site]) -> Vec<String> {
    bring.sites.clone().unwrap_or_else(|| sites.iter().filter(|s| s.signed_in).map(|s| s.site.clone()).collect())
}

/// The sites of a browser's profile, to pick from; and what brings the picked ones.
fn sites_view(s: &State, host: &str, space: &str, browser: &str, profile: &str) -> (Vec<El>, Option<El>) {
    let got = s.read_as::<Sites>(host, "teleport.sites", json!({ "browser": browser, "profile": profile }), None);
    let all = match &got {
        Got::Asking => return (vec![faint("Reading sites…")], None),
        Got::Refused(why) => return (vec![ui::error_text(why)], None),
        Got::Is(all) if all.sites.is_empty() => return (vec![faint("This profile has no cookies to bring.")], None),
        Got::Is(all) => all.clone(),
    };
    let bring = &s.settings.spaces.bring;
    let chosen = picked(bring, &all.sites);
    let one = |it: &Site| {
        let on = chosen.contains(&it.site);
        let (site, had) = (it.site.clone(), chosen.clone());
        let stored = if it.storage_count > 0 { format!(" · {} storage", it.storage_count) } else { String::new() };
        let provider = it.identity_provider.then(|| {
            let tag = ui::tag("identity", theme::amber(), theme::amber().alpha(0.12));
            tag.help("An identity provider: bringing it can hand over the account it signs you into.")
        });
        ui::tap(format!("site/{}", it.site), it.site.clone())
            .role("checkbox")
            .a11y_selected(on)
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(8.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(ui::check_mark(on))
            .child(text(it.site.clone()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .children(provider)
            .child(text(format!("{}{stored}", many(it.cookie_count, "cookie"))).font(type_::FAINT).color(theme::faint()))
            .on_press(move |s: &mut State| {
                let next = if on { had.iter().filter(|h| **h != site).cloned().collect() } else { had.iter().cloned().chain([site.clone()]).collect() };
                s.settings.spaces.bring.sites = Some(next);
            })
    };
    let list = ui::scroller("space/sites").max_h(260.0).children(all.sites.iter().map(one));
    let wipe = form::lines(&[("never", "Don't wipe"), ("hour", "Wipe after 1 hour"), ("day", "Wipe after 1 day")]);
    let after = bring.wipe.as_deref().unwrap_or("never");
    let wipe = form::select("space/wipe", "When to wipe them", wipe, after, |s, to| s.settings.spaces.bring.wipe = Some(to.to_owned()));
    let n = chosen.len() as u32;
    let title = if n > 0 { format!("Bring {}", many(n, "site")) } else { "Bring".into() };
    let look = Look { icon: None, busy: busy(s, BRING), disabled: n == 0 };
    let payload = json!({ "id": space, "browser": browser, "profile": profile, "sites": chosen, "wipe_after": after });
    let (host, of) = (host.to_owned(), Dialog::Bring { host: host.to_owned(), space: space.to_owned() });
    let go = ui::button("space/bring/go", &title, Kind::Primary, look).on_press(move |s: &mut State| {
        let of = of.clone();
        act(s, BRING, &host, "teleport.bring", payload.clone(), move |s, answer, _| {
            if answer.is_some() {
                shut(s, &of);
                s.reread(&["teleport.imports"]);
            }
        });
    });
    (vec![list], Some(row().key("bring").items_center().gap(8.0).child(wipe.w(170.0)).child(go)))
}

pub fn bring_view(s: &State, host: &str, space: &str) -> El {
    let name = s.read_as::<Status>(host, READ, Value::Null, None).is().and_then(|st| st.spaces.iter().find(|it| it.id == space).map(|it| it.name.clone()));
    let title = format!("Bring sign-ins into {}", name.as_deref().unwrap_or("the Space"));
    let mut body = vec![ui::prose(
        "Copy cookies and local storage for the sites you pick from a browser on this host into the Space, so its browser starts out signed in. Saved passwords aren't moved. Anything that controls the Space can use these sessions.",
    )];
    let mut go = None;
    match s.read_as::<Vec<Source>>(host, "teleport.sources", Value::Null, None) {
        Got::Asking => body.push(faint("Looking for browsers…")),
        Got::Refused(why) => body.push(ui::error_text(&why)),
        Got::Is(all) => match all.iter().find(|it| it.key == s.settings.spaces.bring.browser).or(all.first()) {
            None => body.push(faint("No Chrome, Chromium or Firefox profile found on this host.")),
            Some(source) => {
                let bring = &s.settings.spaces.bring;
                let profile = source.profiles.iter().find(|p| p.id == bring.profile).or(source.profiles.first());
                let browsers = all.iter().map(|it| (it.key.clone(), it.label.clone())).collect();
                let profiles = source.profiles.iter().map(|p| (p.id.clone(), p.label.clone())).collect();
                let browser = form::select("space/browser", "Browser", browsers, &source.key, |s, to| {
                    let bring = &mut s.settings.spaces.bring;
                    (bring.browser, bring.profile, bring.sites) = (to.to_owned(), String::new(), None);
                });
                let whose = form::select("space/profile", "Profile", profiles, profile.map_or("", |p| &p.id), |s, to| {
                    let bring = &mut s.settings.spaces.bring;
                    (bring.profile, bring.sites) = (to.to_owned(), None);
                });
                let half = |el: El| el.w(0.0).grow(1.0);
                body.push(
                    row().key("from").w_full().gap(10.0).child(half(form::field("Browser", None, browser))).child(half(form::field("Profile", None, whose))),
                );
                if let Some(p) = profile {
                    let (sites, does) = sites_view(s, host, space, &source.key, &p.id);
                    body.push(col().key("sites").w_full().children(sites));
                    go = does;
                }
            }
        },
    }
    body.extend(refused(s, BRING));
    if let Got::Is(had) = s.read_as::<Vec<Brought>>(host, "teleport.imports", json!({ "id": space }), None)
        && !had.is_empty()
    {
        let one = |it: &Brought| {
            let key = format!("import/{}", it.import_id);
            let ends = it.expires_at.as_ref().map_or_else(String::new, |at| format!(" · wiped {}", s.zone.date_time(at)));
            let said = format!("{} · {}{ends}", many(it.site_count, "site"), time_ago(&it.created_at, s.now));
            let (host, id, at) = (host.to_owned(), it.import_id.clone(), key.clone());
            let gone = ui::icon_button(format!("{key}/remove"), "Remove these sign-ins from the Space", &icons::TRASH_2, 28.0)
                .disabled(busy(s, &key))
                .on_press(move |s: &mut State| change(s, at.clone(), &host, "teleport.remove", json!({ "import_id": id }), &["teleport.imports"]));
            let more = col().gap(2.0).child(faint(said)).children(refused(s, &key));
            super::entry_line(key.clone(), text(it.label.clone()).font(type_::NAV).color(theme::fg()), Some(more), vec![gone]).py(6.0)
        };
        body.push(text("Brought in").key("had").font(TextStyle::new(12.5, 500.0)).color(theme::fg()));
        body.push(boxed("imports", had.iter().map(one).collect()));
    }
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(ui::button("space/bring/close", "Close", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(spacer().key("space"))
        .children(go);
    ui::dialog("bring", &title, 520.0, body, foot, State::close_over)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_space_is_reached_by_its_hosts_name() {
        for (origin, name) in [("http://127.0.0.1:7879", "127.0.0.1"), ("https://box", "box"), ("http://[fd7a::1]:80", "[fd7a::1]")] {
            assert_eq!(hostname(origin), name);
        }
    }

    #[test]
    fn the_sites_one_is_signed_in_to_are_picked_at_first() {
        let site = |name: &str, signed_in| Site { site: name.into(), signed_in, ..Site::default() };
        let all = [site("a.org", true), site("b.org", false)];
        assert_eq!(picked(&Bring::default(), &all), ["a.org"]);
        assert!(picked(&Bring { sites: Some(Vec::new()), ..Bring::default() }, &all).is_empty());
    }
}
