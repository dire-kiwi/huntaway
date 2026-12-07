import { assert, describe, it } from "@effect/vitest"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, FileSystem, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { AttachmentId, CallId, ProjectId } from "@huntaway/contracts"
import { generatedImage } from "@huntaway/shared"
import { fakeAgent, tempDir, TestBoard } from "@huntaway/testing"
import { callResult } from "../mcp/jsonrpc.ts"
import { McpServers } from "../mcp/McpServers.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { setTask, task } from "../mcp/tools/tests/board.ts"
import { caller, since } from "../mcp/tools/tests/calls.ts"
import type { Caller } from "../mcp/tools/tests/calls.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Images } from "./Images.ts"

// HE-148: the `images` server on the whole board, as a run calls it. Antigravity is a stand-in launcher: a shell script
// in `huntaway acp-run`'s place that records what it was given, writes an image where Antigravity keeps a session's, and
// prints the turn as the adapter does. Nothing reaches a real account.

/** The launcher: `how` is what the turn comes to. */
const launcher = (dir: string, how: "image" | "nothing" | "signed-out" | "text-file") =>
  `#!/bin/sh
{ echo "home=$GEMINI_HOME"; cat "$2"; echo; cat; echo; } >> ${dir}/seen
${how === "signed-out" ? "exit 3" : ""}
brain=${dir}/.gemini/antigravity-cli/brain/s-1
mkdir -p "$brain"
${how === "image" ? `printf '\\377\\330\\377\\340jpeg' > "$brain/barn_1.jpg"` : ""}
${how === "text-file" ? `echo "not an image" > "$brain/barn_1.jpg"` : ""}
echo '{"method":"thread/started","params":{"thread":{"id":"s-1"}}}'
echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"I would rather not."}}}'
echo '{"method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}}'
`

/** The board on a host whose Antigravity does `how`; `cli` false: the host has no `agy` of its own. */
const withAntigravity = <A, E, R>(
  body: (dir: string) => Effect.Effect<A, E, R>,
  { how = "image", cli = true }: { readonly how?: Parameters<typeof launcher>[1]; readonly cli?: boolean } = {},
) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    yield* fs.writeFileString(`${dir}/huntaway`, launcher(dir, how))
    yield* fs.chmod(`${dir}/huntaway`, 0o755)
    if (cli) yield* fs.writeFileString(`${dir}/agy`, "")
    return yield* body(dir).pipe(Effect.scoped, Effect.provide(TestBoard({ exe: `${dir}/huntaway`, home: dir, antigravityBin: `${dir}/agy` })))
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer))

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })

const call = (c: Pick<Caller, "agent">, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const result = yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: c.agent.run.id, server: "images", tool, args }), "images")
    if (!Schema.is(Said)(result)) return assert.fail("not a tool's result")
    const text = result.content
      .filter(Schema.is(TextPart))
      .map((p) => p.text)
      .join("\n")
    return { text, error: result.isError === true, images: result.content.filter(Schema.is(ImagePart)).map((p) => p.mimeType) }
  })

const BARN = { title: "Red barn!", prompt: "a red barn at dusk" }

/** The id of the image a `generate_image` call made. */
const made = (c: Pick<Caller, "agent">, args: object = {}) =>
  Effect.map(call(c, "generate_image", { ...BARN, ...args }), (said) => {
    assert.isFalse(said.error, said.text)
    return AttachmentId.make(generatedImage(said.text)?.id ?? assert.fail(`no image in: ${said.text}`))
  })

const projectOf = (c: Caller) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (r) => r.get(c.task)),
    (t) => t?.project_id ?? assert.fail("no project"),
  )

