import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { NotFound } from "../errors.ts"
import { RunId, TaskId } from "../ids.ts"
import { NullInt, NullStr, OptBool, OptInt, OptNullStr, OptNum, OptStr, StrArr } from "../schema.ts"
import { Auth } from "../session.ts"
import { Agent, Rewind, Task } from "../task.ts"
import { Timestamp } from "../time.ts"
import { ErrAll, ErrNC, ErrNIC, ErrNU, gitRpc, readRpc } from "./helpers.ts"

export const DiffResult = Schema.Struct({
  available: Schema.Boolean,
  reason: OptStr,
  dir: OptStr,
  base: OptNullStr,
  merge_base: OptNullStr,
  commits: OptStr,
  stat: OptStr,
  patch: OptStr,
  untracked: Schema.optional(StrArr),
  branch: OptStr,
})
export interface DiffResult extends Schema.Schema.Type<typeof DiffResult> {}

export const MergeWork = Schema.Struct({
  base: NullStr,
  branch: Schema.Literals(["ok", "none", "gone"]),
  worktree: Schema.Literals(["ok", "none", "gone"]),
  commits: NullInt,
  uncommitted: NullInt,
})
export interface MergeWork extends Schema.Schema.Type<typeof MergeWork> {}

export const GitFile = Schema.Struct({ path: Schema.String, orig_path: NullStr, x: Schema.String, y: Schema.String })
export interface GitFile extends Schema.Schema.Type<typeof GitFile> {}

export const GitCommit = Schema.Struct({
  sha: Schema.String,
  author: Schema.String,
  time: Schema.Finite,
  subject: Schema.String,
  on_branch: Schema.Boolean,
  unpushed: Schema.Boolean,
})
export interface GitCommit extends Schema.Schema.Type<typeof GitCommit> {}

export const GitStash = Schema.Struct({ index: Schema.Int, sha: Schema.String, time: Schema.Finite, subject: Schema.String })
export interface GitStash extends Schema.Schema.Type<typeof GitStash> {}

export const RepoState = Schema.Literals(["rebasing", "merging", "cherry-picking", "reverting"])
export type RepoState = typeof RepoState.Type

export const GitStatus = Schema.Struct({
  available: Schema.Boolean,
  reason: OptStr,
  dir: OptStr,
  folder: OptNullStr,
  head: OptNullStr,
  branch: OptNullStr,
  upstream: OptNullStr,
  ahead: OptInt,
  behind: OptInt,
  base: OptNullStr,
  merge_base: OptNullStr,
  state: Schema.optional(Schema.NullOr(RepoState)),
  files: Schema.optional(Schema.Array(GitFile)),
  truncated: OptBool,
  commits: Schema.optional(Schema.Array(GitCommit)),
  stashes: Schema.optional(Schema.Array(GitStash)),
})
export interface GitStatus extends Schema.Schema.Type<typeof GitStatus> {}

export const GitFileDiff = Schema.Struct({ patch: Schema.String, too_large: OptBool, not_utf8: OptBool, preview: OptStr })
export interface GitFileDiff extends Schema.Schema.Type<typeof GitFileDiff> {}

export const GitShown = Schema.Struct({ sha: OptStr, author: OptStr, email: OptStr, time: OptNum, message: OptStr, patch: Schema.String })
export interface GitShown extends Schema.Schema.Type<typeof GitShown> {}

export const GitTree = Schema.Struct({
  available: Schema.Boolean,
  reason: OptStr,
  folder: OptNullStr,
  files: StrArr,
  truncated: Schema.Boolean,
  ignored: Schema.optional(StrArr),
})
export interface GitTree extends Schema.Schema.Type<typeof GitTree> {}

export const GitFileContent = Schema.Struct({
  path: Schema.String,
  size: Schema.Int,
  text: OptStr,
  binary: OptBool,
  too_large: OptBool,
  not_utf8: OptBool,
})
export interface GitFileContent extends Schema.Schema.Type<typeof GitFileContent> {}

export const GitSymbolHit = Schema.Struct({ path: Schema.String, line: Schema.Int, column: Schema.Int, text: Schema.String, definition: Schema.Boolean })
export interface GitSymbolHit extends Schema.Schema.Type<typeof GitSymbolHit> {}

export const GitSymbol = Schema.Struct({ name: Schema.String, hits: Schema.Array(GitSymbolHit), truncated: Schema.Boolean })
export interface GitSymbol extends Schema.Schema.Type<typeof GitSymbol> {}

export const GitStashAction = Schema.Literals(["push", "apply", "pop", "drop"])
export type GitStashAction = typeof GitStashAction.Type
export const GitStashMode = Schema.Literals(["all", "staged", "unstaged"])
export type GitStashMode = typeof GitStashMode.Type
export const GitResetMode = Schema.Literals(["soft", "mixed", "hard"])
export type GitResetMode = typeof GitResetMode.Type

