//! The notes a run is told after its own prompt, each when it applies: a2uiNote.ts, browserNote.ts, codexPlanMode.ts,
//! desktopNote.ts, docsNote.ts, github.ts, spacesNote.ts, tempFolder.ts, profilesNote.ts.

use super::servers::{BROWSER_SERVER, DESKTOP_SERVER, DOCS_SERVER, GH_SERVER, SPACES_SERVER, tool};

/// Interactive replies, when the `a2ui` experiment is on (HE-77).
pub fn a2ui_note(codex: bool) -> String {
    let t = |x: &str| {
        if codex {
            format!("`huntaway.{x}`")
        } else {
            format!("mcp__huntaway__{x}")
        }
    };
    format!(
        concat!(
            "\n\nThe board draws interactive replies: an A2UI Express block between `<a2ui>` and `</a2ui>` lines in your reply ",
            "shows in the thread as UI in the board's look (cards, choices, forms, buttons), and what the user picks or fills in comes ",
            "back to you as their message. Use one when the user has something to choose, fill in or confirm, or a card says it better ",
            "than prose; not for ordinary answers, and not in place of request_user_input when you must stop for an answer. Before ",
            "your first block in a thread, read the rules with {}, and check a block with {} if you aren't sure of it."
        ),
        t("a2ui_rules"),
        t("a2ui_check")
    )
}

/// The task's own web browser (HE-62).
pub fn browser_note(codex: bool) -> String {
    let n = BROWSER_SERVER;
    let t = |x: &str| tool(codex, n, x);
    format!(
        concat!(
            "\n\nYour task has its own web browser, which the user sees beside your thread on the board, with the `{n}` MCP ",
            "server: {nav} opens a page (a port like 5173 opens http://localhost:5173 on this machine), {snap} ",
            "reads it as an outline with refs, {click}, {ty} and {press} act on it, and {shot} shows ",
            "it. Use it to check web work you make in a real browser, rather than a browser of your own (Playwright, a headless ",
            "Chrome you start), so the user can watch and take over."
        ),
        n = n,
        nav = t("navigate"),
        snap = t("snapshot"),
        click = t("click"),
        ty = t("type"),
        press = t("press"),
        shot = t("screenshot"),
    )
}

/// What a Codex run in plan mode is told (Claude Code tells Claude itself).
pub const CODEX_PLAN_MODE: &str = "\n\nYou are in plan mode: investigate and propose a plan, but don't change any files. The user will switch modes once they approve it.";

/// The desktop of `host`, the computer it runs on.
pub fn desktop_note(codex: bool, host: &str) -> String {
    let n = DESKTOP_SERVER;
    let t = |x: &str| tool(codex, n, x);
    format!(
        concat!(
            "\n\nYou can see and use the desktop of {host}, the computer you run on, with the `{n}` MCP server ({w}, ",
            "{r}, {a} and so on). Use it only for what needs a GUI, when the shell and other tools can't do it. ",
            "Someone may be using that desktop, and other tasks may need it: keep to the background (don't take focus or the ",
            "pointer unless the user allows it), leave it as you found it, and if the screen is locked or another task is using ",
            "it, say so rather than work around it."
        ),
        host = host,
        n = n,
        w = t("windows"),
        r = t("read"),
        a = t("act"),
    )
}

/// The board's docs server.
pub fn docs_note(codex: bool) -> String {
    let n = DOCS_SERVER;
    let tool = if codex {
        format!("`{n}.publish_document`")
    } else {
        format!("mcp__{n}__publish_document")
    };
    format!(
        concat!(
            "\n\nTo give the user a report, plan, research or other write-up to read, publish it as a document with the ",
            "`{n}` MCP server ({tool}; it's kept on this board, under your profile, with every version) and give them the ",
            "URL it returns, rather than leaving it only in a message or a file. Its form fields (`<Approval />`, inputs) ",
            "collect the user's answers: they come to the task when the user sends them, and `get_feedback` reads them."
        ),
        n = n,
        tool = tool
    )
}

