//! Finds a repository on GitHub that the host's gh can clone (`GithubRepoPicker` of
//! apps/web/src/components/settings/NewProjectModal.tsx).

use std::time::Duration;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::repos::{Repo, Repos, offered, written};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, edit_access_opt, row, text};
use serde_json::json;

use super::{State, choice, list, step};
use crate::form::{self, MONO};
use crate::icons;
use crate::reads::Got;
use crate::settings;
use crate::theme::{self, type_};
use crate::ui;

const FIELD: &str = "add/find";
/// How long nothing is written before the account's organizations are searched.
const REST: i64 = 400;

#[derive(Default)]
pub struct Ui {
    find: TextEdit,
    asked: String,
    typed: Option<i64>,
    at: Option<usize>,
    pub picked: Option<Repo>,
    /// Where it is cloned to, once that was written.
    pub to: Option<TextEdit>,
}

impl Ui {
    fn q(&self) -> &str {
        self.find.text.trim()
    }
}

fn listed(s: &State) -> Got<Repos> {
    s.read_as(&s.adding.host, "profiles.githubRepos", json!({ "account": s.adding.account(s) }), None)
}

/// What the search of its organizations found, once there is one for what is written.
fn searched(s: &State) -> Got<Repos> {
    let ui = &s.adding.repo;
    if ui.q().is_empty() || ui.asked != ui.q() {
        return Got::Asking;
    }
    s.read_as(&s.adding.host, "profiles.githubRepos", json!({ "account": s.adding.account(s), "q": ui.asked }), None)
}

/// All that can be picked. One that only what is written names comes first, and nothing more is known of it.
fn options(s: &State) -> (Vec<Repo>, bool) {
    let repos = |got: Got<Repos>| got.is().map(|r| r.repos.clone()).unwrap_or_default();
    let q = s.adding.repo.q();
    let mut all = offered(q, &repos(listed(s)), &repos(searched(s)));
    let own = written(q, &all);
    let is_written = own.is_some();
    if let Some(own) = own {
        all.insert(0, own);
    }
    (all, is_written)
}

pub fn poll(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    let ui = &mut s.adding.repo;
    let Some(typed) = ui.typed else { return false };
    if now - typed < REST {
        tx.wake_after(Duration::from_millis((typed + REST - now).unsigned_abs()));
        return false;
    }
    (ui.typed, ui.asked) = (None, ui.q().to_owned());
    true
}

fn pick(s: &mut State, repo: Repo) {
    (s.adding.repo.picked, s.adding.repo.to) = (Some(repo), None);
    super::hush(s);
}

fn keys(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    match k.key {
        Key::Down | Key::Up => {
            let (all, _) = options(s);
            let ui = &mut s.adding.repo;
            ui.at = step(ui.at, all.len(), k.key == Key::Down);
            if let Some(r) = ui.at.and_then(|i| all.get(i)) {
                tx.scroll_into_view(format!("add/repo/{}", r.full_name));
            }
        }
        Key::Enter => {
            let (all, _) = options(s);
            let one = s.adding.repo.at.or((all.len() == 1).then_some(0)).and_then(|i| all.into_iter().nth(i));
            if let Some(repo) = one {
                pick(s, repo);
            }
        }
        _ => return false,
    }
    true
}

fn line(s: &State, r: &Repo, on: bool, is_written: bool) -> El {
    let picked = s.adding.repo.picked.as_ref().is_some_and(|p| p.full_name.eq_ignore_ascii_case(&r.full_name));
    let (glyph, says, ink) = match (picked, is_written, r.private) {
        (true, ..) => (&icons::CHECK, "Picked", theme::accent()),
        (_, true, _) => (&icons::PLUS, "Clone it", theme::faint()),
        (_, _, true) => (&icons::LOCK, "Private", theme::faint()),
        _ => (&icons::GLOBE, "Public", theme::faint()),
    };
    let owner = r.full_name.split('/').next().unwrap_or_default();
    let faint = |said: String| text(said).font(type_::SMALL).color(theme::faint());
    let mark = |key: &str, glyph, says: &str, ink| row().key(key.to_owned()).role("img").label(says).help(says).child(ui::icon(glyph, 13.0, ink));
    let name = row()
        .shrink()
        .child(text(format!("{}{owner}/", if is_written { "Clone " } else { "" })).font(type_::NAV).color(theme::faint()))
        .child(text(r.name.clone()).font(type_::NAV).color(theme::fg()));
    let about = r.description.as_deref().unwrap_or_default().to_owned();
    let whole = r.clone();
    choice(format!("add/repo/{}", r.full_name), &r.full_name, on)
        .a11y_selected(picked)
        .child(mark("kind", glyph, says, ink))
        .child(name)
        .child(faint(about).key("about").w(0.0).grow(1.0).truncate())
        .children(r.fork.then(|| mark("fork", &icons::GIT_FORK, "A fork", theme::faint())))
        .children(r.archived.then(|| mark("archived", &icons::ARCHIVE, "Archived", theme::faint())))
        .children(r.pushed_at.as_deref().map(|at| faint(time_ago(at, s.now)).key("at")))
        .on_press(move |s: &mut State| pick(s, whole.clone()))
}

