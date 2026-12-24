//! What a run of Codex's is started with.

use super::dir::Spec;
use super::launch::{Common, Prepared, common, own, stack_dirs, start_row};
use super::run::{self, Run};
use crate::agents::codex::{launch as codex, queries};
use crate::agents::{approvals, models};
use crate::app::App;
use crate::contract::types::{Agent, PermissionMode, TaskKind};
use crate::error::Res;
use crate::platform::proc::proc;
use crate::platform::row::Cols;
use crate::platform::text::some;
use crate::telemetry;

/// Folders of the agents' own, which a reviewer's sandbox keeps as they are.
const AGENT_DIRS: [&str; 4] = [".git", ".claude", ".codex", ".agents"];
const MAX_IGNORED_DIRS: usize = 200;

async fn git(cwd: &str, args: &[&str], stdin: Option<&str>) -> Option<String> {
    let mut git = proc("git").args(args.iter().copied()).cwd(cwd);
    if let Some(stdin) = stdin {
        git = git.stdin(stdin);
    }
    git.run().await.ok().filter(crate::platform::proc::Out::ok).map(|o| o.stdout)
}
async fn git_dir(cwd: &str) -> Option<String> {
    git(cwd, &["rev-parse", "--path-format=absolute", "--git-common-dir"], None).await.and_then(|d| some(&d))
}
/// The folders git ignores, such as a build's.
async fn ignored_dirs(cwd: &str) -> Vec<String> {
    let listed = git(cwd, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"], None).await.unwrap_or_default();
    let dirs = listed.split('\0').filter_map(|p| p.strip_suffix('/'));
    let dirs: Vec<&str> = dirs.filter(|p| !p.split('/').any(|part| AGENT_DIRS.contains(&part))).take(MAX_IGNORED_DIRS).collect();
    if dirs.is_empty() {
        return vec![];
    }
    let ignored = git(cwd, &["check-ignore", "-z", "--stdin"], Some(&dirs.join("\0"))).await.unwrap_or_default();
    ignored.split('\0').filter(|p| !p.is_empty()).map(|p| format!("{cwd}/{p}")).collect()
}
/// The package managers' caches, which exist from now on.
fn cache_dirs(home: &str) -> Vec<String> {
    let base = |name: &str, usual: &str| std::env::var(name).ok().filter(|d| d.starts_with('/')).unwrap_or_else(|| format!("{home}/{usual}"));
    let (cargo, data) = (base("CARGO_HOME", ".cargo"), base("XDG_DATA_HOME", ".local/share"));
    let all = [base("XDG_CACHE_HOME", ".cache"), format!("{home}/.npm"), format!("{cargo}/registry"), format!("{cargo}/git"), format!("{data}/pnpm")];
    all.into_iter().filter(|d| std::fs::create_dir_all(d).is_ok()).collect()
}

pub async fn prepare(app: &App, run: &Run, text: &str) -> Res<Prepared> {
    let (c, mut l) = common(app, run, text, true, false).await?;
    let Common { task, project, profile, host, config, docs, granted, started } = c;
    let shared = [project.as_ref().and_then(|p| p.model.as_ref()), profile.default_model.as_ref(), host.default_model.as_ref()];
    let model = own(task.model.as_ref()).or_else(|| shared.into_iter().filter_map(own).find(|m| !models::is_claude(m)));
    let asked = task.effort.map(|e| e.as_str()).or(host.default_effort.map(|e| e.as_str())).map(str::to_owned);
    let alias = model.as_deref().is_some_and(models::is_codex_alias);
    let offered = match &config {
        Some(config) if asked.is_some() || alias => queries::models(app, config).await.unwrap_or_default(),
        _ => vec![],
    };
    let ids: Vec<String> = offered.iter().map(|m| m.id.clone()).collect();
    l.model = model.map(|m| models::latest_codex(&ids, &m).map_or(m.clone(), str::to_owned));
    l.effort = codex::effort(asked, l.model.as_deref(), &offered);

    let cwd = app.config.expand(&l.cwd);
    let git_dir = git_dir(&cwd).await;
    let cache_dirs = cache_dirs(&app.config.home);
    let mut work_dirs: Vec<String> = app.read(|t| stack_dirs(t, &task))?.iter().map(|d| app.config.expand(d)).collect();
    for dir in granted.iter().filter_map(|t| t.worktree_path.as_ref()).map(|d| app.config.expand(d)) {
        let common = self::git_dir(&dir).await;
        for dir in std::iter::once(dir).chain(common) {
            if Some(&dir) != git_dir.as_ref() && !work_dirs.contains(&dir) {
                work_dirs.push(dir);
            }
        }
    }
    let review_filesystem = if task.kind == TaskKind::Review && l.mode != PermissionMode::BypassPermissions {
        let write = cache_dirs.iter().cloned().chain(ignored_dirs(&cwd).await).collect();
        codex::review_filesystem(write, std::iter::once(cwd.clone()).chain(git_dir.clone()).collect())
    } else {
        std::collections::BTreeMap::new()
    };
    let rewind = task.rewind.clone().filter(|r| task.session_id.as_ref() == Some(&r.session));
    let (rules, began, overrides) = app.read(|t| {
        let began = task.session_id.as_ref().map_or(Ok(None), |s| run::session_start(t, &task.id, s))?;
        let overrides = telemetry::codex_overrides(app, t, &task.id, &run.id, l.config_dir.as_deref());
        Ok((approvals::for_task(t, &task)?, began, overrides))
    })?;
    let extra = codex::Extra {
        program: app.config.codex_bin.clone(),
        rules,
        git_dir,
        cache_dirs,
        work_dirs,
        documents_dir: docs.clone().filter(|d| *d != l.cwd),
        review_filesystem,
        session_board_tools: began.is_some_and(|r| r.board_tools),
        revert_before_turn: rewind.as_ref().and_then(|r| r.before_turn.clone()),
        config_overrides: overrides,
    };
    let cols = Cols::new().set("config_dir", l.config_dir.as_deref().unwrap_or_default()).set("effort", l.effort.as_deref().unwrap_or_default());
    let told = start_row(Agent::Codex, run, &task, &l);
    let (spec, board_tools): (Spec, bool) = codex::launch(&task, l, extra)?;
    app.tx(|t| run::update(t, &run.id, &cols.set("board_tools", board_tools)))?;
    Ok(Prepared { told, spec, writes_documents: docs.is_some(), rewind, started })
}
