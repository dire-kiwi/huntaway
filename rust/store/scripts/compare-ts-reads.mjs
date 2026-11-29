// Part of check-ts-reads-rust.sh: compares what the TypeScript server's RPC returned for the rows huntaway-store wrote
// (examples/make-board.rs) with the rows themselves. `node compare-ts-reads.mjs <folder>`, the folder holding
// <t1,p1,j1>.<written,read>.json (sqlite3 -json of the rows as made, and as they were when the server answered) and
// t1.json, profiles.json, j1.json, pens.json, settings.json.
import { readFileSync } from "node:fs"
import { isDeepStrictEqual } from "node:util"

const dir = process.argv[2]
const read = (name) => JSON.parse(readFileSync(`${dir}/${name}`, "utf8"))
const problems = []
const same = (what, got, want) => {
  if (!isDeepStrictEqual(got, want)) problems.push(`${what}: the server has ${JSON.stringify(got)}, the row ${JSON.stringify(want)}`)
}

// A row's columns as the wire has them: JSON columns parsed, 0/1 columns as booleans, the rest as they are.
const compareRow = (what, wire, row, { json, bits, skip = [] }) => {
  for (const [column, value] of Object.entries(row)) {
    if (skip.includes(column)) continue
    if (!(column in wire)) continue
    let want = value
    if (json.includes(column)) want = value === null ? null : JSON.parse(value)
    if (bits.includes(column)) want = value === null ? null : value !== 0
    same(`${what}.${column}`, wire[column], want)
  }
}

// What the server's start changed in the rows (its sweeps), which is not a matter of reading them: shown, not failed.
for (const id of ["t1", "p1", "j1"]) {
  const [written] = read(`${id}.written.json`)
  const [now] = read(`${id}.read.json`)
  for (const [column, value] of Object.entries(written)) {
    if (!isDeepStrictEqual(value, now[column]))
      console.log(`(the server's start changed ${id}.${column}: ${JSON.stringify(value)} to ${JSON.stringify(now[column])})`)
  }
}

const [t1Row] = read("t1.read.json")
const t1 = read("t1.json")
const TASK_JSON = [
  "labels",
  "pr_checks",
  "external_links",
  "todos",
  "tracked",
  "context",
  "start_from",
  "carries",
  "depends_on",
  "agent_wait",
  "background_work",
  "servers",
  "auto_allow",
  "review",
  "summaries",
  "rewind",
  "model_fallback",
]
compareRow("task", t1, t1Row, {
  json: TASK_JSON,
  bits: ["title_pinned", "starred", "use_worktree", "stack_pinned", "merging", "remerge", "waiting", "running", "steerable", "review_unread"],
})
const [t1Written] = read("t1.written.json")
for (const column of TASK_JSON) {
  if (t1Written[column] === null) console.log(`(the sample task has no ${column}: the check doesn't cover it)`)
}
same("task.key", t1.key, "RST-7")
same("task.queued_message", t1.queued_message, "first\n\nsecond")
same("task.steering", t1.steering, [{ id: "u1", text: "steer", from_agent: true, run_id: "r1", written: false, routine_runs: ["a1"], routine: true }])
same("task.pen_id", t1.pen_id, "n1")

const [p1Row] = read("p1.read.json")
const p1 = read("profiles.json").find((p) => p.id === "p1")
if (p1 === undefined) problems.push("profiles.list has no p1")
else
  compareRow("profile", p1, p1Row, {
    json: ["claude_config_ids", "agent_access", "reviewers", "summarizers"],
    bits: ["asana_enabled", "limit_wait", "limit_switch", "merge_approval", "require_pr_approval", "telemetry", "telemetry_titles"],
    skip: ["summarizers"],
  })
same("profile.summarizers", p1?.summarizers, [])

const [j1Row] = read("j1.read.json")
compareRow("project", read("j1.json"), j1Row, {
  json: ["former_keys", "status_scripts", "claude_config_ids", "reviewers", "summarizers"],
  bits: [
    "use_worktrees",
    "is_git",
    "has_commits",
    "auto_review",
    "done_when_merged",
    "use_workflows",
    "pull_requests",
    "auto_summary",
    "merge_approval",
    "require_pr_approval",
  ],
  // Refreshed from the folder when the project is read.
  skip: ["is_git", "has_commits", "reviewers", "summarizers"],
})

const pens = read("pens.json")
same(
  "pens",
  pens.map((p) => [p.id, p.name, p.color, p.active, p.task_count]),
  [["n1", "Launch", "teal", true, 1]],
)

const settings = read("settings.json")
same("settings.default_model", settings.default_model, "sonnet")
same("settings.default_effort", settings.default_effort, "high")
same("settings.terminal_tools", settings.terminal_tools, [{ id: "lg", name: "lazygit", command: "lazygit" }])
same("settings.experiments", settings.experiments, ["learning"])
same("settings.settings_sync", settings.settings_sync, true)
same("settings.role", settings.role, "projects")

if (problems.length > 0) {
  console.error(problems.join("\n"))
  process.exit(1)
}
console.log("tasks.get, profiles.list, projects.get, pens.list and host.settings match the rows")
