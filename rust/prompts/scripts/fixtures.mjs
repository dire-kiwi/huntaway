#!/usr/bin/env node
// Writes huntaway-prompts' golden fixtures from the TypeScript server's prompts (apps/server/src/prompts and
// apps/server/src/agents/prompts), so the Rust is checked against what the TypeScript gives for the same inputs.
//
//   tests/fixtures/prompts.json   [{ fn, args, out }]: `fn` is the Rust function (or `const` and a constant's name),
//                                 `args` its arguments as JSON, `out` what the TypeScript gave
//
// Run from anywhere, after `pnpm install`: `node rust/prompts/scripts/fixtures.mjs`. The system prompts' cases are the
// ones of agents/prompts/system.test.ts, and each is checked here against its golden (fixtures/systemPrompts.ts) first.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const crate = join(here, "..")
const root = join(crate, "..", "..")
const src = join(root, "apps", "server", "src")
const P = async (name) => import(join(src, "prompts", `${name}.ts`))
const A = async (name) => import(join(src, "agents", "prompts", `${name}.ts`))

const { threadKindOf } = await import(join(root, "packages", "contracts", "src", "index.ts"))
const { a2uiNote } = await P("a2uiNote")
const { artifact } = await P("artifact")
const { askAndFinish } = await P("askAndFinish")
const { assistant } = await P("assistant")
const { boardTools } = await P("boardTools")
const { browserNote } = await P("browserNote")
const { usageLimitReset, dependenciesMerged } = await P("carryOn")
const { codeTask, stackNote } = await P("codeTask")
const { codexPlanMode } = await P("codexPlanMode")
const { coordinate } = await P("coordinate")
const { delegation } = await P("delegation")
const { desktopNote } = await P("desktopNote")
const { diagram } = await P("diagram")
const { docsNote } = await P("docsNote")
const { documentGuide, documentsNamed, publishGuide } = await P("documentGuide")
const { documentsOnly } = await P("documentsOnly")
const { githubNote, codexGithubNote } = await P("github")
const { group } = await P("group")
const { labels } = await P("labels")
const { learningThread, learningBuilder, LEARNING_BUILDER, BUILDER_KEPT_FROM } = await P("learning")
const { lostBackground } = await P("lostBackground")
const memoryTs = await P("memory")
const { mentionedProject, mentionedTask, mentionsNote: mentionsLines } = await P("mentions")
const merge = await P("merge")
const approval = await P("mergeApproval")
const { penBrief } = await P("penBrief")
const { pens } = await P("pens")
const { pen } = await P("pen")
const planAnswer = await P("planAnswer")
const { planCommand } = await P("planCommand")
const { planFeedback } = await P("planFeedback")
const { profilesNote } = await P("profilesNote")
const defaults = await P("projectDefaults")
const prs = await P("pullRequests")
const { questionReply } = await P("questionReply")
const { quote, cutChars, clip } = await P("quote")
const { restack } = await P("restack")
const { reviewFixes, reviewFound, reviewIssues } = await P("reviewFixes")
const { reviewThread } = await P("reviewThread")
const { review, reviewSkills, userSaid } = await P("review")
const { routine } = await P("routine")
const { scratch } = await P("scratch")
const servers = await P("servers")
const { setNote } = await P("setNote")
const { setupThread } = await P("setupThread")
const { spacesNote } = await P("spacesNote")
const { stackBrief, heldBrief } = await P("stackBrief")
const { stackThread } = await P("stackThread")
const { stackTitle } = await P("stackTitle")
const { startPrompt } = await P("startPrompt")
const { summary, SUMMARY_WRITING } = await P("summary")
const { tempFolder } = await P("tempFolder")
const titles = await P("titles")
const todo = await P("todoNudge")
const { workflowDone, workflowMergeFinish } = await P("workflowDone")
const { workflowFixes, numbered } = await P("workflowFixes")
const { workflowStep, workflowQuote } = await P("workflowStep")
const { keyPrefix } = await A("context")
const { mentionKeys, mentionsNote } = await A("mentions")
const project = await A("project")
const start = await A("start")
const { basePrompt, systemPrompt } = await A("system")
const { systemPromptGoldens } = await import(join(src, "agents", "prompts", "fixtures", "systemPrompts.ts"))

const cases = []
/** A case: the Rust function `fn` with `args` should give `out`, what the TypeScript gave. */
const add = (fn, args, out) => cases.push({ fn, args, out })
const constant = (name, value) => add("const", [name], value)

// ---------------------------------------------------------------- constants

for (const [name, value] of Object.entries({
  BOARD_SERVER: servers.BOARD_SERVER,
  GH_SERVER: servers.GH_SERVER,
  DOCS_SERVER: servers.DOCS_SERVER,
  DESKTOP_SERVER: servers.DESKTOP_SERVER,
  SPACES_SERVER: servers.SPACES_SERVER,
  BROWSER_SERVER: servers.BROWSER_SERVER,
  ARTIFACT: artifact,
  DIAGRAM: diagram,
  PLAN_FEEDBACK: planFeedback,
  BOARD_TOOLS: boardTools,
  COORDINATE: coordinate,
  CODEX_PLAN_MODE: codexPlanMode,
  USAGE_LIMIT_RESET: usageLimitReset,
  DEPENDENCIES_MERGED: dependenciesMerged,
  PLAN_APPROVED_LATE: planAnswer.planApprovedLate,
  DEFAULT_START: defaults.DEFAULT_START,
  DEFAULT_REVIEW: defaults.DEFAULT_REVIEW,
  DEFAULT_MERGE: defaults.DEFAULT_MERGE,
  PROJECT_PROMPT_DEFAULTS: defaults.PROJECT_PROMPT_DEFAULTS,
  SUMMARY_WRITING,
  LEARNING_BUILDER,
  BUILDER_KEPT_FROM,
  STEP_OUT: merge.STEP_OUT,
  MERGE_DONE: merge.MERGE_DONE,
  MERGE_MERGED_INTO: merge.mergeMergedInto,
  MERGE_AWAITS_APPROVAL: approval.mergeAwaitsApproval,
  MERGE_NEEDS_APPROVAL: approval.mergeNeedsApproval,
  TITLE_FROM_DESCRIPTION: titles.titleFromDescription,
  TITLE_REFRESH: titles.titleRefresh,
  STACK_TITLE: stackTitle,
  TODO_NUDGE: todo.TODO_NUDGE,
  UNTRUSTED_TAG: prs.UNTRUSTED_TAG,
  USER_FILE: memoryTs.USER_FILE,
  MEMORY_FILE: memoryTs.MEMORY_FILE,
  LOG_DIR: memoryTs.LOG_DIR,
  MEMORY_CAP: memoryTs.MEMORY_CAP,
  MEMORY_CAP_BYTES: memoryTs.MEMORY_CAP_BYTES,
  UPDATE_TAG: memoryTs.UPDATE_TAG,
  NOTES_TAG: memoryTs.NOTES_TAG,
  NOTE_TYPES: memoryTs.NOTE_TYPES,
  LOST_NOTE_ITEMS: start.LOST_NOTE_ITEMS,
}))
  constant(name, value)

// ---------------------------------------------------------------- notes

for (const codex of [false, true]) {
  add("a2ui_note", [codex], a2uiNote(codex))
  add("browser_note", [codex], browserNote(codex))
  add("desktop_note", [codex, "box"], desktopNote(codex, "box"))
  add("docs_note", [codex], docsNote(codex))
  add("spaces_note", [codex, "studio"], spacesNote(codex, "studio"))
}
for (const account of [null, "octo"]) {
  add("github_note", [account], githubNote(account))
  for (const acp of [false, true]) add("codex_github_note", [account, acp], codexGithubNote(account, acp))
}
for (const shared of [false, true]) add("temp_folder", ["/tmp/ha-1/abc", shared], tempFolder("/tmp/ha-1/abc", shared))
for (const [shared, closed] of [
  [[], []],
  [["work", "lab"], []],
  [[], ["secret"]],
  [["work"], ["secret", "lab"]],
])
  add("profiles_note", ["personal", shared, closed], profilesNote("personal", shared, closed))

// ---------------------------------------------------------------- documents

const files = {
  none: [],
  plan: [["plan", "/d/plan.html"]],
  artifact: [["artifact", "/d/artifact.html"]],
  two: [
    ["plan", "/d/plan.html"],
    ["diagram", "/d/diagram.mmd"],
  ],
  three: [
    ["artifact", "/d/a.html"],
    ["diagram", "/d/d.mmd"],
    ["plan", "/d/p.html"],
  ],
}
for (const f of Object.values(files)) {
  add("documents_named", [f], documentsNamed(f))
  add("publish_guide", [f], publishGuide(f))
  add("labels", [f], labels(f))
}
for (const label of ["plan", "artifact", "diagram"]) for (const only of [false, true]) add("document_guide", [label, only], documentGuide(label, only))
for (const [file, rest, told] of [
  ["/d/plan.html", "", true],
  ["/d/plan.html", "the X API", true],
  ["/d/plan.html", "", false],
  ["/d/plan.html", "the X API", false],
])
  add("plan_command", [file, rest, told], planCommand(file, rest, told))
