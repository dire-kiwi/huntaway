import type { Project, Reviewer, Status, WorkflowCheck, WorkflowEdge, WorkflowGraph, WorkflowNode } from "@huntaway/contracts"

export type PresetSource = Pick<Project, "reviewers" | "summarizers" | "auto_review" | "auto_summary" | "review_rounds">
export interface Preset {
  readonly name: string
  readonly title?: string
  readonly hint?: string
  readonly replacesBoard?: boolean
  readonly graph: (p: PresetSource) => WorkflowGraph
}

const SUMMARY_PROMPT =
  "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help."
const ANY_REVIEWER: Reviewer = { claude_config_id: null, model: null, effort: null }

const col = (id: string, status: Status, x: number, y: number): WorkflowNode => ({ id, kind: "column", status, prompt: "", x, y })
const cond = (id: string, check: WorkflowCheck, x: number, y: number): WorkflowNode => ({ id, kind: "condition", check, x, y })
const prNode = (x: number, y: number): WorkflowNode => ({ id: "pr", kind: "open_pr", title: "", body: "", x, y })
const fixNode = (max_rounds: number, x: number, y: number): WorkflowNode => ({ id: "fix", kind: "send_to_task", message: "", max_rounds, x, y })
const edgesOf = (pairs: ReadonlyArray<readonly [string, string, string]>): WorkflowEdge[] => pairs.map(([from, port, to]) => ({ from, port, to }))
const agentOf = (r: Reviewer) => ({
  ...(r.claude_config_id ? { claude_config_id: r.claude_config_id } : {}),
  ...(r.model ? { model: r.model } : {}),
  ...(r.effort ? { effort: r.effort } : {}),
  skills: r.skills ?? [],
})

function fromReviewSettings(p: PresetSource): WorkflowGraph {
  const reviewers: ReadonlyArray<Reviewer> = p.reviewers.length ? p.reviewers : [ANY_REVIEWER]
  const nodes: WorkflowNode[] = [col("start", "in_review", 20, 120), cond("changed", "changed", 220, 120)]
  const edges: WorkflowEdge[] = [{ from: "start", port: "done", to: "changed" }]
  const reviewerId = (i: number) => (reviewers.length > 1 ? `reviewer${i + 1}` : "reviewer")
  reviewers.forEach((r, i) => {
    const id = reviewerId(i)
    nodes.push({
      id,
      kind: "agent",
      name: reviewers.length > 1 ? `Reviewer ${i + 1}` : "Reviewer",
      prompt: r.prompt ?? "",
      output: "verdict",
      tab: "Review",
      ...agentOf(r),
      x: 420,
      y: 40 + i * 120,
    })
    edges.push({ from: "changed", port: "yes", to: id }, { from: id, port: "issues", to: "fix" })
  })
  nodes.push(fixNode(Math.max(0, p.review_rounds), 640, 30))
  if (p.auto_summary) {
    const summarizers: ReadonlyArray<Reviewer> = p.summarizers.length ? p.summarizers : [ANY_REVIEWER]
    summarizers.forEach((r, i) => {
      const id = summarizers.length > 1 ? `summary${i + 1}` : "summary"
      nodes.push({
        id,
        kind: "agent",
        name: r.name || "Summary",
        prompt: r.prompt || SUMMARY_PROMPT,
        output: "text",
        tab: "Summary",
        ...agentOf(r),
        x: 640,
        y: 190 + i * 110,
        ...(reviewers.length > 1 ? { join: "all" as const } : {}),
      })
      reviewers.forEach((_, k) => edges.push({ from: reviewerId(k), port: "pass", to: id }))
    })
  }
  return { nodes, edges }
}

function boardDefault(p: PresetSource): WorkflowGraph {
  const review = fromReviewSettings(p)
  const nodes: WorkflowNode[] = [
    col("work", "in_progress", 20, 120),
    col("review", "in_review", 240, 120),
    col("merge", "ready_for_merge", 20, 300),
    col("done", "done", 240, 300),
  ]
  const edges = edgesOf([
    ["work", "done", "review"],
    ["merge", "done", "done"],
  ])
  if (p.auto_review) {
    nodes.push(cond("commits", "has_commits", 440, 120), ...review.nodes.filter((n) => n.id !== "start").map((n) => Object.assign({}, n, { x: n.x + 440 })))
    edges.push({ from: "review", port: "done", to: "commits" }, ...review.edges.filter((e) => e.from !== "start"), {
      from: "commits",
      port: "yes",
      to: "changed",
    })
  }
  return { nodes, edges }
}

