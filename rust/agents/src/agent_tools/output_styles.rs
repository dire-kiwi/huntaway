//! A Claude task's output styles (`agentTools/outputStyles.ts`, HE-102), for the composer's `/output-style` menu:
//! those Claude Code listed when the task's last run started (the `initialize` answer's `available_output_styles`),
//! or before any run has, its built-in ones and the user's and the project's files.

use std::fs;

use huntaway_protocol::contracts::TaskSkill;
use huntaway_shared::output_styles::BUILT_IN_OUTPUT_STYLES;
use serde_json::Value;

use super::validation::{frontmatter, js_cmp};

/// What a run's `initialize` answer said of output styles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedStyles {
    /// The style its settings gave it.
    pub current: Option<String>,
    pub available: Vec<String>,
}

/// The built-in styles, as task skills.
pub fn built_in_styles() -> Vec<TaskSkill> {
    BUILT_IN_OUTPUT_STYLES
        .iter()
        .map(|s| TaskSkill {
            name: s.name.into(),
            description: s.description.into(),
        })
        .collect()
}

/// The output styles in Claude Code's answer to the board's `initialize`, if it lists them.
pub fn reported_styles(response: &Value) -> Option<ReportedStyles> {
    let o = response.as_object()?;
    let list = o.get("available_output_styles")?.as_array()?;
    Some(ReportedStyles {
        current: o
            .get("output_style")
            .and_then(Value::as_str)
            .map(str::to_owned),
        available: list
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// The styles in `dirs`' `*.md` files, named by their frontmatter's `name` or else the file's name; a later folder's
/// replaces an earlier's of the same name.
pub fn file_styles(dirs: &[String]) -> Vec<TaskSkill> {
    let mut out: Vec<TaskSkill> = vec![];
    for dir in dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by(|a, b| js_cmp(a, b));
        for file in names {
            if !file.ends_with(".md") || file.starts_with('.') {
                continue;
            }
            let Ok(text) = huntaway_platform::files::read_text(format!("{dir}/{file}")) else {
                continue;
            };
            let f = frontmatter(&text);
            let name = match &f {
                Some(f) if !f.name.is_empty() => f.name.clone(),
                _ => file[..file.len() - 3].to_owned(),
            };
            out.retain(|s| s.name != name);
            out.push(TaskSkill {
                name,
                description: f.map(|f| f.description).unwrap_or_default(),
            });
        }
    }
    out
}

/// The menu's styles: those Claude Code reported, in its order, else the built-in ones and the files'.
pub fn output_styles(reported: Option<&ReportedStyles>, files: &[TaskSkill]) -> Vec<TaskSkill> {
    let known: Vec<TaskSkill> = built_in_styles()
        .into_iter()
        .chain(files.iter().cloned())
        .collect();
    let described = |name: &str| {
        known
            .iter()
            .rev()
            .find(|s| s.name == name)
            .cloned()
            .unwrap_or_else(|| TaskSkill {
                name: name.into(),
                description: String::new(),
            })
    };
    fn unique(names: Vec<&str>) -> Vec<&str> {
        let mut out: Vec<&str> = vec![];
        for n in names {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }
    if let Some(r) = reported
        && !r.available.is_empty()
    {
        return unique(r.available.iter().map(String::as_str).collect())
            .into_iter()
            .map(described)
            .collect();
    }
    unique(known.iter().map(|s| s.name.as_str()).collect())
        .into_iter()
        .map(described)
        .collect()
}

/// The style named `name` (any case) among `styles`, as Claude Code spells it.
pub fn style_named(styles: &[TaskSkill], name: &str) -> Option<String> {
    if let Some(s) = styles.iter().find(|s| s.name == name) {
        return Some(s.name.clone());
    }
    let lower = name.to_lowercase();
    styles
        .iter()
        .find(|s| s.name.to_lowercase() == lower)
        .map(|s| s.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn skill(name: &str, description: &str) -> TaskSkill {
        TaskSkill {
            name: name.into(),
            description: description.into(),
        }
    }

    // outputStyles.test.ts' cases (`styleOf` is huntaway-runs' `launch_style`).
    #[test]
    fn reads_the_styles_from_claude_codes_initialize_answer() {
        assert_eq!(
            reported_styles(
                &json!({"output_style": "Explanatory", "available_output_styles": ["default", "Explanatory", 3, ""]})
            ),
            Some(ReportedStyles {
                current: Some("Explanatory".into()),
                available: vec!["default".into(), "Explanatory".into()]
            })
        );
        assert_eq!(reported_styles(&json!({"commands": []})), None);
        assert_eq!(reported_styles(&json!(null)), None);
    }

    #[test]
    fn lists_what_the_run_reported_else_the_built_in_ones_and_the_files() {
        let files = vec![skill("Terse", "Short answers")];
        let reported = ReportedStyles {
            current: Some("default".into()),
            available: vec!["default".into(), "Terse".into(), "plugin:Pirate".into()],
        };
        assert_eq!(
            output_styles(Some(&reported), &files),
            vec![
                skill(
                    "default",
                    "Claude Code's own: completes coding tasks efficiently"
                ),
                skill("Terse", "Short answers"),
                skill("plugin:Pirate", ""),
            ]
        );
        let mut want: Vec<String> = BUILT_IN_OUTPUT_STYLES
            .iter()
            .map(|s| s.name.to_owned())
            .collect();
        want.push("Terse".into());
        assert_eq!(
            output_styles(None, &files)
                .into_iter()
                .map(|s| s.name)
                .collect::<Vec<_>>(),
            want
        );
        assert_eq!(
            output_styles(None, &[skill("Learning", "Mine")])
                .into_iter()
                .find(|s| s.name == "Learning")
                .map(|s| s.description),
            Some("Mine".into())
        );
    }

    #[test]
    fn matches_a_typed_name_exactly_else_in_any_case() {
        let styles = vec![
            skill("Explanatory", ""),
            skill("explanatory", ""),
            skill("Terse", ""),
        ];
        assert_eq!(
            [
                style_named(&styles, "explanatory"),
                style_named(&styles, "TERSE"),
                style_named(&styles, "Nope")
            ],
            [Some("explanatory".into()), Some("Terse".into()), None]
        );
    }

    #[test]
    fn finds_the_styles_in_folders() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path().display().to_string();
        fs::create_dir(format!("{r}/user")).unwrap();
        fs::create_dir(format!("{r}/project")).unwrap();
        fs::write(
            format!("{r}/user/terse.md"),
            "---\nname: Terse\ndescription: Short answers\n---\nBe brief.\n",
        )
        .unwrap();
        fs::write(format!("{r}/user/plain.md"), "Write plainly.\n").unwrap();
        fs::write(format!("{r}/user/notes.txt"), "not a style").unwrap();
        fs::write(
            format!("{r}/project/terse.md"),
            "---\nname: Terse\ndescription: The project's\n---\nBe briefer.\n",
        )
        .unwrap();
        let found = file_styles(&[
            format!("{r}/user"),
            format!("{r}/project"),
            format!("{r}/missing"),
        ]);
        assert_eq!(
            found,
            vec![skill("plain", ""), skill("Terse", "The project's")]
        );
    }
}
