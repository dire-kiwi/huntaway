import { Cause, Context, Deferred, Effect, Exit, FiberSet, FileSystem, Layer, Ref } from "effect"
import { SecureRandom } from "effect/crypto"
import type { Rewind, RewindResult, RunId, Task, TaskId, Timestamp, Turn, TurnDiff, Turns } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Events } from "../platform/Events.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound, Tasks } from "../tasks/Tasks.ts"
import { WriteNo } from "../threads/model.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import type { UserMessageData } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { CheckpointRepo } from "./CheckpointRepo.ts"
import { broughtIn, names, numstat, turnStats, withoutFiles } from "./checkpoints/changed.ts"
import { conversation } from "./checkpoints/conversation.ts"
import type { Convo } from "./checkpoints/conversation.ts"
import { head, outputLines, snapshot, text, tools } from "./checkpoints/git.ts"
import { CheckpointFailed, CheckpointInvalid, CheckpointNotFound, MAX_CHECKPOINTS, MAX_DIFF, refName, refPrefix, RewindRefused } from "./checkpoints/model.ts"
import type { Checkpoint, Snap, TurnStatus } from "./checkpoints/model.ts"
import { restore, unstaged } from "./checkpoints/restore.ts"
import { Git } from "./Git.ts"
import { expandHome } from "./paths.ts"

export { pendingRewind } from "./checkpoints/conversation.ts"
export { CheckpointFailed, CheckpointInvalid, CheckpointNotFound, RewindRefused } from "./checkpoints/model.ts"
export type { Checkpoint, TurnStatus } from "./checkpoints/model.ts"

export interface TurnRun {
  readonly id: RunId
  readonly task_id: TaskId
  readonly kind: string
  readonly write_no: number | null
  readonly agent_at: string | null
}

export interface StartedRun {
  readonly id: RunId
  readonly kind: string
  readonly created_at: Timestamp
}

export const CheckpointCap = Context.Reference<number>("huntaway-server/git/Checkpoints/CheckpointCap", { defaultValue: () => MAX_CHECKPOINTS })

