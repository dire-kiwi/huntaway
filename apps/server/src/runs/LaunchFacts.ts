import { Config, Context, Effect, FileSystem, Layer, Option, Redacted } from "effect"
import { SecureRandom } from "effect/crypto"
import { threadKindOf } from "@huntaway/contracts"
import type { AgentConfigId, Effort, PermissionMode, Project, Rewind, Task, TaskId } from "@huntaway/contracts"
import { audienceOf, isClaudeModel, isCodexAlias, isCodexModel, latestCodexModelForAlias } from "@huntaway/shared"
import type { LaunchSpec } from "../agents/AgentDriver.ts"
import { acpLaunch } from "../agents/acp/launch.ts"
import { AgentTools } from "../agents/AgentTools.ts"
import { launchStyle } from "../agents/agentTools/outputStyles.ts"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { cacheDirsIn, codexEffort, DOCS_SERVER, reviewFilesystem } from "../agents/claude/access.ts"
import { claudeLaunch, recordedEffort } from "../agents/claude/launch.ts"
import { codexLaunch, LaunchRefused } from "../agents/codex/launch.ts"
import { CodexQueries } from "../agents/CodexQueries.ts"
import { Prompts } from "../agents/Prompts.ts"
import { withPreface } from "../agents/prompts/start.ts"
import { Checkpoints, pendingRewind } from "../git/Checkpoints.ts"
import { Relocation } from "../git/Relocation.ts"
import { Restack } from "../git/Restack.ts"
import { WorktreeFailed, Worktrees } from "../git/Worktrees.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Identity } from "../platform/Identity.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { Listening } from "../platform/Listening.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { agentOf, assistantStart } from "../profiles/assistantStart.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { stackOf } from "../tasks/lanes.ts"
import { heldLevel } from "../tasks/StackThreads.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { Threads } from "../threads/Threads.ts"
import { AgentRequests } from "./AgentRequests.ts"
import { AssistantLaunch } from "./AssistantLaunch.ts"
import type { ReportsRun, WorkspaceRun } from "./AssistantLaunch.ts"
import { BackgroundWork } from "./BackgroundWork.ts"
import type { Run } from "./Run.ts"
import { RunDir } from "./RunDir.ts"
import { RunRepo } from "./RunRepo.ts"
import { isLead, takesGrant } from "./sets.ts"

export interface Prepared {
  readonly spec: LaunchSpec
  readonly writesDocuments: boolean
  readonly rewind?: Rewind | null
  readonly started?: Effect.Effect<void> | undefined
  readonly runStart?: { readonly runtime: string; readonly model: string; readonly effort: string; readonly permission_mode: string; readonly resume: boolean }
}

const startedWith = (workspace: WorkspaceRun | null, reports: ReportsRun | null): Effect.Effect<void> | undefined =>
  workspace === null && reports === null ? undefined : Effect.andThen(workspace?.told ?? Effect.void, reports?.started ?? Effect.void)

const nonBlank = (s: string | null | undefined): string | null => {
  const t = s?.trim()
  return t === undefined || t === "" ? null : t
}

const AGENT_DIRS: ReadonlySet<string> = new Set([".git", ".claude", ".codex", ".agents"])
const MAX_IGNORED_DIRS = 200

const threadConfigKey = (task: Task): "assistant_config_id" | "threads_config_id" | null => {
  if (task.kind !== "task" || task.project_id !== null) return null
  if (task.task_type === "assistant" || task.task_type === "routine") return "assistant_config_id"
  return task.task_type === "pens" || task.task_type === "pen" ? "threads_config_id" : null
}

export interface ThreadStart {
  readonly claude_config_id: AgentConfigId | null
  readonly model?: string | null
  readonly effort?: Effort | null
}

