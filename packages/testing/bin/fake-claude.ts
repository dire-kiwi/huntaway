// Stand-in `claude` CLI for tests (stream-json, permissions, MCP, subagents, reviews, merges, quizzes, A2UI).
import { spawn, spawnSync } from "node:child_process"
import { randomUUID } from "node:crypto"
import { readFileSync, writeFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { fakeA2uiDone, fakeA2uiReply } from "./fake-a2ui.ts"
import { fakeQuiz, isFakeQuiz } from "./fake-quiz.ts"
import { callFakeSettings } from "./fake-settings.ts"
import * as lib from "./lib.ts"
import type { Json } from "./lib.ts"

const { appendJson, emit, exitClean, fakeCommit, field, gitFake, hex, isObject, list, mcpResultText, parse, readJson, sleep, str } = lib
const args = process.argv.slice(2)
const env = process.env
const opt = (name: string) => lib.opt(args, name)
const now = () => Date.now() / 1000

const createInput = () => {
  const s = { text: "", ended: false, wake: null as (() => void) | null }
  const lines: Array<string> = []
  const notify = () => {
    const w = s.wake
    s.wake = null
    w?.()
  }
  const wait = (sec: number | null) =>
    new Promise<void>((done) => {
      const t = sec === null ? null : setTimeout(done, sec * 1000)
      s.wake = () => {
        if (t !== null) clearTimeout(t)
        done()
      }
    })
  process.stdin.setEncoding("utf8")
  process.stdin.on("data", (chunk: string) => {
    s.text += chunk
    for (let at = s.text.indexOf("\n"); at >= 0; at = s.text.indexOf("\n")) {
      lines.push(s.text.slice(0, at + 1))
      s.text = s.text.slice(at + 1)
    }
    notify()
  })
  process.stdin.on("end", () => {
    if (s.text !== "") lines.push(s.text)
    s.text = ""
    s.ended = true
    notify()
  })
  const has = () => lines.length > 0 || s.ended || s.text !== ""
  return {
    ready: async (sec: number) => (has() ? true : (await wait(sec), has())),
    line: async () => {
      while (lines.length === 0 && !s.ended) await wait(null)
      return lines.shift() ?? ""
    },
    waiting: async () => {
      await new Promise<void>((d) => setImmediate(d))
      return lines.splice(0)
    },
    all: async () => {
      while (!s.ended) await wait(null)
      return lines.splice(0).join("")
    },
  }
}

const stdin = createInput()
const streamInput = opt("--input-format") === "stream-json"
const sdkServers: Array<string> = []

const contentText = (c: unknown, sep: string) =>
  Array.isArray(c)
    ? c
        .filter(isObject)
        .map((b) => str(b.text))
        .join(sep)
    : typeof c === "string"
      ? c
      : ""
const textOf = (m: unknown) => {
  const c = field(field(m, "message"), "content")
  return Array.isArray(c) || typeof c === "string" ? contentText(c, "\n") : String(c)
}
const ctrlResp = (request_id: unknown, subtype: string, extra: Json) => emit({ type: "control_response", response: { subtype, request_id, ...extra } })

const readPrompt = async (): Promise<string> => {
  if (!(await stdin.ready(10))) return ""
  if (!streamInput) return stdin.all()
  let line = await stdin.line()
  let m = parse(line)
  while (field(m, "type") === "control_request") {
    const req = field(m, "request")
    if (field(req, "subtype") === "initialize") {
      sdkServers.push(...list(field(req, "sdkMcpServers")).map(String))
      ctrlResp(field(m, "request_id"), "success", { response: { commands: [] } })
    } else ctrlResp(field(m, "request_id"), "error", { error: "unsupported" })
    line = await stdin.line()
    m = parse(line)
  }
  return field(field(m, "message"), "content") === undefined ? line.trim() : textOf(m)
}

if (args.includes("--version")) {
  process.stdout.write("0.0.0 (fake-claude)\n")
  await exitClean(0)
}

const prompt = await readPrompt()
const log = env.HUNTAWAY_FAKE_CLAUDE_LOG
const beside = (name: string) => join(dirname(log ?? resolve(".")), name)
appendJson(log, { time: now(), args, cwd: process.cwd(), config_dir: env.CLAUDE_CONFIG_DIR ?? null, tmpdir: env.TMPDIR ?? null, prompt })

const format = opt("--output-format")
if (format === "text" || format === "json") {
  const title = env.HUNTAWAY_FAKE_CLAUDE_TITLE ?? "Fake title"
  if (format === "text") process.stdout.write(`${title}\n`)
  else {
    const modelUsage = { "claude-haiku-fake": { inputTokens: 2, outputTokens: 5, cacheReadInputTokens: 0, cacheCreationInputTokens: 600, costUSD: 0.0002 } }
    emit({ type: "result", subtype: "success", is_error: false, result: title, session_id: randomUUID(), total_cost_usd: 0.0002, modelUsage })
  }
  await exitClean(0)
}

const session = opt("--resume") ?? randomUUID()
const model = opt("--model") ?? "fake"
const sys = (subtype: string, extra: Json = {}) => emit({ type: "system", subtype, session_id: session, ...extra })
const emitResult = (extra: Json) => emit({ type: "result", session_id: session, duration_ms: 1, num_turns: 1, total_cost_usd: 0, ...extra })
const rateLimit = (rate_limit_info: Json) => emit({ type: "rate_limit_event", rate_limit_info, session_id: session })

if (env.HUNTAWAY_FAKE_CLAUDE_SESSIONS === "1") {
  const knownFile = beside("fake-claude-sessions")
  const read = readJson(knownFile)
  const known: Record<string, Array<string>> = isObject(read) ? Object.fromEntries(Object.entries(read).map(([k, v]) => [k, list(v).map(String)])) : {}
  const folder = env.CLAUDE_CONFIG_DIR ?? "~/.claude"
  if (opt("--resume") !== null && !(known[folder] ?? []).includes(session)) {
    const msg = `No conversation found with session ID: ${session}`
    emitResult({ subtype: "error_during_execution", is_error: true, duration_ms: 0, duration_api_ms: 0, num_turns: 0, errors: [msg] })
    process.stderr.write(`${msg}\n`)
    await exitClean(1)
  }
  known[folder] = [...new Set([...(known[folder] ?? []), session])]
  writeFileSync(knownFile, JSON.stringify(known))
}

sys("init", { model, cwd: process.cwd(), tools: [] })
await sleep(Number(env.HUNTAWAY_FAKE_CLAUDE_SLEEP ?? "0"))

let steered: Array<string> = []
let answers: Array<string> = []
const takeIn = (m: Json) => {
  emit({ ...m, isReplay: true, session_id: session })
  steered.push(contentText(field(field(m, "message"), "content"), " "))
}

const slept: Array<Json> = []
if (streamInput) {
  for (const line of await stdin.waiting()) {
    const m = parse(line)
    if (isObject(m) && m.type === "user") takeIn(m)
    else if (isObject(m) && m.type === "control_request") slept.push(m)
  }
}

const awaitResponse = async (ask: string): Promise<Json> => {
  for (;;) {
    const line = await stdin.line()
    if (line === "") return exitClean(1)
    const m = parse(line)
    if (!isObject(m)) continue
    if (m.type === "control_response" && field(m.response, "request_id") === ask && isObject(m.response)) return m.response
    if (m.type === "control_request" && field(m.request, "subtype") === "interrupt") {
      emit({ type: "control_cancel_request", request_id: ask })
      ctrlResp(m.request_id, "success", { response: {} })
      emitResult({ subtype: "error_during_execution", is_error: true, result: "interrupted" })
      while ((await stdin.line()) !== "") {
        // Drain stdin.
      }
      return exitClean(0)
    }
    if (m.type === "user") takeIn(m)
  }
}

const say = (content: Array<Json>, parent: string | null = null, msgExtra: Json = {}, topExtra: Json = {}) =>
  emit({
    type: "assistant",
    session_id: session,
    uuid: randomUUID(),
    parent_tool_use_id: parent,
    ...topExtra,
    message: { id: `msg_${hex(32)}`, role: "assistant", model, content, ...msgExtra },
  })

const userMsg = (content: Array<Json>, parent: string | null = null) =>
  emit({ type: "user", session_id: session, uuid: randomUUID(), parent_tool_use_id: parent, message: { role: "user", content } })

const toolResult = (id: string, content: string, parent: string | null = null, isError: boolean | null = null) =>
  userMsg([{ type: "tool_result", tool_use_id: id, content, ...(isError === null ? {} : { is_error: isError }) }], parent)

const callMcp = (server: string, tool: string, input: unknown): string | null => {
  const path = opt("--mcp-config")
  if (path === null) return null
  const s = field(field(readJson(path), "mcpServers"), server)
  const command = str(field(s, "command"))
  if (!command) return null
  const own = field(s, "env")
  const reqs = [
    {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "fake-claude", version: "0" } },
    },
    { jsonrpc: "2.0", method: "notifications/initialized" },
    { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: tool, arguments: input } },
  ]
  const ran = spawnSync(command, list(field(s, "args")).map(str), {
    input: `${reqs.map((l) => JSON.stringify(l)).join("\n")}\n`,
    env: { ...env, ...(isObject(own) ? Object.fromEntries(Object.entries(own).map(([k, v]) => [k, str(v)])) : {}) },
    encoding: "utf8",
    timeout: 30_000,
  })
  return mcpResultText(
    ran.stdout
      .split("\n")
      .map(parse)
      .find((m) => field(m, "id") === 2),
  )
}

