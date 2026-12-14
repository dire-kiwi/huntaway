import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema, Stream, type Layer, type Scope } from "effect"
import { HostSettingsPatch, LinkId } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Events } from "../platform/Events.ts"
import { HostSettings } from "./HostSettings.ts"
import { SettingsRepo } from "./SettingsRepo.ts"
import { JsonColumn } from "../platform/columns.ts"

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
type Ctx = { readonly s: typeof HostSettings.Service; readonly repo: typeof SettingsRepo.Service; readonly upd: (typeof HostSettings.Service)["update"] }
const test = (name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const [s, repo] = [yield* HostSettings, yield* SettingsRepo]
      return yield* Effect.gen(() => f({ s, repo, upd: s.update }))
    }).pipe(Effect.scoped, Effect.provide(TestBoard())),
  )

describe("HostSettings", () => {
  test("validates types, clears null/blank, checks public_url and scratch_host", function* ({ repo, upd }) {
    let out = yield* upd({ default_model: "haiku", default_effort: "high" })
    assert.deepStrictEqual([out.default_model, out.default_effort], ["haiku", "high"])
    for (const bad of [{ default_model: 123 }, { default_permission_mode: 5 }, { default_effort: ["high"] }, { scratch_host: true }]) {
      assert.strictEqual((yield* Effect.result(Schema.decodeUnknownEffect(HostSettingsPatch)(bad)))._tag, "Failure")
    }
    out = yield* upd({})
    assert.deepStrictEqual([out.default_model, out.default_effort], ["haiku", "high"])
    out = yield* upd({ default_model: null, default_effort: null })
    assert.deepStrictEqual([out.default_model, out.default_effort], [null, null])
    assert.strictEqual((yield* upd({ default_model: " opus " })).default_model, "opus")
    assert.deepStrictEqual([(yield* upd({ default_model: "  " })).default_model, yield* repo.get("default_model")], [null, null])
    assert.strictEqual((yield* upd({ public_url: " https://board.example.com// " })).public_url, "https://board.example.com")
    for (const bad of ["ftp://x", "board.example.com", "https://a b", `https://${"x".repeat(500)}`]) {
      assert.strictEqual((yield* Effect.flip(upd({ public_url: bad }))).field, "public_url", bad)
    }
    assert.strictEqual((yield* upd({ public_url: "" })).public_url, null)
    assert.strictEqual((yield* Effect.flip(upd({ scratch_host: LinkId.make("abc") }))).field, "scratch_host")
    assert.strictEqual((yield* upd({ scratch_host: null })).scratch_host, null)
  })

  test("tidies terminal tools, switches/events, experiments, and image_generator (HE-167)", function* ({ s, repo, upd }) {
    const out = yield* upd({
      terminal_tools: [
        { id: "lg", name: " lazygit ", command: " lazygit " },
        { id: "lg", name: "htop", command: "htop" },
        { id: "bad id!", name: "btop", command: "btop" },
        { name: "k9s", command: "k9s" },
      ],
    })
    assert.deepStrictEqual(
      out.terminal_tools.map((t) => [t.name, t.command]),
      [
        ["lazygit", "lazygit"],
        ["htop", "htop"],
        ["btop", "btop"],
        ["k9s", "k9s"],
      ],
    )
    assert.deepStrictEqual([out.terminal_tools[0]?.id, new Set(out.terminal_tools.map((t) => t.id)).size], ["lg", 4])
    assert.isTrue(out.terminal_tools.every((t) => /^[A-Za-z0-9_-]{1,32}$/.test(t.id)))
    assert.strictEqual((yield* Effect.flip(upd({ terminal_tools: [{ name: "x", command: " " }] }))).reason, "each terminal tool needs a name and a command")
    assert.deepStrictEqual((yield* upd({ terminal_tools: [] })).terminal_tools, [])
    yield* repo.set("terminal_tools", "{nope")
    assert.deepStrictEqual((yield* s.get).terminal_tools, [])

    const watch = yield* (yield* Events).watch(undefined)
    const sw = yield* upd({ release_prereleases: true, settings_sync: true, default_permission_mode: "acceptEdits" })
    assert.deepStrictEqual([sw.release_prereleases, sw.settings_sync, sw.default_permission_mode], [true, true, "acceptEdits"])
    const [event] = yield* watch.live.pipe(Stream.take(1), Stream.runCollect)
    assert.deepStrictEqual(event?.type === "settings_changed" ? event.settings : null, sw)
    assert.deepStrictEqual([(yield* upd({ release_prereleases: false })).release_prereleases, yield* repo.get("release_prereleases")], [false, null])

    assert.deepStrictEqual((yield* s.get).experiments, [])
    assert.deepStrictEqual([(yield* upd({ experiments: ["fold_turns"] })).experiments, yield* repo.get("experiment_fold_turns")], [["fold_turns"], "true"])
    assert.deepStrictEqual((yield* upd({ default_model: "opus" })).experiments, ["fold_turns"])
    assert.deepStrictEqual([(yield* upd({ experiments: [] })).experiments, yield* repo.get("experiment_fold_turns")], [[], null])
    yield* repo.set("experiment_gone", "true")
    assert.deepStrictEqual((yield* s.get).experiments, [])

    assert.isNull((yield* s.get).image_generator)
    assert.deepStrictEqual([(yield* upd({ image_generator: "gpt_image" })).image_generator, yield* repo.get("image_generator")], ["gpt_image", "gpt_image"])
    assert.strictEqual((yield* upd({ image_generator: "antigravity" })).image_generator, "antigravity")
    assert.deepStrictEqual([(yield* upd({ image_generator: null })).image_generator, yield* repo.get("image_generator")], [null, null])
    assert.strictEqual((yield* Effect.result(Schema.decodeUnknownEffect(HostSettingsPatch)({ image_generator: "unknown" })))._tag, "Failure")

    const read = Schema.decodeEffect(JsonColumn(Schema.Array(Schema.String), ["fallback"]))
    assert.deepStrictEqual(yield* read('["a","b"]'), ["a", "b"])
    for (const bad of [null, "{", '{"a":1}']) assert.deepStrictEqual(yield* read(bad), ["fallback"])
  })
})
