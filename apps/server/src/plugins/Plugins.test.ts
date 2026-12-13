import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Option, Redacted, Result, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { Tool } from "effect/ai"
import { SqlClient } from "effect/sql"
import { boardScopes, PluginRpcs, TaskId } from "@huntaway/contracts"
import type { SessionShape } from "@huntaway/contracts"
import { definePlugin, Page, PluginError, PluginHost, PluginImport, pluginTool } from "@huntaway/plugin"
import type { Plugin } from "@huntaway/plugin"
import notes from "@huntaway/plugin/example/notes"
import { TestBoard } from "@huntaway/testing"
import { McpServers } from "../mcp/McpServers.ts"
import { caller, ok as okText, refused, since } from "../mcp/tools/tests/calls.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Plugins } from "./Plugins.ts"
import { pluginPaths } from "./start.ts"

const board: SessionShape = { kind: "board", scopes: boardScopes, device_id: null, via_link: null }
const reader: SessionShape = { ...board, kind: "device", scopes: new Set(["read"]) }
const Json = Schema.fromJsonString(Schema.Unknown)
type BoardR = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const test = <A, E>(name: string, body: Effect.Effect<A, E, BoardR>, plugins: ReadonlyArray<Plugin> = [notes]) =>
  it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard({}, plugins))))
const ok = (...args: Parameters<typeof okText>) => Effect.flatMap(okText(...args), (t) => Schema.decodeUnknownEffect(Json)(t)).pipe(Effect.orDie)
const jsonText = (v: unknown) => Schema.encodeEffect(Json)(v).pipe(Effect.orDie)
const why = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.result(effect), (r) => (Result.isFailure(r) ? [r.failure._tag, "reason" in r.failure ? r.failure.reason : null] : ["succeeded", null]))

const Echo = Tool.make("echo", { parameters: Schema.Struct({ text: Schema.String }), success: Schema.String })
const Secret = Tool.make("secret", { parameters: Schema.Struct({}), success: Schema.String })
const stub = (id: string, rest: Omit<Parameters<typeof definePlugin>[0], "id" | "name" | "version">) => definePlugin({ id, name: id, version: "1", ...rest })