const groupProjects = [
  { name: "Web", key: "WEB", repo_path: "/src/web" },
  { name: "Api", key: "API", repo_path: "/src/api" },
]
for (const facts of [
  { key: "WEB-12", title: "Plan search", id: "t1", files: files.plan, project: { name: "Web", repo_path: "/src/web" }, group: null },
  { key: "G-3", title: "Draw it", id: "t2", files: files.three, project: null, group: { name: "Shop", projects: groupProjects } },
  { key: "G-3", title: "Draw it", id: "t2", files: files.artifact, project: null, group: { name: "Shop", projects: [] } },
  { key: "T-4", title: "Nothing", id: "t3", files: [], project: null, group: null },
])
  add("documents_only", [facts], documentsOnly(facts))

// ---------------------------------------------------------------- common

add("ask_and_finish", ["what you did"], askAndFinish("what you did"))
for (const [codex, acp] of [
  [false, false],
  [true, false],
  [true, true],
  [false, true],
])
  add("delegation", ["your own notes", codex, acp], delegation("your own notes", codex, acp))
for (const lost of [
  [],
  [{ kind: "shell", label: "npm run dev" }],
  [
    { kind: "shell", label: "npm run dev", running: true },
    { kind: "subagent", label: "Look it up", running: false },
    { kind: "other", label: "watch" },
  ],
  [{ kind: "shell", label: "vite", running: true }],
])
  add("lost_background", [lost], lostBackground(lost))
for (const board of [null, "work"]) {
  add("mentioned_project", ["HA", "Huntaway", "/src/ha", board], mentionedProject("HA", { name: "Huntaway", repo_path: "/src/ha" }, board))
  for (const p of [null, "Huntaway"])
    add("mentioned_task", ["HA-2", "Fix the board", "in_review", p, board], mentionedTask("HA-2", { title: "Fix the board", status: "in_review" }, p, board))
}
for (const lines of [[], ["- HA: x"], ["- HA: x", "- HA-2: y"]]) add("mentions_lines", [lines], mentionsLines(lines))
for (const fb of [null, "Split it in two."]) {
  add("keep_planning_note", [fb], planAnswer.keepPlanningNote(fb))
  add("keep_planning_late", [fb], planAnswer.keepPlanningLate(fb))
}
for (const answered of [
  [{ question: "Which one?", answers: ["A", "B"] }],
  [{ question: "Which one?", answers: [] }],
  [
    { question: "Which one?", answers: ["A"] },
    { question: "Why?", answers: [] },
  ],
])
  add("late_answers", [answered], planAnswer.lateAnswers(answered))
for (const facts of [
  { key: "WEB-12", title: "Fix it", description: "It's broken.", links: [], instructions: "Start working on this task.", text: "", command: false },
  { key: "WEB-12", title: "Fix it", description: "  \n ", links: [], instructions: "Go.", text: "Only the server.", command: false },
  {
    key: "S-1",
    title: "Ask",
    description: "\n  Look at it.  \n",
    links: [
      { provider: "asana", title: "Fix signup", url: "https://app.asana.com/0/1/12" },
      { provider: "linear", title: "", url: "https://linear.app/x/1" },
    ],
    instructions: "Go.",
    text: "/code-review the server",
    command: true,
  },
])
  add("start_prompt", [facts], startPrompt(facts))

// ---------------------------------------------------------------- threads

for (const facts of [
  { number: 1, id: "a1", workDir: "assistants/a1", codex: false },
  { number: 2, id: "a1", workDir: null, codex: true },
  { number: 3, id: "a1", workDir: null, codex: true, acp: true },
])
  add("assistant", [facts], assistant(facts))
for (const facts of [
  { number: 1, title: "Plan it", id: "g1", group: "Shop", projects: [] },
  {
    number: 1,
    title: "Plan it",
    id: "g1",
    group: "Shop",
    projects: [
      { name: "Web", key: "WEB", id: "pr", repo_path: "/src/web" },
      { name: "Api", key: "API", id: "ap", repo_path: "/src/api" },
    ],
  },
])
  add("group", [facts], group(facts))
for (const facts of [
  { number: 3, id: "p1", codex: false },
  { number: 3, id: "p1", codex: true },
  { number: 3, id: "p1", codex: true, acp: true },
]) {
  add("pen", [facts], pen(facts))
  add("pens", [facts], pens(facts))
}
const penTask = (o) => ({ key: "WEB-1", status: "in_progress", running: false, project: "Web", title: "Fix it", ...o })
for (const p of [
  null,
  { name: "Today", id: "p1", active: true, tasks: [] },
  { name: "Later", id: "p2", active: false, tasks: [penTask({ running: true })] },
  { name: "Today", id: "p1", active: true, tasks: [penTask({}), penTask({ key: "S-3", status: "todo", project: "no project", title: "Notes" })] },
])
  add("pen_brief", [p], penBrief(p))
for (const facts of [
  { number: 2, id: "r1", parentId: "a1", workDir: "assistants/a1" },
  { number: 2, id: "r1", parentId: "a1", workDir: null },
])
  add("routine", [facts], routine(facts))
for (const facts of [
  { key: "S-1", title: "Ask", id: "s1", sharedFolder: false, project: null },
  { key: "S-1", title: "Ask", id: "s1", sharedFolder: true, project: null },
  { key: "WEB-2", title: "Ask", id: "s2", sharedFolder: false, project: { name: "Web", key: "WEB", id: "pr", repo_path: "/src/web" } },
])
  add("scratch", [facts], scratch(facts))
for (const role of ["review", "summary", "workflow"])
  for (const worktree of [null, { path: null, branch: null }, { path: "/w/3", branch: "ia/web-3" }]) {
    const facts = { role, key: "WEB-3", title: "Fix it", worktree }
    add("review_thread", [facts], reviewThread(facts))
  }

// ---------------------------------------------------------------- code tasks, sets, stacks

const codeFacts = (o) => ({
  key: "WEB",
  number: 7,
  title: "Fix it",
  project: { name: "Web", repo_path: "/src/web", base_branch: "main" },
  pullRequests: true,
  worktree_path: null,
  branch: null,
  base_branch: null,
  start_from: null,
  merges_into: null,
  github_stack: null,
  target: null,
  github: null,
  ghTools: false,
  boardPr: false,
  ...o,
})
const gh = { remote: "origin", repo: "o/web" }
const wt = { worktree_path: "/w/7", branch: "ia/web-7" }
for (const facts of [
  codeFacts({ project: null, key: "T" }),
  codeFacts({ worktree_path: "/w/7" }),
  codeFacts({ ...wt, github: gh }),
  codeFacts({ ...wt, base_branch: "", github: gh, project: { name: "Web", repo_path: "/src/web", base_branch: "" } }),
  codeFacts({ ...wt, github: gh, ghTools: true, project: { name: "Web", repo_path: "/src/web", base_branch: null } }),
  codeFacts({ ...wt, github: gh, pullRequests: false }),
  codeFacts({ ...wt, pullRequests: false }),
  codeFacts({ pullRequests: false, target: { number: 3, title: "Big", branch: null } }),
  codeFacts({ target: { number: 3, title: "Big", branch: "ia/web-3" } }),
  codeFacts({ ...wt, base_branch: "ia/web-3", start_from: { type: "task", task_id: "t3" }, merges_into: "t3" }),
  codeFacts({ ...wt, start_from: { type: "task", task_id: "t3" } }),
  codeFacts({ ...wt, base_branch: "main", start_from: { type: "branch", branch: "main" } }),
  codeFacts({ stack: { title: "Login", level: 2, levels: 3, thread: "WEB-9" }, set: null }),
])
  add("code_task", [facts], codeTask(facts))
add("stack_note", [{ title: "Login", level: 1, levels: 2, thread: "WEB-9" }], stackNote({ title: "Login", level: 1, levels: 2, thread: "WEB-9" }))
const member = (o) => ({
  key: "WEB-7",
  title: "Fix it",
  project: "Web",
  repository: "/src/web",
  worktree: "/w/7",
  branch: "ia/web-7",
  base: "main",
  status: "in_progress",
  closed: false,
  lead: false,
  self: false,
  granted: false,
  ...o,
})
for (const set of [
  { noDirs: false, members: [member({ lead: true, self: true })] },
  {
    noDirs: false,
    members: [
      member({ lead: true, self: true }),
      member({ key: "API-3", status: "todo", granted: true }),
      member({ key: "DOC-2", worktree: null, branch: null, status: "done" }),
    ],
  },
  { noDirs: true, members: [member({ lead: true, self: true }), member({ key: "API-3", status: "needs_attention", base: null })] },
  { noDirs: true, members: [member({ lead: true, self: true }), member({ key: "API-3", closed: true }), member({ key: "DOC-2", status: "done" })] },
  {
    noDirs: false,
    members: [member({ lead: true }), member({ key: "API-3", status: "ready_for_merge", self: true }), member({ key: "X-1", status: "backlog" })],
  },
  { noDirs: false, members: [member({ key: "API-3", self: true }), member({ key: "X-1" })] },
])
  add("set_note", [set], setNote(set))
