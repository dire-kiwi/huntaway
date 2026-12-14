import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, Exit, FileSystem, Layer, Option } from "effect"
import type { Scope } from "effect"
import type { ChildProcessSpawner } from "effect/process"
import { TestClock } from "effect/testing"
import { HostId, ProfileId, PROTOCOL } from "@huntaway/contracts"
import type { ApprovalRule, HostSettingsPatch, NewProfile, ProfilePatch, SyncEntry } from "@huntaway/contracts"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import { AgentTools } from "../agents/AgentTools.ts"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { ApprovalRulesRepo } from "../agents/ApprovalRulesRepo.ts"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Pens } from "../tasks/Pens.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { SettingsSync } from "./SettingsSync.ts"
import { exchangeWith, takesPart } from "./SettingsSyncExchange.ts"
import type { SyncPeer } from "./SettingsSyncExchange.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)

const boardAs = (id: string) =>
  Effect.gen(function* () {
    const [fs, dataDir] = [yield* FileSystem.FileSystem, yield* tempDir]
    yield* fs.writeFileString(`${dataDir}/host_id`, `${id}\n`).pipe(Effect.orDie)
    const ctx = yield* Layer.build(TestBoard({ dataDir, name: id }))
    const [sync, repo, profiles, tools, folders] = [
      Context.get(ctx, SettingsSync),
      Context.get(ctx, SettingsRepo),
      Context.get(ctx, Profiles),
      Context.get(ctx, AgentTools),
      Context.get(ctx, DataDir),
    ]
    const noted = <A, E>(change: Effect.Effect<A, E>) => Effect.tap(Effect.orDie(change), () => Effect.andThen(sync.observe, TestClock.adjust("3 millis")))
    const peer: SyncPeer = { id, name: id, get: sync.status, merge: (es) => Effect.ignore(sync.merge(es)) }
    return {
      id,
      sync,
      peer,
      profiles,
      tools,
      noted,
      configs: Context.get(ctx, AgentConfigs),
      pens: Context.get(ctx, Pens),
      set: (p: HostSettingsPatch) => noted(Context.get(ctx, HostSettings).update(p)),
      get: (k: string) => repo.get(k),
      write: (k: string, v: string | null) => repo.set(k, v),
      entry: (n: string) => Effect.map(sync.entries, (all) => all.find((e) => e.name === n)),
      profile: (input: NewProfile) => Effect.orDie(profiles.create(input)),
      patch: (pid: ProfileId, p: ProfilePatch) => noted(profiles.update(pid, p)),
      setRules: (pid: ProfileId, rules: ReadonlyArray<ApprovalRule>, expiry_minutes: number) =>
        Effect.andThen(Effect.orDie(Context.get(ctx, ApprovalRules).set(pid, { rules, expiry_minutes })), sync.observe),
      saved: (pid: ProfileId) => Context.get(ctx, ApprovalRulesRepo).saved(pid),
      clones: folders.file("skill-sources"),
      task: (p: string) => Effect.orDie(Context.get(ctx, Tasks).create({ profile_id: ProfileId.make(p), title: "Notes" }, Actor.user)),
      folder: (p: string) => folders.profileDir(ProfileId.make(p)),
      exists: (p: string) => Effect.orDie(fs.exists(p)),
      skills: Effect.map(tools.global, (g) => g.skills.map((x) => `${x.name}|${x.content}|${x.enabled}`)),
      servers: Effect.map(tools.global, (g) => g.mcp_servers.map((x) => `${x.name}|${x.config.url ?? null}|${x.auto_allow}`)),
    }
  })
type Board = Effect.Success<ReturnType<typeof boardAs>>
type SyncEnv = FileSystem.FileSystem | ChildProcessSpawner.ChildProcessSpawner | Scope.Scope
type SyncEffect = Effect.Effect<unknown, object | string | number | void, SyncEnv>

