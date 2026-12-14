import { Effect, FileSystem, Option } from "effect"
import type { Project, Task } from "@huntaway/contracts"
import { fakePull, git } from "@huntaway/testing"
import type { FakeGitHubState, FakePull } from "@huntaway/testing"
import { ProjectRepo } from "../../projects/ProjectRepo.ts"

const projectDir = (id: Project["id"] | null) =>
  Effect.flatMap(id === null ? Effect.succeedNone : Effect.flatMap(ProjectRepo, (r) => r.get(id)), (found) =>
    Option.isSome(found) ? Effect.succeed(found.value.repo_path) : Effect.die("no project"),
  )

export const onGitHub = (p: Project, url = "git@github.com:o/r.git") =>
  Effect.gen(function* () {
    const dir = yield* projectDir(p.id)
    yield* (yield* FileSystem.FileSystem).makeDirectory(dir, { recursive: true }).pipe(Effect.orDie)
    yield* git(dir, ["init", "-q", "-b", "main"])
    yield* git(dir, ["remote", "add", "origin", url])
    return dir
  })

export const setOrigin = (t: Task, url: string) => Effect.flatMap(projectDir(t.project_id), (dir) => git(dir, ["remote", "set-url", "origin", url]))

export const pull7 = (fields: Partial<FakePull> = {}): FakePull => fakePull({ number: 7, head: "feature", headOid: "a1", title: "A change", ...fields })

export const github = (pulls: ReadonlyArray<FakePull>, jobs: Readonly<Record<string, string>> = {}): FakeGitHubState => ({
  accounts: [{ host: "github.com", login: "me", token: "tok-me", active: true }],
  repos: { "o/r": { pulls: [...pulls], jobs: { ...jobs } } },
})

export const failedCheck = (name: string, id: number) => ({
  name,
  state: "FAILURE",
  bucket: "fail",
  workflow: "Tests",
  required: true,
  id,
  link: `https://github.com/o/r/actions/runs/1/job/${id}`,
})
