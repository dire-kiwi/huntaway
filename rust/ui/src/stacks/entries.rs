//! What the kanban board's columns show with the stacks gathered (`columnEntries` of board/stacks.ts, and what
//! `useBoardStacks` keeps): a gathered stack's levels leave their columns, and its one card goes in its own.

use std::collections::{HashMap, HashSet};

use huntaway_protocol::domain::Status;

use super::{COLUMN_ORDER, Stack, T, is_archived, stack_column, stack_title};
use crate::model::SortKey;

/// A card in a kanban column: a task's, or a gathered stack's in the place of `task`, its level there that comes first
/// by hand, which a task dropped above the card goes before.
#[derive(Clone, Debug)]
pub struct Entry {
    pub task: T,
    pub stack: Option<Gathered>,
}

/// A gathered stack in its column, and how many of its levels the filters leave out.
#[derive(Clone, Debug)]
pub struct Gathered {
    pub stack: Stack,
    pub hidden: usize,
}

/// The stacks of a board's tasks: what its columns show with those gathered, and which stack each spread level is in.
#[derive(Clone, Debug, Default)]
pub struct BoardStacks {
    /// There's one, gathered or not (the header's switch shows).
    pub any: bool,
    pub entries: HashMap<Status, Vec<Entry>>,
    pub spread: HashMap<String, Stack>,
    /// The tasks drawn in a gathered stack's card.
    pub gathered: HashSet<String>,
}

/// What the filters and the sort make of the columns: `keep` a task's, `shows` a status's.
pub struct Shown<'a> {
    /// The tasks each column shows, sorted.
    pub columns: &'a HashMap<Status, Vec<T>>,
    pub keep: &'a dyn Fn(&T) -> bool,
    pub shows: &'a dyn Fn(Status) -> bool,
    pub sort: SortKey,
    pub now: i64,
}

impl BoardStacks {
    pub fn new(stacks: Vec<Stack>, is_gathered: impl Fn(&Stack) -> bool, shown: &Shown) -> Self {
        let any = !stacks.is_empty();
        let (gathered, spread): (Vec<Stack>, Vec<Stack>) =
            stacks.into_iter().partition(is_gathered);
        let entries = column_entries(shown, &gathered);
        BoardStacks {
            any,
            entries,
            spread: spread
                .iter()
                .flat_map(|s| s.tasks().map(|t| (t.id.clone(), s.clone())))
                .collect(),
            gathered: gathered
                .iter()
                .flat_map(|s| s.tasks().map(|t| t.id.clone()))
                .collect(),
        }
    }
}

/// Each column's cards (`columnEntries`). A gathered stack's card is in its column while one of its levels that isn't
/// archived is kept; when the status filter hides that column, in the first one shown that a kept level is in. Sorted
/// other than by hand, it goes by its latest active level, its bottom task's age, its title or what its levels cost
/// together.
fn column_entries(shown: &Shown, stacks: &[Stack]) -> HashMap<Status, Vec<Entry>> {
    let at = |t: &T| (t.host_id.clone(), t.id.clone());
    let gathered: HashSet<_> = stacks.iter().flat_map(|s| s.tasks().map(at)).collect();
    // Each with what it's sorted by: the task itself, or one that stands for the stack.
    let mut columns: HashMap<Status, Vec<(T, Entry)>> = shown
        .columns
        .iter()
        .map(|(s, list)| {
            let cards = list.iter().filter(|t| !gathered.contains(&at(t)));
            let cards = cards.map(|t| {
                let entry = Entry {
                    task: t.clone(),
                    stack: None,
                };
                (t.clone(), entry)
            });
            (*s, cards.collect())
        })
        .collect();
    for s in stacks {
        let live: Vec<&T> = s.tasks().filter(|t| !is_archived(t, shown.now)).collect();
        let kept: Vec<&&T> = live
            .iter()
            .filter(|t| (shown.keep)(t) && (shown.shows)(t.status))
            .collect();
        if kept.is_empty() {
            continue;
        }
        let own = stack_column(s);
        let col = if (shown.shows)(own) {
            own
        } else {
            COLUMN_ORDER
                .into_iter()
                .chain([Status::Done])
                .find(|st| kept.iter().any(|t| t.status == *st))
                .unwrap_or(own)
        };
        let anchor = live
            .iter()
            .filter(|t| t.status == col)
            .min_by(|a, b| by_hand(a, b))
            .map_or(&s.bottom, |t| *t);
        let mut rep = (*anchor.item).clone();
        rep.title = stack_title(s);
        rep.last_activity_at = s
            .tasks()
            .map(|t| t.last_activity_at.clone())
            .max()
            .unwrap_or_default();
        rep.created_at = s.bottom.created_at.clone();
        rep.cost_usd = s.tasks().map(|t| t.cost_usd).sum();
        let rep = T {
            host_id: anchor.host_id.clone(),
            item: rep.into(),
        };
        let entry = Entry {
            task: anchor.clone(),
            stack: Some(Gathered {
                stack: s.clone(),
                hidden: live.len() - kept.len(),
            }),
        };
        columns.entry(col).or_default().push((rep, entry));
    }
    columns
        .into_iter()
        .map(|(s, mut cards)| {
            cards.sort_by(|(a, _), (b, _)| match shown.sort {
                SortKey::Manual => by_hand(a, b),
                sort => sort.compare(a, b),
            });
            (s, cards.into_iter().map(|(_, e)| e).collect())
        })
        .collect()
}