const board = (on: { hub?: boolean; a?: boolean; b?: boolean; bId?: string } = {}, before?: (hub: Board, a: Board, b: Board) => Effect.Effect<void>) =>
  Effect.gen(function* () {
    const [hub, a, b] = [yield* boardAs("hub"), yield* boardAs("a"), yield* boardAs(on.bId ?? "b")]
    if (before !== undefined) yield* before(hub, a, b)
    for (const h of [hub, a, b]) {
      yield* h.write("settings_sync", (h === hub ? on.hub : h === a ? on.a : on.b) === false ? "false" : null)
      yield* h.sync.observe
    }
    const linked = new Set([a, b])
    const exchange = Effect.suspend(() =>
      exchangeWith(
        hub.sync,
        [...linked].map((h) => h.peer),
      ),
    )
    const settle = (hosts: ReadonlyArray<Board> = [hub, a, b]) =>
      Effect.gen(function* () {
        for (let i = 0; i < 3; i++) yield* exchange
        const [first, ...rest] = hosts
        if (first === undefined) return
        const theirs = yield* first.sync.entries
        for (const h of rest) eq(yield* h.sync.entries, theirs, `${h.id} and ${first.id}`)
      })
    const run =
      (hosts: ReadonlyArray<Board>) =>
      (...effs: ReadonlyArray<SyncEffect>) =>
        Effect.andThen(
          Effect.forEach(effs, (e) => e, { concurrency: 1 }),
          settle(hosts),
        )
    const unlink = (h: Board) => Effect.sync(() => linked.delete(h))
    const link = (h: Board) => Effect.sync(() => linked.add(h))
    return { hub, a, b, all: [hub, a, b] as const, exchange, settle, syncAfter: run([hub, a, b]), syncPair: run([hub, a]), unlink, link }
  })
type Mesh = Effect.Success<ReturnType<typeof board>>

const fail = <A, E extends { readonly _tag: string }, R>(e: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(e), (x) => x._tag)
const lostAt = (h: Board, k: string) => Effect.map(h.entry(k), (e) => (e?.lost ?? []).map((l) => `${String(l.value)}@${l.by}@${l.at}`))
const lostBy = (h: Board, k: string) => Effect.map(h.entry(k), (e) => (e?.lost ?? []).map((l) => `${String(l.value)}@${l.by}`))
const findP = (h: Board, n: string) => Effect.map(h.profiles.list, (all) => all.find((p) => p.name === n))
const pId = (h: Board, n: string) => Effect.map(findP(h, n), (p) => ProfileId.make(p?.id ?? ""))
const pNames = (h: Board) => Effect.map(h.profiles.list, (all) => all.map((p) => p.name).toSorted())
const pGet = (h: Board, id: ProfileId) => Effect.orDie(h.profiles.get(id))
const cfg = (h: Board, name: string, dir: string) => Effect.orDie(h.configs.create({ name, config_dir: dir }))
const delP = (h: Board, id: ProfileId) => Effect.andThen(Effect.orDie(h.profiles.delete(id)), h.sync.observe)
const noLost = (h: Board) =>
  Effect.map(h.sync.entries, (es) =>
    eq(
      es.filter((e) => e.lost.length > 0),
      [],
    ),
  )
const T0 = "2026-11-16T00:00:00.000Z"
const remote = (name: string, value: unknown): SyncEntry => ({ name, value, vv: { x: 1 }, changed_at: T0, changed_by: HostId.make("x"), since: "", lost: [] })
const syncTest = <A>(name: string, f: () => Generator<SyncEffect, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(NodeServices.layer)))
const meshTest = <A>(name: string, f: (t: Mesh) => Generator<SyncEffect, A, never>) =>
  syncTest(name, function* () {
    const t = yield* board()
    return yield* Effect.gen(() => f(t))
  })
const meshOpt =
  (on: Parameters<typeof board>[0], before?: Parameters<typeof board>[1]) =>
  <A>(name: string, f: (t: Mesh) => Generator<SyncEffect, A, never>) =>
    syncTest(name, function* () {
      const t = yield* board(on, before)
      return yield* Effect.gen(() => f(t))
    })

