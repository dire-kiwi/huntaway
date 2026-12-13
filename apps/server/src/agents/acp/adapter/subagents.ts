import { Effect } from "effect"
import type { FileSystem } from "effect"
import {
  fullTranscriptPath,
  initialParentTranscriptState,
  initialSubagentTranscriptState,
  isFullTranscript,
  parseTranscriptLine,
  siblingTranscriptPaths,
  stepParentTranscript,
  stepSubagentTranscript,
  subagentClosedLine,
  subagentStartedLines,
  subagentStatusLine,
  transcriptPaths,
  truncatedPrefix,
} from "../subagents.ts"
import type { ParentSpawn, ParentTranscriptState, SubagentLaunchInput, SubagentLine, SubagentTranscriptState } from "../subagents.ts"

// Live Antigravity `transcript.jsonl` watcher for `acp-run` (HE-170): `agy acp` emits `invoke_subagent` with no
// `rawOutput` and sends no ACP updates for subagents. This watcher reads the parent conversation's `transcript.jsonl`
// (under `GEMINI_HOME` / `~/.gemini`) to discover each spawned subagent's `conversationId` and `logAbsoluteUri`, then
// tails each subagent's `transcript.jsonl` and emits Codex-shaped child-thread lines (`item/started`, `item/completed`,
// model updates, nested subagents, and completion status/summary).

export interface SubagentWatcherOptions {
  readonly fs: FileSystem.FileSystem
  readonly seed: string
  readonly sessionId: string
  /** Candidate `.gemini` home folders (e.g. `GEMINI_HOME`, `~/.gemini`). */
  readonly homes: ReadonlyArray<string>
}

export interface LinkedSubagent {
  readonly toolCallId: string
  readonly conversationId: string
}

export interface SpawnRegistration {
  readonly threadId: string
  readonly conversationId: string | null
  readonly linked: boolean
  /** Previously unlinked calls reconciled against newly discovered parent spawns during this registration. */
  readonly others: ReadonlyArray<LinkedSubagent>
}

export interface PollResult {
  readonly lines: ReadonlyArray<SubagentLine>
  /** Previously unlinked `invoke_subagent` calls that just matched a `conversationId` from `transcript.jsonl`. */
  readonly linked: ReadonlyArray<LinkedSubagent>
}

export interface SubagentWatcher {
  /** Snapshot existing lines of the parent and historical subagent transcripts (for resumed sessions). */
  readonly seedExisting: Effect.Effect<void>
  /** Match a completed `invoke_subagent` call against the parent transcript right away, or queue it for late linking. */
  readonly registerSpawn: (toolCallId: string, fallbackThreadId: string, input: SubagentLaunchInput) => Effect.Effect<SpawnRegistration>
  /** Poll parent and active subagent transcripts once and return any new Codex-shaped lines. */
  readonly poll: Effect.Effect<PollResult>
  /** Wake a tracked (or historical) subagent after a parent `send_message` targets it. */
  readonly wake: (id: string) => Effect.Effect<void>
  /** Mark killed subagent(s) (and their descendants) stopped after a parent `manage_subagents` kill, returning `thread/closed` lines for those that were running. */
  readonly markKilled: (ids: ReadonlyArray<string> | "all") => Effect.Effect<ReadonlyArray<SubagentLine>>
  /** Whether any subagent or pending spawn is actively running (fast poll). */
  readonly active: Effect.Effect<boolean>
  /** Poll interval: `"200 millis"` while any subagent is running/pending, `"1 second"` while completed subagents exist, or `null` when none exist. */
  readonly pollInterval: Effect.Effect<"200 millis" | "1 second" | null>
  /** Final poll plus closing any subagents still marked running when the adapter exits (`"failed"` on agent crash). */
  readonly finish: (outcome?: "normal" | "failed") => Effect.Effect<PollResult>
}

interface FileCursor {
  path: string | null
  full: boolean
  offset: number
}

interface Tracked {
  readonly conversationId: string
  /** Optional `logAbsoluteUri` path reported by `Created the following subagent:` (usually compact `transcript.jsonl`). */
  readonly hintPath: string | null
  cursor: FileCursor
  state: SubagentTranscriptState
  /** Re-poll fast after a parent `send_message` even if its last known status wasn't `running`. */
  woken: boolean
  /** Counter for unique parent-message status line ids. */
  noteSeq: number
}

