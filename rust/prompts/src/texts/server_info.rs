//! What each of the board's MCP servers says it is in `initialize` (mcp/McpServers.ts `SERVER_INFO`): its
//! `serverInfo.name` and `instructions`, which Claude Code adds to the agent's system prompt.

/// The board's own server's.
pub const INSTRUCTIONS: &str = concat!(
    "Tools for the Huntaway board, a kanban board where each task is worked by its own Claude agent. ",
    "The board has a profile for each Claude login (e.g. work, personal), each with its own projects and tasks. Besides your own ",
    "profile's, you can use the boards of the profiles that let your agents in (each profile chooses which, in Settings → Profiles). ",
    "list_projects shows every project you can use, labelled with its profile and host. The other tools take a project or task ",
    "from any of them by id or key; an unqualified key means your own profile's board first, and one used on several other boards ",
    "must be qualified as <profile>:<key> (e.g. work:SD-3) or with the profile argument. A task created in another profile's ",
    "project runs under that profile's Claude login. Don't create a project the user refers to as if it existed: if ",
    "list_projects doesn't show it, it may be on a profile's board you can't use, so ask the user. To split a piece of work into ",
    "smaller tasks that are each reviewed and merged on their own and then land together, create them with merges_into that ",
    "task (new subprojects can't be made any more); group related tasks, across projects too, in a pen."
);

/// The gh server's; a run with a GitHub account is told which ([`gh_instructions`]).
pub const GH_INSTRUCTIONS: &str = "GitHub through the gh CLI, run outside any sandbox with the user's GitHub login. Use these tools instead of running gh in Bash (where it may not reach GitHub or its login, or act as the wrong account), and git_push instead of `git push` if that fails. They work in your working directory's repository by default; pass repo (OWNER/REPO) for another one, or dir to run in another checkout. pr_* tools take a pull request number, URL or branch, defaulting to the current branch's PR. For anything else, call the gh tool with gh's arguments.";

/// What the gh server tells a run whose tools act as `account`.
pub fn gh_instructions(account: Option<&str>) -> String {
    match account {
        None => GH_INSTRUCTIONS.to_string(),
        Some(a) => format!("{GH_INSTRUCTIONS} They act as the GitHub account {a}."),
    }
}

/// The desktop server's.
pub const DESKTOP_INSTRUCTIONS: &str = concat!(
    "`desktop` drives native apps on the desktop of the computer you run on, through Cua Driver. Use it only when the ",
    "shell, files or other tools can't do the job. Find the app with `windows` (or `apps`, then `launch`), `read` its ",
    "window's accessibility tree (start with `query` to keep it small; `since: \"latest\"` gets only what changed), then ",
    "`act` with a batch of steps on `element_token`s from that read: it reports what changed, so you rarely need another ",
    "read. Use `screen` to look, and pixels only for what the tree can't reach. Keep delivery in the background (the ",
    "default): don't bring windows to the front just to look, and use `delivery_mode: \"foreground\"` only when the user ",
    "allows it. Target windows by `pid` and `window_id`. Give each `act`, `launch` and `clipboard` an `op_id`; if an ",
    "answer is lost, call `op_status` with it instead of acting again. The person at this computer may be using it: ",
    "leave it as you found it (close the windows you opened, not theirs). If the screen is locked or another task is ",
    "using the desktop, stop and say so; don't try to unlock it."
);

/// HE-37: the spaces server's.
pub const SPACES_INSTRUCTIONS: &str = concat!(
    "`spaces` gives you Spaces: Linux desktops (Ubuntu with XFCE, Firefox and Chromium) in Docker on the board's host, each ",
    "with its own Cua Driver. `create_space` makes one and waits for it (with `reuse`, the default, one of that name is used ",
    "if it's there); `space_bash` runs a command in it as its desktop user. To use its desktop, call `space_list_tools` for ",
    "the driver's tools and `space_call_tool` to call them: `get_desktop_state` for a screenshot and its windows, ",
    "`get_window_state` with `query` for a window's accessibility tree, then `run_steps` with a batch of clicks and typing on ",
    "`element_token`s or pixels. Name a Space by its id or name. `space_view` gives the user a link to watch it. Stop or ",
    "delete the Spaces you made once you're done, unless the user wants to keep them; `delete_space` asks the user first. ",
    "To sign in to a website in a Space, `space_sign_in` types a password the user saved on the board, once they approve; ",
    "never ask the user for a password."
);

/// HE-62: the browser server's.
pub const BROWSER_INSTRUCTIONS: &str = concat!(
    "`browser` is your task's own web browser, which the user sees beside your thread on the board (streamed, or as a pane ",
    "of their desktop app). It runs on the board's host, so `localhost` and its ports are the ones your shell's servers ",
    "listen on. `navigate` loads a page (a port like 5173 opens http://localhost:5173) and waits for it; `snapshot` reads ",
    "the page as an outline with refs (e12); `click`, `type`, `press`, `hover` and `scroll` act on refs; `evaluate` runs ",
    "JavaScript in the page; `screenshot` shows it. Take a new snapshot after the page changes. Use it to check web work ",
    "you make, or to read a page the user points you to."
);

/// HE-148, HE-153: the images server's (images/tools.ts), which isn't a built-in one: a run is told them where it can
/// have images made.
pub const IMAGES_INSTRUCTIONS: &str = concat!(
    "`images` generates and edits images (illustrations, icons, textures, backgrounds, concept art) with the user's Antigravity account, ",
    "whatever agent you are. Each image goes in your project's gallery on the board, where the user sees every task's, and is attached to your ",
    "task. `generate_image` makes one from a description, `edit_image` edits an existing gallery image (by `id`) or a file in your workspace, ",
    "temp folder or task attachments (by `path`) into a new gallery image; both show you the result and put a copy in your temp folder, which ",
    "you can copy into the repository if the work needs it there. `list_images` and `get_image` find and fetch images the project already has. ",
    "Not for charts, diagrams or screenshots, which code draws exactly."
);

/// A built-in server's `serverInfo.name` and `instructions`, by its name (`huntaway`, `gh`, `desktop`, `spaces`,
/// `browser`); gh's are the ones without an account.
pub fn server_info(server: &str) -> Option<(&'static str, &'static str)> {
    match server {
        "huntaway" => Some(("huntaway", INSTRUCTIONS)),
        "gh" => Some(("huntaway-gh", GH_INSTRUCTIONS)),
        "desktop" => Some(("huntaway-desktop", DESKTOP_INSTRUCTIONS)),
        "spaces" => Some(("huntaway-spaces", SPACES_INSTRUCTIONS)),
        "browser" => Some(("huntaway-browser", BROWSER_INSTRUCTIONS)),
        _ => None,
    }
}
