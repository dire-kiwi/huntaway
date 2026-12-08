//! What a new task's agent does where it goes, how many tasks it makes, and what stops it being created (newTask/Notes.tsx
//! and useTokens.ts's `fromNote` and `intoNote`).

use super::{Facts, Options};

/// A note under the dialog's options: its words, and whether it's a warning.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note(pub String, pub bool);

/// "a plan and a diagram".
fn label_list(labels: &[String]) -> String {
    let words: Vec<&str> = labels
        .iter()
        .map(|l| match l.as_str() {
            "plan" => "a plan",
            "artifact" => "an artifact",
            _ => "a diagram",
        })
        .collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => words.join(""),
    }
}

/// The number of the pull request a `from:` names (`#12` or its URL).
fn pull_of(from: &str) -> Option<&str> {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(n) = from.strip_prefix('#').filter(|n| number(n)) {
        return Some(n);
    }
    let (_, rest) = from.split_once("/pull/")?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    Some(&rest[..end]).filter(|n| number(n))
}

/// What starting from it means.
fn from_note(f: &Facts) -> Option<String> {
    let from = f.start_from.as_ref().filter(|_| f.code_task)?;
    if let Some(t) = &f.from_task {
        let branch = match &t.branch {
            Some(b) => format!(" {b}"),
            None => " (set up first if it has none yet)".into(),
        };
        return Some(format!(
            "Lands after {from}: its worktree starts from {from}'s branch{branch}, which its pull request targets and its changes are compared with. Once {from} is merged, it merges where that went. Once both have pull requests on GitHub, the board stacks this one on {from}'s there (GitHub's stacked pull requests) if it can."
        ));
    }
    if let Some(n) = pull_of(from) {
        return Some(format!(
            "Its worktree starts from pull request #{n}'s branch, which its pull request targets and its changes are compared with."
        ));
    }
    let commit = from.strip_prefix("commit:").unwrap_or(from);
    if (7..=40).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!(
            "Its worktree starts from commit {commit}, and it merges into the base branch."
        ));
    }
    Some(format!(
        "Its worktree starts from {}, which its pull request targets and its changes are compared with.",
        from.strip_prefix("branch:").unwrap_or(from)
    ))
}

/// The notes, in order; `waiting` is it being created once the models it waits for are in.
pub(super) fn notes(f: &Facts, opts: &Options, waiting: bool) -> Vec<Note> {
    let mut out = vec![];
    let mut say = |text: String| out.push(Note(text, false));
    if f.as_group {
        let names: Vec<&str> = f.projects.iter().map(|p| p.name.as_str()).collect();
        say(format!(
            "In no project: it shows on this group's board, and its agent breaks the work into tasks in {} and follows them. It doesn't change the repositories itself.",
            names.join(", ")
        ));
    }
    if f.no_project {
        let runs_on = if f.hosts > 1 {
            format!(" and runs on {}", f.host_name)
        } else {
            String::new()
        };
        say(format!(
            "In no project: it shows on the {} board{runs_on}. Its agent works in the task's own folder, with no repository, and can look across the board and create and start tasks.",
            f.scratch_profile.as_deref().unwrap_or_default()
        ));
    }
    if f.task_type == Some("scratch") && f.project.is_some() {
        say("Its agent works in the task's own folder and reads the repository without changing it, and can look across the board and create and start tasks. There's no worktree, review or merge.".into());
    }
    if !f.labels.is_empty() {
        say(format!(
            "Besides its other work, its agent makes {}, publishes {} with docs and links it in the thread.{}",
            label_list(&f.labels),
            if f.labels.len() == 1 { "it" } else { "each" },
            if f.labels.iter().any(|l| l == "plan") {
                " It publishes the plan first, for you to agree on before it starts the work."
            } else {
                ""
            }
        ));
    }
    if let (Some(_), Some(k)) = (&f.merges_into, &f.into_key) {
        say(format!(
            "Merges into {k}: its worktree starts from {k}'s branch unless from: says otherwise, its pull request targets it, and Ready for merge merges it there."
        ));
    }
    if let Some(note) = from_note(f) {
        say(note);
    }
    if f.fanout {
        let worktree = f.worktree(opts);
        let made = f.pending.as_ref().map(|p| p.made.join(", "));
        let text = match &f.fanout_block {
            Some(b) => b.clone(),
            None if f.many => format!(
                "Makes {} {}s from this prompt, one with each model{}{}. Their cards say which is which.",
                f.runs.len(),
                f.noun,
                if worktree {
                    ", each in its own worktree"
                } else {
                    ""
                },
                match made {
                    Some(made) => format!(", with {made}"),
                    None => ", so you can compare what they do".into(),
                }
            ),
            None => format!(
                "Makes the {} left from this prompt, with {}{}. Their cards say which is which.",
                f.noun,
                made.unwrap_or_default(),
                if worktree {
                    ", in its own worktree"
                } else {
                    ""
                }
            ),
        };
        out.push(Note(text, f.fanout_block.is_some()));
    }
    if let Some(b) = &f.models_block {
        let then = if waiting {
            " It's created once they're in."
        } else {
            ""
        };
        out.push(Note(format!("{b}{then}"), !f.models_loading));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_labels_and_reads_pull_requests() {
        let l = |ls: &[&str]| label_list(&ls.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(l(&["plan"]), "a plan");
        assert_eq!(
            l(&["plan", "artifact", "diagram"]),
            "a plan, an artifact and a diagram"
        );
        assert_eq!(pull_of("#12"), Some("12"));
        assert_eq!(pull_of("https://github.com/a/b/pull/34/files"), Some("34"));
        assert_eq!(pull_of("#12a"), None);
        assert_eq!(pull_of("feature"), None);
    }
}
