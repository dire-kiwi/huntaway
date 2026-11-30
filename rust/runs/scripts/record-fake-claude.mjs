// Records what the TypeScript fake-claude (packages/testing/bin/fake-claude) prints for each scenario of
// rust/runs/tests/fixtures/fake-claude/scenarios.jsonl, normalised, as <name>.out beside it: what
// rust/runs/tests/fake_claude.rs holds the Rust fake-claude to. Run it again when the TypeScript fake changes:
//
//   node rust/runs/scripts/record-fake-claude.mjs [program]
//
// A scenario: `args`; `env` (added to an environment without HUNTAWAY_FAKE_CLAUDE_*); `raw` (all of stdin, then its
// end) or `input` (lines); `answer` (answer each `can_use_tool` with allow, or deny with `deny`, and each `mcp_message`
// with a text); `onInit` (lines sent once the init is printed); `then` (a line sent after each result, in turn);
// `stopTasks` (after the first result, `stop_task` each background shell and one that isn't there); `close: false`
// (keep the input open after the last result). The driver of the Rust test does the same.
import { spawn } from "node:child_process"
import { readFileSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const fixtures = join(here, "../tests/fixtures/fake-claude")
const program = process.argv[2] ?? join(here, "../../../packages/testing/bin/fake-claude")

/** The ids, times and clocks that differ from run to run, replaced. */
export const normalise = (out) =>
  out
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/msg_[0-9a-f]{32}/g, "msg_<hex>")
    .replace(/toolu_[0-9a-f]{12}/g, "toolu_<hex>")
    .replace(/"b[0-9a-f]{8}"/g, '"b<hex>"')
    .replace(/ID: b[0-9a-f]{8}/g, "ID: b<hex>")
    .replace(/"resetsAt":\d+/g, '"resetsAt":<t>')
    .replace(/resets \d+:\d\d[ap]m/g, "resets <clock>")

const run = (s) =>
  new Promise((done) => {
    const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("HUNTAWAY_FAKE_CLAUDE_")))
    const child = spawn(program, s.args ?? [], { env: { ...env, ...(s.env ?? {}) }, stdio: ["pipe", "pipe", "ignore"], cwd: "/" })
    let out = ""
    let buf = ""
    const after = [...(s.then ?? [])]
    const shells = []
    const send = (l) => child.stdin.write(`${l}\n`)
    for (const l of s.input ?? []) send(l)
    if (s.raw !== undefined) {
      child.stdin.write(s.raw)
      child.stdin.end()
    }
    child.stdout.on("data", (d) => {
      buf += d
      for (let i = buf.indexOf("\n"); i >= 0; i = buf.indexOf("\n")) {
        const line = buf.slice(0, i)
        buf = buf.slice(i + 1)
        out += `${line}\n`
        let m
        try {
          m = JSON.parse(line)
        } catch {
          continue
        }
        if (m.type === "system" && m.subtype === "init" && s.onInit) for (const l of s.onInit) send(l)
        if (m.type === "control_request" && s.answer) {
          const r = m.request
          const response =
            r.subtype === "can_use_tool"
              ? s.deny
                ? { behavior: "deny", message: "no" }
                : { behavior: "allow", updatedInput: r.input }
              : { mcp_response: { jsonrpc: "2.0", id: r.message.id, result: { content: [{ type: "text", text: "board says  ok" }] } } }
          send(JSON.stringify({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response } }))
        }
        if (m.type === "system" && m.subtype === "task_started" && m.task_type === "local_bash") shells.push(m.task_id)
        if (m.type !== "result") continue
        if (s.stopTasks) {
          for (const id of shells) send(JSON.stringify({ type: "control_request", request_id: "st-1", request: { subtype: "stop_task", task_id: id } }))
          send(JSON.stringify({ type: "control_request", request_id: "st-2", request: { subtype: "stop_task", task_id: "nope" } }))
          child.stdin.end()
          continue
        }
        const next = after.shift()
        if (next !== undefined) send(next)
        else if (s.close !== false) child.stdin.end()
      }
    })
    child.on("exit", (code, signal) => done(`${normalise(out)}exit ${code} ${signal}\n`))
  })

for (const line of readFileSync(join(fixtures, "scenarios.jsonl"), "utf8").split("\n").filter(Boolean)) {
  const s = JSON.parse(line)
  writeFileSync(join(fixtures, `${s.name}.out`), await run(s))
  console.log(`recorded ${s.name}`)
}
