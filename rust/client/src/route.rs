//! The board's routes (apps/web/src/router.ts and state/route.ts): a path parsed into a [`Route`] and back, the task
//! panel and dialog in the query, and the page's location as an [`Observable`] over a [`History`]: the browser's
//! (rust/web, over `history.pushState` and `popstate`) or, natively, a stack of its own ([`MemoryHistory`]).

use std::cell::RefCell;
use std::rc::Rc;

use crate::observable::Observable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Home,
    Profile {
        profile: String,
    },
    /// The profile's assistant, full width.
    Assistant {
        profile: String,
    },
    Board {
        project_id: String,
    },
    /// A project's Learn page, or one subject's page; `guide` the page of the subject's guide ("" for its first).
    Learn {
        project_id: String,
        subject: Option<String>,
        guide: Option<String>,
    },
    /// HE-148: a project's generated images.
    Images {
        project_id: String,
    },
    /// A profile's Learn page, or one of its subjects' pages.
    ProfileLearn {
        profile: String,
        subject: Option<String>,
        guide: Option<String>,
    },
    Group {
        host_id: String,
        group: String,
    },
    /// `tab` is the section of the settings open, the first one when it's missing.
    ProjectSettings {
        project_id: String,
        tab: Option<String>,
    },
    Task {
        task_id: String,
    },
    Settings {
        tab: Option<String>,
    },
    /// Analytics, of a profile (by name) or of every profile.
    Analytics {
        profile: Option<String>,
    },
    /// A page of the guide, its first when `page` is missing.
    Guide {
        page: Option<String>,
    },
    Host {
        host_id: String,
    },
    /// A plugin's page, `/<plugin id>/<path>`.
    Plugin {
        plugin: String,
        path: String,
    },
}

/// `encodeURIComponent`.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `decodeURIComponent`: None for a malformed escape.
pub fn decode_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A path segment, decoded; one with a malformed escape is taken as it is.
fn decode(segment: &str) -> String {
    decode_component(segment).unwrap_or_else(|| segment.to_owned())
}

/// What a plugin's id is: `^[a-z][a-z0-9_]{0,31}$`.
fn is_plugin_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

fn guide_of(parts: &[&str], subject: Option<&str>) -> Option<String> {
    (subject.is_some() && parts.get(4) == Some(&"guide")).then(|| {
        parts[5..]
            .iter()
            .map(|p| decode(p))
            .collect::<Vec<_>>()
            .join("/")
    })
}

fn guide_href(subject: &Option<String>, guide: &Option<String>) -> String {
    match (subject, guide) {
        (Some(_), Some(g)) if g.is_empty() => "/guide".into(),
        (Some(_), Some(g)) => format!(
            "/guide/{}",
            g.split('/')
                .map(encode_component)
                .collect::<Vec<_>>()
                .join("/")
        ),
        _ => String::new(),
    }
}

