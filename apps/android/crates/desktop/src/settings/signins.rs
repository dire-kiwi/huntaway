//! The usernames and passwords that the board types into sites in a Space
//! (apps/web/src/components/settings/SiteSignIns.tsx).

use huntaway_client::logic::kanban::time_ago;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::json;

use super::{Dialog, Sheet, act, boxed, close, faint, field, open, shut};
use crate::confirm::{self, Confirm};
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

const LIST: &str = "signIns.list";
const SAVE: &str = "sign-in/save";
const ENTER: &str = "sign-in/enter";

/// `SignIn` in packages/contracts/src/space.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct SignIn {
    id: String,
    profile_id: String,
    origin: String,
    login_url: String,
    username: String,
    label: Option<String>,
    last_used_at: Option<String>,
}

/// One that is written.
#[derive(Default)]
struct Form {
    host: String,
    profile: String,
    /// The one that is changed; its id is empty for a new one.
    had: SignIn,
    url: TextEdit,
    username: TextEdit,
    password: TextEdit,
    label: TextEdit,
}

/// `SignedIn`: what came of signing in.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Done {
    username_hint: String,
    submitted: bool,
    page_url: String,
    password_in_address: bool,
}

#[derive(Default)]
pub struct Ui {
    form: Form,
    /// The one a Space signs in with, and what came of it.
    picked: String,
    done: Option<Done>,
}

impl Ui {
    pub fn begin_space(&mut self) {
        (self.picked, self.done) = Default::default();
    }
}

fn form(s: &mut State) -> &mut Form {
    &mut s.settings.signins.form
}

fn begin(s: &mut State, host: &str, profile: &str, had: SignIn, tx: &mut Tx) {
    let focus = if had.id.is_empty() { "sign-in/url" } else { "sign-in/username" };
    let edit = |said: &str| TextEdit::new(said);
    *form(s) = Form {
        host: host.to_owned(),
        profile: profile.to_owned(),
        url: edit(&had.login_url),
        username: edit(&had.username),
        label: edit(had.label.as_deref().unwrap_or_default()),
        password: TextEdit::default(),
        had,
    };
    s.settings.acts.remove(SAVE);
    open(s, Dialog::SignIn);
    tx.focus_when_shown(focus, true);
}

fn line(s: &State, host: &str, it: &SignIn) -> El {
    let label = it.label.as_ref().filter(|l| !l.is_empty()).map_or_else(String::new, |l| format!(" · {l}"));
    let used = it.last_used_at.as_ref().map_or_else(|| " · not used yet".to_owned(), |at| format!(" · used {}", time_ago(at, s.now)));
    let (of, edits) = (host.to_owned(), it.clone());
    let change = ui::icon_button(format!("sign-ins/{}/edit", it.id), &format!("Change {}", it.origin), &icons::PENCIL, 28.0)
        .on_press(move |s: &mut State, tx: &mut Tx| begin(s, &of, &edits.profile_id, edits.clone(), tx));
    let (of, gone) = (host.to_owned(), it.clone());
    let delete =
        ui::icon_button(format!("sign-ins/{}/delete", it.id), &format!("Delete {}", it.origin), &icons::TRASH_2, 28.0).on_press(move |s: &mut State| {
            let asked = Confirm {
                title: format!("Delete the sign-in for {}", gone.origin),
                body: format!("Delete {}'s sign-in for {}? Agents can no longer sign in with it.", gone.username, gone.origin),
                does: "Delete",
                host: of.clone(),
                method: "signIns.delete",
                payload: json!({ "id": gone.id }),
                then: Box::new(|s, _| s.reread(&[LIST])),
            };
            confirm::ask(s, asked);
        });
    let name = text(format!("{}{label}", it.login_url)).font(type_::NAV).color(theme::fg()).w_full().truncate();
    super::entry_line(it.id.clone(), name, Some(faint(format!("{}{used}", it.username))), vec![change, delete])
}

