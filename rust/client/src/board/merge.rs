//! Every host's board, merged into what the views read (packages/client/src/board/board.ts, `mergeBoards` and
//! `boardAtom`): the old store's field names, objects tagged with their host.

use std::cmp::Ordering;
use std::sync::Arc;

use huntaway_protocol::domain::{
    AgentConfig, Approval, HostSettings, Pen, Profile, Project, Task, Usage,
};
use huntaway_protocol::host::Host;
use indexmap::IndexMap;

use super::host::{HostBoard, RestartState};
use crate::session::{SessionState, SessionView};

/// A wire object tagged with the host it came from (the React app's `HostTask`, `HostProject`…).
#[derive(Debug)]
pub struct HostItem<T> {
    pub host_id: Arc<str>,
    pub item: Arc<T>,
}

impl<T> Clone for HostItem<T> {
    fn clone(&self) -> Self {
        HostItem {
            host_id: self.host_id.clone(),
            item: self.item.clone(),
        }
    }
}

impl<T> std::ops::Deref for HostItem<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.item
    }
}

impl<T> HostItem<T> {
    /// The same object on the same host.
    pub fn same(&self, other: &HostItem<T>) -> bool {
        Arc::ptr_eq(&self.item, &other.item) && self.host_id == other.host_id
    }
}

/// Every host's board, merged.
#[derive(Debug, Clone, Default)]
pub struct Board {
    /// None until known; false when the page's own server turned the token down (the token screen).
    pub authed: Option<bool>,
    /// The page's own server's session is live.
    pub connected: bool,
    /// The page's own host's first snapshot has arrived, the hub has listed the hosts it links, and every one it says is
    /// connected has sent its first board (or its session gave up). It stays true once it is.
    pub loaded: bool,
    /// The page's own host first, then every host the hub links.
    pub hosts: Arc<Vec<Arc<Host>>>,
    pub local_host_id: Option<String>,
    pub profiles: Arc<Vec<HostItem<Profile>>>,
    pub claude_configs: Arc<Vec<HostItem<AgentConfig>>>,
    /// Unarchived, by name (then host and id).
    pub projects: Arc<Vec<HostItem<Project>>>,
    pub archived: Arc<Vec<HostItem<Project>>>,
    /// By bare id, the first host's where two hosts have one id; without the tasks of archived projects.
    pub tasks: Arc<IndexMap<String, HostItem<Task>>>,
    pub host_settings: Arc<IndexMap<String, Arc<HostSettings>>>,
    /// By [`usage_key`].
    pub usage: Arc<IndexMap<String, HostItem<Usage>>>,
    pub approvals: Arc<Vec<HostItem<Approval>>>,
    pub pens: Arc<Vec<HostItem<Pen>>>,
    pub restart: Option<Arc<RestartState>>,
}

/// Usage is by host and agent config.
pub fn usage_key(host: &str, config_id: &str) -> String {
    format!("{host}:{config_id}")
}

/// What one host contributes: its session, once its first snapshot has come its board, and for a linked host the hub's
/// entry for it.
#[derive(Debug, Clone)]
pub struct HostPart {
    pub host_id: String,
    pub session: SessionView,
    pub board: Option<HostBoard>,
    pub entry: Option<Host>,
}