pub fn parse(path: &str) -> Route {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let at = |i: usize| parts.get(i).copied();
    let (first, second, third, fourth) = (at(0), at(1), at(2), at(3));
    let some = |s: Option<&str>| s.map(decode);
    match first {
        Some("profile") => {
            if let Some(second) = second {
                if third == Some("learn") {
                    return Route::ProfileLearn {
                        profile: decode(second),
                        subject: some(fourth),
                        guide: guide_of(&parts, fourth),
                    };
                }
                return Route::Profile {
                    profile: decode(second),
                };
            }
        }
        Some("assistant") => {
            if let Some(second) = second {
                return Route::Assistant {
                    profile: decode(second),
                };
            }
        }
        Some("settings") => return Route::Settings { tab: some(second) },
        Some("analytics") => {
            return Route::Analytics {
                profile: some(second),
            };
        }
        Some("guide") => return Route::Guide { page: some(second) },
        Some("hosts") => {
            if let Some(second) = second {
                return Route::Host {
                    host_id: second.into(),
                };
            }
        }
        // `/t/<id>/board` was a subproject's board; subprojects are ordinary tasks now.
        Some("t") => {
            if let Some(second) = second {
                return Route::Task {
                    task_id: second.into(),
                };
            }
        }
        Some("g") => {
            if let (Some(second), Some(third)) = (second, third) {
                return Route::Group {
                    host_id: decode(second),
                    group: decode(third),
                };
            }
        }
        Some("p") => {
            if let Some(second) = second {
                return match third {
                    Some("settings") => Route::ProjectSettings {
                        project_id: second.into(),
                        tab: some(fourth),
                    },
                    Some("learn") => Route::Learn {
                        project_id: second.into(),
                        subject: some(fourth),
                        guide: guide_of(&parts, fourth),
                    },
                    Some("images") => Route::Images {
                        project_id: second.into(),
                    },
                    _ => Route::Board {
                        project_id: second.into(),
                    },
                };
            }
        }
        Some(first) if is_plugin_id(first) => {
            return Route::Plugin {
                plugin: first.into(),
                path: parts[1..]
                    .iter()
                    .map(|p| decode(p))
                    .collect::<Vec<_>>()
                    .join("/"),
            };
        }
        _ => {}
    }
    Route::Home
}

pub fn href(r: &Route) -> String {
    let e = encode_component;
    match r {
        Route::Home => "/".into(),
        Route::Profile { profile } => format!("/profile/{}", e(profile)),
        Route::ProfileLearn {
            profile,
            subject,
            guide,
        } => format!(
            "/profile/{}/learn{}{}",
            e(profile),
            subject
                .as_ref()
                .map(|s| format!("/{}", e(s)))
                .unwrap_or_default(),
            guide_href(subject, guide)
        ),
        Route::Learn {
            project_id,
            subject,
            guide,
        } => format!(
            "/p/{project_id}/learn{}{}",
            subject
                .as_ref()
                .map(|s| format!("/{}", e(s)))
                .unwrap_or_default(),
            guide_href(subject, guide)
        ),
        Route::Images { project_id } => format!("/p/{project_id}/images"),
        Route::Assistant { profile } => format!("/assistant/{}", e(profile)),
        Route::Settings { tab: Some(t) } if !t.is_empty() => format!("/settings/{}", e(t)),
        Route::Settings { .. } => "/settings".into(),
        Route::Analytics { profile: Some(p) } if !p.is_empty() => format!("/analytics/{}", e(p)),
        Route::Analytics { .. } => "/analytics".into(),
        Route::Guide { page: Some(p) } if !p.is_empty() => format!("/guide/{}", e(p)),
        Route::Guide { .. } => "/guide".into(),
        Route::Host { host_id } => format!("/hosts/{host_id}"),
        Route::Plugin { plugin, path } => format!(
            "/{plugin}/{}",
            path.split('/')
                .filter(|p| !p.is_empty())
                .map(e)
                .collect::<Vec<_>>()
                .join("/")
        ),
        Route::Task { task_id } => format!("/t/{task_id}"),
        Route::Board { project_id } => format!("/p/{project_id}"),
        Route::Group { host_id, group } => format!("/g/{}/{}", e(host_id), e(group)),
        Route::ProjectSettings { project_id, tab } => format!(
            "/p/{project_id}/settings{}",
            tab.as_ref()
                .filter(|t| !t.is_empty())
                .map(|t| format!("/{}", e(t)))
                .unwrap_or_default()
        ),
    }
}

// ---- the query ----------------------------------------------------------------------------------------------------