interface UnlinkedCall {
  readonly toolCallId: string
  readonly threadId: string
  readonly input: SubagentLaunchInput
}

/** Read complete newline-terminated lines appended to `cursor.path` since `cursor.offset`. */
const readAppended = (fs: FileSystem.FileSystem, cursor: FileCursor): Effect.Effect<ReadonlyArray<string>> =>
  Effect.gen(function* () {
    const path = cursor.path
    if (path === null) return []
    const text = yield* fs.readFileString(path).pipe(Effect.orElseSucceed(() => null))
    if (text === null || text.length <= cursor.offset) return []
    const tail = text.slice(cursor.offset)
    const lastNl = tail.lastIndexOf("\n")
    if (lastNl < 0) return []
    cursor.offset += lastNl + 1
    return tail
      .slice(0, lastNl)
      .split("\n")
      .filter((l) => l.trim() !== "")
  })

/** Whether two prompts match, allowing a compact-transcript prompt truncated with `\n<truncated N bytes>` to match by prefix. */
const promptsMatch = (a: string | null, b: string | null): boolean => {
  if (a === null || b === null) return false
  if (a === b) return true
  const ap = truncatedPrefix(a)
  if (ap !== null && ap !== "" && b.startsWith(ap)) return true
  const bp = truncatedPrefix(b)
  if (bp !== null && bp !== "" && a.startsWith(bp)) return true
  return false
}

/** Whether two launch inputs share at least one comparable field (prompt or role). */
const canCompare = (a: SubagentLaunchInput, b: SubagentLaunchInput): boolean => (a.prompt !== null && b.prompt !== null) || (a.role !== null && b.role !== null)

/** Whether two comparable launch inputs match by role and prompt (allowing compact-transcript prefix matches). */
const matchesInput = (a: SubagentLaunchInput, b: SubagentLaunchInput): boolean => {
  const sameRole = a.role !== null && b.role !== null && a.role === b.role
  if (a.prompt !== null && b.prompt !== null) {
    if (!promptsMatch(a.prompt, b.prompt)) return false
    return a.role === null || b.role === null || sameRole
  }
  return sameRole
}

