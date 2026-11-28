import { useAtomValue } from "@effect/atom-react"
import { AsyncResult, Atom } from "effect/reactivity"
import { useState } from "react"
import { useShallow } from "../../boardHelpers"
import { agentOf, documentsOnly, isLearningThread, isMerged, isScratch, LABELS, query, type QueryResult, type HostTask as Task } from "@huntaway/client"
import { ProjectId, type DocumentLabel as DocumentType } from "@huntaway/contracts"
import { effortOptions, inheritedModel, modelOptions, ownModelPick } from "../../../agents"
import { harnessesOf, harnessWords, type Harness, type HarnessConfig, type HarnessWord } from "../harnesses"
import { allValues, lastValue, removeTokens, STYLE_PREFIX, stripTokens, styleVocab, type Token } from "../taskTokens"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"

import { asEffort, type Draft, type PendingFanout } from "./draft"
import type { AgentChoice } from "./useAgentChoice"
import type { EditorText } from "./useEditorText"
import type { Where } from "./useWhere"
import { DEFAULT_WORD, LABEL_WORDS, typeWord, type NewTaskType } from "./words"
import { useBoard } from "../../../state/board"

export type Tokens = ReturnType<typeof useTokens>

/** No branches asked for (no `from:` typed). */
const noBranches: Atom.Atom<QueryResult<"projects.branches">> = Atom.make(AsyncResult.initial())
const noBranchList: ReadonlyArray<{ name: string; remote: boolean }> = []

/**
 * What the description's tokens say: its type and labels, the tasks it waits for, what its worktree starts from, the
 * task it merges into, the harnesses it runs with (see useHarnesses) and its effort, and the text its agent is given without them.
 */
