import { assert, describe, it } from "@effect/vitest"
import { PenId, ProfileId, ProjectId, SubjectId, TaskId, threadKindOf } from "@huntaway/contracts"
import type { StartFrom } from "@huntaway/contracts"
import type { DocumentFile } from "../../prompts/documentGuide.ts"
import { githubNote } from "../../prompts/github.ts"
import { BUILDER_KEPT_FROM, LEARNING_BUILDER, learningBuilder } from "../../prompts/learning.ts"
import type { SetBrief, SetMember } from "../../prompts/setNote.ts"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM, settingsAgentDef } from "../../prompts/settingsAgent.ts"
import { GuideAnswer, GuidePublish, LearningFinish, LearningGet, LearningSet, QuizAsk, QuizHint, QuizMark, QuizPrepare } from "../../mcp/tools/learning.ts"
import { promptThread as thread } from "../tests/helpers.ts"
import type { PromptThread as Thread } from "../tests/helpers.ts"
import type { PromptContext, PromptProject } from "./context.ts"
import { systemPromptGoldens } from "./fixtures/systemPrompts.ts"
import { basePrompt, systemPrompt } from "./system.ts"

const pr = ProjectId.make("pr")
const t3 = TaskId.make("t3")
const web: PromptProject = { id: pr, name: "Web", key: "WEB", repo_path: "/src/web", base_branch: "main", pull_requests: true, start_prompt: null }
const profiles = [
  { id: ProfileId.make("me"), name: "personal", agent_access: [] },
  { id: ProfileId.make("w"), name: "work", agent_access: ["personal"] },
  { id: ProfileId.make("l"), name: "lab", agent_access: [] },
]
const baseCtx: Omit<PromptContext, "task" | "project"> = {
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
}
const told = (task: Thread, o: Partial<PromptContext> = {}) =>
  systemPrompt(threadKindOf(task), { ...baseCtx, task, project: task.project_id === null ? null : web, ...o })
const base = (task: Thread, o: Partial<PromptContext> = {}) =>
  basePrompt(threadKindOf(task), { ...baseCtx, task, project: task.project_id === null ? null : web, ...o })

const onGithub = { remote: "origin", repo: "o/web" }
const gh = { github: onGithub, ghTools: true }
const fromTask: StartFrom = { type: "task", task_id: t3 }
const groupProjects = [
  { id: pr, name: "Web", key: "WEB", repo_path: "/src/web" },
  { id: ProjectId.make("ap"), name: "Api", key: "API", repo_path: "/src/api" },
]
const planAndDiagram: ReadonlyArray<DocumentFile> = [
  ["plan", "/d/plan.html"],
  ["diagram", "/d/diagram.mmd"],
]
const artAndDiag: ReadonlyArray<DocumentFile> = [
  ["artifact", "/d/artifact.html"],
  ["diagram", "/d/diagram.mmd"],
]
const inWorktree = { worktree_path: "/w/7-fix-it", branch: "ia/web-7-fix-it", base_branch: "main" }
const wt7 = { worktree_path: "/w/7", branch: "ia/web-7", base_branch: "ia/web-3" }
const noProj = (o: Partial<Thread>) => thread({ project_id: null, ...o })
const rev = (o: Partial<Thread> = {}) => thread({ kind: "review", parent_id: t3, number: 0, ...o })
const asstT = (o: Partial<Thread> = {}) => noProj({ task_type: "assistant", number: 1, title: "Assistant", ...o })
const scratchT = (o: Partial<Thread> = {}) => noProj({ task_type: "scratch", number: 1, title: "Ask", ...o })
const groupT = noProj({ group_name: "Shop", number: 1, title: "Plan it" })

