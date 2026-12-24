//! A profile's pens as tabs, those of one name on several hosts as one (apps/web/src/components/board/penModel.ts).

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use super::kanban::on_board;
use crate::Board;
use crate::model::{Pen, Task};

/// The colours a pen can have: its name, and it as a mark, as ink on light and as ink on dark.
pub const COLORS: [(&str, [u32; 3]); 10] = [
    ("blue", [0x3b82f6, 0x1d4ed8, 0x93c5fd]),
    ("orange", [0xf97316, 0xc2410c, 0xfdba74]),
    ("green", [0x22c55e, 0x15803d, 0x86efac]),
    ("pink", [0xec4899, 0xbe185d, 0xf9a8d4]),
    ("violet", [0x8b5cf6, 0x6d28d9, 0xc4b5fd]),
    ("teal", [0x14b8a6, 0x0f766e, 0x5eead4]),
    ("amber", [0xf59e0b, 0xb45309, 0xfcd34d]),
    ("red", [0xef4444, 0xb91c1c, 0xfca5a5]),
    ("lime", [0x84cc16, 0x4d7c0f, 0xbef264]),
    ("indigo", [0x6366f1, 0x4338ca, 0xa5b4fc]),
];

/// What pens of one name have in common.
pub fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The place in [`COLORS`] of the colour that was picked for it, else of one its name comes to.
pub fn color(p: &Pen) -> usize {
    let picked = COLORS.iter().position(|(name, _)| Some(*name) == p.color.as_deref());
    picked.unwrap_or_else(|| key(&p.name).encode_utf16().fold(0_u32, |h, c| h.wrapping_mul(31).wrapping_add(c.into())) as usize % COLORS.len())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub key: String,
    pub name: String,
    pub pens: Vec<Pen>,
    pub active: bool,
    /// Its place in [`COLORS`].
    pub color: usize,
}

impl Tab {
    pub fn has(&self, t: &Task) -> bool {
        t.pen_id.as_ref().is_some_and(|id| self.pens.iter().any(|p| p.host_id == t.host_id && p.id == *id))
    }

    /// The pen whose thread is the tab's: the one here, else the first.
    pub fn first(&self, local: Option<&str>) -> &Pen {
        self.pens.iter().find(|p| Some(p.host_id.as_str()) == local).unwrap_or(&self.pens[0])
    }
}

/// The pens of the profile called `profile`, in the order the hosts have them.
pub fn tabs(board: &Board, profile: &str) -> Vec<Tab> {
    let local = board.local_host_id.as_deref();
    let of = |p: &&Pen| board.profiles.iter().any(|f| f.name == profile && f.host_id == p.host_id && f.id == p.profile_id);
    let mut hosts: Vec<(&str, Vec<&Pen>)> = Vec::new();
    for pen in board.pens.iter().filter(of) {
        match hosts.iter_mut().find(|(host, _)| *host == pen.host_id) {
            Some((_, pens)) => pens.push(pen),
            None => hosts.push((&pen.host_id, vec![pen])),
        }
    }
    hosts.sort_by_key(|(host, _)| Reverse(Some(*host) == local));
    let mut found: Vec<(usize, Tab)> = Vec::new();
    for (_, mut pens) in hosts {
        pens.sort_by(|a, b| a.position.total_cmp(&b.position));
        for (nth, pen) in pens.into_iter().enumerate() {
            let key = key(&pen.name);
            match found.iter_mut().find(|(_, tab)| tab.key == key) {
                Some((place, tab)) => {
                    *place = nth.min(*place);
                    tab.active |= pen.active;
                    tab.pens.push(pen.clone());
                }
                None => found.push((nth, Tab { key, name: pen.name.clone(), pens: vec![pen.clone()], active: pen.active, color: color(pen) })),
            }
        }
    }
    let away = |tab: &Tab| !tab.pens.iter().any(|p| Some(p.host_id.as_str()) == local);
    found.sort_by(|(a, x), (b, y)| (a, away(x), &x.key).cmp(&(b, away(y), &y.key)));
    found.into_iter().map(|(_, tab)| tab).collect()
}

/// Whether a task can be put in a pen: an agent's own threads can't.
pub fn can_pen(t: &Task) -> bool {
    t.kind == "task" && !matches!(t.task_type.as_deref(), Some("assistant" | "routine" | "pens" | "pen"))
}

