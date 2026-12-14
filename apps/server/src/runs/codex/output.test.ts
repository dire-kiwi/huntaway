import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Option } from "effect"
import { RunId } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import { TaskDocuments } from "../../docs/TaskDocuments.ts"
import { Permissions } from "../../permissions/Permissions.ts"
import { toJson } from "../../platform/columns.ts"
import { Db } from "../../platform/Db.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { ThreadReaders } from "../../threads/ThreadReaders.ts"
import { Threads } from "../../threads/Threads.ts"
import { AT, boardTest, output as feed } from "../tests/helpers.ts"

const agentWith = (file: string, content: string) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent()
    yield* (yield* FileSystem.FileSystem).writeFileString(`${agent.dir}/${file}`, content).pipe(Effect.orDie)
    return agent
  })
const codexAgent = agentWith("codex.json", '{"cwd":"/","approval_policy":"untrusted","approvals_reviewer":"user","sandbox":"read-only"}')
const acpAgent = agentWith("acp.json", '{"cwd":"/","program":"agy","args":["acp"]}')

const t = { threadId: "th1" }
const started = { method: "thread/started", params: { thread: { id: "th1" } } }
const turnStart = { method: "turn/started", params: { ...t, turn: { id: "turn1" } } }
const turnEnd = (status = "completed") => ({ method: "turn/completed", params: { ...t, turn: { id: "turn1", status } } })
const said = (id: string, text: string) => ({ method: "item/completed", params: { ...t, item: { type: "agentMessage", id, text } } })
const acpPerm = (id: number, itemId: string, tool: string, title: string, more: Record<string, unknown> = {}) => ({
  id,
  method: "acp/requestPermission",
  params: { ...t, itemId, tool, title, input: {}, ...more },
})

