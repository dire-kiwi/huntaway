//! The Asana tasks that a task is linked to, and the dialog that finds one (apps/web/src/components/task/ExternalLinks.tsx).

use huntaway_client::model::{ExternalLink, Profile, Task};
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, row, text};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::reads::Answer;
use crate::state::{Over, State, TaskRef, Top};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{badges, icons, new_task};

const TOKENS: &str = "https://app.asana.com/0/my-apps";
/// How long after the last letter a search starts.
const REST: i64 = 250;
const FIND: &str = "asana/find";
const TOKEN: &str = "asana/token";

/// The dialog's state.
#[derive(Default)]
pub struct Ui {
    find: TextEdit,
    /// What was asked for, and when what is written now was.
    searched: String,
    typed: Option<i64>,
    at: usize,
    token: TextEdit,
    action: Action,
}

/// What an Asana task is linked to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Of {
    Task(TaskRef),
    /// The task that is being written.
    New,
    /// No task: a profile that is connected in its settings.
    Profile {
        host: String,
        id: String,
    },
}

impl Of {
    fn profile<'a>(&self, s: &'a State) -> Option<&'a Profile> {
        let (host, id) = match self {
            Self::Task(t) => s.task(t).map(|t| (&t.host_id, &t.profile_id))?,
            Self::New => new_task::owner(s),
            Self::Profile { host, id } => (host, id),
        };
        s.board.profiles.iter().find(|p| p.host_id == *host && p.id == *id)
    }

    fn links<'a>(&self, s: &'a State) -> Option<&'a [ExternalLink]> {
        match self {
            Self::Task(t) => s.task(t).map(|t| t.external_links.as_slice()),
            Self::New => Some(new_task::links(s)),
            Self::Profile { .. } => None,
        }
    }

    fn close(&self) -> fn(&mut State, &mut Tx) {
        match self {
            Self::Task(_) => State::close_over,
            Self::New | Self::Profile { .. } => State::close_top,
        }
    }
}

/// Opens the dialog for the task that is being written.
pub fn open_new(s: &mut State, tx: &mut Tx) {
    s.links = Ui::default();
    s.top.push(Top::Asana);
    tx.focus_when_shown(FIND, true);
}

#[cfg(test)]
impl Ui {
    /// Nothing more has been written for long enough.
    pub fn waited(&mut self) {
        self.typed = self.typed.map(|_| 0);
    }
}

pub fn uses_asana(s: &State, of: &Of) -> bool {
    of.profile(s).is_none_or(|p| p.asana_enabled != Some(false))
}

fn save(s: &mut State, t: &TaskRef, links: &[ExternalLink]) {
    s.update_task(t, json!({ "external_links": links }));
}

/// The links there are, and the way to another.
pub fn section(s: &State, t: &TaskRef, task: &Task, can_link: bool) -> Vec<El> {
    let _ = s;
    let line = |(i, l): (usize, &ExternalLink)| {
        let said = if l.title.is_empty() { &l.url } else { &l.title };
        let inside = vec![rune::icon(&icons::ASANA, 11.0), text(said.clone()).font(type_::NAV).color(theme::muted()).truncate()];
        let open = badges::link(format!("asana/link/{i}"), format!("Open {said}"), &l.url, format!("Asana: {said}"), inside);
        let rest: Vec<ExternalLink> = task.external_links.iter().filter(|x| *x != l).cloned().collect();
        let who = t.clone();
        let drop =
            ui::icon_button(format!("asana/link/{i}/drop"), &format!("Unlink {said}"), &icons::X, 20.0).on_press(move |s: &mut State| save(s, &who, &rest));
        row().w_full().items_center().gap(6.0).child(open.w(0.0).grow(1.0)).child(drop)
    };
    let mut body: Vec<El> = task.external_links.iter().enumerate().map(line).collect();
    if body.is_empty() {
        body.push(text("Not linked to an Asana task.").font(type_::SMALL).color(theme::faint()));
    }
    if can_link {
        let who = t.clone();
        let link = ui::button("asana/open", "Link Asana task…", Kind::Secondary, Look { icon: Some(&icons::LINK_2), ..Look::default() });
        body.push(row().key("asana/add").child(link.h(26.0).px(8.0).on_press(move |s: &mut State, tx: &mut Tx| {
            s.links = Ui::default();
            s.over = Some(Over::Asana(who.clone()));
            tx.focus_when_shown(FIND, true);
        })));
    }
    body
}

