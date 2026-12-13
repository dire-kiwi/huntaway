// What huntaway's agent/runner/launch.ts (and runs.ts `start`) wrote for a Claude run in each case of launch.test.ts:
// the arguments, the environment it added, spec.json, prompt, awaited, mcp.json and mcp-run.json, recorded by running
// the old launch under node with a stand-in ia-shim. Ids, folders and the secret are replaced by placeholders (RUN,
// TASK, /data, /repo, SECRET, PROMPT). The board server's tool list is its names only.

export interface LaunchGolden {
  readonly promptText: string
  readonly manifest: { readonly initializeResult: unknown; readonly toolsListResult: { readonly tools: ReadonlyArray<unknown> } }
  readonly task: { readonly kind: "task" | "review"; readonly merging: boolean; readonly session_id: string | null }
  readonly expected: {
    readonly program: string
    readonly args: ReadonlyArray<string>
    readonly env: Readonly<Record<string, string>>
    readonly cwd: string
    readonly spec: { readonly args: ReadonlyArray<string>; readonly config_dir: string | null; readonly cwd: string }
    readonly prompt: string
    readonly awaited: string | null
    readonly input: boolean
    readonly mcp: unknown
    readonly mcpRun: unknown
  }
}

const INSTRUCTIONS =
  "Tools for the Huntaway board, a kanban board where each task is worked by its own Claude agent. The board has a profile for each Claude login (e.g. work, personal), each with its own projects and tasks. Besides your own profile's, you can use the boards of the profiles that let your agents in (each profile chooses which, in Settings → Profiles). list_projects shows every project you can use, labelled with its profile and host. The other tools take a project or task from any of them by id or key; an unqualified key means your own profile's board first, and one used on several other boards must be qualified as <profile>:<key> (e.g. work:SD-3) or with the profile argument. A task created in another profile's project runs under that profile's Claude login. Don't create a project the user refers to as if it existed: if list_projects doesn't show it, it may be on a profile's board you can't use, so ask the user. To split a piece of work into smaller tasks that are each reviewed and merged on their own and then land together, create them with merges_into that task (new subprojects can't be made any more); group related tasks, across projects too, in a pen."

const BASE_TOOLS: ReadonlyArray<string> = [
  "request_user_input",
  "finish_work",
  "track_work",
  "untrack_work",
  "list_tracked_work",
  "wait",
  "background_wait",
  "list_projects",
  "list_tasks",
  "get_task",
  "get_task_field",
  "create_task",
  "update_task",
  "delete_task",
  "list_pens",
  "create_pen",
  "update_pen",
  "delete_pen",
  "send_to_task",
  "get_project",
  "update_project",
  "create_project",
  "list_automations",
  "create_automation",
  "update_automation",
  "delete_automation",
  "run_automation",
  "list_workflows",
  "create_workflow",
  "update_workflow",
  "delete_workflow",
  "run_workflow",
]

const REVIEW_TOOLS: ReadonlyArray<string> = [
  "request_user_input",
  "wait",
  "background_wait",
  "list_projects",
  "list_tasks",
  "get_task",
  "get_task_field",
  "get_project",
  "submit_review",
]

const manifestOf = (names: ReadonlyArray<string>) => ({
  initializeResult: {
    protocolVersion: "2025-11-25",
    capabilities: { tools: {} },
    serverInfo: { name: "huntaway", version: "0.1.0" },
    instructions: INSTRUCTIONS,
  },
  toolsListResult: { tools: names.map((name) => ({ name })) },
})

const BASE_MANIFEST = manifestOf(BASE_TOOLS)
const REVIEW_MANIFEST = manifestOf(REVIEW_TOOLS)

const GH_READ_ALLOWED: ReadonlyArray<string> = [
  "mcp__docs",
  "mcp__gh__pr_view",
  "mcp__gh__pr_list",
  "mcp__gh__pr_checks",
  "mcp__gh__pr_diff",
  "mcp__gh__issue_view",
  "mcp__gh__issue_list",
  "mcp__gh__run_list",
  "mcp__gh__run_view",
]

const BASE_ALLOWED: ReadonlyArray<string> = ["mcp__huntaway", ...GH_READ_ALLOWED]

const REVIEW_EXTRA_ALLOWED: ReadonlyArray<string> = [
  "Read",
  "Grep",
  "Glob",
  "Skill",
  "Agent",
  "Task",
  "Bash(git diff:*)",
  "Bash(git log:*)",
  "Bash(git show:*)",
  "Bash(git status:*)",
  "Bash(git merge-base:*)",
  "Bash(git rev-parse:*)",
  "Bash(gh pr view:*)",
  "Bash(gh pr diff:*)",
  "Bash(gh pr list:*)",
  "Bash(gh pr checks:*)",
]

const REVIEW_DISALLOWED =
  "Edit Write NotebookEdit mcp__gh__pr_create mcp__gh__pr_comment mcp__gh__pr_edit mcp__gh__pr_merge mcp__gh__issue_create mcp__gh__issue_comment mcp__gh__api mcp__gh__gh mcp__gh__git_push"

