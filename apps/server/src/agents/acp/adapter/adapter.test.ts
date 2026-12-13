import { assert, describe, it } from "@effect/vitest"
import { FAKE_ACP } from "@huntaway/testing"
import { Effect } from "effect"
import { spawn } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createInterface } from "node:readline"
import { decodeLine } from "../../codex/lines.ts"
import {
  at,
  byMethod,
  eq,
  firstParam,
  is,
  isRequest,
  type Line,
  lines,
  liveTest,
  parse,
  replyOf,
  text,
  turnStatuses,
  userMsg,
} from "../../codex/tests/adapterTest.ts"
import type { AcpSpec } from "../spec.ts"

const ENTRY = new URL("../../../acp-run.ts", import.meta.url).pathname
type OnLine = (v: Line, write: (line: unknown) => void, end: () => void) => void
const BASE_SPEC: Omit<AcpSpec, "cwd"> = {
  program: FAKE_ACP,
  args: [],
  session_id: null,
  model: null,
  effort: null,
  mode: "default",
  system_prompt: "",
  input: false,
  requests_on_output: false,
  mcp_servers: [],
}
type Drive = {
  readonly fields?: Partial<AcpSpec>
  readonly env?: Readonly<Record<string, string>>
  readonly args?: ReadonlyArray<string>
  readonly stdin: string
  readonly onLine?: OnLine
}
type Ran = { readonly out: ReadonlyArray<Line>; readonly sent: ReadonlyArray<Line>; readonly start: Line; readonly code: number | null; readonly err: string }

const drive = (d: Drive) =>
  Effect.acquireUseRelease(
    Effect.sync(() => mkdtempSync(join(tmpdir(), "acp-run-"))),
    (dir) =>
      Effect.callback<Ran>((resume) => {
        const spec: AcpSpec = { cwd: dir, ...BASE_SPEC, ...d.fields }
        writeFileSync(join(dir, "acp.json"), text(spec))
        const log = join(dir, "sent.jsonl")
        writeFileSync(log, "")
        const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", ENTRY, ...(d.args ?? []), join(dir, "acp.json")], {
          env: { ...process.env, FAKE_ACP_LOG: log, ...d.env },
          stdio: ["pipe", "pipe", "pipe"],
        })
        const out: Array<Line> = []
        let err = ""
        child.stderr.on("data", (c: Buffer) => (err += c.toString()))
        const write = (line: unknown) => child.stdin.write(`${text(line)}\n`)
        child.stdin.write(d.stdin)
        if (!spec.input) child.stdin.end()
        createInterface({ input: child.stdout }).on("line", (line) => {
          const v = parse(line)
          out.push(v)
          d.onLine?.(v, write, () => child.stdin.end())
        })
        child.on("close", (code) => {
          const all = lines(readFileSync(log, "utf8"))
          resume(Effect.succeed({ out, sent: all.filter((m) => at(m, "start") === undefined), start: at(all[0], "start"), code, err }))
        })
        return Effect.sync(() => child.kill("SIGKILL"))
      }),
    (dir) => Effect.sync(() => rmSync(dir, { recursive: true, force: true })),
  )

const prompts = (sent: ReadonlyArray<Line>) => byMethod(sent, "session/prompt").map((m) => at(m, "params", "prompt", 0, "text"))
const cfgOpts = (sent: ReadonlyArray<Line>) => byMethod(sent, "session/set_config_option").map((m) => [at(m, "params", "configId"), at(m, "params", "value")])
const allDecode = (out: ReadonlyArray<Line>) => {
  for (const v of out) assert.isTrue(decodeLine(text(v))._tag === "Success", text(v))
}
const ok = (r: { readonly code: number | null; readonly err: string; readonly out: ReadonlyArray<Line> }) => {
  is(r.code, 0, r.err)
  allDecode(r.out)
}
const withBoard = (prompt: string, onLine: OnLine, fields: Partial<AcpSpec> = {}, env: Readonly<Record<string, string>> = {}) =>
  drive({ fields: { input: true, requests_on_output: true, ...fields }, env, stdin: `${text(userMsg("u1", prompt))}\n`, onLine })
