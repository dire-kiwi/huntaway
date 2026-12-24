import { assert, describe, it } from "vite-plus/test"
import { spawnSync } from "node:child_process"
import { performance } from "node:perf_hooks"
import { fileURLToPath } from "node:url"
import { launcherUrl } from "./helpers.ts"

const BIN = fileURLToPath(launcherUrl)
const RULES = '[{"tool": "mcp__google__*send*", "decision": "ask"}, {"tool": "mcp__google__*delete*", "decision": "never"}]'
const CALL = '{"hook_event_name": "PreToolUse", "tool_name": "mcp__google__delete_mail", "tool_input": {}}'

const timed = (): number => {
  const start = performance.now()
  const out = spawnSync(BIN, ["approval-hook", RULES], { input: CALL, encoding: "utf8" })
  const took = performance.now() - start
  assert.strictEqual(out.status, 0, out.stderr)
  assert.include(out.stdout, '"permissionDecision":"deny"')
  return took
}

const LIMIT_MS = process.env["CI"] === undefined ? 60 : 250

describe("hook commands", () => {
  it(`approval-hook answers in under ${LIMIT_MS} ms`, () => {
    const first = timed()
    const runs = Array.from({ length: 7 }, timed).toSorted((a, b) => a - b)
    assert.isBelow(runs[3] ?? Infinity, LIMIT_MS, `first ${first.toFixed(0)} ms, then ${runs.map((t) => t.toFixed(0)).join(", ")} ms`)
  })
})