const GH_HOOK = {
  matcher: "Bash",
  hooks: [{ type: "command", command: "'/opt/huntaway/bin/huntaway' gh-hook", timeout: 10 }],
}

const HOOK_FALLBACK =
  " || { [ $? -eq 2 ] || echo 'The user'\\''s approval rules couldn'\\''t be checked for this call (their hook failed), so it was refused. Don'\\''t try another way to do the same thing: tell the user the rules'\\'' hook isn'\\''t working.' >&2; exit 2; }"

const approvalHook = (matcher: string, rules: ReadonlyArray<{ readonly tool: string; readonly decision: string }>) => ({
  matcher,
  hooks: [{ type: "command", command: `'/opt/huntaway/bin/huntaway' approval-hook '${JSON.stringify(rules)}'${HOOK_FALLBACK}`, timeout: 30 }],
})

const DEFAULT_APPROVAL_RULES = [
  { tool: "mcp__google__search*", decision: "allow" },
  { tool: "mcp__google__get*", decision: "allow" },
  { tool: "mcp__google__list*", decision: "allow" },
  { tool: "mcp__google__read*", decision: "allow" },
  { tool: "mcp__google__check*", decision: "allow" },
  { tool: "mcp__google__query*", decision: "allow" },
  { tool: "mcp__google__*draft*", decision: "allow" },
  { tool: "mcp__google__*send*", decision: "ask" },
  { tool: "mcp__google__create*event*", decision: "ask" },
  { tool: "mcp__google__modify*event*", decision: "ask" },
  { tool: "mcp__google__update*event*", decision: "ask" },
  { tool: "mcp__google__delete*event*", decision: "ask" },
  { tool: "mcp__google__*share*", decision: "ask" },
  { tool: "mcp__google__*add*permission*", decision: "ask" },
  { tool: "mcp__google__*update*permission*", decision: "ask" },
  { tool: "mcp__google__*remove*permission*", decision: "ask" },
  { tool: "mcp__google__set*permission*", decision: "ask" },
  { tool: "mcp__google__*message*label*", decision: "ask" },
  { tool: "mcp__google__manage*", decision: "ask" },
  { tool: "mcp__google__update*file*", decision: "ask" },
  { tool: "mcp__google__create*filter*", decision: "ask" },
  { tool: "mcp__google__*transfer*", decision: "ask" },
  { tool: "mcp__google__*trash*", decision: "never" },
  { tool: "mcp__google__*delete*mail*", decision: "never" },
  { tool: "mcp__google__*mail*delete*", decision: "never" },
  { tool: "mcp__google__*delete*message*", decision: "never" },
  { tool: "mcp__google__*delete*file*", decision: "never" },
  { tool: "mcp__google__*delete*drive*", decision: "never" },
  { tool: "mcp__google__*drive*delete*", decision: "never" },
] as const

const BASE_ENV: Readonly<Record<string, string>> = {
  CLAUDE_CODE_ENABLE_TASKS: "0",
  CLAUDE_CODE_ENABLE_TODO_TOOLS: "1",
  HUNTAWAY_TASK_ID: "TASK",
  MCP_TOOL_TIMEOUT: "86400000",
  TMPDIR: "/tmp/ha-0/TASKTMP",
}

const BASE_MCP_SERVERS = {
  docs: { headers: { Authorization: "Bearer SECRET" }, type: "http", url: "/api/mcp/RUN/docs" },
  gh: { headers: { Authorization: "Bearer SECRET" }, timeout: 900000, type: "http", url: "/api/mcp/RUN/gh" },
}

const TASK_FIRST_PROMPT = "# WEB-1: Fix it\n\n---\n\nStart working on this task.\n\nhello\n"

const streamPrompt = (manifest: LaunchGolden["manifest"], promptText: string): string => {
  const initLine = JSON.stringify({
    type: "control_request",
    request_id: "huntaway-init-RUN",
    request: {
      subtype: "initialize",
      sdkMcpServers: ["huntaway"],
      sdkMcpServerConfigs: { huntaway: { timeout: 86400000, disableAutoBackground: true } },
      sdkMcpServerManifests: { huntaway: manifest },
    },
  })
  const userLine = JSON.stringify({
    type: "user",
    uuid: "PROMPT",
    message: { role: "user", content: promptText },
  })
  return `${initLine}\n${userLine}\n`
}

interface GoldenOptions {
  readonly promptText?: string
  readonly manifest?: LaunchGolden["manifest"]
  readonly task?: Partial<LaunchGolden["task"]>
  readonly permissionMode?: string
  readonly permissionPromptTool?: boolean
  readonly extraHooks?: ReadonlyArray<unknown>
  readonly allowedTools?: ReadonlyArray<string>
  readonly disallowedTools?: string
  readonly effort?: string
  readonly addDirs?: ReadonlyArray<string>
  readonly input?: boolean
  readonly env?: Readonly<Record<string, string>>
  readonly cwd?: string
  readonly configDir?: string | null
  readonly extraMcpServers?: Readonly<Record<string, unknown>>
}

