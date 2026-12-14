import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { CallId } from "@huntaway/contracts"
import { fakeAgent, fakeGitHub, fakePull, git, gitRepo, TestBoard } from "@huntaway/testing"
import type { FakeAgent, FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { GH_READ_ONLY, GH_WRITES } from "../../agents/claude/access.ts"
import { MergeGate, openGate } from "../../merge/MergeGate.ts"
import { ProfileRepo } from "../../profiles/ProfileRepo.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { callResult } from "../jsonrpc.ts"
import { GH_INSTRUCTIONS, McpServers } from "../McpServers.ts"
import type { McpCaller } from "../tool.ts"
import { ToolCalls } from "../ToolCalls.ts"
import { ghTools } from "./gh.ts"
import { deep, eq, inc } from "./tests/board.ts"

const withBoard = <A, E, R>(state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, R>) =>
  Effect.flatMap(fakeGitHub(state), (fake) => body(fake).pipe(Effect.provide(TestBoard({ ghBin: fake.bin })))).pipe(Effect.provide(NodeServices.layer))
const runningIn = (cwd: string, account: string | null) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent()
    yield* (yield* RunDir).writeMcpRun(agent.run.id, { cwd, github_account: account, review: false, in_process: true, desktop: false }).pipe(Effect.orDie)
    return agent
  })
const ghCall = (agent: FakeAgent, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    return yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: agent.run.id, server: "gh", tool, args }), "gh")
  })
const Said = Schema.Struct({ content: Schema.Array(Schema.Struct({ type: Schema.String, text: Schema.String })), isError: Schema.optional(Schema.Boolean) })
const said = (result: unknown): readonly [string, boolean] =>
  Schema.is(Said)(result) ? [result.content.map((c) => c.text).join(""), result.isError === true] : assert.fail("not a tool's result")
const Listed = Schema.Array(
  Schema.Struct({
    name: Schema.String,
    inputSchema: Schema.Struct({
      type: Schema.String,
      properties: Schema.Record(Schema.String, Schema.Unknown),
      required: Schema.optional(Schema.Array(Schema.String)),
    }),
    annotations: Schema.Struct({ readOnlyHint: Schema.Boolean }),
  }),
)

describe("the gh server", () => {
  it.effect("lists its 17 tools, runs gh as the run's account once per call id, and checks the merge gate", () =>
    withBoard(
      {
        accounts: [
          { host: "github.com", login: "me", token: "tok-me" },
          { host: "github.com", login: "other", token: "tok-other", active: true },
        ],
        repos: { "o/r": { pulls: [fakePull({ number: 4, head: "feature", title: "Add it" }), fakePull({ number: 1, head: "x" })] } },
      },
      (fake) =>
        Effect.gen(function* () {
          const servers = yield* McpServers
          const listed = yield* Schema.decodeUnknownEffect(Listed)(yield* servers.tools("gh", "thread")).pipe(Effect.orDie)
          deep(listed.map((t) => t.name).toSorted(), [...GH_READ_ONLY, ...GH_WRITES].toSorted())
          for (const t of listed) {
            deep([t.annotations.readOnlyHint, t.inputSchema.type], [GH_READ_ONLY.includes(t.name), "object"], t.name)
            assert.isTrue("repo" in t.inputSchema.properties && "dir" in t.inputSchema.properties, t.name)
          }
          const req = Object.fromEntries(listed.map((t) => [t.name, [...(t.inputSchema.required ?? [])].toSorted()]))
          deep([req["issue_comment"], req["pr_comment"], req["api"], req["pr_view"]], [["body", "issue"], ["body"], ["endpoint"], []])
          eq((yield* servers.tools("gh", "review")).length, 17)
          const init = servers.initializeResult("gh", "2025-06-18", "me")
          deep(
            [init["serverInfo"], init["instructions"], servers.initializeResult("gh", "2025-06-18")["instructions"]],
            [{ name: "huntaway-gh", version: "0.1.0" }, `${GH_INSTRUCTIONS} They act as the GitHub account me.`, GH_INSTRUCTIONS],
          )

          const repo = yield* gitRepo
          yield* git(repo, ["remote", "add", "origin", "https://github.com/o/r.git"])
          const agent = yield* runningIn(repo, "me")
          const [text, failed] = said(yield* ghCall(agent, "pr_view", { pr: "4" }))
          assert.isFalse(failed, text)
          inc(text, '"title": "Add it"')
          const view = (yield* fake.calls).find((c) => c.args[0] === "pr" && c.args[1] === "view" && !c.args.includes("--help"))
          deep([view?.as, view?.cwd, view?.repo], ["me", repo, null])
          deep(view?.args, [
            "pr",
            "view",
            "4",
            "--json=number,title,state,isDraft,url,author,headRefName,baseRefName,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,body",
          ])

          const [missing, missingFailed] = said(yield* ghCall(agent, "pr_view", { pr: "99", repo: "o/r" }))
          assert.isTrue(missingFailed && missing.includes("Could not resolve to a PullRequest") && missing.includes("(gh exited with exit status: 1)"), missing)
          const [refused, refusedFailed] = said(yield* ghCall(agent, "gh", { args: ["auth", "token"] }))
          assert.isTrue(refusedFailed && refused.startsWith("Error: gh auth isn't available to agents"), refused)
          inc(said(yield* ghCall(agent, "pr_view", { nope: 1 }))[0], `pr_view has no argument "nope"; its arguments are comments, dir, pr, repo`)
          assert.isFalse(said(yield* ghCall(agent, "pr_view", { pr: "4", comments: null }))[1])

          const toolCalls = yield* ToolCalls
          const comment = {
            call_id: CallId.make("comment-1"),
            run: agent.run.id,
            server: "gh",
            tool: "pr_comment",
            args: { pr: "4", body: "Looks good" },
          } as const
          yield* toolCalls.call(comment)
          yield* toolCalls.call(comment)
          deep(
            (yield* fake.pull("o/r", 4))?.comments?.map((c) => [c.author, c.body]),
            [["me", "Looks good"]],
          )

          const callsBefore = (yield* fake.calls).length
          const agent2 = yield* runningIn("/tmp", null)
          const task = (yield* (yield* TaskRepo).get(agent2.run.task_id)) ?? assert.fail("no task")
          const profile = Option.getOrThrow(yield* (yield* ProfileRepo).get(task.profile_id))
          const caller: McpCaller = {
            call_id: CallId.make("c1"),
            server: "gh",
            run: agent2.run,
            task,
            profile,
            mode: "default",
            hops: 0,
            unlimited_hops: false,
          }
          const asked: Array<string> = []
          const tools = yield* ghTools.pipe(
            Effect.provideService(
              MergeGate,
              MergeGate.of({
                ...openGate(),
                blocked: (id) => {
                  asked.push(id)
                  return Effect.succeed("Merging is disabled: the user hasn't approved this merge")
                },
              }),
            ),
          )
          const merge = tools.find((t) => t.tool.name === "pr_merge") ?? assert.fail("no pr_merge")
          const out = yield* merge.run({ pr: "1", repo: "o/r" }, caller)
          deep(
            [out, asked, (yield* fake.calls).length, (yield* fake.pull("o/r", 1))?.state],
            [{ content: [{ type: "text", text: "Merging is disabled: the user hasn't approved this merge" }], isError: true }, [task.id], callsBefore, "OPEN"],
          )
        }),
    ),
  )
})
