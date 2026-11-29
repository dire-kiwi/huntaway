//! The skills the board ships (`BuiltinSkills.ts`, HE-129): the folders of the repository's `skills/`, packaged with a
//! release beside its launcher and read from the checkout when the server runs from one. Global skills that aren't in
//! the database, switched per profile and project by their ids (`builtin:<name>`), off unless switched on; a global
//! skill of the user's with the same name takes the place of one. Every learning thread has [`LEARNING_SKILLS`]. Read
//! once, at the start.

use std::path::Path;

use super::effective::SkillRow;
use super::files::discover;
use super::validation::frontmatter;

/// The built-in skills every learning thread has, whatever the switches say.
pub const LEARNING_SKILLS: [&str; 2] = ["learning-guide", "learning-quiz"];

const PREFIX: &str = "builtin:";

/// This checkout's built-in skills' folder: the repository's `skills/`.
pub fn checkout_dir() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    std::fs::canonicalize(&dir)
        .unwrap_or(dir)
        .display()
        .to_string()
}

/// A built-in skill's id: its name, so a profile's switch for it means the same on every host.
pub fn builtin_id(name: &str) -> String {
    format!("{PREFIX}{name}")
}

/// Whether an id is a built-in skill's (no skill the database has is: those are UUIDs).
pub fn is_builtin_id(id: &str) -> bool {
    id.starts_with(PREFIX)
}

#[derive(Debug, Clone, Default)]
pub struct BuiltinSkills {
    /// The folder they're read from.
    pub dir: String,
    /// Each with its folder (`dir`), which a run's skills folder copies whole.
    pub skills: Vec<SkillRow>,
}

impl BuiltinSkills {
    /// The skills in `dir` (the configuration's `skills_dir`, else this checkout's).
    pub fn read(skills_dir: Option<&Path>, release: bool) -> BuiltinSkills {
        let dir = skills_dir
            .map(|d| d.display().to_string())
            .unwrap_or_else(checkout_dir);
        if !Path::new(&dir).exists() {
            if skills_dir.is_none() || release {
                tracing::warn!(
                    module = "agents",
                    "no built-in skills in {dir}: learning threads go without theirs"
                );
            }
            return BuiltinSkills {
                dir,
                skills: vec![],
            };
        }
        let (found, notes) = discover(&dir, None).unwrap_or_default();
        for note in notes {
            tracing::warn!(module = "agents", "a built-in skill left out: {note}");
        }
        let skills = found
            .into_iter()
            .map(|f| {
                let folder = if f.path.is_empty() {
                    dir.clone()
                } else {
                    format!("{dir}/{}", f.path)
                };
                let at = std::fs::metadata(format!("{folder}/SKILL.md"))
                    .and_then(|m| m.modified())
                    .map(|t| huntaway_store::columns::timestamp(t.into()))
                    .unwrap_or_default();
                SkillRow {
                    id: builtin_id(&f.name),
                    project_id: None,
                    description: frontmatter(&f.content)
                        .map(|f| f.description)
                        .unwrap_or_default(),
                    name: f.name,
                    content: f.content,
                    enabled: true,
                    source_id: None,
                    source_path: None,
                    builtin: true,
                    dir: Some(folder),
                    created_at: at.clone(),
                    updated_at: at,
                }
            })
            .collect();
        BuiltinSkills { dir, skills }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tools::validation::check_skill;

    // BuiltinSkills.test.ts' cases.
    #[test]
    fn the_checkouts_skills_pass_the_boards_own_validation() {
        let (found, notes) = discover(&checkout_dir(), None).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            LEARNING_SKILLS
        );
        for f in &found {
            assert!(check_skill(&f.content).unwrap().description.len() > 100);
        }
    }

    #[test]
    fn are_read_from_the_checkout_built_in_and_read_only() {
        let b = BuiltinSkills::read(None, false);
        assert_eq!(b.dir, checkout_dir());
        assert_eq!(
            b.skills
                .iter()
                .map(|s| (s.id.clone(), s.name.as_str(), s.builtin, s.enabled))
                .collect::<Vec<_>>(),
            LEARNING_SKILLS
                .iter()
                .map(|n| (builtin_id(n), *n, true, true))
                .collect::<Vec<_>>()
        );
        assert!(b.skills.iter().all(|s| is_builtin_id(&s.id)
            && !s.description.is_empty()
            && !s.updated_at.is_empty()
            && s.project_id.is_none()
            && s.source_id.is_none()));
        let guide = b
            .skills
            .iter()
            .find(|s| s.name == "learning-guide")
            .unwrap();
        let dir = guide.dir.clone().unwrap();
        assert!(Path::new(&format!("{dir}/checklist.md")).exists());
        assert!(Path::new(&format!("{dir}/template")).exists());
    }

    #[test]
    fn are_read_from_the_folder_given_and_none_from_one_that_isnt_there() {
        let release = tempfile::tempdir().unwrap();
        let skills = release.path().join("skills");
        std::fs::create_dir_all(skills.join("only")).unwrap();
        std::fs::write(
            skills.join("only/SKILL.md"),
            "---\nname: only\ndescription: The one.\n---\n",
        )
        .unwrap();
        assert_eq!(
            BuiltinSkills::read(Some(&skills), true)
                .skills
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["only"]
        );
        assert!(
            BuiltinSkills::read(Some(&release.path().join("none")), false)
                .skills
                .is_empty()
        );
    }
}