/// `application/x-www-form-urlencoded` decoding of one name or value, as `URLSearchParams` reads it.
fn form_decode(s: &str) -> String {
    let s = s.replace('+', " ");
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `URLSearchParams.toString()`'s encoding of one name or value.
fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            _ if b.is_ascii_alphanumeric() => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A query string's parameters, in order (`?` optional).
pub fn search_params(search: &str) -> Vec<(String, String)> {
    search
        .trim_start_matches('?')
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (form_decode(k), form_decode(v))
        })
        .collect()
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// A task open in a dialog over the page (`?task=<id>`), or collapsed into a side panel beside it (`&side`), and the
/// tasks made from the same prompt compared over the page (`&compare`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub task_id: String,
    pub expanded: bool,
    pub compare: bool,
}

/// Pages a task can open beside. Elsewhere a task opens on its project's board.
pub fn has_panel(r: &Route) -> bool {
    matches!(
        r,
        Route::Board { .. } | Route::Group { .. } | Route::Profile { .. }
    )
}

pub fn panel_url(path: &str, panel: Option<&Panel>) -> String {
    match panel {
        None => path.to_owned(),
        Some(p) => format!(
            "{path}?task={}{}{}",
            encode_component(&p.task_id),
            if p.expanded { "" } else { "&side" },
            if p.compare { "&compare" } else { "" }
        ),
    }
}

pub fn parse_panel(search: &str) -> Option<Panel> {
    let q = search_params(search);
    let task_id = param(&q, "task").filter(|t| !t.is_empty())?;
    Some(Panel {
        task_id: task_id.to_owned(),
        expanded: param(&q, "side").is_none(),
        compare: param(&q, "compare").is_some(),
    })
}

/// The task open in a dialog over the page (`modal=<id>`).
pub fn parse_modal(search: &str) -> Option<String> {
    param(&search_params(search), "modal").map(str::to_owned)
}

/// The board's own query parameters, which a plugin's page isn't given.
const BOARD_PARAMS: [&str; 4] = ["task", "side", "compare", "modal"];

