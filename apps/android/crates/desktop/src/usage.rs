//! What is left of the plans that the profile's logins are on (apps/web/src/components/settings/Usage.tsx).

use std::time::Duration;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::usage::{Level, alert, hosts, of_profile, resets_in};
use huntaway_client::model::{Config, Usage, UsageAccount, UsageLimit};
use rune::tok::TextStyle;
use rune::{Align, Color, El, col, el, row, spacer, text};
use serde_json::json;

use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

const METHOD: &str = "host.usage";
const EVERY: Duration = Duration::from_secs(5 * 60);

fn small() -> TextStyle {
    TextStyle::new(10.5, 400.0)
}

fn ink(l: &UsageLimit, else_: Color) -> Color {
    match l.level() {
        _ if l.left().round() <= 10.0 => theme::red(),
        Some(_) => theme::amber(),
        None => else_,
    }
}

fn said_left(l: &UsageLimit) -> String {
    format!("{:.0}%", l.left())
}

fn limit(s: &State, l: &UsageLimit) -> El {
    let of = |said: String, wide: f32, ink: Color| text(said).font(small()).color(ink).w(wide).truncate();
    let bar = ink(l, theme::accent());
    let left = (l.left() / 100.0) as f32;
    let track = row()
        .w(0.0)
        .grow(1.0)
        .h(4.0)
        .radius(2.0)
        .fill(theme::line())
        .child(el().h(4.0).radius(2.0).fill(bar).flex_basis(0.0).grow(left))
        .child(el().flex_basis(0.0).grow(1.0 - left));
    let when = l.resets_at.as_ref().map_or_else(String::new, |at| resets_in(at, s.now, &s.zone));
    row()
        .key(format!("limit/{}", l.id))
        .w_full()
        .gap(6.0)
        .items_center()
        .help(l.said(s.now, &s.zone))
        .child(of(l.short().to_owned(), 40.0, theme::faint()))
        .child(track)
        .child(of(said_left(l), 28.0, ink(l, theme::muted())).align(Align::End))
        .child(of(when, 54.0, theme::faint()).align(Align::End))
}

fn account(s: &State, a: &UsageAccount) -> El {
    let shown: Vec<_> = a.limits.iter().filter(|l| l.id == "session" || l.id == "weekly").collect();
    let all: Vec<String> = [a.name.clone()].into_iter().chain(a.limits.iter().map(|l| l.left_said(s.now, &s.zone))).chain(a.error.clone()).collect();
    let name = text(a.name.clone()).font(small()).color(if a.error.is_some() { theme::faint() } else { theme::muted() }).w(0.0).grow(1.0).truncate();
    let bad = a.error.as_ref().filter(|_| shown.is_empty()).map(|why| ui::icon(&icons::TRIANGLE_ALERT, 10.0, theme::amber()).role("img").label(why));
    let one = |l: &&UsageLimit| text(format!("{} {}", if l.id == "session" { "S" } else { "W" }, said_left(l))).font(small()).color(ink(l, theme::faint()));
    row().key(format!("account/{}", a.name)).w_full().gap(6.0).items_center().help(all.join("\n")).child(name).children(bad).children(shown.iter().map(one))
}

