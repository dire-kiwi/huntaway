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
import { HostSettings } from "../settings/HostSettings.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { Images } from "./Images.ts"

// HE-148: the `images` server on the whole board, as a run calls it. Antigravity is a stand-in launcher: a shell script
// in `huntaway acp-run`'s place that records what it was given, writes an image where Antigravity keeps a session's, and
// prints the turn as the adapter does. Nothing reaches a real account.

/** The launcher: `how` is what the turn comes to. */
const launcher = (dir: string, how: "image" | "nothing" | "signed-out" | "text-file") =>
  `#!/bin/sh
turn_dir=$(dirname "$2")
staged=
for f in "$turn_dir"/source.*; do
  [ -f "$f" ] && staged="$(basename "$f"):$(wc -c < "$f" | tr -d ' ')"
done
{ echo "home=$GEMINI_HOME"; echo "staged=$staged"; cat "$2"; echo; cat; echo; } >> ${dir}/seen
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

/** A fake `codex` binary answering `codex app-server` JSON-RPC for GPT Image tests (HE-167). */
const fakeCodex = (
  dir: string,
  how: "image" | "saved-path" | "nothing" | "signed-out" | "no-capability" | "usage-limit" | "text-file" = "image",
) => `#!/usr/bin/env node
const readline = require("node:readline");
const fs = require("node:fs");
const path = require("node:path");
const logPath = "${dir}/codex-seen.jsonl";
const how = "${how}";
const send = (m) => process.stdout.write(JSON.stringify(m) + "\\n");
const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d]);
const record = (entry) => fs.appendFileSync(logPath, JSON.stringify({ codexHome: process.env.CODEX_HOME ?? "", ...entry }) + "\\n");