const PERMISSION_ASKS: Record<string, readonly [string, Json, string?]> = {
  "fake-ask-permission": ["Bash", { command: "echo fake", description: "Say fake" }],
  "fake-ask-question": [
    "AskUserQuestion",
    { questions: [{ question: "Which one?", header: "Pick", multiSelect: false, options: [{ label: "a" }, { label: "b" }] }] },
  ],
  "fake-ask-plan": ["ExitPlanMode", { plan: "# Plan: fake things\n\n1. Do a fake thing" }],
  "fake-ask-sign-ins": [
    "mcp__spaces__space_request_sign_ins",
    {
      space: "a1b2c3d4e5",
      space_name: "Research",
      browser: "chromium",
      browser_label: "Chromium",
      profile: "Default",
      profile_label: "Work",
      sites: ["github.com", "figma.com"],
      offered: [
        { site: "github.com", cookie_count: 9, storage_count: 2, identity_provider: false },
        { site: "figma.com", cookie_count: 4, storage_count: 0, identity_provider: false },
        { site: "google.com", cookie_count: 6, storage_count: 3, identity_provider: true },
      ],
      not_found: ["nothere.com"],
    },
  ],
  "fake-ask-mail": [
    "mcp__google__send_gmail_message",
    {
      to: "kim@example.com",
      subject: "Invoice 4411",
      body: "Hi Kim,\n\nInvoice 4411 is paid: the money went out this morning.\n\nThanks",
      body_format: "plain",
    },
    "send_gmail_message",
  ],
  "fake-ask-event": [
    "mcp__google__manage_event",
    {
      action: "create",
      summary: "1:1 with Sam",
      start_time: "2026-11-16T14:00:00",
      end_time: "2026-11-16T14:30:00",
      timezone: "Pacific/Auckland",
      attendees: ["sam@example.com"],
      location: "Queen St",
      description: "Catch up on the budget.",
    },
    "manage_event",
  ],
}