const m0: SetMember = {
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
}
const setOf = (self: string, granted: boolean): SetBrief => ({
  noDirs: false,
  members: [
    { ...m0, lead: true, self: self === "WEB-7", worktree: "/w/7-fix-it" },
    { ...m0, key: "API-3", project: "Api", repository: "/src/api", worktree: "/a/3-ia-web-7-fix-it", status: "todo", granted, self: self === "API-3" },
    { ...m0, key: "DOC-2", project: "Docs", repository: "/src/docs", worktree: "/d/2-ia-web-7-fix-it", status: "in_review", self: self === "DOC-2" },
  ],
})
const learning = thread({
  task_type: "learning",
  learning_subject_id: SubjectId.make("s1"),
  number: 12,
  title: "Roadbook: the language",
  use_worktree: false,
  work_dir: "documents/t1",
})
const rockets = { ...learning, project_id: null, title: "Rocket engines" }
const parentReady = { number: 3, title: "Fix it", worktree_path: "/w/3", branch: "ia/web-3", worktree_ready: true }
const parentNone = { number: 3, title: "Fix it", worktree_path: null, branch: null, worktree_ready: false }
const codexTargetCtx = {
  target: { number: 3, title: "Big", branch: null },
  codex: true,
  plan: true,
  ghTools: true,
  docsTools: true,
  desktopHost: "box",
  githubAccount: "octo",
}
const follower = thread({ number: 2, worktree_path: "/d/2-ia-web-7-fix-it", branch: "ia/web-7-fix-it", base_branch: "main" })
const penNote = '\n\nYour pen, as it was when this run started: "Today" (id p1), with no tasks in it yet.'
const learnTools = [LearningGet, LearningSet, QuizAsk, QuizHint, QuizMark, LearningFinish]

