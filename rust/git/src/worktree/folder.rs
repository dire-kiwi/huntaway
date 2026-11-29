//! A task's worktree folder's name (apps/server/src/git/worktree/folder.ts).

use crate::paths::slugify;

/// The name of a task's worktree folder in the project's worktrees folder. A task that had a worktree before (removed
/// once merged, say) gets its folder back, named after its branch (even if the project's key has changed since), so
/// its agent's conversation, which is kept by folder, carries on even if the task was renamed. A set's task (HE-117)
/// whose branch is the set's, made or not, from another project's key (its lead's), has its folder named after that
/// branch too, with its own number first so that two projects' worktrees in one folder don't meet:
/// `<number>-<branch without ia/>`.
pub fn folder_name(
    key: &str,
    former_keys: &[String],
    branch: Option<&str>,
    title: &str,
    number: i64,
    set_branch: Option<&str>,
) -> String {
    // Its branch, or the set's it's to be made on.
    let branch = branch.or(set_branch);
    let mut from_branch: Option<&str> = None;
    if let Some(b) = branch {
        for k in std::iter::once(key).chain(former_keys.iter().map(String::as_str)) {
            let prefix = format!("ia/{}-", k.to_lowercase());
            if let Some(rest) = b.strip_prefix(&prefix) {
                from_branch = Some(rest);
                break;
            }
        }
    }
    if let Some(f) = from_branch
        && !f.is_empty()
        && !f.contains('/')
    {
        return f.to_owned();
    }
    if let Some(set) = set_branch
        && branch == Some(set)
        && let Some(rest) = set.strip_prefix("ia/")
        && !rest.is_empty()
        && !rest.contains('/')
    {
        return format!("{number}-{rest}");
    }
    let slug = slugify(title, 40);
    if slug.is_empty() {
        number.to_string()
    } else {
        format!("{number}-{slug}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Worktrees.test.ts: names a worktree's folder after the task, or after the branch it had.
    #[test]
    fn names_a_folder_after_the_task_or_its_branch() {
        let former = vec!["OLD".to_owned()];
        let name = |branch: Option<&str>, set: Option<&str>, title: &str, n: i64| {
            folder_name("WEB", &former, branch, title, n, set)
        };
        assert_eq!(name(None, None, "Fix the login!", 7), "7-fix-the-login");
        assert_eq!(name(None, None, "!!!", 7), "7");
        // A re-made worktree gets its folder back, whatever the task is called now or the project's key was.
        assert_eq!(
            name(Some("ia/old-3-first-name"), None, "Renamed", 3),
            "3-first-name"
        );
        assert_eq!(name(Some("ia/web-feature/x"), None, "Y", 4), "4-y");
        // HE-117: a set's task, named after the set's branch whether git has it yet or not; a follower's from another
        // key.
        assert_eq!(
            name(None, Some("ia/web-5-the-set-2"), "Renamed", 5),
            "5-the-set-2"
        );
        assert_eq!(
            name(None, Some("ia/api-2-the-set"), "Renamed", 9),
            "9-api-2-the-set"
        );
        assert_eq!(
            name(
                Some("ia/api-2-the-set"),
                Some("ia/api-2-the-set"),
                "Renamed",
                9
            ),
            "9-api-2-the-set"
        );
    }
}