fn by_hand(a: &T, b: &T) -> std::cmp::Ordering {
    a.position
        .total_cmp(&b.position)
        .then_with(|| a.created_at.cmp(&b.created_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::tests::task;
    use crate::stacks::group_stacks;

    fn tasks() -> Vec<T> {
        vec![
            task("a", 1, "in_review", None),
            task("b", 2, "in_review", Some("a")),
            task("c", 3, "todo", Some("b")),
            task("d", 4, "todo", Some("a")),
            task("x", 6, "todo", None),
        ]
    }

    fn entries(
        keep: &dyn Fn(&T) -> bool,
        shows: &dyn Fn(Status) -> bool,
        sort: SortKey,
    ) -> BoardStacks {
        let tasks = tasks();
        let mut columns: HashMap<Status, Vec<T>> = HashMap::new();
        for t in tasks.iter().filter(|t| keep(t)) {
            columns.entry(t.status).or_default().push(t.clone());
        }
        let shown = Shown {
            columns: &columns,
            keep,
            shows,
            sort,
            now: 0,
        };
        BoardStacks::new(group_stacks(&tasks), |_| true, &shown)
    }

    /// The column each card is in: a task's id, or the stack's anchor and how many levels are hidden.
    fn cards(b: &BoardStacks, s: Status) -> Vec<String> {
        b.entries.get(&s).map_or(vec![], |l| {
            l.iter()
                .map(|e| match &e.stack {
                    Some(g) => format!("[{} {}]", e.task.id, g.hidden),
                    None => e.task.id.clone(),
                })
                .collect()
        })
    }

    #[test]
    fn a_gathered_stack_is_one_card_in_its_column() {
        let b = entries(&|_| true, &|_| true, SortKey::Manual);
        assert_eq!(cards(&b, Status::InReview), ["[a 0]"]);
        assert_eq!(cards(&b, Status::Todo), ["x"]);
        assert!(b.any && b.gathered.contains("d") && b.spread.is_empty());
    }

    #[test]
    fn it_says_how_many_levels_the_filters_leave_out_and_goes_with_the_last() {
        let b = entries(&|t| t.id != "a" && t.id != "d", &|_| true, SortKey::Manual);
        // It keeps its place: the one of its first level there, kept or not.
        assert_eq!(cards(&b, Status::InReview), ["[a 2]"]);
        let b = entries(&|t| t.id == "x", &|_| true, SortKey::Manual);
        assert_eq!(cards(&b, Status::InReview), Vec::<String>::new());
        // Its column filtered out, it goes where a level that shows is.
        let b = entries(&|_| true, &|s| s == Status::Todo, SortKey::Manual);
        assert_eq!(cards(&b, Status::Todo), ["[c 2]", "x"]);
    }

    #[test]
    fn it_sorts_by_its_title() {
        let b = entries(&|_| true, &|s| s == Status::Todo, SortKey::Title);
        assert_eq!(cards(&b, Status::Todo), ["[c 2]", "x"]);
    }
}
