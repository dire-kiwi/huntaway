import { Effect, Option, Result, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import {
  AgentConfigId,
  ApprovalRule,
  Effort,
  EXPERIMENTS,
  experimentKey,
  HostEffort,
  ImageGenerator,
  McpServerId,
  PermissionMode,
  ProfileId,
  Reviewer,
  SkillId,
  SkillSourceId,
  TerminalTool,
} from "@huntaway/contracts"
import type { Profile, ProfileId as ProfileIdType } from "@huntaway/contracts"
import { AgentToolsRepo } from "../../agents/AgentToolsRepo.ts"
import { checkRef, checkServerConfig, checkServerName, checkSkill, checkSubdir, normalizeUrl, sourceName } from "../../agents/agentTools/validation.ts"
import { ApprovalRules } from "../../agents/ApprovalRules.ts"
import { ApprovalRulesRepo } from "../../agents/ApprovalRulesRepo.ts"
import { BuiltinSkills } from "../../agents/BuiltinSkills.ts"
import { checkRules } from "../../agents/rules.ts"
import { nowTimestamp } from "../../platform/columns.ts"
import { Events } from "../../platform/Events.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AgentConfigs } from "../../profiles/AgentConfigs.ts"
import { assistantAgentMoved, startsChanged } from "../../profiles/assistantStart.ts"
import { checkAgentAccess, checkTint, parseGithubAccount, reviewersValue } from "../../profiles/checks.ts"
import { ProfileRepo } from "../../profiles/ProfileRepo.ts"
import type { ProfileColumns } from "../../profiles/ProfileRepo.ts"
import { ThreadRepick } from "../../profiles/ThreadRepick.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { SettingsRepo } from "../../settings/SettingsRepo.ts"

export class Refused extends Schema.TaggedError<Refused, { readonly brand: unique symbol }>()("Refused", { reason: Schema.String }) {}
export type FieldEvent =
  | { readonly _tag: "settings" }
  | { readonly _tag: "profiles" }
  | { readonly _tag: "rules"; readonly profile: ProfileIdType }
  | { readonly _tag: "tools" }
export type Field = {
  readonly name: string
  readonly read: Effect.Effect<unknown>
  readonly write: (v: unknown) => Effect.Effect<void, Refused>
  readonly event: FieldEvent
  readonly absentUnknown?: boolean
}

export const SETTING = "settings_sync"
export const SINCE = "settings_sync_since"
export const profilePrefix = (name: string) => `profile/${encodeURIComponent(name)}/`
const configPrefix = (name: string) => `config/${encodeURIComponent(name)}/`
const [EXISTS, SKILL, SERVER, SOURCE] = ["exists", "skill/", "mcp_server/", "skill_source/"]

const refuse = (reason: string) => Effect.fail(new Refused({ reason }))
const refuseWith = (reason: string) => Effect.mapError(() => new Refused({ reason }))
const refuseReason = Effect.mapError((e: { readonly reason: string }) => new Refused({ reason: e.reason }))
const stringOrNull = (v: unknown): Effect.Effect<string | null, Refused> =>
  v === null || typeof v === "string" ? Effect.succeed(v) : refuse("must be a string or null")
const oneOf =
  (list: ReadonlyArray<string>) =>
  (v: unknown): Effect.Effect<string | null, Refused> =>
    v === null || (typeof v === "string" && list.includes(v)) ? Effect.succeed(v) : refuse(`must be one of ${list.join(", ")}`)
const bool = (v: unknown): Effect.Effect<boolean, Refused> => (typeof v === "boolean" ? Effect.succeed(v) : refuse("must be true or false"))
const isEffort = Schema.is(Effort)
const sameName = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()
const sourceKey = (s: { readonly url: string; readonly ref: string | null; readonly subdir: string | null }) => `${s.url}|${s.ref ?? ""}|${s.subdir ?? ""}`

const decodeTools = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Array(TerminalTool)))
const decodeRules = Schema.decodeUnknownEffect(Schema.Struct({ rules: Schema.Array(ApprovalRule), expiry_minutes: Schema.Int }))
const SyncedReviewer = Schema.Struct({ ...Reviewer.fields, claude_config_id: Schema.NullOr(Schema.String) })
const decodeReviewers = Schema.decodeUnknownEffect(Schema.NullOr(Schema.Array(SyncedReviewer)))
const decodeRenamed = Schema.decodeUnknownEffect(Schema.Struct({ renamed_to: Schema.String }))
const decodeSwitches = Schema.decodeUnknownEffect(Schema.Record(Schema.String, Schema.Boolean))
const decodeSkill = Schema.decodeUnknownEffect(Schema.Struct({ content: Schema.String, enabled: Schema.Boolean }))
const decodeServer = Schema.decodeUnknownEffect(Schema.Struct({ config: Schema.Unknown, enabled: Schema.Boolean, auto_allow: Schema.Boolean }))
const decodeSource = Schema.decodeUnknownEffect(Schema.Struct({ url: Schema.String, ref: Schema.NullOr(Schema.String), subdir: Schema.NullOr(Schema.String) }))