/// Asks for what is written once no more is.
pub fn poll(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    let Some(typed) = s.links.typed else { return false };
    if now - typed < REST {
        tx.wake_after(std::time::Duration::from_millis((typed + REST - now).unsigned_abs()));
        return false;
    }
    (s.links.typed, s.links.at) = (None, 0);
    s.links.searched = s.links.find.text.trim().to_owned();
    true
}

fn found(s: &State, p: &Profile) -> Answer {
    s.read(&p.host_id, "profiles.asanaTasks", json!({ "profile_id": p.id, "q": s.links.searched }), None)
}

/// Asana doesn't take the profile's token any more.
fn is_refused(answer: &Answer) -> bool {
    match answer {
        Answer::Got(a) => a.as_ref().as_ref().is_err_and(|why| why.tag == "Unavailable" || why.text.contains("didn't accept the token")),
        Answer::Asking => false,
    }
}

fn is_linked(links: &[ExternalLink], found: &Value) -> bool {
    links.iter().any(|l| l.provider == "asana" && found["gid"] == l.id.as_str())
}

fn link(s: &mut State, of: &Of, at: usize) {
    let (Some(p), Some(links)) = (of.profile(s), of.links(s)) else { return };
    let answer = found(s, p);
    let Some(one) = answer.value().and_then(|v| v.get(at)).filter(|one| s.links.typed.is_none() && !is_linked(links, one)) else { return };
    let said = |key: &str| one[key].as_str().unwrap_or_default().to_owned();
    let new = ExternalLink { provider: "asana".into(), id: said("gid"), url: said("url"), title: said("name") };
    match of {
        Of::Task(t) => {
            let links: Vec<ExternalLink> = links.iter().cloned().chain([new]).collect();
            s.over = None;
            save(s, t, &links);
        }
        Of::New => {
            s.top.pop();
            new_task::linked(s, new, &said("notes"));
        }
        Of::Profile { .. } => {}
    }
}

fn connect(s: &mut State, of: &Of) {
    let token = s.links.token.text.trim().to_owned();
    let Some(p) = of.profile(s).cloned() else { return };
    if token.is_empty() || s.links.action.busy() {
        return;
    }
    let patch = json!({ "id": p.id, "patch": { "asana_token": token } });
    action::run(
        s,
        &p.host_id,
        "profiles.update",
        patch,
        |s| &mut s.links.action,
        |s, answer, _| {
            if answer.is_some() {
                s.links.token = TextEdit::default();
                s.reread(&["profiles.asanaTasks"]);
            }
        },
    );
}

