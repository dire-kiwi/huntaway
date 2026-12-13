import { assert, describe } from "@effect/vitest"
import { FAKE_CODEX } from "@huntaway/testing"
import { Effect } from "effect"
import { spawn } from "node:child_process"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createInterface } from "node:readline"
import { BOARD_TOOLS_METHOD } from "../items.ts"
import { boardTools } from "../requests.ts"
import { defaultSpec } from "../spec.ts"
import type { CodexSpec } from "../spec.ts"
import { at, byMethod, eq, firstParam, is, isRequest, type Line, lines, liveTest, parse, replyOf, text, turnStatuses, userMsg } from "../tests/adapterTest.ts"

const ENTRY = new URL("../../../codex-run.ts", import.meta.url).pathname
const BOARD_SERVER = { type: "http", url: "http://127.0.0.1:1/mcp/run/huntaway", headers: { Authorization: "Bearer x" } }
const TOOLS = boardTools({
  initializeResult: { instructions: "The board." },
  toolsListResult: { tools: [{ name: "get_task", description: "A task.", inputSchema: { type: "object" } }] },
})

const FAKE = String.raw`
const fs = require("node:fs"), rl = require("node:readline").createInterface({ input: process.stdin });
const log = (m) => fs.appendFileSync(process.env.FAKE_LOG, JSON.stringify(m) + "\n");
const send = (...ms) => process.stdout.write(ms.map((m) => JSON.stringify(m) + "\n").join(""));
const answers = {}, t = { threadId: "th1" };
let turn = 0;
rl.on("line", (line) => {
  const m = JSON.parse(line); log(m);
  if (m.method === "initialize") return send({ id: m.id, result: {} });
  if (m.method === "thread/start" && m.params.dynamicTools && process.env.FAKE_NO_DYNAMIC_TOOLS) return send({ id: m.id, error: { code: -32600, message: "thread/start.dynamicTools requires experimentalApi capability" } });
  if (m.method === "thread/start") return send({ id: m.id, result: { thread: { id: "th1" }, model: "gpt-x" } });
  if (m.method === "thread/compact/start") { send({ id: m.id, result: {} }); return send({ id: 20, method: "item/commandExecution/requestApproval", params: { ...t, itemId: "c0", command: "ls" } }); }
  if (m.method === "turn/start") {
    turn++;
    send({ id: m.id, result: { turn: { id: "turn" + turn } } }, { method: "turn/started", params: { ...t, turn: { id: "turn" + turn } } }, { method: "item/started", params: { ...t, item: { type: "commandExecution", id: "c1", command: "make" } } });
    send({ id: 10, method: "item/commandExecution/requestApproval", params: { ...t, itemId: "c1", command: "make" } }, { id: 11, method: "item/tool/call", params: { ...t, callId: "d1", namespace: "huntaway", tool: "get_task", arguments: {} } });
    return send({ id: 12, method: "item/tool/requestUserInput", params: { ...t, itemId: "q1", questions: [] } }, { method: "serverRequest/resolved", params: { ...t, requestId: 12 } });
  }
  if (m.method === undefined && "id" in m) {
    answers[m.id] = m.result ?? m.error;
    if (m.id === 20) return send({ method: "thread/compacted", params: t });
    if (answers[10] && answers[11]) send({ method: "serverRequest/resolved", params: { ...t, requestId: 10 } }, { method: "item/completed", params: { ...t, item: { type: "agentMessage", id: "m1", text: JSON.stringify(answers) } } }, { method: "turn/completed", params: { ...t, turn: { id: "turn" + turn, status: "completed" } } });
  }
});
`