/// A plugin page's query string, without the board's own parameters: "" when it has none.
pub fn plugin_query(search: &str) -> String {
    search_params(search)
        .into_iter()
        .filter(|(k, _)| !BOARD_PARAMS.contains(&k.as_str()))
        .map(|(k, v)| format!("{}={}", form_encode(&k), form_encode(&v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `path_and_search` without its task dialog.
pub fn without_modal(path_and_search: &str) -> String {
    let mut s = path_and_search.to_owned();
    // `/([?&])modal=[^&]*&?/` → `$1`, the first only.
    let found = s
        .match_indices("modal=")
        .find(|(i, _)| *i > 0 && matches!(s.as_bytes()[i - 1], b'?' | b'&'))
        .map(|(i, _)| i);
    if let Some(i) = found {
        let end = s[i..].find('&').map_or(s.len(), |j| i + j + 1);
        s.replace_range(i..end, "");
    }
    if s.ends_with('?') || s.ends_with('&') {
        s.pop();
    }
    s
}

/// `/p/<project>?task=<id>`: a task open on its project's board.
pub fn board_task_url(project_id: &str, task_id: &str) -> String {
    panel_url(
        &href(&Route::Board {
            project_id: project_id.into(),
        }),
        Some(&Panel {
            task_id: task_id.into(),
            expanded: true,
            compare: false,
        }),
    )
}

/// The plugin a path (`/docs/…?x`) is a page of.
fn plugin_of(path_and_search: &str) -> Option<String> {
    let path = path_and_search.split(['?', '#']).next().unwrap_or("");
    match parse(path) {
        Route::Plugin { plugin, .. } => Some(plugin),
        _ => None,
    }
}

/// Where a plugin's pages were opened from, kept in their history entries, for their header's back link (HE-86).
pub fn came_from(to: &str, was: &str, was_from: Option<&str>, replace: bool) -> Option<String> {
    let plugin = plugin_of(to)?;
    if plugin_of(was).as_deref() == Some(&plugin) || replace {
        was_from.map(str::to_owned)
    } else {
        Some(was.to_owned())
    }
}

// ---- the page's location ------------------------------------------------------------------------------------------

/// The page's URL: its path, query, and where a plugin's page was opened from (its history entry's state).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Location {
    pub pathname: String,
    pub search: String,
    pub from: Option<String>,
    /// The fragment, with its `#` (`#running-a-host`), or empty: a guide's heading.
    pub hash: String,
}

impl Location {
    /// From a path with its query and fragment (`/p/x?task=1`, `/guide/hosts#running`).
    pub fn parse(url: &str, from: Option<String>) -> Location {
        let (url, hash) = match url.find('#') {
            Some(i) if i + 1 < url.len() => (&url[..i], &url[i..]),
            Some(i) => (&url[..i], ""),
            None => (url, ""),
        };
        let (pathname, search) = match url.find('?') {
            Some(i) => (&url[..i], &url[i..]),
            None => (url, ""),
        };
        Location {
            pathname: if pathname.is_empty() {
                "/".into()
            } else {
                pathname.into()
            },
            search: if search == "?" {
                String::new()
            } else {
                search.into()
            },
            from,
            hash: hash.into(),
        }
    }

    pub fn url(&self) -> String {
        format!("{}{}", self.pathname, self.search)
    }

    /// [`Location::url`] with its fragment.
    pub fn full(&self) -> String {
        format!("{}{}{}", self.pathname, self.search, self.hash)
    }
}

/// Where the page's history is kept.
pub trait History {
    fn location(&self) -> Location;
    /// A new entry (or, with `replace`, in place of this one), whose state keeps `from`.
    fn go(&self, url: &str, from: Option<&str>, replace: bool);
    /// Back one entry, if there is one (`history.back()`; the browser's comes later, as a `popstate`).
    fn back(&self);
}

/// A history of its own, for the native app and the tests: a stack with back and forward.
#[derive(Default)]
pub struct MemoryHistory {
    entries: RefCell<(Vec<Location>, usize)>,
}

impl MemoryHistory {
    pub fn new(url: &str) -> Self {
        MemoryHistory {
            entries: RefCell::new((vec![Location::parse(url, None)], 0)),
        }
    }

    /// Back one entry; false when there is none.
    pub fn back(&self) -> bool {
        let mut e = self.entries.borrow_mut();
        if e.1 == 0 {
            return false;
        }
        e.1 -= 1;
        true
    }

    pub fn forward(&self) -> bool {
        let mut e = self.entries.borrow_mut();
        if e.1 + 1 >= e.0.len() {
            return false;
        }
        e.1 += 1;
        true
    }
}

impl History for MemoryHistory {
    fn location(&self) -> Location {
        let e = self.entries.borrow();
        e.0.get(e.1)
            .cloned()
            .unwrap_or_else(|| Location::parse("/", None))
    }

    fn go(&self, url: &str, from: Option<&str>, replace: bool) {
        let mut e = self.entries.borrow_mut();
        let at = Location::parse(url, from.map(str::to_owned));
        let i = e.1;
        if replace && !e.0.is_empty() {
            e.0[i] = at;
        } else {
            e.0.truncate(i + 1);
            e.0.push(at);
            e.1 = e.0.len() - 1;
        }
    }

    fn back(&self) {
        MemoryHistory::back(self);
    }
}

/// The page's route over a [`History`]: what reads it follows `location`; `navigate` and the rest change it. The web
/// build calls [`Router::sync`] on `popstate` (the back and forward buttons).
#[derive(Clone)]
pub struct Router {
    history: Rc<dyn History>,
    pub location: Observable<Location>,
}

impl Router {
    pub fn new(history: Rc<dyn History>) -> Router {
        let location = Observable::new(history.location());
        Router { history, location }
    }

    /// Takes the location from the history again (after the browser moved it).
    pub fn sync(&self) {
        self.location.set_if_changed(self.history.location());
    }

    pub fn route(&self) -> Route {
        self.location.with(|l| parse(&l.pathname))
    }

    pub fn panel(&self) -> Option<Panel> {
        self.location.with(|l| parse_panel(&l.search))
    }

    pub fn task_modal(&self) -> Option<String> {
        self.location.with(|l| parse_modal(&l.search))
    }

    pub fn plugin_query(&self) -> String {
        self.location.with(|l| plugin_query(&l.search))
    }

    fn current(&self) -> String {
        self.location.with(Location::url)
    }

    /// Goes to `url`, in a new history entry or, with `replace`, in place of this one.
    pub fn navigate(&self, url: &str, replace: bool) {
        let was = self.current();
        if url == self.location.with(Location::full) {
            return;
        }
        let was_from = self.location.with(|l| l.from.clone());
        let from = came_from(url, &was, was_from.as_deref(), replace);
        self.history.go(url, from.as_deref(), replace);
        self.sync();
    }

    pub fn go(&self, route: &Route) {
        self.navigate(&href(route), false);
    }

    /// Back to where the page was before this one (`history.back()`).
    pub fn back(&self) {
        self.history.back();
        self.sync();
    }

    /// Opens a task over the current page: in a dialog, or in the side panel if the open task was collapsed into it.
    /// Off the boards, goes to `/t/<id>`.
    pub fn open_task(&self, task_id: &str, expanded: Option<bool>, replace: bool) {
        let (path, search) = self
            .location
            .with(|l| (l.pathname.clone(), l.search.clone()));
        if !has_panel(&parse(&path)) {
            return self.navigate(
                &href(&Route::Task {
                    task_id: task_id.into(),
                }),
                replace,
            );
        }
        let expanded = expanded
            .or_else(|| parse_panel(&search).map(|p| p.expanded))
            .unwrap_or(true);
        self.navigate(
            &panel_url(
                &path,
                Some(&Panel {
                    task_id: task_id.into(),
                    expanded,
                    compare: false,
                }),
            ),
            replace,
        );
    }

    /// Opens a task in a dialog over the page, in place of any task open in one.
    pub fn open_task_modal(&self, task_id: &str) {
        let url = without_modal(&self.current());
        let sep = if url.contains('?') { '&' } else { '?' };
        self.navigate(
            &format!("{url}{sep}modal={}", encode_component(task_id)),
            false,
        );
    }

    pub fn close_task_modal(&self, replace: bool) {
        self.navigate(&without_modal(&self.current()), replace);
    }

    /// Expands the open task into a dialog, or back into the side panel.
    pub fn set_panel_expanded(&self, expanded: bool) {
        let (path, search) = self
            .location
            .with(|l| (l.pathname.clone(), l.search.clone()));
        if let Some(p) = parse_panel(&search) {
            self.navigate(&panel_url(&path, Some(&Panel { expanded, ..p })), true);
        }
    }

    /// Compares the tasks made from the same prompt as `task_id` over the page (`openCompare`); off the boards, opens
    /// the task's own page.
    pub fn open_compare(&self, task_id: &str) {
        let (path, search) = self
            .location
            .with(|l| (l.pathname.clone(), l.search.clone()));
        if !has_panel(&parse(&path)) {
            return self.navigate(
                &href(&Route::Task {
                    task_id: task_id.into(),
                }),
                false,
            );
        }
        let expanded = parse_panel(&search).is_none_or(|p| p.expanded);
        self.navigate(
            &panel_url(
                &path,
                Some(&Panel {
                    task_id: task_id.into(),
                    expanded,
                    compare: true,
                }),
            ),
            false,
        );
    }

    /// Closes the compare view, leaving its task open (`closeCompare`).
    pub fn close_compare(&self) {
        let (path, search) = self
            .location
            .with(|l| (l.pathname.clone(), l.search.clone()));
        if let Some(p) = parse_panel(&search) {
            self.navigate(
                &panel_url(
                    &path,
                    Some(&Panel {
                        compare: false,
                        ..p
                    }),
                ),
                false,
            );
        }
    }

    /// Closes the side panel's task.
    pub fn close_task(&self, replace: bool) {
        let path = self.location.with(|l| l.pathname.clone());
        self.navigate(&path, replace);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(path: &str, route: Route) {
        assert_eq!(parse(path), route, "parse {path}");
        assert_eq!(href(&route), path, "href of {route:?}");
    }

    #[test]
    fn parses_and_prints_every_route() {
        round_trip("/", Route::Home);
        round_trip(
            "/profile/Work%20me",
            Route::Profile {
                profile: "Work me".into(),
            },
        );
        round_trip(
            "/assistant/Default",
            Route::Assistant {
                profile: "Default".into(),
            },
        );
        round_trip(
            "/p/abc",
            Route::Board {
                project_id: "abc".into(),
            },
        );
        round_trip(
            "/p/abc/settings",
            Route::ProjectSettings {
                project_id: "abc".into(),
                tab: None,
            },
        );
        round_trip(
            "/p/abc/settings/git",
            Route::ProjectSettings {
                project_id: "abc".into(),
                tab: Some("git".into()),
            },
        );
        round_trip(
            "/p/abc/learn",
            Route::Learn {
                project_id: "abc".into(),
                subject: None,
                guide: None,
            },
        );
        round_trip(
            "/p/abc/learn/s1",
            Route::Learn {
                project_id: "abc".into(),
                subject: Some("s1".into()),
                guide: None,
            },
        );
        round_trip(
            "/p/abc/learn/s1/guide",
            Route::Learn {
                project_id: "abc".into(),
                subject: Some("s1".into()),
                guide: Some(String::new()),
            },
        );
        round_trip(
            "/p/abc/learn/s1/guide/a%20b/c",
            Route::Learn {
                project_id: "abc".into(),
                subject: Some("s1".into()),
                guide: Some("a b/c".into()),
            },
        );
        round_trip(
            "/p/abc/images",
            Route::Images {
                project_id: "abc".into(),
            },
        );
        round_trip(
            "/profile/Me/learn/s2/guide/x",
            Route::ProfileLearn {
                profile: "Me".into(),
                subject: Some("s2".into()),
                guide: Some("x".into()),
            },
        );
        round_trip(
            "/g/h%201/My%20group",
            Route::Group {
                host_id: "h 1".into(),
                group: "My group".into(),
            },
        );
        round_trip(
            "/t/task-1",
            Route::Task {
                task_id: "task-1".into(),
            },
        );
        round_trip("/settings", Route::Settings { tab: None });
        round_trip(
            "/settings/hosts",
            Route::Settings {
                tab: Some("hosts".into()),
            },
        );
        round_trip("/analytics", Route::Analytics { profile: None });
        round_trip(
            "/analytics/Work",
            Route::Analytics {
                profile: Some("Work".into()),
            },
        );
        round_trip("/guide", Route::Guide { page: None });
        round_trip(
            "/guide/start",
            Route::Guide {
                page: Some("start".into()),
            },
        );
        round_trip(
            "/hosts/h1",
            Route::Host {
                host_id: "h1".into(),
            },
        );
        round_trip(
            "/docs/p1/d/my%20doc",
            Route::Plugin {
                plugin: "docs".into(),
                path: "p1/d/my doc".into(),
            },
        );
    }

    #[test]
    fn takes_what_isnt_a_route_as_home() {
        assert_eq!(parse("/profile"), Route::Home);
        assert_eq!(parse("/p"), Route::Home);
        assert_eq!(parse("/g/only-host"), Route::Home);
        assert_eq!(parse("/Not-A-Plugin/x"), Route::Home);
        // An old subproject board is its task.
        assert_eq!(
            parse("/t/x/board"),
            Route::Task {
                task_id: "x".into()
            }
        );
        // A malformed escape is taken as it is.
        assert_eq!(
            parse("/profile/%E0%A4%A"),
            Route::Profile {
                profile: "%E0%A4%A".into()
            }
        );
    }

    #[test]
    fn reads_and_writes_the_panel_and_the_dialog() {
        assert_eq!(
            parse_panel("?task=t1"),
            Some(Panel {
                task_id: "t1".into(),
                expanded: true,
                compare: false
            })
        );
        assert_eq!(
            parse_panel("?task=t1&side&compare"),
            Some(Panel {
                task_id: "t1".into(),
                expanded: false,
                compare: true
            })
        );
        assert_eq!(parse_panel(""), None);
        let side = Panel {
            task_id: "a b".into(),
            expanded: false,
            compare: false,
        };
        assert_eq!(panel_url("/p/x", Some(&side)), "/p/x?task=a%20b&side");
        assert_eq!(parse_modal("?task=t1&modal=t2"), Some("t2".into()));
        assert_eq!(without_modal("/p/x?task=t1&modal=t2"), "/p/x?task=t1");
        assert_eq!(without_modal("/p/x?modal=t2&task=t1"), "/p/x?task=t1");
        assert_eq!(without_modal("/p/x?modal=t2"), "/p/x");
        assert_eq!(
            plugin_query("?task=1&details=1&side&q=a+b"),
            "details=1&q=a+b"
        );
        assert_eq!(board_task_url("p1", "t1"), "/p/p1?task=t1");
    }

    #[test]
    fn a_plugin_page_remembers_where_it_was_opened_from() {
        assert_eq!(
            came_from("/docs/a", "/p/x?task=1", None, false),
            Some("/p/x?task=1".into())
        );
        // Moving between the plugin's own pages keeps it; a redirect keeps what it had; off its pages, none.
        assert_eq!(
            came_from("/docs/b", "/docs/a", Some("/p/x"), false),
            Some("/p/x".into())
        );
        assert_eq!(
            came_from("/docs/b", "/settings", Some("/p/y"), true),
            Some("/p/y".into())
        );
        assert_eq!(came_from("/p/x", "/docs/a", Some("/p/x"), false), None);
    }

    #[test]
    fn a_router_follows_its_history() {
        let history = Rc::new(MemoryHistory::new("/"));
        let router = Router::new(history.clone());
        router.go(&Route::Board {
            project_id: "p1".into(),
        });
        router.open_task("t1", None, false);
        assert_eq!(router.location.get().url(), "/p/p1?task=t1");
        assert_eq!(router.panel().map(|p| p.task_id), Some("t1".into()));
        router.set_panel_expanded(false);
        assert_eq!(router.location.get().url(), "/p/p1?task=t1&side");
        router.open_task_modal("t2");
        assert_eq!(router.task_modal(), Some("t2".into()));
        router.back();
        assert_eq!(router.location.get().url(), "/p/p1?task=t1&side");
        router.open_task_modal("t2");
        router.close_task_modal(false);
        router.navigate("/docs/x", false);
        assert_eq!(
            router.location.get().from.as_deref(),
            Some("/p/p1?task=t1&side")
        );
        // Off the boards a task opens at /t/<id>.
        router.open_task("t3", None, false);
        assert_eq!(
            router.route(),
            Route::Task {
                task_id: "t3".into()
            }
        );
        assert!(history.back());
        router.sync();
        assert_eq!(router.location.get().pathname, "/docs/x");
    }

    #[test]
    fn the_compare_view_opens_over_a_board_and_closes_to_its_task() {
        let history = Rc::new(MemoryHistory::new("/p/p1?task=t1&side"));
        let router = Router::new(history);
        router.open_compare("t2");
        assert_eq!(router.location.get().url(), "/p/p1?task=t2&side&compare");
        assert!(router.panel().is_some_and(|p| p.compare));
        router.close_compare();
        assert_eq!(router.location.get().url(), "/p/p1?task=t2&side");
        // Off the boards, the task's own page.
        router.navigate("/docs/x", false);
        router.open_compare("t3");
        assert_eq!(router.location.get().pathname, "/t/t3");
    }
}