const cases: ReadonlyArray<readonly [string, Thread, Partial<PromptContext>]> = [
  ["code, plain", thread(), {}],
  ["code, worktree on GitHub, gh tools", thread(inWorktree), { ...gh, tmp: "/tmp/ha-1/abc", githubAccount: "octo" }],
  ["code, worktree on GitHub, gh CLI", thread({ ...inWorktree, base_branch: null }), { github: { remote: "origin", repo: "o/web-mirror" } }],
  ["code, the board opens the pull request", thread(inWorktree), { ...gh, boardPr: true }],
  ["code, pull requests off", thread(inWorktree), { project: { ...web, pull_requests: false }, github: onGithub }],
  ["code, a stack level", thread({ ...wt7, start_from: fromTask }), gh],
  ["code, a stack level on GitHub", thread({ ...wt7, start_from: fromTask, github_stack: 4 }), {}],
  ["code, from a pull request", thread({ ...wt7, base_branch: "feature", start_from: { type: "pull_request", number: 12 } }), {}],
  ["code, merges into another task", thread({ ...wt7, merges_into: t3 }), { target: { number: 3, title: "Big", branch: "ia/web-3" }, ghTools: true }],
  ["code, merges into a task without a branch, Codex in plan mode with docs and desktop", thread({ merges_into: t3 }), codexTargetCtx],
  ["code, a set's lead", thread({ ...inWorktree, branch: "ia/web-7-fix-it" }), { set: setOf("WEB-7", true), ...gh }],
  ["code, a set's follower", follower, { set: setOf("DOC-2", false), ...gh }],
  ["code, labelled plan and diagram", thread({ labels: ["plan", "diagram"], worktree_path: "/w/1", branch: "ia/web-1-search" }), { docs: planAndDiagram }],
  ["code, labelled artifact", thread({ labels: ["artifact"] }), { docs: [["artifact", "/d/artifact.html"]] }],
  ["documents only, plan", thread({ labels: ["plan"], work_dir: "documents/t1" }), { docs: [["plan", "/data/documents/t1/plan.html"]] }],
  ["documents only, no labels", thread({ work_dir: "documents/t1" }), {}],
  [
    "documents only, for a group",
    noProj({ group_name: "Shop", labels: ["diagram", "artifact"], work_dir: "documents/t1" }),
    { group: groupProjects, docs: artAndDiag },
  ],
  ["scratch, no project", scratchT(), { tmp: "/tmp/x" }],
  ["scratch, a chat's folder", scratchT({ work_dir: "/data/profiles/p/scratch" }), {}],
  ["scratch, in a project", thread({ task_type: "scratch", number: 2, title: "Ask" }), {}],
  ["group", groupT, { group: groupProjects.slice(0, 1) }],
  ["group, no projects", groupT, {}],
  ["assistant", asstT({ work_dir: "assistants/t1" }), { memory: "\n\n## Your memory\n\n(memory)" }],
  ["assistant on Codex, no workspace", asstT(), { codex: true }],
  ["routine", noProj({ task_type: "routine", number: 2, title: "Inbox", parent_id: TaskId.make("a1"), work_dir: "assistants/a1" }), {}],
  ["pens thread", noProj({ task_type: "pens", number: 3, title: "Pens" }), {}],
  ["pens thread on Codex", noProj({ task_type: "pens", number: 3, title: "Pens" }), { codex: true }],
  ["pen thread", noProj({ task_type: "pen", number: 4, title: "Pen: Today", pen_id: PenId.make("p1") }), { pen: penNote }],
  ["reviewer with a ready worktree", rev({ title: "Review" }), { parent: parentReady, tmp: "/tmp/ha/3", docsTools: true, ghTools: true }],
  ["summarizer", rev({ task_type: "summary", title: "Summary" }), { parent: parentNone }],
  ["workflow step, no parent", rev({ task_type: "workflow", title: "Step" }), {}],
  ["learning thread", learning, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread on an ACP agent", learning, { codex: true, acp: true }],
  ["learning thread in no project", rockets, { tmp: "/tmp/ha/12", docsTools: true, a2ui: true }],
  ["learning thread with a builder", learning, { builder: "claude-opus-5-5", docsTools: true }],
]

const para = (text: string) => {
  const lines = text.split("\n")
  assert.isTrue(
    text.includes("\n\n") && !text.includes("\n\n\n") && lines.every((l) => l.trim() === l) && text.split("\n\n").every((p) => p.trim() !== ""),
    text,
  )
}
const has = (text: string, ...ns: ReadonlyArray<string>) => {
  for (const n of ns) assert.include(text, n)
}
const pHas = (text: string, ...ns: ReadonlyArray<string>) => {
  has(text, ...ns)
  para(text)
}
const lacks = (text: string, ...ns: ReadonlyArray<string>) => {
  for (const n of ns) assert.notInclude(text, n)
}

describe("systemPrompt", () => {
  it("matches goldens, board access, sets (HE-118), and thread-kind descriptions", () => {
    assert.deepStrictEqual(
      cases.map(([n]) => n),
      Object.keys(systemPromptGoldens),
    )
    for (const [name, task, o] of cases) assert.strictEqual(told(task, o), systemPromptGoldens[name], name)

    const acpSet = base(thread(inWorktree), { set: { ...setOf("WEB-7", false), noDirs: true } })
    pHas(
      acpSet,
      "Your agent can't be given other folders yet, so this run was given none of the set's other worktrees.",
      "Don't work in the worktrees of API-3, DOC-2",
    )
    lacks(acpSet, "given to you for this run")
    assert.strictEqual(base(thread(inWorktree), { set: { noDirs: false, members: setOf("WEB-7", false).members.slice(0, 1) } }), base(thread(inWorktree)))

    has(told(thread()), "also reach these profiles' boards: work.", "their projects aren't listed: lab.")
    const lab = told(thread(), { profile: { id: ProfileId.make("l"), name: "lab" } })
    lacks(lab, "Your board tools also reach")
    has(lab, "personal, work")

    pHas(base(groupT, { group: groupProjects.slice(0, 1) }), 'task G-1 ("Plan it"', "Web (key WEB, id pr, repository /src/web)")
    const asst = base(asstT({ work_dir: "assistants/t1" }))
    pHas(asst, "thread A-1 (id t1)", "personal assistant", "aren't a coding agent", "(assistants/t1 in the board's data dir)")
    has(asst, "`create_task`", "list_projects", "request_user_input", "`at` routine", "message_assistant")
    lacks(asst, 'In review".')
    pHas(
      base(noProj({ task_type: "routine", number: 2, parent_id: TaskId.make("a1"), work_dir: "assistants/a1" })),
      "thread A-2 (id t1)",
      "(id a1)",
      "(assistants/a1 in the board's data dir)",
      "NO_REPLY",
      "posted to your",
    )

    const planDoc: ReadonlyArray<DocumentFile> = [["plan", "/data/documents/t/plan.html"]]
    const planOnly = base(thread({ title: "Plan search", number: 1, labels: ["plan"], work_dir: "documents/t1" }), { docs: planDoc })
    pHas(planOnly, 'task WEB-1 ("Plan search"', "you make a plan.", "`docs` MCP server's `publish_document`", "If /data/documents/t/plan.html exists")
    has(planOnly, "Rather than changing code", "break it into tasks", "repository /src/web, which you can read", "`<Approval />`")
    lacks(planOnly, "worktree", "label plan", "carry it out in this task", "<ia-question")

    const s1 = base(scratchT())
    has(s1, 'scratch task S-1 ("Ask"', "isn't in a project or a repository", "the task's own folder", "write freely")
    lacks(s1, "worktree")
    const s2 = base(scratchT({ work_dir: "/data/profiles/p/scratch" }))
    pHas(s2, "a scratch folder")
    lacks(s2, "write freely")
    const s3 = base(thread({ task_type: "scratch", number: 2, title: "Ask" }))
    pHas(s3, 'scratch task WEB-2 ("Ask"', "in the project Web", "repository /src/web, which you can read", "Don't change the repository")
    lacks(s3, "subproject", "isn't in a project")
  })

  it("handles delegation, user-input, GitHub PRs, labels, reviewers, Codex plan mode, and a2ui (HE-77)", () => {
    for (const t of [asstT(), noProj({ task_type: "pens", number: 1 }), noProj({ task_type: "pen", number: 2 })]) {
      const claude = base(t)
      pHas(claude, "run_in_background: true", "then end your turn so they can go on", "starts with none of this conversation", "When a subagent finishes")
      assert.isTrue(claude.indexOf("Don't do the user's requests yourself") < claude.indexOf("If you need a decision"), claude)
      const codex = base(t, { codex: true })
      pHas(codex, "`wait` (collab)", "Don't end your turn while any is still running")
      lacks(codex, "run_in_background", "then end your turn so they can go on", "you're woken")
      assert.isTrue(codex.indexOf("Don't do the user's requests yourself") < codex.indexOf("If you need a decision"), codex)
    }
    lacks(base(noProj({ task_type: "routine", number: 2 })), "run_in_background")
    for (const t of [thread(), scratchT(), groupT]) {
      const text = base(t)
      pHas(text, "You must call `request_user_input` before you end a turn whose last message needs something from the user")
      has(text, "The one exception is an offer of something extra once everything the user asked for is done")
    }

    const task = thread({ worktree_path: "/w/1-fix-it", branch: "ia/web-1-fix-it" })
    const github = { remote: "origin", repo: "o/web-mirror" }
    const cli = base(task, { github })
    has(cli, "Do not merge or switch branches unless asked.", "on GitHub (o/web-mirror)", "`git push -u origin ia/web-1-fix-it`")
    has(cli, "into `main` in o/web-mirror (`gh pr create --repo o/web-mirror --head ia/web-1-fix-it --base main`")
    const withTools = base(task, { github, ghTools: true })
    has(withTools, "in o/web-mirror (the gh tools' pr_create with repo `o/web-mirror`, head `ia/web-1-fix-it` and base `main`)")
    lacks(withTools, "gh pr create")
    has(told(task, { github, ghTools: true }), githubNote(null))
    const plain = base(task)
    has(plain, "Do not push, merge, or switch branches unless asked.", "For CI or reviews on a pull request, give it the `pull_request`")
    lacks(plain, "open a pull request")
    lacks(base(thread(), { github }), "open a pull request")

    const off = "This project's settings turn off pull requests"
    const noPr = base(thread(inWorktree), { project: { ...web, pull_requests: false }, github: onGithub })
    has(noPr, `${off} for its tasks, so don't push`, "Do not push, merge, or switch branches unless asked.")
    lacks(noPr, "open a pull request for this task's work")
    lacks(base(thread(), { project: { ...web, pull_requests: false }, github: onGithub }), off)

    const search = thread({ title: "Search", worktree_path: "/w/1", branch: "ia/web-1-search" })
    const searchPlain = base(search)
    lacks(searchPlain, "label", "publish_document")
    const labelled = base({ ...search, labels: ["plan", "diagram"] }, { docs: planAndDiagram })
    assert.isTrue(labelled.startsWith(searchPlain), labelled)
    has(labelled, "dedicated git worktree at /w/1", "the labels plan, diagram", "you make a plan and a diagram.")
    has(
      labelled,
      "The plan comes first",
      "carry it out in this task",
      "Publish each as a document",
      "If /d/diagram.mmd exists",
      "draws the diagram as inline SVG",
    )
    lacks(labelled, "Rather than changing code", "The board shows")

    const parent = { number: 1, title: "Fix it", worktree_path: "/w/1", branch: "ia/web-1-fix-it", worktree_ready: true }
    const revT = rev({ parent_id: TaskId.make("p") })
    const review = base(revT, { parent })
    assert.isTrue(review.startsWith('You are the code reviewer for task WEB-1 ("Fix it")'), review)
    pHas(review, "worktree at /w/1 on branch `ia/web-1-fix-it`", "\n\nReview only:", "call `submit_review` exactly once")
    const summary = base(rev({ task_type: "summary", parent_id: TaskId.make("p") }), { parent })
    assert.isTrue(summary.startsWith("You summarise the changes made for task WEB-1"), summary)
    pHas(summary, "\n\nRead only:")
    const full = told(revT, { parent, docsTools: true, tmp: "/tmp/t" })
    lacks(full, "Your profile on the board", "publish it as a document")
    has(full, "shared with the task's agent")

    const codexPlan = told(thread(), { codex: true, plan: true, ghTools: true })
    has(codexPlan, "You are in plan mode", "`gh.pr_view`")
    lacks(codexPlan, githubNote(null))
    lacks(told(thread(), { plan: true }), "You are in plan mode")
    lacks(told(thread()), "a2ui_rules")
    pHas(told(thread(), { a2ui: true }), "`<a2ui>` and `</a2ui>` lines", "mcp__huntaway__a2ui_rules")
    has(told(thread(), { a2ui: true, codex: true }), "`huntaway.a2ui_check`")
    lacks(told(revT, { parent, a2ui: true }), "a2ui_rules")
  })

  it("describes learning threads, builders, stacks, and Huntaway config delegation (HE-105, HE-129, HE-134, HE-135, HE-164)", () => {
    const own = base(learning)
    pHas(own, 'learning thread, WEB-12 (id t1). The subject is "Roadbook: the language" of project Web (key WEB, id pr')
    has(
      own,
      "start every sitting by calling `learning_get`, before anything else",
      "`learning-guide`",
      "`learning-quiz`",
      "The board keeps the guide and the record",
    )
    has(own, "`guide/` in your folder", "Don't publish a guide as a Docs document", "A question on the guide comes as the user's message too")
    has(own, "You don't change the project", "create it with `create_task`")
    for (const tool of [...learnTools, GuidePublish, GuideAnswer]) has(own, `- \`${tool.name}\`:`)
    lacks(own, "In review")
    const acp = base(learning, { codex: true, acp: true })
    has(acp, "Your agent isn't given skills on this board")
    lacks(acp, "Work by the two skills")

    const noProjLearn = base(rockets)
    assert.isTrue(noProjLearn.startsWith("You teach the user one subject on the Huntaway board"), noProjLearn)
    pHas(noProjLearn, 'learning thread, S-12 (id t1). The subject is "Rocket engines". It isn\'t a part of any project on the board')
    has(noProjLearn, "Each has a section on a subject that isn't a part of a project", "from a source you read in this thread, named with its link")
    for (const tool of learnTools) has(noProjLearn, `- \`${tool.name}\`:`)
    lacks(noProjLearn, "repository /src/web", "the commit", "You don't change the project", "In review")
    has(base(rockets, { codex: true, acp: true }), "establish each question's answer from a source you read in this thread")

    const withB = base(learning, { builder: "claude-opus-5-5" })
    pHas(withB, `built on another model than yours, claude-opus-5-5, which you have as the subagent \`${LEARNING_BUILDER}\``)
    has(withB, "- The guide:", "- A question:", "- A mark, or a hint:", `answer it yourself, with \`${GuideAnswer.name}\``)
    has(withB, `hands the question to the board with its answer (\`${QuizPrepare.name}\`) and returns only the question's id (\`P3\`)`)
    has(withB, `ask it with \`${QuizAsk.name}\` and that id as \`prepared\`, and nothing else`, "Give the id of a question the builder prepared as `prepared`")
    has(withB, "not what was expected, which it reads itself", "Wait for the builder each time rather than running it in the background")
    assert.isTrue(
      withB.indexOf("Work by the two skills") < withB.indexOf(LEARNING_BUILDER) && withB.indexOf(LEARNING_BUILDER) < withB.indexOf("The learning tools"),
    )
    lacks(withB, "you established from the repository in this turn")
    assert.strictEqual(base(learning, { builder: null }), own)
    lacks(own, LEARNING_BUILDER)
    assert.strictEqual(base(learning, { builder: "claude-opus-5-5", codex: true }), base(learning, { codex: true }))
    assert.strictEqual(base(learning, { builder: "claude-opus-5-5", codex: true, acp: true }), acp)

    const builder = learningBuilder("claude-opus-5-5")
    assert.strictEqual(builder.model, "claude-opus-5-5")
    assert.deepStrictEqual(BUILDER_KEPT_FROM, [QuizAsk.name, QuizHint.name, QuizMark.name, LearningFinish.name, GuideAnswer.name, "request_user_input"])
    assert.isFalse(BUILDER_KEPT_FROM.includes(QuizPrepare.name))
    for (const tool of BUILDER_KEPT_FROM) has(builder.prompt, `\`${tool}\``)
    pHas(
      builder.prompt,
      `publish them with \`${GuidePublish.name}\``,
      `\`${LearningSet.name}\``,
      `hand each question to the board with \`${QuizPrepare.name}\``,
    )
    has(builder.prompt, "nothing of its answer", "never write the answer to a question that isn't marked yet", "You don't change the project")

    const alone = base(rockets, { builder: "claude-opus-5-5" })
    pHas(alone, `which you have as the subagent \`${LEARNING_BUILDER}\``, "have it survey the subject's sources")
    lacks(alone, "survey the code")
    const sourced = learningBuilder("claude-opus-5-5", false).prompt
    pHas(
      sourced,
      "The subject isn't a part of any project on the board, so there is no repository for it",
      "Each has a section on a subject that isn't a part of a project",
    )
    for (const tool of BUILDER_KEPT_FROM) has(sourced, `\`${tool}\``)
    lacks(sourced, "You don't change the project", "the commit", "path:line", "of a project on the Huntaway board")

    const stack = thread({ task_type: "stack", parent_id: TaskId.make("bottom"), number: 9, title: "Stack: Login", use_worktree: false })
    const stackText = base(stack)
    assert.isTrue(stackText.startsWith("You look after one stack of tasks on the Huntaway board"), stackText)
    pHas(stackText, 'thread WEB-9 ("Stack: Login", id t1)', "of project Web (repository /src/web)", "git rebase --onto", "--force-with-lease")
    has(stackText, "never rewrite a branch under a working agent", "don't move it to another status")
    const brief = '\n\nYour stack, as it was when this run started: "Login"'
    assert.isTrue(told(stack, { stackBrief: brief }).endsWith(brief))
    const level = base(thread(), { stackLevel: { title: "Login", level: 2, levels: 3, thread: "WEB-9" } })
    pHas(level, 'This task is level 2 of 3 of a stack ("Login"), whose own thread, WEB-9, manages the stack as a whole.')
    has(level, "Refer any stack management to it", "`send_to_task` (task WEB-9)")
    lacks(base(thread()), "stack as a whole")

    const noCfg = "You can't change Huntaway's global or project settings"
    const regular = [
      thread(),
      scratchT(),
      thread({ work_dir: "documents/t1", labels: ["plan"] }),
      groupT,
      noProj({ task_type: "pens", number: 3 }),
      noProj({ task_type: "pen", number: 4, pen_id: PenId.make("p1") }),
      stack,
      learning,
    ]
    for (const t of regular) pHas(told(t), `${noCfg}, workflows or automations yourself`, "ask the profile's assistant instead", "`include_assistant: true`")
    const asstClaude = told(asstT({ work_dir: "assistants/t1" }))
    pHas(asstClaude, `delegate to your dedicated \`${SETTINGS_AGENT}\` subagent`, "dedicated `settings` MCP server")
    lacks(asstClaude, noCfg)
    const asstCodex = told(asstT(), { codex: true })
    pHas(asstCodex, "You have the dedicated `settings` MCP server for managing Huntaway's global settings")
    lacks(asstCodex, `delegate to your dedicated \`${SETTINGS_AGENT}\` subagent`, noCfg)
    lacks(told(noProj({ task_type: "routine", number: 2, parent_id: TaskId.make("a1") })), noCfg)
    lacks(told(rev()), noCfg)

    const def = settingsAgentDef()
    assert.include(def.description, "`settings` MCP server")
    pHas(def.prompt, "`get_host_settings`", "`update_project`", "`get_agent_tools`", "`list_profiles`", "`get_approval_rules`")
    assert.include(SETTINGS_AGENT_KEPT_FROM, "request_user_input")
  })
})