type OnLine = (v: Line, write: (line: unknown) => void, end: () => void) => void
const drive = (
  fields: Partial<CodexSpec>,
  program: (dir: string) => string,
  env: (log: string) => Readonly<Record<string, string>>,
  stdin: string,
  onLine: OnLine,
) =>
  Effect.acquireUseRelease(
    Effect.sync(() => mkdtempSync(join(tmpdir(), "codex-run-"))),
    (dir) =>
      Effect.callback<{ readonly out: ReadonlyArray<Line>; readonly sent: ReadonlyArray<Line>; readonly code: number | null }>((resume) => {
        const spec = defaultSpec({ cwd: dir, approval_policy: "untrusted", approvals_reviewer: "user", sandbox: "workspace-write", ...fields })
        writeFileSync(join(dir, "codex.json"), text(spec))
        writeFileSync(join(dir, "mcp.json"), text({ mcpServers: { huntaway: BOARD_SERVER } }))
        const log = join(dir, "sent.jsonl")
        writeFileSync(log, "")
        const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", ENTRY, join(dir, "codex.json")], {
          env: { ...process.env, HUNTAWAY_CODEX_BIN: program(dir), ...env(log) },
          stdio: ["pipe", "pipe", "inherit"],
        })
        const out: Array<Line> = []
        const write = (line: unknown) => child.stdin.write(`${text(line)}\n`)
        child.stdin.write(stdin)
        if (!spec.input) child.stdin.end()
        createInterface({ input: child.stdout }).on("line", (line) => {
          const v = parse(line)
          out.push(v)
          onLine(v, write, () => child.stdin.end())
        })
        child.on("exit", (code) => resume(Effect.succeed({ out, sent: lines(readFileSync(log, "utf8")).filter((m) => at(m, "start") === undefined), code })))
        return Effect.sync(() => child.kill("SIGKILL"))
      }),
    (dir) => Effect.sync(() => rmSync(dir, { recursive: true, force: true })),
  )

const adapter = (fields: Partial<CodexSpec>, answer: (req: Line) => Readonly<Record<string, unknown>>, noDynamicTools = false) =>
  drive(
    fields,
    (dir) => {
      const fake = join(dir, "fake-codex.cjs")
      writeFileSync(fake, `#!/usr/bin/env node\n${FAKE}`, { mode: 0o755 })
      return fake
    },
    (log) => ({ FAKE_LOG: log, ...(noDynamicTools ? { FAKE_NO_DYNAMIC_TOOLS: "1" } : {}) }),
    fields.input === true ? `${text(userMsg("u1", "Go"))}\n` : "Go",
    (v, write, end) => {
      if (fields.input !== true) return
      if (isRequest(v)) write({ type: "codex_response", id: at(v, "id"), ...answer(v) })
      if (at(v, "method") === "turn/completed") end()
    },
  )

const withFakeCodex = (prompt: string, onLine: OnLine) =>
  drive(
    { input: true, requests_on_output: true, board_tools: TOOLS },
    () => FAKE_CODEX,
    (log) => ({ FAKE_CODEX_LOG: log }),
    `${text(userMsg("u1", prompt))}\n`,
    onLine,
  )

const accept = () => ({ result: { decision: "accept" } })
const taskResult = { contentItems: [{ type: "inputText", text: "task" }], success: true }

