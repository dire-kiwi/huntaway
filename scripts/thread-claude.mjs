#!/usr/bin/env node
// A stand-in `claude` that writes threads to compare the thread's screens on (HE-141, G3.2; scripts/thread-seed.sh
// starts a test server with it and makes the tasks). Claude Code's stream-json, in the shapes the recorded sessions of
// packages/testing/fixtures/threads/claude have, so the TS server's translator makes the items it makes of a real run.
// Which thread it writes is a marker in the prompt (the task's description):
//   thread-tools     thinking, a reply, a group of nine tool calls (one failed), a reply in Markdown, the turn's end
//   thread-subagent  a subagent (an Agent call, with a Read and a Bash of its own and its reply), then the reply
//   thread-running   a reply and a group of calls, the last still running: the turn goes on until it's interrupted
//   thread-long      sixty steps of a reply and four tool calls each (over 300 items: the thread loads in pages)
//   thread-streaming as thread-running, with a reply being written (streamed, not yet said) in place of its last call
// Anything else is answered with one line and a result. Plain Node, no dependencies.

import process from "node:process"

const args = process.argv.slice(2)
if (args.includes("--version")) {
  process.stdout.write("0.0.0 (thread-claude)\n")
  process.exit(0)
}
const opt = (name) => {
  const at = args.indexOf(name)
  return at >= 0 ? (args[at + 1] ?? null) : null
}
const emit = (v) => process.stdout.write(`${JSON.stringify(v)}\n`)
const session = "5e55e55e-0000-4000-8000-000000000001"
const model = opt("--model") ?? "haiku"

// Title generation: a fixed title.
const format = opt("--output-format")
if (format === "text" || format === "json") {
  if (format === "text") process.stdout.write("A thread\n")
  else emit({ type: "result", subtype: "success", is_error: false, result: "A thread", session_id: session, total_cost_usd: 0 })
  process.exit(0)
}

// stdin, a line at a time.
let buffered = ""
const lines = []
let ended = false
let wake = null
process.stdin.setEncoding("utf8")
process.stdin.on("data", (c) => {
  buffered += c
  for (let at = buffered.indexOf("\n"); at >= 0; at = buffered.indexOf("\n")) {
    lines.push(buffered.slice(0, at))
    buffered = buffered.slice(at + 1)
  }
  wake?.()
})
process.stdin.on("end", () => {
  ended = true
  wake?.()
})
/** The next line, or null at the end of input. */
const line = async () => {
  // `lines` and `ended` change as stdin's events come, which wake this.
  const waiting = () => lines.length === 0 && !ended
  while (waiting()) await new Promise((r) => (wake = r))
  return lines.shift() ?? null
}
const parse = (l) => {
  try {
    return JSON.parse(l)
  } catch {
    return null
  }
}
const textOf = (m) => {
  const c = m?.message?.content
  return Array.isArray(c) ? c.map((b) => b?.text ?? "").join("\n") : String(c ?? "")
}

/** The first user message, after answering the `initialize` ahead of it. */
async function prompt() {
  if (opt("--input-format") !== "stream-json") {
    const all = []
    for (let l = await line(); l !== null; l = await line()) all.push(l)
    return all.join("\n")
  }
  for (;;) {
    const l = await line()
    if (l === null) return ""
    const m = parse(l)
    if (m?.type === "control_request") {
      emit({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: { commands: [] } } })
      continue
    }
    if (m?.type === "user") {
      emit({ ...m, isReplay: true, session_id: session })
      return textOf(m)
    }
  }
}

let n = 0
const id = () => `toolu_${String(++n).padStart(6, "0")}`
const say = (content, parent = null) =>
  emit({ type: "assistant", session_id: session, parent_tool_use_id: parent, message: { id: `msg_${n}_${content.length}`, role: "assistant", model, content } })
const text = (t, parent = null) => say([{ type: "text", text: t }], parent)
const call = (name, input, parent = null) => {
  const tool = id()
  say([{ type: "tool_use", id: tool, name, input }], parent)
  return tool
}
const result = (tool, content, parent = null, isError = false) =>
  emit({
    type: "user",
    session_id: session,
    parent_tool_use_id: parent,
    message: { role: "user", content: [{ type: "tool_result", tool_use_id: tool, content, ...(isError ? { is_error: true } : {}) }] },
  })
const tool = (name, input, out, parent = null, isError = false) => result(call(name, input, parent), out, parent, isError)
const end = (ms, turns, cost, subtype = "success") =>
  emit({ type: "result", subtype, is_error: subtype !== "success", session_id: session, duration_ms: ms, num_turns: turns, total_cost_usd: cost, result: "" })