const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  record({ method: msg.method, params: msg.params });
  if (msg.method === "initialize") return send({ id: msg.id, result: { userAgent: "fake-codex" } });
  if (msg.method === "initialized") return;
  if (msg.method === "account/read") {
    return send({ id: msg.id, result: how === "signed-out" ? { account: null, requiresOpenaiAuth: true } : { account: { type: "chatgpt" }, requiresOpenaiAuth: true } });
  }
  if (msg.method === "modelProvider/capabilities/read") {
    return send({ id: msg.id, result: { imageGeneration: how !== "no-capability", webSearch: true } });
  }
  if (msg.method === "config/read") {
    return send({ id: msg.id, result: { config: { mcp_servers: { extra: { command: "x" } } } } });
  }
  if (msg.method === "thread/start") {
    return send({ id: msg.id, result: { thread: { id: "codex-th-1" }, model: "gpt-test" } });
  }
  if (msg.method === "turn/start") {
    const input = Array.isArray(msg.params?.input) ? msg.params.input : [];
    const localImg = input.find((p) => p && p.type === "localImage");
    if (localImg && typeof localImg.path === "string" && fs.existsSync(localImg.path)) {
      record({ staged: path.basename(localImg.path) + ":" + fs.statSync(localImg.path).size });
    }
    send({ id: msg.id, result: { turn: { id: "turn-1" } } });
    if (how === "image") {
      send({
        method: "item/completed",
        params: {
          threadId: "codex-th-1",
          item: { type: "imageGeneration", id: "ig-1", status: "completed", result: png.toString("base64"), failure: null },
        },
      });
    } else if (how === "saved-path") {
      const saved = path.join("${dir}", "codex-saved.png");
      fs.writeFileSync(saved, png);
      send({
        method: "item/completed",
        params: {
          threadId: "codex-th-1",
          item: { type: "imageGeneration", id: "ig-1", status: "completed", fileId: "f-1", savedPath: saved, failure: null },
        },
      });
    } else if (how === "text-file") {
      send({
        method: "item/completed",
        params: {
          threadId: "codex-th-1",
          item: { type: "imageGeneration", id: "ig-1", status: "completed", result: Buffer.from("not an image").toString("base64"), failure: null },
        },
      });
    } else if (how === "usage-limit") {
      send({
        method: "item/completed",
        params: {
          threadId: "codex-th-1",
          item: { type: "imageGeneration", id: "ig-1", status: "failed", result: "", failure: { type: "usageLimitExceeded", limitId: "img", resetsAt: null } },
        },
      });
    } else if (how === "nothing") {
      send({
        method: "item/completed",
        params: { threadId: "codex-th-1", item: { type: "agentMessage", text: "I cannot draw that." } },
      });
    }
    send({ method: "turn/completed", params: { threadId: "codex-th-1", turn: { id: "turn-1", status: "completed" } } });
  }
});
`

/** The board on a host whose fake Codex does `codexHow`, optionally alongside Antigravity. */
const withGenerators = <A, E, R>(
  body: (dir: string) => Effect.Effect<A, E, R>,
  {
    antigravity = false,
    codex = true,
    codexHow = "image",
  }: { readonly antigravity?: boolean; readonly codex?: boolean; readonly codexHow?: Parameters<typeof fakeCodex>[1] } = {},
) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    if (antigravity) {
      yield* fs.writeFileString(`${dir}/huntaway`, launcher(dir, "image"))
      yield* fs.chmod(`${dir}/huntaway`, 0o755)
      yield* fs.writeFileString(`${dir}/agy`, "")
    }
    if (codex) {
      yield* fs.writeFileString(`${dir}/codex`, fakeCodex(dir, codexHow))
      yield* fs.chmod(`${dir}/codex`, 0o755)
    }
    return yield* body(dir).pipe(
      Effect.scoped,
      Effect.provide(
        TestBoard({
          home: dir,
          ...(antigravity ? { exe: `${dir}/huntaway`, antigravityBin: `${dir}/agy` } : {}),
          ...(codex ? { codexBin: `${dir}/codex` } : {}),
        }),
      ),
    )
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer))

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const InitAnswer = Schema.Struct({ result: Schema.Struct({ instructions: Schema.String }) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })

const serverInstructions = (c: Pick<Caller, "agent">) =>
  Effect.gen(function* () {
    const answer = yield* (yield* McpServers).answer("images", "thread", { id: 1, method: "initialize", params: {} }, null, c.agent.run.id)
    if (!Schema.is(InitAnswer)(answer)) return assert.fail("no initialize instructions")
    return answer.result.instructions
  })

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
          { name: "images", preApproved: true, tools: ["generate_image", "edit_image", "list_images", "get_image", "attach_image"] },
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

  it.live("edits a gallery image or a local workspace/temp/attachment image into a new gallery entry (HE-153)", () =>
    withAntigravity((dir) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const c = yield* caller("ivan", "Board")
        const project = yield* projectOf(c)
        const images = yield* Images
        const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d])

        // 1. Edit an existing gallery image by id.
        const originalId = yield* made(c)
        const events = yield* since
        const edited = yield* call(c, "edit_image", {
          id: originalId,
          title: "Barn in snow",
          prompt: "add falling snow to the scene",
          aspect_ratio: "16:9",
        })
        assert.isFalse(edited.error, edited.text)
        assert.deepStrictEqual(edited.images, ["image/jpeg"])
        const editedFile = generatedImage(edited.text) ?? assert.fail(edited.text)
        assert.notStrictEqual(editedFile.id, originalId)
        assert.strictEqual(editedFile.name, "barn-in-snow.jpg")
        assert.strictEqual((yield* images.list(project)).length, 2)
        assert.deepStrictEqual(
          (yield* events.seen).filter((e) => e["type"] === "images"),
          [{ type: "images", project_id: project }],
        )
        const seenAfterId = yield* fs.readFileString(`${dir}/seen`)
        assert.include(seenAfterId, "staged=source.jpg:8\n")
        assert.include(seenAfterId, "source.jpg")
        assert.include(seenAfterId, "add falling snow to the scene")
        assert.include(seenAfterId, "Aspect ratio: 16:9.")

        // 2. Edit a relative file inside the task's workspace, keeping it as a draft.
        const row = yield* (yield* TaskRepo).get(c.task)
        const projectRow = yield* (yield* Projects).get(project)
        const workspace = row?.worktree_path ?? projectRow.repo_path
        yield* fs.makeDirectory(`${workspace}/assets`, { recursive: true })
        yield* fs.writeFile(`${workspace}/assets/logo.png`, png)
        const fromRepo = yield* call(c, "edit_image", {
          path: "assets/logo.png",
          title: "Dark logo",
          prompt: "invert to dark mode",
          attach: false,
        })
        assert.isFalse(fromRepo.error, fromRepo.text)
        const fromRepoFile = generatedImage(fromRepo.text) ?? assert.fail(fromRepo.text)
        assert.strictEqual((yield* images.list(project)).length, 3)
        assert.strictEqual((yield* images.ofTask(c.task)).length, 2)
        assert.isFalse((yield* images.get(AttachmentId.make(fromRepoFile.id))).attached)
        const seenAfterRepo = yield* fs.readFileString(`${dir}/seen`)
        assert.include(seenAfterRepo, "staged=source.png:12\n")

        // 3. Edit an image in the task's temp folder.
        const taskRow = row ?? assert.fail("no task")
        const tmpDir = (yield* (yield* TaskTmp).ensure(taskRow)) ?? assert.fail("no tmp")
        yield* fs.writeFile(`${tmpDir}/shot.png`, png)
        const fromTmp = yield* call(c, "edit_image", {
          path: `${tmpDir}/shot.png`,
          title: "Cleaned shot",
          prompt: "crop the border",
        })
        assert.isFalse(fromTmp.error, fromTmp.text)

        // 4. Edit an attachment referenced by the task.
        const uploaded = yield* (yield* Attachments).save("pasted.png", png)
        yield* setTask(c.task, { description: `Please edit ${uploaded.path}` })
        const fromAttachment = yield* call(c, "edit_image", {
          path: uploaded.path,
          title: "Edited paste",
          prompt: "brighten colours",
        })
        assert.isFalse(fromAttachment.error, fromAttachment.text)
        assert.strictEqual((yield* images.list(project)).length, 5)
      }),
    ),
  )

  it.live("refuses invalid edit_image inputs and paths outside the task's folders (HE-153)", () =>
    withAntigravity((dir) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const c = yield* caller("ivan", "Board")
        const id = yield* made(c)
        const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d])

        // Missing both id and path, or giving both.
        assert.isTrue((yield* call(c, "edit_image", { title: "X", prompt: "make blue" })).error)
        assert.isTrue((yield* call(c, "edit_image", { id, path: "a.png", title: "X", prompt: "make blue" })).error)

        // Another project's gallery image.
        const stranger = yield* caller("ann", "Other")
        const wrongProject = yield* call(stranger, "edit_image", { id, title: "X", prompt: "steal" })
        assert.isTrue(wrongProject.error)
        assert.include(wrongProject.text, "no image")

        // A file outside the task's workspace / temp / attachments (and a symlink escaping to it).
        const outside = `${dir}/outside.png`
        yield* fs.writeFile(outside, png)
        const badPath = yield* call(c, "edit_image", { path: outside, title: "X", prompt: "edit" })
        assert.isTrue(badPath.error)
        assert.include(badPath.text, "must be inside")

        const row = yield* (yield* TaskRepo).get(c.task)
        const projectRow = yield* (yield* Projects).get(yield* projectOf(c))
        const workspace = row?.worktree_path ?? projectRow.repo_path
        yield* fs.symlink(outside, `${workspace}/escape.png`)
        const badSymlink = yield* call(c, "edit_image", { path: "escape.png", title: "X", prompt: "edit" })
        assert.isTrue(badSymlink.error)
        assert.include(badSymlink.text, "must be inside")

        // A non-image file in the workspace.
        yield* fs.writeFileString(`${workspace}/notes.txt`, "hello")
        const badKind = yield* call(c, "edit_image", { path: "notes.txt", title: "X", prompt: "edit" })
        assert.isTrue(badKind.error)
        assert.include(badKind.text, "isn't a supported image")

        // Thread in no project or review thread.
        const alone = yield* caller("bob")
        assert.isTrue((yield* call(alone, "edit_image", { id, title: "X", prompt: "edit" })).error)
        yield* setTask(c.task, { kind: "review" })
        assert.isTrue((yield* call(c, "edit_image", { id, title: "X", prompt: "edit" })).error)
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

  it.live("generates and edits images with GPT Image via Codex when only Codex is installed (HE-167)", () =>
    withGenerators((dir) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const c = yield* caller("ivan", "Board")
        const project = yield* projectOf(c)
        const servers = yield* McpServers
        assert.deepStrictEqual(yield* servers.defined, [
          { name: "images", preApproved: true, tools: ["generate_image", "edit_image", "list_images", "get_image", "attach_image"] },
        ])
        const instructions = yield* serverInstructions(c)
        assert.include(instructions, "GPT Image (Codex)")

        const said = yield* call(c, "generate_image", { ...BARN, aspect_ratio: "16:9" })
        assert.isFalse(said.error, said.text)
        assert.deepStrictEqual(said.images, ["image/png"])
        const file = generatedImage(said.text) ?? assert.fail(said.text)
        assert.strictEqual(file.name, "red-barn.png")

        // Edit the generated gallery image with Codex.
        const edited = yield* call(c, "edit_image", {
          id: AttachmentId.make(file.id),
          title: "Snowy barn",
          prompt: "add falling snow",
          aspect_ratio: "1:1",
        })
        assert.isFalse(edited.error, edited.text)
        assert.deepStrictEqual(edited.images, ["image/png"])
        assert.strictEqual((yield* (yield* Images).list(project)).length, 2)

        const seen = yield* fs.readFileString(`${dir}/codex-seen.jsonl`)
        assert.include(seen, '"features.image_generation":true')
        assert.include(seen, '"features.shell_tool":false')
        assert.include(seen, '"extra":{"enabled":false}')
        assert.include(seen, "Aspect ratio: 16:9.")
        assert.include(seen, BARN.prompt)
        assert.include(seen, '"staged":"source.png:12"')
        assert.include(seen, '"type":"localImage"')
        assert.include(seen, "add falling snow")
      }),
    ),
  )

  it.live("uses the profile's Codex config CODEX_HOME and supports savedPath fallback (HE-167)", () =>
    withGenerators(
      (dir) =>
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem
          const c = yield* caller("ivan", "Board")
          const codexCfg = yield* (yield* AgentConfigs).create({ name: "codex-work", agent: "codex", config_dir: `${dir}/codex-work` })
          yield* (yield* Profiles).update(c.profile.id, { claude_config_ids: [codexCfg.id] })
          const said = yield* call(c, "generate_image", BARN)
          assert.isFalse(said.error, said.text)
          assert.deepStrictEqual(said.images, ["image/png"])
          const seen = yield* fs.readFileString(`${dir}/codex-seen.jsonl`)
          assert.include(seen, `"codexHome":"${dir}/codex-work"`)
        }),
      { codexHow: "saved-path" },
    ),
  )

  it.live("switches between Antigravity and GPT Image via host setting and per-call override (HE-167)", () =>
    withGenerators(
      (dir) =>
        Effect.gen(function* () {
          const c = yield* caller("ivan", "Board")
          const settings = yield* HostSettings

          // Automatic prefers Antigravity (returns jpeg).
          assert.include(yield* serverInstructions(c), 'Antigravity by default, or GPT Image (Codex) (pass `generator: "gpt_image"`)')
          const auto = yield* call(c, "generate_image", BARN)
          assert.isFalse(auto.error, auto.text)
          assert.deepStrictEqual(auto.images, ["image/jpeg"])

          // Per-call override to gpt_image (returns png).
          const overrideGpt = yield* call(c, "generate_image", { ...BARN, generator: "gpt_image" })
          assert.isFalse(overrideGpt.error, overrideGpt.text)
          assert.deepStrictEqual(overrideGpt.images, ["image/png"])

          // Host setting switched to gpt_image makes GPT Image the default.
          yield* settings.update({ image_generator: "gpt_image" })
          assert.include(yield* serverInstructions(c), 'GPT Image (Codex) by default, or Antigravity (pass `generator: "antigravity"`)')
          const defaultGpt = yield* call(c, "generate_image", BARN)
          assert.isFalse(defaultGpt.error, defaultGpt.text)
          assert.deepStrictEqual(defaultGpt.images, ["image/png"])

          // Per-call override back to antigravity.
          const overrideAgy = yield* call(c, "generate_image", { ...BARN, generator: "antigravity" })
          assert.isFalse(overrideAgy.error, overrideAgy.text)
          assert.deepStrictEqual(overrideAgy.images, ["image/jpeg"])

          // Ensure both backends actually ran.
          const fs = yield* FileSystem.FileSystem
          assert.isTrue(yield* fs.exists(`${dir}/seen`))
          assert.isTrue(yield* fs.exists(`${dir}/codex-seen.jsonl`))
        }),
      { antigravity: true, codex: true },
    ),
  )

  it.live("refuses an explicit generator override when that generator isn't installed (HE-167)", () =>
    withGenerators(
      () =>
        Effect.gen(function* () {
          const c = yield* caller("ivan", "Board")
          const said = yield* call(c, "generate_image", { ...BARN, generator: "antigravity" })
          assert.isTrue(said.error)
          assert.include(said.text, "Antigravity CLI")
        }),
      { antigravity: false, codex: true },
    ),
  )

  for (const [codexHow, says] of [
    ["signed-out", "codex login"],
    ["no-capability", "doesn't support image generation"],
    ["usage-limit", "usage limit exceeded"],
    ["nothing", "made no image. It said: I cannot draw that."],
    ["text-file", "isn't an image"],
  ] as const)
    it.live(`says why Codex made no image: ${codexHow} (HE-167)`, () =>
      withGenerators(
        () =>
          Effect.gen(function* () {
            const c = yield* caller("ivan", "Board")
            const said = yield* call(c, "generate_image", BARN)
            assert.isTrue(said.error)
            assert.include(said.text, says)
            assert.deepStrictEqual(yield* (yield* Images).list(yield* projectOf(c)), [])
          }),
        { codexHow },
      ),
    )
})