export class LaunchFacts extends Context.Service<LaunchFacts>()("huntaway-server/runs/LaunchFacts", {
  make: Effect.gen(function* () {
    const tasks = yield* TaskRepo
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const configs = yield* AgentConfigRepo
    const settings = yield* HostSettings
    const rules = yield* ApprovalRules
    const prompts = yield* Prompts
    const dataDir = yield* DataDir
    const config = yield* ServerConfig
    const listening = yield* Listening
    const identity = yield* Identity
    const requests = yield* AgentRequests
    const runs = yield* RunRepo
    const dir = yield* RunDir
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const taskTmp = yield* TaskTmp
    const background = yield* BackgroundWork
    const checkpoints = yield* Checkpoints
    const worktrees = yield* Worktrees
    const restack = yield* Restack
    const relocation = yield* Relocation
    const threads = yield* Threads
    const queries = yield* CodexQueries
    const proc = yield* Proc
    const agentTools = yield* AgentTools
    const assistantLaunch = yield* AssistantLaunch
    const telemetry = yield* Telemetry
    const db = yield* Db
    const locks = yield* KeyedLock
    const cacheEnv: Readonly<Record<string, string | null>> = Object.fromEntries(
      yield* Effect.forEach(
        ["CARGO_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"],
        (name) => Effect.map(Config.String(name).pipe(Config.option), (v) => [name, Option.getOrNull(v)] as const),
        { concurrency: 1 },
      ),
    )

    const expand = (path: string) => (path === "~" ? config.home : path.startsWith("~/") ? `${config.home}${path.slice(1)}` : path)
    const dirsOf = (granted: ReadonlyArray<Task>) => granted.flatMap((t) => (t.worktree_path === null ? [] : [expand(t.worktree_path)]))
    const exists = (path: string) => fs.exists(expand(path)).pipe(Effect.orElseSucceed(() => false))
    const mkdir = (path: string) => fs.makeDirectory(path, { recursive: true }).pipe(Effect.ignore)

    const load = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      return task === null ? yield* new TaskNotFound({ id }) : task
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

    const configDirOf = Effect.fnUntraced(function* (task: Task, cfg: AgentConfigRow | null) {
      const current = nonBlank(cfg?.config_dir)
      if (task.session_id === null) return current
      const was = Option.map(yield* runs.sessionConfigDir(task.id, task.session_id), (d) => d.trim())
      if (Option.isNone(was) || was.value === (current ?? "")) return current
      if (was.value === "") return null
      return (yield* exists(was.value)) ? was.value : current
    })

    const apiEnv = Effect.fnUntraced(function* (cfg: AgentConfigRow | null) {
      const url = cfg === null || cfg.agent !== "claude" ? null : nonBlank(cfg.api_url)
      if (cfg === null || url === null) return []
      const keys = yield* configs.keys(cfg.id)
      const env: ReadonlyArray<readonly [string, string]> = [
        ["ANTHROPIC_BASE_URL", url.replace(/\/+$/u, "")],
        ["ANTHROPIC_AUTH_TOKEN", keys.api_key === null ? "" : Redacted.value(keys.api_key)],
        ["ANTHROPIC_API_KEY", ""],
      ]
      return env
    })

    const cwdOf = Effect.fnUntraced(function* (task: Task, repo: string | null) {
      if (task.kind === "task" && task.work_dir !== null && task.work_dir !== "") {
        const own = task.work_dir.startsWith("/") || task.work_dir.startsWith("~") ? expand(task.work_dir) : `${dataDir.root}/${task.work_dir}`
        yield* mkdir(own)
        return own
      }
      if (task.kind === "task" && (task.task_type === "pen" || task.task_type === "scratch" || task.task_type === "learning")) {
        const own = dataDir.documents(task.id)
        yield* mkdir(own)
        return own
      }
      if (task.kind === "review" && task.parent_id !== null) {
        const parent = yield* tasks.get(task.parent_id)
        if (parent?.worktree_path != null && parent.worktree_state === "ready") return parent.worktree_path
      }
      if (task.worktree_path !== null) return task.worktree_path
      if (repo !== null) return repo
      const scratch = `${dataDir.profileDir(task.profile_id)}/scratch`
      yield* mkdir(scratch)
      return scratch
    })

    const stackDirs = Effect.fnUntraced(function* (task: Task) {
      if (task.kind !== "task" || task.task_type !== "stack" || task.parent_id === null || task.project_id === null) return []
      const parent = yield* tasks.get(task.parent_id)
      if (parent === null) return []
      const rows = (yield* tasks.projectTasks(task.project_id)).filter((t) => t.kind === "task" && t.profile_id === task.profile_id)
      const levels = stackOf(rows, parent)?.levels ?? (heldLevel(rows, parent) ? [parent] : [])
      return levels.flatMap((l) => (l.status !== "done" && l.worktree_state === "ready" && l.worktree_path !== null ? [expand(l.worktree_path)] : []))
    })

    const setUpFollowers = Effect.fnUntraced(function* (lead: Task) {
      if (!isLead(lead)) return lead
      for (const f of (yield* tasks.inSet(lead.id)).slice(1)) {
        if (f.status === "done" || f.running || (f.worktree_state === "ready" && f.worktree_path !== null && (yield* exists(f.worktree_path)))) continue
        yield* threads.notice(lead.id, "info", `Setting up ${f.key}'s worktree…`).pipe(Effect.ignore)
        const made = yield* Effect.result(worktrees.setup(f.id))
        if (made._tag === "Success") {
          yield* threads
            .notice(
              f.id,
              "info",
              `This task waits in To do while its lead, ${lead.key}, works in this worktree`,
              "Its own agent starts only for its own work: a review round's fixes, a merge conflict, or a message from the lead or the user.",
            )
            .pipe(Effect.ignore)
          continue
        }
        const e = made.failure
        if (e._tag === "TaskNotFound") continue
        const reason = e._tag === "AgentInWorktree" ? e.message : e.reason
        const project = f.project_id === null ? null : Option.getOrNull(yield* projects.get(f.project_id))
        const which = `${f.key}'s worktree${project === null ? "" : ` (${project.name}, ${project.repo_path})`}`
        yield* threads.notice(lead.id, "error", `Couldn't set up ${which}`, reason).pipe(Effect.ignore)
        return yield* new WorktreeFailed({ reason: `${which} couldn't be set up: ${reason}` })
      }
      return lead
    })

    const grantSet = Effect.fnUntraced(function* (run: Run, lead: Task) {
      if (!isLead(lead) || run.kind !== "prompt") return []
      const given: Array<Task> = []
      for (const f of (yield* tasks.inSet(lead.id)).slice(1)) {
        const granted = yield* locks.withLock(["task", f.id])(
          db.tx(
            Effect.gen(function* () {
              const now = yield* tasks.get(f.id)
              if (now === null || !takesGrant(now) || (yield* runs.hasActive(now.id))) return null
              yield* runs.grant(run.id, now.id)
              return now
            }),
          ),
        )
        if (granted !== null) given.push(granted)
      }
      return given
    })

    const prepareWork = Effect.fnUntraced(function* (run: Run, start: Task, project: Project | null) {
      let task = start
      yield* restack.settled(task.kind === "review" && task.parent_id !== null ? task.parent_id : task.id)
      if (project !== null && task.kind === "review" && task.parent_id !== null) {
        const parent = yield* tasks.get(task.parent_id)
        if (parent !== null && parent.worktree_state !== "ready" && parent.use_worktree)
          return yield* new WorktreeFailed({ reason: "the task's worktree isn't set up" })
      } else if (project !== null && task.kind === "task" && task.use_worktree && task.work_dir === null) {
        if (task.worktree_state !== "ready") yield* threads.notice(task.id, "info", "Setting up worktree…").pipe(Effect.ignore)
        task = yield* worktrees.setup(task.id).pipe(Effect.catchTag("AgentInWorktree", (e) => Effect.fail(new WorktreeFailed({ reason: e.message }))))
        yield* setUpFollowers(task)
      }
      yield* checkpoints.beforeRun(task, run)
      return yield* load(task.id)
    })

    const gatherCommon = Effect.fnUntraced(function* (
      run: Run,
      text: string,
      opts: {
        readonly cfg: AgentConfigRow | null
        readonly codex: boolean
        readonly acp?: boolean
        readonly emptyCompactPrompt?: boolean
        readonly grant: boolean
      },
    ) {
      let task = yield* load(run.task_id)
      if (task.project_id !== null) yield* relocation.settled(task.project_id)
      const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
      const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
      const host = yield* settings.get
      const cfg = opts.cfg ?? (yield* configOf(task))
      if (opts.cfg === null && task.claude_config_id === null && task.session_id === null && cfg !== null) {
        yield* tasks.write(task.id, { claude_config_id: cfg.id }, run.created_at)
        task = yield* load(task.id)
      }
      const compact = run.kind === "compact"
      task = yield* prepareWork(run, task, project)
      const workspace = yield* assistantLaunch.workspace(task, { compact, message: text })
      const cwd = workspace?.cwd ?? (yield* cwdOf(task, project?.repo_path ?? null))
      const docs = task.kind === "task" && task.labels.length > 0 ? dataDir.documents(task.id) : null
      if (docs !== null) yield* mkdir(docs)
      const permissionMode: PermissionMode = task.permission_mode ?? project?.permission_mode ?? host.default_permission_mode ?? "default"
      const reports = compact ? null : yield* assistantLaunch.reports(task)
      const prompt = compact
        ? opts.emptyCompactPrompt
          ? ""
          : text
        : withPreface((workspace?.update ?? "") + (reports?.preface ?? ""), yield* prompts.start(task.id, text, yield* background.takeLost(task.id)))
      const tmp = yield* taskTmp.ensure(task)
      const served = yield* requests.served
      const granted = opts.grant ? yield* grantSet(run, task) : []
      const systemPrompt = yield* prompts.system(task.id, {
        codex: opts.codex,
        ...(opts.acp ? { acp: true } : {}),
        granted: granted.map((t) => t.id),
        permission_mode: permissionMode,
        tmp,
        desktopHost: served.desktop ? identity.hostName : null,
        spacesHost: served.spaces === true ? identity.hostName : null,
        browserTools: served.browser === true,
        docsServer: (served.plugins ?? []).some((p) => p.name === DOCS_SERVER),
        memory: workspace?.memory,
      })
      const configDir = yield* configDirOf(task, cfg)
      const mcp = {
        url: `http://127.0.0.1:${yield* listening.port}/api/mcp/${encodeURIComponent(run.id)}/`,
        secret: yield* identity.runSecret(run.id),
        manifest: yield* requests.manifest(audienceOf(task)),
      }
      return {
        task,
        project,
        profile,
        host,
        cfg,
        workspace,
        reports,
        cwd,
        docs,
        permissionMode,
        prompt,
        tmp,
        served,
        granted,
        systemPrompt,
        configDir,
        mcp,
        tools: yield* agentTools.forRun(task),
        githubAccount: nonBlank(project?.github_account) ?? nonBlank(profile?.github_account),
        promptId: yield* random.uuidV4(),
      }
    })

    const claude = Effect.fn("LaunchFacts.claude")(function* (run: Run, text: string) {
      const c = yield* gatherCommon(run, text, { cfg: null, codex: false, grant: true })
      const { task, project, profile, host, cfg, cwd, docs, permissionMode, configDir } = c
      const rewind = pendingRewind(task)
      const group =
        task.group_name !== null && project === null && task.kind === "task" && profile !== null
          ? (yield* projects.list(profile.id)).filter((p) => p.group_name === task.group_name && p.archived_at === null).map((p) => p.repo_path)
          : []
      const customApi = nonBlank(cfg?.api_url) !== null
      const model =
        nonBlank(task.model) ??
        [project?.model, profile?.default_model, host.default_model]
          .map(nonBlank)
          .find((m) => m !== null && (customApi || (!isCodexModel(m) && !isCodexAlias(m)))) ??
        null
      const effort = nonBlank(task.effort) ?? nonBlank(host.default_effort)
      const learning = threadKindOf(task)._tag === "Learning"
      const buildModel = learning ? yield* tasks.learningBuildModel(task.id) : null
      const reads = learning ? (yield* tasks.learningProjects(task.id)).map((p) => expand(p.repo_path)) : []
      const spec = yield* claudeLaunch({
        run: run.id,
        runDir: dir.path(run.id),
        kind: run.kind,
        task,
        cwd,
        program: config.claudeBin,
        exe: config.exe,
        home: config.home,
        configDir,
        apiEnv: yield* apiEnv(cfg),
        telemetryEnv: yield* telemetry.claudeEnv(task.id, run.id, configDir),
        tmp: c.tmp,
        resumeAt: rewind?.resume_at ?? null,
        model,
        effort,
        permissionMode,
        outputStyle: launchStyle(task, project, profile),
        builder: buildModel === null ? null : { model: buildModel, inProject: project !== null },
        codeMode: host.experiments?.includes("code_mode") === true,
        chrome: host.experiments?.includes("claude_chrome") === true,
        sessionCodeMode: task.session_id !== null && (yield* runs.sessionCodeMode(task.id, task.session_id)),
        rules: yield* rules.forTask(task),
        tools: c.tools,
        served: c.served,
        githubAccount: c.githubAccount,
        addDirs: [...group, ...reads, ...(yield* stackDirs(task)), ...dirsOf(c.granted), ...(docs !== null && docs !== cwd ? [docs] : [])],
        attachmentDirs: [],
        prompt: c.prompt,
        promptId: c.promptId,
        systemPrompt: c.systemPrompt,
        mcp: c.mcp,
      })
      yield* runs.update(run.id, { config_dir: configDir ?? "", effort: recordedEffort(effort) })
      return {
        spec,
        writesDocuments: docs !== null,
        rewind,
        started: startedWith(c.workspace, c.reports),
        runStart: { runtime: "claude", model: model ?? "", effort: effort ?? "", permission_mode: permissionMode, resume: task.session_id !== null },
      } satisfies Prepared
    })

    const git = Effect.fnUntraced(function* (cwd: string, args: ReadonlyArray<string>, stdin?: string) {
      const out = yield* proc.run("git", args, { cwd: expand(cwd), timeout: "30 seconds", ...(stdin === undefined ? {} : { stdin }) }).pipe(Effect.option)
      return Option.isSome(out) && out.value.code === 0 ? out.value.stdout : null
    })

    const ignoredDirs = Effect.fnUntraced(function* (cwd: string) {
      const root = expand(cwd)
      const listed = yield* git(root, ["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])
      if (listed === null) return []
      const candidates = listed
        .split("\0")
        .filter((p) => p.endsWith("/"))
        .map((p) => p.slice(0, -1))
        .filter((p) => !p.split("/").some((c) => AGENT_DIRS.has(c)))
        .slice(0, MAX_IGNORED_DIRS)
      if (candidates.length === 0) return []
      const ignored = yield* git(root, ["check-ignore", "-z", "--stdin"], candidates.join("\0"))
      return ignored === null ? [] : ignored.split("\0").flatMap((p) => (p === "" ? [] : [`${root}/${p}`]))
    })

    const cacheDirs = Effect.fnUntraced(function* () {
      const made = yield* Effect.forEach(
        cacheDirsIn(config.home, (name) => cacheEnv[name] ?? null),
        (d) =>
          fs.makeDirectory(d, { recursive: true }).pipe(
            Effect.as([d]),
            Effect.orElseSucceed(() => []),
          ),
        { concurrency: 1 },
      )
      return made.flat()
    })

    const codex = Effect.fn("LaunchFacts.codex")(function* (run: Run, text: string, cfg: AgentConfigRow) {
      const c = yield* gatherCommon(run, text, { cfg, codex: true, emptyCompactPrompt: true, grant: true })
      const { task, project, profile, host, cwd, docs, permissionMode, configDir } = c
      const rawModel =
        nonBlank(task.model) ?? [project?.model, profile?.default_model, host.default_model].map(nonBlank).find((m) => m !== null && !isClaudeModel(m)) ?? null
      const asked = nonBlank(task.effort) ?? nonBlank(host.default_effort)
      const needsModels = asked !== null || (rawModel !== null && isCodexAlias(rawModel))
      const codexModels = needsModels ? yield* queries.models(cfg).pipe(Effect.orElseSucceed(() => [])) : []
      const model = rawModel !== null && isCodexAlias(rawModel) ? (latestCodexModelForAlias(codexModels, rawModel)?.id ?? rawModel) : rawModel
      const effort = asked === null ? null : codexEffort(asked, model, codexModels)
      const gitDir = nonBlank(yield* git(cwd, ["rev-parse", "--path-format=absolute", "--git-common-dir"]))
      const caches = yield* cacheDirs()
      const grantedDirs: Array<string> = []
      for (const d of dirsOf(c.granted)) {
        const common = nonBlank(yield* git(d, ["rev-parse", "--path-format=absolute", "--git-common-dir"]))
        for (const x of [d, common]) if (x !== null && x !== gitDir && !grantedDirs.includes(x)) grantedDirs.push(x)
      }
      const reviewFs =
        task.kind === "review" && permissionMode !== "bypassPermissions"
          ? reviewFilesystem([...caches, ...(yield* ignoredDirs(cwd))], [expand(cwd), ...(gitDir === null ? [] : [gitDir])])
          : null
      const pending = pendingRewind(task)
      const launched = yield* codexLaunch({
        run: run.id,
        runDir: dir.path(run.id),
        kind: run.kind,
        task,
        cwd,
        exe: config.exe,
        codexBin: config.codexBin,
        home: config.home,
        configDir,
        tmp: c.tmp,
        model,
        effort,
        permissionMode,
        rules: yield* rules.forTask(task),
        tools: c.tools,
        served: c.served,
        githubAccount: c.githubAccount,
        systemPrompt: c.systemPrompt,
        prompt: c.prompt,
        promptId: c.promptId,
        gitDir,
        cacheDirs: caches,
        workDirs: [...(yield* stackDirs(task)), ...grantedDirs],
        documentsDir: docs !== null && docs !== cwd ? docs : null,
        reviewFilesystem: reviewFs,
        sessionBoardTools: task.session_id === null ? false : yield* runs.sessionBoardTools(task.id, task.session_id),
        revertBeforeTurn: pending?.before_turn ?? null,
        configOverrides: yield* telemetry.codexOverrides(task.id, run.id, configDir),
        mcp: c.mcp,
      })
      yield* runs.update(run.id, { config_dir: configDir ?? "", effort: effort?.trim() ?? "", board_tools: launched.boardTools })
      return {
        spec: launched.spec,
        writesDocuments: docs !== null,
        rewind: pending,
        started: startedWith(c.workspace, c.reports),
        runStart: { runtime: "codex", model: model ?? "", effort: effort ?? "", permission_mode: permissionMode, resume: task.session_id !== null },
      } satisfies Prepared
    })

    const acp = Effect.fn("LaunchFacts.acp")(function* (run: Run, text: string, cfg: AgentConfigRow) {
      if (run.kind === "compact") return yield* new LaunchRefused({ reason: "an ACP agent's conversation can't be compacted" })
      const c = yield* gatherCommon(run, text, { cfg, codex: true, acp: true, grant: false })
      const { task, cwd, docs, permissionMode, configDir } = c
      const model = nonBlank(task.model)
      const effort = nonBlank(task.effort)
      const launched = yield* acpLaunch({
        run: run.id,
        runDir: dir.path(run.id),
        kind: run.kind,
        task,
        cwd,
        exe: config.exe,
        home: config.home,
        configDir,
        command: cfg.command,
        tmp: c.tmp,
        model,
        effort,
        permissionMode,
        tools: c.tools,
        served: c.served,
        githubAccount: c.githubAccount,
        systemPrompt: c.systemPrompt,
        prompt: c.prompt,
        promptId: c.promptId,
        mcp: c.mcp,
      })
      yield* runs.update(run.id, { config_dir: configDir ?? "", effort: effort ?? "" })
      return {
        spec: launched.spec,
        writesDocuments: docs !== null,
        rewind: null,
        started: startedWith(c.workspace, c.reports),
        runStart: { runtime: "acp", model: model ?? "", effort: effort ?? "", permission_mode: permissionMode, resume: task.session_id !== null },
      } satisfies Prepared
    })

    const threadStart = Effect.fnUntraced(function* (task: Task) {
      const key = threadConfigKey(task)
      if (key === null) return undefined
      const available = yield* tasks.configs(task.profile_id, null)
      const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
      const claude_config_id = available.find((id) => id === (profile?.[key] ?? null)) ?? available[0] ?? null
      if (key !== "assistant_config_id") {
        const out: ThreadStart = { claude_config_id }
        return out
      }
      const now = claude_config_id === null ? null : Option.getOrNull(yield* configs.get(claude_config_id))
      const gone = task.claude_config_id !== null && Option.isNone(yield* configs.get(task.claude_config_id))
      const was = gone ? null : { agent: agentOf(yield* configOf(task)), model: task.model, effort: task.effort }
      const out: ThreadStart = { claude_config_id, ...assistantStart({ profile, agent: agentOf(now), was }) }
      return out
    })

    const launch = Effect.fn("LaunchFacts.launch")(function* (run: Run, text: string) {
      const task = yield* load(run.task_id)
      const cfg = yield* configOf(task)
      if (cfg === null || cfg.agent === "claude") return yield* claude(run, text)
      if (task.claude_config_id === null && task.session_id === null) yield* tasks.write(task.id, { claude_config_id: cfg.id }, run.created_at)
      return cfg.agent === "acp" ? yield* acp(run, text, cfg) : yield* codex(run, text, cfg)
    })

    const workEnv = Effect.fn("LaunchFacts.workEnv")(function* (task: Task) {
      const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
      const workspace = yield* assistantLaunch.workspace(task).pipe(Effect.orElseSucceed(() => null))
      const at = workspace?.cwd ?? (yield* cwdOf(task, project?.repo_path ?? null))
      const cwd = expand(at === task.worktree_path && project !== null && !(yield* exists(at)) ? project.repo_path : at)
      const cfg = yield* configOf(task)
      const configDir = yield* configDirOf(task, cfg)
      const env: Record<string, string> = Object.fromEntries(yield* apiEnv(cfg))
      const homeVar = cfg?.agent === "codex" ? "CODEX_HOME" : cfg?.agent === "acp" ? "GEMINI_HOME" : "CLAUDE_CONFIG_DIR"
      if (configDir !== null) env[homeVar] = expand(configDir)
      return { cwd, env }
    })

    return { launch, claude, config: configOf, documentsOf: (task: TaskId) => dataDir.documents(task), threadStart, workEnv }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type LaunchFactsShape = LaunchFacts["Service"]
