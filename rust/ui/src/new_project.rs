//! The Add project dialog (settings/NewProjectModal.tsx, with DirPicker.tsx, GithubRepos.tsx and repoSource.ts;
//! HE-141): a folder on a host (`projects.create`), which can also get a GitHub repository made for it
//! (`projects.createOnGithub`), or a GitHub repository gh can reach on the host, cloned into the profile's clone folder
//! (`projects.clone`). On a host without the profile, the profile is made there first. The project arrives with its
//! `project` event; the board goes to it once it's added (not if the dialog was closed meanwhile: a clone goes on).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::route::Route;
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::contracts::DirListing;
use huntaway_protocol::rpc::github_repos::{GithubRepo, GithubRepoList};
use huntaway_widgets::controls::{Button, Checkbox, Field};
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::code::held::Held;

thread_local! {
    static DIALOG: RefCell<Option<Entity<NewProject>>> = const { RefCell::new(None) };
}

/// The dialog, while it's open (the shell draws it over the page).
pub fn dialog() -> Option<Entity<NewProject>> {
    DIALOG.with(|d| d.borrow().clone())
}

/// Opens the dialog, in profile `profile` to start with.
pub fn open(app: &Entity<AppState>, profile: Option<String>, window: &mut Window, cx: &mut App) {
    let Some(client) = app.read(cx).client.clone() else {
        return;
    };
    let a = app.clone();
    let d = cx.new(|cx| NewProject::new(a, client, profile, window, cx));
    DIALOG.with(|x| *x.borrow_mut() = Some(d));
    app.update(cx, |_, cx| cx.notify());
}

fn close(app: &Entity<AppState>, cx: &mut App) {
    DIALOG.with(|x| *x.borrow_mut() = None);
    app.update(cx, |_, cx| cx.notify());
}

/// The last folder in a path.
fn last_part(path: &str) -> Option<String> {
    path.split('/').rfind(|p| !p.is_empty()).map(str::to_owned)
}

fn with_slash(p: &str) -> String {
    if p.ends_with('/') {
        p.to_owned()
    } else {
        format!("{p}/")
    }
}

/// A profile's clone folder when it hasn't picked one: `~/<name>` (`defaultCloneDir`).
pub fn default_clone_dir(name: &str) -> String {
    let n = name.trim().replace('/', "-");
    if n.is_empty() || n == "." || n == ".." {
        "~".into()
    } else {
        format!("~/{n}")
    }
}

/// Where a repository named `name` is cloned in `dir` (`clonePath`).
pub fn clone_path(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim().trim_end_matches('/'))
}

fn valid_owner(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_alphanumeric())
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// `OWNER/REPO` from what's typed or pasted: itself, or a github.com URL (`repoFromInput`).
pub fn repo_from_input(text: &str) -> Option<String> {
    let mut t = text.trim().to_owned();
    // As long as the text: what's found in one is sliced from the other.
    let lower = t.to_ascii_lowercase();
    let mut rest: Option<String> = None;
    for pre in [
        "https://github.com/",
        "http://github.com/",
        "https://www.github.com/",
        "http://www.github.com/",
    ] {
        if lower.starts_with(pre) {
            rest = Some(t[pre.len()..].to_owned());
        }
    }
    if rest.is_none() {
        let s = lower.strip_prefix("ssh://").map_or(lower.as_str(), |s| s);
        let skip = t.len() - s.len();
        for host in ["git@github.com", "git@ssh.github.com"] {
            if let Some(after) = s.strip_prefix(host) {
                let after_t = &t[skip + host.len()..];
                // An optional `:port`, then `:` or `/`.
                let a = after.trim_start_matches(|c: char| c == ':' || c.is_ascii_digit());
                let at = after_t.len() - a.len();
                let lead = &after_t[..at];
                if (lead.starts_with(':') || a.starts_with('/'))
                    && let Some(r) = after_t[at..].strip_prefix('/').or(Some(&after_t[at..]))
                {
                    rest = Some(r.to_owned());
                }
            }
        }
    }
    if let Some(r) = rest {
        let r = r.split(['?', '#']).next().unwrap_or("");
        t = r.split('/').take(2).collect::<Vec<_>>().join("/");
    }
    let (owner, name) = t.split_once('/')?;
    if !valid_owner(owner) || !valid_name(name) {
        return None;
    }
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!name.is_empty() && name != "." && name != "..").then(|| format!("{owner}/{name}"))
}

/// The repositories with every word of `query` in their `OWNER/NAME` (`filterRepos`).
fn filter_repos(repos: &[GithubRepo], query: &str) -> Vec<GithubRepo> {
    let q = query.to_lowercase();
    let words: Vec<&str> = q
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|w| !w.is_empty())
        .collect();
    repos
        .iter()
        .filter(|r| words.iter().all(|w| r.full_name.to_lowercase().contains(w)))
        .cloned()
        .collect()
}

/// A repository to clone: one gh listed or found, or one typed as `OWNER/REPO` (`RepoChoice`).
#[derive(Clone, Debug, PartialEq)]
pub struct RepoChoice {
    pub full_name: String,
    pub name: String,
    /// What gh says of it; none for one typed.
    pub listed: Option<GithubRepo>,
}

/// What the GitHub picker offers: the repositories, the list as read, why it couldn't be, whether the search for
/// what's typed has answered and why it failed, and whether anything is typed.
type Offered = (
    Vec<RepoChoice>,
    Option<Rc<GithubRepoList>>,
    Option<String>,
    bool,
    Option<String>,
    bool,
);

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Folder,
    Github,
}

const SOURCE_KEY: &str = "ia.newProjectSource";

struct PushFailed {
    project_id: String,
    repo: String,
    path: String,
    error: String,
}

pub struct NewProject {
    app: Entity<AppState>,
    client: Client,
    names: Vec<String>,
    profile_name: String,
    host: String,
    source: Source,
    // The folder (`DirPicker`).
    path: Entity<TextInput>,
    home: Option<(String, Held<DirListing>)>,
    home_given: Option<String>,
    asked_dir: String,
    listing: Option<(String, Held<DirListing>)>,
    loaded: Option<(String, Option<Rc<DirListing>>, Option<String>)>,
    dir_active: isize,
    dir_timer: Option<gpui::Task<()>>,
    // A GitHub repository made for it.
    create_repo: bool,
    visibility: &'static str,
    owner: Entity<TextInput>,
    repo_name: Entity<TextInput>,
    // GitHub (`GithubRepoPicker`).
    search: Entity<TextInput>,
    repos: Option<(String, Held<GithubRepoList>)>,
    good: Option<(String, Rc<GithubRepoList>)>,
    asked_q: String,
    found: Option<(String, Held<GithubRepoList>)>,
    q_timer: Option<gpui::Task<()>>,
    repo_active: isize,
    repo: Option<RepoChoice>,
    dest: Entity<TextInput>,
    dest_custom: bool,
    // The profile made on a host without it.
    config_ids: Vec<String>,
    config_dir: Entity<TextInput>,
    name: Entity<TextInput>,
    key: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    push_failed: Option<PushFailed>,
    /// The dialog's own focus, which keeps the keys in it (Escape) once its button is disabled as it works.
    focus: gpui::FocusHandle,
    _subs: Vec<gpui::Subscription>,
}