describe("settings sync between a hub and two hosts", () => {
  meshTest("a change on one host reaches the others, and one made while a host was away isn't a conflict", function* (t) {
    yield* t.syncAfter(t.settle(), t.a.set({ default_model: "sonnet" }))
    const e = yield* t.b.entry("global/default_model")
    eq([yield* t.b.get("default_model"), yield* t.hub.get("default_model"), e?.value, e?.changed_by], ["sonnet", "sonnet", "sonnet", "a"])
    eq(e?.lost, [])
    yield* t.syncPair(t.unlink(t.b), t.a.set({ default_model: "haiku" }), t.a.set({ default_model: "fable" }), t.b.set({ default_effort: "low" }))
    is(yield* t.b.get("default_model"), "sonnet")
    yield* t.syncAfter(t.link(t.b))
    eq([yield* t.b.get("default_model"), yield* t.a.get("default_effort")], ["fable", "low"])
    yield* noLost(t.hub)
    yield* t.syncAfter(t.b.set({ default_model: null }))
    is(yield* t.a.get("default_model"), null)
  })
  meshTest("the same setting changed on two hosts while apart: the later wins everywhere, and the other value can be picked", function* (t) {
    yield* t.syncAfter(t.a.set({ default_model: "sonnet" }))
    yield* t.syncPair(t.unlink(t.b), t.b.set({ default_model: "haiku" }), t.a.set({ default_model: "fable" }))
    yield* t.syncAfter(t.link(t.b))
    for (const h of t.all) is(yield* h.get("default_model"), "fable")
    const e = yield* t.b.entry("global/default_model")
    eq(yield* lostBy(t.b, "global/default_model"), ["haiku@b"])
    eq([e?.vv["a"], e?.vv["b"]], [3, 2])
    yield* t.syncAfter(t.a.sync.resolve("global/default_model", Option.some("haiku")))
    for (const h of t.all) is(yield* h.get("default_model"), "haiku")
    eq((yield* t.hub.entry("global/default_model"))?.lost, [])
  })
  meshTest("dismissing a lost value keeps the winner and clears it on every host", function* (t) {
    yield* t.syncAfter(t.settle(), t.unlink(t.b), t.a.set({ default_effort: "low" }), t.b.set({ default_effort: "max" }), t.link(t.b))
    eq(yield* lostBy(t.a, "global/default_effort"), ["low@a"])
    yield* t.syncAfter(t.hub.sync.resolve("global/default_effort", Option.none()))
    for (const h of t.all) {
      is(yield* h.get("default_effort"), "max")
      eq((yield* h.entry("global/default_effort"))?.lost, [])
    }
    const [bad, miss] = [t.a.sync.resolve("global/default_effort", Option.some("enormous")), t.a.sync.resolve("global/nothing", Option.none())]
    eq([yield* fail(bad), yield* fail(miss)], ["Invalid", "Invalid"])
    eq([yield* t.a.get("default_effort"), (yield* t.a.entry("global/default_effort"))?.value], ["max", "max"])
  })
  meshOpt({ b: false })("a host that joins with settings of its own takes the board's, and its own are kept as lost", function* (t) {
    yield* t.syncPair(t.settle([t.hub, t.a]), t.b.set({ default_model: "haiku", default_effort: "low" }), t.a.set({ default_model: "sonnet" }))
    const mergeErr = yield* fail(t.b.sync.merge(yield* t.a.sync.entries))
    eq([yield* t.b.get("default_model"), yield* t.a.get("default_effort"), mergeErr], ["haiku", null, "Unavailable"])
    eq(yield* t.b.sync.entries, [])
    yield* t.syncAfter(t.b.set({ settings_sync: true }))
    is(yield* t.b.get("default_model"), "sonnet")
    eq(yield* lostAt(t.a, "global/default_model"), ["haiku@b@"])
    eq(yield* lostAt(t.a, "global/default_effort"), ["low@b@"])
    for (const h of t.all) is(yield* h.get("default_effort"), null)
    yield* t.syncAfter(t.a.set({ public_url: "https://a.example.com" }))
    is(yield* t.b.get("public_url"), null)
    assert.isFalse((yield* t.a.sync.entries).some((e) => /public_url|scratch_host|settings_sync|telemetry|vapid/.test(e.name)))
  })
  syncTest("a joining host whose id sorts last still takes the board's values, set before anyone synced", function* () {
    const rules: ReadonlyArray<ApprovalRule> = [{ tool: "Bash", decision: "never" }]
    const t = yield* board({ b: false, bId: "zz" }, (hub, a, b) =>
      Effect.gen(function* () {
        for (const h of [hub, a]) {
          yield* h.write("default_permission_mode", "plan")
          yield* h.setRules((yield* h.profile({ name: "work" })).id, rules, 5)
        }
        yield* b.write("default_permission_mode", "bypassPermissions")
        yield* b.write("default_model", "haiku")
        yield* b.profile({ name: "work" })
      }),
    )
    yield* t.syncAfter(t.settle([t.hub, t.a]), TestClock.adjust("3 millis"), t.b.set({ settings_sync: true }))
    for (const h of t.all) {
      const [work] = yield* h.profiles.list
      eq([yield* h.get("default_permission_mode"), yield* h.get("default_model")], ["plan", null])
      eq(work === undefined ? null : yield* h.saved(work.id), { rules, expiry_minutes: 5 })
    }
    eq(yield* lostAt(t.hub, "global/default_permission_mode"), ["bypassPermissions@zz@"])
    eq(yield* lostAt(t.hub, "global/default_model"), ["haiku@zz@"])
    yield* t.syncAfter(t.b.sync.resolve("global/default_model", Option.some("haiku")))
    is(yield* t.hub.get("default_model"), "haiku")
  })
  meshOpt({ bId: "zz" })("a setting changed while sync was off doesn't win over the board when sync comes back on", function* (t) {
    yield* t.syncAfter(t.a.set({ default_model: "sonnet" }))
    yield* t.syncPair(t.b.set({ settings_sync: false }), t.b.set({ default_model: "haiku", default_effort: "low" }), t.a.set({ default_model: "fable" }))
    is(yield* t.b.get("default_model"), "haiku")
    yield* t.syncAfter(t.b.set({ settings_sync: true }))
    for (const h of t.all) eq([yield* h.get("default_model"), yield* h.get("default_effort")], ["fable", null])
    eq(yield* lostAt(t.a, "global/default_model"), ["haiku@zz@"])
    eq(yield* lostAt(t.a, "global/default_effort"), ["low@zz@"])
    yield* t.syncAfter(t.b.set({ default_effort: "max" }))
    is(yield* t.a.get("default_effort"), "max")
  })
  meshOpt({ hub: false, a: false, b: false, bId: "zz" }, (_hub, _a, b) =>
    Effect.andThen(b.write("default_permission_mode", "bypassPermissions"), b.write("default_model", "haiku")),
  )("a host that synced alone, switched it off and joins later takes the board's values", function* (t) {
    yield* t.syncPair(t.b.set({ settings_sync: true }), t.b.set({ default_effort: "low" }), t.exchange, t.b.set({ settings_sync: false }))
    yield* t.syncPair(t.hub.set({ settings_sync: true }), t.a.set({ settings_sync: true }))
    yield* t.syncAfter(t.b.set({ settings_sync: true }))
    for (const h of t.all) eq([yield* h.get("default_permission_mode"), yield* h.get("default_model"), yield* h.get("default_effort")], [null, null, null])
    eq(yield* lostAt(t.hub, "global/default_permission_mode"), ["bypassPermissions@zz@"])
    eq(yield* lostAt(t.hub, "global/default_model"), ["haiku@zz@"])
    eq(yield* lostAt(t.hub, "global/default_effort"), ["low@zz@"])
  })
  meshOpt({ hub: false })("a hub with sync off exchanges nothing, and only hosts with the capability on this protocol take part", function* (off) {
    yield* off.a.set({ default_model: "sonnet" })
    yield* off.exchange
    const h = { host_id: HostId.make("b"), name: "b", protocol: PROTOCOL, version: "1", commit: null, agents: true, updates_from: null }
    eq([yield* off.b.get("default_model"), yield* off.hub.get("default_model")], [null, null])
    const caps = [
      takesPart({ ...h, capabilities: ["settings_sync"] }),
      takesPart({ ...h, capabilities: [] }),
      takesPart({ ...h, protocol: PROTOCOL + 1, capabilities: ["settings_sync"] }),
    ]
    eq(caps, [true, false, false])
  })
  meshTest("a profile's settings go by its name, and a profile one host has is made on the others (HE-46)", function* (t) {
    const [pa, other, pb] = [yield* t.a.profile({ name: "work" }), yield* t.a.profile({ name: "personal" }), yield* t.b.profile({ name: "work" })]
    assert.notStrictEqual(pa.id, pb.id)
    const rules: ReadonlyArray<ApprovalRule> = [{ tool: "Bash", decision: "never" }]
    yield* t.syncAfter(
      t.settle(),
      t.a.patch(pa.id, { limit_wait: true, default_model: "opus", agent_access: ["personal"], tint: "#7c7cf8" }),
      t.a.patch(other.id, { merge_approval: true }),
      t.a.setRules(pa.id, rules, 5),
    )
    const work = yield* pGet(t.b, pb.id)
    eq([work.limit_wait, work.default_model, work.tint], [true, "opus", "#7c7cf8"])
    eq(work.agent_access, ["personal"])
    eq(yield* t.b.saved(pb.id), { rules, expiry_minutes: 5 })
    assert.isFalse((yield* t.b.sync.entries).some((e) => /claude_config_ids|clone_dir|asana_token|asana_user|assistant_host/.test(e.name)))
    for (const h of [t.hub, t.b]) assert.isTrue((yield* findP(h, "personal"))?.merge_approval, h.id)
    yield* noLost(t.hub)
    const personalOnB = yield* pId(t.b, "personal")
    yield* t.syncAfter(t.b.task(personalOnB), t.a.patch(other.id, { name: "home", merge_approval: false }))
    for (const h of [t.hub, t.b]) eq(yield* pNames(h), ["home", "work"], h.id)
    const homeOnB = yield* findP(t.b, "home")
    eq([homeOnB?.id, homeOnB?.merge_approval, (yield* t.b.entry("profile/personal/exists"))?.value], [personalOnB, false, { renamed_to: "home" }])
    yield* t.syncAfter(t.a.patch(other.id, { name: "house" }))
    is((yield* pGet(t.b, personalOnB)).name, "house")
    yield* noLost(t.hub)
  })
  meshTest("a name a profile left is taken again, removed again, and the profile that left it stays (HE-46 review)", function* (t) {
    const alpha = yield* t.a.profile({ name: "alpha" })
    yield* t.syncAfter(t.settle(), t.a.patch(alpha.id, { name: "beta" }))
    yield* t.a.patch(alpha.id, { tint: "#aa0000" })
    const betaOnB = yield* pId(t.b, "beta")
    const again = yield* t.a.profile({ name: "alpha" })
    yield* t.syncAfter(t.a.sync.observe)
    yield* t.syncAfter(delP(t.a, again.id))
    for (const h of [t.hub, t.b]) eq(yield* pNames(h), ["beta"], h.id)
    const still = yield* pGet(t.b, betaOnB)
    eq([still.name, still.tint, (yield* pGet(t.a, alpha.id)).tint], ["beta", "#aa0000", "#aa0000"])
  })
  meshTest("a rename that changes only the case is taken, with what follows it (HE-46 review)", function* (t) {
    const p = yield* t.a.profile({ name: "test" })
    yield* t.settle()
    const onB = yield* pId(t.b, "test")
    yield* t.syncAfter(t.a.patch(p.id, { name: "Test" }))
    yield* t.syncAfter(t.a.patch(p.id, { tint: "#336699" }))
    const now = yield* pGet(t.b, onB)
    eq([now.name, now.tint], ["Test", "#336699"])
    eq(yield* pNames(t.b), ["Test"])
  })
  meshTest("a profile removed on one host is removed on the others, but never where it holds work (HE-46)", function* (t) {
    const pa = yield* t.a.profile({ name: "side" })
    yield* t.settle()
    const onB = yield* findP(t.b, "side")
    assert.isDefined(onB)
    yield* t.syncPair(t.b.task(ProfileId.make(onB?.id ?? "")), delP(t.a, pa.id))
    eq([(yield* findP(t.hub, "side")) !== undefined, (yield* findP(t.b, "side")) !== undefined], [false, true])
    yield* t.syncPair(t.b.sync.observe)
    assert.isUndefined(yield* findP(t.a, "side"))
  })
  meshTest("a profile removed elsewhere stays while it has a pen here, and goes with its folder once it has none (HE-46 review)", function* (t) {
    const pa = yield* t.a.profile({ name: "side" })
    yield* t.settle()
    const onB = yield* pId(t.b, "side")
    const pen = yield* Effect.orDie(t.b.pens.create({ profile_id: onB, name: "Ideas" }))
    yield* t.syncPair(delP(t.a, pa.id))
    eq([(yield* findP(t.b, "side")) !== undefined, yield* t.b.exists(t.b.folder(onB))], [true, true])
    const penNames = (yield* Effect.orDie(t.b.pens.list(onB))).map((p) => p.name)
    eq(penNames, ["Ideas"])
    yield* t.syncAfter(Effect.orDie(t.b.pens.delete(pen.id, Actor.user)))
    assert.isUndefined(yield* findP(t.b, "side"))
    const gone = yield* t.b.exists(t.b.folder(onB)).pipe(
      Effect.tap(() => Effect.yieldNow),
      Effect.repeat({ until: (there) => !there, times: 10_000 }),
    )
    assert.isFalse(gone)
  })
  meshTest("a change the server makes itself is a change, and a value a host can't take stays out of its settings", function* (t) {
    yield* t.syncAfter(t.settle(), t.a.write("default_model", "sonnet"))
    is(yield* t.b.get("default_model"), "sonnet")
    const e = Option.getOrThrow(Option.fromNullishOr(yield* t.a.entry("global/default_effort")))
    const newer: SyncEntry = {
      name: e.name,
      value: "galactic",
      vv: { ...e.vv, z: 1, a: 5 },
      changed_at: "2030-01-01T00:00:00.000Z",
      changed_by: "z",
      since: e.since,
      lost: e.lost,
    }
    eq([yield* t.a.sync.merge([newer]), yield* t.a.get("default_effort")], [1, null])
    yield* t.settle()
    eq(yield* t.b.entry("global/default_effort"), newer)
    yield* t.syncAfter(t.a.set({ default_effort: "low" }))
    const after = yield* t.b.entry("global/default_effort")
    eq([yield* t.b.get("default_effort"), after?.vv["z"], after?.vv["a"]], ["low", 1, 6])
  })
  syncTest("a host says whether sync is on (unless switched off), and once on its entries are its values from before sync", function* () {
    const h = yield* boardAs("h")
    assert.isTrue((yield* h.sync.status).enabled)
    yield* h.set({ settings_sync: false })
    eq(yield* h.sync.status, { enabled: false, host_id: HostId.make("h"), entries: [] })
    yield* h.set({ settings_sync: true })
    const got = yield* h.sync.status
    assert.isTrue(got.enabled && got.entries.every((e) => e.changed_at === "" && Object.keys(e.vv).join() === "h"))
    assert.include(
      got.entries.map((e) => e.name),
      "global/default_permission_mode",
    )
    yield* h.set({ settings_sync: false })
    eq((yield* h.sync.status).entries, [])
    assert.isTrue(Exit.isFailure(yield* Effect.exit(h.sync.resolve("global/default_model", Option.none()))))
  })
})

