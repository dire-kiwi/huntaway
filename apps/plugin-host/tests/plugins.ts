import { Effect, Option, Redacted, Schema } from "effect"
import { Tool } from "effect/ai"
import { HttpRouter, HttpServerResponse } from "effect/http"
import { SqlClient } from "effect/sql"
import { definePlugin, Page, PluginError, PluginHost, PluginImport, pluginTool } from "@huntaway/plugin"
import notes from "@huntaway/plugin/example/notes"

// HE-141, R7.13: the plugins apps/server/src/plugins/Plugins.test.ts makes for the parts `notes` doesn't use, for the
// Rust server's port of those cases (rust/mcp/src/plugins/tests.rs), which starts the plugin host with
// `--plugins apps/plugin-host/tests/plugins.ts#<list>`.

const Echo = Tool.make("echo", { parameters: Schema.Struct({ text: Schema.String }), success: Schema.String })
const Secret = Tool.make("secret", { parameters: Schema.Struct({}), success: Schema.String })

const picky = definePlugin({
  id: "picky",
  name: "Picky",
  version: "1",
  make: Effect.succeed({
    mcp: {
      tools: [
        pluginTool(Echo, ({ text }, call) => Effect.succeed(`${call.task.key} ${call.project?.name ?? "-"}: ${text}`), {
          offer: (r) => Effect.succeed(r.project !== null),
        }),
      ],
    },
  }),
})

const broken = definePlugin({
  id: "broken",
  name: "Broken",
  version: "1",
  migrations: [{ name: "0001", run: Effect.flatMap(SqlClient.SqlClient, (sql) => sql`CREATE TABLE oops (`) }],
  make: Effect.succeed({}),
})
const refusing = definePlugin({ id: "refusing", name: "Refusing", version: "1", make: Effect.fail(PluginError.failed("no config")) })
const reserved = definePlugin({ id: "gh", name: "GitHub", version: "1", make: Effect.succeed({}) })
const misnamed = definePlugin({ id: "My-Plugin", name: "Mine", version: "1", make: Effect.succeed({}) })

const keeper = definePlugin({
  id: "keeper",
  name: "Keeper",
  version: "1",
  make: Effect.gen(function* () {
    const host = yield* PluginHost
    yield* host.secrets.set("p1", "token", Redacted.make("s3cret"))
    yield* host.secrets.set(null, "token", "own")
    return {
      mcp: {
        tools: [
          pluginTool(Secret, (_, call) =>
            Effect.map(host.secrets.get(call.profile.id === "p1" ? "p1" : null, "token"), (v) =>
              Option.match(v, { onNone: () => "none", onSome: Redacted.value }),
            ),
          ),
        ],
      },
    }
  }),
})

/** Says what its migration could read of the board: how many tables it may copy, and what reading `tasks` gave. */
const copier = (() => {
  let said = ""
  return definePlugin({
    id: "copier",
    name: "Copier",
    version: "1",
    migrations: [
      {
        name: "0001-copy",
        run: Effect.gen(function* () {
          const importer = yield* PluginImport
          said = `${importer.tables.length}:${yield* importer.rows("tasks").pipe(
            Effect.as("read"),
            Effect.catchTag("PluginError", (e) => Effect.succeed(e.reason)),
          )}`
        }),
      },
    ],
    make: Effect.succeed({ pages: { render: () => Effect.sync(() => Page.html(said)) } }),
  })
})()

/** A plugin with a bug: its page dies, which the server answers as a defect, not a `PluginFailed`. */
const dying = definePlugin({
  id: "dying",
  name: "Dying",
  version: "1",
  make: Effect.succeed({ pages: { render: () => Effect.die(new Error("a bug")) } }),
})

/**
 * Public routes beside a board-only one, for the server's check that a request it matched to a public route runs that
 * route and no other (whatever its `Host` header or a path the plugin host's router reads differently says).
 */
const gate = definePlugin({
  id: "gate",
  name: "Gate",
  version: "1",
  make: Effect.succeed({
    routes: [
      {
        method: "POST",
        path: "/open/:name",
        auth: "public",
        handle: () => Effect.map(HttpRouter.params, (p) => HttpServerResponse.text(`open ${p["name"] ?? ""}`)),
      },
      { method: "*", path: "/files/*", auth: "public", handle: () => Effect.succeed(HttpServerResponse.text("files")) },
      { method: "POST", path: "/secret", handle: () => Effect.succeed(HttpServerResponse.text("secret")) },
    ],
  }),
})

export const gateOnly = [gate]
export const dyingOnly = [dying]
export const notesOnly = [notes]
export const pickyOnly = [picky]
export const failing = [broken, refusing, reserved, misnamed, notes]
export const keeperOnly = [keeper]
export const copierOnly = [copier]