const askPermissions = async (text: string) => {
  if (opt("--permission-prompt-tool") !== "stdio") return
  for (const [marker, [name, toolInput, googleTool]] of Object.entries(PERMISSION_ASKS)) {
    if (!text.includes(marker)) continue
    const [tool, ask] = [`toolu_${hex()}`, randomUUID()]
    say([{ type: "tool_use", id: tool, name, input: toolInput }])
    emit({
      type: "control_request",
      request_id: ask,
      request: { subtype: "can_use_tool", tool_name: name, input: toolInput, tool_use_id: tool, permission_suggestions: [] },
    })
    const r = await awaitResponse(ask)
    const answer = isObject(r.response) ? r.response : { behavior: "deny", message: r.error ?? "error" }
    const allowed = answer.behavior === "allow"
    let said = `permission ${name}: ${allowed ? "allow" : `deny: ${String(answer.message)}`}`
    if (allowed && name === "AskUserQuestion") said += ` ${JSON.stringify(field(answer.updatedInput, "answers") ?? null)}`
    if (allowed && answer.updatedPermissions != null) said += ` ${JSON.stringify(answer.updatedPermissions)}`
    const ran = allowed && googleTool !== undefined ? callMcp("google", googleTool, answer.updatedInput ?? toolInput) : null
    if (allowed && googleTool !== undefined) said += ` ${JSON.stringify(answer.updatedInput ?? null)}${ran === null ? "" : ` → ${ran}`}`
    if (allowed && marker === "fake-ask-sign-ins") said += ` sites=${JSON.stringify(field(answer.updatedInput, "sites") ?? null)}`
    answers.push(said)
    toolResult(tool, allowed ? (ran ?? "fake") : String(answer.message), null, !allowed)
  }
}

