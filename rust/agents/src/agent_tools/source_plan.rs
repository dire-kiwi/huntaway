//! What a fresh clone of a skill source does to its skills (`agentTools/sourcePlan.ts`): new ones added (off
//! everywhere), the ones that stay updated with their ids (and so their switches), the ones that went removed.

use super::effective::SkillRow;
use super::files::Found;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourcePlan {
    /// What was left out: the clone's own notes, then names another global skill has.
    pub notes: Vec<String>,
    /// Skills of the source that are gone, or left out.
    pub remove: Vec<String>,
    /// Skills that change name: given a temporary name first, so that they can swap names or pass them along.
    pub rename: Vec<String>,
    pub update: Vec<(String, Found)>,
    pub insert: Vec<Found>,
    /// The names runs may have reported that no skill of the source has now.
    pub forget: Vec<String>,
}

/// The name a skill has between the two steps of a rename.
pub fn renaming(id: &str) -> String {
    format!("\u{0}renaming {id}")
}

/// The plan for `found` over the source's skills as they are (`existing`). `taken` says whether a skill that isn't
/// from this source has a name: the found one is left out then.
pub fn plan_source(
    existing: &[SkillRow],
    found: &[Found],
    notes_in: &[String],
    taken: impl Fn(&str) -> bool,
) -> SourcePlan {
    let mut notes = notes_in.to_vec();
    let matched: Vec<Option<&SkillRow>> = found
        .iter()
        .map(|f| {
            existing
                .iter()
                .find(|s| s.source_path.as_deref() == Some(f.path.as_str()))
                .or_else(|| {
                    existing.iter().find(|s| {
                        s.name == f.name
                            && !found
                                .iter()
                                .any(|o| s.source_path.as_deref() == Some(o.path.as_str()))
                    })
                })
        })
        .collect();
    let keep: Vec<bool> = found
        .iter()
        .map(|f| {
            if !taken(&f.name) {
                return true;
            }
            let at = if f.path.is_empty() {
                "the repository's root"
            } else {
                f.path.as_str()
            };
            notes.push(format!(
                "{at}: a skill named {} is already on this host",
                f.name
            ));
            false
        })
        .collect();
    let used = |s: &SkillRow| {
        (0..found.len()).any(|i| keep[i] && matched[i].is_some_and(|m| m.id == s.id))
    };
    let gone: Vec<&SkillRow> = existing.iter().filter(|s| !used(s)).collect();
    let mut rename: Vec<&SkillRow> = vec![];
    let mut update = vec![];
    let mut insert = vec![];
    for (i, f) in found.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        match matched[i] {
            None => insert.push(f.clone()),
            Some(m) => {
                if m.name != f.name {
                    rename.push(m);
                }
                update.push((m.id.clone(), f.clone()));
            }
        }
    }
    SourcePlan {
        notes,
        remove: gone.iter().map(|s| s.id.clone()).collect(),
        rename: rename.iter().map(|s| s.id.clone()).collect(),
        update,
        insert,
        forget: gone
            .iter()
            .map(|s| s.name.clone())
            .chain(rename.iter().map(|s| s.name.clone()))
            .collect(),
    }
}