const CWD = process.cwd()

const REPLY = `Here's what I found, and what I changed.

## The cause

The board's **column counts** were read before the tasks loaded, so a fresh page showed \`0\` in every header until the
first change came in. The count now follows \`board.tasks\`:

\`\`\`ts
export const columnCount = (board: Board, status: Status) =>
  board.tasks.filter((t) => t.status === status && !t.archived).length
\`\`\`

## What I checked

1. The counts on a fresh page, with the demo board.
2. A task moved between columns: both counts change at once.
3. \`pnpm test\` passes, and \`pnpm check\` is clean.

- [x] Counts on load
- [x] Counts after a move
- [ ] The phone layout, which has no headers

| Column | Before | After |
| --- | ---: | ---: |
| To do | 0 | 4 |
| In progress | 0 | 2 |

> The archived tasks are left out, as the column itself leaves them out.`

function toolsThread() {
  say([
    {
      type: "thinking",
      thinking: "The counts are wrong on a fresh page. I should look at how the column headers read them, then at the board's first snapshot.",
      signature: "sig",
    },
  ])
  text("I'll look at how the column headers count their tasks.")
  tool(
    "Grep",
    { pattern: "columnCount", path: `${CWD}/apps/web/src` },
    "apps/web/src/components/board/Column.tsx:12\napps/web/src/components/board/boardHelpers.ts:40",
  )
  tool(
    "Read",
    { file_path: `${CWD}/apps/web/src/components/board/boardHelpers.ts` },
    "  38\t\n  39\t/** How many tasks a column has. */\n  40\texport const columnCount = (tasks: Task[], status: Status) => tasks.filter((t) => t.status === status).length\n",
  )
  tool("Glob", { pattern: "apps/web/src/components/board/*.test.ts" }, "apps/web/src/components/board/boardHelpers.test.ts")
  tool(
    "Bash",
    { command: "pnpm vitest run apps/web/src/components/board", description: "Run the board's tests" },
    "Error: 1 test failed\n  columnCount > leaves archived tasks out\n    expected 3 to be 2",
    null,
    true,
  )
  tool(
    "Edit",
    {
      file_path: `${CWD}/apps/web/src/components/board/boardHelpers.ts`,
      old_string: "export const columnCount = (tasks: Task[], status: Status) => tasks.filter((t) => t.status === status).length",
      new_string: "export const columnCount = (board: Board, status: Status) =>\n  board.tasks.filter((t) => t.status === status && !t.archived).length",
    },
    "The file has been updated.",
  )
  tool(
    "TodoWrite",
    {
      todos: [
        { content: "Find where the counts are read", status: "completed", activeForm: "Finding" },
        { content: "Count from the board's tasks", status: "completed", activeForm: "Counting" },
        { content: "Run the board's tests", status: "in_progress", activeForm: "Running" },
        { content: "Check the phone layout", status: "pending", activeForm: "Checking" },
      ],
    },
    "Todos have been modified successfully.",
  )
  tool(
    "Write",
    { file_path: `${CWD}/notes/counts.md`, content: "# Column counts\n\nRead from the board's tasks, archived ones left out.\n" },
    "File created successfully.",
  )
  tool("WebFetch", { url: "https://example.com/docs/columns", prompt: "How are column counts shown?" }, "Counts are shown beside each column's name.")
  tool(
    "Bash",
    { command: "pnpm vitest run apps/web/src/components/board", description: "Run the board's tests again" },
    " ✓ boardHelpers.test.ts (12 tests) 31ms\n\n Test Files  1 passed (1)\n      Tests  12 passed (12)",
  )
  text(REPLY)
  end(48_200, 9, 0.1234)
}

function subagentThread() {
  text("I'll have a subagent read the notes while I look at the tests.")
  const agent = call("Agent", {
    description: "Read the release notes",
    prompt: "Read notes/release.md and say which of its items aren't in the changelog yet.\nList them by their headings.",
    subagent_type: "general-purpose",
  })
  emit({
    type: "system",
    subtype: "task_started",
    task_id: "a1",
    tool_use_id: agent,
    description: "Read the release notes",
    subagent_type: "general-purpose",
    task_type: "local_agent",
    prompt: "Read notes/release.md and say which of its items aren't in the changelog yet.\nList them by their headings.",
    session_id: session,
  })
  tool("Read", { file_path: `${CWD}/notes/release.md` }, "1\t# Release notes\n2\t## Faster boards\n3\t## Folded turns\n", agent)
  tool("Bash", { command: "grep -n '^## ' CHANGELOG.md" }, "3:## Faster boards", agent)
  text("Only **Folded turns** isn't in the changelog yet.", agent)
  emit({
    type: "system",
    subtype: "task_notification",
    task_id: "a1",
    tool_use_id: agent,
    status: "completed",
    summary: "Only Folded turns is missing.",
    usage: { total_tokens: 1200, tool_uses: 2, duration_ms: 5000 },
    session_id: session,
  })
  result(agent, "Only **Folded turns** isn't in the changelog yet.")
  tool("Bash", { command: "pnpm test --filter changelog" }, "All 4 tests passed.")
  text("The subagent found one item missing from the changelog: **Folded turns**. I've left the changelog as it is for you to word.")
  end(21_500, 4, 0.0456)
}