const level = (o) => ({
  key: "WEB-3",
  id: "t3",
  title: "Login API",
  status: "in_progress",
  done: null,
  running: false,
  branch: null,
  base_branch: null,
  worktree: null,
  pr_url: null,
  github_stack: null,
  restack: null,
  after: null,
  ...o,
})
for (const st of [
  null,
  { title: "Login", description: null, levels: [level({})] },
  {
    title: "Login",
    description: "Sign-in, in three parts.",
    levels: [
      level({ done: "merged", branch: "ia/web-3", base_branch: "main", pr_url: "https://github.com/o/web/pull/3", github_stack: 4 }),
      level({
        key: "WEB-4",
        id: "t4",
        running: true,
        branch: "ia/web-4",
        worktree: "/w/4",
        pr_url: "https://github.com/o/web/pull/4",
        restack: "due",
        after: "WEB-3",
      }),
      level({ key: "WEB-5", id: "t5", status: "todo", done: "closed", restack: "conflict", after: "WEB-4" }),
    ],
  },
])
  add("stack_brief", [st], stackBrief(st))
add("held_brief", ["WEB-4", "Login UI", "t4"], heldBrief({ key: "WEB-4", title: "Login UI", id: "t4" }))
for (const p of [null, { name: "Web", repo_path: "/src/web" }]) {
  const facts = { key: "WEB-9", title: "Stack: Login", id: "t9", project: p }
  add("stack_thread", [facts], stackThread(facts))
}

// ---------------------------------------------------------------- learning

const ha = { name: "Huntaway", key: "HA", id: "pr", repo_path: "/src/ha" }
for (const p of [ha, null])
  for (const acp of [false, true])
    for (const builder of [undefined, null, "claude-opus-5-5"]) {
      const facts = { key: "HA-12", id: "t1", subject: "Roadbook: the language", project: p, acp, ...(builder === undefined ? {} : { builder }) }
      add("learning_thread", [facts], learningThread(facts))
    }
// HE-138: with other projects to read.
const shop = { name: "Shop", key: "SH", id: "sh", repo_path: "~/src/shop" }
for (const reads of [[], [shop], [shop, { name: "Old", key: "OL", id: "ol", repo_path: "/src/old" }]])
  for (const [p, acp, builder] of [
    [ha, false, null],
    [null, false, "claude-opus-5-5"],
    [null, true, "claude-opus-5-5"],
  ]) {
    const facts = { key: "HA-12", id: "t1", subject: "Roadbook: the language", project: p, acp, builder, reads }
    add("learning_thread", [facts], learningThread(facts))
  }
for (const inProject of [true, false]) add("learning_builder", ["claude-opus-5-5", inProject], learningBuilder("claude-opus-5-5", inProject))

// ---------------------------------------------------------------- memory

for (const n of [0, 7, 999, 1000, 8000, 12345, 1234567, -1234]) add("format_number", [n], memoryTs.formatNumber(n))
const shown = (o) => ({ _tag: "Shown", shown: "- Likes tea.\n\n", cut: false, total: 14, ...o })
const note = (o) => ({ rel: "memory/tea.md", name: "Tea", description: "What tea they like", type: "user", keywords: ["tea"], ...o })
const memoryFacts = (o) => ({
  dir: "/data/assistants/a1",
  today: "2026-11-12 (Thursday)",
  user: { _tag: "Missing" },
  memory: { _tag: "Missing" },
  yesterdayLog: { rel: "memory/2026-11-11.md", file: { _tag: "Missing" } },
  todayLog: { rel: "memory/2026-11-12.md", file: { _tag: "Missing" } },
  notes: [],
  ...o,
})
const facts1 = memoryFacts({})
const facts2 = memoryFacts({
  user: shown({}),
  memory: shown({ shown: "x".repeat(20), cut: true, total: 12345 }),
  yesterdayLog: { rel: "memory/2026-11-11.md", file: { _tag: "Empty" } },
  todayLog: { rel: "memory/2026-11-12.md", file: shown({ shown: "end of it  \n", cut: true, total: 9001 }) },
  notes: [note({}), note({ rel: "memory/x.md", name: "X", description: "", type: null })],
})
for (const f of [facts1, facts2]) add("memory", [f], memoryTs.memory(f))
for (const notes of [[], facts2.notes]) add("notes_index", [notes], memoryTs.notesIndex(notes))
for (const [loaded, more] of [
  [[], []],
  [[{ note: note({}), file: shown({}) }], []],
  [
    [
      { note: note({}), file: shown({ cut: true, total: 9000 }) },
      { note: note({ rel: "memory/y.md", name: "Y" }), file: { _tag: "Empty" } },
    ],
    [note({ rel: "memory/z.md" })],
  ],
  [[], [note({}), note({ rel: "memory/z.md" })]],
])
  add("notes_before", [loaded, more], memoryTs.notesBefore(loaded, more))
for (const [f, changes, notesChanged] of [
  [facts2, null, false],
  [facts2, {}, false],
  [facts2, {}, true],
  [facts2, { "USER.md": { _tag: "Whole", file: { _tag: "Missing" } }, "memory/2026-11-12.md": { _tag: "Added", added: "- More.\n" } }, false],
  [facts1, { "MEMORY.md": { _tag: "Whole", file: shown({}) }, "memory/other.md": { _tag: "Added", added: "x" } }, true],
])
  add("memory_update", [f, changes, notesChanged], memoryTs.memoryUpdate(f, changes === null ? null : new Map(Object.entries(changes)), notesChanged))
add("memory_not_loaded", ["the folder can't be read"], memoryTs.memoryNotLoaded("the folder can't be read"))

// ---------------------------------------------------------------- merging

for (const branch of [null, "ia/web-7"])
  for (const base of [null, "main"]) {
    add("merge_what_into", [branch, base], merge.mergeWhatInto(branch, base))
    add("merge_what", [branch, base], approval.mergeWhat(branch, base))
  }
for (const approved of [false, true]) {
  const facts = {
    approved,
    what: "Merge branch `ia/web-7` into `main`",
    stacked: " It lands after WEB-3.",
    instructions: "Merge it.",
    merged: merge.MERGE_DONE,
  }
  add("merge_request", [facts], merge.mergeRequest(facts))
}
for (const above of [1, 3]) add("merge_stack_run", [above], merge.mergeStackRun(above))
add("merge_listed", ["WEB-3", "Fix it", "in_review"], merge.mergeListed("WEB-3", "Fix it", "in_review"))
add("merge_incoming", [["WEB-3 (Fix it, in review)", "WEB-4 (B, todo)"]], merge.mergeIncoming(["WEB-3 (Fix it, in review)", "WEB-4 (B, todo)"]))
for (const t of [
  { key: "WEB-3", commit: "abc1234", base: "main", branch: "ia/web-7" },
  { key: null, commit: null, base: null, branch: "ia/web-7" },
  { key: "WEB-3", commit: "", base: "main", branch: "ia/web-7" },
])
  add("merge_carries", [t], merge.mergeCarries(t))
for (const base of [null, "main"]) {
  add("merge_into_merged", ["WEB-3", base], merge.mergeIntoMerged("WEB-3", base))
  add("stacked_on_merged", ["WEB-3", base, "ia/web-3"], merge.stackedOnMerged("WEB-3", base, "ia/web-3"))
}
add("merge_into_open", ["WEB-3", "Big", "in_progress", "ia/web-3"], merge.mergeIntoOpen("WEB-3", "Big", "in_progress", "ia/web-3"))
for (const g of [false, true]) add("stacked_restacked", ["WEB-3", "main", g], merge.stackedRestacked("WEB-3", "main", g))
add("stacked_on_pull_request", [12, "feature"], merge.stackedOnPullRequest(12, "feature"))
add("merge_summary_request", ["branch `ia/web-7` into `main`"], approval.mergeSummaryRequest("branch `ia/web-7` into `main`"))
for (const githubStack of [false, true]) {
  const facts = { them: "WEB-3", onto: "main", branch: "ia/web-7", conflict: "src/a.ts conflicts", startRef: "refs/huntaway/start/t7", githubStack }
  add("restack", [facts], restack(facts))
}

// ---------------------------------------------------------------- side calls and small messages