const interrupt = { type: "control_request", request_id: "stop-1", request: { subtype: "interrupt" } }
const runPerm = (decision: string) =>
  withBoard("fake-ask-permission fake-edit", (v, write, end) => {
    if (isRequest(v)) write({ type: "codex_response", id: at(v, "id"), result: { decision } })
    if (at(v, "method") === "turn/completed") end()
  })

describe("acp-run", () => {
  liveTest(
    "basic turn, permissions (board/non-board), and questions",
    Effect.gen(function* () {
      const r = yield* drive({
        fields: { model: "fake-pro", effort: "high", mode: "bypassPermissions", system_prompt: "Be brief." },
        stdin: "Hello fake-plan fake-usage",
      })
      ok(r)
      const session = at(r.out[0], "params", "thread", "id")
      assert.match(String(session), /^sess-/)
      eq(firstParam(r.out, "huntaway/model"), { threadId: session, model: "fake-pro" })
      eq([replyOf(r.out), turnStatuses(r.out), byMethod(r.out, "turn/plan/updated").length], ["Done.", ["completed"], 1])
      is(at(byMethod(r.out, "thread/tokenUsage/updated").at(-1), "params", "tokenUsage", "total", "totalTokens"), 1200)
      eq(firstParam(r.sent, "initialize", "clientCapabilities"), { fs: { readTextFile: false, writeTextFile: false }, terminal: false })
      eq(cfgOpts(r.sent), [
        ["model", "fake-pro"],
        ["thinking", "high"],
      ])
      eq(
        [firstParam(r.sent, "session/set_mode", "modeId"), prompts(r.sent), at(r.start, "browser")],
        ["yolo", ["Be brief.\n\nHello fake-plan fake-usage"], "true"],
      )
      assert.include(r.err, "Antigravity ACP server (fake) starting")

      const allowed = yield* runPerm("accept")
      ok(allowed)
      const reqs = allowed.out.filter(isRequest)
      eq(
        reqs.map((x) => [at(x, "id"), at(x, "method")]),
        [
          [1, "item/commandExecution/requestApproval"],
          [2, "item/fileChange/requestApproval"],
        ],
      )
      eq(
        [at(reqs[0], "params", "command"), at(reqs[0], "item", "type"), at(reqs[1], "item", "changes", 0, "diff")],
        ["ls", "commandExecution", "@@ -1,1 +1,1 @@\n-old\n+new\n"],
      )
      is(replyOf(allowed.out), "Done.\npermission execute: allow-once\npermission edit: allow-once")
      const done = byMethod(allowed.out, "item/completed").find((v) => at(v, "params", "item", "type") === "commandExecution")
      eq([at(done, "params", "item", "status"), at(done, "params", "item", "aggregatedOutput")], ["completed", "fake\n"])

      const refused = yield* runPerm("decline")
      const declined = byMethod(refused.out, "item/completed").flatMap((v) =>
        at(v, "params", "item", "status") === "declined" ? [at(v, "params", "item", "type")] : [],
      )
      eq([replyOf(refused.out), declined], ["Done.\npermission execute: reject-once\npermission edit: reject-once", ["commandExecution", "fileChange"]])

      const noBoard = yield* drive({ stdin: "fake-ask-permission" })
      eq([noBoard.out.filter(isRequest).length, replyOf(noBoard.out)], [0, "Done.\npermission execute: reject-once"])
      is(replyOf((yield* drive({ fields: { mode: "bypassPermissions" }, stdin: "fake-ask-permission" })).out), "Done.\npermission execute: allow-once")

      const q = yield* withBoard("fake-question", (v, write, end) => {
        if (at(v, "method") === "item/tool/requestUserInput") {
          eq(at(v, "params", "questions", 0, "options"), [{ label: "A" }, { label: "B" }])
          write({ type: "codex_response", id: at(v, "id"), result: { answers: { answer: { answers: ["B"] } } } })
        }
        if (at(v, "method") === "turn/completed") end()
      })
      eq([q.code, replyOf(q.out)], [0, "Done.\nquestion: b"])
    }),
    60_000,
  )

  liveTest(
    "interrupts, held messages, and session continuation (resume/load/new)",
    Effect.gen(function* () {
      const intr = yield* withBoard("fake-ask-permission fake-until-interrupted", (v, write, end) => {
        if (at(v, "method") === "item/commandExecution/requestApproval") write(interrupt)
        if (at(v, "method") === "turn/completed") end()
      })
      ok(intr)
      const cancelled = at(
        byMethod(intr.sent, undefined).find((m) => at(m, "id") === 1000),
        "result",
      )
      const resolved = byMethod(intr.out, "serverRequest/resolved").map((v) => at(v, "params", "requestId"))
      eq(
        [byMethod(intr.sent, "session/cancel").length, turnStatuses(intr.out), resolved, cancelled],
        [1, ["interrupted"], [1], { outcome: { outcome: "cancelled" } }],
      )

      let ended = 0
      const held = yield* withBoard("fake-ask-permission", (v, write, end) => {
        if (isRequest(v)) {
          write(userMsg("u2", [{ type: "text", text: "Second" }]))
          write({ type: "codex_response", id: at(v, "id"), result: { decision: "accept" } })
        }
        if (at(v, "method") !== "turn/completed") return
        if (++ended === 2) write(userMsg("u3", "Third"))
        if (ended === 3) end()
      })
      ok(held)
      eq(prompts(held.sent), ["fake-ask-permission", "Second", "Third"])
      const echoes = held.out.flatMap((v, i) => (at(v, "isReplay") === true ? [[at(v, "uuid"), i]] : []))
      const starts = held.out.flatMap((v, i) => (at(v, "method") === "turn/started" ? [i] : []))
      eq(
        [echoes.map(([id]) => id), echoes.map(([, i]) => i)],
        [
          ["u2", "u3"],
          [Number(starts[1]) + 1, Number(starts[2]) + 1],
        ],
      )

      const fields = { session_id: "sess-old", system_prompt: "Be brief." }
      const resumed = yield* drive({ fields, stdin: "Again" })
      eq(
        [resumed.code, firstParam(resumed.sent, "session/resume", "sessionId"), at(resumed.out[0], "params", "thread", "id"), prompts(resumed.sent)],
        [0, "sess-old", "sess-old", ["Again"]],
      )
      const loaded = yield* drive({ fields, env: { FAKE_ACP_NO_RESUME: "1" }, stdin: "Again" })
      eq([byMethod(loaded.sent, "session/load").length, byMethod(loaded.out, "item/completed").map((v) => at(v, "params", "item", "text"))], [1, ["Done."]])
      const fresh = yield* drive({ fields, env: { FAKE_ACP_NO_RESUME: "1", FAKE_ACP_NO_LOAD: "1" }, stdin: "Again" })
      eq([byMethod(fresh.sent, "session/new").length, prompts(fresh.sent)], [1, ["Be brief.\n\nAgain"]])
      assert.match(String(firstParam(fresh.out, "warning", "message")), /can't continue an earlier session/)
      assert.notStrictEqual(at(fresh.out[0], "params", "thread", "id"), "sess-old")
    }),
    60_000,
  )

  liveTest(
    "a continued session left in yolo is taken out of it, or the run fails before a turn",
    Effect.gen(function* () {
      const yolo = { FAKE_ACP_RESUME_MODE: "yolo" }
      for (const mode of ["plan", "acceptEdits", "default", "dontAsk"]) {
        const left = yield* drive({ fields: { session_id: "sess-old", mode }, env: yolo, stdin: "Again" })
        eq([left.code, firstParam(left.sent, "session/set_mode", "modeId")], [0, mode === "acceptEdits" ? "auto_edit" : "default"], mode)
      }
      const stuck = yield* drive({ fields: { session_id: "sess-old", mode: "plan" }, env: { ...yolo, FAKE_ACP_SET_MODE_ERROR: "1" }, stdin: "Again" })
      eq([stuck.code, prompts(stuck.sent)], [1, []])
      assert.include(stuck.err, "the agent's session is in its yolo mode and can't be taken out of it for the board's plan")

      const unsaid = yield* drive({ fields: { session_id: "sess-old" }, env: { ...yolo, FAKE_ACP_NO_MODES: "1" }, stdin: "Again" })
      eq([unsaid.code, firstParam(unsaid.sent, "session/set_mode", "modeId")], [0, "default"])
      const refused = yield* drive({
        fields: { session_id: "sess-old" },
        env: { ...yolo, FAKE_ACP_NO_MODES: "1", FAKE_ACP_SET_MODE_ERROR: "1" },
        stdin: "Again",
      })
      eq([refused.code, prompts(refused.sent)], [1, []])
      assert.include(refused.err, "couldn't set the continued session's mode to default for the board's default")

      const bypass = yield* drive({ fields: { mode: "bypassPermissions" }, env: { FAKE_ACP_SET_MODE_ERROR: "1" }, stdin: "Hello" })
      is(bypass.code, 0, bypass.err)
      assert.match(String(firstParam(bypass.out, "warning", "message")), /Couldn't set the agent's mode to yolo/)
    }),
    60_000,
  )

  liveTest(
    "model selection, signed-out sign-in error, --list-models, crashes, and cancel error",
    Effect.gen(function* () {
      const env = { FAKE_ACP_MODELS: "gemini-3,claude-opus-4-6" }
      const listed = yield* drive({ fields: { model: "claude-opus-4-6" }, env, stdin: "Hello" })
      eq(
        [listed.code, firstParam(listed.sent, "session/set_config_option", "value"), firstParam(listed.out, "huntaway/model", "model")],
        [0, "claude-opus-4-6", "claude-opus-4-6"],
      )
      const stale = yield* drive({ fields: { model: "sonnet" }, env, stdin: "Hello" })
      eq(
        [stale.code, byMethod(stale.sent, "session/set_config_option"), byMethod(stale.out, "warning"), firstParam(stale.out, "huntaway/model", "model")],
        [0, [], [], "gemini-3"],
      )

      const signedOut = yield* drive({ env: { FAKE_ACP_SIGNED_OUT: "1" }, stdin: "Hello" })
      eq([signedOut.code, byMethod(signedOut.sent, "authenticate").length], [1, 0])
      assert.include(signedOut.err, `huntaway acp-run: the ACP agent needs a sign-in: run \`${FAKE_ACP}\` once in a terminal and sign in`)

      const list = yield* drive({ args: ["--list-models"], env: { FAKE_ACP_MODELS: "g-1,g-2" }, stdin: "" })
      is(list.code, 0, list.err)
      const listModels = [
        { id: "g-1", name: "G-1", description: "The g-1 model." },
        { id: "g-2", name: "G-2", description: "The g-2 model." },
      ]
      eq(
        [list.out, firstParam(list.sent, "session/new", "mcpServers")],
        [[{ models: listModels, current: "g-1", efforts: ["low", "high"], default_effort: "low" }], []],
      )
      const listOut = yield* drive({ args: ["--list-models"], env: { FAKE_ACP_SIGNED_OUT: "1" }, stdin: "" })
      is(listOut.code, 3)
      assert.include(listOut.err, "needs a sign-in")

      const early = yield* drive({ fields: { program: "sh", args: ["-c", "read line; echo 'it broke' >&2; exit 4"] }, stdin: "Hello" })
      is(early.code, 1)
      assert.include(early.err, "the agent exited (exit status: 4) before answering initialize:\nit broke")

      const crash = yield* withBoard("fake-crash", () => undefined)
      is(crash.code, 1)
      allDecode(crash.out)
      eq([byMethod(crash.out, "serverRequest/resolved").map((v) => at(v, "params", "requestId")), turnStatuses(crash.out)], [[1], ["failed"]])
      assert.match(String(firstParam(crash.out, "turn/completed", "turn", "error", "message")), /the agent exited \(exit status: 5\) before the turn ended/)
      assert.include(crash.err, "the agent exited (exit status: 5) before the turn ended")

      const cancelErr = yield* withBoard(
        "fake-until-interrupted",
        (v, write, end) => {
          if (at(v, "method") === "turn/started") write(interrupt)
          if (at(v, "method") === "turn/completed") end()
        },
        {},
        { FAKE_ACP_CANCEL_ERROR: "1" },
      )
      eq([cancelErr.code, turnStatuses(cancelErr.out)], [0, ["interrupted"]])
    }),
    60_000,
  )

  liveTest(
    "cancel kill timeout, stdin close, secret redaction, and cheap_model",
    Effect.gen(function* () {
      const r = yield* withBoard(
        "fake-child fake-until-interrupted",
        (v, write) => {
          if (at(v, "method") !== "turn/started") return
          write(userMsg("u2", "Held"))
          write(interrupt)
        },
        {},
        { FAKE_ACP_IGNORE_CANCEL: "1" },
      )
      ok(r)
      eq(turnStatuses(r.out), ["interrupted"])
      eq(
        byMethod(r.out, "warning").map((v) => String(at(v, "params", "message"))),
        [
          "The agent didn't stop within 10 seconds of being cancelled, so it was stopped.",
          "A message sent during the turn wasn't given to the agent, as it was stopped: send it again.",
        ],
      )
      const child = Number(
        at(
          r.sent.find((m) => at(m, "child") !== undefined),
          "child",
        ),
      )
      assert.isAbove(child, 0)
      const stat = `/proc/${child}/stat`
      assert.isTrue(!existsSync(stat) || /\) Z /u.test(readFileSync(stat, "utf8")), `pid ${child} is still running`)

      const ended = yield* drive({ stdin: "Hello" })
      is(ended.code, 0, ended.err)
      assert.isTrue(ended.sent.some((m) => at(m, "closed") === true))

      const secret = "s3cr3t-run-token-0123456789"
      const mcp = [{ type: "http", name: "huntaway", url: "http://127.0.0.1:1/mcp", headers: [{ name: "Authorization", value: `Bearer ${secret}` }] }] as const
      const sec = yield* drive({
        fields: { session_id: "sess-old", mcp_servers: [...mcp] },
        env: { FAKE_ACP_RESUME_ERROR: "1", FAKE_ACP_HTTP_MCP: "1" },
        stdin: "Hello",
      })
      is(sec.code, 0, sec.err)
      const said = String(firstParam(sec.out, "warning", "message"))
      assert.include(said, "couldn't continue the session")
      assert.include(said, "[redacted]")
      assert.notInclude(text(sec.out), secret)
      assert.notInclude(sec.err, secret)
      assert.include(text(sec.sent), secret)

      const cheap = yield* drive({
        fields: { cheap_model: true, system_prompt: "Write a title." },
        env: { FAKE_ACP_MODELS: "fake-pro,fake-flash", FAKE_ACP_TEXT: "Fix auto titles" },
        stdin: "fake-usage\n<task>\nFix it\n</task>",
      })
      ok(cheap)
      eq(
        [firstParam(cheap.out, "huntaway/model", "model"), cfgOpts(cheap.sent), replyOf(cheap.out)],
        ["fake-flash", [["model", "fake-flash"]], "Fix auto titles"],
      )
    }),
    60_000,
  )

  it.live(
    "Antigravity invoke_subagent maps to a subagent and tails its transcript.jsonl into child-thread items (HE-170)",
    () =>
      Effect.acquireUseRelease(
        Effect.sync(() => mkdtempSync(join(tmpdir(), "acp-sub-home-"))),
        (home) =>
          Effect.gen(function* () {
            const r = yield* drive({ stdin: "Hello fake-subagent", env: { GEMINI_HOME: home } })
            assert.strictEqual(r.code, 0, r.err)
            allDecode(r.out)
            const subStart = byMethod(r.out, "thread/started").find((v) => at(v, "params", "thread", "parentThreadId") !== undefined)
            const rawSubId = at(subStart, "params", "thread", "id")
            const subId = typeof rawSubId === "string" ? rawSubId : ""
            assert.match(subId, /^sub-/u)
            assert.strictEqual(at(subStart, "params", "thread", "title"), "Code Reader")
            assert.strictEqual(at(subStart, "params", "thread", "agentRole"), "research")
            const childItems = byMethod(r.out, "item/completed")
              .filter((v) => at(v, "params", "threadId") === subId)
              .map((v) => [
                at(v, "params", "item", "type"),
                at(v, "params", "item", "tool") ??
                  at(v, "params", "item", "command") ??
                  at(v, "params", "item", "text") ??
                  at(v, "params", "item", "summary", 0),
              ])
            assert.deepStrictEqual(childItems, [
              ["reasoning", "Reading fake.txt."],
              ["dynamicToolCall", "Read"],
              ["commandExecution", "echo hi"],
              ["agentMessage", "Subagent finished cleanly."],
            ])
            const completed = byMethod(r.out, "item/completed").find(
              (v) => at(v, "params", "item", "type") === "collabAgentToolCall" && at(v, "params", "item", "agentsStates", subId, "status") === "completed",
            )
            assert.strictEqual(at(completed, "params", "item", "agentsStates", subId, "message"), "Subagent finished cleanly.")
          }),
        (home) => Effect.sync(() => rmSync(home, { recursive: true, force: true })),
      ),
    30_000,
  )

  it.live(
    "a resumed session seeds existing transcript.jsonl lines so earlier runs' subagents are not replayed (HE-170)",
    () =>
      Effect.acquireUseRelease(
        Effect.sync(() => {
          const home = mkdtempSync(join(tmpdir(), "acp-sub-resume-"))
          const parentLog = join(home, "antigravity-cli", "brain", "sess-old", ".system_generated", "logs", "transcript.jsonl")
          mkdirSync(join(home, "antigravity-cli", "brain", "sess-old", ".system_generated", "logs"), { recursive: true })
          writeFileSync(
            parentLog,
            `${text({
              step_index: 1,
              type: "PLANNER_RESPONSE",
              status: "DONE",
              tool_calls: [{ name: "invoke_subagent", args: { Role: '"Old Worker"', TypeName: '"research"', Prompt: '"Old task"' } }],
            })}\n${text({
              step_index: 2,
              type: "GENERIC",
              status: "DONE",
              content: `Created the following subagent:\n${text({ conversationId: "old-sub-1" })}\n`,
            })}\n`,
          )
          return home
        }),
        (home) =>
          Effect.gen(function* () {
            const r = yield* drive({ fields: { session_id: "sess-old" }, env: { GEMINI_HOME: home }, stdin: "Follow up" })
            assert.strictEqual(r.code, 0, r.err)
            allDecode(r.out)
            const subStarts = byMethod(r.out, "thread/started").filter((v) => at(v, "params", "thread", "parentThreadId") !== undefined)
            assert.strictEqual(subStarts.length, 0)
          }),
        (home) => Effect.sync(() => rmSync(home, { recursive: true, force: true })),
      ),
    30_000,
  )

  it.live(
    "an agent that crashes mid-turn drains and fails any watched subagents still running (HE-170)",
    () =>
      Effect.acquireUseRelease(
        Effect.sync(() => mkdtempSync(join(tmpdir(), "acp-sub-crash-"))),
        (home) =>
          Effect.gen(function* () {
            const r = yield* withBoard("fake-subagent fake-crash", () => undefined, {}, { GEMINI_HOME: home, FAKE_ACP_SUBAGENT_RUNNING: "1" })
            assert.strictEqual(r.code, 1)
            allDecode(r.out)
            const subStart = byMethod(r.out, "thread/started").find((v) => at(v, "params", "thread", "parentThreadId") !== undefined)
            const rawSubId = at(subStart, "params", "thread", "id")
            const subId = typeof rawSubId === "string" ? rawSubId : ""
            assert.match(subId, /^sub-/u)
            // Transcript items written before the crash are drained before failing.
            const childItems = byMethod(r.out, "item/completed")
              .filter((v) => at(v, "params", "threadId") === subId)
              .map((v) => at(v, "params", "item", "tool") ?? at(v, "params", "item", "command"))
              .filter((x) => x !== undefined)
            assert.deepStrictEqual(childItems, ["Read", "echo hi"])
            // The still-running watched subagent is closed as errored before turn/completed fails.
            const failedIdx = r.out.findIndex(
              (v) =>
                at(v, "method") === "item/completed" &&
                at(v, "params", "item", "type") === "collabAgentToolCall" &&
                at(v, "params", "item", "agentsStates", subId, "status") === "errored",
            )
            const turnEndIdx = r.out.findIndex((v) => at(v, "method") === "turn/completed")
            assert.isAtLeast(failedIdx, 0)
            assert.isAtLeast(turnEndIdx, 0)
            assert.isBelow(failedIdx, turnEndIdx)
            assert.deepStrictEqual(turnStatuses(r.out), ["failed"])
          }),
        (home) => Effect.sync(() => rmSync(home, { recursive: true, force: true })),
      ),
    30_000,
  )
})
