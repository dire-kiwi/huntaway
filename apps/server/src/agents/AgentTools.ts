import { Config, Context, DateTime, Effect, FileSystem, Layer, MutableHashMap, Option, Schema, Semaphore, Stream } from "effect"
import { SecureRandom } from "effect/crypto"
import { McpServerId, SkillId, SkillSourceId, threadKindOf } from "@huntaway/contracts"
import type {
  AgentToolSwitch,
  GlobalAgentTools,
  McpServer,
  McpServerInput,
  ProjectAgentTools,
  ProjectAgentToolsPatch,
  ProjectId,
  Skill,
  SkillInput,
  SkillSourceSynced,
  Task,
  TaskId,
  TaskSkill,
  TaskSkills,
  ThreadKindFields,
} from "@huntaway/contracts"
import { Git } from "../git/Git.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { expandHome } from "./adapterSupport.ts"
import { boardSkillsOff, effective, GOOGLE_SERVER, forgetSkill, mergeSeen, reportedSkills, SEEN_DAYS, withBoardSkills } from "./agentTools/effective.ts"
import type { InitTools, Inventory, SkillRow } from "./agentTools/effective.ts"
import { discover, SourceFailed, syncSkills } from "./agentTools/files.ts"
import type { Found } from "./agentTools/files.ts"
import { fileStyles, outputStyles } from "./agentTools/outputStyles.ts"
import type { ReportedStyles } from "./agentTools/outputStyles.ts"
import { planSource } from "./agentTools/sourcePlan.ts"
import { claudeSkills } from "./agentTools/taskSkills.ts"
import {
  checkDisabledSkills,
  checkRef,
  checkServerConfig,
  checkServerName,
  checkSkill,
  checkSubdir,
  isBoardServer,
  normalizeUrl,
  sourceName,
  ToolInvalid,
  validOtherSkill,
} from "./agentTools/validation.ts"
import { AgentToolsRepo, noOverrides } from "./AgentToolsRepo.ts"
import type { Overrides, ToolTable } from "./AgentToolsRepo.ts"
import { BuiltinSkills, isBuiltinId, LEARNING_SKILLS } from "./BuiltinSkills.ts"
import { noRunTools, toolPrefix } from "./claude/access.ts"
import type { RunTools } from "./claude/access.ts"
import { CodexQueries } from "./CodexQueries.ts"

export { ToolInvalid } from "./agentTools/validation.ts"
export { SourceFailed } from "./agentTools/files.ts"

export class ToolNotFound extends Schema.TaggedError<ToolNotFound, { readonly brand: unique symbol }>()("ToolNotFound", {
  what: Schema.String,
  id: Schema.String,
}) {}

export class ToolConflict extends Schema.TaggedError<ToolConflict, { readonly brand: unique symbol }>()("ToolConflict", { detail: Schema.String }) {}

export const CLONE_TIMEOUT = "180 seconds"

export type ToolTask = ThreadKindFields & Pick<Task, "profile_id">
export type ThreadSkillsOwner = { readonly project: ProjectId } | { readonly profile: string }

type Scope =
  | { readonly _tag: "Project"; readonly project: ProjectId; readonly thread: TaskId | null; readonly learning: boolean }
  | { readonly _tag: "Profile"; readonly profile: string; readonly learning: TaskId | null }

const nonBlank = (s: string | null | undefined): string | null => {
  const t = s?.trim()
  return t === undefined || t === "" ? null : t
}

const notBuiltin = (owner: ProjectId | null, id: string) =>
  owner === null && isBuiltinId(id)
    ? Effect.fail(
        new ToolInvalid({
          field: "id",
          reason: "this skill is built into the board, so it can't be changed or deleted: add a skill of the same name to use your own instead",
        }),
      )
    : Effect.void

const projectScope = (project: ProjectId): Scope => ({ _tag: "Project", project, thread: null, learning: false })
const tidy = (v: ReadonlyArray<string>) => [...new Set(v.map((n) => n.trim()).filter((n) => n !== ""))].toSorted()
const ready = (t: Task) => (t.worktree_state === "ready" ? t.worktree_path : null)

