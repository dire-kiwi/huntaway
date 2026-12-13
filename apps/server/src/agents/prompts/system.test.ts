import { assert, describe, it } from "@effect/vitest"
import { PenId, ProfileId, ProjectId, SubjectId, TaskId, threadKindOf } from "@huntaway/contracts"
import type { StartFrom, ThreadKindFields } from "@huntaway/contracts"
import type { DocumentFile } from "../../prompts/documentGuide.ts"
import type { SetBrief, SetMember } from "../../prompts/setNote.ts"
import { githubNote } from "../../prompts/github.ts"
import { BUILDER_KEPT_FROM, LEARNING_BUILDER, learningBuilder } from "../../prompts/learning.ts"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM, settingsAgentDef } from "../../prompts/settingsAgent.ts"
import { GuideAnswer, GuidePublish, LearningFinish, LearningGet, LearningSet, QuizAsk, QuizHint, QuizMark, QuizPrepare } from "../../mcp/tools/learning.ts"
import type { PromptContext, PromptProject, PromptTask } from "./context.ts"
import { systemPromptGoldens } from "./fixtures/systemPrompts.ts"
import { basePrompt, systemPrompt } from "./system.ts"

// What a run is told (huntaway's agent/runner/prompt.test.ts, the system prompt's cases), on the pure builder: first
// the goldens, what the old builder gave for the same input, then the old test's cases one by one.

type Thread = PromptTask & ThreadKindFields