/// Names as the sidebar orders them: alphabetically, ignoring case, with numbers in numeric order (`localeCompare`
/// with `sensitivity: "base", numeric: true`).
pub fn compare_names(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                let mut m = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let o = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Projects in alphabetical order, then by name with case (lower case first, as the browser's collation), then host
/// and id, so the order is stable.
pub fn sort_projects(projects: &mut [HostItem<Project>]) {
    let cased = |a: &str, b: &str| {
        a.chars()
            .zip(b.chars())
            .find(|(c, d)| c != d)
            .map_or(a.len().cmp(&b.len()), |(c, d)| {
                // "a" before "A", as ICU's tertiary order.
                (c.is_uppercase(), c).cmp(&(d.is_uppercase(), d))
            })
    };
    projects.sort_by(|a, b| {
        compare_names(&a.name, &b.name)
            .then_with(|| cased(&a.name, &b.name))
            .then_with(|| format!("{}:{}", a.host_id, a.id).cmp(&format!("{}:{}", b.host_id, b.id)))
    });
}

impl Board {
    /// Whether host `id` has the named capability (hosts.ts' `hostHas`). The host this UI is served from has them all.
    pub fn host_has(&self, id: &str, capability: &str) -> bool {
        self.hosts
            .iter()
            .find(|h| h.id == id)
            .is_some_and(|h| h.local || h.capabilities.iter().any(|c| c == capability))
    }
}

fn own_host(id: &str, view: &SessionView, local: bool) -> Host {
    let info = view.info.as_ref();
    Host {
        id: id.to_owned(),
        name: info.map_or_else(|| id.to_owned(), |i| i.host_name.clone()),
        local,
        connected: view.state.is_live(),
        mode: if local { "local" } else { "outbound" }.into(),
        agents: info.map(|i| i.agents),
        url: None,
        version: info.map(|i| i.version.clone()),
        protocol: info.map(|i| i.protocol),
        capabilities: info.map(|i| i.capabilities.clone()).unwrap_or_default(),
        commit: info.and_then(|i| i.commit.clone()),
        updates_from: info.and_then(|i| i.updates_from.clone()),
        last_seen: None,
        last_message_at: None,
        uplink: false,
        mesh: None,
        through: None,
        route: None,
        role: info.and_then(|i| i.role.clone()),
        status: None,
        status_reason: None,
    }
}

/// A host as the board shows it: a linked host is the hub's entry, connected while its own session is live; the page's
/// own host is what its session says of itself.
fn host_of(part: &HostPart, local: bool) -> Host {
    match &part.entry {
        Some(entry) if !local => Host {
            connected: part.session.state.is_live(),
            ..entry.clone()
        },
        _ => own_host(&part.host_id, &part.session, local),
    }
}

/// A linked host whose first board is still on its way: the hub says it is connected and its session hasn't failed.
fn awaiting_board(p: &HostPart) -> bool {
    p.board.is_none()
        && p.entry.as_ref().is_some_and(|e| e.connected)
        && matches!(
            p.session.state,
            SessionState::Connecting | SessionState::Live
        )
}

fn keep_items<T>(prev: &Arc<Vec<HostItem<T>>>, next: Vec<HostItem<T>>) -> Arc<Vec<HostItem<T>>> {
    if prev.len() == next.len() && prev.iter().zip(&next).all(|(a, b)| a.same(b)) {
        prev.clone()
    } else {
        Arc::new(next)
    }
}

fn keep_record<T>(
    prev: &Arc<IndexMap<String, HostItem<T>>>,
    next: IndexMap<String, HostItem<T>>,
) -> Arc<IndexMap<String, HostItem<T>>> {
    if prev.len() == next.len()
        && next
            .iter()
            .all(|(k, v)| prev.get(k).is_some_and(|p| p.same(v)))
    {
        prev.clone()
    } else {
        Arc::new(next)
    }
}

fn tagged<T>(host: &Arc<str>, list: &[Arc<T>]) -> impl Iterator<Item = HostItem<T>> {
    list.iter().map(|x| HostItem {
        host_id: host.clone(),
        item: x.clone(),
    })
}

/// The hosts' boards merged (pure). `prev` is the board this replaces, whose unchanged lists and records are kept.
/// Hosts come in order, the page's own first; a task id two hosts have is the first host's. `listed` says the hub has
/// said which hosts it links.
pub fn merge_boards(
    prev: &Board,
    parts: &[HostPart],
    local_host_id: Option<&str>,
    listed: bool,
) -> Board {
    let local = parts
        .iter()
        .find(|p| Some(p.host_id.as_str()) == local_host_id);
    let boards: Vec<(Arc<str>, &HostBoard)> = parts
        .iter()
        .filter_map(|p| {
            p.board
                .as_ref()
                .map(|b| (Arc::<str>::from(b.host_id.as_str()), b))
        })
        .collect();
    let hosts: Vec<Arc<Host>> = parts
        .iter()
        .map(|p| {
            let host = host_of(p, Some(p.host_id.as_str()) == local_host_id);
            match prev.hosts.iter().find(|h| h.id == host.id) {
                Some(before) if **before == host => before.clone(),
                _ => Arc::new(host),
            }
        })
        .collect();
    let archived: std::collections::HashSet<String> = boards
        .iter()
        .flat_map(|(h, b)| b.archived.iter().map(move |p| format!("{h}:{}", p.id)))
        .collect();
    let mut tasks: IndexMap<String, HostItem<Task>> = IndexMap::new();
    for (h, b) in &boards {
        for t in b.tasks.values() {
            if tasks.contains_key(&t.id) {
                continue;
            }
            if let Some(p) = &t.project_id
                && archived.contains(&format!("{h}:{p}"))
            {
                continue;
            }
            tasks.insert(
                t.id.clone(),
                HostItem {
                    host_id: h.clone(),
                    item: t.clone(),
                },
            );
        }
    }
    let mut usage = IndexMap::new();
    for (h, b) in &boards {
        for u in b.usage.values() {
            usage.insert(
                usage_key(h, &u.config_id),
                HostItem {
                    host_id: h.clone(),
                    item: u.clone(),
                },
            );
        }
    }
    let mut projects: Vec<HostItem<Project>> = boards
        .iter()
        .flat_map(|(h, b)| tagged(h, &b.projects))
        .collect();
    sort_projects(&mut projects);
    let settings: IndexMap<String, Arc<HostSettings>> = boards
        .iter()
        .map(|(h, b)| (h.to_string(), b.settings.clone()))
        .collect();
    let state = local.map(|l| &l.session.state);
    let local_board = local.and_then(|l| l.board.as_ref());
    Board {
        authed: match state {
            Some(SessionState::Unauthorized) => Some(false),
            Some(SessionState::Live) => Some(true),
            _ if local_board.is_some() => Some(true),
            _ => None,
        },
        connected: matches!(state, Some(SessionState::Live)),
        loaded: prev.loaded
            || (local_board.is_some()
                && listed
                && !parts
                    .iter()
                    .any(|p| Some(p.host_id.as_str()) != local_host_id && awaiting_board(p))),
        hosts: if prev.hosts.len() == hosts.len()
            && prev
                .hosts
                .iter()
                .zip(&hosts)
                .all(|(a, b)| Arc::ptr_eq(a, b))
        {
            prev.hosts.clone()
        } else {
            Arc::new(hosts)
        },
        local_host_id: local_host_id.map(str::to_owned),
        profiles: keep_items(
            &prev.profiles,
            boards
                .iter()
                .flat_map(|(h, b)| tagged(h, &b.profiles))
                .collect(),
        ),
        claude_configs: keep_items(
            &prev.claude_configs,
            boards
                .iter()
                .flat_map(|(h, b)| tagged(h, &b.configs))
                .collect(),
        ),
        projects: keep_items(&prev.projects, projects),
        archived: keep_items(
            &prev.archived,
            boards
                .iter()
                .flat_map(|(h, b)| tagged(h, &b.archived))
                .collect(),
        ),
        tasks: keep_record(&prev.tasks, tasks),
        host_settings: if prev.host_settings.len() == settings.len()
            && settings
                .iter()
                .all(|(k, v)| prev.host_settings.get(k).is_some_and(|p| Arc::ptr_eq(p, v)))
        {
            prev.host_settings.clone()
        } else {
            Arc::new(settings)
        },
        usage: keep_record(&prev.usage, usage),
        approvals: keep_items(
            &prev.approvals,
            boards
                .iter()
                .flat_map(|(h, b)| tagged(h, &b.approvals))
                .collect(),
        ),
        pens: keep_items(
            &prev.pens,
            boards
                .iter()
                .flat_map(|(h, b)| tagged(h, &b.pens))
                .collect(),
        ),
        restart: local_board.and_then(|b| b.restart.clone()),
    }
}

impl Board {
    /// The experiments switched on: the page's own host's.
    pub fn experiments(&self) -> Vec<String> {
        self.local_host_id
            .as_ref()
            .and_then(|h| self.host_settings.get(h))
            .and_then(|s| s.experiments.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|e| huntaway_protocol::domain::host_settings::EXPERIMENTS.contains(&e.as_str()))
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    // The cases of packages/client/test/board.test.ts (mergeBoards).
    use super::*;
    use crate::board::host::apply_board_event;
    use crate::testing::fixtures::{host_entry, info, profile, project, snapshot, task};
    use serde_json::{Value, json};

    const A: &str = "host-a";
    const B: &str = "host-b";

    pub(crate) fn board_of(host: &str, messages: Vec<Value>) -> HostBoard {
        let mut b = HostBoard::empty(host);
        for m in
            std::iter::once(json!({"type": "hello", "host_id": host, "boot": "boot", "seq": 1}))
                .chain(messages)
        {
            if let Some(n) = apply_board_event(&b, &m).unwrap() {
                b = n;
            }
        }
        b
    }

    pub(crate) fn live(host: &str) -> SessionView {
        SessionView {
            state: SessionState::Live,
            info: Some(serde_json::from_value(info(host, json!({}))).unwrap()),
        }
    }

    fn part(host: &str, session: SessionView, board: Option<HostBoard>) -> HostPart {
        HostPart {
            host_id: host.into(),
            session,
            board,
            entry: None,
        }
    }

    fn entry(host: &str, over: Value) -> Option<Host> {
        Some(serde_json::from_value(host_entry(host, over)).unwrap())
    }

    #[test]
    fn merges_the_hosts_boards_a_task_id_two_hosts_have_is_the_first_hosts() {
        let parts = vec![
            part(
                A,
                live(A),
                Some(board_of(
                    A,
                    vec![snapshot(json!({"tasks": [task(json!({"title": "a's"}))]}))],
                )),
            ),
            part(
                B,
                live(B),
                Some(board_of(
                    B,
                    vec![snapshot(
                        json!({"tasks": [task(json!({"title": "b's"})), task(json!({"id": "task-b", "title": "only b's"}))]}),
                    )],
                )),
            ),
        ];
        let board = merge_boards(&Board::default(), &parts, Some(A), true);
        assert_eq!(board.tasks["task-1"].title, "a's");
        assert_eq!(&*board.tasks["task-1"].host_id, A);
        assert_eq!(&*board.tasks["task-b"].host_id, B);
        assert_eq!(
            board
                .profiles
                .iter()
                .map(|p| p.host_id.to_string())
                .collect::<Vec<_>>(),
            [A, B]
        );
        assert_eq!(
            board
                .projects
                .iter()
                .map(|p| p.host_id.to_string())
                .collect::<Vec<_>>(),
            [A, B]
        );
        assert_eq!(board.host_settings.keys().collect::<Vec<_>>(), [A, B]);
        assert_eq!(
            board
                .hosts
                .iter()
                .map(|h| (h.id.as_str(), h.local, h.connected))
                .collect::<Vec<_>>(),
            [(A, true, true), (B, false, true)]
        );
    }

    #[test]
    fn leaves_out_the_tasks_of_archived_projects_and_sorts_projects_by_name() {
        let host = board_of(
            A,
            vec![snapshot(json!({
                "projects": [project(json!({"name": "zeta"})), project(json!({"id": "project-3", "name": "Alpha 10"})), project(json!({"id": "project-4", "name": "alpha 9"}))],
                "archived_projects": [project(json!({"id": "project-2", "name": "Old", "archived_at": "2026-11-03T00:00:00.000Z"}))],
                "tasks": [task(json!({})), task(json!({"id": "task-2", "project_id": "project-2"}))],
            }))],
        );
        let board = merge_boards(
            &Board::default(),
            &[part(A, live(A), Some(host))],
            Some(A),
            true,
        );
        assert_eq!(board.tasks.keys().collect::<Vec<_>>(), ["task-1"]);
        assert_eq!(
            board
                .projects
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha 9", "Alpha 10", "zeta"]
        );
        assert_eq!(
            board
                .archived
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Old"]
        );
    }

    #[test]
    fn says_whether_the_page_is_signed_in_connected_and_loaded() {
        let board = board_of(A, vec![snapshot(json!({}))]);
        let with = |s: SessionView, b: Option<HostBoard>| {
            merge_boards(&Board::default(), &[part(A, s, b)], Some(A), true)
        };
        let c = with(SessionView::default(), None);
        assert_eq!((c.authed, c.connected, c.loaded), (None, false, false));
        let l = with(live(A), Some(board.clone()));
        assert_eq!((l.authed, l.connected, l.loaded), (Some(true), true, true));
        let offline = SessionView {
            state: SessionState::Offline {
                since: 0,
                error: "dropped".into(),
            },
            info: live(A).info,
        };
        let o = with(offline, Some(board));
        assert_eq!(
            (o.authed, o.connected, o.loaded, o.tasks.len()),
            (Some(true), false, true, 1)
        );
        let r = with(
            SessionView {
                state: SessionState::Unauthorized,
                info: None,
            },
            None,
        );
        assert_eq!((r.authed, r.connected), (Some(false), false));
        assert_eq!(
            merge_boards(&Board::default(), &[], None, true).authed,
            None
        );
    }

    #[test]
    fn is_loaded_once_the_hub_has_listed_its_hosts_and_each_connected_one_has_sent_its_board() {
        let own = part(
            A,
            live(A),
            Some(board_of(A, vec![snapshot(json!({"profiles": []}))])),
        );
        let linked = |session: SessionView, board: Option<HostBoard>, e: Option<Host>| HostPart {
            host_id: B.into(),
            session,
            board,
            entry: e,
        };
        let e = || entry(B, json!({}));
        // A hub that runs no agents: its profiles are a linked host's, so none shows until that host's board has come.
        assert!(
            !merge_boards(
                &Board::default(),
                std::slice::from_ref(&own),
                Some(A),
                false
            )
            .loaded
        );
        let waiting = merge_boards(
            &Board::default(),
            &[own.clone(), linked(SessionView::default(), None, e())],
            Some(A),
            true,
        );
        assert_eq!((waiting.loaded, waiting.profiles.len()), (false, 0));
        assert!(
            !merge_boards(
                &Board::default(),
                &[own.clone(), linked(live(B), None, e())],
                Some(A),
                true
            )
            .loaded
        );
        let both = merge_boards(
            &waiting,
            &[
                own.clone(),
                linked(
                    live(B),
                    Some(board_of(
                        B,
                        vec![snapshot(json!({"profiles": [profile(json!({}))]}))],
                    )),
                    e(),
                ),
            ],
            Some(A),
            true,
        );
        assert_eq!((both.loaded, both.profiles.len()), (true, 1));
        // Once loaded, a linked host reconnecting doesn't take it back.
        assert!(
            merge_boards(
                &both,
                &[own.clone(), linked(SessionView::default(), None, e())],
                Some(A),
                true
            )
            .loaded
        );
        // A linked host that is away, that failed, or that needs an update isn't waited for.
        let offline = SessionView {
            state: SessionState::Offline {
                since: 0,
                error: "dropped".into(),
            },
            info: None,
        };
        let outdated = SessionView {
            state: SessionState::NeedsUpdate { protocol: 0 },
            info: None,
        };
        assert!(
            merge_boards(
                &Board::default(),
                &[
                    own.clone(),
                    linked(live(B), None, entry(B, json!({"connected": false})))
                ],
                Some(A),
                true
            )
            .loaded
        );
        assert!(
            merge_boards(
                &Board::default(),
                &[own.clone(), linked(offline, None, e())],
                Some(A),
                true
            )
            .loaded
        );
        assert!(
            merge_boards(
                &Board::default(),
                &[own, linked(outdated, None, e())],
                Some(A),
                true
            )
            .loaded
        );
    }

    #[test]
    fn keeps_the_lists_and_records_that_did_not_change() {
        let first = board_of(
            A,
            vec![snapshot(
                json!({"tasks": [task(json!({})), task(json!({"id": "task-2"}))]}),
            )],
        );
        let parts = |b: HostBoard| vec![part(A, live(A), Some(b))];
        let before = merge_boards(&Board::default(), &parts(first.clone()), Some(A), true);
        let next = apply_board_event(&first, &json!({"type": "task", "seq": 2, "task": task(json!({"id": "task-2", "title": "Changed"}))}))
            .unwrap()
            .unwrap();
        let after = merge_boards(&before, &parts(next.clone()), Some(A), true);
        assert!(!Arc::ptr_eq(&after.tasks, &before.tasks));
        assert!(after.tasks["task-1"].same(&before.tasks["task-1"]));
        assert!(Arc::ptr_eq(&after.projects, &before.projects));
        assert!(Arc::ptr_eq(&after.hosts, &before.hosts));
        assert!(Arc::ptr_eq(
            &merge_boards(&after, &parts(next), Some(A), true).tasks,
            &after.tasks
        ));
    }

    #[test]
    fn compares_names_as_the_sidebar_does() {
        assert_eq!(compare_names("alpha 9", "Alpha 10"), Ordering::Less);
        assert_eq!(compare_names("Beta", "alpha"), Ordering::Greater);
        assert_eq!(compare_names("a", "A"), Ordering::Equal);
        assert_eq!(compare_names("x2", "x02"), Ordering::Equal);
    }
}