describe("codex-run", () => {
  liveTest(
    "requests, answers, dynamic tools fallback, resumed threads, and declined compaction requests",
    Effect.gen(function* () {
      const r = yield* adapter({ input: true, requests_on_output: true, board_tools: TOOLS }, (req) =>
        at(req, "method") === "item/tool/call" ? { result: taskResult } : accept(),
      )
      eq(
        [r.code, firstParam(r.sent, "thread/start", "dynamicTools"), firstParam(r.sent, "thread/start", "config", "mcp_servers", "huntaway")],
        [0, [TOOLS], undefined],
      )
      is(byMethod(r.out, BOARD_TOOLS_METHOD).length, 0)
      const requests = r.out.filter(isRequest)
      eq([requests.map((x) => at(x, "id")), at(requests[0], "item")], [[10, 11, 12], { type: "commandExecution", id: "c1", command: "make" }])
      const answers = byMethod(r.sent, undefined).filter((m) => [10, 11, 12].includes(Number(at(m, "id"))))
      eq(
        answers.map((a) => [at(a, "id"), at(a, "result")]),
        [
          [10, { decision: "accept" }],
          [11, taskResult],
        ],
      )
      eq(
        byMethod(r.out, "serverRequest/resolved").map((v) => at(v, "params", "requestId")),
        [12],
      )
      assert.isAbove(byMethod(r.out, "turn/completed").length, 0)
      eq(
        [r.out[0], byMethod(r.out, "huntaway/model")],
        [{ method: "thread/started", params: { thread: { id: "th1" } } }, [{ method: "huntaway/model", params: { threadId: "th1", model: "gpt-x" } }]],
      )

      const resumed = yield* adapter({ input: true, requests_on_output: true, board_tools: null }, accept)
      is(firstParam(resumed.sent, "thread/start", "dynamicTools"), undefined)
      assert.isDefined(firstParam(resumed.sent, "thread/start", "config", "mcp_servers", "huntaway"))

      const fallback = yield* adapter({ input: true, requests_on_output: true, board_tools: TOOLS }, accept, true)
      const starts = byMethod(fallback.sent, "thread/start")
      eq([starts.length, at(starts[0], "params", "dynamicTools"), at(starts[0], "params", "config", "mcp_servers", "huntaway")], [2, [TOOLS], undefined])
      eq([at(starts[1], "params", "dynamicTools"), at(starts[1], "params", "config", "mcp_servers", "huntaway", "url")], [undefined, BOARD_SERVER.url])
      assert.match(
        String(firstParam(fallback.out, "warning", "message")),
        /doesn't take the board's tools as dynamic tools .* on the board's MCP server instead/,
      )
      eq(firstParam(fallback.out, BOARD_TOOLS_METHOD), { dynamic: false })
      assert.isAbove(byMethod(fallback.out, "turn/completed").length, 0)

      const cmp = yield* adapter({ input: false, compact: true, requests_on_output: false }, () => ({}))
      eq(
        [
          cmp.code,
          at(
            byMethod(cmp.sent, undefined).find((m) => at(m, "id") === 20),
            "result",
          ),
          cmp.out.filter(isRequest).length,
        ],
        [0, { decision: "decline" }, 0],
      )
    }),
  )

  liveTest(
    "steering during a turn, follow-up turns, interrupts, and unreadable specs",
    Effect.gen(function* () {
      let steered = false
      const s = yield* withFakeCodex('fake-ask-permission\nfake-board-call get_task {"task_id":"T-1"}', (v, write, end) => {
        const method = at(v, "method")
        if (method === "item/commandExecution/requestApproval") {
          if (!steered) write(userMsg("s1", [{ type: "text", text: "And this" }]))
          steered = true
          write({ type: "codex_response", id: at(v, "id"), result: { decision: "accept" } })
        } else if (method === "item/tool/call") write({ type: "codex_response", id: at(v, "id"), result: taskResult })
        else if (method === "turn/completed") end()
      })
      eq(
        [
          s.code,
          firstParam(s.sent, "turn/steer", "clientUserMessageId"),
          firstParam(s.sent, "turn/steer", "expectedTurnId"),
          byMethod(s.sent, "turn/start").length,
        ],
        [0, "s1", "turn-1", 1],
      )
      const echo = s.out.findIndex((v) => at(v, "type") === "user" && at(v, "isReplay") === true && at(v, "uuid") === "s1")
      const call = s.out.findIndex((v) => at(v, "method") === "item/started" && at(v, "params", "item", "type") === "dynamicToolCall")
      assert.isTrue(call > 0 && echo === call - 1)
      eq(
        [at(s.out[echo], "message"), replyOf(s.out)],
        [{ role: "user", content: "And this" }, "Done.\nsteered: And this\npermission Bash: accept\nboard get_task: task"],
      )

      let completed = 0
      const m = yield* withFakeCodex("Hello", (v, write, end) => {
        if (at(v, "method") === "turn/started" && at(v, "params", "turn", "id") === "turn-2")
          write({ type: "control_request", request_id: "stop-1", request: { subtype: "interrupt" } })
        if (at(v, "method") !== "turn/completed") return
        if (++completed === 1) write(userMsg("u2", "fake-until-interrupted"))
        else end()
      })
      const starts = byMethod(m.sent, "turn/start")
      eq(
        [m.code, starts.map((x) => at(x, "params", "input", 0, "text")), turnStatuses(m.out)],
        [0, ["Hello", "fake-until-interrupted"], ["completed", "interrupted"]],
      )
      eq(firstParam(m.sent, "turn/interrupt"), { threadId: at(starts[0], "params", "threadId"), turnId: "turn-2" })
      assert.isTrue(m.out.some((v) => at(v, "type") === "user" && at(v, "isReplay") === true && at(v, "uuid") === "u2"))

      yield* Effect.acquireUseRelease(
        Effect.sync(() => mkdtempSync(join(tmpdir(), "codex-run-"))),
        (dir) =>
          Effect.callback<{ readonly code: number | null; readonly err: string }>((resume) => {
            writeFileSync(join(dir, "codex.json"), "{}")
            const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", ENTRY, join(dir, "codex.json")], {
              stdio: ["ignore", "ignore", "pipe"],
            })
            let err = ""
            child.stderr.on("data", (c: Buffer) => (err += c.toString()))
            child.on("exit", (code) => resume(Effect.succeed({ code, err })))
          }).pipe(Effect.map(({ code, err }) => eq([code, err], [1, "huntaway codex-run: codex.json isn't a run's spec\n"]))),
        (dir) => Effect.sync(() => rmSync(dir, { recursive: true, force: true })),
      )
    }),
  )
})