for (const d of ["Fix the login", "  \n Fix it \n"]) add("title_input", [d], titles.titleInput(d))
const items = [
  { text: "Write it", status: "completed" },
  { text: "Test it", status: "in_progress" },
  { text: "Ship it", status: "pending" },
]
add("todo_list", [items], todo.todoList(items))
add("todo_nudge", [items], todo.todoNudge(items))
for (const [q, choices, text] of [
  ["Which one?", ["A"], null],
  ["Which one?", [], "Neither"],
  ["Which one?\r\nThe first  \n\nor the second?\n", ["A", "B"], "Both, but\nlater"],
  ["", [], null],
  ["Pick", ["A", "B"], null],
])
  add("question_reply", [q, choices, text], questionReply(q, choices, text))
for (const is_git of [false, true]) add("setup_thread", [{ repo_path: "/src/x", is_git }], setupThread({ repo_path: "/src/x", is_git }))

// ---------------------------------------------------------------- pull requests

add("defang", ["<b>x</b> & <i>"], prs.defang("<b>x</b> & <i>"))
const failed = [
  { conclusion: "failure", name: "test", required: true, url: "https://github.com/o/web/actions/runs/1/job/2" },
  { conclusion: "timed_out", name: "lint", required: false, url: null },
  { conclusion: "failure", name: "e2e", required: true, url: "https://x/3" },
  { conclusion: "cancelled", name: "ext", required: false, url: null },
]
const comments = [
  { at: null, author: "ann", body: "Looks <good>", kind: "review", url: "https://x/r1", review_state: "CHANGES_REQUESTED" },
  { at: null, author: "bob", body: "", kind: "review", url: null },
  { at: null, author: "ann", body: "Here", kind: "review_comment", url: "https://x/c1", path: "src/a.ts", line: 12 },
  { at: null, author: null, body: "Ghost", kind: "review_comment", url: null, path: "src/b.ts", line: null },
  { at: null, author: "cy", body: "Hm", kind: "review_comment", url: null },
  { at: null, author: "cy", body: "Plain", kind: "issue_comment", url: "https://x/i1" },
]
const news = [
  { events: ["unreadable"] },
  { events: ["unreadable"], error: "gh failed", number: 3 },
  {
    number: 3,
    url: "https://github.com/o/web/pull/3",
    events: ["checks_failed", "conflicts", "comments"],
    base_branch: "main",
    checks: { failed, pending: [], required_checks: true },
    comments,
    more_comments: 2,
  },
  { number: 3, events: ["checks_passed"], checks: { failed: [], pending: ["slow"], required_checks: true } },
  {
    events: ["checks_passed", "merged", "closed", "conflicts", "comments", "something"],
    checks: { failed: [], pending: [], required_checks: false },
    comments: [comments[3]],
  },
  { url: "https://x/9", events: ["comments", "conflicts"], base_branch: "", comments: [comments[0]] },
  { number: 5, url: "https://x/5", events: ["checks_failed"] },
]
const logs = [{ _tag: "Log", text: "Error: <x> failed" }, { _tag: "Log", text: "" }, { _tag: "Unreadable", error: "404" }, null]
for (const n of news) {
  add("pr_what", [n, n.events], prs.prWhat(n, n.events))
  add("pr_note", [n], prs.prNote(n))
  add("wake_message", [n, logs], prs.wakeMessage(n, logs))
}
for (const ls of [logs, [], [null, { _tag: "Log", text: "" }]]) add("failed_text", [failed, ls], prs.failedText(failed, ls))
add("fix_checks_message", [7, "https://x/7", "0123456789abcdef", failed, logs], prs.fixChecksMessage(7, "https://x/7", "0123456789abcdef", failed, logs))
add("comments_paused", [3], prs.commentsPaused(3))

// ---------------------------------------------------------------- reviews and summaries

for (const s of ["", "a", "a\nb", "a\r\nb\n", "\n", "a\n\n", "x\r"]) add("quote", [s], quote(s))
for (const [s, n] of [
  ["héllo wörld", 5],
  ["short", 10],
  ["🦀🦀🦀", 2],
])
  add("cut_chars", [s, n], cutChars(s, n))
for (const [s, n, end] of [
  ["héllo wörld", 5, false],
  ["héllo wörld", 5, true],
  ["short", 10, true],
])
  add("clip", [s, n, end], clip(s, n, end))
const long = (c, n) => c.repeat(n)
const replySets = [
  [[], false],
  [[[null, "Do it this way."]], false],
  [
    [
      ["I did A.", "Good."],
      ["   ", "Now B."],
    ],
    true,
  ],
  [Array.from({ length: 12 }, (_, i) => [long("é", 1600 + i), `${i}: ${long("x", 2100)}`]), false],
]
for (const [replies, earlier] of replySets) add("user_said", [replies, earlier], userSaid(replies, earlier))
const reviewFacts = (o) => ({
  key: "WEB-7",
  title: "Fix it",
  description: "It's broken.",
  pr_url: null,
  branch: "ia/web-7",
  base: "main",
  commit: "abc1234",
  work: { kind: "branch", own_start: false },
  fixed: [],
  replies: { replies: [], earlier: 0 },
  instructions: defaults.DEFAULT_REVIEW,
  ...o,
})
for (const facts of [
  reviewFacts({}),
  reviewFacts({ base: null, description: "  " }),
  reviewFacts({ work: { kind: "branch", own_start: true }, base: "f00ba12" }),
  reviewFacts({ work: { kind: "branch", own_start: true }, base: null }),
  reviewFacts({ work: { kind: "elsewhere", last_message: "  I changed /src/api.  " }, pr_url: "https://x/1" }),
  reviewFacts({ work: { kind: "elsewhere", last_message: null }, pr_url: "" }),
  reviewFacts({ work: { kind: "elsewhere", last_message: long("ü", 6010) } }),
  reviewFacts({ fixed: ["A bug.", "Another."], replies: { replies: [["Done?", "Yes, ship it."]], earlier: 2 } }),
])
  add("review", [facts], review(facts))
for (const [skills, codex] of [
  [[], false],
  [["code-review"], false],
  [["code-review", "security"], true],
])
  add("review_skills", [skills, codex], reviewSkills(skills, codex))
const summaryFacts = (o) => ({
  key: "WEB-7",
  title: "Fix it",
  description: "It's broken.",
  pr_url: null,
  review: null,
  branch: "ia/web-7",
  base: "main",
  commit: "abc1234",
  elsewhere: false,
  own_start: false,
  last_message: null,
  prompt: null,
  skills: [],
  codex: false,
  ...o,
})
for (const facts of [
  summaryFacts({}),
  summaryFacts({ base: null, review: "  Fine.\nReally.  ", prompt: "  ", skills: ["summarise"] }),
  summaryFacts({ own_start: true, base: "f00ba12", prompt: "Bullets only.", skills: ["a", "b"], codex: true }),
  summaryFacts({ own_start: true, base: null }),
  summaryFacts({ elsewhere: true, pr_url: "https://x/1", last_message: "Done in api." }),
  summaryFacts({ elsewhere: true, pr_url: "", last_message: "   " }),
])
  add("summary", [facts], summary(facts))
for (const [n, r] of [
  [1, 1],
  [3, 1],
  [3, 2],
  [0, 0],
])
  add("review_found", [n, r], reviewFound(n, r))
add("review_issues", [["A.", "B."]], reviewIssues(["A.", "B."]))
for (const [issues, r] of [
  [["A."], 1],
  [["[1] A.", "[2] B."], 2],
])
  add("review_fixes", [issues, r], reviewFixes(issues, r))

// ---------------------------------------------------------------- workflows

for (const s of ["  a\r\nb\n", "", long("ß", 6001)]) add("workflow_quote", [s], workflowQuote(s))
const work = (o) => ({ key: "WEB-7", branch: "ia/web-7", base: "main", commit: "abc1234", elsewhere: false, own_start: false, last_message: null, ...o })
const stepFacts = (o) => ({
  title: "Fix it",
  description: "It's broken.",
  pr_url: null,
  work: work({}),
  workflow: "Ship",
  step: "Check",
  instructions: "  Check it.  ",
  output: "text",
  skills: [],
  codex: false,
  earlier: [],
  replies: null,
  recheck: [],
  inputOnly: false,
  continued: false,
  ...o,
})
for (const facts of [
  stepFacts({}),
  stepFacts({ continued: true, description: " ", work: work({ base: null }), instructions: " ", output: "verdict" }),
  stepFacts({ continued: true, inputOnly: true, replies: { replies: [[null, "Hi"]], earlier: 0 } }),
  stepFacts({ inputOnly: true, earlier: [["Plan", "Do A.\nThen B."]], skills: ["x"], output: "verdict", recheck: ["Bug."] }),
  stepFacts({ work: work({ own_start: true, base: "f00" }), replies: { replies: [["Said.", "Fine."]], earlier: 1 }, skills: ["x", "y"], codex: true }),
  stepFacts({ work: work({ own_start: true, base: null }) }),
  stepFacts({ work: work({ elsewhere: true, last_message: "Did it." }), pr_url: "https://x/1" }),
  stepFacts({ work: work({ elsewhere: true }), pr_url: "" }),
])
  add("workflow_step", [facts], workflowStep(facts))
