//! The rules of pens (apps/server/src/tasks/penChecks.ts; docs/plan/inventory/02-agent-support.md 2.9): pure functions,
//! shared by `Pens` (`crate::pens`) and by a task's update, which can put it in a pen by name.

use huntaway_protocol::contracts::{PenColor, TaskKind, TaskPatch};
use huntaway_protocol::domain::thread_kind::{ThreadKind, ThreadKindFields, thread_kind_of};
use huntaway_protocol::errors::RpcError;

/// The colours a pen can have, in the order new pens get them.
pub const PEN_COLORS: [PenColor; 10] = PenColor::ALL;

/// How long a pen's name can be, in UTF-16 units as JavaScript counts.
pub const PEN_NAME_MAX: usize = 60;

/// JavaScript's `\s` (and `trim`): Unicode white space and the byte order mark.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// A pen's name as it is kept: trimmed, its spaces collapsed, not blank, not too long (`checkPenName`).
pub fn check_pen_name(name: &str) -> Result<String, RpcError> {
    let n = name
        .split(js_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if n.is_empty() {
        return Err(RpcError::invalid(
            "name",
            "a pen's name must be a non-empty string",
        ));
    }
    if n.encode_utf16().count() > PEN_NAME_MAX {
        return Err(RpcError::invalid(
            "name",
            format!("a pen's name can be {PEN_NAME_MAX} characters at most"),
        ));
    }
    Ok(n)
}

/// The colour for a new pen beside pens with `used` colours: the first none of them has, else the first of those
/// fewest have (`nextPenColor`).
pub fn next_pen_color<S: AsRef<str>>(used: &[S]) -> PenColor {
    let n = |c: PenColor| used.iter().filter(|u| u.as_ref() == c.as_str()).count();
    PEN_COLORS.iter().copied().fold(
        PenColor::Blue,
        |best, c| if n(c) < n(best) { c } else { best },
    )
}

/// A colour read from a row: one of [`PEN_COLORS`], else the first (a pen from before colours).
pub fn pen_color_of(stored: &str) -> PenColor {
    PenColor::parse(stored).unwrap_or(PenColor::Blue)
}

/// The pens' order once pen `id` moves to place `index` among them (0 is the first; past the end is the last;
/// `Math.trunc` of a fraction).
pub fn reordered<A: Clone>(pens: &[A], id_of: impl Fn(&A) -> &str, id: &str, index: f64) -> Vec<A> {
    let Some(moved) = pens.iter().find(|p| id_of(p) == id).cloned() else {
        return pens.to_vec();
    };
    let mut others: Vec<A> = pens.iter().filter(|p| id_of(p) != id).cloned().collect();
    let at = index.trunc().clamp(0.0, others.len() as f64) as usize;
    others.insert(at, moved);
    others
}

/// Only a task on the board can be in a pen: not a review thread, the assistant or its routines, or the pens' threads.
pub fn can_be_in_pen(task: &ThreadKindFields<'_>) -> bool {
    if task.kind != TaskKind::Task {
        return false;
    }
    matches!(
        thread_kind_of(task),
        ThreadKind::Code { .. }
            | ThreadKind::Scratch { .. }
            | ThreadKind::Group { .. }
            | ThreadKind::Document { .. }
    )
}

/// Which pen a task update asks for (`PenWanted`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PenWanted {
    /// None asked.
    Keep,
    /// Out of its pen.
    Out,
    ById(String),
    /// By its (checked) name, made if missing.
    ByName(String),
}

fn refused(field: &str) -> RpcError {
    RpcError::invalid(field, "only a task on the board can be in a pen")
}

fn blank(s: &str) -> bool {
    s.chars().all(js_space)
}