const label = (m: UserMessageData): string => {
  const t = (m.user_text ?? m.text).trim()
  return t.length > 300 ? `${t.slice(0, 299)}…` : t
}
const plural = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`
const IN_PROGRESS = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"]

const row = (n: number, at: Timestamp, fields: Partial<Checkpoint> & Pick<Checkpoint, "kind" | "sha" | "tree" | "head">): Checkpoint => ({
  n,
  before_n: null,
  run_id: null,
  turn: null,
  write_no: null,
  status: null,
  session: null,
  agent_at: null,
  stats: null,
  stale: 0,
  created_at: at,
  ...fields,
})

export class Checkpoints extends Context.Service<Checkpoints>()("huntaway-server/git/Checkpoints", {
  make: Effect.gen(function* () {
    const git = yield* Git
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const repo = yield* CheckpointRepo
    const taskRepo = yield* TaskRepo
    const tasks = yield* Tasks
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const events = yield* Events
    const configs = yield* AgentConfigRepo
    const cap = yield* CheckpointCap
    const t = tools(git, fs, random.uuidV4())
    const workers = yield* FiberSet.make()
    const pending = yield* Ref.make<ReadonlyMap<TaskId, ReadonlyArray<Effect.Effect<void>>>>(new Map())

    const work = (task: TaskId): Effect.Effect<void> =>
      Effect.gen(function* () {
        let job = (yield* Ref.get(pending)).get(task)?.[0]
        while (job !== undefined) {
          yield* job
          job = yield* Ref.modify(pending, (all) => {
            const rest = (all.get(task) ?? []).slice(1)
            const next = new Map(all)
            if (rest.length === 0) next.delete(task)
            else next.set(task, rest)
            return [rest[0], next] as const
          })
        }
      })

    const enqueue = Effect.fnUntraced(function* <E>(task: TaskId, job: Effect.Effect<void, E>) {
      const safe = job.pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${task} a checkpoint job failed`, cause)))
      const first = yield* Ref.modify(pending, (all) => {
        const queue = all.get(task)
        return [queue === undefined, new Map(all).set(task, [...(queue ?? []), safe])] as const
      })
      if (first) yield* FiberSet.run(workers, work(task))
    })

    const queued = <A, E>(task: TaskId, effect: Effect.Effect<A, E>): Effect.Effect<A, E> =>
      Effect.gen(function* () {
        const done = yield* Deferred.make<A, E>()
        yield* enqueue(
          task,
          Effect.flatMap(Effect.exit(effect), (exit) => Deferred.done(done, exit)),
        )
        return yield* Deferred.await(done)
      })

    const workDir = (task: Task): string | null => {
      if (task.kind !== "task") return null
      const d = task.work_dir
      if (d !== null && !d.startsWith("~") && !d.startsWith("/")) return `${dataDir.root}/${d}`
      if (d !== null) return expandHome(d, config.home)
      return task.task_type === "scratch" || task.task_type === "pen" || task.task_type === "learning" ? dataDir.documents(task.id) : null
    }

    const ownWorktree = Effect.fnUntraced(function* (task: Task) {
      if (task.kind !== "task" || !task.use_worktree || task.worktree_state !== "ready" || workDir(task) !== null || task.worktree_path === null) return null
      const path = expandHome(task.worktree_path, config.home)
      const info = yield* Effect.option(fs.stat(path))
      return info._tag === "Some" && info.value.type === "Directory" ? path : null
    })

    const worktreeTop = Effect.fnUntraced(function* (task: Task) {
      const wt = yield* ownWorktree(task)
      if (wt === null) return null
      const o = yield* t.run(wt, ["rev-parse", "--show-toplevel"]).pipe(Effect.orElseSucceed(() => null))
      return o !== null && o.ok ? text(o.stdout) : null
    })

    const load = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* taskRepo.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      return task
    })

    const wanted = (task: Task, run: { readonly kind: string }) => (run.kind === "compact" ? Effect.succeed(null) : ownWorktree(task))

    const keep = Effect.fnUntraced(function* (task: TaskId, top: string, snap: Snap, make: (n: number) => Checkpoint) {
      const n = yield* repo.nextN(task)
      const name = refName(task, n)
      yield* t.ok(top, ["update-ref", name, snap.sha])
      const c = make(n)
      yield* repo.insert(task, c).pipe(Effect.onError(() => t.run(top, ["update-ref", "-d", name]).pipe(Effect.ignore)))
      return c
    })

    const prune = Effect.fnUntraced(function* (task: TaskId, top: string) {
      const old = yield* repo.beyond(task, cap)
      if (old.length === 0) return
      yield* t.ok(top, ["update-ref", "--stdin"], { stdin: old.map((n) => `delete ${refName(task, n)}\n`).join("") })
      yield* repo.remove(task, old)
    })

    const requireTop = Effect.fnUntraced(function* (id: TaskId) {
      const top = yield* worktreeTop(yield* load(id))
      if (top === null) return yield* new CheckpointFailed({ reason: "no worktree" })
      return top
    })

    const beforeRun = Effect.fn("Checkpoints.beforeRun")(function* (task: Task, run: StartedRun) {
      if ((yield* wanted(task, run)) === null) return
      const session = task.session_id
      yield* queued(
        task.id,
        Effect.gen(function* () {
          const top = yield* requireTop(task.id)
          const last = yield* repo.latest(task.id)
          const snap = yield* snapshot(t, top, last)
          if (last === null || last.tree !== snap.tree || last.head !== snap.head) {
            const at = yield* nowTimestamp
            yield* keep(task.id, top, snap, (n) => row(n, at, { kind: "start", sha: snap.sha, tree: snap.tree, head: snap.head, run_id: run.id, session }))
            yield* prune(task.id, top)
          }
        }),
      ).pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${task.id} couldn't take a checkpoint before the run`, cause)))
    })

    const afterTurn = Effect.fn("Checkpoints.afterTurn")(function* (run: TurnRun, status: TurnStatus) {
      const task = yield* taskRepo.get(run.task_id)
      if (task === null || (yield* wanted(task, run)) === null) return
      const session = task.session_id
      yield* enqueue(
        task.id,
        Effect.gen(function* () {
          const top = yield* requireTop(task.id)
          const before = yield* repo.latest(task.id)
          const snap = yield* snapshot(t, top, before)
          const stats =
            before === null
              ? null
              : yield* turnStats(t, top, before, snap).pipe(
                  Effect.catchCause((cause) => Effect.as(Effect.logWarning(`task=${task.id} couldn't count a turn's changes`, cause), null)),
                )
          const turn = yield* repo.nextTurn(task.id)
          const at = yield* nowTimestamp
          yield* keep(task.id, top, snap, (n) =>
            row(n, at, {
              kind: "turn",
              sha: snap.sha,
              tree: snap.tree,
              head: snap.head,
              before_n: before?.n ?? null,
              run_id: run.id,
              turn,
              write_no: run.write_no,
              status,
              session,
              agent_at: run.agent_at,
              stats,
            }),
          )
          yield* prune(task.id, top)
          yield* events.emit({ type: "checkpoints", task_id: task.id })
        }).pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${task.id} couldn't take a checkpoint after a turn`, cause))),
      )
    })

    const forget = Effect.fn("Checkpoints.forget")(function* (task: TaskId, dir: string) {
      yield* queued(
        task,
        Effect.gen(function* () {
          const refs = yield* t.ok(dir, ["for-each-ref", "--format=delete %(refname)", refPrefix(task)])
          if (refs.length > 0) yield* t.ok(dir, ["update-ref", "--stdin"], { stdin: refs })
          yield* repo.removeAll(task)
        }),
      ).pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${task} couldn't drop the task's checkpoints`, cause)))
    })

    const settled = (task: TaskId) => queued(task, repo.list(task))

    const planOnly = Effect.fn("Checkpoints.planOnly")(function* (task: Task, run: StartedRun) {
      if (task.kind !== "task" || run.kind !== "prompt" || !task.labels.includes("plan")) return false
      if (!(yield* repo.publishedSince(task.id, run.created_at)) || (yield* repo.createdTasksSince(task.id, run.created_at))) return false
      if (workDir(task) !== null) return true
      if ((yield* ownWorktree(task)) === null) return false
      const all = yield* settled(task.id)
      const theirs = all.filter((c) => c.kind === "turn" && c.run_id === run.id)
      return (
        theirs.length > 0 &&
        theirs.every((c) => {
          const before = all.find((b) => b.n === c.before_n)
          return c.stats !== null && c.stats.files === 0 && before !== undefined && before.head === c.head
        })
      )
    })

    const agentOf = Effect.fnUntraced(function* (task: Task) {
      if (task.claude_config_id === null) return "claude" as const
      const cfg = yield* configs.get(task.claude_config_id)
      return cfg._tag === "Some" ? cfg.value.agent : "claude"
    })

    const refsOf = Effect.fnUntraced(function* (task: TaskId, top: string) {
      const o = yield* t.run(top, ["for-each-ref", "--format=%(refname:lstrip=-1)", refPrefix(task)]).pipe(Effect.orElseSucceed(() => null))
      const have = new Set<number>()
      if (o !== null) for (const l of outputLines(o.stdout)) if (/^[+-]?\d+$/.test(l.trim())) have.add(Number(l.trim()))
      return have
    })

    const turns = Effect.fn("Checkpoints.turns")(function* (id: TaskId): Effect.fn.Return<Turns, TaskNotFound | CheckpointFailed> {
      const task = yield* load(id)
      const top = yield* worktreeTop(task)
      if (top === null) {
        const reason = task.use_worktree ? "the task's worktree isn't set up" : "the task works in its project's repository, not a worktree of its own"
        return { available: false, reason, turns: [], rewind: task.rewind }
      }
      const rows = yield* repo.list(id)
      const have = yield* refsOf(id, top)
      const messages = new Map<number, UserMessageData>()
      for (const r of rows) {
        if (r.write_no === null || messages.has(r.write_no)) continue
        const m = yield* readers.userMessage(id, WriteNo.make(r.write_no))
        if (m !== null) messages.set(r.write_no, m)
      }
      const first = yield* readers.firstUserMessage(id)
      const agent = yield* agentOf(task)
      const list = rows.flatMap((r): ReadonlyArray<Turn> => {
        if (r.kind !== "turn") return []
        const before = r.before_n !== null && have.has(r.before_n) && rows.some((x) => x.n === r.before_n) ? r.before_n : null
        const m = r.write_no === null ? undefined : messages.get(r.write_no)
        const files = task.running
          ? "the agent is running"
          : r.stale > 0
            ? "a rewind has gone back to before this turn"
            : before === null
              ? "there's no checkpoint from before this turn"
              : r.write_no === null
                ? "the message this turn started with isn't known"
                : null
        const c = conversation(task.session_id, rows, r, agent, first)
        const round = m?.review_round
        return [
          {
            turn: r.turn ?? 0,
            n: r.n,
            before_n: before,
            run_id: r.run_id,
            message_id: r.write_no,
            text: m === undefined ? "" : label(m),
            auto: m?.auto === true,
            review_round: round !== undefined && Number.isInteger(round) && round >= 0 ? round : null,
            status: r.status,
            stale: r.stale > 0,
            at: r.created_at,
            head: r.head,
            before_head: before === null ? null : (rows.find((x) => x.n === before)?.head ?? null),
            stats: r.stats,
            diff: before !== null && have.has(r.n),
            rewind:
              files !== null
                ? { ok: false, reason: files }
                : { ok: true, conversation: "ok" in c ? { ok: true, fresh: c.ok._tag === "Fresh" } : { ok: false, reason: c.err } },
          },
        ]
      })
      return { available: true, turns: list, head: yield* head(t, top), rewind: task.rewind, agent }
    })

    const stillThere = Effect.fnUntraced(function* (task: TaskId, top: string, c: Checkpoint, detail: string) {
      const o = yield* t.run(top, ["rev-parse", "-q", "--verify", `${refName(task, c.n)}^{commit}`]).pipe(Effect.orElseSucceed(() => null))
      if (o === null || !o.ok || text(o.stdout) !== c.sha) return yield* new RewindRefused({ reason: "changed_meanwhile", detail })
      return c
    })

    const turnDiff = Effect.fn("Checkpoints.turnDiff")(function* (
      id: TaskId,
      fromN: number,
      toN: number,
    ): Effect.fn.Return<TurnDiff, TaskNotFound | CheckpointInvalid | CheckpointNotFound | RewindRefused | CheckpointFailed> {
      const top = yield* worktreeTop(yield* load(id))
      if (top === null) return yield* new CheckpointInvalid({ field: "task_id", reason: "the task has no worktree" })
      const rows = yield* repo.list(id)
      const find = (n: number) => {
        const c = rows.find((r) => r.n === n)
        return c === undefined ? Effect.fail(new CheckpointNotFound({ n })) : Effect.succeed(c)
      }
      const from = yield* find(fromN)
      const to = yield* find(toN)
      for (const c of [from, to]) yield* stillThere(id, top, c, `checkpoint ${c.n} is gone from the repository`)
      const excluded = yield* broughtIn(t, top, from.head, to.head, to.tree)
      const s = yield* numstat(t, top, from.sha, to.sha, excluded)
      const raw = yield* t.ok(top, [
        "-c",
        "core.quotePath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        from.sha,
        to.sha,
        "--",
      ])
      const patch = withoutFiles(new TextDecoder().decode(raw), new Set(s.leftOut))
      const tooLarge = new TextEncoder().encode(patch).length > MAX_DIFF
      return {
        patch: tooLarge ? "" : patch,
        too_large: tooLarge,
        stats: { files: s.files, additions: s.additions, deletions: s.deletions, excluded: s.leftOut.slice(0, 200), excluded_count: s.leftOut.length },
        excluded: s.leftOut,
      }
    })

    const busy = Effect.fnUntraced(function* (task: Task) {
      if (task.running) return "The agent is running: stop it before rewinding"
      if ((yield* taskRepo.reviewThreads(task.id)).some((r) => r.running)) {
        return "A review of the task is running in its worktree: wait for it or stop it first"
      }
      const lead = task.lead_id == null ? null : yield* taskRepo.heldBy(task.id)
      return lead === null ? null : `Its set's lead, ${lead.key}, is working in its worktree: wait for its run to end or stop it first`
    })

    const rewindNow = Effect.fnUntraced(function* (id: TaskId, message: number, options: { readonly conversation: boolean; readonly branch: boolean }) {
      const task = yield* load(id)
      const why = yield* busy(task)
      if (why !== null) return yield* new RewindRefused({ reason: "agent_running", detail: why })
      const top = yield* worktreeTop(task)
      if (top === null) return yield* new CheckpointInvalid({ field: "task_id", reason: "the task has no worktree of its own to rewind" })
      const gitDir = text(yield* t.ok(top, ["rev-parse", "--absolute-git-dir"]))
      for (const f of IN_PROGRESS) {
        if (yield* fs.exists(`${gitDir}/${f}`).pipe(Effect.orElseSucceed(() => false))) {
          return yield* new RewindRefused({
            reason: "in_use",
            detail: "A merge, rebase or cherry-pick is in progress in the worktree: finish or abort it first",
          })
        }
      }
      const rows = yield* repo.list(id)
      const turn = rows.find((r) => r.kind === "turn" && r.write_no === message && r.stale === 0)
      if (turn === undefined) {
        return yield* new CheckpointInvalid({
          field: "message_id",
          reason: "there's no checkpoint for this message's turn (or a rewind has gone back past it)",
        })
      }
      const before = turn.before_n === null ? undefined : rows.find((r) => r.n === turn.before_n)
      if (before === undefined) return yield* new RewindRefused({ reason: "changed_meanwhile", detail: "there's no checkpoint from before this turn" })
      yield* stillThere(id, top, before, "the checkpoint from before this turn is gone from the repository")
      let convo: Convo = { _tag: "Nothing" }
      if (options.conversation) {
        const c = conversation(task.session_id, rows, turn, yield* agentOf(task), yield* readers.firstUserMessage(id))
        if ("err" in c) return yield* new RewindRefused({ reason: "changed_meanwhile", detail: `Can't take the conversation back: ${c.err}` })
        convo = c.ok
      }

      const last = yield* repo.latest(id)
      const snap = yield* snapshot(t, top, last)
      const at = yield* nowTimestamp
      const kept = yield* keep(id, top, snap, (n) =>
        row(n, at, { kind: "rewind", sha: snap.sha, tree: snap.tree, head: snap.head, session: task.session_id, stale: 1 }),
      )
      const keptRef = refName(id, kept.n)

      let moved: readonly [old: string, current: string] | null = null
      if (before.head !== null && snap.head !== null && options.branch && before.head !== snap.head) {
        if (!(yield* git.isAncestor(top, before.head, snap.head))) {
          return yield* new RewindRefused({
            reason: "changed_meanwhile",
            detail: "The branch has been rewritten since (a rebase or reset), so it can't be moved back: rewind the files only",
          })
        }
        moved = [before.head, snap.head]
      }
      const restored = yield* Effect.gen(function* () {
        const done = yield* restore(t, top, snap.tree, before.tree)
        const unstage = new Set(done.changed)
        if (moved !== null) {
          const [old, current] = moved
          yield* t.ok(top, ["reset", "-q", "--soft", old])
          for (const p of yield* names(t, top, old, current)) if (!done.hidden.has(p)) unstage.add(p)
        }
        yield* unstaged(t, top, unstage)
        return done
      }).pipe(
        Effect.mapError(
          (e) =>
            new RewindRefused({
              reason: "changed_meanwhile",
              detail: `The rewind stopped part way: ${e.reason}. The files as they were are kept in ${keptRef} (${kept.sha}).`,
            }),
        ),
      )

      yield* repo.markStale(id, before.n, convo._tag === "Nothing" ? 1 : 2, kept.n)
      const n = turn.turn ?? 0
      const saidConvo =
        convo._tag === "Nothing"
          ? options.conversation
            ? "; the agent had no conversation to take back"
            : "; the agent's conversation is kept as it is"
          : convo._tag === "Fresh"
            ? "; the next message starts a new conversation"
            : "; the agent's next run goes on from before that message"
      const after =
        convo._tag === "Nothing"
          ? yield* load(id)
          : yield* tasks.change(id, () => (convo._tag === "Back" ? { rewind: convo.rewind } : { session_id: null, rewind: null, context: null }), Actor.user)
      const branch = moved === null ? "" : `; the branch is back at ${moved[0].slice(0, 8)} (from ${moved[1].slice(0, 8)})`
      let detail = `The files as they were are kept in ${keptRef} (${kept.sha}).`
      if (restored.skipped.length > 0) {
        detail +=
          "\nLeft as they are (submodules and other repositories, files marked skip-worktree or assume-unchanged, and files or folders the " +
          `checkpoints don't have, such as ignored ones): ${restored.skipped.join(", ")}`
      }
      yield* threads
        .notice(
          id,
          "info",
          `Rewound to before turn ${n}: ${plural(restored.written, "file")} restored, ${plural(restored.removed, "file")} removed${branch}${saidConvo}`,
          detail,
        )
        .pipe(Effect.ignore)
      yield* events.emit({ type: "checkpoints", task_id: id })
      const m = yield* readers.userMessage(id, WriteNo.make(message))
      return {
        message: { text: m === null ? null : (m.user_text ?? m.text), auto: m?.auto === true },
        task: after,
        written: restored.written,
        removed: restored.removed,
        skipped: restored.skipped,
        branch: moved === null ? null : { from: moved[1], to: moved[0] },
        kept: keptRef,
      } satisfies RewindResult
    })

    const rewind = Effect.fn("Checkpoints.rewind")(function* (
      id: TaskId,
      message: number,
      options: { readonly conversation: boolean; readonly branch: boolean },
    ): Effect.fn.Return<RewindResult, TaskNotFound | CheckpointInvalid | RewindRefused | CheckpointFailed> {
      yield* load(id)
      return yield* queued(id, rewindNow(id, message, options))
    })

    const cancelRewind = Effect.fn("Checkpoints.cancelRewind")(function* (id: TaskId) {
      return yield* tasks.change(id, (task) => (task.rewind === null ? null : { rewind: null }), Actor.user)
    })

    const rewound = Effect.fn("Checkpoints.rewound")(function* (id: TaskId, used: Rewind | null) {
      const exit = yield* Effect.exit(tasks.change(id, (task) => (task.rewind === null ? null : { rewind: null }), Actor.board))
      if (Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)) yield* Effect.logWarning(`task=${id} clearing the conversation rollback`, exit.cause)
      if (used !== null) yield* threads.notice(id, "info", `The conversation goes on from before turn ${used.turn}`).pipe(Effect.ignore)
    })

    return { beforeRun, afterTurn, forget, settled, planOnly, turns, turnDiff, rewind, cancelRewind, rewound }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
