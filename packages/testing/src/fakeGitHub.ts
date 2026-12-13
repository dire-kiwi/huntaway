import { Effect, FileSystem, Schema } from "effect"
import type { FakeGhCall, FakeGitHubState, FakePull } from "../bin/fake-gh-state.ts"
import { REPO_ROOT } from "./fakeAgent.ts"
import { fakeBin } from "./helpers.ts"

export type {
  FakeAccount,
  FakeCheck,
  FakeComment,
  FakeGhCall,
  FakeGitHubState,
  FakeIssue,
  FakePull,
  FakeRepo,
  FakeReview,
  FakeRoute,
  FakeRun,
  FakeThread,
  FakeThreadComment,
} from "../bin/fake-gh-state.ts"

export const FAKE_GH = `${REPO_ROOT}packages/testing/bin/fake-gh`

export const fakePull = (pull: Partial<FakePull> & { readonly number: number; readonly head: string }): FakePull => ({
  title: `PR ${pull.number}`,
  body: "",
  state: "OPEN",
  base: "main",
  ...pull,
})

export interface FakeGitHub {
  readonly bin: string
  readonly path: string
  readonly state: Effect.Effect<FakeGitHubState>
  readonly update: (f: (state: FakeGitHubState) => FakeGitHubState) => Effect.Effect<void>
  readonly calls: Effect.Effect<ReadonlyArray<FakeGhCall>>
  readonly pull: (repo: string, number: number) => Effect.Effect<FakePull | undefined>
}

const StateJson = Schema.fromJsonString(Schema.declare((u): u is FakeGitHubState => typeof u === "object" && u !== null))

export const fakeGitHub = (initial: FakeGitHubState = {}) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const { dir, bin } = yield* fakeBin("gh", "HUNTAWAY_FAKE_GH_STATE", "{dir}/github.json", FAKE_GH)
    const path = `${dir}/github.json`
    const write = (state: FakeGitHubState) => Schema.encodeEffect(StateJson)(state).pipe(Effect.flatMap((text) => fs.writeFileString(path, text)))
    yield* write(initial)
    const state = fs.readFileString(path).pipe(Effect.flatMap(Schema.decodeEffect(StateJson)), Effect.orDie)
    return {
      bin,
      path,
      state,
      update: (f) => Effect.flatMap(state, (s) => write(f(s))).pipe(Effect.orDie),
      calls: Effect.map(state, (s) => s.calls ?? []),
      pull: (repo, number) => Effect.map(state, (s) => s.repos?.[repo]?.pulls?.find((p) => p.number === number)),
    } satisfies FakeGitHub
  }).pipe(Effect.orDie)
