import { Context, Effect, Layer, Option, Stream } from "effect"
import { Invalid, Unavailable } from "@huntaway/contracts"
import type { HostId, SyncEntry, SyncLost } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { makeFields, SETTING, SINCE } from "./settingsSync/fields.ts"
import type { Field, FieldEvent } from "./settingsSync/fields.ts"
import { canon, checkEntries, mergeEntry, parseJson } from "./settingsSync/merge.ts"
import { SettingsSyncRepo } from "./SettingsSyncRepo.ts"
import type { SyncRow } from "./SettingsSyncRepo.ts"

type Row = { -readonly [K in keyof SyncRow]: SyncRow[K] } & { lost: Array<SyncLost> }
interface Pass {
  changed: boolean
  readonly events: Array<FieldEvent>
}

const rowOf = (e: SyncEntry, seen: string | null): Row => ({
  name: e.name,
  value: e.value,
  vv: e.vv,
  changed_at: e.changed_at,
  changed_by: e.changed_by,
  since: e.since,
  lost: [...e.lost],
  seen,
})
const entryOf = ({ seen: _seen, ...entry }: SyncRow): SyncEntry => entry
const off = new Unavailable({ what: "settings sync", reason: "settings sync is off on this host" })

const apply = (f: Field, r: Row, pass: Pass) =>
  Effect.gen(function* () {
    const before = canon(yield* f.read)
    if (before !== canon(r.value))
      yield* f.write(r.value).pipe(Effect.catch((e) => Effect.logWarning(`settings sync: ${r.name} stays as it is here: ${e.reason}`)))
    const after = canon(yield* f.read)
    if (after !== before) pass.events.push(f.event)
    r.seen = after
  })

export type SettingsSyncShape = Context.Service.Shape<typeof SettingsSync>