describe("a Codex run's output", () => {
  boardTest("its session and turn go on the task and run, its items in the thread, and its turn's end closes the input", function* () {
    const agent = yield* codexAgent
    yield* feed(agent, [started, turnStart, said("m1", "Built."), turnEnd()])
    const [task, row] = [yield* (yield* TaskRepo).get(agent.run.task_id), yield* agent.row]
    assert.deepStrictEqual(
      [task?.session_id, row.session_id, row.agent_at, row.saw_result, row.between_turns, row.result_error],
      ["th1", "th1", "turn1", true, true, null],
    )
    const stored = yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie)
    assert.deepStrictEqual(
      stored.entries.map((e) => e.item.type),
      ["assistant_message", "turn_result"],
    )
    assert.deepStrictEqual([yield* (yield* ThreadReaders).lastAssistantText(agent.run.task_id), yield* agent.inputClosed], ["Built.", true])
  })

  boardTest("a line read again (its offset not saved) adds nothing more", function* () {
    const agent = yield* codexAgent
    yield* feed(agent, [started, said("m1", "Once.")])
    yield* feed(agent, [said("m1", "Once.")])
    const stored = yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie)
    assert.deepStrictEqual(
      stored.entries.map((e) => e.item.id),
      ["m1"],
    )
  })

  boardTest("an approval on the output is a prompt, answered on the input as Codex takes it", function* () {
    const [permissions, agent] = [yield* Permissions, yield* codexAgent]
    yield* feed(agent, [
      started,
      turnStart,
      { method: "item/started", params: { ...t, item: { type: "commandExecution", id: "c1", command: "/bin/bash -lc 'make'" } } },
      { id: 10, method: "item/commandExecution/requestApproval", params: { ...t, itemId: "c1", command: "/bin/bash -lc 'make'", cwd: "/w" } },
    ])
    const call = `stdio:${agent.run.id}:codex:10`
    const id = yield* permissions.asking(call)
    assert.deepStrictEqual(
      (yield* permissions.pending({ task: agent.run.task_id })).map((p) => [p.tool_name, p.input]),
      [["Bash", { command: "make", cwd: "/w" }]],
    )
    yield* permissions.answer(id, { decision: "allow" }, "user")
    yield* permissions.settled(call)
    assert.deepStrictEqual(yield* agent.input, [{ type: "codex_response", id: 10, result: { decision: "accept" } }])
    const stored = yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie)
    assert.deepStrictEqual(
      stored.requests.map((r) => [r.type, r.tool_call_id, r.resolution?.outcome]),
      [["permission", "c1", "allow"]],
    )
  })

  boardTest("Codex's questions are the request_user_input prompt, answered by question id", function* () {
    const [permissions, agent] = [yield* Permissions, yield* codexAgent]
    yield* feed(agent, [
      started,
      {
        id: "q",
        method: "item/tool/requestUserInput",
        params: {
          ...t,
          itemId: "i1",
          questions: [{ id: "colour", header: "Colour", question: "Which colour?", options: [{ label: "Red" }, { label: "Blue" }] }],
        },
      },
    ])
    const call = `stdio:${agent.run.id}:codex:"q"`
    yield* permissions.answer(yield* permissions.asking(call), { decision: "allow", answers: [["Blue"]] }, "user")
    yield* permissions.settled(call)
    assert.deepStrictEqual(yield* agent.input, [{ type: "codex_response", id: "q", result: { answers: { colour: { answers: ["Blue"] } } } }])
  })

  boardTest("a request Codex stops waiting for expires its prompt, unanswered", function* () {
    const [permissions, agent] = [yield* Permissions, yield* codexAgent]
    yield* feed(agent, [started, { id: 11, method: "item/fileChange/requestApproval", params: { ...t, itemId: "f1" } }])
    const call = `stdio:${agent.run.id}:codex:11`
    yield* permissions.asking(call)
    yield* feed(agent, [{ method: "serverRequest/resolved", params: { ...t, requestId: 11 } }])
    yield* permissions.settled(call)
    assert.deepStrictEqual([yield* permissions.pending({ task: agent.run.task_id }), yield* agent.input], [[], []])
  })

  boardTest("the board's tools are dynamic tools called through its dispatch; another namespace's has no tool", function* () {
    const agent = yield* codexAgent
    yield* feed(agent, [started, { id: 12, method: "item/tool/call", params: { ...t, callId: "d0", namespace: "other", tool: "x", arguments: {} } }])
    assert.deepStrictEqual(yield* agent.input, [
      { type: "codex_response", id: 12, result: { contentItems: [{ type: "inputText", text: "There's no tool other.x." }], success: false } },
    ])
  })

  boardTest("a subagent that ends ends the wait for it", function* () {
    const [agent, tasks] = [yield* codexAgent, yield* TaskRepo]
    yield* feed(agent, [started, { method: "thread/started", params: { thread: { id: "child", parentThreadId: "th1", preview: "Look into it" } } }])
    yield* tasks.write(
      agent.run.task_id,
      { agent_wait: { reason: null, since: AT, until: AT, tasks: [], call_id: "w1", run_id: RunId.make(agent.run.id) } },
      AT,
    )
    yield* feed(agent, [{ method: "turn/completed", params: { threadId: "child", turn: { id: "ct", status: "failed", error: { message: "It broke" } } } }])
    const wait = (yield* tasks.get(agent.run.task_id))?.agent_wait
    assert.deepStrictEqual(Option.fromNullishOr(wait?.subagent_finished).pipe(Option.getOrNull), {
      status: "failed",
      summary: "It broke",
      task_id: null,
      tool_use_id: "codex-agent-child",
    })
  })

  boardTest("HE-122: a Codex edit of the task's document file isn't kept, during its turn or at its end", function* () {
    const [documents, fs, agent, { sql }] = [yield* TaskDocuments, yield* FileSystem.FileSystem, yield* codexAgent, yield* Db]
    yield* sql`UPDATE tasks SET labels = '["plan"]' WHERE id = ${agent.run.task_id}`.pipe(Effect.orDie)
    const file = `${documents.folder(agent.run.task_id)}/plan.html`
    yield* fs.makeDirectory(documents.folder(agent.run.task_id), { recursive: true }).pipe(Effect.orDie)
    yield* fs.writeFileString(file, "<h1>Plan</h1>").pipe(Effect.orDie)
    const item = { type: "fileChange", id: "f1", status: "completed", changes: [{ path: file, kind: { type: "add" }, diff: "+<h1>Plan</h1>" }] }
    yield* feed(agent, [started, turnStart, { method: "item/completed", params: { ...t, item } }])
    const kept = Effect.map(documents.get(agent.run.task_id).pipe(Effect.orDie), (d) => [d.content, d.versions.length])
    assert.deepStrictEqual(yield* kept, [null, 0])
    yield* feed(agent, [turnEnd()])
    assert.deepStrictEqual([yield* kept, (yield* (yield* TaskRepo).get(agent.run.task_id))?.document_at ?? null], [[null, 0], null])
  })
})