pub fn list_view(s: &State, host: &str, profile: &str) -> El {
    let got = s.read_as::<Vec<SignIn>>(host, LIST, json!({ "profile_id": profile }), None);
    let about = "Usernames and passwords for websites. When an agent in a Space asks to sign in to one, you approve it and the board types it in: the agent never sees the password. Anything you sign in to in a Space can be used by whatever runs there.";
    let list = match &got {
        Got::Asking => faint("Loading…"),
        Got::Refused(why) => ui::error_text(why),
        Got::Is(all) if all.is_empty() => faint("None saved yet."),
        Got::Is(all) => ui::scroller("sign-ins/list").max_h(360.0).child(boxed("sign-ins", all.iter().map(|it| line(s, host, it)).collect())),
    };
    let (of, whose) = (host.to_owned(), profile.to_owned());
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(ui::button("sign-ins/add", "Add sign-in", Kind::Secondary, look).on_press(move |s: &mut State, tx: &mut Tx| {
            begin(s, &of, &whose, SignIn::default(), tx);
        }))
        .child(spacer().key("space"))
        .child(ui::button("sign-ins/close", "Done", Kind::Ghost, Look::default()).on_press(close));
    let name = s.board.profiles.iter().find(|p| p.host_id == host && p.id == profile).map_or("?", |p| p.name.as_str());
    let title = format!("Site sign-ins for {name} on {}", s.host(host).map_or("its host", |h| h.name.as_str()));
    ui::dialog("site-sign-ins", &title, 576.0, vec![ui::prose(about), col().key("list").w_full().child(list)], foot, close)
}

fn is_ready(f: &Form) -> bool {
    let has = |edit: &TextEdit| !edit.text.trim().is_empty();
    has(&f.username) && has(&f.url) && (!f.had.id.is_empty() || !f.password.text.is_empty())
}

fn save(s: &mut State) {
    let f = form(s);
    if !is_ready(f) {
        return;
    }
    let (host, url) = (f.host.clone(), f.url.text.trim());
    let mut payload = json!({ "username": f.username.text, "label": f.label.text });
    let method = if f.had.id.is_empty() {
        (payload["profile_id"], payload["url"]) = (f.profile.as_str().into(), url.into());
        "signIns.create"
    } else {
        payload["id"] = f.had.id.as_str().into();
        if url != f.had.login_url {
            payload["url"] = url.into();
        }
        "signIns.update"
    };
    if !f.password.text.is_empty() {
        payload["password"] = f.password.text.as_str().into();
    }
    act(s, SAVE, &host, method, payload, |s, answer, _| {
        if answer.is_some() {
            // The password isn't kept.
            *form(s) = Form::default();
            shut(s, &Dialog::SignIn);
            s.reread(&[LIST]);
        }
    });
}

pub fn form_view(s: &State, height: f32) -> El {
    let f = &s.settings.signins.form;
    let new = f.had.id.is_empty();
    let line = |key: &str, label: &str, hint: &str, edit: &TextEdit, at: fn(&mut Form) -> &mut TextEdit| {
        form::input(format!("sign-in/{key}"), label, hint, edit).on_edit(move |s: &mut State| at(form(s))).on_submit(|s: &mut State, _: &mut Tx| save(s))
    };
    let about = if new { "Never shown again once saved." } else { "Leave it empty to keep the saved one. A saved password is never shown again." };
    let body = vec![
        field(
            "Sign-in page",
            "The site's sign-in page, e.g. https://github.com/login: the board opens it to sign in. The password is typed only on that page's site (its origin).",
            line("url", "Sign-in page", "https://example.com/login", &f.url, |f| &mut f.url),
        ),
        form::field("Username", None, line("username", "Username", "", &f.username, |f| &mut f.username)),
        field("Password", about, line("password", "Password", "", &f.password, |f| &mut f.password).secure()),
        form::field("Label", None, line("label", "Label", "Optional, e.g. Test account", &f.label, |f| &mut f.label)),
    ];
    let title = if new { "Add a site sign-in".to_owned() } else { format!("Change the sign-in for {}", f.had.origin) };
    Sheet { key: "sign-in", title: &title, width: 480.0, body, left: None, does: if new { "Add" } else { "Save" }, off: !is_ready(f), act: SAVE, save }
        .view(s, height)
}

/// The one a Space of `host` signs in with: what was picked, else the first.
fn chosen(s: &State, host: &str) -> Option<String> {
    let all = s.read_as::<Vec<SignIn>>(host, LIST, json!({}), None).is()?.clone();
    let picked = &s.settings.signins.picked;
    all.iter().find(|it| it.id == *picked).or(all.first()).map(|it| it.id.clone())
}