/// GitHub for Claude Code, whose gh in Bash is turned away by a hook (github.ts `githubNote`).
pub fn github_note(account: Option<&str>) -> String {
    let n = GH_SERVER;
    let as_ = account
        .map(|a| format!(" as the GitHub account {a}"))
        .unwrap_or_default();
    format!(
        concat!(
            "\n\nFor GitHub (pull requests, issues, CI runs, the API), use the `{n}` MCP server's tools (mcp__{n}__pr_view, ",
            "pr_create, pr_checks and so on; mcp__{n}__gh runs any other gh command) rather than the gh CLI in Bash, which is ",
            "blocked here. They run gh outside the sandbox{as_}."
        ),
        n = n,
        as_ = as_
    )
}

/// GitHub for Codex, or an ACP agent (`acp`), told without Codex's apps (github.ts `codexGithubNote`).
pub fn codex_github_note(account: Option<&str>, acp: bool) -> String {
    let n = GH_SERVER;
    let as_ = account
        .map(|a| format!(" as the GitHub account {a}"))
        .unwrap_or_default();
    let other = if account.is_some() {
        " or would act as another account"
    } else {
        ""
    };
    format!(
        concat!(
            "\n\nFor GitHub, use the `{n}` MCP server's tools (e.g. `{n}.pr_view`, `{n}.pr_diff`), which run gh with ",
            "the user's login{as_}: don't run `gh` in your shell, which may not reach GitHub{other}{end}"
        ),
        n = n,
        as_ = as_,
        other = other,
        end = if acp {
            "."
        } else {
            ", and the codex_apps GitHub tools may not have access to this repository."
        }
    )
}

/// The Spaces of `host`, Linux desktops in Docker (HE-37).
pub fn spaces_note(codex: bool, host: &str) -> String {
    let n = SPACES_SERVER;
    let t = |x: &str| tool(codex, n, x);
    format!(
        concat!(
            "\n\nYou can make and use Spaces, Linux desktops in Docker on {host}, with the `{n}` MCP server: {create} ",
            "makes one (or reuses one of that name), {bash} runs commands in it, and {list} and ",
            "{call} drive its desktop through its Cua Driver (screenshots, clicks, typing). Use one when the work needs ",
            "a desktop or a machine of its own to try things on, not for what your own shell can do. {view} gives a link ",
            "for the user to watch it, and {sign} signs in to a website there with a password the user saved, once they approve. ",
            "Stop or delete the Spaces you made when you're done with them, unless the user wants to keep them."
        ),
        host = host,
        n = n,
        create = t("create_space"),
        bash = t("space_bash"),
        list = t("space_list_tools"),
        call = t("space_call_tool"),
        view = t("space_view"),
        sign = t("space_sign_in"),
    )
}

/// The task's temp folder, its `$TMPDIR`; `shared`: a review thread's, which is its task's.
pub fn temp_folder(dir: &str, shared: bool) -> String {
    format!(
        concat!(
            "\n\nYour temp folder is {dir} (`$TMPDIR` in your shell{shared}). ",
            "Put scratch files, logs and test data there rather than directly in /tmp. It's deleted once the task is done, so ",
            "don't keep anything there that's needed after that."
        ),
        dir = dir,
        shared = if shared {
            ", shared with the task's agent"
        } else {
            ""
        }
    )
}

/// Which other profiles' boards on this host the agent's tools reach (`shared`) and which they don't (`closed`).
pub fn profiles_note<S: AsRef<str>>(own: &str, shared: &[S], closed: &[S]) -> String {
    let join = |v: &[S]| v.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", ");
    let mut s = format!("\n\nYour profile on the board is \"{own}\".");
    if !shared.is_empty() {
        s += &format!(
            " Your board tools also reach these profiles' boards: {}.",
            join(shared)
        );
    }
    if !closed.is_empty() {
        s += &format!(
            concat!(
                " These profiles' boards don't let your agents in, so their projects aren't listed: {}. If the user mentions a ",
                "project you can't find, it may be on one of them: ask the user rather than creating it."
            ),
            join(closed)
        );
    }
    s
}
