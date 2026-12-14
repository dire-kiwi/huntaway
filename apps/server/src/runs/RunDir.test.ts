import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { RunId } from "@huntaway/contracts"
import type { AcpSpec } from "../agents/acp/spec.ts"
import type { LaunchSpec } from "../agents/AgentDriver.ts"
import { formatSupport, headerFormat, RUN_FORMAT, RunDir, sortKeys } from "./RunDir.ts"
import { runsTest } from "./tests/helpers.ts"

const folder = (id: string, files: Readonly<Record<string, string>> = {}) =>
  Effect.gen(function* () {
    const [dir, fs, runId] = [yield* RunDir, yield* FileSystem.FileSystem, RunId.make(id)]
    yield* dir.make(runId)
    for (const [name, text] of Object.entries(files)) yield* fs.writeFileString(`${dir.path(runId)}/${name}`, text)
    return runId
  })

const said = (text: string) => `{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"${text}"}]}}`
const screenshot = () =>
  `{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"image","source":{"type":"base64","data":"${"A".repeat(3 << 20)}"}}]}]}}`
const baseSpec = (over: Partial<LaunchSpec>): LaunchSpec => ({
  program: "claude",
  args: [],
  env: [],
  cwd: "/w",
  configDir: null,
  prompt: "",
  input: true,
  promptId: null,
  systemPrompt: null,
  mcpServers: null,
  mcpRun: null,
  ...over,
})
const readRes = (
  lines: ReadonlyArray<string>,
  ends: ReadonlyArray<number>,
  end: number,
  exit: { code: number | null; signal: number | null } | null = null,
  drained = false,
) => ({
  lines,
  ends,
  end,
  exit,
  drained,
})

