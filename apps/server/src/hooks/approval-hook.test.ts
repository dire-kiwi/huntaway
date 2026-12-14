import { afterAll, assert, describe, it } from "vite-plus/test"
import { spawnSync } from "node:child_process"
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { HOOK_FAILED } from "@huntaway/shared"

const BIN = fileURLToPath(new URL("../../bin/huntaway", import.meta.url))
const ENTRY = fileURLToPath(new URL("approval-hook.ts", import.meta.url))
const STRICT = '[{"tool": "mcp__google__*send*", "decision": "ask"}, {"tool": "mcp__google__*delete*", "decision": "never"}]'
const dirs: Array<string> = []
const tempDir = () => {
  const d = mkdtempSync(join(tmpdir(), "huntaway-hook-test-"))
  dirs.push(d)
  return d
}
afterAll(() => {
  for (const d of dirs) rmSync(d, { recursive: true, force: true })
})

const hook = (rules: string, input: string, env: NodeJS.ProcessEnv = process.env) => spawnSync(BIN, ["approval-hook", rules], { input, encoding: "utf8", env })
const call = (tool: string) => JSON.stringify({ hook_event_name: "PreToolUse", tool_name: tool, tool_input: {} })
const decision = (out: { readonly stdout: string }): string | null => {
  try {
    return JSON.parse(out.stdout).hookSpecificOutput.permissionDecision ?? null
  } catch {
    return null
  }
}
const writePreload = (dir: string, name: string, hookBody: string) => {
  const file = join(dir, name)
  writeFileSync(
    file,
    `import { registerHooks } from "node:module";\nregisterHooks({ load(url, ctx, next) { const r = next(url, ctx); ${hookBody} return r; } });\n`,
  )
  return pathToFileURL(file).href
}

describe("approval-hook", () => {
  it("decides by rules, fails closed on bad inputs/missing module, and works without import.meta.main", () => {
    const getCall = call("mcp__google__get_mail")
    const ruleCases: ReadonlyArray<readonly [string, string | null]> = [
      ["mcp__google__send_mail", "ask"],
      ["mcp__google__delete_mail", "deny"],
      ["mcp__google__get_mail", null],
    ]
    for (const [tool, want] of ruleCases) {
      const out = hook(STRICT, call(tool))
      assert.deepStrictEqual([out.status, decision(out)], [0, want], `${tool}: ${out.stderr}`)
    }
    const badInputs: ReadonlyArray<readonly [string, string]> = [
      [STRICT, "not json"],
      [STRICT, "{}"],
      ["not rules", getCall],
      [STRICT, ""],
    ]
    for (const [rules, input] of badInputs) {
      const out = hook(rules, input)
      assert.deepStrictEqual([out.status, out.stderr.trim()], [2, HOOK_FAILED], `${rules} ${input}`)
    }
    for (const args of [["approval-hook"], ["approval-hook", '[{"tool": "x"}]'], ["approval-hook", '{"rules": []}']]) {
      assert.strictEqual(spawnSync(BIN, args, { input: getCall, encoding: "utf8" }).status, 2, args.join(" "))
    }
    const allow = hook('[{"tool": "mcp__google__get*", "decision": "allow"}]', "not json")
    assert.deepStrictEqual([allow.status, decision(allow)], [0, null])

    const dir = tempDir()
    const noMain = writePreload(
      dir,
      "no_main.mjs",
      'if (url.startsWith("file:") && r.source != null) r.source = String(r.source).replaceAll("import.meta.main", "undefined");',
    )
    const node = join(dir, "node")
    writeFileSync(node, `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} --import ${JSON.stringify(noMain)} "$@"\n`)
    chmodSync(node, 0o755)
    const probe = join(dir, "probe.mjs")
    writeFileSync(probe, "if (import.meta.main) process.exit(3);\n")
    assert.deepStrictEqual([spawnSync(node, [probe]).status, spawnSync(process.execPath, [probe]).status], [0, 3])
    const env = { ...process.env, HUNTAWAY_NODE: node }
    for (const [rules, input] of badInputs.slice(0, 3)) {
      const out = hook(rules, input, env)
      assert.strictEqual(out.status, 2, `${rules} ${input}: ${out.stderr}`)
      assert.include(out.stderr, "couldn't be checked")
    }
    const del = hook(STRICT, call("mcp__google__delete_mail"), env)
    assert.deepStrictEqual([del.status, decision(del)], [0, "deny"], del.stderr)

    const broken = writePreload(dir, "broken_hook.mjs", 'if (url.endsWith("/hooks/approval.ts")) r.source = \'throw new Error("approval.ts is broken");\';')
    const out = spawnSync(process.execPath, ["--disable-warning=ExperimentalWarning", "--import", broken, ENTRY, STRICT], { input: getCall, encoding: "utf8" })
    assert.deepStrictEqual([out.status, out.stderr.trim().replace("(their hook failed to start)", "(their hook failed)")], [2, HOOK_FAILED], out.stderr)
    assert.notMatch(readFileSync(ENTRY, "utf8"), /^import /m)
  })
})