async function runningThread(streaming) {
  say([{ type: "thinking", thinking: "First the failing test, then the fix.", signature: "sig" }])
  text("I'll run the tests to see what fails.")
  tool("Read", { file_path: `${CWD}/package.json` }, '{ "name": "demo" }')
  tool("Grep", { pattern: "describe\\(", path: `${CWD}/src` }, "src/a.test.ts:1")
  if (streaming) {
    // A reply being written: its text streamed, not yet said.
    const event = (e) => emit({ type: "stream_event", session_id: session, parent_tool_use_id: null, event: e })
    event({ type: "message_start", message: { id: "msg_stream" } })
    event({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } })
    for (const t of STREAMED) event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: t } })
  } else call("Bash", { command: "pnpm test --watch=false", description: "Run the tests" })
  // The turn goes on until it's interrupted, or its input ends.
  for (;;) {
    const l = await line()
    if (l === null) process.exit(0)
    const m = parse(l)
    if (m?.type !== "control_request") continue
    emit({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: {} } })
    if (m.request?.subtype === "interrupt") {
      end(1, 1, 0, "error_during_execution")
      return
    }
  }
}

const STREAMED = ["The tests ", "fail in two places.\n\n", "The first is the ", "column count; the second ", "is the header's title"]

const WORDS = ["board", "column", "task", "thread", "reply", "page", "card", "header", "count", "agent", "change", "test"]
function longThread() {
  text("I'll go through the board's modules one at a time.")
  for (let step = 1; step <= 60; step++) {
    const w = WORDS[step % WORDS.length]
    const para =
      step % 3 === 0
        ? `Step ${step}: the **${w}** module. It reads its state once and keeps it, so a change to the ${w} redraws only what shows it.\n\n- It has ${step + 2} exports\n- \`${w}.ts\` is ${step * 7} lines`
        : `Step ${step}: the ${w} module next. Its tests cover what it draws, and \`${w}Of\` is the only reader of the ${w}'s state.`
    text(para)
    tool("Read", { file_path: `${CWD}/src/${w}/${w}${step}.ts` }, `1\texport const ${w}${step} = ${step}\n`)
    tool("Grep", { pattern: `${w}${step}`, path: `${CWD}/src` }, `src/${w}/${w}${step}.ts:1`)
    tool("Bash", { command: `pnpm vitest run src/${w}/${w}${step}.test.ts` }, ` ✓ ${w}${step}.test.ts (${step} tests)`)
    tool("Edit", { file_path: `${CWD}/src/${w}/${w}${step}.ts`, old_string: `= ${step}`, new_string: `= ${step + 1}` }, "The file has been updated.")
  }
  text("All sixty modules are done. Each one's tests pass.")
  end(610_000, 241, 1.2345)
}

const p = await prompt()
emit({ type: "system", subtype: "init", session_id: session, model, cwd: CWD, tools: [] })
if (p.includes("thread-tools")) toolsThread()
else if (p.includes("thread-subagent")) subagentThread()
else if (p.includes("thread-running")) await runningThread(false)
else if (p.includes("thread-streaming")) await runningThread(true)
else if (p.includes("thread-long")) longThread()
else {
  text(`Replied to: ${p.trim().slice(0, 80)}`)
  end(1000, 1, 0)
}
// As Claude Code with stream-json input: it waits for more until its input ends, answering each message with a line.
if (opt("--input-format") === "stream-json") {
  for (let l = await line(); l !== null; l = await line()) {
    const m = parse(l)
    if (m?.type === "control_request") emit({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: {} } })
    else if (m?.type === "user") {
      emit({ ...m, isReplay: true, session_id: session })
      text(`Replied to: ${textOf(m).trim().slice(0, 80)}`)
      end(1000, 1, 0)
    }
  }
}
process.stdout.write("", () => process.exit(0))