describe("plugins", () => {
  test(
    "notes plugin starts with its own DB, dispatches MCP calls, renders pages, and enforces scopes",
    Effect.gen(function* () {
      const [plugins, servers, fs, sql] = [yield* Plugins, yield* McpServers, yield* FileSystem.FileSystem, yield* SqlClient.SqlClient]
      assert.deepStrictEqual(yield* plugins.list, [
        {
          id: "notes",
          name: "Notes",
          version: "0.1.0",
          description: "Notes agents keep for you, per profile and beside their task.",
          nav: { title: "Notes" },
          settings: { title: "Notes" },
          task: true,
          mcp: { tools: ["add_note", "list_notes"] },
          error: null,
        },
      ])
      const paths = pluginPaths((yield* DataDir).root, "notes")
      assert.deepStrictEqual(
        [yield* fs.exists(paths.database), yield* fs.exists(paths.files), ((yield* fs.stat(paths.dir)).mode & 0o777).toString(8)],
        [true, true, "700"],
      )
      assert.deepStrictEqual(yield* sql<{ readonly name: string }>`SELECT name FROM sqlite_master WHERE name = 'notes'`, [])

      const [c, events] = [yield* caller("ivan", "Board"), yield* since]
      const r = yield* ok(c, "add_note", { text: "Ship <it>" }, "notes")
      assert.deepStrictEqual(Object.keys(Object(r)).toSorted(), ["id", "url"])
      assert.match(String(Object(r).url), new RegExp(`^http://127\\.0\\.0\\.1:\\d+/notes/${c.profile.id}$`))
      const mine = yield* ok(c, "list_notes", { mine: true }, "notes")
      assert.strictEqual(Array.isArray(mine) ? mine.length : -1, 1)
      assert.deepStrictEqual(
        (yield* events.seen).filter((e) => e["type"] === "plugin"),
        [{ type: "plugin", plugin: "notes", topic: "notes", profile_id: c.profile.id, data: { id: 1 }, reload: true }],
      )
      assert.deepStrictEqual(yield* servers.defined, [{ name: "notes", preApproved: true, tools: ["add_note", "list_notes"] }])
      assert.deepStrictEqual([yield* servers.known("notes"), yield* servers.known("nope")], [true, false])
      assert.match(yield* refused(c, "add_note", { txt: "x" }, "notes"), /has no argument "txt"/)
      assert.match(yield* refused(c, "add_note", { text: " " }, "notes"), /a note needs some text/)

      const ask = (id: number, method: string) => Effect.flatMap(servers.answer("notes", "thread", { id, method, params: {} }, null, c.agent.run.id), jsonText)
      assert.include(yield* ask(1, "initialize"), "under the profile ivan")
      assert.include(yield* ask(2, "tools/list"), '"readOnlyHint":true')

      const page = (slot: "page" | "settings" | "task", path: string, task_id: string | null = null, plugin = "notes") =>
        plugins.page({ plugin, slot, path, query: {}, task_id: task_id === null ? null : TaskId.make(task_id) }, board)
      assert.deepStrictEqual(yield* page("page", ""), { type: "redirect", path: c.profile.id })
      const shown = yield* page("page", c.profile.id)
      assert.strictEqual(shown.type, "html")
      assert.include(yield* jsonText(shown), "Ship &lt;it&gt;")
      assert.include(yield* jsonText(yield* page("task", "", c.task)), "Ship &lt;it&gt;")
      const other = yield* caller("x", "Else")
      assert.deepStrictEqual(yield* page("task", "", other.task), { type: "html", title: null, html: "", empty: true })
      assert.include(yield* jsonText(yield* page("settings", "")), "keeps 1 notes")
      assert.deepStrictEqual(yield* why(page("page", "no-such-profile")), ["PluginFailed", "not_found"])
      assert.deepStrictEqual(yield* why(page("page", "", null, "nope")), ["NotFound", null])

      assert.deepStrictEqual(yield* why(plugins.call("notes", "delete", { id: 1 }, reader)), ["Forbidden", null])
      assert.deepStrictEqual(yield* why(plugins.call("notes", "delete", { id: "one" }, board)), ["PluginFailed", "invalid"])
      assert.deepStrictEqual(yield* plugins.call("notes", "delete", { id: 1 }, board), { deleted: true })
      assert.deepStrictEqual(yield* plugins.call("notes", "delete", { id: 1 }, board), { deleted: false })
      assert.deepStrictEqual(yield* why(plugins.call("notes", "toString", {}, board)), ["NotFound", null])
    }),
  )

  test(
    "offers a tool to the runs it says, and refuses it to the others",
    Effect.gen(function* () {
      const [inProject, assistant, servers] = [yield* caller("ivan", "Board"), yield* caller("other"), yield* McpServers]
      assert.strictEqual(yield* ok(inProject, "echo", { text: "hi" }, "picky"), "BOA-1 Board: hi")
      assert.match(yield* refused(assistant, "echo", { text: "hi" }, "picky"), /isn't offered to this run/)
      assert.notInclude(
        yield* jsonText(yield* servers.answer("picky", "thread", { id: 1, method: "tools/list", params: {} }, null, assistant.agent.run.id)),
        "echo",
      )
    }),
    [
      stub("picky", {
        make: Effect.succeed({
          mcp: {
            tools: [
              pluginTool(Echo, ({ text }, call) => Effect.succeed(`${call.task.key} ${call.project?.name ?? "-"}: ${text}`), {
                offer: (r) => Effect.succeed(r.project !== null),
              }),
            ],
          },
        }),
      }),
    ],
  )

  test(
    "a plugin that can't start is listed with why, and the others start",
    Effect.gen(function* () {
      const list = yield* (yield* Plugins).list
      assert.deepStrictEqual(
        list.map((p) => [p.id, p.error === null ? null : p.error.slice(0, 40)]),
        [
          ["broken", list[0]?.error?.slice(0, 40) ?? "?"],
          ["refusing", "no config"],
          ["gh", "gh is one of the board's own names, so a"],
          ["My-Plugin", "a plugin's id is a lowercase letter, the"],
          ["notes", null],
        ],
      )
      assert.isNotNull(list[0]?.error)
      assert.isFalse(yield* (yield* McpServers).known("broken"))
      const rpc = PluginRpcs.requests.get("plugins.list")
      assert.isDefined(rpc)
      assert.deepStrictEqual(yield* Schema.encodeUnknownEffect(rpc?.successSchema ?? Schema.Never)(list), list)
    }),
    [
      stub("broken", { migrations: [{ name: "0001", run: Effect.flatMap(SqlClient.SqlClient, (sql) => sql`CREATE TABLE oops (`) }], make: Effect.succeed({}) }),
      stub("refusing", { make: Effect.fail(PluginError.failed("no config")) }),
      stub("gh", { make: Effect.succeed({}) }),
      stub("My-Plugin", { make: Effect.succeed({}) }),
      notes,
    ],
  )

  test(
    "keep a plugin's secrets per profile in its own database, and restrict migration table imports",
    Effect.gen(function* () {
      const c = yield* caller("ivan", "Board")
      assert.strictEqual(yield* ok(c, "secret", {}, "keeper"), "own")
      assert.deepStrictEqual(yield* (yield* SqlClient.SqlClient)`SELECT name FROM sqlite_master WHERE name = 'huntaway_secrets'`, [])
      const page = yield* (yield* Plugins).page({ plugin: "copier", slot: "page", path: "", query: {}, task_id: null }, board)
      assert.deepStrictEqual(page, { type: "html", title: null, html: "0:not_found", empty: false })
    }),
    (() => {
      let said = ""
      return [
        stub("keeper", {
          make: Effect.gen(function* () {
            const host = yield* PluginHost
            yield* host.secrets.set("p1", "token", Redacted.make("s3cret"))
            yield* host.secrets.set(null, "token", "own")
            const get = (id: string) =>
              Effect.map(host.secrets.get(id === "p1" ? "p1" : null, "token"), (v) => Option.match(v, { onNone: () => "none", onSome: Redacted.value }))
            return { mcp: { tools: [pluginTool(Secret, (_, call) => get(call.profile.id))] } }
          }),
        }),
        stub("copier", {
          migrations: [
            {
              name: "0001-copy",
              run: Effect.gen(function* () {
                const imp = yield* PluginImport
                said = `${imp.tables.length}:${yield* imp.rows("tasks").pipe(
                  Effect.as("read"),
                  Effect.catchTag("PluginError", (e) => Effect.succeed(e.reason)),
                )}`
              }),
            },
          ],
          make: Effect.succeed({ pages: { render: () => Effect.succeed(Page.html(said)) } }),
        }),
      ]
    })(),
  )
})
