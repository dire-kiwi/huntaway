import { assert, describe, it } from "@effect/vitest"
import { ProjectId, threadKindOf } from "@huntaway/contracts"
import type { DocumentFile } from "../../prompts/documentGuide.ts"
import { DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START, PROJECT_PROMPT_DEFAULTS } from "../../prompts/projectDefaults.ts"
import { promptThread } from "../tests/helpers.ts"
import type { PromptThread as Thread } from "../tests/helpers.ts"
import type { PromptProject } from "./context.ts"
import { projectMerge, projectReview, projectStart, reviewerInstructions } from "./project.ts"
import { isSlashCommand, planRest, runPrompt, taskStartPrompt, withLostNote } from "./start.ts"

const thread = (o: Partial<Thread> = {}) => promptThread({ use_worktree: false, number: 1, ...o })
const project = (start_prompt: string | null = null): PromptProject => ({
  id: ProjectId.make("pr"),
  name: "X",
  key: "X",
  repo_path: "/x",
  base_branch: null,
  pull_requests: true,
  start_prompt,
})
const start = (task: Thread, p: PromptProject | null, text: string, workflowStart: string | null = null) =>
  taskStartPrompt(threadKindOf(task), { task, project: p, workflowStart }, text)
const none = () => ""

describe("taskStartPrompt and project defaults", () => {
  it("formats start prompts, slash commands, links, kinds, and project prompt defaults", () => {
    const task = thread()
    const own = project("Write a plan and ask me about it first.")
    assert.strictEqual(start(task, project(), ""), `# X-1: Fix it\n\nIt's broken.\n\n---\n\n${DEFAULT_START}\n`)
    assert.isTrue(start(task, own, "Only the server.").endsWith("---\n\nWrite a plan and ask me about it first.\n\nOnly the server.\n"))
    assert.strictEqual(
      start(task, own, " /code-review the server\n"),
      "/code-review the server\n\n# X-1: Fix it\n\nIt's broken.\n\n---\n\nWrite a plan and ask me about it first.\n",
    )
    assert.isTrue(start(task, own, "/plugin:skill").startsWith("/plugin:skill\n\n# X-1"))
    const pathPrompt = start(task, own, "/home/me/x.log has the error")
    assert.isTrue(pathPrompt.startsWith("# X-1") && pathPrompt.endsWith("\n/home/me/x.log has the error\n"), pathPrompt)
    const links = [{ provider: "asana" as const, id: "12", url: "https://app.asana.com/0/1/12", title: "Fix signup" }]
    assert.isTrue(
      start(thread({ external_links: links }), own, "").startsWith(
        "# X-1: Fix it\n\nIt's broken.\n\nThis task is for:\n- Asana task: Fix signup (https://app.asana.com/0/1/12)\n\n---\n",
      ),
    )
    assert.isTrue(start(task, own, "", "Write a failing test.").endsWith("---\n\nWrite a failing test.\n"))

    assert.isTrue(start(thread({ project_id: null, group_name: "Shop", title: "Plan it" }), null, "").startsWith("# G-1: Plan it\n"))
    assert.isTrue(start(thread({ project_id: null, task_type: "scratch", title: "Ask" }), null, "").startsWith("# S-1: Ask"))
    assert.isTrue(start(thread({ task_type: "scratch", number: 2, title: "Ask" }), project(), "").startsWith("# X-2: Ask"))
    for (const task_type of ["assistant", "routine", "pens", "pen"] as const) {
      const t = thread({ project_id: null, task_type })
      assert.strictEqual(start(t, null, " What's on today?\n"), "What's on today?")
      assert.notInclude(start(t, null, "Hi"), DEFAULT_START)
    }
    const failFirst = project("Write a failing test first.")
    assert.include(start(thread({ labels: ["plan"], work_dir: "documents/t1" }), failFirst, ""), DEFAULT_START)
    assert.include(start(thread({ task_type: "scratch" }), failFirst, ""), DEFAULT_START)
    assert.include(start(thread({ labels: ["plan", "diagram"] }), failFirst, ""), "Write a failing test first.")

    const p = { start_prompt: null, review_prompt: null, merge_prompt: null }
    assert.deepStrictEqual(
      [projectStart(p), projectReview(p), projectMerge(p), projectStart(null)],
      [DEFAULT_START, DEFAULT_REVIEW, DEFAULT_MERGE, DEFAULT_START],
    )
    const trimmed = { ...p, start_prompt: "  Plan first.\n", merge_prompt: "   " }
    assert.deepStrictEqual(
      [projectStart(trimmed), projectMerge(trimmed), PROJECT_PROMPT_DEFAULTS.review_prompt],
      ["Plan first.", DEFAULT_MERGE, DEFAULT_REVIEW],
    )
    assert.strictEqual(reviewerInstructions(null, {}), DEFAULT_REVIEW)
    assert.strictEqual(reviewerInstructions(null, { prompt: "  Look at the SQL only.  " }), "Look at the SQL only.")
    assert.strictEqual(reviewerInstructions({ review_prompt: "Ours." }, { prompt: "   " }), "Ours.")
  })

  it("handles slash commands, `/plan` rewrite, mentions, and lost background work in runPrompt", () => {
    assert.deepStrictEqual(["/code-review", "/plugin:skill args", "/home/me/x.log", "/", "code-review"].map(isSlashCommand), [true, true, false, false, false])
    assert.deepStrictEqual(["/plan", "  /plan the API ", "/planning", "/plan\nsteps", "plan"].map(planRest), ["", "the API", null, "steps", null])

    const plan: ReadonlyArray<DocumentFile> = [["plan", "/data/documents/t1/plan.html"]]
    const rp = (
      task: Thread,
      text: string,
      docs: ReadonlyArray<DocumentFile> = [],
      mentions: (s: string) => string = none,
      lost: ReadonlyArray<{ readonly kind: string; readonly label: string }> = [],
    ) => runPrompt(threadKindOf(task), { task, project: project(), workflowStart: null, docs }, { text, lost, mentions })

    assert.strictEqual(
      rp(thread({ labels: ["plan"], session_id: "s" }), "/plan the X API", plan, () => "\n\n[Mentions]"),
      "Make a plan and publish it with the docs server, as your instructions for this task's plan say, and iterate on it with me before you start on the work.\n\nWhat to plan: the X API",
    )
    assert.strictEqual(rp(thread({ session_id: "s" }), "/plan"), "/plan")

    let scanned = ""
    const text = rp(thread({ description: "See HA." }), "Fix it in HA-2.", [], (s) => {
      scanned = s
      return "\n\n[Mentions, from the board:\n- HA-2: …]"
    })
    assert.isTrue(text.startsWith("# X-1: Fix it\n\nSee HA.\n") && text.endsWith("Fix it in HA-2.\n\n[Mentions, from the board:\n- HA-2: …]"), text)
    assert.strictEqual(scanned, "See HA.\nFix it in HA-2.")
    const later = thread({ session_id: "s" })
    assert.strictEqual(
      rp(later, "Go on.", [], (s) => `\n\n[${s}]`),
      "Go on.\n\n[Go on.]",
    )
    assert.strictEqual(
      rp(thread({ kind: "review", session_id: null }), "Review it.", [], () => "\n\n[x]"),
      "Review it.",
    )

    const lost = [
      { kind: "shell", label: "npm run dev" },
      { kind: "subagent", label: "Look it up" },
    ]
    const note =
      "Note: this background work of yours was stopped (by the user, or as your last run ended), so it isn't running and " +
      "won't report back. Start again what you still need, and don't tell the user it's running:\n- shell: npm run dev\n- subagent: Look it up\n\n"
    assert.strictEqual(withLostNote(lost, true, "Go on."), `${note}Go on.`)
    assert.strictEqual(withLostNote(lost, true, "/review now\n"), `/review now\n\n${note.trimEnd()}`)
    assert.strictEqual(withLostNote(lost, false, "Go on."), "Go on.")
    assert.strictEqual(withLostNote([], true, "Go on."), "Go on.")
    const many = Array.from({ length: 12 }, (_, i) => ({ kind: "shell", label: `job ${i}` }))
    const capped = rp(later, "Go on.", [], none, many)
    assert.isTrue(!capped.includes("job 1\n") && capped.includes("- shell: job 2\n") && capped.includes("- shell: job 11\n"), capped)
  })
})