const namesBetween = (known: Iterable<string>, prefix: string, suffix = "", slashOk = false): ReadonlyArray<string> => {
  const out: Array<string> = []
  for (const n of known) {
    if (!n.startsWith(prefix) || !n.endsWith(suffix) || n.length <= prefix.length + suffix.length) continue
    const part = n.slice(prefix.length, suffix === "" ? undefined : n.length - suffix.length)
    if (!slashOk && part.includes("/")) continue
    try {
      const d = decodeURIComponent(part)
      if (d) out.push(d)
    } catch {}
  }
  return out
}

const withConfigs = <C>(list: ReadonlyArray<Reviewer | typeof SyncedReviewer.Type>, as: (id: string | null) => C) =>
  list.map((r) => ({
    claude_config_id: as(r.claude_config_id),
    model: r.model,
    effort: r.effort,
    ...(r.name === undefined ? {} : { name: r.name }),
    ...(r.skills === undefined ? {} : { skills: r.skills }),
    ...(r.prompt === undefined ? {} : { prompt: r.prompt }),
  }))

const GLOBAL: ReadonlyArray<readonly [string, (v: unknown) => Effect.Effect<string | null, Refused>]> = [
  ["default_model", stringOrNull],
  ["default_effort", oneOf(HostEffort.literals)],
  ["default_permission_mode", oneOf(PermissionMode.literals)],
  ["image_generator", oneOf(ImageGenerator.literals)],
  ["release_prereleases", oneOf(["true"])],
  [
    "terminal_tools",
    (v) =>
      v === null
        ? Effect.succeed(null)
        : typeof v === "string"
          ? Effect.as(decodeTools(v).pipe(refuseWith("must be a JSON list of {id, name, command}")), v)
          : refuse("must be a JSON list or null"),
  ],
  ...EXPERIMENTS.map((e) => [experimentKey(e.id), oneOf(["true"])] as const),
]

type ProfileField = { readonly read: (p: Profile) => unknown; readonly columns: (v: unknown, name: string) => Effect.Effect<ProfileColumns, Refused> }
const trimmed = (key: "default_model" | "default_output_style" | "assistant_model"): readonly [string, ProfileField] => [
  key,
  { read: (p) => p[key] ?? null, columns: (v) => Effect.map(stringOrNull(v), (s) => ({ [key]: s?.trim() || null })) },
]
const flag = (
  key: "limit_wait" | "limit_switch" | "merge_approval" | "require_pr_approval" | "asana_enabled" | "telemetry" | "telemetry_titles",
): readonly [string, ProfileField] => [key, { read: (p) => p[key], columns: (v) => Effect.map(bool(v), (b) => ({ [key]: b })) }]

const PROFILE: ReadonlyArray<readonly [string, ProfileField]> = [
  ...(["default_model", "default_output_style", "assistant_model"] as const).map(trimmed),
  [
    "assistant_effort",
    { read: (p) => p.assistant_effort ?? null, columns: (v) => Effect.map(oneOf(Effort.literals)(v), (e) => ({ assistant_effort: isEffort(e) ? e : null })) },
  ],
  [
    "github_account",
    {
      read: (p) => p.github_account,
      columns: (v) =>
        Effect.flatMap(stringOrNull(v), (s) => {
          const account = s?.trim() || null
          return account !== null && parseGithubAccount(account) === null ? refuse("must be a GitHub login") : Effect.succeed({ github_account: account })
        }),
    },
  ],
  [
    "tint",
    {
      read: (p) => p.tint,
      columns: (v) =>
        v === null || typeof v === "string" ? Effect.map(checkTint(v).pipe(refuseReason), (tint) => ({ tint })) : refuse("must be a colour or null"),
    },
  ],
  ...(["limit_wait", "limit_switch", "merge_approval", "require_pr_approval", "asana_enabled", "telemetry", "telemetry_titles"] as const).map(flag),
  [
    "agent_access",
    {
      read: (p) => p.agent_access,
      columns: (v, name) =>
        Array.isArray(v) && v.every((x) => typeof x === "string")
          ? Effect.succeed({ agent_access: checkAgentAccess(name, v) })
          : refuse("must be a list of profile names"),
    },
  ],
]