describe("images", () => {
  it.live("a profile of Claude's alone generates one with the host's Antigravity: in the gallery, attached, and a copy for the agent", () =>
    withAntigravity((dir) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const c = yield* caller("ivan", "Board")
        const project = yield* projectOf(c)
        assert.deepStrictEqual(yield* (yield* McpServers).defined, [
          { name: "images", preApproved: true, tools: ["generate_image", "list_images", "get_image", "attach_image"] },
        ])
        const events = yield* since
        const said = yield* call(c, "generate_image", { ...BARN, aspect_ratio: "16:9" })
        assert.isFalse(said.error, said.text)
        assert.deepStrictEqual(said.images, ["image/jpeg"])
        assert.include(said.text, "attached to your task")
        const file = generatedImage(said.text) ?? assert.fail(said.text)
        assert.strictEqual(file.name, "red-barn.jpg")
        const copy = /A copy you can use: (.*)/.exec(said.text)?.[1] ?? assert.fail(said.text)
        assert.strictEqual((yield* fs.readFile(copy)).length, 8)
        assert.deepStrictEqual(
          (yield* events.seen).filter((e) => e["type"] === "images"),
          [{ type: "images", project_id: project }],
        )

        const images = yield* Images
        const gallery = yield* images.list(project)
        assert.deepStrictEqual(
          gallery.map((i) => [i.id, i.task_id, i.attached, i.title, i.prompt, i.aspect_ratio, i.name, i.size]),
          [[file.id, c.task, true, "Red barn!", BARN.prompt, "16:9", "red-barn.jpg", 8]],
        )
        assert.deepStrictEqual(yield* images.ofTask(c.task), gallery)

        // What Antigravity was given: its own command line and account, no servers, nobody to ask.
        const seen = yield* fs.readFileString(`${dir}/seen`)
        assert.include(seen, "home=\n")
        assert.include(seen, `"program":"${dir}/agy","args":["acp"]`)
        assert.include(seen, '"input":false')
        assert.include(seen, '"mcp_servers":[]')
        assert.include(seen, "Aspect ratio: 16:9.")
        assert.include(seen, BARN.prompt)
      }),
    ),
  )

  it.live("uses the profile's Antigravity account when it has one, without the host's", () =>
    withAntigravity(
      (dir) =>
        Effect.gen(function* () {
          const c = yield* caller("ivan", "Board")
          const servers = yield* McpServers
          assert.deepStrictEqual(yield* servers.defined, [], "no account, no server")
          assert.include((yield* call(c, "generate_image", BARN)).text, "images")
          const configs = yield* AgentConfigs
          const other = yield* configs.create({ name: "other", agent: "acp", command: "my-agent --acp" })
          const agy = yield* configs.create({ name: "agy", agent: "acp", config_dir: `${dir}/work` })
          yield* (yield* Profiles).update(c.profile.id, { claude_config_ids: [other.id, agy.id] })
          assert.strictEqual((yield* servers.defined).length, 1)
          yield* made(c)
          const seen = yield* (yield* FileSystem.FileSystem).readFileString(`${dir}/seen`)
          assert.include(seen, `home=${dir}/work\n`)
          assert.include(seen, '"program":"agy"')
        }),
      { cli: false },
    ),
  )

  it.live("a draft stays off the task until it's attached, by its own task only; another task of the project sees it", () =>
    withAntigravity(() =>
      Effect.gen(function* () {
        const c = yield* caller("ivan", "Board")
        const project = yield* Effect.flatMap(Projects, (p) => Effect.flatMap(projectOf(c), p.get))
        const images = yield* Images
        assert.include((yield* call(c, "list_images", {})).text, "no images yet")
        const id = yield* made(c, { attach: false })
        assert.deepStrictEqual(yield* images.ofTask(c.task), [])
        assert.include((yield* call(c, "list_images", {})).text, "by your task, not attached")

        const second = { agent: yield* fakeAgent({ task: (yield* task(project, "another")).id }) }
        assert.include((yield* call(second, "list_images", {})).text, id)
        assert.deepStrictEqual((yield* call(second, "get_image", { id })).images, ["image/jpeg"])
        assert.include((yield* call(second, "attach_image", { id })).text, "only to the task that generated it")

        assert.include((yield* call(c, "attach_image", { id })).text, "attached to your task")
        assert.strictEqual((yield* images.ofTask(c.task)).length, 1)
        assert.include((yield* call(c, "attach_image", { id, attached: false })).text, "off your task")
        assert.deepStrictEqual(yield* images.ofTask(c.task), [])
        assert.strictEqual((yield* images.list(project.id)).length, 1)
      }),
    ),
  )

  it.live("another project's gallery is its own, and a review or a thread in no project has none", () =>
    withAntigravity(() =>
      Effect.gen(function* () {
        const c = yield* caller("ivan", "Board")
        const id = yield* made(c)
        const stranger = yield* caller("ann", "Other")
        assert.include((yield* call(stranger, "get_image", { id })).text, "no image")
        assert.include((yield* call(stranger, "attach_image", { id })).text, "no image")
        const alone = yield* caller("bob")
        assert.isTrue((yield* call(alone, "generate_image", BARN)).error)
        yield* setTask(c.task, { kind: "review" })
        assert.isTrue((yield* call(c, "generate_image", BARN)).error)
        assert.strictEqual((yield* (yield* Images).list(yield* projectOf(c))).length, 1)
      }),
    ),
  )

  it.live("the gallery keeps a deleted task's images and their files; removing one lets its file go", () =>
    withAntigravity(() =>
      Effect.gen(function* () {
        const c = yield* caller("ivan", "Board")
        const project = yield* projectOf(c)
        const images = yield* Images
        const attachments = yield* Attachments
        const id = yield* made(c)
        const sql = yield* SqlClient.SqlClient
        yield* sql`DELETE FROM tasks WHERE id = ${c.task}`
        assert.deepStrictEqual(
          (yield* images.list(project)).map((i) => [i.id, i.task_id]),
          [[id, null]],
        )
        assert.isTrue((yield* attachments.referenced).has(id))
        yield* images.remove(id)
        assert.deepStrictEqual(yield* images.list(project), [])
        assert.isFalse((yield* attachments.referenced).has(id))
        assert.strictEqual((yield* Effect.flip(images.remove(id)))._tag, "ImageNotFound")
        assert.deepStrictEqual(yield* images.list(ProjectId.make("none")), [])
      }),
    ),
  )

  for (const [how, says] of [
    ["signed-out", "sign in"],
    ["nothing", "made no image. It said: I would rather not."],
    ["text-file", "isn't an image"],
  ] as const)
    it.live(`says why there's no image: ${how}`, () =>
      withAntigravity(
        () =>
          Effect.gen(function* () {
            const c = yield* caller("ivan", "Board")
            const said = yield* call(c, "generate_image", BARN)
            assert.isTrue(said.error)
            assert.include(said.text, says)
            assert.deepStrictEqual(yield* (yield* Images).list(yield* projectOf(c)), [])
          }),
        { how },
      ),
    )
})
