import { Effect, Layer, Option } from "effect"
import { Invalid } from "@huntaway/contracts"
import type { ProjectId } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { RepoBranches } from "../tasks/RepoBranches.ts"
import { Git } from "./Git.ts"
import { expandHome, lines } from "./paths.ts"

export const branchNamesOf = (refs: ReadonlyArray<string>, remotes: ReadonlyArray<string>): ReadonlyArray<string> => {
  const byLength = remotes.toSorted((a, b) => b.length - a.length)
  const out = new Set<string>()
  for (const ref of refs) {
    if (ref.startsWith("refs/heads/")) out.add(ref.slice("refs/heads/".length))
    else if (ref.startsWith("refs/remotes/")) {
      const rest = ref.slice("refs/remotes/".length)
      const remote = byLength.find((r) => rest.startsWith(`${r}/`))
      const name = remote === undefined ? rest.slice(rest.indexOf("/") + 1) : rest.slice(remote.length + 1)
      if (name !== "" && name !== "HEAD" && name !== rest) out.add(name)
    }
  }
  return [...out]
}

export const branchReader = Layer.effectDiscard(
  Effect.gen(function* () {
    const branches = yield* RepoBranches
    const projects = yield* ProjectRepo
    const g = yield* Git
    const config = yield* ServerConfig
    yield* branches.register(
      Effect.fnUntraced(function* (id: ProjectId) {
        const project = Option.getOrNull(yield* projects.get(id))
        if (project === null) return yield* new Invalid({ field: "also_in", reason: `project ${id} isn't there` })
        const dir = expandHome(project.repo_path, config.home)
        const cant = (why: string) => new Invalid({ field: "also_in", reason: `can't read the branches of ${project.name} (${project.repo_path}): ${why}` })
        const read = (args: ReadonlyArray<string>) => g.ok(dir, args).pipe(Effect.mapError((e) => cant(e.reason)))
        if (!(yield* g.isRepo(dir))) return yield* cant("it isn't a git repository")
        const refs = lines(yield* read(["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"]))
        const common = (yield* read(["rev-parse", "--path-format=absolute", "--git-common-dir"])).trim()
        return { repository: (yield* g.canonicalize(common)) ?? common, branches: branchNamesOf(refs, lines(yield* read(["remote"]))) }
      }),
    )
  }),
)