export class GitRpcs extends RpcGroup.make(
  gitRpc("git.setupWorktree", { payload: { id: TaskId }, success: Task, error: ErrNIC }),
  gitRpc("git.teardownWorktree", { payload: { id: TaskId, force: OptBool, delete_branch: OptBool }, success: Task, error: ErrNC }),
  readRpc("git.taskDiff", { payload: { id: TaskId }, success: DiffResult, error: NotFound }),
  readRpc("git.mergeWork", { payload: { id: TaskId }, success: MergeWork, error: NotFound }),
  readRpc("git.status", { payload: { id: TaskId }, success: GitStatus, error: ErrAll }),
  readRpc("git.diff", { payload: { id: TaskId, path: Schema.String, staged: OptBool, untracked: OptBool }, success: GitFileDiff, error: ErrAll }),
  readRpc("git.show", { payload: { id: TaskId, rev: Schema.String, stash: OptBool }, success: GitShown, error: ErrAll }),
  readRpc("git.files", { payload: { id: TaskId, ignored: OptBool, open: Schema.optional(StrArr) }, success: GitTree, error: ErrAll }),
  readRpc("git.readFile", { payload: { id: TaskId, path: Schema.String }, success: GitFileContent, error: ErrAll }),
  readRpc("git.symbol", { payload: { id: TaskId, name: Schema.String, path: OptStr }, success: GitSymbol, error: ErrAll }),
  gitRpc("git.stage", { payload: { id: TaskId, paths: StrArr }, success: Schema.Void, error: ErrAll }),
  gitRpc("git.unstage", { payload: { id: TaskId, paths: StrArr }, success: Schema.Void, error: ErrAll }),
  gitRpc("git.discard", { payload: { id: TaskId, paths: StrArr, staged: OptBool }, success: Schema.Void, error: ErrAll }),
  gitRpc("git.apply", { payload: { id: TaskId, patch: Schema.String, cached: OptBool, reverse: OptBool }, success: Schema.Void, error: ErrAll }),
  gitRpc("git.commit", {
    payload: { id: TaskId, message: Schema.String, amend: OptBool, reword: OptBool },
    success: Schema.Struct({ head: Schema.String }),
    error: ErrAll,
  }),
  gitRpc("git.stash", {
    payload: { id: TaskId, action: GitStashAction, mode: Schema.optional(GitStashMode), message: OptStr, index: OptInt, sha: OptStr },
    success: Schema.Struct({ output: Schema.String }),
    error: ErrAll,
  }),
  gitRpc("git.reset", { payload: { id: TaskId, rev: Schema.String, mode: GitResetMode }, success: Schema.Void, error: ErrAll }),
).middleware(Auth) {}

export const TurnStats = Schema.Struct({ files: Schema.Int, additions: Schema.Int, deletions: Schema.Int, excluded: StrArr, excluded_count: Schema.Int })
export interface TurnStats extends Schema.Schema.Type<typeof TurnStats> {}

const TurnConversation = Schema.Union([
  Schema.Struct({ ok: Schema.Literal(true), fresh: Schema.Boolean }),
  Schema.Struct({ ok: Schema.Literal(false), reason: Schema.String }),
])

const TurnRewind = Schema.Union([
  Schema.Struct({ ok: Schema.Literal(true), conversation: TurnConversation }),
  Schema.Struct({ ok: Schema.Literal(false), reason: Schema.String }),
])

export const Turn = Schema.Struct({
  turn: Schema.Int,
  n: Schema.Int,
  before_n: NullInt,
  run_id: Schema.NullOr(RunId),
  message_id: NullInt,
  text: Schema.String,
  auto: Schema.Boolean,
  review_round: NullInt,
  status: Schema.NullOr(Schema.Literals(["done", "stopped", "failed"])),
  stale: Schema.Boolean,
  at: Timestamp,
  head: NullStr,
  before_head: NullStr,
  stats: Schema.NullOr(TurnStats),
  diff: Schema.Boolean,
  rewind: TurnRewind,
})
export interface Turn extends Schema.Schema.Type<typeof Turn> {}

export const Turns = Schema.Union([
  Schema.Struct({ available: Schema.Literal(true), turns: Schema.Array(Turn), head: NullStr, rewind: Schema.NullOr(Rewind), agent: Agent }),
  Schema.Struct({ available: Schema.Literal(false), reason: Schema.String, turns: Schema.Array(Turn), rewind: Schema.NullOr(Rewind) }),
])
export type Turns = typeof Turns.Type

export const TurnDiff = Schema.Struct({ patch: Schema.String, too_large: Schema.Boolean, stats: TurnStats, excluded: StrArr })
export interface TurnDiff extends Schema.Schema.Type<typeof TurnDiff> {}

export const RewindResult = Schema.Struct({
  message: Schema.Struct({ text: NullStr, auto: Schema.Boolean }),
  task: Schema.NullOr(Task),
  written: Schema.Int,
  removed: Schema.Int,
  skipped: StrArr,
  branch: Schema.NullOr(Schema.Struct({ from: Schema.String, to: Schema.String })),
  kept: Schema.String,
})
export interface RewindResult extends Schema.Schema.Type<typeof RewindResult> {}

export class CheckpointRpcs extends RpcGroup.make(
  readRpc("checkpoints.turns", { payload: { task_id: TaskId }, success: Turns, error: ErrNU }),
  readRpc("checkpoints.turnDiff", { payload: { task_id: TaskId, from: Schema.Int, to: Schema.Int }, success: TurnDiff, error: ErrAll }),
  gitRpc("checkpoints.rewind", {
    payload: { task_id: TaskId, message_id: Schema.Int, conversation: OptBool, branch: OptBool },
    success: RewindResult,
    error: ErrAll,
  }),
  gitRpc("checkpoints.cancelRewind", { payload: { task_id: TaskId }, success: Task, error: NotFound }),
).middleware(Auth) {}
