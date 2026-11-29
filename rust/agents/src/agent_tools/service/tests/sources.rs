//! `AgentTools.sources.test.ts`' cases: local git repositories, never the network.

use std::path::Path;
use std::process::Command;

use huntaway_protocol::contracts::{AgentToolSwitch, SkillInput, SkillSourceSynced, SwitchScope};

use super::super::*;
use super::{Board, md};

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\nUse {name}.\n")
}

fn write(path: &str, content: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn git(dir: &str, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(dir: &str, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// A new repository in `<root>/<name>`, its files written and committed.
fn repo_with(root: &str, name: &str, files: &[(&str, String)]) -> String {
    let dir = format!("{root}/{name}");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    for (path, content) in files {
        write(&format!("{dir}/{path}"), content);
    }
    commit(&dir, "init");
    dir
}

fn tag<A: std::fmt::Debug>(r: R<A>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(ToolError::NotFound { .. }) => "ToolNotFound",
        Err(ToolError::Invalid(_)) => "ToolInvalid",
        Err(ToolError::Conflict(_)) => "ToolConflict",
        Err(ToolError::Source(_)) => "SourceFailed",
        Err(ToolError::TaskNotFound(_)) => "TaskNotFound",
        Err(ToolError::Defect(d)) => panic!("{d}"),
    }
}

fn source_switch(profile: &str, source: &str) -> AgentToolSwitch {
    AgentToolSwitch {
        scope: SwitchScope::Profile,
        scope_id: profile.into(),
        item_id: None,
        source_id: Some(Some(source.into())),
        enabled: Some(true),
    }
}

fn item_switch(scope: SwitchScope, id: &str, item: &str, on: Option<bool>) -> AgentToolSwitch {
    AgentToolSwitch {
        scope,
        scope_id: id.into(),
        item_id: Some(Some(item.into())),
        source_id: None,
        enabled: on,
    }
}

fn switches(b: &Board, profile: &str) -> Vec<(String, bool)> {
    b.db.read(|c| rows::switches(c, "profile", profile))
        .unwrap()
}

fn ids(s: &SkillSourceSynced) -> Vec<(String, String)> {
    s.skills
        .iter()
        .map(|k| (k.name.clone(), k.id.clone()))
        .collect()
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

#[tokio::test]
async fn adds_updates_and_removes_a_source() {
    let b = Board::new(false);
    let t = &b.tools;
    let root = b.root();
    let source = repo_with(
        &root,
        "repo",
        &[
            ("SKILL.md", skill_md("ste-writer", "Writes in STE")),
            ("scripts/lint.py", "print('lint')\n".into()),
            ("references/rules.md", "rules\n".into()),
        ],
    );
    let clones = format!("{root}/data/skill-sources");
    let profile = b.profile("p");
    let project = b.project(&profile, "x");
    let task = b.in_project(&profile, &project, "A");

    let mut v = t.add_source(&source, None, None).await.unwrap();
    let source_id = v.source.id.clone();
    let skill_id = v.skills[0].id.clone();
    assert_eq!(v.source.name, "repo");
    assert_eq!(v.skills[0].name, "ste-writer");
    assert_eq!(v.skills[0].source_id.as_deref(), Some(source_id.as_str()));
    assert_eq!(v.skills[0].description, "Writes in STE");
    assert!(exists(&format!("{clones}/{source_id}/scripts/lint.py")));
    assert!(!exists(&format!("{clones}/{source_id}.new")));
    assert_eq!(tag(t.add_source(&source, None, None).await), "ToolConflict");
    assert_eq!(
        tag(t.add_source(&source, Some("nope"), None).await),
        "SourceFailed"
    );
    assert_eq!(
        tag(t.add_source("ext::sh -c id", None, None).await),
        "ToolInvalid"
    );
    let empty = format!("{root}/empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(tag(t.add_source(&empty, None, None).await), "SourceFailed");
    assert_eq!(t.global().unwrap().skill_sources.len(), 1);

    let skills_dir = format!("{root}/data/projects/{project}/agent/.claude/skills/ste-writer");
    assert_eq!(t.for_run(&task).skills_dir, None);
    t.set_switch(&source_switch(&profile, &source_id)).unwrap();
    assert!(switches(&b, &profile).contains(&(skill_id.clone(), true)));
    assert!(t.for_run(&task).skills_dir.is_some());
    assert_eq!(
        super::read(&format!("{skills_dir}/scripts/lint.py")),
        "print('lint')\n"
    );
    assert_eq!(
        super::read(&format!("{skills_dir}/references/rules.md")),
        "rules\n"
    );
    assert!(!exists(&format!("{skills_dir}/.git")));
    t.set_switch(&item_switch(
        SwitchScope::Project,
        &project,
        &skill_id,
        Some(false),
    ))
    .unwrap();
    assert_eq!(t.for_run(&task).skills_dir, None);
    t.set_switch(&item_switch(
        SwitchScope::Project,
        &project,
        &skill_id,
        None,
    ))
    .unwrap();
    assert_eq!(
        tag(t.set_switch(&source_switch(&profile, "missing"))),
        "ToolNotFound"
    );

    let input = |c: String| SkillInput {
        content: Some(c),
        enabled: None,
    };
    assert_eq!(
        tag(t.update_skill(None, &skill_id, &input(skill_md("ste-writer", "mine")))),
        "ToolInvalid"
    );
    assert_eq!(tag(t.remove_skill(None, &skill_id)), "ToolInvalid");
    assert_eq!(
        tag(t.add_skill(None, &input(skill_md("ste-writer", "x")))),
        "ToolConflict"
    );

    write(&format!("{source}/scripts/lint.py"), "print('lint 2')\n");
    std::fs::remove_file(format!("{source}/references/rules.md")).unwrap();
    write(
        &format!("{source}/SKILL.md"),
        &skill_md("ste-writer", "Writes better"),
    );
    commit(&source, "more");
    v = t.update_source(&source_id).await.unwrap();
    assert_eq!(v.skills.len(), 1);
    assert_eq!(v.skills[0].id, skill_id);
    assert_eq!(v.skills[0].description, "Writes better");
    assert_eq!(v.source.error, None);
    t.for_run(&task);
    assert_eq!(
        super::read(&format!("{skills_dir}/scripts/lint.py")),
        "print('lint 2')\n"
    );
    assert!(!exists(&format!("{skills_dir}/references/rules.md")));

    let moved = format!("{source}-moved");
    std::fs::rename(&source, &moved).unwrap();
    assert_eq!(tag(t.update_source(&source_id).await), "SourceFailed");
    let failed = b.db.read(|c| rows::source(c, &source_id)).unwrap().unwrap();
    assert!(
        failed
            .error
            .clone()
            .unwrap_or_default()
            .contains("couldn't clone"),
        "{failed:?}"
    );
    assert_eq!(
        b.db.read(|c| rows::skills_of_source(c, &source_id))
            .unwrap()
            .len(),
        1
    );
    assert!(exists(&format!("{clones}/{source_id}/scripts/lint.py")));
    assert!(!exists(&format!("{clones}/{source_id}.new")));
    std::fs::rename(&moved, &source).unwrap();

    std::fs::create_dir_all(format!("{source}/skills/ste-writer")).unwrap();
    for entry in ["SKILL.md", "scripts"] {
        git(
            &source,
            &["mv", entry, &format!("skills/ste-writer/{entry}")],
        );
    }
    git(&source, &["commit", "-q", "-m", "move"]);
    v = t.update_source(&source_id).await.unwrap();
    assert_eq!(v.skills.len(), 1);
    assert_eq!(v.skills[0].id, skill_id);
    assert!(v.source.notes.is_empty());
    assert!(switches(&b, &profile).contains(&(skill_id.clone(), true)));
    t.for_run(&task);
    assert_eq!(
        super::read(&format!("{skills_dir}/scripts/lint.py")),
        "print('lint 2')\n"
    );

    git(&source, &["rm", "-rq", "skills/ste-writer"]);
    write(
        &format!("{source}/skills/fresh/SKILL.md"),
        &skill_md("fresh", "New"),
    );
    commit(&source, "restructure");
    v = t.update_source(&source_id).await.unwrap();
    assert_eq!(
        v.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["fresh"]
    );
    assert!(switches(&b, &profile).is_empty());
    assert_eq!(t.for_run(&task).skills_dir, None);
    assert!(!exists(&skills_dir));

    t.remove_source(&source_id).await.unwrap();
    assert!(t.global().unwrap().skill_sources.is_empty());
    assert!(b.db.read(|c| rows::skills(c, None)).unwrap().is_empty());
    assert!(!exists(&format!("{clones}/{source_id}")));
    assert_eq!(tag(t.remove_source(&source_id).await), "ToolNotFound");
}

#[tokio::test]
async fn doesnt_add_a_source_whose_skills_names_are_taken() {
    let b = Board::new(false);
    let t = &b.tools;
    t.add_skill(
        None,
        &SkillInput {
            content: Some(skill_md("ste-writer", "mine")),
            enabled: None,
        },
    )
    .unwrap();
    let source = repo_with(
        &b.root(),
        "repo",
        &[("SKILL.md", skill_md("ste-writer", "Writes in STE"))],
    );
    let Err(ToolError::Invalid(e)) = t.add_source(&source, None, None).await else {
        panic!("not refused")
    };
    assert!(
        e.reason.contains("no skills found") && e.reason.contains("already on this host"),
        "{}",
        e.reason
    );
    assert!(t.global().unwrap().skill_sources.is_empty());
    assert!(
        super::super::super::files::list(&format!("{}/data/skill-sources", b.root())).is_empty()
    );
}

#[tokio::test]
async fn keeps_a_sources_skills_that_swap_or_pass_on_names() {
    let b = Board::new(false);
    let t = &b.tools;
    let files: Vec<(String, String)> = ["alpha", "beta", "gamma"]
        .iter()
        .map(|n| (format!("skills/{n}/SKILL.md"), skill_md(n, n)))
        .collect();
    let files: Vec<(&str, String)> = files.iter().map(|(p, c)| (p.as_str(), c.clone())).collect();
    let source = repo_with(&b.root(), "repo", &files);
    let mut v = t.add_source(&source, None, None).await.unwrap();
    let before: std::collections::HashMap<String, String> = ids(&v).into_iter().collect();
    let profile = b.profile("p");
    t.set_switch(&source_switch(&profile, &v.source.id))
        .unwrap();
    let rename = |dir: &str, name: &str| {
        write(
            &format!("{source}/skills/{dir}/SKILL.md"),
            &skill_md(name, "renamed"),
        )
    };
    rename("alpha", "beta");
    rename("beta", "gamma");
    rename("gamma", "alpha");
    commit(&source, "rotate");
    v = t.update_source(&v.source.id).await.unwrap();
    assert!(v.source.notes.is_empty());
    assert_eq!(
        ids(&v),
        [
            ("alpha".into(), before["gamma"].clone()),
            ("beta".into(), before["alpha"].clone()),
            ("gamma".into(), before["beta"].clone())
        ]
    );
    let on = switches(&b, &profile);
    assert!(before.values().all(|id| on.contains(&(id.clone(), true))));
    rename("alpha", "alpha");
    rename("gamma", "beta");
    commit(&source, "swap");
    v = t.update_source(&v.source.id).await.unwrap();
    assert!(v.source.notes.is_empty());
    assert_eq!(v.skills.len(), 3);
    assert_eq!(switches(&b, &profile).len(), 3);
    t.add_skill(
        None,
        &SkillInput {
            content: Some(md("delta", "mine")),
            enabled: None,
        },
    )
    .unwrap();
    rename("alpha", "delta");
    commit(&source, "clash");
    v = t.update_source(&v.source.id).await.unwrap();
    assert_eq!(v.skills.len(), 2);
    assert!(v.source.notes[0].contains("already on this host"));
}

#[tokio::test]
async fn takes_a_sources_skills_from_a_subfolder() {
    let b = Board::new(false);
    let t = &b.tools;
    let mut files: Vec<(String, String)> = vec![];
    for lang in ["en", "zh"] {
        for name in ["research", "research-deep"] {
            files.push((
                format!("skills/research-{lang}/{name}/SKILL.md"),
                skill_md(name, &format!("{name} in {lang}")),
            ));
        }
        files.push((
            format!("skills/research-{lang}/research/scripts/run.sh"),
            format!("echo {lang}\n"),
        ));
    }
    let files: Vec<(&str, String)> = files.iter().map(|(p, c)| (p.as_str(), c.clone())).collect();
    let source = repo_with(&b.root(), "repo", &files);
    let v = t
        .add_source(&source, None, Some("skills/research-zh/"))
        .await
        .unwrap();
    assert_eq!(v.source.subdir.as_deref(), Some("skills/research-zh"));
    let described = |v: &SkillSourceSynced| {
        v.skills
            .iter()
            .map(|s| (s.name.clone(), s.description.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        described(&v),
        [
            ("research".into(), "research in zh".into()),
            ("research-deep".into(), "research-deep in zh".into())
        ]
    );
    assert!(v.source.notes.is_empty());
    assert_eq!(
        tag(t
            .add_source(&source, None, Some("skills/research-zh"))
            .await),
        "ToolConflict"
    );
    assert_eq!(
        tag(t
            .add_source(&source, None, Some("skills/research-fr"))
            .await),
        "SourceFailed"
    );
    std::os::unix::fs::symlink(format!("{source}/skills"), format!("{source}/linked")).unwrap();
    commit(&source, "link");
    assert_eq!(
        tag(t
            .add_source(&source, None, Some("linked/research-en"))
            .await),
        "SourceFailed"
    );
    assert_eq!(t.global().unwrap().skill_sources.len(), 1);
    write(
        &format!("{source}/skills/research-zh/research/SKILL.md"),
        &skill_md("research", "updated in zh"),
    );
    write(
        &format!("{source}/skills/research-en/research-report/SKILL.md"),
        &skill_md("research-report", "report in en"),
    );
    commit(&source, "more");
    let u = t.update_source(&v.source.id).await.unwrap();
    assert_eq!(
        described(&u),
        [
            ("research".into(), "updated in zh".into()),
            ("research-deep".into(), "research-deep in zh".into())
        ]
    );
    let clone = format!("{}/data/skill-sources/{}", b.root(), v.source.id);
    assert_eq!(
        super::read(&format!(
            "{clone}/skills/research-zh/research/scripts/run.sh"
        )),
        "echo zh\n"
    );
}