const golden = (opts: GoldenOptions = {}): LaunchGolden => {
  const promptText = opts.promptText ?? TASK_FIRST_PROMPT
  const manifest = opts.manifest ?? BASE_MANIFEST
  const task: LaunchGolden["task"] = { kind: "task", merging: false, session_id: null, ...opts.task }
  const input = opts.input ?? true
  const cwd = opts.cwd ?? "/repo"
  const args: Array<string> = [
    "-p",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    ...(input ? ["--input-format", "stream-json", "--replay-user-messages"] : []),
    "--append-system-prompt-file",
    "/data/runs/RUN/system-prompt.md",
    "--permission-mode",
    opts.permissionMode ?? "default",
    ...((opts.permissionPromptTool ?? input) ? ["--permission-prompt-tool", "stdio"] : []),
    "--settings",
    JSON.stringify({ hooks: { PreToolUse: [GH_HOOK, ...(opts.extraHooks ?? [])] } }),
    "--allowedTools",
    ...(opts.allowedTools ?? BASE_ALLOWED),
    ...(opts.disallowedTools !== undefined ? ["--disallowedTools", opts.disallowedTools] : []),
    ...(task.session_id !== null ? ["--resume", task.session_id] : []),
    "--model",
    "opus",
    "--effort",
    opts.effort ?? "high",
    ...(opts.addDirs ?? []).flatMap((dir) => ["--add-dir", dir]),
    "--add-dir",
    "/tmp/ha-0/TASKTMP",
    "--mcp-config",
    "/data/runs/RUN/mcp.json",
  ]
  return {
    promptText,
    manifest,
    task,
    expected: {
      program: "claude",
      args,
      env: opts.env ?? BASE_ENV,
      cwd,
      spec: { args, config_dir: opts.configDir ?? null, cwd },
      prompt: input ? streamPrompt(manifest, promptText) : promptText,
      awaited: input ? "PROMPT" : null,
      input,
      mcp: { mcpServers: { ...BASE_MCP_SERVERS, ...opts.extraMcpServers } },
      mcpRun: { cwd, github_account: null, review: task.kind === "review", in_process: input, desktop: false },
    },
  }
}

export const launchGoldens: Readonly<Record<string, LaunchGolden>> = {
  "a task's first run": golden(),
  "a resumed session with a model and effort": golden({
    promptText: "hello",
    task: { session_id: "s1" },
    effort: "max",
  }),
  "auto mode": golden({
    permissionMode: "auto",
    allowedTools: [...BASE_TOOLS.filter((name) => name !== "wait").map((name) => `mcp__huntaway__${name}`), ...GH_READ_ALLOWED],
  }),
  "bypass without rules": golden({
    permissionMode: "bypassPermissions",
    permissionPromptTool: false,
  }),
  "plan mode with minimal effort": golden({
    permissionMode: "plan",
    effort: "low",
  }),
  "a merging task": golden({
    task: { merging: true },
    allowedTools: [...BASE_ALLOWED, "mcp__gh__pr_merge"],
  }),
  "a compaction": golden({
    promptText: "/compact keep the API notes",
    task: { session_id: "s1" },
    input: false,
    extraMcpServers: {
      huntaway: { headers: { Authorization: "Bearer SECRET" }, timeout: 86400000, type: "http", url: "/api/mcp/RUN/huntaway" },
    },
  }),
  "a labelled task": golden({
    addDirs: ["/data/documents/TASK"],
  }),
  "a review thread": golden({
    promptText: "hello",
    manifest: REVIEW_MANIFEST,
    task: { kind: "review" },
    allowedTools: [...BASE_ALLOWED, ...REVIEW_EXTRA_ALLOWED],
    disallowedTools: REVIEW_DISALLOWED,
  }),
  "a scratch task": golden({
    promptText: "# T-0: Fix it\n\n---\n\nStart working on this task.\n\nhello\n",
    cwd: "/data/profiles/2aa06063-514e-4f16-9759-19a2db28d7c4/scratch",
  }),
  "a config with its own folder and a proxy": golden({
    configDir: "~/.claude-work",
    env: {
      ANTHROPIC_API_KEY: "",
      ANTHROPIC_AUTH_TOKEN: "k-123",
      ANTHROPIC_BASE_URL: "https://proxy.example/v1",
      ...BASE_ENV,
      CLAUDE_CONFIG_DIR: "/home/me/.claude-work",
    },
  }),
  "the assistant, with the default approval rules": golden({
    promptText: "hello",
    cwd: "/data/assistants/TASK",
    extraHooks: [approvalHook("^(?:[mM][cC][pP]__[gG][oO][oO][gG][lL][eE](?:__[\\s\\S]*)?)$", DEFAULT_APPROVAL_RULES)],
  }),
  "the assistant in bypass, with rules that ask and refuse": golden({
    promptText: "hello",
    cwd: "/data/assistants/TASK",
    permissionMode: "bypassPermissions",
    permissionPromptTool: true,
    extraHooks: [
      approvalHook("*", [
        { tool: "Bash", decision: "ask" },
        { tool: "WebFetch", decision: "never" },
        { tool: "mcp__github__*", decision: "ask" },
      ]),
    ],
    disallowedTools: "WebFetch",
  }),
}