/// The pen `patch` asks for task `task` (`penWanted`): `pen` (a name) wins over `pen_id`; null or blank takes it
/// out, which any task may be. A task off the board can't go into one.
pub fn pen_wanted(task: &ThreadKindFields<'_>, patch: &TaskPatch) -> Result<PenWanted, RpcError> {
    if let Some(name) = &patch.pen {
        let Some(name) = name.as_deref().filter(|n| !blank(n)) else {
            return Ok(PenWanted::Out);
        };
        if !can_be_in_pen(task) {
            return Err(refused("pen"));
        }
        return check_pen_name(name).map(PenWanted::ByName);
    }
    let Some(id) = &patch.pen_id else {
        return Ok(PenWanted::Keep);
    };
    let Some(id) = id.as_deref().filter(|i| !blank(i)) else {
        return Ok(PenWanted::Out);
    };
    if !can_be_in_pen(task) {
        return Err(refused("pen_id"));
    }
    Ok(PenWanted::ById(id.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::contracts::TaskType;

    fn task<'a>(f: impl FnOnce(&mut ThreadKindFields<'a>)) -> ThreadKindFields<'a> {
        let mut t = ThreadKindFields {
            id: "t",
            kind: TaskKind::Task,
            task_type: None,
            project_id: None,
            parent_id: None,
            group_name: None,
            pen_id: None,
            labels: &[],
            work_dir: None,
            use_worktree: false,
            learning_subject_id: None,
        };
        f(&mut t);
        t
    }

    fn patch(pen: Option<Option<&str>>, pen_id: Option<Option<&str>>) -> TaskPatch {
        let mut p: TaskPatch = serde_json::from_str("{}").unwrap();
        p.pen = pen.map(|o| o.map(str::to_owned));
        p.pen_id = pen_id.map(|o| o.map(str::to_owned));
        p
    }

    #[test]
    fn keep_a_name_trimmed_collapsed_not_blank_and_at_most_60() {
        assert_eq!(check_pen_name("  This   week \t").unwrap(), "This week");
        assert!(check_pen_name(" \n ").is_err());
        assert!(check_pen_name(&"x".repeat(60)).is_ok());
        assert!(check_pen_name(&"x".repeat(61)).is_err());
    }

    #[test]
    fn give_a_new_pen_the_first_colour_none_has_else_the_first_of_the_fewest() {
        assert_eq!(next_pen_color::<&str>(&[]), PenColor::Blue);
        assert_eq!(next_pen_color(&["blue", "blue", "orange"]), PenColor::Green);
        assert_eq!(pen_color_of(""), PenColor::Blue);
        assert_eq!(pen_color_of("teal"), PenColor::Teal);
    }

    #[test]
    fn move_a_pens_tab_to_its_place_clamped_to_the_ends() {
        let pens = ["a", "b", "c"];
        let order = |id: &str, index: f64| reordered(&pens, |p| p, id, index);
        assert_eq!(order("c", 0.0), ["c", "a", "b"]);
        assert_eq!(order("a", 1.0), ["b", "a", "c"]);
        assert_eq!(order("a", 99.0), ["b", "c", "a"]);
        assert_eq!(order("b", -3.0), ["b", "a", "c"]);
        assert_eq!(order("b", 1.7), ["a", "b", "c"]);
        assert_eq!(order("z", 0.0), ["a", "b", "c"]);
    }

    #[test]
    fn put_only_a_task_on_the_board_in_a_pen_any_can_be_taken_out() {
        let code = task(|t| t.project_id = Some("p"));
        assert!(can_be_in_pen(&code));
        assert!(can_be_in_pen(&task(|_| {})));
        assert!(can_be_in_pen(&task(|t| t.group_name = Some("Shop"))));
        let offs = [
            task(|t| t.kind = TaskKind::Review),
            task(|t| t.task_type = Some(TaskType::Assistant)),
            task(|t| t.task_type = Some(TaskType::Routine)),
            task(|t| t.task_type = Some(TaskType::Pens)),
            task(|t| t.task_type = Some(TaskType::Pen)),
        ];
        for off in &offs {
            assert!(!can_be_in_pen(off));
            assert!(pen_wanted(off, &patch(Some(Some("Today")), None)).is_err());
            assert_eq!(
                pen_wanted(off, &patch(Some(Some(" ")), None)).unwrap(),
                PenWanted::Out
            );
        }
        assert_eq!(
            pen_wanted(&code, &patch(None, None)).unwrap(),
            PenWanted::Keep
        );
        assert_eq!(
            pen_wanted(&code, &patch(Some(None), None)).unwrap(),
            PenWanted::Out
        );
        assert_eq!(
            pen_wanted(&code, &patch(None, Some(None))).unwrap(),
            PenWanted::Out
        );
        assert_eq!(
            pen_wanted(&code, &patch(Some(Some(" Today ")), None)).unwrap(),
            PenWanted::ByName("Today".into())
        );
        // The name wins over the id.
        assert_eq!(
            pen_wanted(&code, &patch(Some(Some("Today")), Some(Some("p1")))).unwrap(),
            PenWanted::ByName("Today".into())
        );
        assert_eq!(
            pen_wanted(&code, &patch(None, Some(Some("p1")))).unwrap(),
            PenWanted::ById("p1".into())
        );
    }
}