const skill = (name: string, body = "Do it this way.") => `---\nname: ${name}\ndescription: ${name} for the fleet.\n---\n\n${body}\n`
const namesOf = (xs: ReadonlyArray<string>) => xs.map((x) => x.split("|")[0])

describe("settings sync of the hosts' global skills and MCP servers (HE-46)", () => {
  meshTest("a skill or server added, changed or removed on one host is the same on the others", function* (t) {
    yield* t.settle()
    const added = yield* t.a.noted(t.a.tools.addSkill(null, { content: skill("deploy") }))
    yield* t.syncAfter(t.b.noted(t.b.tools.addServer(null, { name: "docs", config: { type: "http", url: "https://docs.example.com/mcp" } })))
    for (const h of t.all) {
      eq(yield* h.skills, [`deploy|${skill("deploy")}|true`], h.id)
      eq(yield* h.servers, ["docs|https://docs.example.com/mcp|false"], h.id)
    }
    const sid = (yield* t.b.tools.global).skills[0]?.id ?? ""
    yield* t.syncAfter(t.b.noted(t.b.tools.updateSkill(null, sid, { content: skill("deploy", "Use the script."), enabled: false })))
    eq(yield* t.a.skills, [`deploy|${skill("deploy", "Use the script.")}|false`])
    const mid = (yield* t.hub.tools.global).mcp_servers[0]?.id ?? ""
    yield* t.syncAfter(t.a.noted(t.a.tools.removeSkill(null, added.id)), t.hub.noted(t.hub.tools.updateServer(null, mid, { auto_allow: true })))
    for (const h of t.all) {
      eq(yield* h.skills, [], h.id)
      eq(yield* h.servers, ["docs|https://docs.example.com/mcp|true"], h.id)
    }
  })
  meshOpt({ b: false }, (hub, a, b) =>
    Effect.all(
      [
        hub.tools.addSkill(null, { content: skill("review") }),
        a.tools.addSkill(null, { content: skill("release") }),
        b.tools.addSkill(null, { content: skill("release", "Theirs.") }),
        b.tools.addServer(null, { name: "local", config: { command: "local-mcp" } }),
      ],
      { concurrency: 1 },
    ).pipe(Effect.orDie, Effect.asVoid),
  )("a host's skills and servers from before it synced join the others', and nothing it lacks is taken for removed", function* (t) {
    yield* t.settle([t.hub, t.a])
    eq(namesOf(yield* t.a.skills), ["release", "review"])
    eq(namesOf(yield* t.b.skills), ["release"])
    eq(yield* t.hub.servers, [])
    yield* t.syncAfter(TestClock.adjust("1 second"), t.b.write("settings_sync", null), t.b.sync.observe)
    const want = [`release|${skill("release")}|true`, `review|${skill("review")}|true`]
    for (const h of t.all) {
      eq(yield* h.skills, want, h.id)
      eq(namesOf(yield* h.servers), ["local"], h.id)
    }
  })
  meshTest("a skill a host can't take stays as it is there, and one it lacks isn't made from nothing", function* (t) {
    yield* t.settle()
    yield* t.b.sync.merge([
      remote("skill/deploy", { content: skill("other"), enabled: true }),
      remote("mcp_server/odd", { config: {}, enabled: true, auto_allow: false }),
    ])
    yield* t.a.sync.merge([remote("skill/gone", null)])
    eq([...(yield* t.b.skills), ...(yield* t.b.servers)], [])
    is((yield* t.a.entry("skill/gone"))?.changed_by, "x")
  })
})