pub fn view(s: &State) -> El {
    let ui = &s.adding.repo;
    let (q, account) = (ui.q(), s.adding.account(s));
    let whose = if account.is_some() { format!("{}'s GitHub account", s.adding.profile) } else { "gh's active account".into() };
    let field = form::input(FIELD, "Search repositories", "Search, or OWNER/REPO", &ui.find)
        .on_edit(|s: &mut State| &mut s.adding.repo.find)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            (s.adding.repo.typed, s.adding.repo.at) = (Some(crate::now()), None);
            tx.wake_after(Duration::from_millis(REST.unsigned_abs()));
        })
        .on_key_preview(keys)
        .autofocus();
    let (all, is_written) = options(s);
    let (listed, searched) = (listed(s), searched(s));
    let why = |got: &Got<Repos>| match got {
        Got::Refused(why) => Some(why.clone()),
        Got::Is(r) => r.error.clone().filter(|e| !e.is_empty()),
        Got::Asking => None,
    };
    let (list_why, search_why) = (why(&listed), why(&searched));
    let mut lines: Vec<El> = all.iter().enumerate().map(|(i, r)| line(s, r, ui.at == Some(i), is_written && i == 0)).collect();
    let asking = matches!(listed, Got::Asking);
    if asking || !q.is_empty() && matches!(searched, Got::Asking) {
        let said = if asking { "Asking gh for the repositories…" } else { "Searching its organizations…" };
        let said = text(said).font(type_::SMALL).color(theme::faint());
        lines.push(row().key("asking").h(28.0).px(8.0).gap(8.0).items_center().child(ui::spinner(12.0, theme::faint())).child(said));
    }
    lines.extend(list_why.as_ref().map(|why| ui::error_text(&format!("gh couldn't list the repositories: {why}")).key("why").px(8.0).py(4.0)));
    let known = listed.is().and_then(|r| r.account.clone()).or(account);
    let said = match (&listed, &search_why, &searched) {
        (Got::Is(_), _, _) if list_why.is_none() && q.is_empty() => Some(format!(
            "As {} ({whose}): the repositories it owns, collaborates on or contributed to, most recently pushed first. Typing searches its organizations' too.",
            known.as_deref().unwrap_or("?")
        )),
        (_, Some(why), _) if list_why.is_none() => Some(format!("Searching its organizations failed: {why}")),
        (_, _, Got::Is(_)) if all.is_empty() => Some("Nothing found. Type OWNER/REPO, or paste a GitHub URL, to clone any repository.".into()),
        _ => None,
    };
    col().w_full().gap(6.0).child(field).child(list("Repositories", "add/repos", lines)).children(said.map(|said| form::note(&said).key("said").role("status")))
}

pub fn where_to(s: &State, r: &Repo, to: &str) -> El {
    let edit = s.adding.repo.to.clone().unwrap_or_else(|| TextEdit::new(to));
    let access = edit_access_opt(|s: &mut State| {
        let now = s.adding.clone_to(s);
        Some(s.adding.repo.to.get_or_insert_with(|| TextEdit::new(now)))
    });
    let label = format!("Clone {} into", r.full_name);
    let said = format!(
        "A new folder, or an empty one. A clone of it that's there already is added as it is. {}'s repositories go in {} (Settings → Profiles).",
        s.adding.profile,
        s.adding.clones(s)
    );
    let input = form::input("add/to", &label, "", &edit).font(MONO).on_edit_opt(access);
    let name = row().items_center().gap(6.0).child(text(label.clone()).font(type_::SMALL).color(theme::muted())).child(settings::help("Clone into", said));
    col().key("to").w_full().gap(4.0).child(name).child(input)
}