fn login(s: &State, c: &Config, u: &Usage, on: Option<&str>) -> El {
    let told = u.updated_at.as_ref().map(|at| format!("Updated {}", time_ago(at, s.now)));
    let help: Vec<String> = told.into_iter().chain(u.error.clone()).collect();
    let warns = alert(u, s.now, &s.zone).map(|a| {
        let (ink, label) = if a.level == Level::Out { (theme::red(), "Out of usage") } else { (theme::amber(), "Running low") };
        ui::icon(&icons::TRIANGLE_ALERT, 11.0, ink).key("alert").role("img").label(label).help(a.text)
    });
    let plan = u.plan.as_ref().map(|plan| {
        let mut said = plan.clone();
        if u.accounts.is_none()
            && let Some(first) = said.get_mut(..1)
        {
            first.make_ascii_uppercase();
        }
        text(said).key("plan").font(TextStyle::new(10.0, 400.0)).color(theme::faint())
    });
    let head = row()
        .key("head")
        .w_full()
        .gap(4.0)
        .items_center()
        .help(help.join("\n"))
        .child(text(c.name.clone()).font(TextStyle::new(11.5, 400.0)).color(theme::fg()).shrink().truncate())
        .children(warns)
        .children(on.map(|host| text(format!("· {host}")).font(TextStyle::new(10.0, 400.0)).color(theme::faint()).shrink().truncate()))
        .child(spacer())
        .children(plan);
    let accounts: Vec<El> = u.accounts.iter().flatten().map(|a| account(s, a)).collect();
    let mut body = Vec::new();
    let mut group = None;
    for l in &u.limits {
        if l.group.is_some() && l.group != group {
            body.extend(l.group.clone().map(|of| text(of).font(small()).color(theme::muted()).w_full().truncate()));
        }
        group = l.group.clone();
        body.push(limit(s, l));
    }
    if u.limits.is_empty() && accounts.is_empty() {
        let why = u.error.clone().unwrap_or_else(|| "No usage yet".into());
        body.push(text(why.clone()).key("none").font(small()).color(theme::faint()).w_full().truncate().help(why));
    } else if !accounts.is_empty() {
        let all = col().w(0.0).grow(1.0).gap(2.0).children(accounts);
        let help = "The proxy's accounts: each row above is the account's that resets first, unless it has used none";
        let line = (!u.limits.is_empty()).then(|| el().w(1.0).fill(theme::line()).help(help));
        body.push(row().key("accounts").w_full().gap(6.0).items_stretch().children(line).child(all));
    }
    col().key(format!("usage/{}/{}", c.host_id, c.id)).role("group").label(format!("Usage of {}", c.name)).w_full().gap(3.0).child(head).children(body)
}

/// Asks the logins' plans now, rather than when each host next does.
fn check(s: &mut State) {
    let Some(client) = s.client.clone() else { return };
    for host in hosts(&s.board) {
        // What was found is on the board; so is why it wasn't.
        s.usage.begin();
        s.when(client.call(&host, METHOD, json!({ "refresh": true })), move |s, _, _| s.usage.end(None));
    }
}

pub fn panel(s: &State) -> Option<El> {
    for host in hosts(&s.board) {
        s.read(&host, METHOD, json!({ "refresh": false }), Some(EVERY));
    }
    let all = of_profile(&s.board, s.profile()?);
    let first = &all.first()?.0.host_id;
    let several = all.iter().any(|(c, _)| c.host_id != *first);
    let open = !s.prefs.hides_usage;
    let title = ui::tap("usage/fold", "Usage left")
        .expanded(open)
        .h(20.0)
        .gap(4.0)
        .child(text("USAGE LEFT").font(TextStyle::new(11.0, 600.0)).color(theme::faint()))
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .on_press(|s: &mut State| s.prefer(|p| p.hides_usage = !p.hides_usage));
    let now = open.then(|| {
        if s.usage.busy() {
            return ui::spinner(11.0, theme::faint()).key("usage/checks");
        }
        ui::icon_button("usage/check", "Check usage now", &icons::REFRESH_CW, 20.0).on_press(check)
    });
    let head = row().key("usage/head").w_full().items_center().child(title).child(spacer()).children(now);
    let rows = open.then(|| {
        let one = |(c, u): &(&Config, &Usage)| login(s, c, u, several.then(|| s.host(&c.host_id).map_or("", |h| h.name.as_str())));
        ui::scroller("usage/all").w_full().max_h(224.0).child(col().w_full().gap(8.0).children(all.iter().map(one)))
    });
    let body = col().w_full().px(16.0).py(8.0).gap(4.0).font(type_::SMALL).child(head).children(rows);
    Some(col().key("usage").role("region").label("Usage left").w_full().child(ui::line()).child(body))
}
