import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Redacted, Schema } from "effect"
import { ASANA_TOKEN, fakeAsana, TestBoard } from "@huntaway/testing"
import { Asana, asanaLabel, taskGid } from "./Asana.ts"
import { ProfileRepo } from "./ProfileRepo.ts"
import { Profiles } from "./Profiles.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const json = (v: unknown) => Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(v).pipe(Effect.orDie)
const names = (ts: ReadonlyArray<{ readonly name: string }>) => ts.map((t) => t.name)
const asanaTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Asana | Profiles | ProfileRepo>, A, never>) =>
  it.live(name, () =>
    Effect.flatMap(fakeAsana(), (url) => Effect.gen(f).pipe(Effect.provide(TestBoard({ asanaUrl: url })))).pipe(
      Effect.scoped,
      Effect.provide(NodeServices.layer),
    ),
  )

describe("Asana", () => {
  asanaTest("searches every workspace and finds tasks by URL", function* () {
    const asana = yield* Asana
    const user = yield* asana.me(ASANA_TOKEN)
    eq([asanaLabel(user), (yield* Effect.flip(asana.me("nope"))).kind], ["Ivy (ivy@example.com)", "Unauthorized"])
    eq(user.workspaces, ["100", "200"])
    eq(names(yield* asana.search(ASANA_TOKEN, "")), ["Fix signup", "Write docs", "Fix login"])
    eq(names(yield* asana.search(ASANA_TOKEN, " fix ")), ["Fix signup", "Fix login"])
    const found = yield* asana.search(ASANA_TOKEN, "https://app.asana.com/0/1/1002/f")
    const t = found[0]
    eq([found.length, t?.gid, t?.url, t?.notes], [1, "1002", "https://app.asana.com/0/1/1002", "Notes for Fix signup"])
    eq([t?.assignee, t?.workspace, (yield* Effect.flip(asana.search(ASANA_TOKEN, "https://app.asana.com/0/1/5555"))).kind], ["Ivy", "Acme", "NotFound"])
    eq(t?.projects, ["Web"])
  })
  it("reads task URLs", () => {
    for (const u of [
      "https://app.asana.com/0/1200000000000001/1200000000000002",
      "https://app.asana.com/0/1200000000000001/1200000000000002/f",
      "https://app.asana.com/0/0/1200000000000002?focus=true",
      "1200000000000002",
    ])
      is(taskGid(u), "1200000000000002", u)
    for (const u of ["https://app.asana.com/1/1111111111/project/2222222222/task/3333333333", "https://app.asana.com/1/1111111111/task/3333333333?focus=true"])
      is(taskGid(u), "3333333333", u)
    for (const u of [
      "https://app.asana.com/0/1200000000000001",
      "https://app.asana.com/1/1111111111/project/2222222222/list",
      "fix login",
      "2024",
      "https://example.com/0/1/2",
    ])
      is(taskGid(u), null, u)
  })
  asanaTest("a profile connects to Asana and searches it", function* () {
    const [profiles, repo] = [yield* Profiles, yield* ProfileRepo]
    const p = yield* profiles.create({ name: "work" })
    const search = profiles.asanaTasks(p.id, "fix")
    const why = Effect.map(Effect.flip(search), (e) => (e._tag === "AsanaOff" ? e.reason : e._tag))
    is(yield* why, "the work profile isn't connected to Asana")
    const refused = yield* Effect.flip(profiles.update(p.id, { asana_token: "nope" }))
    is(refused._tag, "Invalid")
    assert.include(refused._tag === "Invalid" ? refused.reason : "", "didn't accept the token")
    is(yield* repo.asanaToken(p.id), null)
    const v = yield* profiles.update(p.id, { asana_token: ` ${ASANA_TOKEN} ` })
    const token = yield* repo.asanaToken(p.id)
    eq([v.asana_user, (yield* json(v)).includes("asana_token"), token === null ? null : Redacted.value(token)], ["Ivy (ivy@example.com)", false, ASANA_TOKEN])
    eq(
      [(yield* json(yield* profiles.list)).includes(ASANA_TOKEN), (yield* profiles.update(p.id, { name: "job" })).asana_user],
      [false, "Ivy (ivy@example.com)"],
    )
    const found = yield* search
    eq(names(found), ["Fix signup", "Fix login"])
    is(found[0]?.url, "https://app.asana.com/0/1/1002")
    eq(yield* profiles.asanaTasks(p.id, "https://app.asana.com/0/1/7777"), [])
    const off = yield* profiles.update(p.id, { asana_enabled: false })
    eq([off.asana_enabled, off.asana_user, yield* why], [false, "Ivy (ivy@example.com)", "Asana is turned off for the job profile (Settings → Profiles)"])
    eq(
      [
        (yield* profiles.update(p.id, { name: "work" })).asana_enabled,
        (yield* profiles.update(p.id, { asana_enabled: true })).asana_enabled,
        (yield* search).length,
      ],
      [false, true, 2],
    )
    const cleared = yield* profiles.update(p.id, { asana_token: null })
    eq([cleared.asana_user, yield* repo.asanaToken(p.id), (yield* Effect.flip(search))._tag], [null, null, "AsanaOff"])
  })
})