fn enter(s: &mut State, host: &str, space: &str) {
    let Some(id) = chosen(s, host) else { return };
    s.settings.signins.done = None;
    act(s, ENTER, host, "spaces.signIn", json!({ "id": space, "sign_in_id": id }), |s, answer, _| {
        s.settings.signins.done = answer.and_then(|a| serde_json::from_value(a).ok());
    });
}

fn said(done: &Done) -> String {
    let how = if done.submitted { "Signed in" } else { "Filled in (no submit button found)" };
    let place = if done.page_url.is_empty() { String::new() } else { format!(": the tab is at {}", done.page_url) };
    let leaks = " The site sent the password in the page's address (a form sent by GET), so it may be in the site's logs.";
    let leaks = if done.password_in_address { leaks } else { "" };
    format!("{how} as {}{place}. Open the Space to carry on, or to enter a code the site asks for.{leaks}", done.username_hint)
}

pub fn space_view(s: &State, host: &str, space: &str, height: f32) -> El {
    let got = s.read_as::<Vec<SignIn>>(host, LIST, json!({}), None);
    let whose = |id: &str| s.board.profiles.iter().find(|p| p.host_id == host && p.id == id).map_or("?", |p| p.name.as_str());
    let mut body = Vec::new();
    match &got {
        Got::Asking => body.push(faint("Loading…")),
        Got::Refused(why) => body.push(ui::error_text(why)),
        Got::Is(all) if all.is_empty() => body.push(ui::prose("No site sign-ins are saved on this host: add them in Settings → Profiles → Site sign-ins.")),
        Got::Is(all) => {
            let label = |it: &SignIn| it.label.as_ref().filter(|l| !l.is_empty()).map_or_else(String::new, |l| format!(" ({l})"));
            let named = |it: &SignIn| (it.id.clone(), format!("{} · {}{} · {}", it.origin, it.username, label(it), whose(&it.profile_id)));
            let now = chosen(s, host).unwrap_or_default();
            let select = form::select("sign-in/which", "Sign-in", all.iter().map(named).collect(), &now, |s, id| {
                (s.settings.signins.picked, s.settings.signins.done) = (id.to_owned(), None);
            });
            let about = "The board opens the site in a new Chromium window in the Space and fills in the form there.";
            body.push(field("Sign-in", about, select.w_full()));
        }
    }
    if let Some(done) = &s.settings.signins.done {
        body.push(text(said(done)).key("done").role("status").font(type_::SMALL).color(theme::fg()).w_full().wrap());
    }
    let look = Look { busy: super::busy(s, ENTER), disabled: chosen(s, host).is_none(), ..Look::default() };
    let (of, to) = (host.to_owned(), space.to_owned());
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("sign-in/close", if s.settings.signins.done.is_some() { "Done" } else { "Cancel" }, Kind::Ghost, Look::default()).on_press(close))
        .child(ui::button("sign-in/go", "Sign in", Kind::Primary, look).on_press(move |s: &mut State| enter(s, &of, &to)));
    body.extend(super::refused(s, ENTER));
    let name = super::spaces::name_of(s, host, space).unwrap_or_else(|| "the Space".into());
    let page = ui::scroller("sign-in/page").max_h((height - 170.0).max(160.0)).child(col().w_full().gap(12.0).children(body));
    ui::dialog("space-sign-in", &format!("Sign in to a site in {name}"), 480.0, vec![page], foot, close)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_of_signing_in_is_said() {
        let done = Done { username_hint: "s…m".into(), submitted: true, page_url: "https://x".into(), password_in_address: true };
        assert!(said(&done).starts_with("Signed in as s…m: the tab is at https://x. Open") && said(&done).ends_with("site's logs."));
        assert!(said(&Done::default()).starts_with("Filled in (no submit button found) as . Open"));
    }

    #[test]
    fn a_password_can_stay_as_it_was() {
        let mut f = Form { url: TextEdit::new("https://x"), username: TextEdit::new("sam"), ..Form::default() };
        assert!(!is_ready(&f));
        f.had.id = "1".into();
        assert!(is_ready(&f));
    }
}
