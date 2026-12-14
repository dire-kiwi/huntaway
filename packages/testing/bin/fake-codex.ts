// Stand-in `codex app-server` (JSON lines over stdio) for tests.
import { spawnSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { appendJson, emit as send, fakeCommit, field, hex, list, onJsonLines, parse, str } from "./lib.ts"
import type { Json } from "./lib.ts"

const env = process.env
const log = (v: unknown) => appendJson(env.FAKE_CODEX_LOG, v)
log({ start: { args: process.argv.slice(2), cwd: process.cwd(), codex_home: env.CODEX_HOME ?? null } })

const MODEL = env.FAKE_CODEX_MODEL ?? "gpt-fake"
const models = (): unknown => {
  if (env.FAKE_CODEX_MODELS) return JSON.parse(readFileSync(env.FAKE_CODEX_MODELS, "utf8"))
  const efforts = ["low", "medium", "high"].map((reasoningEffort) => ({ reasoningEffort, description: reasoningEffort }))
  return [
    {
      id: "gpt-fake",
      model: "gpt-fake",
      displayName: "GPT Fake",
      description: "Most capable model for hard work.",
      isDefault: true,
      hidden: false,
      supportedReasoningEfforts: efforts,
      defaultReasoningEffort: "medium",
    },
    {
      id: "gpt-fake-mini",
      model: "gpt-fake-mini",
      displayName: "GPT Fake Mini",
      description: "Fast and affordable model for easier tasks.",
      isDefault: false,
      hidden: false,
      supportedReasoningEfforts: efforts,
      defaultReasoningEffort: "low",
    },
  ]
}

let thread = ""
let nextRequest = 1000
const waiting = new Map<number, (answer: Json) => void>()
let turn: { id: string; steered: Array<string>; interrupted: boolean; wake: Array<() => void> } | null = null
let turns = 0

const pause = (seconds: number) =>
  new Promise<void>((done) => {
    const timer = setTimeout(done, seconds * 1000)
    turn?.wake.push(() => {
      clearTimeout(timer)
      done()
    })
  })

const ask = (method: string, params: Json): Promise<Json | null> =>
  new Promise((done) => {
    const id = nextRequest++
    waiting.set(id, done)
    turn?.wake.push(() => {
      if (waiting.delete(id)) {
        send({ method: "serverRequest/resolved", params: { threadId: thread, requestId: id } })
        done(null)
      }
    })
    send({ id, method, params })
  })

const item = (method: "item/started" | "item/completed", it: Json) => send({ method, params: { threadId: thread, turnId: turn?.id, item: it } })

const callDynamicTool = async (turnId: string, tool: string, args: unknown, interrupted: () => boolean) => {
  const call = { type: "dynamicToolCall", id: `call-${hex()}`, namespace: "huntaway", tool, arguments: args, status: "inProgress" }
  item("item/started", call)
  const a = await ask("item/tool/call", { threadId: thread, turnId, callId: call.id, namespace: "huntaway", tool, arguments: args })
  const result = field(a, "result")
  const content = field(result, "contentItems")
  const out = Array.isArray(content) ? content.map((c) => str(field(c, "text"))).join("\n") : ""
  if (!interrupted()) item("item/completed", { ...call, status: "completed", contentItems: content ?? [], success: field(result, "success") !== false })
  return out
}

const runTurn = async (id: string, text: string) => {
  const t = { id, steered: [] as Array<string>, interrupted: false, wake: [] as Array<() => void> }
  turn = t
  const p = { threadId: thread }
  send({ method: "turn/started", params: { ...p, turn: { id, status: "inProgress", items: [] } } })
  const said: Array<string> = []
  if (text.includes("fake-ask-permission")) {
    const cmd = { type: "commandExecution", id: `cmd-${hex()}`, command: "/bin/bash -lc 'echo fake'", cwd: process.cwd(), status: "inProgress" }
    item("item/started", cmd)
    const a = await ask("item/commandExecution/requestApproval", { ...p, turnId: id, itemId: cmd.id, command: cmd.command, cwd: cmd.cwd })
    const decision = str(field(field(a, "result"), "decision")) || "cancel"
    said.push(`permission Bash: ${decision}`)
    const ok = decision === "accept" || decision === "acceptForSession"
    if (!t.interrupted) item("item/completed", { ...cmd, status: ok ? "completed" : "declined", aggregatedOutput: ok ? "fake\n" : "", exitCode: ok ? 0 : null })
  }
  if (text.includes("fake-question") && !t.interrupted) {
    const questions = [{ id: "q1", header: "Pick", question: "Which one?", isOther: false, isSecret: false, options: [{ label: "A" }, { label: "B" }] }]
    const a = await ask("item/tool/requestUserInput", { ...p, turnId: id, itemId: `q-${hex()}`, questions })
    said.push(`question: ${JSON.stringify(field(field(a, "result"), "answers") ?? null)}`)
  }
  for (const line of text.split("\n")) {
    const m = /fake-board-call (\S+)(?: (.*))?$/u.exec(line.trim())
    if (m === null || t.interrupted) continue
    const tool = m[1] ?? ""
    said.push(`board ${tool}: ${await callDynamicTool(id, tool, parse(m[2] ?? "{}") ?? {}, () => t.interrupted)}`)
  }
  if ((text.includes("fake-commit") || text.includes("Fix them, then commit")) && !t.interrupted) said.push(fakeCommit())
  const merging = /Merge branch `([^`]+)` into/u.exec(text)
  if (
    env.FAKE_CODEX_MERGE === "pr" &&
    merging !== null &&
    text.includes('The user moved this task to "Ready for merge".') &&
    !text.includes("Do not merge yet")
  ) {
    const gh = env.FAKE_CODEX_GH
    const merged = !gh ? null : spawnSync(gh, ["pr", "merge", merging[1] ?? "", "--squash"], { encoding: "utf8" })
    said.push(merged === null ? "couldn't merge: no fake gh" : merged.status === 0 ? `merged ${merging[1]}` : `couldn't merge: ${merged.stderr}`)
    if (merged?.status === 0 && env.HUNTAWAY_TASK_ID !== undefined && !t.interrupted) {
      await callDynamicTool(id, "update_task", { task_id: env.HUNTAWAY_TASK_ID, status: "done" }, () => t.interrupted)
    }
  }
  if (text.includes("fake-until-interrupted")) while (!t.interrupted) await pause(3600)
  const sleepSec = Number(env.FAKE_CODEX_SLEEP ?? "0")
  if (sleepSec > 0 && !t.interrupted) await pause(sleepSec)
  if (!t.interrupted && !text.includes("fake-usage-limit")) {
    const reply = [env.FAKE_CODEX_TEXT ?? "Done.", ...t.steered.map((s) => `steered: ${s}`), ...said].join("\n")
    const msg = { type: "agentMessage", id: `msg-${hex()}`, text: "" }
    item("item/started", msg)
    for (const delta of reply.match(/.{1,8}/gsu) ?? []) send({ method: "item/agentMessage/delta", params: { ...p, turnId: id, itemId: msg.id, delta } })
    item("item/completed", { ...msg, text: reply })
  }
  const total = { totalTokens: 1200, inputTokens: 1000, cachedInputTokens: 0, outputTokens: 200, reasoningOutputTokens: 0 }
  send({ method: "thread/tokenUsage/updated", params: { ...p, turnId: id, tokenUsage: { total, last: total, modelContextWindow: 200000 } } })
  const status = t.interrupted ? "interrupted" : text.includes("fake-usage-limit") ? "failed" : "completed"
  const error = status === "failed" ? { message: "You've hit your usage limit.", codexErrorInfo: "usageLimitExceeded" } : null
  turn = null
  send({ method: "turn/completed", params: { ...p, turn: { id, status, items: [], error } } })
}