export class SettingsSync extends Context.Service<SettingsSync>()("huntaway-server/hosts/SettingsSync", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* SettingsSyncRepo
    const settings = yield* SettingsRepo
    const me: HostId = (yield* Identity).hostId
    const { fields, announce } = yield* makeFields

    const enabled = Effect.map(settings.get(SETTING), (v) => v !== "false")
    const rows = Effect.map(repo.all, (all) => new Map([...all].map(([name, r]) => [name, rowOf(r, r.seen)])))
    const done = (pass: Pass) => announce(pass.changed ? [...pass.events, { _tag: "settings" }] : pass.events)

    const stampRow = (r: Row, value: unknown, now: string, since: string, joining: boolean) => {
      r.value = value
      r.vv = joining ? { [me]: (r.vv[me] ?? 0) + 1 } : { ...r.vv, [me]: (r.vv[me] ?? 0) + 1 }
      r.changed_at = joining ? "" : now
      r.changed_by = me
      r.since = joining ? since : ""
      r.lost = []
    }

    const observeIn = (have: Map<string, Row>, pass: Pass, incoming: ReadonlyArray<string> = []) =>
      Effect.gen(function* () {
        const now = yield* nowTimestamp
        const kept = yield* settings.get(SINCE)
        const joining = kept === null
        const since = kept ?? now
        if (joining) {
          yield* settings.set(SINCE, since)
          for (const r of have.values()) {
            const hosts = Object.keys(r.vv)
            if (hosts.length === 1 && hosts[0] === me) {
              stampRow(r, r.value, now, since, true)
              yield* repo.put(r)
              pass.changed = true
            }
          }
        }
        const here = new Map((yield* fields([...have.keys(), ...incoming])).map((f) => [f.name, f]))
        for (const f of here.values()) {
          const cur = canon(yield* f.read)
          let r = have.get(f.name)
          if (r === undefined && f.absentUnknown === true && cur === "null") continue
          if (r === undefined) {
            r = { name: f.name, value: null, vv: {}, changed_at: "", changed_by: me, since, lost: [], seen: cur }
            stampRow(r, parseJson(cur), now, since, true)
            have.set(f.name, r)
          } else if (r.seen === null) {
            yield* apply(f, r, pass)
          } else if (r.seen !== cur) {
            stampRow(r, parseJson(cur), now, since, joining)
            r.seen = cur
          } else if (canon(r.value) !== cur) {
            yield* apply(f, r, pass)
            if (r.seen === cur) continue
          } else continue
          yield* repo.put(r)
          pass.changed = true
        }
        for (const r of have.values())
          if (r.seen !== null && !here.has(r.name)) {
            r.seen = null
            yield* repo.put(r)
          }
        return here
      })

    const observe = Effect.gen(function* () {
      if (!(yield* enabled)) {
        if ((yield* settings.get(SINCE)) !== null) yield* settings.set(SINCE, null)
        return
      }
      yield* db.tx(
        Effect.gen(function* () {
          const pass: Pass = { changed: false, events: [] }
          yield* observeIn(yield* rows, pass)
          pass.changed = false
          yield* done(pass)
        }),
      )
    }).pipe(Effect.withSpan("SettingsSync.observe"))

    const entries = Effect.gen(function* () {
      if (!(yield* enabled)) return []
      yield* observe
      return [...(yield* repo.all).values()].map(entryOf)
    })

    const status = Effect.gen(function* () {
      return { enabled: yield* enabled, host_id: me, entries: yield* entries }
    })

    return {
      enabled,
      observe,
      entries,
      status,
      merge: Effect.fn("SettingsSync.merge")(function* (given: ReadonlyArray<SyncEntry>) {
        if (!(yield* enabled)) return yield* off
        const incoming = yield* checkEntries(given)
        return yield* db.tx(
          Effect.gen(function* () {
            const pass: Pass = { changed: false, events: [] }
            const have = yield* rows
            const here = yield* observeIn(
              have,
              pass,
              incoming.map((e) => e.name),
            )
            let n = 0
            for (const e of incoming) {
              const local = have.get(e.name) ?? null
              const merged = mergeEntry(local, e)
              if (merged === local) continue
              const r = rowOf(merged, local?.seen ?? null)
              const f = here.get(r.name)
              if (f !== undefined) yield* apply(f, r, pass)
              yield* repo.put(r)
              have.set(r.name, r)
              n += 1
            }
            pass.changed = n > 0
            yield* done(pass)
            return n
          }),
        )
      }),
      resolve: Effect.fn("SettingsSync.resolve")(function* (name: string, value: Option.Option<unknown>) {
        if (!(yield* enabled)) return yield* off
        yield* db.tx(
          Effect.gen(function* () {
            const pass: Pass = { changed: false, events: [] }
            const have = yield* rows
            const here = yield* observeIn(have, pass)
            const r = have.get(name)
            if (r === undefined) return yield* new Invalid({ field: "name", reason: `no synced setting ${name}` })
            stampRow(
              r,
              Option.getOrElse(value, () => r.value),
              yield* nowTimestamp,
              "",
              false,
            )
            const f = here.get(name)
            if (f !== undefined) {
              const was = canon(yield* f.read)
              if (was !== canon(r.value)) yield* f.write(r.value).pipe(Effect.mapError((e) => new Invalid({ field: "value", reason: `${name} ${e.reason}` })))
              r.value = (yield* f.read) ?? null
              r.seen = canon(r.value)
              if (was !== r.seen) pass.events.push(f.event)
            }
            yield* repo.put(r)
            pass.changed = true
            return yield* done(pass)
          }),
        )
        return yield* status
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly observer = Layer.effectDiscard(
    Effect.gen(function* () {
      const sync = yield* SettingsSync
      const events = yield* Events
      const look = sync.observe.pipe(Effect.catchCause((cause) => Effect.logWarning("settings sync", cause)))
      yield* Effect.forkScoped(
        Effect.gen(function* () {
          const watch = yield* events.watch(undefined)
          yield* look
          yield* watch.live.pipe(
            Stream.filter(
              (e) => e.type === "settings_changed" || e.type === "profiles_changed" || e.type === "approval_rules" || e.type === "agent_tools_changed",
            ),
            Stream.runForEach(() => look),
          )
        }).pipe(Effect.scoped, Effect.forever),
      )
    }),
  )
}