const thread = (o: Partial<Thread> = {}): Thread => ({
  id: TaskId.make("t1"),
  kind: "task",
  task_type: null,
  project_id: ProjectId.make("pr"),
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

const web: PromptProject = {
  id: ProjectId.make("pr"),
  name: "Web",
  key: "WEB",
  repo_path: "/src/web",
  base_branch: "main",
  pull_requests: true,
  start_prompt: null,
}

const profiles = [
  { id: ProfileId.make("me"), name: "personal", agent_access: [] },
  { id: ProfileId.make("w"), name: "work", agent_access: ["personal"] },
  { id: ProfileId.make("l"), name: "lab", agent_access: [] },
]

const context = (task: Thread, o: Partial<PromptContext> = {}): PromptContext => ({
  task,
  project: task.project_id === null ? null : web,
  parent: null,
  group: [],
  docs: [],
  target: null,
  codex: false,
  plan: false,
  profile: { id: ProfileId.make("me"), name: "personal" },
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

const told = (task: Thread, o: Partial<PromptContext> = {}) => systemPrompt(threadKindOf(task), context(task, o))
const base = (task: Thread, o: Partial<PromptContext> = {}) => basePrompt(threadKindOf(task), context(task, o))

const onGithub = { remote: "origin", repo: "o/web" }
const fromTask: StartFrom = { type: "task", task_id: TaskId.make("t3") }
const groupProjects = [
  { id: ProjectId.make("pr"), name: "Web", key: "WEB", repo_path: "/src/web" },
  { id: ProjectId.make("ap"), name: "Api", key: "API", repo_path: "/src/api" },
]
const planAndDiagram: ReadonlyArray<DocumentFile> = [
  ["plan", "/d/plan.html"],
  ["diagram", "/d/diagram.mmd"],
]
const inWorktree = { worktree_path: "/w/7-fix-it", branch: "ia/web-7-fix-it", base_branch: "main" }

/** HE-118: a set across three repositories led by WEB-7, its API task in To do, its docs' past it. */
const member = (o: Partial<SetMember>): SetMember => ({
  key: "WEB-7",
  title: "Fix it",
  project: "Web",
  repository: "/src/web",
  worktree: "/w/7-ia-web-7-fix-it",
  branch: "ia/web-7-fix-it",
  base: "main",
  status: "in_progress",
  closed: false,
  lead: false,
  self: false,
  granted: false,
  ...o,
})
const setOf = (self: string, granted: boolean): SetBrief => ({
  noDirs: false,
  members: [
    member({ lead: true, self: self === "WEB-7", worktree: "/w/7-fix-it" }),
    member({ key: "API-3", project: "Api", repository: "/src/api", worktree: "/a/3-ia-web-7-fix-it", status: "todo", granted, self: self === "API-3" }),
    member({ key: "DOC-2", project: "Docs", repository: "/src/docs", worktree: "/d/2-ia-web-7-fix-it", status: "in_review", self: self === "DOC-2" }),
  ],
})

/** A learning subject's thread (HE-129). */
const learning = thread({
  task_type: "learning",
  learning_subject_id: SubjectId.make("s1"),
  number: 12,
  title: "Roadbook: the language",
  use_worktree: false,
  work_dir: "documents/t1",
})

/** The cases the goldens were recorded for: (name, thread, context). */
const cases: ReadonlyArray<readonly [string, Thread, Partial<PromptContext>]> = [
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
    thread({ worktree_path: "/w/7", branch: "ia/web-7", base_branch: "ia/web-3", merges_into: TaskId.make("t3") }),
    { target: { number: 3, title: "Big", branch: "ia/web-3" }, ghTools: true },
  ],
  [
    "code, merges into a task without a branch, Codex in plan mode with docs and desktop",
    thread({ merges_into: TaskId.make("t3") }),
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
      group: groupProjects,
      docs: [
        ["artifact", "/d/artifact.html"],
        ["diagram", "/d/diagram.mmd"],
      ],
    },
  ],
  ["scratch, no project", thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask" }), { tmp: "/tmp/x" }],
  ["scratch, a chat's folder", thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask", work_dir: "/data/profiles/p/scratch" }), {}],
  ["scratch, in a project", thread({ task_type: "scratch", number: 2, title: "Ask" }), {}],
  ["group", thread({ project_id: null, group_name: "Shop", number: 1, title: "Plan it" }), { group: groupProjects.slice(0, 1) }],
  ["group, no projects", thread({ project_id: null, group_name: "Shop", number: 1, title: "Plan it" }), {}],
  [
    "assistant",
    thread({ project_id: null, task_type: "assistant", number: 1, title: "Assistant", work_dir: "assistants/t1" }),
    { memory: "\n\n## Your memory\n\n(memory)" },
  ],
  ["assistant on Codex, no workspace", thread({ project_id: null, task_type: "assistant", number: 1, title: "Assistant" }), { codex: true }],
  ["routine", thread({ project_id: null, task_type: "routine", number: 2, title: "Inbox", parent_id: TaskId.make("a1"), work_dir: "assistants/a1" }), {}],
  ["pens thread", thread({ project_id: null, task_type: "pens", number: 3, title: "Pens" }), {}],
  ["pens thread on Codex", thread({ project_id: null, task_type: "pens", number: 3, title: "Pens" }), { codex: true }],
  [
    "pen thread",
    thread({ project_id: null, task_type: "pen", number: 4, title: "Pen: Today", pen_id: PenId.make("p1") }),
    { pen: '\n\nYour pen, as it was when this run started: "Today" (id p1), with no tasks in it yet.' },
  ],
  [
    "reviewer with a ready worktree",
    thread({ kind: "review", parent_id: TaskId.make("t3"), number: 0, title: "Review" }),
    {
      parent: { number: 3, title: "Fix it", worktree_path: "/w/3", branch: "ia/web-3", worktree_ready: true },
      tmp: "/tmp/ha/3",
      docsTools: true,
      ghTools: true,
    },
  ],
  [
    "summarizer",
    thread({ kind: "review", task_type: "summary", parent_id: TaskId.make("t3"), number: 0, title: "Summary" }),
    { parent: { number: 3, title: "Fix it", worktree_path: null, branch: null, worktree_ready: false } },
  ],
  ["workflow step, no parent", thread({ kind: "review", task_type: "workflow", parent_id: TaskId.make("t3"), number: 0, title: "Step" }), {}],
  ["learning thread", learning, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread on an ACP agent", learning, { codex: true, acp: true }],
  ["learning thread in no project", { ...learning, project_id: null, title: "Rocket engines" }, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread with a builder", learning, { builder: "claude-opus-5-5", docsTools: true }],
]

/**
 * A system prompt is in paragraphs, with a blank line between them: none is empty, and no line starts or ends with a
 * space (as a sentence joined on to the one before would).
 */
const assertParagraphs = (text: string) => {
  assert.isTrue(text.includes("\n\n") && !text.includes("\n\n\n"), text)
  assert.isTrue(
    text.split("\n").every((l) => l.trim() === l),
    text,
  )
  assert.isTrue(
    text.split("\n\n").every((p) => p.trim() !== ""),
    text,
  )
}

describe("systemPrompt", () => {
  it("tells each kind of thread what the old builder told it, word for word", () => {
    assert.deepStrictEqual(
      cases.map(([name]) => name),
      Object.keys(systemPromptGoldens),
    )
    for (const [name, task, o] of cases) assert.strictEqual(told(task, o), systemPromptGoldens[name], name)
  })

  it("a set's lead on an agent that takes no other folders is told it was given none of them (HE-118)", () => {
    const acp = { ...setOf("WEB-7", false), noDirs: true }
    const text = base(thread(inWorktree), { set: acp })
    assert.include(text, "Your agent can't be given other folders yet, so this run was given none of the set's other worktrees.")
    assert.include(text, "Don't work in the worktrees of API-3, DOC-2")
    assert.notInclude(text, "given to you for this run")
    assertParagraphs(text)
    // A set down to one task is an ordinary task.
    const alone = { noDirs: false, members: setOf("WEB-7", false).members.slice(0, 1) }
    assert.strictEqual(base(thread(inWorktree), { set: alone }), base(thread(inWorktree)))
  })

  it("tells agents which boards they reach", () => {
    let note = told(thread())
    assert.isTrue(note.includes("also reach these profiles' boards: work."), note)
    assert.isTrue(note.includes("their projects aren't listed: lab."), note)
    note = told(thread(), { profile: { id: ProfileId.make("l"), name: "lab" } })
    assert.isTrue(!note.includes("Your board tools also reach") && note.includes("personal, work"), note)
  })

  it("a group task is told its group's projects", () => {
    const text = base(thread({ project_id: null, group_name: "Shop", number: 1, title: "Plan it" }), { group: groupProjects.slice(0, 1) })
    assert.isTrue(text.includes('task G-1 ("Plan it"') && text.includes("Web (key WEB, id pr, repository /src/web)"), text)
    assertParagraphs(text)
  })

  it("the assistant is told what it is", () => {
    const text = base(thread({ project_id: null, task_type: "assistant", number: 1, work_dir: "assistants/t1" }))
    assert.isTrue(text.includes("thread A-1 (id t1)"), text)
    assert.isTrue(text.includes("personal assistant") && text.includes("aren't a coding agent"), text)
    assert.isTrue(text.includes("(assistants/t1 in the board's data dir)"), text)
    assert.isTrue(text.includes("`create_task`") && text.includes("list_projects") && text.includes("request_user_input"), text)
    assert.isTrue(!text.includes('In review".'), text)
    assert.isTrue(text.includes("`at` routine") && text.includes("message_assistant"), text)
    assertParagraphs(text)
  })

  // HA-322: the long-lived threads hand the user's requests to background subagents and report back.
  it("the assistant and the pens threads are told to hand requests to background subagents", () => {
    const threads = [
      thread({ project_id: null, task_type: "assistant", number: 1 }),
      thread({ project_id: null, task_type: "pens", number: 1 }),
      thread({ project_id: null, task_type: "pen", number: 2 }),
    ]
    for (const t of threads) {
      const text = base(t)
      assert.isTrue(text.includes("run_in_background: true") && text.includes("then end your turn so they can go on"), text)
      assert.isTrue(text.includes("starts with none of this conversation") && text.includes("When a subagent finishes"), text)
      // The delegation paragraphs come before the last one, on asking the user.
      assert.isTrue(text.indexOf("Don't do the user's requests yourself") < text.indexOf("If you need a decision"), text)
      assertParagraphs(text)
    }
    // On Codex the run ends with the turn, and its subagents with it: it waits for them in its turn instead.
    for (const t of threads) {
      const text = base(t, { codex: true })
      assert.isTrue(text.includes("`wait` (collab)") && text.includes("Don't end your turn while any is still running"), text)
      assert.isTrue(!text.includes("run_in_background") && !text.includes("then end your turn so they can go on") && !text.includes("you're woken"), text)
      assert.isTrue(text.indexOf("Don't do the user's requests yourself") < text.indexOf("If you need a decision"), text)
      assertParagraphs(text)
    }
    // A routine's thread keeps its own instructions.
    assert.isTrue(!base(thread({ project_id: null, task_type: "routine", number: 2 })).includes("run_in_background"))
  })

  it("a routine thread is told what it is and works in the assistant's workspace", () => {
    const text = base(thread({ project_id: null, task_type: "routine", number: 2, parent_id: TaskId.make("a1"), work_dir: "assistants/a1" }))
    assert.isTrue(text.includes("thread A-2 (id t1)") && text.includes("(id a1)"), text)
    assert.isTrue(text.includes("(assistants/a1 in the board's data dir)"), text)
    assert.isTrue(text.includes("NO_REPLY") && text.includes("posted to your"), text)
    assertParagraphs(text)
  })

  // HA-198: a question left in a summary puts the task in "In review", where it looks finished.
  it("agents are told to ask rather than leave a question in their summary", () => {
    for (const t of [thread(), thread({ task_type: "scratch", project_id: null }), thread({ project_id: null, group_name: "Shop" })]) {
      const text = base(t)
      assert.isTrue(text.includes("You must call `request_user_input` before you end a turn whose last message needs something from the user"), text)
      assert.isTrue(text.includes("The one exception is an offer of something extra once everything the user asked for is done"), text)
      assertParagraphs(text)
    }
  })

  it("a task on GitHub is told to open a pull request", () => {
    const task = thread({ worktree_path: "/w/1-fix-it", branch: "ia/web-1-fix-it" })
    // Pushed to a mirror: gh is told which repository, as it would pick the fetch remote's.
    const github = { remote: "origin", repo: "o/web-mirror" }
    let text = base(task, { github })
    assert.isTrue(text.includes("Do not merge or switch branches unless asked."), text)
    assert.isTrue(text.includes("on GitHub (o/web-mirror)") && text.includes("`git push -u origin ia/web-1-fix-it`"), text)
    assert.isTrue(text.includes("into `main` in o/web-mirror (`gh pr create --repo o/web-mirror --head ia/web-1-fix-it --base main`"), text)
    // With the gh server, which turns away gh in Bash, through its tools.
    text = base(task, { github, ghTools: true })
    assert.isTrue(text.includes("in o/web-mirror (the gh tools' pr_create with repo `o/web-mirror`, head `ia/web-1-fix-it` and base `main`)"), text)
    assert.isTrue(!text.includes("gh pr create"), text)
    // Without GitHub (or a branch of its own), it leaves pushing to the user.
    text = base(task)
    assert.isTrue(text.includes("Do not push, merge, or switch branches unless asked.") && !text.includes("open a pull request"), text)
    assert.isTrue(!base(thread(), { github }).includes("open a pull request"))
    // Every agent is told it can wait on one, though.
    assert.isTrue(text.includes("For CI or reviews on a pull request, give it the `pull_request`"), text)
    // Its gh tools' note, after the rest.
    assert.isTrue(told(task, { github, ghTools: true }).includes(githubNote(null)))
  })

  it("a project can turn pull requests off", () => {
    const off = "This project's settings turn off pull requests"
    const task = thread(inWorktree)
    let text = base(task, { project: { ...web, pull_requests: false }, github: onGithub })
    assert.isTrue(!text.includes("open a pull request for this task's work") && text.includes(`${off} for its tasks, so don't push`), text)
    assert.isTrue(text.includes("Do not push, merge, or switch branches unless asked."), text)
    // A task without a branch of its own isn't told about them.
    text = base(thread(), { project: { ...web, pull_requests: false }, github: onGithub })
    assert.isTrue(!text.includes(off), text)
  })

  it("a plan task from before labels is told to make only its plan", () => {
    const text = base(thread({ title: "Plan search", number: 1, labels: ["plan"], work_dir: "documents/t1" }), {
      docs: [["plan", "/data/documents/t/plan.html"]],
    })
    assert.isTrue(text.includes('task WEB-1 ("Plan search"') && text.includes("you make a plan."), text)
    // HE-122: published with the docs server, starting from the plan it had before, if any.
    assert.isTrue(text.includes("`docs` MCP server's `publish_document`") && text.includes("If /data/documents/t/plan.html exists"), text)
    assert.isTrue(text.includes("Rather than changing code") && text.includes("break it into tasks"), text)
    assertParagraphs(text)
    assert.isTrue(text.includes("repository /src/web, which you can read") && !text.includes("worktree"), text)
    assert.isTrue(!text.includes("label plan") && !text.includes("carry it out in this task"), text)
    // It's told about the docs server's form fields, not the board's old plan components.
    assert.isTrue(text.includes("`<Approval />`") && !text.includes("<ia-question"), text)
  })

  it("a labelled task is told to write its documents besides its work", () => {
    const task = thread({ title: "Search", worktree_path: "/w/1", branch: "ia/web-1-search" })
    const plain = base(task)
    assert.isTrue(!plain.includes("label") && !plain.includes("publish_document"), plain)
    const text = base({ ...task, labels: ["plan", "diagram"] }, { docs: planAndDiagram })
    // A code task still, in its worktree.
    assert.isTrue(text.startsWith(plain) && text.includes("dedicated git worktree at /w/1"), text)
    assert.isTrue(text.includes("the labels plan, diagram") && text.includes("you make a plan and a diagram."), text)
    assert.isTrue(text.includes("The plan comes first") && text.includes("carry it out in this task") && !text.includes("Rather than changing code"), text)
    // HE-122: each published with the docs server, the diagram as an HTML page (docs renders no Mermaid).
    assert.isTrue(text.includes("Publish each as a document") && text.includes("If /d/diagram.mmd exists"), text)
    assert.isTrue(text.includes("draws the diagram as inline SVG") && !text.includes("The board shows"), text)
  })

  it("a reviewer is told what it reviews and not to change it", () => {
    const parent = { number: 1, title: "Fix it", worktree_path: "/w/1", branch: "ia/web-1-fix-it", worktree_ready: true }
    let text = base(thread({ kind: "review", parent_id: TaskId.make("p"), number: 0 }), { parent })
    assert.isTrue(text.startsWith('You are the code reviewer for task WEB-1 ("Fix it")') && text.includes("worktree at /w/1 on branch `ia/web-1-fix-it`"), text)
    assert.isTrue(text.includes("\n\nReview only:") && text.includes("call `submit_review` exactly once"), text)
    assertParagraphs(text)
    text = base(thread({ kind: "review", task_type: "summary", parent_id: TaskId.make("p"), number: 0 }), { parent })
    assert.isTrue(text.startsWith("You summarise the changes made for task WEB-1") && text.includes("\n\nRead only:"), text)
    assertParagraphs(text)
    // Reviewers aren't told of other profiles' boards or the docs server, and share the task's temp folder.
    text = told(thread({ kind: "review", parent_id: TaskId.make("p"), number: 0 }), { parent, docsTools: true, tmp: "/tmp/t" })
    assert.isTrue(
      !text.includes("Your profile on the board") && !text.includes("publish it as a document") && text.includes("shared with the task's agent"),
      text,
    )
  })

  it("a scratch task is told it has no repository", () => {
    let text = base(thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask" }))
    assert.isTrue(text.includes('scratch task S-1 ("Ask"') && text.includes("isn't in a project or a repository"), text)
    assert.isTrue(text.includes("the task's own folder") && text.includes("write freely") && !text.includes("worktree"), text)
    // One from a scratch chat isn't told its (maybe shared) folder is free to write in.
    text = base(thread({ project_id: null, task_type: "scratch", number: 1, title: "Ask", work_dir: "/data/profiles/p/scratch" }))
    assert.isTrue(text.includes("a scratch folder") && !text.includes("write freely"), text)
    assertParagraphs(text)
  })

  it("a scratch task in a project reads it", () => {
    const text = base(thread({ task_type: "scratch", number: 2, title: "Ask" }))
    assert.isTrue(
      text.includes('scratch task WEB-2 ("Ask"') && text.includes("in the project Web") && text.includes("repository /src/web, which you can read"),
      text,
    )
    assert.isTrue(text.includes("Don't change the repository") && !text.includes("subproject") && !text.includes("isn't in a project"), text)
    assertParagraphs(text)
  })

  it("a Codex run in plan mode is told so, and of the gh server in Codex's words", () => {
    const text = told(thread(), { codex: true, plan: true, ghTools: true })
    assert.isTrue(text.includes("You are in plan mode") && text.includes("`gh.pr_view`") && !text.includes(githubNote(null)), text)
    // Claude Code tells Claude itself.
    assert.isTrue(!told(thread(), { plan: true }).includes("You are in plan mode"))
  })

  it("is told of interactive replies while the a2ui experiment is on, and reviewers aren't (HE-77)", () => {
    assert.isFalse(told(thread()).includes("a2ui_rules"))
    let text = told(thread(), { a2ui: true })
    assert.isTrue(text.includes("`<a2ui>` and `</a2ui>` lines") && text.includes("mcp__huntaway__a2ui_rules"), text)
    assertParagraphs(text)
    text = told(thread(), { a2ui: true, codex: true })
    assert.isTrue(text.includes("`huntaway.a2ui_check`"), text)
    const parent = { number: 1, title: "Fix it", worktree_path: "/w/1", branch: "ia/web-1-fix-it", worktree_ready: true }
    assert.isFalse(told(thread({ kind: "review", parent_id: TaskId.make("p"), number: 0 }), { parent, a2ui: true }).includes("a2ui_rules"))
  })

  it("a learning thread is told its subject, to load the record first, its skills, the learning tools by name, and what it isn't (HE-129)", () => {
    const own = base(learning)
    assert.isTrue(own.includes('learning thread, WEB-12 (id t1). The subject is "Roadbook: the language" of project Web (key WEB, id pr'), own)
    assert.isTrue(own.includes("start every sitting by calling `learning_get`, before anything else"), own)
    assert.isTrue(own.includes("`learning-guide`") && own.includes("`learning-quiz`") && own.includes("The board keeps the guide and the record"), own)
    for (const tool of [LearningGet, LearningSet, GuidePublish, GuideAnswer, QuizAsk, QuizHint, QuizMark, LearningFinish]) {
      assert.include(own, `- \`${tool.name}\`:`)
    }
    // HE-137: its guide is the board's, written in its folder and published; a question on it is answered under its passage.
    assert.isTrue(own.includes("`guide/` in your folder") && own.includes("Don't publish a guide as a Docs document"), own)
    assert.include(own, "A question on the guide comes as the user's message too")
    assert.include(own, "You don't change the project")
    assert.include(own, "create it with `create_task`")
    assert.notInclude(own, "In review")
    assertParagraphs(own)
    // An ACP agent has no skills, and is told so rather than to follow them.
    const acp = base(learning, { codex: true, acp: true })
    assert.include(acp, "Your agent isn't given skills on this board")
    assert.notInclude(acp, "Work by the two skills")
  })

  it("a learning thread in no project is told there's no repository, and to teach from sources it reads (HE-135)", () => {
    const own = base({ ...learning, project_id: null, title: "Rocket engines" })
    assert.isTrue(own.startsWith("You teach the user one subject on the Huntaway board"), own)
    assert.isTrue(own.includes('learning thread, S-12 (id t1). The subject is "Rocket engines". It isn\'t a part of any project on the board'), own)
    assert.include(own, "Each has a section on a subject that isn't a part of a project")
    assert.include(own, "from a source you read in this thread, named with its link")
    for (const tool of [LearningGet, LearningSet, QuizAsk, QuizHint, QuizMark, LearningFinish]) assert.include(own, `- \`${tool.name}\`:`)
    for (const not of ["repository /src/web", "the commit", "You don't change the project", "In review"]) assert.notInclude(own, not)
    assertParagraphs(own)
    const acp = base({ ...learning, project_id: null, title: "Rocket engines" }, { codex: true, acp: true })
    assert.include(acp, "establish each question's answer from a source you read in this thread")
  })

  it("a learning thread with a builder is told what the builder does and what stays its own (HE-134)", () => {
    const own = base(learning, { builder: "claude-opus-5-5" })
    assert.include(own, `built on another model than yours, claude-opus-5-5, which you have as the subagent \`${LEARNING_BUILDER}\``)
    // Between its skills and its tools: the guide and the questions are the builder's, the asking and the marks its own.
    assert.isTrue(
      own.indexOf("Work by the two skills") < own.indexOf(LEARNING_BUILDER) && own.indexOf(LEARNING_BUILDER) < own.indexOf("The learning tools"),
      own,
    )
    assert.isTrue(own.includes("- The guide:") && own.includes("- A question:") && own.includes("- A mark, or a hint:"), own)
    // A prepared question's answer goes to the board, not through what the builder returns: the thread asks by its id,
    // and reads what was expected from the record.
    assert.include(own, `hands the question to the board with its answer (\`${QuizPrepare.name}\`) and returns only the question's id (\`P3\`)`)
    assert.include(own, `ask it with \`${QuizAsk.name}\` and that id as \`prepared\`, and nothing else`)
    assert.include(own, "Give the id of a question the builder prepared as `prepared`")
    assert.notInclude(own, "you established from the repository in this turn")
    assert.include(own, "not what was expected, which it reads itself")
    assert.include(own, "Wait for the builder each time rather than running it in the background")
    assertParagraphs(own)
    // The same thread without one, and any agent that isn't Claude Code, is told nothing of it: only Claude Code is given the subagent.
    assert.strictEqual(base(learning, { builder: null }), base(learning))
    assert.notInclude(base(learning), LEARNING_BUILDER)
    assert.strictEqual(base(learning, { builder: "claude-opus-5-5", codex: true }), base(learning, { codex: true }))
    assert.strictEqual(base(learning, { builder: "claude-opus-5-5", codex: true, acp: true }), base(learning, { codex: true, acp: true }))
    // What the builder itself is told names the same tools as the thread's own, and none of the thread's as its to call.
    const builder = learningBuilder("claude-opus-5-5")
    assert.strictEqual(builder.model, "claude-opus-5-5")
    for (const tool of BUILDER_KEPT_FROM) assert.include(builder.prompt, `\`${tool}\``)
    assert.deepStrictEqual(BUILDER_KEPT_FROM, [QuizAsk.name, QuizHint.name, QuizMark.name, LearningFinish.name, GuideAnswer.name, "request_user_input"])
    // HE-137: it writes and publishes the guide on the board; answering a question on it is the thread's.
    assert.include(builder.prompt, `publish them with \`${GuidePublish.name}\``)
    assert.include(own, `answer it yourself, with \`${GuideAnswer.name}\``)
    assert.include(builder.prompt, `\`${LearningSet.name}\``)
    // It hands each question to the board, and is told its answers aren't to be in what it returns.
    assert.include(builder.prompt, `hand each question to the board with \`${QuizPrepare.name}\``)
    assert.include(builder.prompt, "nothing of its answer")
    assert.include(builder.prompt, "never write the answer to a question that isn't marked yet")
    assert.isFalse(BUILDER_KEPT_FROM.includes(QuizPrepare.name))
    assertParagraphs(builder.prompt)
    // HE-135: a subject of no project has no repository, and its thread and its builder are told of sources instead.
    const alone = base({ ...learning, project_id: null, title: "Rocket engines" }, { builder: "claude-opus-5-5" })
    assert.include(alone, `which you have as the subagent \`${LEARNING_BUILDER}\``)
    assert.include(alone, "have it survey the subject's sources")
    assert.notInclude(alone, "survey the code")
    assertParagraphs(alone)
    const sourced = learningBuilder("claude-opus-5-5", false).prompt
    assert.include(sourced, "The subject isn't a part of any project on the board, so there is no repository for it")
    assert.include(sourced, "Each has a section on a subject that isn't a part of a project")
    for (const not of ["You don't change the project", "the commit", "path:line", "of a project on the Huntaway board"]) assert.notInclude(sourced, not)
    for (const tool of BUILDER_KEPT_FROM) assert.include(sourced, `\`${tool}\``)
    assertParagraphs(sourced)
    assert.include(builder.prompt, "You don't change the project")
  })

  it("a stack's own thread is told it manages the stack, and its stack last (HE-105)", () => {
    const stack = thread({ task_type: "stack", parent_id: TaskId.make("bottom"), number: 9, title: "Stack: Login", use_worktree: false })
    const own = base(stack)
    assert.isTrue(own.startsWith("You look after one stack of tasks on the Huntaway board") && own.includes('thread WEB-9 ("Stack: Login", id t1)'), own)
    assert.isTrue(own.includes("of project Web (repository /src/web)") && own.includes("git rebase --onto") && own.includes("--force-with-lease"), own)
    assert.isTrue(own.includes("never rewrite a branch under a working agent") && own.includes("don't move it to another status"), own)
    assertParagraphs(own)
    const text = told(stack, { stackBrief: '\n\nYour stack, as it was when this run started: "Login"' })
    assert.isTrue(text.endsWith('\n\nYour stack, as it was when this run started: "Login"'), text)
  })

  it("a stack's level is told to refer stack management to the stack's thread (HE-105)", () => {
    const stackLevel = { title: "Login", level: 2, levels: 3, thread: "WEB-9" }
    const text = base(thread(), { stackLevel })
    assert.isTrue(text.includes('This task is level 2 of 3 of a stack ("Login"), whose own thread, WEB-9, manages the stack as a whole.'), text)
    assert.isTrue(text.includes("Refer any stack management to it") && text.includes("`send_to_task` (task WEB-9)"), text)
    assertParagraphs(text)
    assert.isFalse(base(thread()).includes("stack as a whole"))
  })

  it("regular agents are told to ask the assistant for Huntaway config changes, while the assistant delegates to its settings subagent (HE-164)", () => {
    const regular = [
      thread(),
      thread({ task_type: "scratch", project_id: null, number: 1 }),
      thread({ work_dir: "documents/t1", labels: ["plan"] }),
      thread({ project_id: null, group_name: "Shop", number: 1 }),
      thread({ project_id: null, task_type: "pens", number: 3 }),
      thread({ project_id: null, task_type: "pen", number: 4, pen_id: PenId.make("p1") }),
      thread({ task_type: "stack", parent_id: TaskId.make("bottom"), number: 9, use_worktree: false }),
      learning,
    ]
    for (const t of regular) {
      const text = told(t)
      assert.include(text, "You can't change Huntaway's global or project settings, workflows or automations yourself")
      assert.include(text, "ask the profile's assistant instead")
      assert.include(text, "`include_assistant: true`")
      assertParagraphs(text)
    }

    // Assistant on Claude Code delegates global and per-project settings to its dedicated `settings` subagent.
    const assistantClaude = told(thread({ project_id: null, task_type: "assistant", number: 1, work_dir: "assistants/t1" }))
    assert.include(assistantClaude, `delegate to your dedicated \`${SETTINGS_AGENT}\` subagent`)
    assert.include(assistantClaude, "dedicated `settings` MCP server")
    assert.notInclude(assistantClaude, "You can't change Huntaway's global or project settings")
    assertParagraphs(assistantClaude)

    // Assistant on Codex/ACP uses the `settings` MCP server directly.
    const assistantCodex = told(thread({ project_id: null, task_type: "assistant", number: 1 }), { codex: true })
    assert.include(assistantCodex, "You have the dedicated `settings` MCP server for managing Huntaway's global settings")
    assert.notInclude(assistantCodex, `delegate to your dedicated \`${SETTINGS_AGENT}\` subagent`)
    assert.notInclude(assistantCodex, "You can't change Huntaway's global or project settings")
    assertParagraphs(assistantCodex)

    // Routines and threads under a task (review/summary/workflow) do not get the regular-agent config-changes note.
    const routineText = told(thread({ project_id: null, task_type: "routine", number: 2, parent_id: TaskId.make("a1") }))
    assert.notInclude(routineText, "You can't change Huntaway's global or project settings")
    const reviewText = told(thread({ kind: "review", parent_id: TaskId.make("t3"), number: 0 }))
    assert.notInclude(reviewText, "You can't change Huntaway's global or project settings")

    // The dedicated settings subagent's own prompt is well-formatted and covers global and project settings.
    const def = settingsAgentDef()
    assert.include(def.description, "`settings` MCP server")
    assert.include(def.prompt, "`get_host_settings`")
    assert.include(def.prompt, "`update_project`")
    assert.include(def.prompt, "`get_agent_tools`")
    assert.include(def.prompt, "`list_profiles`")
    assert.include(def.prompt, "`get_approval_rules`")
    assert.include(SETTINGS_AGENT_KEPT_FROM, "request_user_input")
    assertParagraphs(def.prompt)
  })
})