for (const [then, finish] of [
  [[], false],
  [[], true],
  [["moves the task to Done"], false],
  [["a", "b", "c"], true],
])
  add("workflow_done", [then, finish], workflowDone(then, finish))
for (const then of [["moves the task to Done"], ["a", "b"]]) add("workflow_merge_finish", [then], workflowMergeFinish(then))
add("numbered", [["A.", "B."]], numbered(["A.", "B."]))
for (const list of [["A."], ["A.", "B."]]) add("workflow_fixes", ["Ship", list], workflowFixes("Ship", list))

// ---------------------------------------------------------------- the builders: system prompts (system.test.ts)

const thread = (o = {}) => ({
  id: "t1",
  kind: "task",
  task_type: null,
  project_id: "pr",
  parent_id: null,
  group_name: null,
  pen_id: null,
  labels: [],
  work_dir: null,
  use_worktree: true,
  number: 7,
  title: "Fix it",
  description: "It's broken.",
  worktree_path: null,
  branch: null,
  base_branch: null,
  start_from: null,
  merges_into: null,
  github_stack: null,
  external_links: [],
  session_id: null,
  ...o,
})
const web = { id: "pr", name: "Web", key: "WEB", repo_path: "/src/web", base_branch: "main", pull_requests: true, start_prompt: null }
const profiles = [
  { id: "me", name: "personal", agent_access: [] },
  { id: "w", name: "work", agent_access: ["personal"] },
  { id: "l", name: "lab", agent_access: [] },
]
const context = (task, o = {}) => ({
  task,
  project: task.project_id === null ? null : web,
  parent: null,
  group: [],
  docs: [],
  target: null,
  codex: false,
  plan: false,
  profile: { id: "me", name: "personal" },
  profiles,
  githubAccount: null,
  pen: "",
  stackBrief: "",
  stackLevel: null,
  github: null,
  ghTools: false,
  boardPr: false,
  workflowStart: null,
  docsTools: false,
  desktopHost: null,
  spacesHost: null,
  browserTools: false,
  a2ui: false,
  tmp: null,
  memory: "",
  ...o,
})
const onGithub = { remote: "origin", repo: "o/web" }
const fromTask = { type: "task", task_id: "t3" }
const groupOf = [
  { id: "pr", name: "Web", key: "WEB", repo_path: "/src/web" },
  { id: "ap", name: "Api", key: "API", repo_path: "/src/api" },
]
const planAndDiagram = [
  ["plan", "/d/plan.html"],
  ["diagram", "/d/diagram.mmd"],
]
const inWorktree = { worktree_path: "/w/7-fix-it", branch: "ia/web-7-fix-it", base_branch: "main" }
const testMember = (o) => member({ worktree: "/w/7-ia-web-7-fix-it", branch: "ia/web-7-fix-it", ...o })
const setOf = (self, granted) => ({
  noDirs: false,
  members: [
    testMember({ lead: true, self: self === "WEB-7", worktree: "/w/7-fix-it" }),
    testMember({ key: "API-3", project: "Api", repository: "/src/api", worktree: "/a/3-ia-web-7-fix-it", status: "todo", granted, self: self === "API-3" }),
    testMember({ key: "DOC-2", project: "Docs", repository: "/src/docs", worktree: "/d/2-ia-web-7-fix-it", status: "in_review", self: self === "DOC-2" }),
  ],
})
const learning = thread({
  task_type: "learning",
  learning_subject_id: "s1",
  number: 12,
  title: "Roadbook: the language",
  use_worktree: false,
  work_dir: "documents/t1",
})
const systemCases = [
  ["code, plain", thread(), {}],
  ["code, worktree on GitHub, gh tools", thread(inWorktree), { github: onGithub, ghTools: true, tmp: "/tmp/ha-1/abc", githubAccount: "octo" }],
  ["code, worktree on GitHub, gh CLI", thread({ ...inWorktree, base_branch: null }), { github: { remote: "origin", repo: "o/web-mirror" } }],
  ["code, the board opens the pull request", thread(inWorktree), { github: onGithub, ghTools: true, boardPr: true }],
  ["code, pull requests off", thread(inWorktree), { project: { ...web, pull_requests: false }, github: onGithub }],
  [
    "code, a stack level",
    thread({ worktree_path: "/w/7", branch: "ia/web-7", base_branch: "ia/web-3", start_from: fromTask }),
    { github: onGithub, ghTools: true },
  ],
  ["code, a stack level on GitHub", thread({ worktree_path: "/w/7", branch: "ia/web-7", base_branch: "ia/web-3", start_from: fromTask, github_stack: 4 }), {}],
  [
    "code, from a pull request",
    thread({ worktree_path: "/w/7", branch: "ia/web-7", base_branch: "feature", start_from: { type: "pull_request", number: 12 } }),
    {},
  ],
  [
    "code, merges into another task",
    thread({ worktree_path: "/w/7", branch: "ia/web-7", base_branch: "ia/web-3", merges_into: "t3" }),
    { target: { number: 3, title: "Big", branch: "ia/web-3" }, ghTools: true },
  ],
  [
    "code, merges into a task without a branch, Codex in plan mode with docs and desktop",
    thread({ merges_into: "t3" }),
    { target: { number: 3, title: "Big", branch: null }, codex: true, plan: true, ghTools: true, docsTools: true, desktopHost: "box", githubAccount: "octo" },
  ],
  ["code, a set's lead", thread({ ...inWorktree, branch: "ia/web-7-fix-it" }), { set: setOf("WEB-7", true), github: onGithub, ghTools: true }],
  [
    "code, a set's follower",
    thread({ number: 2, worktree_path: "/d/2-ia-web-7-fix-it", branch: "ia/web-7-fix-it", base_branch: "main" }),
    { set: setOf("DOC-2", false), github: onGithub, ghTools: true },
  ],
  ["code, labelled plan and diagram", thread({ labels: ["plan", "diagram"], worktree_path: "/w/1", branch: "ia/web-1-search" }), { docs: planAndDiagram }],
  ["code, labelled artifact", thread({ labels: ["artifact"] }), { docs: [["artifact", "/d/artifact.html"]] }],
  ["documents only, plan", thread({ labels: ["plan"], work_dir: "documents/t1" }), { docs: [["plan", "/data/documents/t1/plan.html"]] }],
  ["documents only, no labels", thread({ work_dir: "documents/t1" }), {}],
  [
    "documents only, for a group",
    thread({ project_id: null, group_name: "Shop", labels: ["diagram", "artifact"], work_dir: "documents/t1" }),
    {
      group: groupOf,
      docs: [
        ["artifact", "/d/artifact.html"],
        ["diagram", "/d/diagram.mmd"],
      ],
    },
  ],
  ["scratch, no project", thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask" }), { tmp: "/tmp/x" }],
  ["scratch, a chat's folder", thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask", work_dir: "/data/profiles/p/scratch" }), {}],
  ["scratch, in a project", thread({ task_type: "scratch", number: 2, title: "Ask" }), {}],
  ["group", thread({ project_id: null, group_name: "Shop", number: 1, title: "Plan it" }), { group: groupOf.slice(0, 1) }],
  ["group, no projects", thread({ project_id: null, group_name: "Shop", number: 1, title: "Plan it" }), {}],
  [
    "assistant",
    thread({ project_id: null, task_type: "assistant", number: 1, title: "Assistant", work_dir: "assistants/t1" }),
    { memory: "\n\n## Your memory\n\n(memory)" },
  ],
  ["assistant on Codex, no workspace", thread({ project_id: null, task_type: "assistant", number: 1, title: "Assistant" }), { codex: true }],
  ["routine", thread({ project_id: null, task_type: "routine", number: 2, title: "Inbox", parent_id: "a1", work_dir: "assistants/a1" }), {}],
  ["pens thread", thread({ project_id: null, task_type: "pens", number: 3, title: "Pens" }), {}],
  ["pens thread on Codex", thread({ project_id: null, task_type: "pens", number: 3, title: "Pens" }), { codex: true }],
  [
    "pen thread",
    thread({ project_id: null, task_type: "pen", number: 4, title: "Pen: Today", pen_id: "p1" }),
    { pen: '\n\nYour pen, as it was when this run started: "Today" (id p1), with no tasks in it yet.' },
  ],
  [
    "reviewer with a ready worktree",
    thread({ kind: "review", parent_id: "t3", number: 0, title: "Review" }),
    {
      parent: { number: 3, title: "Fix it", worktree_path: "/w/3", branch: "ia/web-3", worktree_ready: true },
      tmp: "/tmp/ha/3",
      docsTools: true,
      ghTools: true,
    },
  ],
  [
    "summarizer",
    thread({ kind: "review", task_type: "summary", parent_id: "t3", number: 0, title: "Summary" }),
    { parent: { number: 3, title: "Fix it", worktree_path: null, branch: null, worktree_ready: false } },
  ],
  ["workflow step, no parent", thread({ kind: "review", task_type: "workflow", parent_id: "t3", number: 0, title: "Step" }), {}],
  ["learning thread", learning, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread on an ACP agent", learning, { codex: true, acp: true }],
  ["learning thread in no project", { ...learning, project_id: null, title: "Rocket engines" }, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread with a builder", learning, { builder: "claude-opus-5-5", docsTools: true }],
]
// The table above is system.test.ts's: each gives its golden.
assert.deepStrictEqual(
  systemCases.map(([name]) => name),
  Object.keys(systemPromptGoldens),
)
/** The context as the Rust reads it: the thread's fields of `PromptTask` only. */
const promptTask = (t) => {
  const keys = [
    "id",
    "kind",
    "number",
    "title",
    "description",
    "work_dir",
    "parent_id",
    "group_name",
    "worktree_path",
    "branch",
    "base_branch",
    "start_from",
    "merges_into",
    "github_stack",
    "external_links",
    "session_id",
  ]
  return Object.fromEntries(keys.map((k) => [k, t[k]]))
}
const systemCase = (name, task, o) => {
  const kind = threadKindOf(task)
  const c = context(task, o)
  const wire = { ...c, task: promptTask(task) }
  add("system_prompt", [kind, wire, name], systemPrompt(kind, c))
  add("base_prompt", [kind, wire, name], basePrompt(kind, c))
}
for (const [name, task, o] of systemCases) {
  assert.strictEqual(systemPrompt(threadKindOf(task), context(task, o)), systemPromptGoldens[name], name)
  systemCase(name, task, o)
}
// The rest of system.test.ts's cases, and more of the notes' conditions.
const parent = { number: 1, title: "Fix it", worktree_path: "/w/1", branch: "ia/web-1-fix-it", worktree_ready: true }
const stackThreadRow = thread({ task_type: "stack", parent_id: "bottom", number: 9, title: "Stack: Login", use_worktree: false })
for (const [name, task, o] of [
  ["a set's lead with no other folders", thread(inWorktree), { set: { ...setOf("WEB-7", false), noDirs: true } }],
  ["a set of one", thread(inWorktree), { set: { noDirs: false, members: setOf("WEB-7", false).members.slice(0, 1) } }],
  ["boards from lab", thread(), { profile: { id: "l", name: "lab" } }],
  ["boards, everyone lets in", thread(), { profiles: [...profiles, { id: "x", name: "open", agent_access: ["*"] }] }],
  ["assistant, untitled", thread({ project_id: null, task_type: "assistant", number: 1, work_dir: "assistants/t1" }), {}],
  ["assistant on ACP", thread({ project_id: null, task_type: "assistant", number: 1 }), { codex: true, acp: true }],
  ["pen on Codex", thread({ project_id: null, task_type: "pen", number: 2 }), { codex: true }],
  ["scratch in no project, untitled", thread({ task_type: "scratch", project_id: null }), {}],
  ["group, untitled", thread({ project_id: null, group_name: "Shop" }), {}],
  ["github, gh CLI, mirror", thread({ worktree_path: "/w/1-fix-it", branch: "ia/web-1-fix-it" }), { github: { remote: "origin", repo: "o/web-mirror" } }],
  [
    "github, gh tools, mirror",
    thread({ worktree_path: "/w/1-fix-it", branch: "ia/web-1-fix-it" }),
    { github: { remote: "origin", repo: "o/web-mirror" }, ghTools: true },
  ],
  ["pull requests off, no branch", thread(), { project: { ...web, pull_requests: false }, github: onGithub }],
  [
    "plan task before labels",
    thread({ title: "Plan search", number: 1, labels: ["plan"], work_dir: "documents/t1" }),
    { docs: [["plan", "/data/documents/t/plan.html"]] },
  ],
  ["reviewer", thread({ kind: "review", parent_id: "p", number: 0 }), { parent }],
  ["summarizer, ready", thread({ kind: "review", task_type: "summary", parent_id: "p", number: 0 }), { parent }],
  [
    "reviewer with every server",
    thread({ kind: "review", parent_id: "p", number: 0 }),
    {
      parent,
      docsTools: true,
      tmp: "/tmp/t",
      a2ui: true,
      browserTools: true,
      desktopHost: "box",
      spacesHost: "box",
      codex: true,
      ghTools: true,
      githubAccount: "octo",
    },
  ],
  ["codex plan mode with gh", thread(), { codex: true, plan: true, ghTools: true }],
  ["acp with gh", thread(), { codex: true, acp: true, ghTools: true }],
  ["a2ui", thread(), { a2ui: true }],
  ["a2ui on codex", thread(), { a2ui: true, codex: true }],
  [
    "every server on Claude Code",
    thread(inWorktree),
    { docsTools: true, desktopHost: "box", spacesHost: "studio", browserTools: true, a2ui: true, tmp: "/tmp/x", ghTools: true },
  ],
  ["empty hosts", thread(), { desktopHost: "", spacesHost: "" }],
  ["every server on Codex", thread(), { codex: true, docsTools: true, desktopHost: "box", spacesHost: "studio", browserTools: true }],
  ["learning, ACP in no project", { ...learning, project_id: null, title: "Rocket engines" }, { codex: true, acp: true }],
  ["learning with a builder in no project", { ...learning, project_id: null, title: "Rocket engines" }, { builder: "claude-opus-5-5" }],
  ["learning with a builder on Codex", learning, { builder: "claude-opus-5-5", codex: true }],
  ["learning with other projects to read", learning, { builder: "claude-opus-5-5", learningProjects: [shop, ha] }],
  ["learning with another project to read on Codex", { ...learning, project_id: null }, { builder: "claude-opus-5-5", codex: true, learningProjects: [shop] }],
  ["stack thread", stackThreadRow, { stackBrief: '\n\nYour stack, as it was when this run started: "Login"' }],
  ["stack thread in no project", { ...stackThreadRow, project_id: null }, {}],
  ["a stack's level", thread(), { stackLevel: { title: "Login", level: 2, levels: 3, thread: "WEB-9" } }],
  ["code, no project", thread({ project_id: null, use_worktree: false, group_name: null, work_dir: null, task_type: null }), {}],
])
  systemCase(name, task, o)

// ---------------------------------------------------------------- the builders: first prompts (start.test.ts)

const startProject = (start_prompt = null) => ({ id: "pr", name: "X", key: "X", repo_path: "/x", base_branch: null, pull_requests: true, start_prompt })
const startThread = (o = {}) => thread({ use_worktree: false, number: 1, ...o })
const startCase = (task, p, text, workflowStart = null) => {
  const kind = threadKindOf(task)
  const c = context(task, { project: p, workflowStart })
  add("task_start_prompt", [kind, { ...c, task: promptTask(task) }, text], start.taskStartPrompt(kind, c, text))
}
const own = startProject("Write a plan and ask me about it first.")
startCase(startThread(), startProject(), "")
startCase(startThread(), own, "Only the server.")
startCase(startThread(), own, " /code-review the server\n")
startCase(startThread(), own, "/plugin:skill")
startCase(startThread(), own, "/home/me/x.log has the error")
startCase(startThread({ external_links: [{ provider: "asana", id: "12", url: "https://app.asana.com/0/1/12", title: "Fix signup" }] }), own, "")
startCase(startThread(), own, "", "Write a failing test.")
startCase(startThread({ project_id: null, group_name: "Shop", title: "Plan it" }), null, "")
startCase(startThread({ project_id: null, task_type: "scratch", title: "Ask" }), null, "")
startCase(startThread({ task_type: "scratch", number: 2, title: "Ask" }), startProject(), "")
for (const task_type of ["assistant", "routine", "pens", "pen", "stack", "learning"])
  startCase(startThread({ project_id: null, task_type, learning_subject_id: "s1" }), null, " What's on today?\n")
startCase(startThread({ labels: ["plan"], work_dir: "documents/t1" }), startProject("Write a failing test first."), "")
startCase(startThread({ task_type: "scratch" }), startProject("Write a failing test first."), "")
startCase(startThread({ labels: ["plan", "diagram"] }), startProject("  Write a failing test first.  "), "")
startCase(startThread({ project_id: null, group_name: "Shop", work_dir: "documents/t1" }), null, "")

for (const [kind, p, w] of [
  [{ _tag: "Code" }, startProject("Own."), null],
  [{ _tag: "Scratch" }, startProject("Own."), null],
  [{ _tag: "Code" }, startProject("Own."), "Workflow's."],
  [{ _tag: "Code" }, null, null],
  [{ _tag: "Code" }, startProject("   "), null],
])
  add("start_instructions", [kind, p, w], start.startInstructions(kind, p, w))
for (const text of ["/code-review", "/plugin:skill args", "/home/me/x.log", "/", "code-review", "/a\tb", "/x y", "/x﻿y", "/é", " /x", "/a.b_c-d:e"])
  add("is_slash_command", [text], start.isSlashCommand(text))
for (const text of ["/plan", "  /plan the API ", "/planning", "/plan\nsteps", "plan", "﻿/plan x", "/plan\u0085x"]) add("plan_rest", [text], start.planRest(text))
const lostTwo = [
  { kind: "shell", label: "npm run dev" },
  { kind: "subagent", label: "Look it up" },
]
for (const [lost, goesOn, prompt] of [
  [lostTwo, true, "Go on."],
  [lostTwo, true, "/review now\n"],
  [lostTwo, false, "Go on."],
  [[], true, "Go on."],
])
  add("with_lost_note", [lost, goesOn, prompt], start.withLostNote(lost, goesOn, prompt))
for (const [preface, prompt] of [
  ["", "Hi"],
  ["<memory-update>x</memory-update>\n\n", "Hi"],
  ["<memory-update>x</memory-update>\n\n", "/skill go \n"],
])
  add("with_preface", [preface, prompt], start.withPreface(preface, prompt))

const mentionBoard = {
  profiles: [
    { id: "me", name: "personal", agent_access: [] },
    { id: "work", name: "work", agent_access: ["personal"] },
    { id: "secret", name: "secret", agent_access: [] },
  ],
  projects: [
    { id: "ha", profile_id: "me", key: "HA", name: "Huntaway", repo_path: "/src/huntaway", archived_at: null },
    { id: "sd", profile_id: "work", key: "SD", name: "Site deploy", repo_path: "/src/sd", archived_at: null },
    { id: "sec", profile_id: "secret", key: "SEC", name: "Secrets", repo_path: "/src/sec", archived_at: null },
  ],
  tasks: [
    { id: "own", profile_id: "me", project_id: "ha", number: 1, title: "This one", status: "todo" },
    { id: "other", profile_id: "me", project_id: "ha", number: 2, title: "Fix the board", status: "in_review" },
    { id: "theirs", profile_id: "work", project_id: "sd", number: 1, title: "Deploy previews", status: "todo" },
    { id: "hidden", profile_id: "secret", project_id: "sec", number: 1, title: "Hidden", status: "todo" },
    { id: "notes", profile_id: "me", project_id: null, number: 3, title: "Notes", status: "todo" },
  ],
}
/** How a case's `mentions` works out its note: none, the scanned text in brackets, or `mentionsNote` on the board. */
const mentionsFn = (how, taskFor) => (how === "none" ? () => "" : how === "echo" ? (s) => `\n\n[${s}]` : (s) => mentionsNote(taskFor, s, mentionBoard))
const runCase = (task, o, text, lost, how) => {
  const kind = threadKindOf(task)
  const c = context(task, o)
  const taskFor = { id: task.id, profile_id: "me" }
  add(
    "run_prompt",
    [kind, { ...c, task: promptTask(task) }, { text, lost, mentions: how, for: taskFor, board: mentionBoard }],
    start.runPrompt(kind, c, { text, lost, mentions: mentionsFn(how, taskFor) }),
  )
  add("mentions_scanned", [{ ...c, task: promptTask(task) }, text], start.mentionsScanned(c, text))
}
const planDocs = [["plan", "/data/documents/t1/plan.html"]]
runCase(startThread({ labels: ["plan"], session_id: "s" }), { project: startProject(), docs: planDocs }, "/plan the X API", [], "echo")
runCase(startThread({ labels: ["plan"] }), { project: startProject(), docs: planDocs }, "/plan", [], "echo")
runCase(startThread({ session_id: "s" }), { project: startProject() }, "/plan", [], "none")
runCase(startThread({ description: "See HA." }), { project: startProject() }, "Fix it in HA-2.", [], "echo")
runCase(startThread({ description: "See HA and S-3." }), { project: startProject() }, "Fix it in HA-2 and work:SD-1.", [], "board")
runCase(startThread({ session_id: "s" }), { project: startProject() }, "Go on.", [], "echo")
runCase(startThread({ kind: "review", session_id: null }), { project: startProject() }, "Review it.", [], "echo")
runCase(
  startThread({ session_id: "s" }),
  { project: startProject() },
  "Go on.",
  Array.from({ length: 12 }, (_, i) => ({ kind: "shell", label: `job ${i}` })),
  "none",
)
runCase(startThread({ session_id: "s" }), { project: startProject() }, "/review it", lostTwo, "echo")
runCase(startThread({ session_id: null }), { project: startProject() }, "Start.", lostTwo, "echo")
runCase(startThread({ project_id: null, task_type: "assistant", session_id: null }), { project: null }, " Hi HA \n", lostTwo, "board")

// ---------------------------------------------------------------- mentions (mentions.test.ts)

for (const text of [
  "Look at HA and HA-2, then work:SD-1. HA again.",
  "ha Ha HAT XHA src/HA/x HA/x me@HA #HA !HA ^HA \\HA",
  "a:b:HA HA- HA-x HA-1-2 x.y:HA-1 :HA é-HA HA-12.",
  "HA-007 HA-99999999999999999999",
])
  add("mention_keys", [text], mentionKeys(text))
const ownTask = { id: "own", profile_id: "me" }
const theirTask = { id: "theirs", profile_id: "work" }
for (const [t, text, b] of [
  [ownTask, "Look at HA and HA-2, then work:SD-1. HA again.", mentionBoard],
  [ownTask, "see work:SD", mentionBoard],
  [ownTask, "S-3", mentionBoard],
  [ownTask, "secret:SEC secret:SEC-1 SEC", mentionBoard],
  [ownTask, "SD SD-1", mentionBoard],
  [ownTask, "HA-1", mentionBoard],
  [ownTask, "HA-99 nope:HA", mentionBoard],
  [ownTask, "ha Ha HAT XHA src/HA/x HA/x me@HA #HA !HA", mentionBoard],
  [theirTask, "personal:HA HA", mentionBoard],
  [theirTask, "SD-1 me:S-3 work:S-3", mentionBoard],
  [ownTask, "HA", { ...mentionBoard, projects: mentionBoard.projects.map((p) => (p.key === "HA" ? { ...p, archived_at: "2026-11-11T00:00:00Z" } : p)) }],
  [
    ownTask,
    Array.from({ length: 14 }, (_, i) => `K${i}`).join(" "),
    {
      ...mentionBoard,
      projects: Array.from({ length: 14 }, (_, i) => ({ id: `p${i}`, profile_id: "me", key: `K${i}`, name: `P${i}`, repo_path: `/p${i}`, archived_at: null })),
    },
  ],
  [{ id: "x", profile_id: "nobody" }, "HA", mentionBoard],
])
  add("mentions_note", [t, text, b], mentionsNote(t, text, b))

// ---------------------------------------------------------------- the project's prompts (start.test.ts)

for (const own of [null, "  Plan first.\n", "   ", "\ufeff\u00a0Plan\u0085\u2028", "\u0085"]) {
  add("project_start", [own], project.projectStart(own === null ? null : { start_prompt: own }))
  add("project_review", [own], project.projectReview({ review_prompt: own }))
  add("project_merge", [own], project.projectMerge({ merge_prompt: own }))
  for (const reviewer of [null, "  Look at the SQL only.  ", "   "])
    add("reviewer_instructions", [own, reviewer], project.reviewerInstructions({ review_prompt: own }, reviewer === null ? {} : { prompt: reviewer }))
}
for (const [kind, group_name, p] of [
  [{ _tag: "Code" }, null, web],
  [{ _tag: "Document" }, "Shop", null],
  [{ _tag: "Scratch" }, null, null],
  [{ _tag: "Assistant" }, null, null],
  [{ _tag: "Learning" }, null, null],
  [{ _tag: "Review" }, null, null],
  [{ _tag: "Stack" }, "Shop", web],
])
  add("key_prefix", [kind, group_name, p], keyPrefix(kind, { group_name }, p))

// ---------------------------------------------------------------- the MCP servers' instructions (mcp/McpServers.ts)

const mcp = await import(join(src, "mcp", "McpServers.ts"))
constant("INSTRUCTIONS", mcp.INSTRUCTIONS)
constant("GH_INSTRUCTIONS", mcp.GH_INSTRUCTIONS)
constant("DESKTOP_INSTRUCTIONS", mcp.DESKTOP_INSTRUCTIONS)
constant("SPACES_INSTRUCTIONS", mcp.SPACES_INSTRUCTIONS)
constant("BROWSER_INSTRUCTIONS", mcp.BROWSER_INSTRUCTIONS)
constant("IMAGES_INSTRUCTIONS", (await import(join(src, "images", "tools.ts"))).IMAGES_INSTRUCTIONS)
for (const account of [null, "octo"]) add("gh_instructions", [account], mcp.ghInstructions(account))
for (const server of ["huntaway", "gh", "desktop", "spaces", "browser", "other"]) {
  const info = mcp.SERVER_INFO[server]
  add("server_info", [server], info === undefined ? null : [info.name, info.instructions])
}

// ---------------------------------------------------------------- side calls' inputs (titles/text.test.ts and more)

const titleText = await import(join(src, "agents", "titles", "text.ts"))
const stackText = await import(join(src, "agents", "stackTitles", "text.ts"))
// WindowPrompt.ts doesn't export its two strings: they're read from its source.
const windowTs = readFileSync(join(src, "agents", "WindowPrompt.ts"), "utf8")
const stringConst = (name) => JSON.parse(new RegExp(`^const ${name} = ("[^"\\n]*")$`, "m").exec(windowTs)?.[1] ?? "null")
constant("WINDOW_SYSTEM_PROMPT", stringConst("SYSTEM_PROMPT"))
constant("WINDOW_PROMPT", stringConst("PROMPT"))
const steer = (text, from_agent) => ({ text, from_agent })
const refreshTask = (o) => ({ title: " Fix login ", description: "The login page 500s", steering: [], queued_user_text: null, ...o })
const manyReplies = Array.from({ length: titleText.MESSAGES + 5 }, (_, i) => [null, `${i}${"y".repeat(titleText.MESSAGE_CHARS)}`])
for (const [task, replies, since, earlier] of [
  [
    refreshTask({ steering: [steer("and the logout page", false), steer("ok", true), steer("  ", false)], queued_user_text: "then deploy it" }),
    [
      [null, "Use the new API"],
      [`${"x".repeat(titleText.AGENT_CHARS)}Should I fix the session too?`, "Yes"],
    ],
    "Merged. What next?",
    0,
  ],
  [refreshTask({}), manyReplies, null, 0],
  [refreshTask({}), manyReplies.slice(5), null, 5],
  [refreshTask({ description: "", queued_user_text: "wrong browser " }), [[null, "wrong browser"]], null, 0],
  [
    refreshTask({ description: "d".repeat(3005) }),
    [
      [null, "wrong browser"],
      [null, "wrong browser"],
      ["   ", "Use option B"],
      ["A: keep the index; B: replace it", "Use option B"],
    ],
    null,
    2,
  ],
  [refreshTask({ queued_user_text: "Use option B" }), [["A", "Use option B"]], "A: keep the index; B: replace it", 0],
])
  add(
    "refresh_input",
    [task, replies, since, earlier],
    titleText.refreshInput({ ...task, steering: task.steering.map((s) => ({ ...s, id: s.text, run_id: "r", written: true })) }, replies, since, earlier),
  )
/** A stack's levels as rows: each starts from the one it lands after (`after`, its index in `levels`), or none. */
const stackRows = (levels) =>
  levels.map((l, i) => ({
    id: `t${i}`,
    kind: "task",
    merges_into: null,
    start_from: l.after === undefined ? null : { type: "task", task_id: l.after === "gone" ? "gone" : `t${l.after}` },
    title: l.title,
    description: l.description,
  }))
for (const levels of [
  [{ title: " Login API ", description: "" }],
  [
    { title: "Login API", description: "  The server side.\n" },
    { title: "Login UI", description: "", after: 0 },
    { title: "Logout", description: "d".repeat(1003), after: 0 },
    { title: "Docs", description: "x", after: "gone" },
  ],
  Array.from({ length: 32 }, (_, i) => ({ title: `Level ${i}`, description: "", after: i === 0 ? undefined : i - 1 })),
]) {
  const rows = stackRows(levels)
  const index = new Map(rows.map((t, i) => [t.id, i + 1]))
  const rust = rows.map((t) => ({
    title: t.title,
    description: t.description,
    lands_after: t.start_from === null ? null : (index.get(t.start_from.task_id) ?? null),
  }))
  add("stack_input", [rust], stackText.stackInput(rows, rows))
}

// ---------------------------------------------------------------- the tools as `tools/list` shows them

// Not a fixture but the source the Rust reads (src/fixtures/tools.json, a folder the formatter leaves alone): every tool
// of the board's own servers, each server's in its `tools/list` order, as `listed` (mcp/tool.ts) and `listedOn`
// (mcp/McpServers.ts) give it: name, description, JSON Schema, and on the servers other than the board's,
// `readOnlyHint`.
// The server's own `effect` (pnpm keeps it under apps/server/node_modules), whose package has one entry for each.
const serverRequire = createRequire(join(root, "apps", "server", "package.json"))
const { Tool } = await import(serverRequire.resolve("effect/ai"))
const { Context } = await import(serverRequire.resolve("effect"))
const { listed } = await import(join(src, "mcp", "tool.ts"))
const { BOARD_TOOLS } = await import(join(root, "packages", "shared", "src", "boardTools.ts"))
const toolsOf = async (...modules) => {
  const found = []
  for (const m of modules) for (const v of Object.values(await import(join(src, m)))) if (Tool.isUserDefined(v) && !found.includes(v)) found.push(v)
  return found
}
const boardModules = [
  "a2ui",
  "automations",
  "connections",
  "learning",
  "pens",
  "projects",
  "questions",
  "review",
  "suggestions",
  "tasks",
  "tracking",
  "wait",
  "workflows",
]
const board = await toolsOf(...boardModules.map((m) => `mcp/tools/${m}.ts`), "browser/renderTools.ts")
const ranked = BOARD_TOOLS.map((name) => {
  const tool = board.find((t) => t.name === name)
  assert.ok(tool !== undefined, `the board's tool ${name}`)
  return tool
})
assert.deepStrictEqual(
  board.map((t) => t.name).filter((n) => !BOARD_TOOLS.includes(n)),
  [],
  "every board tool is in BOARD_TOOLS",
)
const listedOn = (server, tool) =>
  server === "huntaway" ? listed(tool) : { ...listed(tool), annotations: { readOnlyHint: Context.get(tool.annotations, Tool.Readonly) } }
const { GH_TOOLS } = await import(join(src, "mcp", "tools", "gh.ts"))
const { DESKTOP_TOOLS } = await import(join(src, "desktop", "tools.ts"))
const { SPACES_TOOLS } = await import(join(src, "spaces", "tools.ts"))
const { BROWSER_TOOLS } = await import(join(src, "browser", "tools.ts"))
// HE-148: the `images` server, defined beside the built-in ones (images/ImageTools.ts), its tools in the order it adds them.
const imageTools = await import(join(src, "images", "tools.ts"))
const IMAGE_TOOLS = [imageTools.GenerateImage, imageTools.EditImage, imageTools.ListImages, imageTools.GetImage, imageTools.AttachImage]
const toolTs = await import(join(src, "mcp", "tool.ts"))
/** What the dispatcher knows of a tool besides its listing (mcp/tool.ts's annotations), for the MCP crate. */
const meta = (tool) => ({
  rerunnable: Context.get(tool.annotations, toolTs.Rerunnable),
  for_reviewers: Context.get(tool.annotations, toolTs.ForReviewers),
  reviewers_only: Context.get(tool.annotations, toolTs.ReviewersOnly),
  learning_only: Context.get(tool.annotations, toolTs.LearningOnly),
  for_planning: Context.get(tool.annotations, toolTs.ForPlanning),
  approval_kind: Context.get(tool.annotations, toolTs.ApprovalKind),
  read_only: Context.get(tool.annotations, Tool.Readonly),
})
const catalog = Object.entries({
  huntaway: ranked,
  gh: GH_TOOLS,
  desktop: DESKTOP_TOOLS,
  spaces: SPACES_TOOLS,
  browser: BROWSER_TOOLS,
  images: IMAGE_TOOLS,
}).map(([server, tools]) => ({
  server,
  tools: tools.map((t) => ({ listed: listedOn(server, t), meta: meta(t) })),
}))
writeFileSync(join(crate, "src", "fixtures", "tools.json"), `${JSON.stringify(catalog, null, 1)}\n`)
console.log(`${catalog.map((s) => `${s.tools.length} ${s.server}`).join(", ")} tools written to src/fixtures/tools.json`)

const out = join(crate, "tests", "fixtures", "prompts.json")
mkdirSync(dirname(out), { recursive: true })
writeFileSync(out, `${JSON.stringify(cases, null, 1)}\n`)
console.log(`${cases.length} cases written to ${out}`)