const PR_EDGES: ReadonlyArray<readonly [string, string, string]> = [
  ["commits", "yes", "pr"],
  ["commits", "no", "review"],
  ["pr", "opened", "review"],
  ["pr", "exists", "review"],
  ["pr", "failed", "attention"],
]

export const PRESETS: ReadonlyArray<Preset> = [
  {
    name: "Board's default",
    title: "The board's default",
    hint: "What the board does with this project's tasks without workflows, as one to change: In progress with the start prompt, then In review, where the Review tab's reviewers review the work, send its issues back for its rounds of fixes, and its summarizers summarise it once it passes, and Ready for merge with the merge prompt. Creating it switches the project to use workflows instead of the board's default.",
    replacesBoard: true,
    graph: boardDefault,
  },
  {
    name: "Work, PR and review",
    title: "Work, pull request and review",
    hint: "A task's way across the board: the agent works in In progress, then the board opens its pull request and moves it to In review, where a reviewer sends the issues it finds back to the agent (which goes round again) or, once it passes, a summary is written.",
    graph: () => ({
      nodes: [
        col("work", "in_progress", 20, 120),
        cond("commits", "has_commits", 220, 120),
        prNode(420, 40),
        col("review", "in_review", 650, 120),
        { id: "reviewer", kind: "agent", name: "Reviewer", prompt: "", output: "verdict", tab: "Review", skills: [], x: 870, y: 120 },
        fixNode(2, 1090, 40),
        { id: "summary", kind: "agent", name: "Summary", prompt: SUMMARY_PROMPT, output: "text", tab: "Summary", skills: [], x: 1090, y: 190 },
        col("attention", "needs_attention", 650, 280),
      ],
      edges: edgesOf([
        ["work", "done", "commits"],
        ...PR_EDGES,
        ["review", "done", "reviewer"],
        ["reviewer", "issues", "fix"],
        ["reviewer", "pass", "summary"],
      ]),
    }),
  },
  {
    name: "Open a PR when done",
    title: "Open a pull request, then review",
    hint: "When the task's agent is done in In progress, open a pull request for its branch (if it has commits of its own) and move the task to In review.",
    graph: () => ({
      nodes: [
        col("start", "in_progress", 20, 120),
        cond("commits", "has_commits", 220, 120),
        prNode(420, 40),
        col("review", "in_review", 650, 20),
        col("attention", "needs_attention", 650, 150),
      ],
      edges: edgesOf([["start", "done", "commits"], ...PR_EDGES]),
    }),
  },
  {
    name: "Summarise, then a skill",
    hint: "When a task moves to In review, summarise its changes, then have another agent process that summary with a skill, in a fresh context.",
    graph: () => ({
      nodes: [
        col("start", "in_review", 20, 120),
        { id: "summary", kind: "agent", name: "Summary", prompt: SUMMARY_PROMPT, output: "text", tab: "Summary", skills: [], x: 220, y: 120 },
        {
          id: "skill",
          kind: "agent",
          name: "Skill",
          prompt: "Process the summary above with your skill.",
          output: "text",
          tab: "Skill",
          skills: [],
          input_only: true,
          x: 440,
          y: 120,
        },
      ],
      edges: edgesOf([
        ["start", "done", "summary"],
        ["summary", "done", "skill"],
      ]),
    }),
  },
  {
    name: "From the Review tab",
    title: "Review and summarise",
    hint: "The reviewers, fix rounds and summarizers of this project's Review tab (or its profile's), as a workflow. Creating it (on) switches the project to use workflows, so the board's reviews don't run as well.",
    replacesBoard: true,
    graph: fromReviewSettings,
  },
  {
    name: "Review and summarise",
    graph: () => ({
      nodes: [
        col("start", "in_review", 20, 120),
        cond("changed", "changed", 220, 120),
        { id: "reviewer", kind: "agent", name: "Reviewer", prompt: "", output: "verdict", tab: "Review", skills: [], x: 420, y: 100 },
        fixNode(2, 640, 30),
        { id: "summary", kind: "agent", name: "Summary", prompt: SUMMARY_PROMPT, output: "text", tab: "Summary", skills: [], x: 640, y: 190 },
      ],
      edges: edgesOf([
        ["start", "done", "changed"],
        ["changed", "yes", "reviewer"],
        ["reviewer", "issues", "fix"],
        ["reviewer", "pass", "summary"],
      ]),
    }),
  },
  { name: "Blank", graph: () => ({ nodes: [{ id: "start", kind: "trigger", on: "manual", x: 20, y: 120 }], edges: [] }) },
]