const wire = (row: SkillRow): Skill => ({
  id: row.id,
  project_id: row.project_id,
  name: row.name,
  description: row.description,
  content: row.content,
  enabled: row.enabled,
  source_id: row.source_id,
  ...(row.builtin === true ? { builtin: true } : {}),
  created_at: row.created_at,
  updated_at: row.updated_at,
})

const scopeOf = (task: ToolTask): Scope | null => {
  const kind = threadKindOf(task)._tag
  if (task.project_id !== null) {
    const learning = kind === "Learning"
    return { _tag: "Project", project: task.project_id, thread: task.kind === "review" || learning ? task.id : null, learning }
  }
  if (kind === "Learning") return { _tag: "Profile", profile: task.profile_id, learning: task.id }
  return kind === "Assistant" || kind === "Routine" ? { _tag: "Profile", profile: task.profile_id, learning: null } : null
}

export class AgentTools extends Context.Service<AgentTools>()("huntaway-server/agents/AgentTools", {
  make: Effect.gen(function* () {
    const repo = yield* AgentToolsRepo
    const builtins = yield* BuiltinSkills
    const db = yield* Db
    const dataDir = yield* DataDir
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const git = yield* Git
    const random = yield* SecureRandom.SecureRandom
    const tasks = yield* TaskRepo
    const projects = yield* ProjectRepo
    const configs = yield* AgentConfigRepo
    const codex = yield* CodexQueries
    const events = yield* Events
    const busy = yield* Semaphore.make(1)
    const ownSsh = Option.isSome(yield* Config.option(Config.String("GIT_SSH_COMMAND"))) || Option.isSome(yield* Config.option(Config.String("GIT_SSH")))
    const sourcesRoot = dataDir.file("skill-sources")
    const newId = Effect.orDie(random.uuidV4())
    const expand = (path: string) => expandHome(path, config.home)

    const globalSkills = Effect.map(repo.skills(null), (own): ReadonlyArray<SkillRow> => [
      ...own,
      ...builtins.skills.filter((b) => !own.some((s) => s.name === b.name)),
    ])

    const extraOf = (task: Task) =>
      threadKindOf(task)._tag === "Learning"
        ? Effect.succeed(LEARNING_SKILLS)
        : task.kind === "review"
          ? Effect.map(repo.threadTools(task.id), (t) => t.skills)
          : Effect.succeed<ReadonlyArray<string>>([])

    const inventory = Effect.fnUntraced(function* (scope: Scope) {
      const profile = scope._tag === "Profile" ? scope.profile : yield* repo.projectProfile(scope.project)
      const inv: Inventory = {
        project: scope._tag === "Project",
        ownSkills: scope._tag === "Project" ? yield* repo.skills(scope.project) : [],
        ownServers: scope._tag === "Project" ? yield* repo.servers(scope.project) : [],
        globalSkills: yield* globalSkills,
        globalServers: yield* repo.servers(null),
        profileSwitches: profile === null ? {} : yield* repo.switches("profile", profile),
        projectSwitches: scope._tag === "Project" ? yield* repo.switches("project", scope.project) : {},
      }
      return inv
    })

    const checkProject = Effect.fnUntraced(function* (id: ProjectId | null) {
      if (id === null) return null
      const profile = yield* repo.projectProfile(id)
      if (profile === null) return yield* new ToolNotFound({ what: "project", id })
      return profile
    })

    const overview = Effect.fnUntraced(function* (id: ProjectId) {
      const profile = yield* checkProject(id)
      const o = yield* repo.overrides(id)
      const view: ProjectAgentTools = {
        skills: yield* repo.skills(id),
        mcp_servers: yield* repo.servers(id),
        disabled_skills: o.disabled_skills,
        disabled_mcp_servers: o.disabled_mcp_servers,
        seen: o.seen,
        global_skills: (yield* globalSkills).map(wire),
        global_mcp_servers: yield* repo.servers(null),
        skill_sources: yield* repo.sources,
        profile_switches: profile === null ? {} : yield* repo.switches("profile", profile),
        project_switches: yield* repo.switches("project", id),
      }
      return view
    })

    const global = Effect.gen(function* () {
      const view: GlobalAgentTools = {
        skills: (yield* globalSkills).map(wire),
        mcp_servers: yield* repo.servers(null),
        skill_sources: yield* repo.sources,
        profile_switches: yield* repo.profileSwitches,
      }
      return view
    }).pipe(Effect.withSpan("AgentTools.global"))

    const updateProject = Effect.fn("AgentTools.updateProject")(function* (id: ProjectId, patch: ProjectAgentToolsPatch) {
      yield* checkProject(id)
      yield* db.tx(
        Effect.gen(function* () {
          let o: Overrides = yield* repo.overrides(id)
          if (patch.disabled_skills !== undefined)
            o = { ...o, disabled_skills: yield* Effect.fromResult(checkDisabledSkills(o.disabled_skills, tidy(patch.disabled_skills))) }
          if (patch.disabled_mcp_servers !== undefined) {
            if (patch.disabled_mcp_servers.some((n) => isBoardServer(n.trim())))
              return yield* new ToolInvalid({ field: "disabled_mcp_servers", reason: "huntaway can't be turned off" })
            o = { ...o, disabled_mcp_servers: tidy(patch.disabled_mcp_servers) }
          }
          return yield* repo.saveOverrides(id, o)
        }),
      )
      return yield* overview(id)
    })

    const setSwitch = Effect.fn("AgentTools.setSwitch")(function* (input: AgentToolSwitch) {
      const exists = input.scope === "profile" ? yield* repo.profileExists(input.scope_id) : (yield* repo.projectProfile(input.scope_id)) !== null
      if (!exists) return yield* new ToolNotFound({ what: input.scope, id: input.scope_id })
      return yield* db.tx(
        Effect.gen(function* () {
          let items: ReadonlyArray<string>
          if (input.item_id !== undefined && input.item_id !== null) {
            const id = input.item_id
            const builtin = isBuiltinId(id) && (yield* globalSkills).some((s) => s.id === id)
            if (!builtin && (yield* repo.skill(null, id)) === null && (yield* repo.server(null, id)) === null)
              return yield* new ToolNotFound({ what: "global skill or MCP server", id })
            items = [id]
          } else if (input.source_id !== undefined && input.source_id !== null) {
            if ((yield* repo.source(input.source_id)) === null) return yield* new ToolNotFound({ what: "skill source", id: input.source_id })
            items = (yield* repo.skillsOfSource(input.source_id)).map((s) => s.id)
          } else return yield* new ToolInvalid({ field: "item_id", reason: "item_id or source_id is needed" })
          return yield* Effect.forEach(items, (item) => repo.setSwitch(input.scope, input.scope_id, item, input.enabled), {
            concurrency: 1,
            discard: true,
          })
        }),
      )
    })

    const unique = (table: ToolTable, owner: ProjectId | null, name: string, except: string | null) =>
      Effect.flatMap(repo.nameTaken(table, owner, name, except), (taken) =>
        taken
          ? Effect.fail(new ToolConflict({ detail: `there's already one named ${name} ${owner !== null ? "in this project" : "on this host"}` }))
          : Effect.void,
      )

    const forgetBoardSkill = Effect.fnUntraced(function* (owner: ProjectId | null, name: string) {
      for (const id of owner !== null ? [owner] : yield* repo.projectsWithOverrides) {
        if ((yield* repo.projectProfile(id)) === null) continue
        if (effective(yield* inventory(projectScope(id))).skills.some((s) => s.name === name)) continue
        const o = yield* repo.overrides(id)
        yield* repo.saveOverrides(id, { ...o, seen: forgetSkill(o.seen, name) })
      }
    })

    const loadSkill = (owner: ProjectId | null, id: string) =>
      repo.skill(owner, id).pipe(
        Effect.filterOrFail(
          (s): s is SkillRow => s !== null,
          () => new ToolNotFound({ what: "skill", id }),
        ),
      )

    const loadServer = (owner: ProjectId | null, id: string) =>
      repo.server(owner, id).pipe(
        Effect.filterOrFail(
          (s): s is McpServer => s !== null,
          () => new ToolNotFound({ what: "MCP server", id }),
        ),
      )

    const addSkill = Effect.fn("AgentTools.addSkill")(function* (owner: ProjectId | null, input: SkillInput) {
      yield* checkProject(owner)
      const content = input.content ?? ""
      const f = yield* Effect.fromResult(checkSkill(content))
      const id = SkillId.make(yield* newId)
      const at = yield* nowTimestamp
      yield* db.tx(
        Effect.gen(function* () {
          yield* unique("agent_skills", owner, f.name, null)
          yield* repo.insertSkill({ id, project_id: owner, name: f.name, content, enabled: input.enabled ?? true }, at)
        }),
      )
      return wire(yield* loadSkill(owner, id))
    })

    const updateSkill = Effect.fn("AgentTools.updateSkill")(function* (owner: ProjectId | null, id: string, input: SkillInput) {
      yield* notBuiltin(owner, id)
      const at = yield* nowTimestamp
      yield* db.tx(
        Effect.gen(function* () {
          const skill = yield* loadSkill(owner, id)
          if (skill.source_id !== null && input.content !== undefined)
            return yield* new ToolInvalid({
              field: "content",
              reason: "this skill comes from a skill source: change it in its repository, then update the source",
            })
          let name = skill.name
          let content = skill.content
          if (input.content !== undefined) {
            name = (yield* Effect.fromResult(checkSkill(input.content))).name
            yield* unique("agent_skills", owner, name, id)
            content = input.content
          }
          yield* repo.updateSkill(id, { name, content, enabled: input.enabled ?? skill.enabled }, at)
          return yield* name !== skill.name ? forgetBoardSkill(owner, skill.name) : Effect.void
        }),
      )
      return wire(yield* loadSkill(owner, id))
    })

    const removeSkill = Effect.fn("AgentTools.removeSkill")(function* (owner: ProjectId | null, id: string) {
      yield* notBuiltin(owner, id)
      yield* db.tx(
        Effect.gen(function* () {
          const skill = yield* loadSkill(owner, id)
          if (skill.source_id !== null)
            return yield* new ToolInvalid({ field: "id", reason: "this skill comes from a skill source: remove the source to delete its skills" })
          yield* repo.remove("agent_skills", owner, id)
          return yield* forgetBoardSkill(owner, skill.name)
        }),
      )
    })

    const addServer = Effect.fn("AgentTools.addServer")(function* (owner: ProjectId | null, input: McpServerInput) {
      yield* checkProject(owner)
      const name = yield* Effect.fromResult(checkServerName((input.name ?? "").trim()))
      const serverConfig = yield* Effect.fromResult(checkServerConfig(input.config ?? null))
      const id = McpServerId.make(yield* newId)
      const at = yield* nowTimestamp
      yield* db.tx(
        Effect.gen(function* () {
          yield* unique("agent_mcp_servers", owner, name, null)
          yield* repo.insertServer(id, owner, { name, config: serverConfig, enabled: input.enabled ?? true, auto_allow: input.auto_allow ?? false }, at)
        }),
      )
      return yield* loadServer(owner, id)
    })

    const updateServer = Effect.fn("AgentTools.updateServer")(function* (owner: ProjectId | null, id: string, input: McpServerInput) {
      const at = yield* nowTimestamp
      yield* db.tx(
        Effect.gen(function* () {
          const server = yield* loadServer(owner, id)
          let name = server.name
          if (input.name !== undefined) {
            name = yield* Effect.fromResult(checkServerName(input.name.trim()))
            yield* unique("agent_mcp_servers", owner, name, id)
          }
          const serverConfig = input.config !== undefined && input.config !== null ? yield* Effect.fromResult(checkServerConfig(input.config)) : server.config
          yield* repo.updateServer(
            id,
            { name, config: serverConfig, enabled: input.enabled ?? server.enabled, auto_allow: input.auto_allow ?? server.auto_allow },
            at,
          )
        }),
      )
      return yield* loadServer(owner, id)
    })

    const removeServer = (owner: ProjectId | null, id: string) =>
      repo.remove("agent_mcp_servers", owner, id).pipe(
        Effect.filterOrFail(
          (removed) => removed,
          () => new ToolNotFound({ what: "MCP server", id }),
        ),
        Effect.asVoid,
        Effect.withSpan("AgentTools.removeServer"),
      )

    const clone = Effect.fnUntraced(function* (url: string, ref: string | null, dest: string) {
      const args = ["clone", "--depth", "1", "--single-branch", "--no-tags", "--quiet", ...(ref === null ? [] : ["--branch", ref]), "--", url, dest]
      const env = { GIT_ALLOW_PROTOCOL: "https:http:ssh:git:file", ...(ownSsh ? {} : { GIT_SSH_COMMAND: "ssh -o BatchMode=yes" }) }
      const out = yield* git
        .run(sourcesRoot, args, { env, timeout: CLONE_TIMEOUT })
        .pipe(Effect.mapError((e) => new SourceFailed({ reason: e.reason.startsWith("timed out") ? `cloning ${url} took more than 180 seconds` : e.reason })))
      if (!out.ok) {
        const why = out.stderr
          .split("\n")
          .map((l) => l.trim())
          .filter((l) => l !== "")
          .slice(-3)
          .join(" ")
        const hint = why.includes("terminal prompts disabled")
          ? " (the repository may not exist, or it's private and this host has no git credentials for it)"
          : ""
        return yield* new SourceFailed({ reason: `couldn't clone ${url}${ref !== null ? ` at ${ref}` : ""}: ${why}${hint}` })
      }
      return (yield* git.run(dest, ["rev-parse", "HEAD"]).pipe(Effect.orElseSucceed(() => ({ stdout: "" })))).stdout.trim()
    })

    const removeDir = (dir: string) => fs.remove(dir, { recursive: true, force: true }).pipe(Effect.ignore)

    const fetch = Effect.fnUntraced(function* (id: string, url: string, ref: string | null, subdir: string | null) {
      yield* fs.makeDirectory(sourcesRoot, { recursive: true }).pipe(Effect.ignore)
      const dir = `${sourcesRoot}/${id}.new`
      yield* removeDir(dir)
      return yield* Effect.gen(function* () {
        const commit = yield* clone(url, ref, dir)
        const { found, notes } = yield* discover(fs, dir, subdir)
        return { dir, commit, found, notes }
      }).pipe(Effect.tapError(() => removeDir(dir)))
    })

    const install = Effect.fnUntraced(function* (id: string, dir: string) {
      const live = `${sourcesRoot}/${id}`
      const old = `${sourcesRoot}/${id}.old`
      yield* removeDir(old)
      if (yield* fs.exists(live).pipe(Effect.orElseSucceed(() => false))) yield* fs.rename(live, old).pipe(Effect.ignore)
      yield* fs
        .rename(dir, live)
        .pipe(
          Effect.catch((e) =>
            Effect.andThen(
              fs.rename(old, live).pipe(Effect.ignore),
              Effect.fail(new SourceFailed({ reason: `couldn't put the clone in place: ${e.message}` })),
            ),
          ),
        )
      yield* removeDir(old)
    })

    const apply = Effect.fnUntraced(function* (id: SkillSourceId, found: ReadonlyArray<Found>, notes: ReadonlyArray<string>) {
      const at = yield* nowTimestamp
      const newIds = yield* Effect.forEach(found, () => Effect.map(newId, (fresh) => SkillId.make(fresh)), { concurrency: 1 })
      return yield* db.tx(
        Effect.gen(function* () {
          const existing = yield* repo.skillsOfSource(id)
          const others = (yield* repo.skills(null)).filter((s) => s.source_id !== id)
          const plan = planSource(existing, found, notes, (name) => others.some((s) => s.name === name))
          const inserts = plan.insert.flatMap((f, i) => {
            const fresh = newIds[i]
            return fresh === undefined ? [] : [[fresh, f] as const]
          })
          yield* repo.applySource(id, plan, inserts, at)
          for (const name of plan.forget) yield* forgetBoardSkill(null, name)
          return plan.notes
        }),
      )
    })

    const synced = (id: string) =>
      Effect.gen(function* () {
        const source = yield* repo.source(id)
        if (source === null) return yield* Effect.die(`skill source ${id} went`)
        const view: SkillSourceSynced = { source, skills: (yield* repo.skillsOfSource(id)).map(wire) }
        return view
      })

    const addSource = Effect.fn("AgentTools.addSource")(function* (input: {
      readonly url: string
      readonly ref?: string | null | undefined
      readonly subdir?: string | null | undefined
    }) {
      const url = yield* Effect.fromResult(normalizeUrl(input.url))
      const ref = yield* Effect.fromResult(checkRef(input.ref))
      const subdir = yield* Effect.fromResult(checkSubdir(input.subdir))
      return yield* busy.withPermits(1)(
        Effect.gen(function* () {
          if ((yield* repo.sources).some((o) => o.url === url && o.ref === ref && o.subdir === subdir))
            return yield* new ToolConflict({ detail: "that repository is already added: update it instead" })
          const id = SkillSourceId.make(yield* newId)
          const fetched = yield* fetch(id, url, ref, subdir)
          yield* install(id, fetched.dir)
          yield* repo.insertSource({ id, url, ref, subdir, name: sourceName(url), commit: fetched.commit }, yield* nowTimestamp)
          const notes = yield* apply(id, fetched.found, fetched.notes)
          if ((yield* repo.skillsOfSource(id)).length === 0) {
            yield* repo.removeSource(id)
            yield* removeDir(`${sourcesRoot}/${id}`)
            const why = notes.length > 0 ? ` (${notes.join("; ")})` : ""
            return yield* new ToolInvalid({
              field: "url",
              reason: `no skills found in ${url}${subdir !== null ? `/${subdir}` : ""}: a skill is a folder with a SKILL.md${why}`,
            })
          }
          yield* repo.sourceNotes(id, notes)
          return yield* synced(id)
        }),
      )
    })

    const updateSource = Effect.fn("AgentTools.updateSource")(function* (id: string) {
      return yield* busy.withPermits(1)(
        Effect.gen(function* () {
          const source = yield* repo.source(id)
          if (source === null) return yield* new ToolNotFound({ what: "skill source", id })
          const fetched = yield* fetch(source.id, source.url, source.ref, source.subdir).pipe(Effect.tapError((e) => repo.sourceFailed(source.id, e.reason)))
          yield* install(source.id, fetched.dir)
          const notes = yield* apply(source.id, fetched.found, fetched.notes)
          yield* repo.sourceSynced(source.id, { commit: fetched.commit, notes }, yield* nowTimestamp)
          return yield* synced(source.id)
        }),
      )
    })

    const removeSource = Effect.fn("AgentTools.removeSource")(function* (id: string) {
      return yield* busy.withPermits(1)(
        Effect.gen(function* () {
          if ((yield* repo.source(id)) === null) return yield* new ToolNotFound({ what: "skill source", id })
          yield* db.tx(
            Effect.gen(function* () {
              const skills = yield* repo.skillsOfSource(id)
              yield* repo.removeSource(id)
              for (const s of skills) yield* forgetBoardSkill(null, s.name)
            }),
          )
          return yield* removeDir(`${sourcesRoot}/${id}`)
        }),
      )
    })

    const threadSkillsRoot = (owner: ThreadSkillsOwner, thread: TaskId) =>
      `${"project" in owner ? dataDir.projectDir(owner.project) : dataDir.profileDir(owner.profile)}/agent-threads/${thread}`

    const runTools = Effect.fnUntraced(function* (scope: Scope, sync: boolean) {
      const inv = yield* inventory(scope)
      let { skills, servers } = effective(inv)
      let o: Overrides = noOverrides
      let root: string
      if (scope._tag === "Project") {
        const thread = scope.thread === null ? null : yield* repo.threadTools(scope.thread)
        const extra = scope.learning ? LEARNING_SKILLS : (thread?.skills ?? [])
        if (extra.length > 0) skills = effective(inv, extra).skills
        o = yield* repo.overrides(scope.project)
        const off = thread?.disabled_mcp_servers ?? []
        if (off.length > 0) {
          servers = servers.filter((s) => !off.includes(s.name))
          o = { ...o, disabled_mcp_servers: [...o.disabled_mcp_servers, ...off] }
        }
        root =
          scope.thread !== null && extra.length > 0 ? threadSkillsRoot({ project: scope.project }, scope.thread) : `${dataDir.projectDir(scope.project)}/agent`
      } else if (scope.learning !== null) {
        skills = effective(inv, LEARNING_SKILLS).skills
        servers = servers.filter((s) => s.name !== GOOGLE_SERVER)
        root = threadSkillsRoot({ profile: scope.profile }, scope.learning)
      } else root = `${dataDir.profileDir(scope.profile)}/agent`
      if (sync) yield* syncSkills(fs, `${root}/.claude/skills`, skills, sourcesRoot)
      const tools: RunTools = {
        skills_dir: skills.length > 0 ? root : null,
        mcp_servers: Object.fromEntries(servers.map((s) => [s.name, s.config])),
        allowed: servers.filter((s) => s.auto_allow).map((s) => toolPrefix(s.name)),
        disallowed: [...o.disabled_skills.filter(validOtherSkill).map((n) => `Skill(${n})`), ...o.disabled_mcp_servers.map(toolPrefix)],
      }
      return tools
    })

    const forTask = (sync: boolean) => (task: ToolTask) => {
      const scope = scopeOf(task)
      return scope === null ? Effect.succeed(noRunTools) : runTools(scope, sync)
    }

    const recordSeen = Effect.fn("AgentTools.recordSeen")(function* (id: TaskId, init: InitTools) {
      const task = yield* tasks.get(id)
      if (task === null || task.project_id === null) return
      const project = task.project_id
      if ((yield* repo.projectProfile(project)) === null) return
      const extra = yield* extraOf(task)
      const reported = Array.isArray(init.skills) ? init.skills.filter((s) => !(typeof s === "string" && extra.includes(s))) : init.skills
      const now = yield* DateTime.now
      const at = DateTime.formatIso(now)
      const cutoff = DateTime.formatIso(DateTime.subtract(now, { days: SEEN_DAYS }))
      const board = effective(yield* inventory(projectScope(project))).skills.map((s) => s.name)
      const key = task.claude_config_id ?? ""
      const o = yield* repo.overrides(project)
      const seen = mergeSeen(o.seen[key], { skills: reported, mcp_servers: init.mcp_servers }, board, at, cutoff)
      yield* repo.saveOverrides(project, { ...o, seen: { ...o.seen, [key]: seen } })
    })

    const configOf = Effect.fnUntraced(function* (task: Task) {
      if (task.claude_config_id !== null) {
        const own = yield* configs.get(task.claude_config_id)
        if (Option.isSome(own)) return own.value
      } else if (task.session_id !== null) return null
      const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
      const [first] = yield* tasks.configs(task.profile_id, project)
      return first === undefined ? null : Option.getOrNull(yield* configs.get(first))
    })

    const skillPlaces = Effect.fnUntraced(function* (task: Task, repoPath: string | null) {
      const parent = task.kind === "review" && task.parent_id !== null ? yield* tasks.get(task.parent_id) : null
      const cwd = repoPath !== null ? ((parent !== null ? ready(parent) : ready(task)) ?? repoPath) : `${dataDir.profileDir(task.profile_id)}/scratch`
      const addDirs: Array<string> = []
      if (task.kind === "task" && task.labels.length > 0) addDirs.push(dataDir.documents(task.id))
      if (task.group_name !== null && task.project_id === null && task.kind === "task")
        addDirs.push(
          ...(yield* projects.list(task.profile_id)).filter((p) => p.group_name === task.group_name && p.archived_at === null).map((p) => p.repo_path),
        )
      return { cwd: expand(cwd), addDirs: addDirs.map(expand) }
    })

    const styles = MutableHashMap.empty<TaskId, ReportedStyles>()
    const recordOutputStyles = (id: TaskId, reported: ReportedStyles) => Effect.sync(() => void MutableHashMap.set(styles, id, reported))

    const taskSkills = Effect.fn("AgentTools.taskSkills")(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      const cfg: AgentConfigRow | null = yield* configOf(task)
      const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
      const { cwd, addDirs } = yield* skillPlaces(task, project?.repo_path ?? null)
      let board: ReadonlyArray<SkillRow> = []
      let off: ReadonlyArray<string> = []
      let o: Overrides = noOverrides
      const scope = scopeOf(task)
      if (project !== null && scope !== null) {
        const inv = yield* inventory(projectScope(project.id))
        board = effective(inv, yield* extraOf(task)).skills
        off = boardSkillsOff(inv, board)
        o = yield* repo.overrides(project.id)
      } else if (scope !== null) {
        const inv = yield* inventory(scope)
        board = effective(inv, yield* extraOf(task)).skills
        off = inv.globalSkills.map((s) => s.name).filter((n) => !board.some((s) => s.name === n))
      }
      if (cfg?.agent === "acp") {
        const none: TaskSkills = { agent: "acp", skills: [] }
        return none
      }
      if (cfg?.agent === "codex") {
        const found: ReadonlyArray<TaskSkill> = yield* codex.skills(cfg, cwd).pipe(
          Effect.tapError((e) => Effect.logWarning(`listing Codex skills: ${e.reason}`)),
          Effect.orElseSucceed(() => []),
        )
        const result: TaskSkills = { agent: "codex", skills: withBoardSkills(found, board, true, o.disabled_skills) }
        return result
      }
      const dir = expand(nonBlank(cfg?.config_dir) ?? "~/.claude")
      const seen = reportedSkills(o.seen[cfg?.id ?? ""], board, off)
      const found = yield* claudeSkills(fs, dir, [cwd, ...addDirs], project === null ? null : expand(project.repo_path), seen)
      const reported = Option.getOrNull(MutableHashMap.get(styles, id))
      const files = yield* fileStyles(fs, [`${dir}/output-styles`, `${cwd}/.claude/output-styles`])
      const result: TaskSkills = {
        agent: "claude",
        skills: withBoardSkills(found, board, false, o.disabled_skills),
        output_styles: outputStyles(reported, files),
        output_style: reported?.current ?? null,
      }
      return result
    })

    const changed = events.emit({ type: "agent_tools_changed" })
    const announced = <A, E>(owner: ProjectId | null, effect: Effect.Effect<A, E>) => (owner === null ? Effect.tap(effect, () => changed) : effect)

    return {
      global,
      project: overview,
      updateProject,
      setSwitch: (input: AgentToolSwitch) => Effect.tap(setSwitch(input), () => (input.scope === "profile" ? changed : Effect.void)),
      addSkill: (owner: ProjectId | null, input: SkillInput) => announced(owner, addSkill(owner, input)),
      updateSkill: (owner: ProjectId | null, id: string, input: SkillInput) => announced(owner, updateSkill(owner, id, input)),
      removeSkill: (owner: ProjectId | null, id: string) => announced(owner, removeSkill(owner, id)),
      addServer: (owner: ProjectId | null, input: McpServerInput) => announced(owner, addServer(owner, input)),
      updateServer: (owner: ProjectId | null, id: string, input: McpServerInput) => announced(owner, updateServer(owner, id, input)),
      removeServer: (owner: ProjectId | null, id: string) => announced(owner, removeServer(owner, id)),
      addSource: (input: { readonly url: string; readonly ref?: string | null | undefined; readonly subdir?: string | null | undefined }) =>
        announced(null, addSource(input)),
      updateSource: (id: string) => announced(null, updateSource(id)),
      removeSource: (id: string) => announced(null, removeSource(id)),
      forRun: forTask(true),
      preview: forTask(false),
      recordSeen,
      taskSkills,
      recordOutputStyles,
      removeThreadSkills: (owner: ThreadSkillsOwner, thread: TaskId) => removeDir(threadSkillsRoot(owner, thread)),
      catchUp: Effect.gen(function* () {
        for (const s of yield* repo.sources) {
          if (s.commit === "")
            yield* updateSource(s.id).pipe(
              Effect.tap(() => changed),
              Effect.ignore,
            )
        }
        const ids = new Set((yield* repo.sources).map((s) => String(s.id)))
        const clones = yield* fs.readDirectory(sourcesRoot).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
        for (const dir of clones) if (!dir.includes(".") && !ids.has(dir)) yield* busy.withPermits(1)(removeDir(`${sourcesRoot}/${dir}`))
      }).pipe(Effect.withSpan("AgentTools.catchUp")),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly catchingUp = Layer.effectDiscard(
    Effect.gen(function* () {
      const tools = yield* AgentTools
      const events = yield* Events
      yield* Effect.gen(function* () {
        const watch = yield* events.watch(undefined)
        yield* tools.catchUp
        yield* watch.live.pipe(
          Stream.filter((e) => e.type === "agent_tools_changed"),
          Stream.runForEach(() => tools.catchUp),
        )
      }).pipe(Effect.scoped, Effect.forever, Effect.forkScoped)
    }),
  )
}