const skillRepo = (name: string) =>
  Effect.gen(function* () {
    const [fs, dir] = [yield* FileSystem.FileSystem, `${yield* tempDir}/repo`]
    yield* fs.makeDirectory(dir, { recursive: true }).pipe(Effect.orDie)
    yield* git(dir, ["init", "-q", "-b", "main"])
    yield* fs.writeFileString(`${dir}/SKILL.md`, skill(name)).pipe(Effect.orDie)
    yield* git(dir, ["add", "-A"])
    yield* git(dir, ["commit", "-q", "-m", "init"])
    return dir
  })

describe("settings sync of the rest of the board (HE-46)", () => {
  meshTest("a skill source is cloned on every host, and its clone goes with it", function* (t) {
    const [fs, repo] = [yield* FileSystem.FileSystem, yield* skillRepo("lint-rules")]
    yield* t.settle()
    const added = yield* t.a.noted(t.a.tools.addSource({ url: repo }))
    yield* t.settle()
    eq(
      (yield* t.b.tools.global).skill_sources.map((x) => `${x.url}|${x.commit}`),
      [`${repo}|`],
    )
    yield* t.b.tools.catchUp
    const onB = yield* t.b.tools.global
    const clone = `${t.b.clones}/${onB.skill_sources[0]?.id}`
    eq(
      onB.skills.map((x) => x.name),
      ["lint-rules"],
    )
    eq([onB.skill_sources[0]?.commit !== "", yield* fs.exists(clone), yield* t.b.entry("skill/lint-rules")], [true, true, undefined])
    yield* t.syncAfter(t.a.noted(t.a.tools.removeSource(added.source.id)))
    eq((yield* t.b.tools.global).skill_sources, [])
    yield* t.b.tools.catchUp
    assert.isFalse(yield* fs.exists(clone))
  })
  meshTest("a profile's configs, reviewers and skill switches go by name; a config's options by its name", function* (t) {
    const [mainA, mainB] = [yield* cfg(t.a, "main", "/a/claude"), yield* cfg(t.b, "main", "/b/claude")]
    yield* cfg(t.hub, "other", "/hub/claude")
    const work = yield* t.a.profile({ name: "work", claude_config_ids: [mainA.id] })
    const x = yield* t.a.noted(t.a.tools.addSkill(null, { content: skill("deploy") }))
    yield* t.syncAfter(
      t.settle(),
      t.a.patch(work.id, { reviewers: [{ claude_config_id: mainA.id, model: "opus", effort: null }] }),
      t.a.noted(t.a.tools.setSwitch({ scope: "profile", scope_id: work.id, item_id: x.id, enabled: true })),
      t.a.noted(t.a.configs.update(mainA.id, { show_usage: false, restart_window: true, api_url: "http://localhost:8317", api_key: "sk-a" })),
    )
    const onB = yield* findP(t.b, "work")
    const onBId = ProfileId.make(onB?.id ?? "")
    const bGlobal = yield* t.b.tools.global
    const xOnB = bGlobal.skills.find((k) => k.name === "deploy")
    const bMain = (yield* Effect.orDie(t.b.configs.list)).find((c) => c.id === mainB.id)
    eq(onB?.claude_config_ids, [mainB.id])
    eq(
      onB?.reviewers?.map((r) => `${r.claude_config_id}:${r.model}`),
      [`${mainB.id}:opus`],
    )
    eq(bGlobal.profile_switches[onBId], { [xOnB?.id ?? ""]: true })
    eq([bMain?.show_usage, bMain?.restart_window, bMain?.config_dir, bMain?.api_url ?? null], [false, true, "/b/claude", null])
    eq((yield* findP(t.hub, "work"))?.claude_config_ids, [])
    eq((yield* findP(t.a, "work"))?.claude_config_ids, [mainA.id])
    yield* noLost(t.a)
    const [extra, laptop] = [yield* cfg(t.a, "extra", "/a/extra"), yield* cfg(t.b, "b-laptop", "/b/laptop")]
    yield* t.syncAfter(
      t.a.patch(work.id, { claude_config_ids: [mainA.id, extra.id] }),
      t.b.patch(onBId, { claude_config_ids: [mainB.id, laptop.id], assistant_config_id: mainB.id }),
    )
    eq((yield* pGet(t.a, work.id)).claude_config_ids, [mainA.id, extra.id])
    eq((yield* pGet(t.b, onBId)).claude_config_ids, [mainB.id, laptop.id])
    yield* t.syncAfter(t.a.patch(work.id, { claude_config_ids: [extra.id] }))
    const after = yield* pGet(t.b, onBId)
    eq(after.claude_config_ids, [laptop.id])
    is(after.assistant_config_id, null)
    yield* t.syncAfter(t.b.patch(onBId, { claude_config_ids: [mainB.id, laptop.id] }), t.a.patch(work.id, { claude_config_ids: [mainA.id, extra.id] }))
    yield* t.syncAfter(t.a.noted(t.a.configs.update(mainA.id, { name: "primary" })))
    eq((yield* pGet(t.b, onBId)).claude_config_ids, [mainB.id, laptop.id])
    yield* t.syncAfter(t.a.noted(t.a.configs.delete(extra.id)))
    eq((yield* pGet(t.b, onBId)).claude_config_ids, [mainB.id, laptop.id])
  })

  meshTest("deleting a profile after a pen kept it on another host does not wipe its synced fields", function* (t) {
    const pa = yield* t.a.profile({ name: "side" })
    yield* t.a.patch(pa.id, { default_model: "sonnet", limit_wait: true, merge_approval: true })
    yield* t.settle()
    const onB = yield* findP(t.b, "side")
    const pen = yield* Effect.orDie(t.b.pens.create({ profile_id: ProfileId.make(onB?.id ?? ""), name: "Ideas" }))
    yield* Effect.orDie(t.a.profiles.delete(pa.id))
    yield* t.a.sync.observe
    yield* t.settle([t.hub, t.a])
    yield* t.settle()
    yield* Effect.orDie(t.b.pens.delete(pen.id, Actor.user))
    yield* t.settle()
    yield* t.settle()
    is((yield* t.hub.entry("profile/side/default_model"))?.value, "sonnet")
    yield* t.hub.profile({ name: "side" })
    yield* t.settle()
    yield* t.settle()
    for (const h of [t.hub, t.a, t.b]) {
      const p = yield* findP(h, "side")
      eq([p?.default_model, p?.limit_wait, p?.merge_approval], ["sonnet", true, true], h.id)
    }
  })
})