const toolField = <T>(
  prefix: string,
  key: string,
  find: Effect.Effect<T | undefined>,
  read: (x: T) => unknown,
  remove: (x: T) => Effect.Effect<unknown>,
  upsert: (had: T | undefined, value: unknown) => Effect.Effect<void, Refused>,
): Field => ({
  name: prefix + encodeURIComponent(key),
  read: Effect.map(find, (x) => (x === undefined ? null : read(x))),
  write: (value) => Effect.flatMap(find, (had) => (value === null ? (had === undefined ? Effect.void : Effect.asVoid(remove(had))) : upsert(had, value))),
  event: { _tag: "tools" },
  absentUnknown: true,
})

export const makeFields = Effect.gen(function* () {
  const settings = yield* SettingsRepo
  const hostSettings = yield* HostSettings
  const profiles = yield* ProfileRepo
  const configRepo = yield* AgentConfigRepo
  const threadRepick = yield* ThreadRepick
  const toolRepo = yield* AgentToolsRepo
  const builtins = yield* BuiltinSkills
  const rulesRepo = yield* ApprovalRulesRepo
  const approvalRules = yield* ApprovalRules
  const configs = yield* AgentConfigs
  const events = yield* Events
  const newId = Effect.orDie((yield* SecureRandom.SecureRandom).uuidV4())

  const byName = (name: string) => Effect.map(profiles.list, (all) => all.find((p) => p.name === name))
  const configNames = Effect.map(configRepo.list, (all) => {
    const nameOf = new Map(all.map((c) => [String(c.id), c.name]))
    const idOf = new Map<string, AgentConfigRow>()
    for (const c of all) if (!idOf.has(c.name)) idOf.set(c.name, c)
    return {
      name: (id: string | null) => (id === null ? null : (nameOf.get(id) ?? null)),
      id: (name: string | null) => (name === null ? null : (idOf.get(name)?.id ?? null)),
      ids: new Set(all.map((c) => String(c.id))),
    }
  })

  const profileCol = (
    p: Profile,
    key: string,
    read: (row: Profile) => Effect.Effect<unknown>,
    columns: (v: unknown, row: Profile) => Effect.Effect<ProfileColumns, Refused>,
  ): Field => {
    const current = Effect.map(profiles.get(p.id), Option.getOrNull)
    return {
      name: profilePrefix(p.name) + key,
      read: Effect.flatMap(current, (row) => (row === null ? Effect.succeed(null) : read(row))),
      write: (v) => Effect.flatMap(current, (row) => (row === null ? Effect.void : Effect.flatMap(columns(v, row), (cols) => profiles.update(row.id, cols)))),
      event: { _tag: "profiles" },
    }
  }

  const reviewers = (p: Profile, key: "reviewers" | "summarizers") =>
    profileCol(
      p,
      key,
      (row) => Effect.map(configNames, (c) => (row[key] === null ? null : withConfigs(row[key], c.name))),
      (v, row) =>
        Effect.gen(function* () {
          const given = yield* decodeReviewers(v).pipe(refuseWith("must be a list of reviewers"))
          const c = yield* configNames
          const list = given === null ? null : withConfigs(given, c.id)
          return {
            [key]: yield* reviewersValue(list, { saved: row[key] ?? [], configs: c.ids, summarizers: key === "summarizers", defaultsToo: true }).pipe(
              refuseReason,
            ),
          }
        }),
    )

  const configOf = (p: Profile, key: "assistant_config_id" | "threads_config_id") =>
    profileCol(
      p,
      key,
      (row) => Effect.map(configNames, (c) => c.name(row[key])),
      (v, row) =>
        Effect.gen(function* () {
          if (v !== null && typeof v !== "string") return yield* refuse("must be a config's name or null")
          const id = (yield* configNames).id(v)
          if (v !== null && id === null) return yield* refuse(`there's no config ${v} on this host`)
          if (id !== null && !row.claude_config_ids.includes(AgentConfigId.make(id))) return yield* refuse(`${v} isn't one of the profile's configs here`)
          return { [key]: id === null ? null : AgentConfigId.make(id) }
        }),
    )

  const takeOnOrOff = Effect.fnUntraced(function* (
    row: Profile,
    columns: { readonly claude_config_ids: ReadonlyArray<AgentConfigId>; readonly assistant_config_id?: null; readonly threads_config_id?: null },
  ) {
    const agents = new Map((yield* configRepo.list).map((c) => [String(c.id), c.agent] as const))
    const after = {
      claude_config_ids: columns.claude_config_ids,
      assistant_config_id: columns.assistant_config_id === undefined ? row.assistant_config_id : null,
    }
    yield* profiles.update(row.id, { ...columns, ...(assistantAgentMoved(row, after, agents) ? { assistant_model: null, assistant_effort: null } : {}) })
    const saved = Option.getOrNull(yield* profiles.get(row.id))
    if (saved !== null) yield* threadRepick.repick(row.id, startsChanged(row, saved))
  })

  const configOn = (p: Profile, config: string): Field => {
    const current = Effect.map(profiles.get(p.id), Option.getOrNull)
    return {
      name: `${profilePrefix(p.name)}config/${encodeURIComponent(config)}`,
      read: Effect.gen(function* () {
        const row = yield* current
        if (row === null) return null
        const c = yield* configNames
        return row.claude_config_ids.some((id) => c.name(id) === config) ? true : null
      }),
      write: (v) =>
        Effect.gen(function* () {
          const row = yield* current
          if (row === null) return yield* Effect.void
          const c = yield* configNames
          const has = row.claude_config_ids
          if (v === true) {
            const id = c.id(config)
            if (id === null) return yield* refuse(`there's no config ${config} on this host`)
            return yield* has.includes(AgentConfigId.make(id)) ? Effect.void : takeOnOrOff(row, { claude_config_ids: [...has, AgentConfigId.make(id)] })
          }
          if (v !== null) return yield* refuse("must be true or null")
          const left = has.filter((id) => c.name(id) !== config)
          if (left.length === has.length) return yield* Effect.void
          const stays = (id: AgentConfigId | null) => id === null || left.includes(id)
          return yield* takeOnOrOff(row, {
            claude_config_ids: left,
            ...(stays(row.assistant_config_id) ? {} : { assistant_config_id: null }),
            ...(stays(row.threads_config_id) ? {} : { threads_config_id: null }),
          })
        }),
      event: { _tag: "profiles" },
      absentUnknown: true,
    }
  }

  const switches = (p: Profile): Field => {
    const items = Effect.gen(function* () {
      const own = yield* toolRepo.skills(null)
      const skills = [...own, ...builtins.skills.filter((b) => !own.some((s) => s.name === b.name))].map((s) => [String(s.id), `skill:${s.name}`] as const)
      return new Map([...skills, ...(yield* toolRepo.servers(null)).map((s) => [String(s.id), `mcp:${s.name}`] as const)])
    })
    return {
      name: `${profilePrefix(p.name)}tool_switches`,
      read: Effect.gen(function* () {
        const row = Option.getOrNull(yield* profiles.get(p.id))
        if (row === null) return null
        const named = yield* items
        return Object.fromEntries(
          Object.entries(yield* toolRepo.switches("profile", row.id)).flatMap(([id, on]) => {
            const name = named.get(id)
            return name === undefined ? [] : [[name, on]]
          }),
        )
      }),
      write: (v) =>
        Effect.gen(function* () {
          const want = yield* decodeSwitches(v ?? {}).pipe(refuseWith("must be {skill:<name> or mcp:<name>: on}"))
          const have = yield* toolRepo.switches("profile", p.id)
          for (const [id, name] of yield* items) {
            const on = want[name]
            if (on === undefined ? have[id] !== undefined : have[id] !== on) yield* toolRepo.setSwitch("profile", p.id, id, on ?? null)
          }
        }),
      event: { _tag: "tools" },
    }
  }

  const exists = (name: string): Field => ({
    name: profilePrefix(name) + EXISTS,
    read: Effect.gen(function* () {
      if ((yield* byName(name)) !== undefined) return true
      const id = yield* profiles.formerly(name)
      const now = id === null ? null : Option.getOrNull(yield* profiles.get(id))
      return now === null ? null : { renamed_to: now.name }
    }),
    write: (v) =>
      Effect.gen(function* () {
        const p = yield* byName(name)
        if (v === true) {
          if (p !== undefined) return yield* Effect.void
          if ((yield* profiles.list).some((o) => sameName(o.name, name))) return yield* refuse("a profile of that name in another case is here")
          return yield* profiles.insert(ProfileId.make(yield* newId), yield* nowTimestamp, { name, claude_config_ids: [] })
        }
        if (v !== null) {
          const to = yield* decodeRenamed(v).pipe(refuseWith("must be true, null or {renamed_to}"))
          if (p === undefined) return yield* Effect.void
          const there = yield* byName(to.renamed_to)
          if (there !== undefined) {
            if ((yield* profiles.holds(there.id)) > 0) return yield* refuse(`a profile ${to.renamed_to} that holds work here is here too`)
            yield* profiles.delete(there.id)
          } else if ((yield* profiles.list).some((o) => o.id !== p.id && sameName(o.name, to.renamed_to)))
            return yield* refuse(`a profile ${to.renamed_to} in another case is here`)
          yield* profiles.update(p.id, { name: to.renamed_to })
          return yield* profiles.renamed(p.id, name)
        }
        if (p === undefined) return yield* Effect.void
        if ((yield* profiles.holds(p.id)) > 0)
          return yield* refuse("it holds projects, tasks, automations, pens or documents on this host, which sync doesn't delete")
        return yield* Effect.asVoid(profiles.delete(p.id))
      }),
    event: { _tag: "profiles" },
    absentUnknown: true,
  })

  const configField = (c: AgentConfigRow, key: "show_usage" | "restart_window"): Field => ({
    name: configPrefix(c.name) + key,
    read: Effect.map(configRepo.get(c.id), (o) => (Option.isNone(o) ? null : o.value[key])),
    write: (v) => Effect.flatMap(bool(v), (on) => configRepo.update(c.id, { [key]: on })),
    event: { _tag: "profiles" },
  })

  const skillField = (name: string) =>
    toolField(
      SKILL,
      name,
      Effect.map(toolRepo.skills(null), (all) => all.find((s) => s.name === name && s.source_id === null)),
      (s) => ({ content: s.content, enabled: s.enabled }),
      (s) => toolRepo.remove("agent_skills", null, s.id),
      (had, value) =>
        Effect.gen(function* () {
          const v = yield* decodeSkill(value).pipe(refuseWith("must be {content, enabled}"))
          const checked = checkSkill(v.content)
          if (Result.isFailure(checked)) return yield* refuse(checked.failure.reason)
          if (checked.success.name !== name) return yield* refuse(`names the skill ${checked.success.name}, not ${name}`)
          const at = yield* nowTimestamp
          if (had !== undefined) return yield* toolRepo.updateSkill(had.id, { name, content: v.content, enabled: v.enabled }, at)
          if (yield* toolRepo.nameTaken("agent_skills", null, name, null)) return yield* refuse("a skill source on this host has a skill of that name")
          return yield* toolRepo.insertSkill({ id: SkillId.make(yield* newId), project_id: null, name, content: v.content, enabled: v.enabled }, at)
        }),
    )

  const serverField = (name: string) =>
    toolField(
      SERVER,
      name,
      Effect.map(toolRepo.servers(null), (all) => all.find((s) => s.name === name)),
      (s) => ({ config: s.config, enabled: s.enabled, auto_allow: s.auto_allow }),
      (s) => toolRepo.remove("agent_mcp_servers", null, s.id),
      (had, value) =>
        Effect.gen(function* () {
          const v = yield* decodeServer(value).pipe(refuseWith("must be {config, enabled, auto_allow}"))
          const [named, config] = [checkServerName(name), checkServerConfig(v.config)]
          if (Result.isFailure(named)) return yield* refuse(named.failure.reason)
          if (Result.isFailure(config)) return yield* refuse(config.failure.reason)
          const row = { name, config: config.success, enabled: v.enabled, auto_allow: v.auto_allow }
          const at = yield* nowTimestamp
          return yield* had !== undefined ? toolRepo.updateServer(had.id, row, at) : toolRepo.insertServer(McpServerId.make(yield* newId), null, row, at)
        }),
    )

  const sourceField = (key: string) =>
    toolField(
      SOURCE,
      key,
      Effect.map(toolRepo.sources, (all) => all.find((s) => sourceKey(s) === key)),
      (s) => ({ url: s.url, ref: s.ref, subdir: s.subdir }),
      (s) => toolRepo.removeSource(s.id),
      (had, value) =>
        Effect.gen(function* () {
          if (had !== undefined) return yield* Effect.void
          const v = yield* decodeSource(value).pipe(refuseWith("must be {url, ref, subdir}"))
          const [url, ref, subdir] = [normalizeUrl(v.url), checkRef(v.ref), checkSubdir(v.subdir)]
          if (Result.isFailure(url) || Result.isFailure(ref) || Result.isFailure(subdir)) return yield* refuse("isn't a repository this host takes")
          if (sourceKey({ url: url.success, ref: ref.success, subdir: subdir.success }) !== key) return yield* refuse("names another source")
          return yield* toolRepo.insertSource(
            { id: SkillSourceId.make(yield* newId), url: url.success, ref: ref.success, subdir: subdir.success, name: sourceName(url.success), commit: "" },
            yield* nowTimestamp,
          )
        }),
    )

  return {
    fields: (given: Iterable<string>) =>
      Effect.gen(function* () {
        const known = [...given]
        const out: Array<Field> = GLOBAL.map(([key, check]) => ({
          name: `global/${key}`,
          read: settings.get(key),
          write: (v) => Effect.flatMap(check(v), (value) => settings.set(key, value)),
          event: { _tag: "settings" },
        }))
        const c = yield* configNames
        const seenProfiles = new Set<string>()
        for (const p of yield* profiles.list) {
          if (seenProfiles.has(p.name)) continue
          seenProfiles.add(p.name)
          const prefix = profilePrefix(p.name)
          const current = profiles.get(p.id)
          out.push(
            ...PROFILE.map(([key, field]): Field => ({
              name: prefix + key,
              read: Effect.map(current, Option.match({ onNone: () => null, onSome: (row) => field.read(row) ?? null })),
              write: (v) => Effect.flatMap(field.columns(v, p.name), (columns) => profiles.update(p.id, columns)),
              event: { _tag: "profiles" },
            })),
            {
              name: `${prefix}approval_rules`,
              read: rulesRepo.saved(p.id),
              write: (v) =>
                v === null
                  ? rulesRepo.save(p.id, null)
                  : decodeRules(v).pipe(
                      refuseWith("must be {rules, expiry_minutes}"),
                      Effect.flatMap((rules) => checkRules(rules).pipe(refuseReason)),
                      Effect.flatMap((rules) => rulesRepo.save(p.id, rules)),
                    ),
              event: { _tag: "rules", profile: p.id },
            },
            reviewers(p, "reviewers"),
            reviewers(p, "summarizers"),
            configOf(p, "assistant_config_id"),
            configOf(p, "threads_config_id"),
            switches(p),
          )
          const cfgNames = new Set([...p.claude_config_ids.flatMap((id) => c.name(id) ?? []), ...namesBetween(known, `${prefix}config/`)])
          for (const config of [...cfgNames].filter((name) => c.id(name) !== null).toSorted()) out.push(configOn(p, config))
          out.push(exists(p.name))
        }
        for (const name of namesBetween(known, "profile/", `/${EXISTS}`)) if (!seenProfiles.has(name)) out.push(exists(name))
        const seenConfigs = new Set<string>()
        for (const cfg of yield* configRepo.list) {
          if (seenConfigs.has(cfg.name)) continue
          seenConfigs.add(cfg.name)
          out.push(configField(cfg, "show_usage"), configField(cfg, "restart_window"))
        }
        const toolNames = (prefix: string, here: ReadonlyArray<string>) => [...new Set([...here, ...namesBetween(known, prefix, "", true)])].toSorted()
        out.push(
          ...toolNames(
            SKILL,
            (yield* toolRepo.skills(null)).filter((s) => s.source_id === null).map((s) => s.name),
          ).map(skillField),
          ...toolNames(
            SERVER,
            (yield* toolRepo.servers(null)).map((s) => s.name),
          ).map(serverField),
          ...toolNames(SOURCE, (yield* toolRepo.sources).map(sourceKey)).map(sourceField),
        )
        return out
      }),
    announce: (changed: ReadonlyArray<FieldEvent>) =>
      Effect.gen(function* () {
        if (changed.some((e) => e._tag === "settings")) yield* events.emit({ type: "settings_changed", settings: yield* hostSettings.get })
        if (changed.some((e) => e._tag === "profiles")) yield* configs.emitChanged
        if (changed.some((e) => e._tag === "tools")) yield* events.emit({ type: "agent_tools_changed" })
        for (const profile of new Set(changed.flatMap((e) => (e._tag === "rules" ? [e.profile] : [])))) {
          const view = yield* approvalRules.get(profile).pipe(Effect.option)
          if (Option.isSome(view)) yield* events.emit({ type: "approval_rules", profile_id: profile, rules: view.value })
        }
      }),
  }
})