describe("RunDir", () => {
  runsTest("writes format 6 with this boot, and follows formats 5 and 6 only", function* () {
    const dir = yield* RunDir
    const id = yield* folder("r1")
    yield* dir.writeHeader(id)
    const header = yield* dir.header(id)
    assert.deepStrictEqual([header, RUN_FORMAT], [{ boot: dir.boot, format: RUN_FORMAT, version: "0.1.0" }, 6])
    assert.deepStrictEqual([header, { format: 5 }, { format: 7 }, { format: 4 }].map(formatSupport), ["supported", "supported", "newer", "older"])
    assert.deepStrictEqual([headerFormat(yield* dir.header(yield* folder("r2"))), headerFormat({ format: "6" }), yield* dir.rebooted(id)], [1, 1, false])
  })

  runsTest("tells a run from before a reboot", function* () {
    const dir = yield* RunDir
    const before = yield* folder("r1", { "run.json": '{"boot":"a boot before this one","format":5}' })
    const unknown = yield* folder("r2", { "run.json": '{"format":5}' })
    assert.deepStrictEqual([yield* dir.rebooted(before), yield* dir.rebooted(unknown)], [dir.boot !== null, false])
  })

  runsTest("appends whole lines to the input until it is closed or the run exits", function* () {
    const dir = yield* RunDir
    const compact = yield* folder("r1")
    assert.isFalse(yield* dir.appendInput(compact, "{}"))
    yield* dir.closeInput(compact)
    assert.isFalse(yield* dir.inputClosed(compact))

    const id = yield* folder("r2")
    yield* dir.createInput(id)
    assert.deepStrictEqual(
      [yield* dir.acceptsInput(id), yield* dir.appendInput(id, '{"a":1}\n\n'), yield* dir.appendInput(id, '{"b":2}'), yield* dir.input(id)],
      [true, true, true, '{"a":1}\n{"b":2}\n'],
    )
    yield* dir.closeInput(id)
    yield* dir.closeInput(id)
    assert.deepStrictEqual([yield* dir.inputClosed(id), yield* dir.appendInput(id, '{"c":3}')], [true, false])

    const exited = yield* folder("r3", { "input.jsonl": "", exit: '{"code":0,"signal":null}' })
    assert.deepStrictEqual([yield* dir.acceptsInput(exited), yield* dir.appendInput(exited, "{}"), yield* dir.input(exited)], [false, false, ""])
  })

  runsTest("reads whole lines while the run goes, and everything once it has exited", function* () {
    const [dir, fs] = [yield* RunDir, yield* FileSystem.FileSystem]
    const partial = said("three").slice(0, 20)
    const out = `${said("one")}\n${said("two")}\r\n${partial}`
    const [whole, total] = [Buffer.byteLength(`${said("one")}\n${said("two")}\r\n`), Buffer.byteLength(out)]
    const id = yield* folder("r1", { "out.jsonl": out })
    assert.deepStrictEqual(yield* dir.readOutput(id, 0), readRes([said("one"), said("two")], [Buffer.byteLength(`${said("one")}\n`), whole], whole))
    assert.deepStrictEqual(yield* dir.readOutput(id, whole), readRes([], [], whole))
    yield* fs.writeFileString(`${dir.path(id)}/exit`, '{"code":null,"signal":9}')
    const sig9 = { code: null, signal: 9 }
    assert.deepStrictEqual(yield* dir.readOutput(id, whole), readRes([partial], [total], total, sig9, true))
    assert.deepStrictEqual(yield* dir.readOutput(id, total + 10), readRes([], [], total + 10, sig9, true))
    assert.deepStrictEqual(yield* dir.readOutput(yield* folder("r2"), 0), readRes([], [], 0))
  })

  runsTest("reads past a line longer than a chunk", function* () {
    const dir = yield* RunDir
    const out = `${said("checking the screenshot")}\n${screenshot()}\n${said("looks right")}\n`
    const id = yield* folder("r1", { "out.jsonl": out })
    const first = yield* dir.readOutput(id, 0)
    assert.strictEqual(first.lines.length, 1)
    const second = yield* dir.readOutput(id, first.end)
    assert.deepStrictEqual([second.lines.length, second.lines[0], second.end], [2, screenshot(), Buffer.byteLength(out)])
    assert.deepStrictEqual((yield* dir.readOutput(id, 0, 16)).lines, [said("checking the screenshot")])
  })

  runsTest("reads the exit leniently, the pids, and the end of err.log", function* () {
    const [dir, fs] = [yield* RunDir, yield* FileSystem.FileSystem]
    const id = yield* folder("r1", {
      exit: '{"code":1,"signal":null,"error":"failed to start x: No such file"}',
      "shim.pid": "123\n",
      pid: "-",
      "err.log": `${"x".repeat(5000)}the end`,
    })
    assert.deepStrictEqual(yield* dir.exit(id), { code: 1, signal: null, error: "failed to start x: No such file" })
    assert.deepStrictEqual(yield* dir.pids(id), { shim: 123, agent: null })
    const tail = yield* dir.errorTail(id)
    assert.isTrue(tail.length === 4000 && tail.endsWith("the end"))
    const odd = yield* folder("r2", { exit: '{"code":"0","signal":1.5}' })
    assert.deepStrictEqual(yield* dir.exit(odd), { code: null, signal: null })
    assert.deepStrictEqual(yield* dir.exit(yield* folder("r3", { exit: "{" })), { code: null, signal: null })
    assert.deepStrictEqual([yield* dir.exit(yield* folder("r4")), yield* dir.errorTail(odd)], [null, ""])
    yield* dir.writeExit(odd, { code: null, signal: null, error: "the run's supervisor (ia-shim) disappeared" })
    assert.strictEqual(yield* fs.readFileString(`${dir.path(odd)}/exit`), '{"code":null,"signal":null,"error":"the run\'s supervisor (ia-shim) disappeared"}')
  })

  runsTest("writes a launch's files, spec.json last", function* () {
    const [dir, fs, id] = [yield* RunDir, yield* FileSystem.FileSystem, RunId.make("r1")]
    yield* dir.prepare(
      id,
      baseSpec({
        args: ["-p", "--mcp-config", dir.mcpConfigPath(id)],
        configDir: "~/.claude-me",
        prompt: "hello",
        promptId: "u1",
        systemPrompt: "be good",
        mcpServers: { gh: { url: "http://x", type: "http" }, docs: { type: "http", url: "http://y" } },
        mcpRun: { cwd: "/w", github_account: null, review: false, in_process: true, desktop: false },
      }),
    )
    const read = (name: string) => fs.readFileString(`${dir.path(id)}/${name}`)
    assert.deepStrictEqual(
      [yield* read("prompt"), yield* read("input.jsonl"), yield* dir.awaited(id), yield* read("system-prompt.md")],
      ["hello", "", "u1", "be good"],
    )
    assert.strictEqual(
      yield* read("mcp.json"),
      `{\n  "mcpServers": {\n    "docs": {\n      "type": "http",\n      "url": "http://y"\n    },\n    "gh": {\n      "type": "http",\n      "url": "http://x"\n    }\n  }\n}`,
    )
    assert.deepStrictEqual(yield* dir.mcpRun(id), { cwd: "/w", github_account: null, review: false, in_process: true, desktop: false })
    assert.deepStrictEqual(yield* dir.spec(id), { args: ["-p", "--mcp-config", dir.mcpConfigPath(id)], config_dir: "~/.claude-me", cwd: "/w" })
    assert.strictEqual(headerFormat(yield* dir.header(id)), RUN_FORMAT)
    yield* dir.setAwaited(id, null)
    assert.strictEqual(yield* dir.awaited(id), null)
    yield* dir.setMarker(id, "reap", true)
    assert.isTrue(yield* dir.marker(id, "reap"))
    yield* dir.setMarker(id, "reap", false)
    assert.deepStrictEqual([yield* dir.marker(id, "reap"), yield* dir.started(id), yield* dir.list], [false, false, ["r1"]])
    yield* dir.remove(id)
    assert.isFalse(yield* dir.exists(id))
  })

  runsTest("writes an ACP agent's acp.json, which marks the run as an ACP agent's and reads back", function* () {
    const [dir, id] = [yield* RunDir, RunId.make("r2")]
    const acp: AcpSpec = {
      cwd: "/w",
      program: "agy",
      args: ["acp"],
      session_id: null,
      model: null,
      effort: null,
      mode: "default",
      system_prompt: "be good",
      input: true,
      requests_on_output: true,
      mcp_servers: [{ type: "http", name: "huntaway", url: "http://x/huntaway", headers: [{ name: "Authorization", value: "Bearer s" }] }],
    }
    yield* dir.prepare(id, baseSpec({ program: "/bin/huntaway", args: ["acp-run", `${dir.path(id)}/acp.json`], prompt: "{}\n", acp }))
    assert.deepStrictEqual([yield* dir.isAcp(id), yield* dir.isCodex(id), yield* dir.acpSpec(id)], [true, false, acp])
    assert.deepStrictEqual((yield* dir.spec(id))?.args, ["acp-run", `${dir.path(id)}/acp.json`])
    const other = yield* folder("r3", { "acp.json": '{"cwd":"/w"}' })
    assert.deepStrictEqual([yield* dir.isAcp(other), yield* dir.acpSpec(other)], [true, null])
    assert.deepStrictEqual([yield* dir.isAcp(yield* folder("r4")), yield* dir.acpSpec(RunId.make("r4"))], [false, null])
  })

  it("sorts keys at every depth", () => {
    const sorted = sortKeys({ b: 1, a: [{ d: 1, c: 2 }] })
    assert.deepStrictEqual(sorted, { a: [{ c: 2, d: 1 }], b: 1 })
    assert.deepStrictEqual(
      [Object.keys(Object(sorted)), Object.keys(Object(Object(sorted).a[0]))],
      [
        ["a", "b"],
        ["c", "d"],
      ],
    )
  })
})