pub fn view(s: &State, of: &Of) -> Option<El> {
    let linked = of.links(s)?;
    let (body, foot) = match of.profile(s) {
        None => (vec![ui::prose("This task's profile isn't on this host.")], None),
        Some(p) if p.asana_user.is_none() => connecting(s, of, p, false),
        Some(p) => {
            let answer = found(s, p);
            if is_refused(&answer) { connecting(s, of, p, true) } else { (search(s, of, linked, p, &answer), None) }
        }
    };
    let foot = foot.unwrap_or_else(|| ui::button("asana/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(of.close()));
    Some(ui::dialog("asana", "Link an Asana task", 576.0, body, row().w_full().justify_end().child(foot), of.close()))
}

/// The fields and the button that connect a profile to Asana.
pub fn connecting(s: &State, of: &Of, p: &Profile, expired: bool) -> (Vec<El>, Option<El>) {
    let (go, enter) = (of.clone(), of.clone());
    let lead = if expired { "Asana no longer accepts this profile's token. " } else { "" };
    let said =
        format!("{lead}Connect the {} profile to Asana with a personal access token. It's kept on this host, and used to find the tasks you link.", p.name);
    let make = vec![text("Make one in Asana's developer console").font(type_::SMALL).color(theme::accent())];
    let field = ui::input(TOKEN, "Asana personal access token", "Asana personal access token", &s.links.token)
        .single_line()
        .on_edit(|s: &mut State| &mut s.links.token)
        .on_submit(move |s: &mut State, _: &mut Tx| connect(s, &enter))
        .secure();
    let body = [ui::prose(said), row().child(badges::link("asana/tokens".into(), "Make a token".into(), TOKENS, TOKENS.into(), make)), field];
    let why = s.links.action.error.as_deref().map(|why| ui::error_text(why).key("asana/error"));
    let look = Look { busy: s.links.action.busy(), disabled: s.links.token.text.trim().is_empty(), ..Look::default() };
    let foot = ui::button("asana/connect", "Connect", Kind::Primary, look).on_press(move |s: &mut State| connect(s, &go));
    (body.into_iter().chain(why).collect(), Some(foot))
}

fn search(s: &State, of: &Of, linked: &[ExternalLink], p: &Profile, answer: &Answer) -> Vec<El> {
    let who = of.clone();
    let count = answer.value().and_then(Value::as_array).map_or(0, Vec::len);
    let field = ui::input(FIND, "Search Asana", "Search Asana tasks, or paste a task's link", &s.links.find)
        .single_line()
        .on_edit(|s: &mut State| &mut s.links.find)
        .on_input_change(|s: &mut State, _: &mut Tx| s.links.typed = Some(crate::now()))
        .on_submit(move |s: &mut State, _: &mut Tx| link(s, &who, s.links.at))
        .on_key_preview(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
            let by = match k.key {
                Key::Down => 1,
                Key::Up => count.saturating_sub(1),
                _ => return false,
            };
            s.links.at = (s.links.at + by) % count.max(1);
            true
        });
    let waits = s.links.typed.is_some() || matches!(answer, Answer::Asking);
    let field = row().w_full().items_center().gap(8.0).child(field.w(0.0).grow(1.0)).children(waits.then(|| ui::spinner(13.0, theme::faint())));
    let faint = |said: String| text(said).font(type_::SMALL).color(theme::faint());
    let list = match answer {
        Answer::Got(a) => match a.as_ref() {
            Err(why) => ui::error_text(&why.text).key("asana/why"),
            Ok(_) if count == 0 => faint(if s.links.searched.is_empty() { "No recent Asana tasks." } else { "No Asana tasks found." }.into()).key("asana/none"),
            Ok(all) => ui::scroller("asana/list")
                .role("listbox")
                .label("Asana tasks")
                .max_h(320.0)
                .children(all.as_array().into_iter().flatten().enumerate().map(|(i, one)| choice(s, of, linked, i, one))),
        },
        Answer::Asking => faint("Looking…".into()).key("asana/wait"),
    };
    let account = faint(format!("Searching as {}", p.asana_user.as_deref().unwrap_or_default())).w(0.0).grow(1.0).truncate();
    vec![field, list, row().w_full().gap(8.0).child(account).child(faint("↑↓ to move, Enter to link".into()))]
}

fn choice(s: &State, of: &Of, links: &[ExternalLink], i: usize, one: &Value) -> El {
    let said = |key: &str| one[key].as_str().unwrap_or_default().to_owned();
    let name = if said("name").is_empty() { "(untitled)".to_owned() } else { said("name") };
    let projects = one["projects"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    let place: Vec<String> = [projects, said("workspace"), said("assignee")].into_iter().filter(|p| !p.is_empty()).collect();
    let (linked, done, who) = (is_linked(links, one), one["completed"] == true, of.clone());
    let mark = if done { ui::icon(&icons::CIRCLE_CHECK, 13.0, theme::green()) } else { ui::dot(9.0, theme::line_strong()) };
    let words = col()
        .w(0.0)
        .grow(1.0)
        .child(text(name.clone()).font(type_::NAV).color(theme::fg()).w_full().truncate())
        .children((!place.is_empty()).then(|| text(place.join(" · ")).font(type_::FAINT).color(theme::faint()).w_full().truncate()));
    let shape = ui::tap(format!("asana/{}", said("gid")), name)
        .role("option")
        .a11y_selected(i == s.links.at)
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .radius(6.0)
        .fill(if i == s.links.at { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .disabled(linked)
        .child(mark)
        .child(words)
        .children(linked.then(|| text("Linked").font(type_::FAINT).color(theme::faint())))
        .on_press(move |s: &mut State| link(s, &who, i));
    if linked { shape.opacity(0.6) } else { shape }
}