/// The pen of `t`'s own host and profile called `name`.
pub fn pen_named<'a>(board: &'a Board, t: &Task, name: &str) -> Option<&'a Pen> {
    board.pens.iter().find(|p| p.host_id == t.host_id && p.profile_id == t.profile_id && key(&p.name) == key(name))
}

/// The place among its host's pens that each pen of `tab` gets when the tab moves to the `to`th place.
pub fn moved(tabs: &[Tab], tab: &Tab, to: usize) -> Vec<(Pen, usize)> {
    let mut order: Vec<&Tab> = tabs.iter().filter(|t| t.key != tab.key).collect();
    order.insert(to.min(order.len()), tab);
    let place = |pen: &Pen| order.iter().flat_map(|t| &t.pens).filter(|p| p.host_id == pen.host_id).position(|p| p.id == pen.id).unwrap_or(0);
    tab.pens.iter().map(|p| (p.clone(), place(p))).collect()
}

/// How many of `tasks` each tab has, by its key.
pub fn counts(tabs: &[Tab], tasks: &[Arc<Task>]) -> HashMap<String, usize> {
    let of = |tab: &Tab| tasks.iter().filter(|t| on_board(t) && tab.has(t)).count();
    tabs.iter().map(|tab| (tab.key.clone(), of(tab))).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::Profile;

    fn pen(host: &str, id: &str, name: &str, position: f64, active: bool) -> Pen {
        Pen { host_id: host.into(), id: id.into(), profile_id: "p".into(), name: name.into(), position, active, ..Pen::default() }
    }

    fn board() -> Board {
        let profile = |host: &str| Profile { host_id: host.into(), id: "p".into(), name: "Work".into(), ..Profile::default() };
        Board {
            local_host_id: Some("h".into()),
            profiles: vec![profile("g"), profile("h")],
            pens: vec![
                pen("g", "1", "launch ", 5.0, true),
                pen("g", "2", "Away", 9.0, true),
                pen("h", "3", "Later", 2.0, false),
                pen("h", "4", "Launch", 1.0, false),
            ],
            ..Board::default()
        }
    }

    #[test]
    fn pens_of_one_name_are_one_tab_with_the_local_ones_first() {
        let b = board();
        let tabs = tabs(&b, "Work");
        let said: Vec<_> = tabs.iter().map(|t| (t.name.as_str(), t.pens.len(), t.active)).collect();
        assert_eq!(said, [("Launch", 2, true), ("Later", 1, false), ("Away", 1, true)]);
        assert_eq!(tabs[0].first(b.local_host_id.as_deref()).id, "4");
        let t = |host: &str, pen: &str| -> Arc<Task> {
            Arc::new(serde_json::from_value(json!({ "id": pen, "host_id": host, "profile_id": "p", "pen_id": pen, "kind": "task" })).unwrap())
        };
        assert!(tabs[0].has(&t("g", "1")) && tabs[0].has(&t("h", "4")) && !tabs[0].has(&t("h", "1")));
        assert_eq!(counts(&tabs, &[t("g", "1"), t("h", "4"), t("h", "3")])["launch"], 2);
        assert_eq!(pen_named(&b, &t("g", "2"), " LAUNCH").map(|p| p.id.as_str()), Some("1"));
        assert!(super::tabs(&b, "Other").is_empty());
    }

    #[test]
    fn moving_a_tab_gives_each_host_its_own_place() {
        let tabs = tabs(&board(), "Work");
        let places: Vec<_> = moved(&tabs, &tabs[0], 2).into_iter().map(|(p, at)| (p.id, at)).collect();
        assert_eq!(places, [("4".into(), 1), ("1".into(), 1)]);
    }

    #[test]
    fn a_pen_without_a_colour_gets_the_web_boards_for_its_name() {
        assert_eq!(COLORS[color(&Pen { color: Some("teal".into()), ..pen("h", "1", "Launch", 0.0, true) })].0, "teal");
        // `penColor` of the web board says these.
        let named = |name: &str| COLORS[color(&pen("h", "1", name, 0.0, true))].0;
        assert_eq!([named("Launch"), named("Today"), named(" launch")], ["teal", "teal", "teal"]);
    }
}