let rpc = 0
const callTool = async (name: string, toolArgs: unknown): Promise<{ readonly text: string; readonly error: boolean }> => {
  if (!sdkServers.includes("huntaway")) {
    answers.push(`board ${name}: no in-process board server`)
    return { text: "no in-process board server", error: true }
  }
  const [tool, ask] = [`toolu_${hex()}`, randomUUID()]
  rpc += 1
  say([{ type: "tool_use", id: tool, name: `mcp__huntaway__${name}`, input: toolArgs }])
  const message = {
    jsonrpc: "2.0",
    id: rpc,
    method: "tools/call",
    params: { name, arguments: toolArgs, _meta: { "claudecode/toolUseId": tool, progressToken: rpc } },
  }
  emit({ type: "control_request", request_id: ask, request: { subtype: "mcp_message", server_name: "huntaway", message } })
  const r = field(field(await awaitResponse(ask), "response"), "mcp_response")
  const res = field(r, "result")
  const said =
    field(r, "id") === rpc
      ? list(field(res, "content"))
          .filter(isObject)
          .map((c) => str(c.text))
          .join(" ")
      : `wrong JSON-RPC id ${JSON.stringify(field(r, "id") ?? null)}`
  answers.push(`board ${name}: ${said.split(/\s+/).filter(Boolean).join(" ").slice(0, 300)}`)
  toolResult(tool, said, null, field(res, "isError") === true)
  return { text: said, error: field(res, "isError") === true || field(r, "error") !== undefined }
}

const callBoard = async (text: string) => {
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim()
    const prefix = line.startsWith("fake-board-call ") ? "fake-board-call " : line.startsWith("fake-settings-call ") ? "fake-settings-call " : null
    if (prefix === null) continue
    const after = line.slice(prefix.length).trim()
    const space = after.search(/\s/)
    const [name, rest] = space < 0 ? [after, ""] : [after.slice(0, space), after.slice(space).trim()]
    const toolArgs = rest === "" ? {} : parse(rest)
    if (prefix === "fake-settings-call ") await callSettingsTool(name, toolArgs)
    else await callTool(name, toolArgs)
  }
}

const review = async (text: string) => {
  if (!text.startsWith("Review the work on task")) return
  const recheck = text.includes("The previous review found these serious issues")
  const fixes = text.includes("fake-review-fixes-once") ? !recheck : text.includes("fake-review-fixes")
  await callTool(
    "submit_review",
    fixes
      ? {
          verdict: "needs_fixes",
          summary: "Fake review: one thing to fix.",
          serious_issues: ["fake issue: the fake reviewer wants a fix (fake-review-fixes)"],
          minor_issues: [],
        }
      : { verdict: "pass", summary: recheck ? "Fake review: the issues are fixed." : "Fake review: looks good.", serious_issues: [], minor_issues: [] },
  )
}