export const makeSubagentWatcher = (options: SubagentWatcherOptions): Effect.Effect<SubagentWatcher> =>
  Effect.sync(() => {
    const { fs, seed, sessionId, homes } = options
    const parentCandidates = transcriptPaths(sessionId, homes)
    const parentCursor: FileCursor = { path: null, full: false, offset: 0 }
    let parentState: ParentTranscriptState = initialParentTranscriptState

    /** Spawns discovered in the parent transcript not yet claimed by an ACP `invoke_subagent` `tool_call_update`. */
    const unclaimedSpawns: Array<ParentSpawn> = []
    /** Incoming subagent messages from the parent transcript waiting to be applied in `poll`. */
    const pendingMessages: Array<{ readonly sender: string; readonly content: string }> = []
    /** Completed ACP `invoke_subagent` calls emitted with a fallback id, waiting for their parent transcript step. */
    const unlinkedCalls: Array<UnlinkedCall> = []
    /** Active or historical subagents tracked by their Antigravity `conversationId`. */
    const tracked = new Map<string, Tracked>()

    /** Locate the parent transcript file on disk once it exists, preferring `transcript_full.jsonl`. */
    const findParent = Effect.gen(function* () {
      if (parentCursor.path !== null) return parentCursor.path
      for (const p of parentCandidates) {
        if (yield* fs.exists(p).pipe(Effect.orElseSucceed(() => false))) {
          parentCursor.path = p
          parentCursor.full = isFullTranscript(p)
          return p
        }
      }
      return null
    })

    /** Candidate transcript paths for a subagent, checking every `transcript_full.jsonl` before `transcript.jsonl`. */
    const subagentCandidates = (conversationId: string, hintPath: string | null): ReadonlyArray<string> => {
      const fulls: Array<string> = []
      const compacts: Array<string> = []
      const add = (p: string | null) => {
        if (p === null) return
        if (isFullTranscript(p)) {
          if (!fulls.includes(p)) fulls.push(p)
        } else {
          const full = fullTranscriptPath(p)
          if (full !== null && !fulls.includes(full)) fulls.push(full)
          if (!compacts.includes(p)) compacts.push(p)
        }
      }
      add(hintPath)
      if (parentCursor.path !== null) for (const p of siblingTranscriptPaths(parentCursor.path, conversationId)) add(p)
      for (const p of transcriptPaths(conversationId, homes)) add(p)
      return [...fulls, ...compacts]
    }

    /** Locate a subagent's transcript on disk once it exists, preferring `transcript_full.jsonl`. */
    const ensureCursor = (entry: Tracked): Effect.Effect<string | null> =>
      Effect.gen(function* () {
        if (entry.cursor.path !== null && (entry.cursor.full || entry.cursor.offset > 0)) return entry.cursor.path
        for (const p of subagentCandidates(entry.conversationId, entry.hintPath)) {
          if (yield* fs.exists(p).pipe(Effect.orElseSucceed(() => false))) {
            entry.cursor.path = p
            entry.cursor.full = isFullTranscript(p)
            return p
          }
        }
        return entry.cursor.path
      })

    const addTracked = (args: {
      readonly conversationId: string
      readonly threadId: string
      readonly parentThreadId: string
      readonly parentConversationId: string
      readonly logPath: string | null
      readonly model: string | null
    }): Tracked => {
      const existing = tracked.get(args.conversationId)
      if (existing !== undefined) return existing
      const entry: Tracked = {
        conversationId: args.conversationId,
        hintPath: args.logPath,
        cursor: { path: null, full: false, offset: 0 },
        state: initialSubagentTranscriptState({
          conversationId: args.conversationId,
          threadId: args.threadId,
          parentThreadId: args.parentThreadId,
          parentConversationId: args.parentConversationId,
          itemPrefix: `${seed}:sub:${args.conversationId}`,
          model: args.model,
        }),
        woken: false,
        noteSeq: 0,
      }
      tracked.set(args.conversationId, entry)
      return entry
    }

    /** Advance one tracked subagent silently (used when seeding a resumed session's prior history). */
    const seedTracked = (entry: Tracked): Effect.Effect<void> =>
      Effect.gen(function* () {
        yield* ensureCursor(entry)
        const rawLines = yield* readAppended(fs, entry.cursor)
        for (const raw of rawLines) {
          const step = parseTranscriptLine(raw)
          if (step === null) continue
          const res = stepSubagentTranscript(entry.state, step, entry.cursor.full)
          entry.state = res.state
          for (const nested of res.spawned) {
            const child = addTracked({
              conversationId: nested.created.conversationId,
              threadId: nested.created.conversationId,
              parentThreadId: entry.state.threadId,
              parentConversationId: entry.conversationId,
              logPath: nested.created.logPath,
              model: nested.input.model,
            })
            yield* seedTracked(child)
          }
        }
      })

    /** Read new parent transcript lines; returns newly discovered spawns and incoming subagent messages. */
    const pollParent = Effect.gen(function* () {
      const found = yield* findParent
      if (found === null)
        return { spawns: [] as ReadonlyArray<ParentSpawn>, messages: [] as ReadonlyArray<{ readonly sender: string; readonly content: string }> }
      const rawLines = yield* readAppended(fs, parentCursor)
      const spawns: Array<ParentSpawn> = []
      const messages: Array<{ readonly sender: string; readonly content: string }> = []
      for (const raw of rawLines) {
        const step = parseTranscriptLine(raw)
        if (step === null) continue
        const res = stepParentTranscript(parentState, step, parentCursor.full)
        parentState = res.state
        spawns.push(...res.spawns)
        messages.push(...res.messages)
      }
      return { spawns, messages }
    })

    const takeMatchingUnclaimed = (input: SubagentLaunchInput, allowFallback: boolean): ParentSpawn | null => {
      const idx = unclaimedSpawns.findIndex((s) => (allowFallback ? !canCompare(input, s.input) : canCompare(input, s.input) && matchesInput(input, s.input)))
      if (idx < 0) return null
      return unclaimedSpawns.splice(idx, 1)[0] ?? null
    }

    const reconcilePass = (allowFallback: boolean, out: Array<LinkedSubagent>): void => {
      let i = 0
      while (i < unlinkedCalls.length) {
        const call = unlinkedCalls[i]
        if (call === undefined) break
        const spawn = takeMatchingUnclaimed(call.input, allowFallback)
        if (spawn === null) {
          i++
          continue
        }
        unlinkedCalls.splice(i, 1)
        addTracked({
          conversationId: spawn.created.conversationId,
          threadId: call.threadId,
          parentThreadId: sessionId,
          parentConversationId: sessionId,
          logPath: spawn.created.logPath,
          model: call.input.model ?? spawn.input.model,
        })
        out.push({ toolCallId: call.toolCallId, conversationId: spawn.created.conversationId })
      }
    }

    const reconcile = (): ReadonlyArray<LinkedSubagent> => {
      const linked: Array<LinkedSubagent> = []
      reconcilePass(false, linked)
      reconcilePass(true, linked)
      return linked
    }

    /** Stop `roots` and all their tracked descendants, emitting `thread/closed` for each entry that was running. */
    const stopSubtree = (roots: ReadonlyArray<Tracked>, out: Array<SubagentLine>): void => {
      const queue = [...roots]
      const visited = new Set<string>()
      while (queue.length > 0) {
        const entry = queue.shift()
        if (entry === undefined || visited.has(entry.conversationId)) continue
        visited.add(entry.conversationId)
        entry.woken = false
        if (entry.state.status === "running") {
          entry.state = { ...entry.state, status: "stopped" }
          out.push(subagentClosedLine(entry.state.threadId))
        }
        for (const child of tracked.values()) {
          if (child.state.parentConversationId === entry.conversationId) queue.push(child)
        }
      }
    }

    /** Poll one tracked subagent (and any newly spawned nested children) for new Codex lines. */
    const pollOne = (entry: Tracked, out: Array<SubagentLine>): Effect.Effect<void> =>
      Effect.gen(function* () {
        yield* ensureCursor(entry)
        const rawLines = yield* readAppended(fs, entry.cursor)
        if (rawLines.length > 0) entry.woken = false
        const spawnedNow: Array<Tracked> = []
        for (const raw of rawLines) {
          const step = parseTranscriptLine(raw)
          if (step === null) continue
          const res = stepSubagentTranscript(entry.state, step, entry.cursor.full)
          entry.state = res.state
          out.push(...res.lines)
          for (const nested of res.spawned) {
            const subId = nested.created.conversationId
            if (!tracked.has(subId)) {
              out.push(
                ...subagentStartedLines({
                  parentThreadId: entry.state.threadId,
                  threadId: subId,
                  input: nested.input,
                  itemId: `${seed}:sub:${subId}`,
                }),
              )
              spawnedNow.push(
                addTracked({
                  conversationId: subId,
                  threadId: subId,
                  parentThreadId: entry.state.threadId,
                  parentConversationId: entry.conversationId,
                  logPath: nested.created.logPath,
                  model: nested.input.model,
                }),
              )
            }
          }
          if (res.killed === "all") {
            stopSubtree(
              [...tracked.values()].filter((other) => other.state.parentConversationId === entry.conversationId),
              out,
            )
          } else if (res.killed.length > 0) {
            stopSubtree(
              res.killed.flatMap((id) => {
                const target = tracked.get(id)
                return target === undefined ? [] : [target]
              }),
              out,
            )
          }
        }
        for (const child of spawnedNow) yield* pollOne(child, out)
      })

    const seedExisting = Effect.gen(function* () {
      const { spawns } = yield* pollParent
      for (const spawn of spawns) {
        const entry = addTracked({
          conversationId: spawn.created.conversationId,
          threadId: spawn.created.conversationId,
          parentThreadId: sessionId,
          parentConversationId: sessionId,
          logPath: spawn.created.logPath,
          model: spawn.input.model,
        })
        yield* seedTracked(entry)
      }
    })

    const registerSpawn = (toolCallId: string, fallbackThreadId: string, input: SubagentLaunchInput): Effect.Effect<SpawnRegistration> =>
      Effect.gen(function* () {
        const { spawns, messages } = yield* pollParent
        for (const s of spawns) unclaimedSpawns.push(s)
        for (const m of messages) pendingMessages.push(m)
        const others: Array<LinkedSubagent> = []
        // First pass: exact role/prompt matches for previously unlinked calls, then this call.
        reconcilePass(false, others)
        let matched = takeMatchingUnclaimed(input, false)
        // Second pass: fall back only where role and prompt can't be compared on either side.
        reconcilePass(true, others)
        if (matched === null) matched = takeMatchingUnclaimed(input, true)
        if (matched !== null) {
          const convId = matched.created.conversationId
          addTracked({
            conversationId: convId,
            threadId: convId,
            parentThreadId: sessionId,
            parentConversationId: sessionId,
            logPath: matched.created.logPath,
            model: input.model ?? matched.input.model,
          })
          return { threadId: convId, conversationId: convId, linked: true, others }
        }
        unlinkedCalls.push({ toolCallId, threadId: fallbackThreadId, input })
        return { threadId: fallbackThreadId, conversationId: null, linked: false, others }
      })

    const poll: Effect.Effect<PollResult> = Effect.gen(function* () {
      const lines: Array<SubagentLine> = []
      const { spawns, messages } = yield* pollParent
      for (const s of spawns) unclaimedSpawns.push(s)
      for (const m of messages) pendingMessages.push(m)
      const linked = reconcile()
      for (const msg of pendingMessages.splice(0)) {
        const entry = tracked.get(msg.sender)
        if (entry === undefined || msg.content === "") continue
        if (entry.state.summary !== msg.content) {
          entry.state = { ...entry.state, summary: msg.content }
          if (entry.state.status !== "running") {
            lines.push(
              subagentStatusLine(
                entry.state.parentThreadId,
                entry.state.threadId,
                `${entry.state.itemPrefix}:msg:${++entry.noteSeq}`,
                entry.state.status,
                msg.content,
              ),
            )
          }
        }
      }
      // Check every tracked subagent (completed ones too, so late wake-ups from timers, background tasks or messages
      // are picked up); snapshot values so nested spawns appended during `pollOne` don't duplicate iteration.
      const toPoll = [...tracked.values()]
      for (const entry of toPoll) yield* pollOne(entry, lines)
      return { lines, linked }
    })

    const wake = (id: string) =>
      Effect.sync(() => {
        for (const entry of tracked.values()) {
          if (entry.conversationId === id || entry.state.threadId === id) {
            entry.woken = true
            return
          }
        }
      })

    const markKilled = (ids: ReadonlyArray<string> | "all"): Effect.Effect<ReadonlyArray<SubagentLine>> =>
      Effect.sync(() => {
        const out: Array<SubagentLine> = []
        if (ids === "all") {
          stopSubtree([...tracked.values()], out)
          return out
        }
        const roots: Array<Tracked> = []
        for (const id of ids) {
          for (const entry of tracked.values()) {
            if (entry.conversationId === id || entry.state.threadId === id) roots.push(entry)
          }
        }
        stopSubtree(roots, out)
        return out
      })

    const isFast = () => unlinkedCalls.length > 0 || [...tracked.values()].some((e) => e.state.status === "running" || e.woken)
    const active = Effect.sync(isFast)
    const pollInterval = Effect.sync((): "200 millis" | "1 second" | null => (isFast() ? "200 millis" : tracked.size > 0 ? "1 second" : null))

    const finish = (outcome: "normal" | "failed" = "normal"): Effect.Effect<PollResult> =>
      Effect.gen(function* () {
        const { lines, linked } = yield* poll
        const out: Array<SubagentLine> = [...lines]
        for (const entry of tracked.values()) {
          if (entry.state.status === "running") {
            const endStatus = outcome === "failed" ? "failed" : entry.state.summary !== null ? "completed" : "stopped"
            entry.state = { ...entry.state, status: endStatus }
            out.push(subagentStatusLine(entry.state.parentThreadId, entry.state.threadId, `${entry.state.itemPrefix}:finish`, endStatus, entry.state.summary))
          }
        }
        return { lines: out, linked }
      })

    return { seedExisting, registerSpawn, poll, wake, markKilled, active, pollInterval, finish }
  })