const compact = () => {
  const [id, p, it] = [`turn-${++turns}`, { threadId: thread }, { type: "contextCompaction", id: `compact-${hex()}` }]
  send({ method: "turn/started", params: { ...p, turn: { id, status: "inProgress", items: [] } } })
  send({ method: "item/started", params: { ...p, turnId: id, item: it } })
  send({ method: "item/completed", params: { ...p, turnId: id, item: it } })
  send({ method: "turn/completed", params: { ...p, turn: { id, status: "completed", items: [], error: null } } })
  send({ method: "thread/compacted", params: { ...p, turnId: id } })
}

const textOf = (params: unknown) =>
  list(field(params, "input"))
    .map((b) => str(field(b, "text")))
    .join("")

const handle = (m: Json) => {
  const [id, method, params] = [m.id, str(m.method), m.params]
  const result = (r: unknown) => send({ id, result: r })
  const error = (message: string, code = -32600) => send({ id, error: { code, message } })
  if (method === "" && typeof id === "number") {
    const done = waiting.get(id)
    waiting.delete(id)
    done?.(m)
    return
  }
  if (id === undefined) return
  switch (method) {
    case "initialize":
      return result({ userAgent: "fake-codex/0.0.0" })
    case "skills/extraRoots/set":
    case "thread/revert":
      return result({})
    case "thread/start": {
      if (field(params, "dynamicTools") !== undefined && env.FAKE_CODEX_NO_DYNAMIC_TOOLS === "1")
        return error("thread/start.dynamicTools requires experimentalApi capability")
      thread = `thread-${hex()}`
      result({ thread: { id: thread }, model: str(field(params, "model")) || MODEL })
      return send({ method: "thread/started", params: { thread: { id: thread, preview: "" } } })
    }
    case "thread/resume":
      thread = str(field(params, "threadId"))
      return result({ thread: { id: thread }, model: str(field(params, "model")) || MODEL })
    case "turn/start": {
      const turnId = `turn-${++turns}`
      result({ turn: { id: turnId, status: "inProgress", items: [] } })
      void runTurn(turnId, textOf(params))
      return
    }
    case "turn/steer":
      if (turn === null || field(params, "expectedTurnId") !== turn.id) return error("no active turn to steer")
      turn.steered.push(textOf(params))
      return result({ turnId: turn.id })
    case "turn/interrupt":
      result({})
      if (turn !== null) {
        turn.interrupted = true
        for (const wake of turn.wake.splice(0)) wake()
      }
      return
    case "thread/compact/start":
      result({})
      return compact()
    case "model/list":
      return result({ data: models(), nextCursor: null })
    case "skills/list":
      return result({
        data: [{ cwd: process.cwd(), skills: [{ name: "fake-skill", description: "A skill.", shortDescription: "Fake", enabled: true }], errors: [] }],
      })
    case "account/rateLimits/read":
      return result({
        rateLimits: {
          primary: { usedPercent: 12, windowDurationMins: 300, resetsAt: 1_800_000_000 },
          secondary: { usedPercent: 40, windowDurationMins: 10080, resetsAt: 1_800_400_000 },
          planType: "plus",
        },
      })
    case "config/read":
      return result({ config: { mcp_servers: {} }, origins: {} })
    default:
      return error(`unknown method ${method}`, -32601)
  }
}

onJsonLines((m) => {
  log(m)
  handle(m)
})