fn field_input(window: &mut Window, cx: &mut Context<NewProject>, mono: bool) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut style = InputStyle::field();
        if mono {
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
        }
        TextInput::new(window, cx).with_style(style)
    })
}

impl NewProject {
    fn new(
        app: Entity<AppState>,
        client: Client,
        profile: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (board, store) = {
            let a = app.read(cx);
            (a.board.clone(), a.store.clone())
        };
        let mut names: Vec<String> = vec![];
        for p in board.profiles.iter() {
            if !names.contains(&p.name) {
                names.push(p.name.clone());
            }
        }
        let profile_name = profile
            .filter(|p| names.contains(p))
            .or_else(|| names.first().cloned())
            .unwrap_or_default();
        let host = board
            .hosts
            .iter()
            .find(|h| h.local)
            .or(board.hosts.first())
            .map(|h| h.id.clone())
            .unwrap_or_default();
        let source = if store.raw(SOURCE_KEY).as_deref() == Some("github") {
            Source::Github
        } else {
            Source::Folder
        };
        let path = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            TextInput::new(window, cx)
                .with_style(style)
                .with_placeholder("/path/to/repo")
                .with_attr("class", "font-mono text-[12px]")
        });
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_placeholder("Search, or OWNER/REPO")
                .with_label("Search repositories")
        });
        let dest = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            TextInput::new(window, cx)
                .with_style(style)
                .with_attr("class", "font-mono text-[12px]")
        });
        let owner = field_input(window, cx, false);
        let repo_name = field_input(window, cx, false);
        let name = field_input(window, cx, false);
        let key = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_placeholder("auto")
                .with_max_len(Some(6))
        });
        let config_dir = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            TextInput::new(window, cx)
                .with_style(style)
                .with_text("~/.claude")
        });
        // The field the dialog opens on has the keyboard (`autoFocus`).
        let first = if source == Source::Github {
            search.clone()
        } else {
            path.clone()
        };
        first.update(cx, |i, cx| i.focus(window, cx));
        let mut subs = vec![];
        for e in [&owner, &repo_name, &name, &config_dir] {
            subs.push(cx.observe(e, |_, _, cx| cx.notify()));
        }
        subs.push(cx.subscribe(&key, |_, input, e: &InputEvent, cx| {
            if *e == InputEvent::Changed {
                let t = input.read(cx).text();
                let up = t.to_uppercase();
                if up != t {
                    input.update(cx, |i, cx| i.set_text(&up, cx));
                }
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&path, |v, _, e: &InputEvent, cx| match e {
            InputEvent::Changed => {
                v.dir_active = -1;
                v.path_changed(cx);
            }
            InputEvent::Submit(_) => v.dir_enter(cx),
            _ => {}
        }));
        subs.push(cx.subscribe(&search, |v, _, e: &InputEvent, cx| match e {
            InputEvent::Changed => {
                v.repo_active = -1;
                v.search_changed(cx);
            }
            InputEvent::Submit(_) => v.repo_enter(cx),
            _ => {}
        }));
        subs.push(cx.subscribe(&dest, |v, _, e: &InputEvent, cx| {
            if *e == InputEvent::Changed {
                v.dest_custom = true;
                cx.notify();
            }
        }));
        Self {
            app,
            client,
            names,
            profile_name,
            host,
            source,
            path,
            home: None,
            home_given: None,
            asked_dir: String::new(),
            listing: None,
            loaded: None,
            dir_active: -1,
            dir_timer: None,
            create_repo: false,
            visibility: "private",
            owner,
            repo_name,
            search,
            repos: None,
            good: None,
            asked_q: String::new(),
            found: None,
            q_timer: None,
            repo_active: -1,
            repo: None,
            dest,
            dest_custom: false,
            config_ids: vec![],
            config_dir,
            name,
            key,
            busy: false,
            error: None,
            push_failed: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn board(&self, cx: &App) -> Board {
        self.app.read(cx).board.clone()
    }

    // The folder (`DirPicker`).

    /// The folder typed, once typing has paused (120 ms).
    fn path_changed(&mut self, cx: &mut Context<Self>) {
        let value = self.path.read(cx).text();
        let dir = value[..value.rfind('/').map_or(0, |i| i + 1)].to_owned();
        if dir.is_empty() {
            self.dir_timer = None;
            cx.notify();
            return;
        }
        self.dir_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            this.update(cx, |v, cx| {
                v.asked_dir = dir;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The listing of the folder typed (and the host's home folder, which the field starts in).
    fn read_dirs(&mut self, cx: &mut Context<Self>) -> (Option<Rc<DirListing>>, Option<String>) {
        if self.home.as_ref().is_none_or(|(h, _)| *h != self.host) {
            let held = Held::new(
                &self.client,
                &self.host,
                "host.listDirs",
                json!({}),
                Default::default(),
                cx,
            );
            self.home = Some((self.host.clone(), held));
        }
        let (home, home_err) = match self.home.as_ref().map(|(_, h)| h.loaded()) {
            Some(huntaway_widgets::loading::Loaded::Done(v)) => (Some(v), None),
            Some(huntaway_widgets::loading::Loaded::Failed(e)) => (None, Some(e)),
            _ => (None, None),
        };
        if let Some(h) = &home
            && self.home_given.as_deref() != Some(self.host.as_str())
        {
            self.home_given = Some(self.host.clone());
            let p = with_slash(&h.path);
            self.path.update(cx, |i, cx| {
                i.set_text(&p, cx);
                i.select(huntaway_editor::Selection::caret(p.len()), cx);
            });
        }
        let value = self.path.read(cx).text();
        let dir = value[..value.rfind('/').map_or(0, |i| i + 1)].to_owned();
        if !self.asked_dir.is_empty()
            && self
                .listing
                .as_ref()
                .is_none_or(|(a, _)| *a != self.asked_dir)
        {
            let held = Held::new(
                &self.client,
                &self.host,
                "host.listDirs",
                json!({ "path": self.asked_dir }),
                Default::default(),
                cx,
            );
            self.listing = Some((self.asked_dir.clone(), held));
        }
        if let Some((asked, held)) = &self.listing {
            let (read, failed) = match held.loaded() {
                huntaway_widgets::loading::Loaded::Done(v) => (Some(v), None),
                huntaway_widgets::loading::Loaded::Failed(e) => (None, Some(e)),
                _ => (None, None),
            };
            // A folder under ~ is listed as the folder it expands to, and expanded in place.
            let expanded = read
                .as_ref()
                .filter(|_| asked.starts_with('~'))
                .map(|r| with_slash(&r.path));
            if let Some(e) = &expanded
                && *asked == dir
            {
                let typed_after = value[asked.len().min(value.len())..].to_owned();
                let next = format!("{e}{typed_after}");
                if next != value {
                    self.path.update(cx, |i, cx| {
                        i.set_text(&next, cx);
                        i.select(huntaway_editor::Selection::caret(next.len()), cx);
                    });
                }
            }
            let read_dir = expanded.unwrap_or(asked.clone());
            if read.is_some() || failed.is_some() {
                self.loaded = Some((read_dir, read, failed));
            }
        }
        if dir.is_empty() {
            return (None, home_err);
        }
        match &self.loaded {
            Some((d, l, e)) if *d == dir => (l.clone(), e.clone()),
            _ => (None, None),
        }
    }

    fn dir_matches(
        listing: Option<&DirListing>,
        prefix: &str,
    ) -> Vec<huntaway_protocol::contracts::DirEntry> {
        let lower = prefix.to_lowercase();
        listing
            .map(|l| {
                l.entries
                    .iter()
                    .filter(|e| {
                        (!e.hidden || prefix.starts_with('.'))
                            && e.name.to_lowercase().starts_with(&lower)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn pick_dir(&mut self, path: &str, cx: &mut Context<Self>) {
        let p = with_slash(path);
        self.path.update(cx, |i, cx| {
            i.set_text(&p, cx);
            i.select(huntaway_editor::Selection::caret(p.len()), cx);
        });
    }

    fn dir_enter(&mut self, cx: &mut Context<Self>) {
        let value = self.path.read(cx).text();
        let prefix = value[value.rfind('/').map_or(0, |i| i + 1)..].to_owned();
        let listing = self.loaded.as_ref().and_then(|(_, l, _)| l.clone());
        let matches = Self::dir_matches(listing.as_deref(), &prefix);
        let chosen = if self.dir_active >= 0 {
            matches.get(self.dir_active as usize).cloned()
        } else {
            listing
                .as_ref()
                .and_then(|l| l.entries.iter().find(|e| e.name == prefix).cloned())
        };
        if let Some(c) = chosen {
            self.pick_dir(&c.path, cx);
        }
    }

    fn dir_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        let value = self.path.read(cx).text();
        let slash = value.rfind('/').map_or(0, |i| i + 1);
        let (dir, prefix) = (value[..slash].to_owned(), value[slash..].to_owned());
        let listing = self.loaded.as_ref().and_then(|(_, l, _)| l.clone());
        let matches = Self::dir_matches(listing.as_deref(), &prefix);
        let n = matches.len() as isize;
        match key {
            "down" | "up" if n > 0 => {
                let a = self.dir_active;
                self.dir_active = if key == "down" {
                    (a + 1) % n
                } else if a <= 0 {
                    n - 1
                } else {
                    a - 1
                };
                cx.notify();
                true
            }
            "tab" if !shift && (self.dir_active >= 0 || (!prefix.is_empty() && n > 0)) => {
                let chosen = if self.dir_active >= 0 {
                    matches.get(self.dir_active as usize).cloned()
                } else if n == 1 {
                    matches.first().cloned()
                } else {
                    None
                };
                match chosen {
                    Some(c) => self.pick_dir(&c.path, cx),
                    None => {
                        let names: Vec<&str> = matches.iter().map(|m| m.name.as_str()).collect();
                        let mut common = names.first().copied().unwrap_or("").to_owned();
                        for n in &names {
                            while !n.starts_with(common.as_str()) {
                                common.pop();
                            }
                        }
                        if common.len() >= prefix.len() {
                            let next = format!("{dir}{common}");
                            self.path.update(cx, |i, cx| {
                                i.set_text(&next, cx);
                                i.select(huntaway_editor::Selection::caret(next.len()), cx);
                            });
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    // GitHub (`GithubRepoPicker`).

    /// The search waits for a pause in typing (400 ms): the search API has a low rate limit.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let q = self.search.read(cx).text().trim().to_owned();
        if q.is_empty() {
            self.q_timer = None;
            cx.notify();
            return;
        }
        self.q_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            this.update(cx, |v, cx| {
                v.asked_q = q;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn account(&self, cx: &App) -> Option<String> {
        let board = self.board(cx);
        board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.name == self.profile_name)
            .and_then(|p| p.github_account.clone())
            .filter(|a| !a.is_empty())
    }

    /// The repositories offered: one typed, then those listed that match, then what the search found.
    fn repo_options(&mut self, cx: &mut Context<Self>) -> Offered {
        let account = self.account(cx);
        let source = format!("{}\n{}", self.host, account.clone().unwrap_or_default());
        if self.repos.as_ref().is_none_or(|(s, _)| *s != source) {
            let held = Held::new(
                &self.client,
                &self.host,
                "profiles.githubRepos",
                json!({ "account": account }),
                Default::default(),
                cx,
            );
            self.repos = Some((source.clone(), held));
        }
        let (read, list_failed) = match self.repos.as_ref().map(|(_, h)| h.loaded()) {
            Some(huntaway_widgets::loading::Loaded::Done(v)) => (Some(v), None),
            Some(huntaway_widgets::loading::Loaded::Failed(e)) => (None, Some(e)),
            _ => (None, None),
        };
        if let Some(r) = read.as_ref().filter(|r| r.error.is_none()) {
            self.good = Some((source.clone(), r.clone()));
        }
        let kept = self
            .good
            .as_ref()
            .filter(|(s, _)| *s == source)
            .map(|(_, l)| l.clone());
        let shown = match (&read, &kept) {
            (Some(r), Some(k)) if r.error.is_some() => Some(k.clone()),
            (Some(r), _) => Some(r.clone()),
            (None, k) => k.clone(),
        };
        let q = self.search.read(cx).text().trim().to_owned();
        if !self.asked_q.is_empty() && self.found.as_ref().is_none_or(|(a, _)| *a != self.asked_q) {
            let held = Held::new(
                &self.client,
                &self.host,
                "profiles.githubRepos",
                json!({ "account": account, "q": self.asked_q }),
                Default::default(),
                cx,
            );
            self.found = Some((self.asked_q.clone(), held));
        }
        let searched = (!q.is_empty() && self.asked_q == q)
            .then(|| {
                self.found
                    .as_ref()
                    .filter(|(a, _)| *a == q)
                    .map(|(_, h)| h.loaded())
            })
            .flatten();
        let (found, search_err) = match searched {
            Some(huntaway_widgets::loading::Loaded::Done(v)) => (Some(v), None),
            Some(huntaway_widgets::loading::Loaded::Failed(e)) => (None, Some(e)),
            _ => (None, None),
        };
        let search_done = found.is_some() || search_err.is_some();
        let listed = shown.as_ref().map(|l| l.repos.clone()).unwrap_or_default();
        let mut repos = if q.is_empty() {
            listed
        } else {
            filter_repos(&listed, &q)
        };
        if !q.is_empty()
            && let Some(f) = &found
        {
            for r in &f.repos {
                if !repos
                    .iter()
                    .any(|x| x.full_name.eq_ignore_ascii_case(&r.full_name))
                {
                    repos.push(r.clone());
                }
            }
        }
        let mut options: Vec<RepoChoice> = vec![];
        if let Some(t) = repo_from_input(&q)
            && !repos.iter().any(|r| r.full_name.eq_ignore_ascii_case(&t))
        {
            let name = t.split('/').nth(1).unwrap_or(&t).to_owned();
            options.push(RepoChoice {
                full_name: t,
                name,
                listed: None,
            });
        }
        options.extend(repos.into_iter().map(|r| RepoChoice {
            full_name: r.full_name.clone(),
            name: r.name.clone(),
            listed: Some(r),
        }));
        let search_error = search_err.or_else(|| found.as_ref().and_then(|f| f.error.clone()));
        let list_error = list_failed.or_else(|| shown.as_ref().and_then(|l| l.error.clone()));
        (
            options,
            shown,
            list_error,
            search_done,
            search_error,
            !q.is_empty(),
        )
    }

    fn pick_repo(&mut self, r: RepoChoice, cx: &mut Context<Self>) {
        self.repo = Some(r);
        self.dest_custom = false;
        self.error = None;
        cx.notify();
    }

    fn repo_enter(&mut self, cx: &mut Context<Self>) {
        let (options, ..) = self.repo_options(cx);
        if (self.repo_active >= 0 || options.len() == 1)
            && let Some(c) = options.get(self.repo_active.max(0) as usize).cloned()
        {
            self.pick_repo(c, cx);
        }
    }

    fn repo_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let (options, ..) = self.repo_options(cx);
        let n = options.len() as isize;
        if (key == "down" || key == "up") && n > 0 {
            let a = self.repo_active;
            self.repo_active = if key == "down" {
                (a + 1) % n
            } else if a <= 0 {
                n - 1
            } else {
                a - 1
            };
            cx.notify();
            return true;
        }
        false
    }

    // Adding it.

    fn clone_dir(&self, cx: &App) -> String {
        let board = self.board(cx);
        board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.name == self.profile_name)
            .and_then(|p| p.clone_dir.clone())
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| default_clone_dir(&self.profile_name))
    }

    fn clone_path_now(&self, cx: &App) -> String {
        match &self.repo {
            None => String::new(),
            Some(_) if self.dest_custom => self.dest.read(cx).text(),
            Some(r) => clone_path(&self.clone_dir(cx), &r.name),
        }
    }

    /// Whether the tab shown says what to add, and it isn't being added already: its own fields alone, so the GitHub
    /// tab never adds the Folder tab's folder.
    fn filled(&self, cx: &App) -> bool {
        if self.busy {
            return false;
        }
        if self.source == Source::Github {
            return self.repo.is_some() && !self.clone_path_now(cx).trim().is_empty();
        }
        let path = self.path.read(cx).text();
        let named = !self.repo_name.read(cx).text().trim().is_empty()
            || last_part(&path).is_some_and(|n| !n.is_empty());
        !path.is_empty() && (named || !self.create_repo)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let board = self.board(cx);
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.name == self.profile_name);
        let profile_id = profile.map(|p| p.id.clone());
        let host_configs: Vec<String> = board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *self.host)
            .map(|c| c.id.clone())
            .collect();
        let picked: Vec<String> = self
            .config_ids
            .iter()
            .filter(|id| host_configs.contains(id))
            .cloned()
            .collect();
        let config_dir = self.config_dir.read(cx).text().trim().to_owned();
        let can_make = !self.profile_name.trim().is_empty()
            && if host_configs.is_empty() {
                !config_dir.is_empty()
            } else {
                !picked.is_empty()
            };
        if (profile_id.is_none() && !can_make) || !self.filled(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let name = self.name.read(cx).text();
        let key = self.key.read(cx).text();
        let path = self.path.read(cx).text();
        let from_github = self.source == Source::Github;
        let repo = self.repo.clone();
        let clone_to = self.clone_path_now(cx).trim().to_owned();
        let creating = !from_github && self.create_repo;
        let visibility = self.visibility;
        let owner = self.owner.read(cx).text().trim().to_owned();
        let repo_name = self.repo_name.read(cx).text().trim().to_owned();
        let (client, host, profile_name) = (
            self.client.clone(),
            self.host.clone(),
            self.profile_name.clone(),
        );
        let pick_configs = !host_configs.is_empty();
        let app = self.app.clone();
        // Detached, so a clone goes on once the dialog is closed; a closed dialog does nothing with the answer.
        cx.spawn(async move |this, cx| {
            let fail = |e: huntaway_client::wire::CallError| crate::task::model::error_text(&e).unwrap_or_else(|| "It was interrupted.".into());
            let made: Result<(Value, Option<Value>), String> = async {
                let pid = match profile_id {
                    Some(p) => p,
                    None => {
                        let ids: Vec<String> = if pick_configs {
                            picked
                        } else {
                            let c = client
                                .mutate(&host, "configs.create", json!({ "config": { "name": profile_name, "config_dir": config_dir } }))
                                .await
                                .map_err(fail)?;
                            vec![c["id"].as_str().unwrap_or_default().to_owned()]
                        };
                        let p = client
                            .mutate(&host, "profiles.create", json!({ "profile": { "name": profile_name, "claude_config_ids": ids } }))
                            .await
                            .map_err(fail)?;
                        p["id"].as_str().unwrap_or_default().to_owned()
                    }
                };
                let mut fields = Map::new();
                fields.insert("profile_id".into(), json!(pid));
                if from_github && let Some(r) = &repo {
                    fields.insert("repo".into(), json!(r.full_name));
                    fields.insert("repo_path".into(), json!(clone_to));
                    fields.insert("name".into(), json!(name));
                    if !key.is_empty() {
                        fields.insert("key".into(), json!(key));
                    }
                    let p = client.mutate(&host, "projects.clone", json!({ "clone": fields })).await.map_err(fail)?;
                    return Ok((p, None));
                }
                fields.insert("repo_path".into(), json!(path));
                if creating {
                    fields.insert("visibility".into(), json!(visibility));
                    if !repo_name.is_empty() {
                        fields.insert("repo_name".into(), json!(repo_name));
                    }
                    if !owner.is_empty() {
                        fields.insert("owner".into(), json!(owner));
                    }
                    fields.insert("name".into(), json!(name));
                    if !key.is_empty() {
                        fields.insert("key".into(), json!(key));
                    }
                    let r = client.mutate(&host, "projects.createOnGithub", json!({ "project": fields })).await.map_err(fail)?;
                    return Ok((r["project"].clone(), Some(r["github"].clone())));
                }
                fields.insert("name".into(), json!(name));
                if !key.is_empty() {
                    fields.insert("key".into(), json!(key));
                }
                let p = client.mutate(&host, "projects.create", json!({ "project": fields })).await.map_err(fail)?;
                Ok((p, None))
            }
            .await;
            this.update(cx, |v, cx| {
                v.busy = false;
                let open = dialog().is_some_and(|d| d == cx.entity());
                match made {
                    Err(e) => v.error = Some(e),
                    Ok(_) if !open => {}
                    Ok((p, github)) => {
                        let id = p["id"].as_str().unwrap_or_default().to_owned();
                        if let Some(g) = github.filter(|g| g["push_error"].is_string()) {
                            v.push_failed = Some(PushFailed {
                                project_id: id,
                                repo: g["full_name"].as_str().unwrap_or_default().to_owned(),
                                path: p["repo_path"].as_str().unwrap_or_default().to_owned(),
                                error: g["push_error"].as_str().unwrap_or_default().to_owned(),
                            });
                        } else {
                            close(&app, cx);
                            app.read(cx).router.go(&Route::Board { project_id: id });
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Gives `input` the placeholder `p`, unless it has it already (it draws again when it changes).
fn set_placeholder(input: &Entity<TextInput>, p: String, cx: &mut App) {
    if input.read(cx).placeholder() != p.as_str() {
        input.update(cx, |i, cx| i.set_placeholder(p, cx));
    }
}

/// A row of radios (`role="radiogroup"`): each a button-like radio with its icon and label.
fn radios(
    label: &'static str,
    items: Vec<(
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
    )>,
    picked: &str,
    on: impl Fn(&'static str, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on = Rc::new(on);
    div()
        .flex()
        .w_auto()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .p(px(2.))
        .children(items.into_iter().map(|(id, i, text, hint)| {
            let lit = picked == id;
            let on = on.clone();
            let color = if lit { theme::fg() } else { theme::muted() };
            let mut node = Node::new(Role::Button)
                .attr("role", "radio")
                .checked(lit)
                .text(text);
            if let Some(h) = hint {
                node = node.title(h);
            }
            div()
                .id(SharedString::from(format!("radio-{id}")))
                .map(huntaway_widgets::focus::button)
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .px(px(10.))
                .py(px(4.))
                .text_px(12.)
                .text_color(color)
                .cursor_pointer()
                .when(lit, |d| d.bg(theme::raised()))
                .when(!lit, |d| d.hover(|s| s.text_color(theme::fg())))
                .when_some(hint, |d, h| d.tooltip(huntaway_widgets::tooltip::text(h)))
                .on_click(move |_, window, cx| on(id, window, cx))
                .child(crate::parts::icon(i, 12., color))
                .child(text)
                .a11y(node)
        }))
        .a11y(
            Node::new(Role::Generic)
                .attr("role", "radiogroup")
                .name(label),
        )
        .into_any_element()
}

impl Render for NewProject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let app = self.app.clone();
        if let Some(pf) = &self.push_failed {
            let (app2, pid) = (app.clone(), pf.project_id.clone());
            let close_app = app.clone();
            return Modal::new("new-project-pushed", huntaway_a11y::text("Project added, but not pushed"), move |_, cx| {
                close(&close_app, cx)
            })
            .max_width(576.)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .text_px(13.)
                    .child(
                        div()
                            .child(huntaway_a11y::text("Created "))
                            .child(div().mono().child(huntaway_a11y::text(pf.repo.clone())))
                            .child(huntaway_a11y::text(" on GitHub and added the project, but its commits weren't pushed:")),
                    )
                    .child(
                        div()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(alpha(tw::red_500(), 0.4))
                            .bg(alpha(tw::red_500(), 0.1))
                            .p(px(8.))
                            .text_tw_xs()
                            .text_color(tw::red_300())
                            .child(huntaway_a11y::text(pf.error.clone()))
                            .a11y(Node::new(Role::Alert)),
                    )
                    .child(
                        div()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("The repository on GitHub is empty. Once that's sorted out, push it from "))
                            .child(div().mono().child(huntaway_a11y::text(pf.path.clone())))
                            .child(huntaway_a11y::text(" with "))
                            .child(div().mono().child(huntaway_a11y::text("git push -u origin HEAD")))
                            .child(huntaway_a11y::text(".")),
                    )
                    .child(
                        modal_footer().child(
                            div().flex().justify_end().child(
                                Button::new("open-pushed")
                                    .primary()
                                    .label("Open project")
                                    .on_click(move |_, _, cx| {
                                        close(&app2, cx);
                                        app2.read(cx).router.go(&Route::Board { project_id: pid.clone() });
                                    }),
                            ),
                        ),
                    ),
            )
            .into_any_element();
        }

        let board = self.board(cx);
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.name == self.profile_name)
            .cloned();
        let host_configs: Vec<_> = board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *self.host)
            .cloned()
            .collect();
        let picked: Vec<String> = self
            .config_ids
            .iter()
            .filter(|id| host_configs.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        let config_dir = self.config_dir.read(cx).text();
        let can_make = !self.profile_name.trim().is_empty()
            && if host_configs.is_empty() {
                !config_dir.trim().is_empty()
            } else {
                !picked.is_empty()
            };
        let ready = profile.is_some() || can_make;
        let from_github = self.source == Source::Github;
        let path = self.path.read(cx).text();
        let folder_name = last_part(&path).unwrap_or_default();
        let creating = !from_github && self.create_repo;
        let clone_now = self.clone_path_now(cx);
        // The clone path follows the profile's clone folder until it's changed here.
        if self.repo.is_some() && !self.dest_custom && self.dest.read(cx).text() != clone_now {
            let c = clone_now.clone();
            self.dest.update(cx, |i, cx| i.set_text(&c, cx));
            self.dest_custom = false;
        }
        let name_placeholder = last_part(if from_github { &clone_now } else { &path })
            .unwrap_or_else(|| "Project".into());
        set_placeholder(&self.name, name_placeholder, cx);
        let owner_placeholder = profile
            .as_ref()
            .and_then(|p| p.github_account.clone())
            .and_then(|a| a.rsplit('/').next().map(str::to_owned))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "your account".into());
        set_placeholder(&self.owner, owner_placeholder, cx);
        let rn_placeholder = if folder_name.is_empty() {
            "name".to_string()
        } else {
            folder_name.clone()
        };
        set_placeholder(&self.repo_name, rn_placeholder, cx);

        let mut body = div().flex().flex_col().gap(px(16.));
        {
            let w = this.clone();
            body = body.child(radios(
                "Add it from",
                vec![
                    (
                        "folder",
                        "folder",
                        "Folder",
                        Some("A folder on the host: a repository, or a new folder"),
                    ),
                    (
                        "github",
                        "github",
                        "GitHub",
                        Some("Clone one of the GitHub repositories gh can reach on the host"),
                    ),
                ],
                if from_github { "github" } else { "folder" },
                move |id, window, cx| {
                    w.update(cx, |v, cx| {
                        v.source = if id == "github" {
                            Source::Github
                        } else {
                            Source::Folder
                        };
                        // The picker's field takes the keys as it shows (`autoFocus`).
                        let field = if id == "github" {
                            v.search.clone()
                        } else {
                            v.path.clone()
                        };
                        field.update(cx, |i, cx| i.focus(window, cx));
                        v.app.read(cx).store.set_raw(SOURCE_KEY, Some(id));
                        v.error = None;
                        cx.notify();
                    })
                    .ok();
                },
            ));
        }
        // A host and a profile to pick, where there's a choice.
        let hosts: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| h.connected && h.agents != Some(false))
            .cloned()
            .collect();
        if hosts.len() > 1 {
            let w = this.clone();
            body = body.child(
                Field::new("Host")
                    .hint(huntaway_a11y::text(
                        "The machine the repository is on. Its agents run there.",
                    ))
                    .child(
                        Select::new(
                            "new-project-host",
                            self.host.clone(),
                            hosts
                                .iter()
                                .map(|h| SelectOption::new(h.id.clone(), h.name.clone()))
                                .collect(),
                        )
                        .w_full()
                        .on_change(move |v, _, cx| {
                            let v = v.to_string();
                            w.update(cx, |p, cx| {
                                p.host = v;
                                p.config_ids.clear();
                                p.path.update(cx, |i, cx| i.set_text("", cx));
                                p.repo = None;
                                p.dest_custom = false;
                                p.error = None;
                                cx.notify();
                            })
                            .ok();
                        }),
                    ),
            );
        }
        if self.names.len() > 1 {
            let w = this.clone();
            body = body.child(
                Field::new("Profile")
                    .hint(huntaway_a11y::text(
                        "The Claude profile the project's agents run under.",
                    ))
                    .child(
                        Select::new(
                            "new-project-profile",
                            self.profile_name.clone(),
                            self.names
                                .iter()
                                .map(|n| SelectOption::new(n.clone(), n.clone()))
                                .collect(),
                        )
                        .w_full()
                        .on_change(move |v, _, cx| {
                            let v = v.to_string();
                            w.update(cx, |p, cx| {
                                p.profile_name = v;
                                cx.notify();
                            })
                            .ok();
                        }),
                    ),
            );
        }
        if from_github {
            body = body.child(self.github_picker(&profile, window, cx));
            if let Some(r) = self.repo.clone() {
                let pname = self.profile_name.clone();
                let dir = self.clone_dir(cx);
                body = body.child(
                    Field::new(format!("Clone {} into", r.full_name))
                        .hint(
                            div()
                                .child(huntaway_a11y::text(format!(
                                    "A new folder, or an empty one. A clone of it that's there already is added as it is. {pname}'s repositories go in "
                                )))
                                .child(div().mono().child(huntaway_a11y::text(dir)))
                                .child(huntaway_a11y::text(" (Settings → Profiles).")),
                        )
                        .child(self.dest.clone()),
                );
            }
        } else {
            body = body.child(Field::new("Repository folder").child(self.dir_picker(cx)));
            let w = this.clone();
            let create = self.create_repo;
            let mut box_ = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.5))
                .p(px(12.))
                .child(
                    div()
                        .id("create-repo")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_px(13.)
                        .cursor_pointer()
                        .on_click({
                            let w = w.clone();
                            move |_, _, cx| {
                                w.update(cx, |v, cx| {
                                    v.create_repo = !create;
                                    cx.notify();
                                })
                                .ok();
                            }
                        })
                        .child(Checkbox::new("create-repo-box", create).on_change({
                            let w = w.clone();
                            move |on, _, cx| {
                                w.update(cx, |v, cx| {
                                    v.create_repo = on;
                                    cx.notify();
                                })
                                .ok();
                            }
                        }))
                        .child(huntaway_a11y::text("Create a GitHub repository for it"))
                        .a11y(Node::new(Role::Label)),
                );
            if creating {
                let w2 = w.clone();
                box_ = box_
                    .child(radios(
                        "Visibility",
                        vec![("private", "lock", "Private", None), ("public", "globe", "Public", None)],
                        self.visibility,
                        move |id, _, cx| {
                            w2.update(cx, |v, cx| {
                                v.visibility = id;
                                cx.notify();
                            })
                            .ok();
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Field::new("Owner")
                                        .hint(huntaway_a11y::text("An organization, or leave empty for the profile's GitHub account."))
                                        .child(self.owner.clone()),
                                ),
                            )
                            .child(div().flex_1().min_w_0().child(Field::new("Repository name").child(self.repo_name.clone()))),
                    );
            }
            body = body.child(box_);
        }
        if profile.is_none() {
            if host_configs.is_empty() {
                body = body.child(
                    Field::new(format!(
                        "Claude config directory for \"{}\" on this host",
                        self.profile_name
                    ))
                    .hint(huntaway_a11y::text(
                        "This host has no such profile yet; it's created with this directory.",
                    ))
                    .child(self.config_dir.clone()),
                );
            } else {
                let mut list = div().flex().flex_col().gap(px(6.));
                for c in &host_configs {
                    let (id, on, w) = (c.id.clone(), self.config_ids.contains(&c.id), this.clone());
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("config-{}", c.id)))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_px(13.)
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                w.update(cx, |v, cx| {
                                    if !v.config_ids.contains(&id) {
                                        v.config_ids.push(id);
                                    } else {
                                        v.config_ids.retain(|x| *x != id);
                                    }
                                    cx.notify();
                                })
                                .ok();
                            })
                            .child(Checkbox::new(
                                SharedString::from(format!("config-box-{}", c.id)),
                                on,
                            ))
                            .child(huntaway_a11y::text(c.name.clone()))
                            .a11y(Node::new(Role::Label)),
                    );
                }
                body = body.child(
                    Field::new(format!(
                        "Configs for \"{}\" on this host",
                        self.profile_name
                    ))
                    .hint(huntaway_a11y::text(
                        "This host has no such profile yet; it's created with these configs.",
                    ))
                    .child(list),
                );
            }
        }
        body = body.child(
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Field::new("Name").child(self.name.clone())),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex_none()
                        .child(Field::new("Key").child(self.key.clone())),
                ),
        );

        let can_submit = ready && self.filled(cx);
        let label = if from_github {
            if self.busy {
                "Cloning…".to_string()
            } else {
                "Clone and add project".to_string()
            }
        } else if creating {
            if self.busy {
                "Creating…".to_string()
            } else {
                format!("Create {} repository and add project", self.visibility)
            }
        } else {
            "Add project".to_string()
        };
        let (w_cancel, w_submit) = (app.clone(), this.clone());
        let footer = modal_footer()
            .flex()
            .flex_col()
            .gap(px(16.))
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .text_tw_xs()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e)),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("new-project-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(move |_, _, cx| close(&w_cancel, cx)),
                    )
                    .child(
                        Button::new("new-project-submit")
                            .primary()
                            .disabled(!can_submit)
                            .when(self.busy && (from_github || creating), |b| {
                                b.icon(Icon::Loader2, 13.)
                            })
                            .label(label)
                            .on_click(move |_, window, cx| {
                                w_submit
                                    .update(cx, |v, cx| {
                                        window.focus(&v.focus, cx);
                                        v.submit(cx)
                                    })
                                    .ok();
                            }),
                    ),
            );
        let w_close = app.clone();
        Modal::new(
            "new-project",
            huntaway_a11y::text("Add project"),
            move |_, cx| close(&w_close, cx),
        )
        .max_width(576.)
        .child(div().track_focus(&self.focus).child(body.child(footer)))
        .into_any_element()
    }
}

impl NewProject {
    /// `DirPicker`: the field, the folder's subfolders matching what's typed after its last `/`, and what it is.
    fn dir_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (listing, err) = self.read_dirs(cx);
        let value = self.path.read(cx).text();
        let slash = value.rfind('/').map_or(0, |i| i + 1);
        let (dir, prefix) = (&value[..slash], &value[slash..]);
        let matches = Self::dir_matches(listing.as_deref(), prefix);
        let exact = listing
            .as_ref()
            .and_then(|l| l.entries.iter().find(|e| e.name == prefix).cloned());
        let this = cx.entity().downgrade();
        let mut list = div()
            .id("dir-list")
            .h(px(224.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::bg(), 0.6));
        let row = |id: SharedString, active: bool| {
            div()
                .id(id)
                .flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .text_px(12.5)
                .cursor_pointer()
                .when(active, |d| d.bg(white(0.07)))
                .hover(|s| s.bg(white(0.04)))
        };
        if let Some(parent) = listing
            .as_ref()
            .and_then(|l| l.parent.clone())
            .filter(|_| prefix.is_empty())
        {
            let w = this.clone();
            list = list.child(
                row("dir-parent".into(), false)
                    .text_color(theme::muted())
                    .on_click(move |_, _, cx| {
                        let p = parent.clone();
                        w.update(cx, |v, cx| v.pick_dir(&p, cx)).ok();
                    })
                    .child(icon(Icon::ArrowUp, 13., theme::muted()))
                    .child("..")
                    .a11y(huntaway_a11y::button("..")),
            );
        }
        for (i, e) in matches.iter().enumerate() {
            let (w, p) = (this.clone(), e.path.clone());
            list = list.child(
                row(
                    SharedString::from(format!("dir-{}", e.path)),
                    i as isize == self.dir_active,
                )
                .on_click(move |_, _, cx| {
                    let p = p.clone();
                    w.update(cx, |v, cx| v.pick_dir(&p, cx)).ok();
                })
                .child(if e.is_git {
                    icon(Icon::FolderGit2, 13., theme::accent())
                } else {
                    icon(Icon::Folder, 13., theme::faint())
                })
                .child(
                    div()
                        .text_color(if e.is_git {
                            theme::fg()
                        } else {
                            theme::muted()
                        })
                        .child(e.name.clone()),
                )
                .a11y(huntaway_a11y::button(e.name.clone()).attr("data-index", i.to_string())),
            );
        }
        if let Some(e) = &err {
            list = list.child(
                div()
                    .p(px(12.))
                    .text_px(12.)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e.clone())),
            );
        }
        if !value.is_empty() && dir.is_empty() {
            list = list.child(
                div()
                    .p(px(12.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(
                        "Enter an absolute path, or start with ~/",
                    )),
            );
        }
        let status = listing
            .as_ref()
            .filter(|_| prefix != "." && prefix != "..")
            .map(|l| {
                let target_git = if prefix.is_empty() {
                    l.exists.then_some(l.is_git)
                } else {
                    exact.as_ref().map(|e| e.is_git)
                };
                match target_git {
                    Some(true) => "✓ Git repository. Tasks can use worktrees.",
                    Some(false) => "Not a git repository. Worktrees are disabled.",
                    None if !matches.is_empty() => {
                        "Tab to complete, or keep typing to name a new folder."
                    }
                    None => "New folder. It's created when you add the project.",
                }
            });
        let w = this.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .capture_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
                        let k = e.keystroke.key.clone();
                        let shift = e.keystroke.modifiers.shift;
                        if matches!(k.as_str(), "down" | "up" | "tab")
                            && w.update(cx, |v, cx| v.dir_key(&k, shift, cx))
                                .unwrap_or(false)
                        {
                            cx.stop_propagation();
                        }
                    })
                    .child(self.path.clone()),
            )
            .child(list)
            .children(status.map(|s| {
                div()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(s))
            }))
            .into_any_element()
    }

    /// `GithubRepoPicker`: the search field, the repositories, and what they are.
    fn github_picker(
        &mut self,
        profile: &Option<huntaway_client::board::HostItem<huntaway_protocol::contracts::Profile>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (options, list, list_error, search_done, search_error, typed) = self.repo_options(cx);
        let whose = match profile
            .as_ref()
            .and_then(|p| p.github_account.clone())
            .filter(|a| !a.is_empty())
        {
            Some(_) => format!("{}'s GitHub account", self.profile_name),
            None => "gh's active account".into(),
        };
        let account = list
            .as_ref()
            .and_then(|l| l.account.clone())
            .or_else(|| self.account(cx));
        let now = huntaway_widgets::time::now_ms();
        let this = cx.entity().downgrade();
        let mut listbox = div()
            .id("repo-list")
            .h(px(224.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::bg(), 0.6))
            .child(huntaway_a11y::open(
                Node::new(Role::ListBox).name("Repositories"),
            ));
        for (i, r) in options.iter().enumerate() {
            let picked = self
                .repo
                .as_ref()
                .is_some_and(|x| x.full_name.eq_ignore_ascii_case(&r.full_name));
            let active = i as isize == self.repo_active;
            let owner = r.full_name.split('/').next().unwrap_or("").to_owned();
            let (w, choice) = (this.clone(), r.clone());
            let listed = r.listed.clone();
            let title = listed
                .as_ref()
                .and_then(|l| l.description.clone())
                .unwrap_or(r.full_name.clone());
            listbox = listbox.child(
                div()
                    .id(SharedString::from(format!("repo-{}", r.full_name)))
                    .map(huntaway_widgets::focus::button)
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.5)
                    .cursor_pointer()
                    .when(active, |d| d.bg(white(0.07)))
                    .when(picked, |d| d.bg(alpha(theme::accent(), 0.1)))
                    .hover(|s| s.bg(white(0.04)))
                    .tooltip(huntaway_widgets::tooltip::text(title.clone()))
                    .on_click(move |_, _, cx| {
                        let c = choice.clone();
                        w.update(cx, |v, cx| v.pick_repo(c, cx)).ok();
                    })
                    .child(if picked {
                        icon(Icon::Check, 13., theme::accent()).into_any_element()
                    } else if listed.as_ref().is_some_and(|l| l.private) {
                        icon(Icon::Lock, 13., theme::faint()).into_any_element()
                    } else {
                        huntaway_widgets::agent::github_mark(13., theme::faint()).into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when(listed.is_none(), |d| {
                                d.child(
                                    div()
                                        .text_color(theme::muted())
                                        .child(huntaway_a11y::text("Clone ")),
                                )
                            })
                            .child(
                                div()
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(format!("{owner}/"))),
                            )
                            .child(
                                div()
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(r.name.clone())),
                            )
                            .when_some(
                                listed.as_ref().and_then(|l| l.description.clone()),
                                |d, desc| {
                                    d.child(
                                        div()
                                            .ml(px(8.))
                                            .text_color(theme::faint())
                                            .child(huntaway_a11y::text(desc)),
                                    )
                                },
                            ),
                    )
                    .when(listed.as_ref().is_some_and(|l| l.fork), |d| {
                        d.child(icon(Icon::GitFork, 12., theme::faint()))
                    })
                    .when(listed.as_ref().is_some_and(|l| l.archived), |d| {
                        d.child(icon(Icon::Archive, 12., theme::faint()))
                    })
                    .when_some(
                        listed.as_ref().and_then(|l| l.pushed_at.clone()),
                        |d, at| {
                            d.child(
                                div()
                                    .w(px(64.))
                                    .flex_none()
                                    .flex()
                                    .justify_end()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(
                                        crate::data::parse_time(&at)
                                            .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                                            .unwrap_or_default(),
                                    )),
                            )
                        },
                    )
                    .a11y(
                        Node::new(Role::Option)
                            .selected(picked)
                            .title(title)
                            .attr("data-repo", r.full_name.clone())
                            .attr("data-active", active.to_string())
                            .attr("data-index", i.to_string()),
                    ),
            );
        }
        if list.is_none() || (typed && !search_done) {
            listbox = listbox.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_widgets::loading::spinner(12., theme::faint()))
                    .child(huntaway_a11y::text(if list.is_some() {
                        "Searching its organizations…"
                    } else {
                        "Asking gh for the repositories…"
                    })),
            );
        }
        if let Some(e) = &list_error {
            listbox = listbox.child(
                div()
                    .p(px(12.))
                    .text_px(12.)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(format!(
                        "gh couldn't list the repositories: {e}"
                    ))),
            );
        }
        listbox = listbox.child(huntaway_a11y::close());
        let status = if list.is_some() && list_error.is_none() && !typed {
            format!(
                "As {} ({whose}): the repositories it owns, collaborates on or contributed to, most recently pushed first. Typing searches its organizations' too.",
                account.unwrap_or_else(|| "?".into())
            )
        } else if typed && list_error.is_none() && search_error.is_some() {
            format!(
                "Searching its organizations failed: {}",
                search_error.unwrap_or_default()
            )
        } else if typed && search_done && options.is_empty() {
            "Nothing found. Type OWNER/REPO, or paste a GitHub URL, to clone any repository.".into()
        } else {
            String::new()
        };
        let w = this.clone();
        Field::new("Repository")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .capture_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
                                let k = e.keystroke.key.clone();
                                if matches!(k.as_str(), "down" | "up")
                                    && w.update(cx, |v, cx| v.repo_key(&k, cx)).unwrap_or(false)
                                {
                                    cx.stop_propagation();
                                }
                            })
                            .child(self.search.clone()),
                    )
                    .child(listbox)
                    .when(!status.is_empty(), |d| {
                        d.child(
                            div()
                                .text_px(11.5)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(status)),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_read_from_what_is_typed() {
        assert_eq!(repo_from_input("o/r").as_deref(), Some("o/r"));
        assert_eq!(
            repo_from_input("https://github.com/someone/else/tree/main").as_deref(),
            Some("someone/else")
        );
        assert_eq!(
            repo_from_input("git@github.com:o/r.git").as_deref(),
            Some("o/r")
        );
        assert_eq!(repo_from_input("taken"), None);
        assert_eq!(repo_from_input("İİİ/https://github.com/é"), None);
        assert_eq!(repo_from_input("o/.."), None);
        assert_eq!(default_clone_dir("Default"), "~/Default");
        assert_eq!(clone_path("/x/", "r"), "/x/r");
    }
}