export function useTokens(where: Where, agent: AgentChoice, ed: EditorText, saved: Draft | null) {
  const { resolve, atVocab, offered, typeOf, inProject, asGroup } = where
  const { efforts, effort, profile } = agent
  const { description, caret, edit, found } = ed
  // Tasks to merge before its agent starts (API 24), as `#` and their key.
  const preTokens = resolve({ "/": offered.map(typeWord) })
  const typeTab = typeOf(lastValue(preTokens, "/"))
  const taskType: NewTaskType = typeTab ? typeTab.id : (offered[0] ?? null)
  const deps = !!inProject && taskType !== "scratch"
  const depProject = deps ? inProject : undefined
  const depTasks = useBoard(
    useShallow((s) =>
      depProject
        ? Object.values(s.tasks)
            // Not a thread under a task (a stack's own, HE-105), nor a learning subject's (HE-127).
            .filter((t) => t.kind === "task" && !t.parent_id && !isLearningThread(t) && t.project_id === depProject.id && !isMerged(t))
            .toSorted((a, b) => b.number - a.number)
        : [],
    ),
  )
  const depKey = (t: Task) => `${depProject?.key}-${t.number}`
  // What its worktree starts from (API 96), as `from:` and another task's key (to land after that task, from its branch), a
  // branch, a pull request (`#12` or its URL) or a commit, which the host makes out. A key of the project's that isn't one
  // of its tasks to start from isn't known.
  const fromOk = deps
  const fromTasks = fromOk ? depTasks.filter((t) => (t.use_worktree || !!t.branch) && !isScratch(t) && !documentsOnly(t)) : []
  const fromKeys = fromTasks.map(depKey)
  const keyLike = (w: string) => new RegExp(`^${inProject?.key}-\\d+$`, "i").test(w)
  const fromWords = fromOk ? [...fromKeys, ...found.filter((t) => t.prefix === "from:" && !keyLike(t.word)).map((t) => t.word)] : []
  // The project's branches, for the list, once a `from:` is typed (`projects.branches`).
  const fromTyped = fromOk && (found.some((t) => t.prefix === "from:") || ed.completing?.prefix === "from:")
  const branchHost = fromTyped ? inProject?.host_id : undefined
  const branchProject = fromTyped ? inProject?.id : undefined
  const branches = useAtomValue(
    branchHost === undefined || branchProject === undefined ? noBranches : query("projects.branches", branchHost, { id: ProjectId.make(branchProject) }),
  )
  const projectBranches = AsyncResult.getOrElse(branches, () => noBranchList)
  // The task whose branch its work merges into (API 128), as `into:` and its key: an open code task in the project with
  // a branch of its own (or a worktree to make one).
  const intoOk = deps
  const intoTasks = intoOk ? depTasks.filter((t) => t.status !== "done" && (t.use_worktree || !!t.branch) && !isScratch(t) && !documentsOnly(t)) : []
  const intoKeys = intoTasks.map(depKey)

  const harnesses = useHarnesses(where, agent, ed, saved)
  const { modelVocab, effortList, runs, harnessConfigs } = harnesses
  // HE-124: the output style its Claude agents are given (`/output-style Explanatory`), as the composer's
  // `/output-style` sets it later: Claude Code's built-in ones, the project's or profile's, and any other in quotes or
  // a plugin's (`styleVocab`). Only for a task (or tasks, with several `!`) that runs Claude.
  const claudeRun = (h: Harness) => harnessConfigs.find((c) => c.id === h.config)?.agent === "claude"
  const styleOk = runs.some(claudeRun)
  // What it has without one: its project's, else its profile's (as the server's `styleOf` has it), else Claude Code's settings'.
  const inheritedStyle = inProject?.output_style?.trim()
    ? { style: inProject.output_style.trim(), from: "project" }
    : profile?.default_output_style?.trim()
      ? { style: profile.default_output_style.trim(), from: "profile" }
      : null
  const styleWords = styleOk ? styleVocab(found, [...BUILT_IN_OUTPUT_STYLES.map((s) => s.name), ...(inheritedStyle ? [inheritedStyle.style] : [])]) : []
  // Labels, each a document its agent makes besides its other work, published with docs (HE-122).
  const labelling = true
  const labelWords = LABEL_WORDS
  const tokens = resolve({
    "in:": atVocab,
    "/": [...offered.map(typeWord), ...labelWords],
    "!": modelVocab,
    ...(efforts ? { "^": [DEFAULT_WORD, ...effortList] } : {}),
    ...(deps ? { "#": depTasks.map(depKey) } : {}),
    ...(fromOk ? { "from:": fromWords } : {}),
    ...(intoOk ? { "into:": intoKeys } : {}),
    ...(styleOk ? { [STYLE_PREFIX]: styleWords } : {}),
  })
  const outputStyle = lastValue(tokens, STYLE_PREFIX)
  /** The output style harness `h`'s task is made with: the one asked for, for a Claude one. */
  const styleFor = (h: Harness) => (outputStyle !== undefined && claudeRun(h) ? outputStyle : undefined)
  const effortAsked = lastValue(tokens, "^")
  const pickedEffort = effortAsked === undefined ? effort : asEffort(effortAsked)
  const dependsOn = allValues(tokens, "#").flatMap((k) => depTasks.filter((t) => depKey(t) === k).map((t) => t.id))
  const startFrom = lastValue(tokens, "from:")
  const fromTask = startFrom === undefined ? undefined : fromTasks.find((t) => depKey(t) === startFrom)
  const intoKey = lastValue(tokens, "into:")
  const intoTask = intoKey === undefined ? undefined : intoTasks.find((t) => depKey(t) === intoKey)
  // What its agent is given: the description without its tokens.
  const text = stripTokens(description, tokens)

  const labels = LABELS.filter((l) => allValues(tokens, "/").includes(l))
  // What a host before labels made a label as (one at most): none now.
  const docType: DocumentType | null = null
  const codeTask = taskType === null && !docType
  // What it merges into, for a code task (which then gets a worktree).
  const mergesInto = codeTask ? intoTask : undefined
  const noun = taskType === "scratch" ? "scratch task" : asGroup && !docType ? "group task" : (docType ?? taskType ?? "task")
  // What starting from it means, under the editor.
  const pr = startFrom?.match(/^#(\d+)$|\/pull\/(\d+)/)
  const fromNote =
    startFrom === undefined || !codeTask
      ? null
      : fromTask
        ? `Lands after ${startFrom}: its worktree starts from ${startFrom}'s branch${fromTask.branch ? ` ${fromTask.branch}` : " (set up first if it has none yet)"}, which its pull request targets and its changes are compared with. Once ${startFrom} is merged, it merges where that went. Once both have pull requests on GitHub, the board stacks this one on ${startFrom}'s there (GitHub's stacked pull requests) if it can.`
        : pr
          ? `Its worktree starts from pull request #${pr[1] ?? pr[2]}'s branch, which its pull request targets and its changes are compared with.`
          : /^(commit:)?[0-9a-f]{7,40}$/i.test(startFrom)
            ? `Its worktree starts from commit ${startFrom.replace(/^commit:/, "")}, and it merges into the base branch.`
            : `Its worktree starts from ${startFrom.replace(/^branch:/, "")}, which its pull request targets and its changes are compared with.`
  const intoNote = mergesInto
    ? `Merges into ${intoKey}: its worktree starts from ${intoKey}'s branch unless from: says otherwise, its pull request targets it, and Ready for merge merges it there.`
    : null

  // Takes tokens out of the text (the "Reads as" row's ×).
  const untoken = (which: (t: Token) => boolean) => {
    const gone = tokens.filter((t) => t.value !== undefined && which(t))
    const next = removeTokens(description, gone)
    edit(next, Math.min(next.length, Math.max(0, caret - gone.filter((t) => t.end <= caret).reduce((n, t) => n + t.end - t.start, 0))))
  }

  return {
    ...harnesses,
    taskType,
    deps,
    depProject,
    depTasks,
    depKey,
    fromOk,
    fromTasks,
    fromKeys,
    projectBranches,
    startFrom,
    fromTask,
    fromNote,
    intoOk,
    intoTasks,
    intoKeys,
    intoKey,
    mergesInto,
    intoNote,
    labelling,
    labelWords,
    styleOk,
    outputStyle,
    inheritedStyle,
    styleFor,
    tokens,
    pickedEffort,
    dependsOn,
    text,
    labels,
    docType,
    codeTask,
    noun,
    untoken,
  }
}

/** What `!` names, and the harnesses (config and model) it makes a task with each of, or that's left of them (IA-227). */
function useHarnesses({ resolve, inProject }: Where, agent: AgentChoice, { description, found }: EditorText, saved: Draft | null) {
  const { configs, configModels, modelList, config, ownModels, model, profile, hostSettings, efforts, pickConfig } = agent
  // What `!` names: a model of any of the configs, or one's default model (see harnesses.ts). With no configs to pick
  // from, Claude's own config.
  const harnessConfigs: HarnessConfig[] = configs.length
    ? configs.map((c) => ({ id: c.id, name: c.name, agent: agentOf(c), models: modelOptions(c, configModels[c.id] ?? null) }))
    : [{ id: "", name: "", agent: "claude", models: modelList }]
  // Claude takes a full model id too (what "Specific model…" was for), in the picked config or the first Claude one.
  const claudeConfig = harnessConfigs.find((c) => c.id === config && c.agent === "claude") ?? harnessConfigs.find((c) => c.agent === "claude")
  const specific: HarnessWord[] = claudeConfig
    ? found
        .filter((t) => t.prefix === "!" && /^claude-[\w.-]+$/i.test(t.word))
        .map((t) => ({ word: t.word.toLowerCase(), harness: { config: claudeConfig.id, model: t.word.toLowerCase() }, label: t.word.toLowerCase() }))
    : []
  const harnessVocab = [...harnessWords(harnessConfigs, config, DEFAULT_WORD), ...specific]
  const modelVocab = harnessVocab.map((w) => w.word)
  // A task for each harness named (`!opus !gpt-5.5` makes two from one prompt); with none, one in the picked config
  // with the model last picked there.
  const named = harnessesOf(harnessVocab, allValues(resolve({ "!": modelVocab }), "!"))
  const runs: Harness[] = named.length ? named : [{ config, model: ownModels ? ownModelPick(model, configModels[config] ?? null) : model }]
  // Several harnesses make a task each. After only some of them could be made, those left (even one) are made as part
  // of the same set when it's tried again: linked to the others by its id (null on hosts before API 61), in a worktree.
  // Kept with the draft, so closing the dialog (or reloading) before trying again doesn't lose it.
  const [pending, setPending] = useState<PendingFanout | null>(() => saved?.fanout ?? null)
  // Taking all the text out starts over.
  if (!description.trim() && pending !== null) setPending(null)
  const many = runs.length > 1
  const fanout = many || pending !== null
  const runConfig = (h: Harness) => configs.find((c) => c.id === h.config)
  // The efforts any of them takes; one that doesn't take the effort picked gets its default.
  // The model one on its default model runs with: the project's, profile's or host's (as runner::launch picks it), else its agent's.
  const runInherits = (h: Harness) =>
    inheritedModel(runConfig(h), configModels[h.config] ?? null, inProject?.model, profile?.default_model, hostSettings?.default_model)
  const runEfforts = (h: Harness) => effortOptions(runConfig(h), configModels[h.config] ?? null, h.model || runInherits(h) || "")
  // Those of the tasks already made too, so a `^` that only they take is still read as one when the rest are made.
  const effortList = efforts ? [...new Set([...runs.flatMap(runEfforts), ...(pending?.efforts ?? [])])] : []
  const harnessOf = (word: string | undefined) => harnessVocab.find((w) => w.word === word)?.harness
  // A harness as the "Reads as" row has it: its model (or the one it inherits), and its config where there are several.
  const runLabel = (h: Harness) => {
    const c = harnessConfigs.find((x) => x.id === h.config)
    const inherits = h.model ? undefined : runInherits(h)
    const m = h.model ? (c?.models.find((x) => x.id === h.model)?.label ?? h.model) : inherits ? `default model (${inherits})` : "default model"
    return pickConfig && c ? `${m} · ${c.name}` : m
  }
  return { harnessConfigs, specific, harnessVocab, modelVocab, named, runs, pending, setPending, many, fanout, runEfforts, effortList, harnessOf, runLabel }
}