const merge = async (text: string) => {
  const how = env.HUNTAWAY_FAKE_CLAUDE_MERGE ?? ""
  if (!how || !text.startsWith('The user moved this task to "Ready for merge".') || text.includes("Do not merge yet")) return
  const asked = /Merge branch `([^`]+)` into `([^`]+)`/.exec(text)
  const [branch, base] = [asked?.[1], asked?.[2]]
  if (how === "refuse" || branch === undefined || base === undefined) {
    answers.push("not merged (fake)")
    return
  }
  let merged: { readonly ok: boolean; readonly out: string }
  if (how === "pr") {
    const fakeGh = env.HUNTAWAY_FAKE_CLAUDE_GH ?? ""
    if (!fakeGh) merged = { ok: false, out: "no fake gh (HUNTAWAY_FAKE_CLAUDE_GH)" }
    else {
      const gh = spawnSync(fakeGh, ["pr", "merge", branch, "--squash"], { encoding: "utf8" })
      merged = { ok: gh.status === 0, out: `${gh.stdout ?? ""}${gh.stderr ?? ""}`.trim().slice(0, 300) }
    }
  } else {
    const remote = gitFake(["config", `branch.${base}.remote`]).out
    merged = gitFake(["push", "--quiet", "--no-verify", remote || ".", `HEAD:refs/heads/${base}`])
  }
  answers.push(merged.ok ? `merged ${branch} into ${base}` : `couldn't merge: ${merged.out}`)
  if (merged.ok && env.HUNTAWAY_TASK_ID !== undefined) await callTool("update_task", { task_id: env.HUNTAWAY_TASK_ID, status: "done" })
}

/** Calls a tool on the HTTP `settings` MCP server attached inline to the `settings` subagent in `--agents`. */
const callSettingsTool = async (name: string, toolArgs: unknown) => {
  const tool = `toolu_${hex(12)}`
  rpc += 1
  say([{ type: "tool_use", id: tool, name: `mcp__settings__${name}`, input: toolArgs }])
  const { text, isError } = await callFakeSettings(opt("--agents"), rpc, name, toolArgs)
  answers.push(`settings ${name}: ${text.split(/\s+/).filter(Boolean).join(" ").slice(0, 300)}`)
  toolResult(tool, text, null, isError)
}

const subagent = () => {
  const [call, read] = [`toolu_${hex()}`, `toolu_${hex()}`]
  say([{ type: "tool_use", id: call, name: "Task", input: { description: "Look around", prompt: "Read the README", subagent_type: "general-purpose" } }])
  sys("task_started", { task_id: `job_${call}`, tool_use_id: call, description: "Look around" })
  say([{ type: "tool_use", id: read, name: "Read", input: { file_path: "README.md" } }], call)
  toolResult(read, "# Readme", call)
  sys("task_notification", { task_id: `job_${call}`, tool_use_id: call, status: "completed" })
  toolResult(call, "It has a README.")
}

const skillFork = async () => {
  const [skill, diff] = [`toolu_${hex()}`, `toolu_${hex()}`]
  const [child, input] = [`job_${skill}`, { command: "git diff main...HEAD" }]
  say([{ type: "tool_use", id: skill, name: "Skill", input: { skill: "code-review", args: "low 139" } }])
  sys("task_started", {
    task_type: "local_agent",
    tool_use_id: skill,
    task_id: child,
    description: "/code-review",
    prompt: "Review PR 139 for correctness bugs.",
    subagent_type: "general-purpose",
  })
  userMsg([{ type: "text", text: "Review PR 139 for correctness bugs." }], skill)
  say([{ type: "tool_use", id: diff, name: "Bash", input }], skill)
  let allowed = true
  if (opt("--permission-prompt-tool") === "stdio") {
    const ask = randomUUID()
    emit({
      type: "control_request",
      request_id: ask,
      request: { subtype: "can_use_tool", tool_name: "Bash", input, tool_use_id: diff, permission_suggestions: [] },
    })
    const r = await awaitResponse(ask)
    allowed = isObject(r.response) && r.response.behavior === "allow"
  }
  toolResult(diff, allowed ? "The reviewed diff." : "denied", skill, !allowed)
  say([{ type: "text", text: "No runtime bugs found." }], skill)
  sys("task_notification", { task_id: child, tool_use_id: skill, status: "completed", summary: "/code-review" })
  toolResult(skill, 'Skill "code-review" completed (forked execution).\n\nResult:\nNo runtime bugs found.')
}

const shells = new Map<string, number>()
const shellsChanged = () =>
  sys("background_tasks_changed", { tasks: [...shells.keys()].map((id) => ({ task_id: id, task_type: "local_bash", description: "Start the dev server" })) })
const devServer = () => {
  const [call, id] = [`toolu_${hex()}`, `b${hex(8)}`]
  say([{ type: "tool_use", id: call, name: "Bash", input: { command: "pnpm dev", description: "Start the dev server", run_in_background: true } }])
  const child = spawn(process.execPath, ["-e", "require('node:net').createServer().listen(0, '127.0.0.1'); setInterval(() => {}, 1e9)"], {
    detached: true,
    stdio: "ignore",
  })
  if (child.pid !== undefined) shells.set(id, child.pid)
  child.unref()
  shellsChanged()
  sys("task_started", { task_id: id, tool_use_id: call, task_type: "local_bash", description: "Start the dev server" })
  toolResult(call, `Command running in background with ID: ${id}.`)
}
const stopShell = (id: string) => {
  const pid = shells.get(id)
  if (pid === undefined) return false
  try {
    process.kill(-pid, "SIGTERM")
  } catch {
    // Already exited.
  }
  return shells.delete(id)
}
process.on("SIGTERM", () => {
  for (const id of shells.keys()) stopShell(id)
  process.exit(143)
})

const clock = (seconds: number) => {
  const d = new Date(seconds * 1000)
  return `${d.getHours() % 12 || 12}:${String(d.getMinutes()).padStart(2, "0")}${d.getHours() < 12 ? "am" : "pm"}`
}

const turn = async (text: string) => {
  await askPermissions(text)
  await callBoard(text)
  if (isFakeQuiz(text)) answers.push(await fakeQuiz(text, callTool))
  await review(text)
  if (
    !text.startsWith("Review the work on task") &&
    !text.startsWith("Summarise the changes made") &&
    (text.includes("fake-commit") || text.includes("Fix them, then commit"))
  )
    answers.push(fakeCommit())
  await merge(text)
  if (text.trim() === "/compact") sys("compact_boundary", { compact_metadata: { trigger: "manual", pre_tokens: 1234 } })
  if (text.includes("fake-subagent")) subagent()
  if (text.includes("fake-dev-server")) devServer()
  if (text.includes("fake-skill-fork")) await skillFork()
  if (text.includes("fake-until-interrupted")) {
    for (;;) {
      const line = slept.length > 0 ? null : await stdin.line()
      if (line === "") await exitClean(0)
      const m = line === null ? slept.shift() : parse(line)
      if (!isObject(m)) continue
      if (m.type === "user") takeIn(m)
      if (m.type !== "control_request") continue
      const interrupt = field(m.request, "subtype") === "interrupt"
      ctrlResp(m.request_id, "success", { response: interrupt ? { still_queued: [] } : {} })
      if (!interrupt) continue
      userMsg([{ type: "text", text: "[Request interrupted by user]" }])
      emitResult({ subtype: "error_during_execution", is_error: true })
      return
    }
  }
  const usage = env.HUNTAWAY_FAKE_CLAUDE_USAGE || (text.includes("on-extra-usage") ? "extra" : text.includes("out-of-usage") ? "out" : "")
  const window = env.HUNTAWAY_FAKE_CLAUDE_WINDOW
  if (window && usage === "") {
    const state = beside("fake-claude-window")
    let resets = 0
    try {
      resets = Number.parseInt(readFileSync(state, "utf8"), 10) || 0
    } catch {
      resets = 0
    }
    const unifiedWindows: Json = { seven_day: { utilization: 0.3, resetsAt: Math.trunc(now() + 86400), status: "allowed" } }
    let old: number | null = null
    if (resets <= now()) {
      old = resets
      resets = Math.trunc(now() + Number(window))
      writeFileSync(state, String(resets))
    } else unifiedWindows.five_hour = { utilization: 0.01, resetsAt: resets, status: "allowed" }
    rateLimit({ status: "allowed", resetsAt: old || resets, rateLimitType: "five_hour", overageStatus: "rejected", isUsingOverage: false, unifiedWindows })
  }
  const limit = Number(env.HUNTAWAY_FAKE_CLAUDE_LIMIT ?? "7200")
  if (usage === "extra") {
    const resets = Math.trunc(now() + limit)
    rateLimit({
      status: "rejected",
      resetsAt: resets,
      rateLimitType: "five_hour",
      overageStatus: "allowed",
      isUsingOverage: true,
      unifiedWindows: { five_hour: { utilization: 1, resetsAt: resets, status: "rejected" } },
    })
  }
  if (env.HUNTAWAY_FAKE_CLAUDE_LOGIN === "out") {
    const said = "Not logged in · Please run /login"
    say([{ type: "text", text: said }], null, { id: randomUUID(), model: "<synthetic>" }, { error: "authentication_failed" })
    emitResult({ subtype: "success", is_error: true, result: said, duration_ms: 50, duration_api_ms: 0, terminal_reason: "api_error" })
    await exitClean(1)
  }
  if (usage === "out") {
    const resets = Math.trunc(now() + limit)
    const info = { status: "rejected", resetsAt: resets, rateLimitType: "five_hour", overageStatus: "rejected", isUsingOverage: false }
    rateLimit({
      ...info,
      unifiedWindows: {
        five_hour: { utilization: 1, resetsAt: resets, status: "rejected" },
        seven_day: { utilization: 0.62, resetsAt: resets + 86400, status: "allowed" },
      },
    })
    const said = `You've hit your 5-hour limit · resets ${clock(resets)}`
    say(
      [{ type: "text", text: said }],
      null,
      { id: randomUUID(), model: "<synthetic>" },
      { error: "rate_limit", api_error_status: 429, api_error: "usage_limit_reached", api_error_params: { rate_limit_info: info } },
    )
    emitResult({ subtype: "success", is_error: true, api_error_status: 429, api_error: "usage_limit_reached", result: said })
    await exitClean(0)
  }
  let reply = env.HUNTAWAY_FAKE_CLAUDE_TEXT || `Fake reply to: ${text.trim().slice(0, 200)}`
  if (text.includes("fake-a2ui")) reply = fakeA2uiReply(text)
  const clicked = /```a2ui-action\n(.*)\n```/.exec(text)?.[1]
  if (clicked !== undefined) reply = fakeA2uiDone(clicked)
  if (steered.length > 0) reply += ` (and to: ${steered.join("; ").slice(0, 200)})`
  if (answers.length > 0) reply += ` (${answers.join("; ")})`
  if (text.includes("fake-subagent")) {
    const stream = (event: Json) => emit({ type: "stream_event", session_id: session, parent_tool_use_id: null, event })
    stream({ type: "message_start", message: { id: "msg_s" } })
    stream({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } })
    for (let i = 0; i < reply.length; i += 8) {
      stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: reply.slice(i, i + 8) } })
      await sleep(Number(env.HUNTAWAY_FAKE_CLAUDE_STREAM_SLEEP ?? "0.02"))
    }
  }
  say([{ type: "text", text: reply }], null, { usage: { input_tokens: 1, output_tokens: 1 } })
  const subtype = env.HUNTAWAY_FAKE_CLAUDE_RESULT ?? "success"
  let total = Number(env.HUNTAWAY_FAKE_CLAUDE_COST ?? "0")
  if (total !== 0 && log) {
    const costs = beside("fake-claude-costs.json")
    const read = readJson(costs)
    const sessions: Record<string, number> = isObject(read) ? Object.fromEntries(Object.entries(read).map(([k, v]) => [k, Number(v) || 0])) : {}
    total += sessions[session] ?? 0
    sessions[session] = total
    writeFileSync(costs, JSON.stringify(sessions))
  }
  emitResult({
    subtype,
    is_error: subtype !== "success",
    result: reply,
    total_cost_usd: total,
    modelUsage: total !== 0 ? { [model]: { inputTokens: 1, outputTokens: 1, costUSD: total } } : {},
  })
}

await turn(prompt)
const code = Number(env.HUNTAWAY_FAKE_CLAUDE_EXIT ?? "0")
if (streamInput) {
  for (;;) {
    const line = await stdin.line()
    if (line === "") break
    const m = parse(line)
    if (!isObject(m)) continue
    if (m.type === "user") {
      steered = []
      answers = []
      emit({ ...m, isReplay: true, session_id: session })
      await turn(textOf(m))
    } else if (m.type === "control_request") {
      const id = field(m.request, "subtype") === "stop_task" ? str(field(m.request, "task_id")) : ""
      if (id !== "" && !stopShell(id)) ctrlResp(m.request_id, "error", { error: `No task ${id}` })
      else {
        ctrlResp(m.request_id, "success", { response: {} })
        if (id !== "") shellsChanged()
      }
    }
  }
  if (shells.size > 0) await new Promise<never>(() => setInterval(() => {}, 1e9))
}
await exitClean(code)
