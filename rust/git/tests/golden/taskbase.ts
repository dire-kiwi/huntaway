// The TypeScript git area's answers, for tests/golden.rs: reads a board (tasks, projects and profiles as their rows) and
// a list of questions on stdin, asks apps/server/src/git's TaskBase (and its helpers) each over the same repositories,
// and prints the answers as JSON, in order. Node runs it as it is (it strips the types).
//
//   node rust/git/tests/golden/taskbase.ts < input.json

import { Effect, FileSystem, Layer, Option } from "../../../../apps/server/node_modules/effect/dist/index.js"
import * as NodeServices from "../../../../apps/server/node_modules/@effect/platform-node/dist/NodeServices.js"
import { Git } from "../../../../apps/server/src/git/Git.ts"
import { GitHubAccess } from "../../../../apps/server/src/git/GitHubAccess.ts"
import { TaskBase } from "../../../../apps/server/src/git/TaskBase.ts"
import { branchNamesOf } from "../../../../apps/server/src/git/branchNames.ts"
import { uncommitted } from "../../../../apps/server/src/git/worktree/remove.ts"
import { folderName } from "../../../../apps/server/src/git/worktree/folder.ts"
import { Proc } from "../../../../apps/server/src/platform/Proc.ts"
import { ServerConfig } from "../../../../apps/server/src/platform/ServerConfig.ts"
import { ProfileRepo } from "../../../../apps/server/src/profiles/ProfileRepo.ts"
import { ProjectRepo } from "../../../../apps/server/src/projects/ProjectRepo.ts"
import { TaskRepo } from "../../../../apps/server/src/tasks/TaskRepo.ts"
import { Tasks } from "../../../../apps/server/src/tasks/Tasks.ts"
import { Threads } from "../../../../apps/server/src/threads/Threads.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const chunks = []
for await (const c of process.stdin) chunks.push(c)
const input = JSON.parse(Buffer.concat(chunks).toString("utf8"))
const byId = (rows) => new Map(rows.map((r) => [r.id, r]))
const tasks = byId(input.tasks)
const projects = byId(input.projects)
const profiles = byId(input.profiles)

// The board's repositories, as rows: only what TaskBase reads of them.
const stubs = Layer.mergeAll(
  Layer.succeed(ServerConfig, { agentEnv: {}, home: input.home, sshConfig: "/dev/null" }),
  Layer.succeed(GitHubAccess, { fetchEnv: () => Effect.succeed({}), pullRequest: () => Effect.succeed(null) }),
  Layer.succeed(TaskRepo, {
    get: (id) => Effect.succeed(tasks.get(id) ?? null),
    projectTasks: (id) =>
      Effect.succeed([...tasks.values()].filter((t) => t.project_id === id && t.kind === "task").toSorted((a, b) => a.position - b.position)),
  }),
  Layer.succeed(ProjectRepo, { get: (id) => Effect.succeed(Option.fromNullishOr(projects.get(id))) }),
  Layer.succeed(ProfileRepo, { get: (id) => Effect.succeed(Option.fromNullishOr(profiles.get(id))) }),
  Layer.succeed(Tasks, {}),
  Layer.succeed(Threads, {}),
)
const services = TaskBase.layerWith({ sshConfig: "/dev/null" }).pipe(
  Layer.provideMerge(Layer.mergeAll(Git.layer, Proc.layer)),
  Layer.provideMerge(stubs),
  Layer.provideMerge(NodeServices.layer),
)

const answer = (q) =>
  Effect.gen(function* () {
    const base = yield* TaskBase
    const g = yield* Git
    const task = q.id === undefined ? null : (tasks.get(q.id) ?? null)
    const project = task === null ? null : (projects.get(task.project_id) ?? null)
    switch (q.op) {
      case "diff":
        return yield* base.diff(q.id)
      case "mergeWork":
        return yield* base.mergeWork(task)
      case "hasWork":
        return yield* base.hasWorkToMerge(task)
      case "branches":
        return yield* base.branches(q.repo)
      case "taskBase":
        return yield* base.taskBase(task, project)
      case "changesBase":
        return yield* base.changesBase(q.dir, task, project)
      case "workScope":
        return yield* base.workScope(q.dir, task, project)
      case "compareRef":
        return yield* base.compareRef(q.repo, q.base)
      case "upstream":
        return yield* base.upstream(q.repo, q.base)
      case "github":
        return yield* base.github(q.repo, q.base)
      case "pushRemote":
        return yield* base.pushRemote(q.repo, q.base)
      case "uncommitted":
        return yield* uncommitted(g, yield* FileSystem.FileSystem, q.dir)
      case "branchNames":
        return branchNamesOf(q.refs, q.remotes)
      case "folderName":
        return folderName(q.project, q.task)
      default:
        return { unknown: q.op }
    }
  })

const out = await Effect.runPromise(
  Effect.forEach(input.ask, (q) => Effect.catchCause(answer(q), (cause) => Effect.succeed({ failed: q.op, cause: String(cause) }))).pipe(
    Effect.provide(services),
  ),
)
process.stdout.write(JSON.stringify(out))