describe("an ACP agent's run's output", () => {
  boardTest("goes to the Codex handler: its session, its reply, and a tool's permission asked and answered on its input", function* () {
    const [permissions, agent] = [yield* Permissions, yield* acpAgent]
    yield* feed(agent, [started, turnStart, acpPerm(3, "tc1", "fetch", "Fetch https://x", { input: { url: "https://x" } })])
    const call = `stdio:${agent.run.id}:codex:3`
    const id = yield* permissions.asking(call)
    assert.deepStrictEqual(
      (yield* permissions.pending({ task: agent.run.task_id })).map((p) => [p.tool_name, p.input]),
      [["WebFetch", { url: "https://x", description: "Fetch https://x" }]],
    )
    yield* permissions.answer(id, { decision: "deny" }, "user")
    yield* permissions.settled(call)
    assert.deepStrictEqual(yield* agent.input, [{ type: "codex_response", id: 3, result: { decision: "decline" } }])
    yield* feed(agent, [said("m1", "Couldn't fetch it."), turnEnd()])
    assert.deepStrictEqual(
      [
        (yield* (yield* TaskRepo).get(agent.run.task_id))?.session_id,
        yield* (yield* ThreadReaders).lastAssistantText(agent.run.task_id),
        yield* agent.inputClosed,
      ],
      ["th1", "Couldn't fetch it.", true],
    )
  })

  boardTest("auto-approves pre-approved inbuilt MCP tools in acp.json while still asking for non-approved or unnamed ones", function* () {
    const permissions = yield* Permissions
    const agent = yield* agentWith(
      "acp.json",
      yield* toJson({
        cwd: "/",
        program: "agy",
        args: ["acp"],
        session_id: null,
        model: null,
        effort: null,
        mode: "auto",
        system_prompt: "",
        input: true,
        requests_on_output: true,
        mcp_servers: [],
        approved_mcp: { docs: ["list_documents"], gh: ["pr_view"] },
      }),
    )
    yield* feed(agent, [
      started,
      turnStart,
      acpPerm(1, "tc1", "mcp__docs__list_documents", "Run mcp_docs_list_documents", { server: "docs", server_tool: "list_documents", server_named: true }),
      acpPerm(2, "tc2", "mcp__gh__pr_view", "Run mcp_gh_pr_view", { input: { pr: "1" }, server: "gh", server_tool: "pr_view", server_named: true }),
      acpPerm(3, "tc3", "mcp__gh__pr_create", "Run mcp_gh_pr_create", { server: "gh", server_tool: "pr_create", server_named: true }),
      acpPerm(4, "tc4", "mcp__gh__pr_view", "Run pr_view", { server: "gh", server_tool: "pr_view", server_named: false }),
    ])
    for (const n of [1, 2]) yield* permissions.settled(`stdio:${agent.run.id}:codex:${n}`)
    const [id3, id4] = [yield* permissions.asking(`stdio:${agent.run.id}:codex:3`), yield* permissions.asking(`stdio:${agent.run.id}:codex:4`)]
    assert.deepStrictEqual(yield* agent.input, [
      { type: "codex_response", id: 1, result: { decision: "accept" } },
      { type: "codex_response", id: 2, result: { decision: "accept" } },
    ])
    for (const [id, n] of [
      [id3, 3],
      [id4, 4],
    ] as const) {
      yield* permissions.answer(id, { decision: "deny" }, "user")
      yield* permissions.settled(`stdio:${agent.run.id}:codex:${n}`)
    }
  })
})
