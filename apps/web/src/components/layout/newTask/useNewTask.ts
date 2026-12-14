import { useAtomValue } from "@effect/atom-react"
import { Cause, Effect, Exit, Schema } from "effect"
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react"
import {
  agentOf,
  canRunAgents,
  documentsOnly,
  isLearningThread,
  isMerged,
  isScratch,
  keyPrefix,
  LABELS,
  listsModels,
  mutate,
  query,
  withAttachments,
  worktreesOn,
  type AttachmentRef,
  type CallError,
  type ComposerDraft,
  type DocumentType,
  type HostAgentConfig as ClaudeConfig,
  type HostProfile as Profile,
  type HostProject as Project,
  type HostTask as Task,
  type QueryResult,
} from "@huntaway/client"
import { AgentConfigId, Effort, HostId, ProfileId, ProjectId, type ExternalLink, type Status } from "@huntaway/contracts"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"
import { effortOptions, inheritedModel, modelOptions, ownModelPick, useConfigsModels } from "../../../agents"
import { useBoard } from "../../../state/board"
import { errorText, exitError, useAction } from "../../../state/mutation"
import { useAvailableConfigs, useHost, useShallow } from "../../boardHelpers"
import { useAttachmentDraft } from "../../task/Attachments"
import { LABEL_INFO, SCRATCH_TYPE } from "../../task/documentInfo"
import { usesAsana } from "../../task/ExternalLinks"
import { parseJson, toJson } from "../../ui/json"
import { CODEX_MODEL_ALIASES, harnessesOf, harnessWords, newFanoutId, sameHarness, type Harness, type HarnessConfig, type HarnessWord } from "../harnesses"
import {
  allValues,
  codeRanges,
  completionAt,
  findTokens,
  holdsStyle,
  insertCompletion,
  lastValue,
  placeWords,
  removeTokens,
  resolveTokens,
  STYLE_PREFIX,
  STYLE_WORD,
  stripTokens,
  styleVocab,
  type Token,
  type TokenPrefix,
  type Vocab,
} from "../taskTokens"
import type { PlaceChoice } from "./ProjectPicker"

export const PROJECT_KEY = "ia.newTask.project"
export const ALSO_IN_MAX = 7
const ADD_ANOTHER_KEY = "ia.newTask.addAnother"
const startKey = (id: string) => `ia.startAgent.${id}`
const modelKey = (id: string) => `ia.newTask.model.${id}`
const effortKey = (id: string) => `ia.newTask.effort.${id}`
const configKey = (id: string) => `ia.newTask.claudeConfig.${id}`
const draftKey = (id: string) => `ia.newTask.draft.${id}`
const groupTarget = (hostId: string, group: string) => `group:${hostId}:${group}`
const scratchTarget = (p: Profile) => `scratch:${p.host_id}:${p.id}`

const isEffort = Schema.is(Effort)
const asEffort = (v: string | null | undefined): Effort | "" => (v && isEffort(v) ? v : "")

export type NewTaskType = "scratch" | null
export const GROUP_WORD = "group"
export const NONE_WORD = "none"
export const DEFAULT_WORD = "default"
export const typeWord = (t: NewTaskType) => t ?? "task"
export const isLabelWord = (w: string | undefined): w is DocumentType => (LABELS as ReadonlyArray<string>).includes(w ?? "")
export function labelList(labels: DocumentType[]) {
  const words = labels.map((l) => ({ plan: "a plan", artifact: "an artifact", diagram: "a diagram" })[l])
  return words.length > 1 ? `${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}` : (words[0] ?? "")
}

export type Suggestion = { value: string; label: string; hint?: string | undefined }
export const TOKEN_HELP: { prefix: TokenPrefix; what: string; asks: string }[] = [
  { prefix: "/", what: "type or label", asks: "a type or label" },
  { prefix: "in:", what: "where", asks: "where it goes" },
  { prefix: "!", what: "model", asks: "a model (or several, for a task each)" },
  { prefix: "^", what: "effort", asks: "effort" },
  { prefix: "#", what: "waits for", asks: "a task to wait for" },
  { prefix: "from:", what: "starts from", asks: "what its worktree starts from" },
  { prefix: "into:", what: "merges into", asks: "a task it merges into" },
  { prefix: STYLE_PREFIX, what: "output style", asks: "how its agent writes its replies" },
]

interface PendingFanout {
  id: string | null
  made: string[]
  efforts: string[]
}
interface Draft {
  description: string
  files: AttachmentRef[]
  links?: ExternalLink[] | undefined
  fanout?: PendingFanout | null | undefined
  v?: 2 | undefined
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v)
const strings = (v: unknown): v is string[] => Array.isArray(v) && v.every((x) => typeof x === "string")
const isPendingFanout = (x: unknown): x is PendingFanout =>
  isRecord(x) && (x["id"] === null || typeof x["id"] === "string") && strings(x["made"]) && strings(x["efforts"])
const isLink = (x: unknown): x is ExternalLink =>
  isRecord(x) && x["provider"] === "asana" && typeof x["id"] === "string" && typeof x["url"] === "string" && typeof x["title"] === "string"
const isAttachmentRef = (x: unknown): x is AttachmentRef =>
  isRecord(x) && typeof x["id"] === "string" && typeof x["name"] === "string" && typeof x["path"] === "string"

function upgradeDescription(text: string): string {
  const code = codeRanges(text)
  return text.replace(/(?<=^|\s)@(?=[\w.-]*\w(?![\w/@#^[-]))/g, (m, at: number) => (code.some(([s, e]) => at >= s && at < e) ? m : "in:"))
}

function loadDraft(key: string): Draft | null {
  try {
    const d = parseJson(localStorage.getItem(key) ?? "null")
    if (!isRecord(d) || typeof d["description"] !== "string") return null
    return {
      description: d["v"] === 2 ? d["description"] : upgradeDescription(d["description"]),
      files: Array.isArray(d["files"]) ? d["files"].filter(isAttachmentRef) : [],
      links: Array.isArray(d["links"]) ? d["links"].filter(isLink) : [],
      fanout: isPendingFanout(d["fanout"]) ? d["fanout"] : null,
    }
  } catch {
    return null
  }
}

const noBranches: Atom.Atom<QueryResult<"projects.branches">> = Atom.make(AsyncResult.initial())
const noBranchList: ReadonlyArray<{ name: string; remote: boolean }> = []
const onHost =
  (host: string) =>
  <T extends object>(made: T) => ({ ...made, host_id: HostId.make(host) })

class NoProject extends Schema.TaggedError<NoProject, { readonly brand: unique symbol }>()("NoProject", { message: Schema.String }) {}

export interface NewTaskProps {
  project?: Project | undefined
  projects?: ReadonlyArray<Project> | undefined
  group?: string | undefined
  scratch?: Profile | null | undefined
  onClose: () => void
  status?: Status | undefined
  onCreated?: ((tasks: Task[]) => void) | undefined
  pen?: string | undefined
  autoOpenProject?: boolean | undefined
  preferInitial?: boolean | undefined
}

export type NewTaskState = ReturnType<typeof useNewTask>

export function useNewTask(props: NewTaskProps) {
  const {
    project: initial,
    projects,
    group: groupName,
    scratch,
    onClose,
    status = "todo",
    onCreated,
    pen,
    autoOpenProject = false,
    preferInitial = false,
  } = props
  const hosts = useBoard((s) => s.hosts)
  const profiles = useBoard((s) => s.profiles)
  const group = initial ? groupName : undefined
  const hostCount = hosts.length

  const placeChoices = useMemo<PlaceChoice[]>(() => {
    const list: PlaceChoice[] = (projects ?? []).map((p) => ({
      kind: "project",
      project: p,
      value: `p:${p.host_id}:${p.id}`,
      key: p.key,
      label: p.name,
      host: hostCount > 1 ? hosts.find((h) => h.id === p.host_id)?.name : undefined,
      group: p.group_name ?? undefined,
    }))
    if (group) list.push({ kind: "group", group, value: `group:${group}`, label: `Group task (${group})`, hint: "Plans across the group" })
    if (scratch)
      list.push({
        kind: "scratch",
        profile: scratch,
        value: `scratch:${scratch.host_id}:${scratch.id}`,
        label: `No project (${scratch.name})`,
        hint: "Scratch task",
      })
    return list
  }, [projects, group, hosts, hostCount, scratch])
  const hasProjectChoice = placeChoices.length > 1
  const autoOpen = autoOpenProject && hasProjectChoice

  // Origin & saved draft
  const [base, setBase] = useState(() => ({
    projectId: initial?.id,
    noProject: !!scratch && (!initial || (!preferInitial && localStorage.getItem(PROJECT_KEY) === scratchTarget(scratch))),
    asGroup: !!group && !!initial && !preferInitial && localStorage.getItem(PROJECT_KEY) === groupTarget(initial.host_id, group),
  }))
  const baseProject = (initial?.id === base.projectId ? initial : projects?.find((p) => p.id === base.projectId)) ?? initial
  const basePref =
    base.noProject && scratch
      ? scratchTarget(scratch)
      : base.asGroup && group && baseProject
        ? groupTarget(baseProject.host_id, group)
        : (baseProject?.id ?? "")
  const [draftPref, setDraftPref] = useState(basePref)
  const draft = draftKey(draftPref)
  const [saved, setSaved] = useState<Draft | null>(() => loadDraft(draft))

  // Editor text & caret
  const [description, setDescription] = useState(saved?.description ?? "")
  const input = useRef<HTMLTextAreaElement>(null)
  const [caret, setCaret] = useState(description.length)
  const [focused, setFocused] = useState(!autoOpen)
  const [closedAt, setClosedAt] = useState<number | null>(null)
  const typing = focused ? completionAt(description, caret) : null
  const completing = typing && typing.start !== closedAt ? typing : null
  const found = useMemo(() => findTokens(description), [description])
  const caretTo = useRef<number | null>(!autoOpen ? description.length : null)
  const edit = useCallback((next: string, at: number) => {
    setDescription(next)
    setCaret(at)
    setClosedAt(null)
    caretTo.current = at
  }, [])
  const focusEditor = useCallback((at?: number) => {
    const el = input.current
    if (!el) return
    const pos = at ?? el.value.length
    el.focus()
    el.setSelectionRange(pos, pos)
    setCaret(pos)
  }, [])
  useLayoutEffect(() => {
    if (caretTo.current === null || !input.current) return
    input.current.focus()
    input.current.setSelectionRange(caretTo.current, caretTo.current)
    caretTo.current = null
  })

  // Where it goes
  const placeNames = placeWords(
    (projects ?? []).map((p) => ({
      key: p.key,
      host: hosts.find((h) => h.id === p.host_id)?.name ?? p.host_id,
      profile: profiles.find((x) => x.host_id === p.host_id && x.id === p.profile_id)?.name ?? p.profile_id,
    })),
    [GROUP_WORD, NONE_WORD],
  )
  const atVocab = [...placeNames, ...(group ? [GROUP_WORD] : []), ...(scratch ? [NONE_WORD] : [])]
  const typed = completing?.prefix === "in:" ? found.find((t) => t.start === completing.start) : undefined
  const heldBack = typed && atVocab.some((v) => v.length > typed.word.length && v.toLowerCase().startsWith(typed.word.toLowerCase())) ? typed : undefined
  const resolve = (vocab: Vocab) => resolveTokens(heldBack ? found.filter((t) => t !== heldBack) : found, vocab)
  const [settled, setSettled] = useState<{ at: string | undefined } | null>(null)
  const at = !heldBack ? lastValue(resolve({ "in:": atVocab }), "in:") : settled ? settled.at : lastValue(resolveTokens(found, { "in:": atVocab }), "in:")
  if (!settled || settled.at !== at) setSettled({ at })
  const project = (at === undefined ? undefined : projects?.[placeNames.indexOf(at)]) ?? baseProject
  const typeTabs: { id: NewTaskType; label: string; hint: string }[] = [
    ...(project ? [{ id: null, label: "Task", hint: "Its agent works on the code" }] : []),
    ...(scratch || project ? [{ id: SCRATCH_TYPE.id, label: SCRATCH_TYPE.label, hint: SCRATCH_TYPE.hint }] : []),
  ]
  const typeOf = (word: string | undefined) => typeTabs.find((t) => typeWord(t.id) === word)
  const typeAsked = typeOf(lastValue(resolve({ "/": typeTabs.map((t) => typeWord(t.id)) }), "/"))?.id
  let noProject = at === NONE_WORD
  let asGroup = at === GROUP_WORD
  if (!at) {
    noProject = base.noProject
    asGroup = base.asGroup && !!group
    if (typeAsked === "scratch" && scratch && !noProject) [noProject, asGroup] = [true, false]
    else if (typeAsked !== undefined && noProject && typeAsked !== "scratch" && project) noProject = false
    else if (asGroup && typeAsked === "scratch") asGroup = false
  }
  noProject = !!scratch && (noProject || !project)
  asGroup = asGroup && !noProject && !!group
  const target =
    noProject && scratch ? { host_id: scratch.host_id, profile_id: scratch.id } : { host_id: project?.host_id ?? "", profile_id: project?.profile_id ?? "" }
  const host = useHost(target.host_id)
  const prefId = noProject && scratch ? scratchTarget(scratch) : asGroup && group ? groupTarget(target.host_id, group) : (project?.id ?? "")
  const inProject = noProject || asGroup ? undefined : project
  const offered: NewTaskType[] = noProject ? ["scratch"] : asGroup ? [null] : [null, ...(project ? ["scratch" as const] : [])]

  // Agent & model choice
  const profile = useBoard((s) => s.profiles.find((p) => p.host_id === target.host_id && p.id === target.profile_id))
  const hostSettings = useBoard((s) => s.hostSettings[target.host_id])
  const [model, setModel] = useState(() => localStorage.getItem(modelKey(prefId)) ?? "")
  const [effort, setEffort] = useState(() => asEffort(localStorage.getItem(effortKey(prefId))))
  const configs = useAvailableConfigs(target.host_id, target.profile_id, inProject)
  const [configPref, setConfigPref] = useState(() => localStorage.getItem(configKey(prefId)) ?? "")
  const config = configs.some((c) => c.id === configPref) ? configPref : (configs[0]?.id ?? "")
  const pickConfig = configs.length > 1
  const configObj = configs.find((c) => c.id === config)
  const ownModels = listsModels(agentOf(configObj))
  const discovery = useConfigsModels(target.host_id, configs)
  const configModels = discovery.models
  const models = configObj ? (configModels[configObj.id] ?? null) : null
  const modelList = modelOptions(configObj, models)
  const inherited = inheritedModel(configObj, models, inProject?.model, profile?.default_model, hostSettings?.default_model)

  // Tokens, harnesses, dependencies, branches, styles
  const taskType: NewTaskType = typeOf(lastValue(resolve({ "/": offered.map(typeWord) }), "/"))?.id ?? offered[0] ?? null
  const deps = !!inProject && taskType !== "scratch"
  const depProject = deps ? inProject : undefined
  const depTasks = useBoard(
    useShallow((s) =>
      depProject
        ? Object.values(s.tasks)
            .filter((t) => t.kind === "task" && !t.parent_id && !isLearningThread(t) && t.project_id === depProject.id && !isMerged(t))
            .toSorted((a, b) => b.number - a.number)
        : [],
    ),
  )
  const depKey = (t: Task) => `${depProject?.key}-${t.number}`
  const fromTasks = deps ? depTasks.filter((t) => (t.use_worktree || !!t.branch) && !isScratch(t) && !documentsOnly(t)) : []
  const fromKeys = fromTasks.map(depKey)
  const keyLike = (w: string) => new RegExp(`^${inProject?.key}-\\d+$`, "i").test(w)
  const fromWords = deps ? [...fromKeys, ...found.filter((t) => t.prefix === "from:" && !keyLike(t.word)).map((t) => t.word)] : []
  const fromTyped = deps && (found.some((t) => t.prefix === "from:") || completing?.prefix === "from:")
  const branches = useAtomValue(fromTyped && inProject ? query("projects.branches", inProject.host_id, { id: ProjectId.make(inProject.id) }) : noBranches)
  const projectBranches = AsyncResult.getOrElse(branches, () => noBranchList)
  const intoTasks = deps ? depTasks.filter((t) => t.status !== "done" && (t.use_worktree || !!t.branch) && !isScratch(t) && !documentsOnly(t)) : []
  const intoKeys = intoTasks.map(depKey)

  const harnessConfigs: HarnessConfig[] = configs.length
    ? configs.map((c) => ({ id: c.id, name: c.name, agent: agentOf(c), models: modelOptions(c, configModels[c.id] ?? null) }))
    : [{ id: "", name: "", agent: "claude", models: modelList }]
  const claudeConfig = harnessConfigs.find((c) => c.id === config && c.agent === "claude") ?? harnessConfigs.find((c) => c.agent === "claude")
  const specific: HarnessWord[] = claudeConfig
    ? found
        .filter((t) => t.prefix === "!" && /^claude-[\w.-]+$/i.test(t.word))
        .map((t) => ({ word: t.word.toLowerCase(), harness: { config: claudeConfig.id, model: t.word.toLowerCase() }, label: t.word.toLowerCase() }))
    : []
  const harnessVocab = [...harnessWords(harnessConfigs, config, DEFAULT_WORD), ...specific]
  const modelVocab = harnessVocab.map((w) => w.word)
  const named = harnessesOf(harnessVocab, allValues(resolve({ "!": modelVocab }), "!"))
  const runs: Harness[] = named.length ? named : [{ config, model: ownModels ? ownModelPick(model, configModels[config] ?? null) : model }]
  const [pending, setPending] = useState<PendingFanout | null>(() => saved?.fanout ?? null)
  if (!description.trim() && pending !== null) setPending(null)
  const many = runs.length > 1
  const fanout = many || pending !== null
  const runConfig = (h: Harness) => configs.find((c) => c.id === h.config)
  const runInherits = (h: Harness) =>
    inheritedModel(runConfig(h), configModels[h.config] ?? null, inProject?.model, profile?.default_model, hostSettings?.default_model)
  const runEfforts = (h: Harness) => effortOptions(runConfig(h), configModels[h.config] ?? null, h.model || runInherits(h) || "")
  const effortList = [...new Set([...runs.flatMap(runEfforts), ...(pending?.efforts ?? [])])]
  const harnessOf = (word: string | undefined) => harnessVocab.find((w) => w.word === word)?.harness
  const runLabel = (h: Harness) => {
    const c = harnessConfigs.find((x) => x.id === h.config)
    const inh = h.model ? undefined : runInherits(h)
    const m = h.model ? (c?.models.find((x) => x.id === h.model)?.label ?? h.model) : inh ? `default model (${inh})` : "default model"
    return pickConfig && c ? `${m} · ${c.name}` : m
  }

  const claudeRun = (h: Harness) => harnessConfigs.find((c) => c.id === h.config)?.agent === "claude"
  const styleOk = runs.some(claudeRun)
  const inheritedStyle = inProject?.output_style?.trim()
    ? { style: inProject.output_style.trim(), from: "project" }
    : profile?.default_output_style?.trim()
      ? { style: profile.default_output_style.trim(), from: "profile" }
      : null
  const styleWords = styleOk ? styleVocab(found, [...BUILT_IN_OUTPUT_STYLES.map((s) => s.name), ...(inheritedStyle ? [inheritedStyle.style] : [])]) : []
  const tokens = resolve({
    "in:": atVocab,
    "/": [...offered.map(typeWord), ...LABELS],
    "!": modelVocab,
    "^": [DEFAULT_WORD, ...effortList],
    ...(deps ? { "#": depTasks.map(depKey), "from:": fromWords, "into:": intoKeys } : {}),
    ...(styleOk ? { [STYLE_PREFIX]: styleWords } : {}),
  })
  const outputStyle = lastValue(tokens, STYLE_PREFIX)
  const styleFor = (h: Harness) => (outputStyle !== undefined && claudeRun(h) ? outputStyle : undefined)
  const effortAsked = lastValue(tokens, "^")
  const pickedEffort = effortAsked === undefined ? effort : asEffort(effortAsked)
  const dependsOn = allValues(tokens, "#").flatMap((k) => depTasks.filter((t) => depKey(t) === k).map((t) => t.id))
  const startFrom = lastValue(tokens, "from:")
  const fromTask = startFrom === undefined ? undefined : fromTasks.find((t) => depKey(t) === startFrom)
  const intoKey = lastValue(tokens, "into:")
  const codeTask = taskType === null
  const mergesInto = codeTask && intoKey !== undefined ? intoTasks.find((t) => depKey(t) === intoKey) : undefined
  const text = stripTokens(description, tokens)
  const labels = LABELS.filter((l) => allValues(tokens, "/").includes(l))
  const noun = taskType === "scratch" ? "scratch task" : asGroup ? "group task" : (taskType ?? "task")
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
  const untoken = (which: (t: Token) => boolean) => {
    const gone = tokens.filter((t) => t.value !== undefined && which(t))
    const next = removeTokens(description, gone)
    edit(next, Math.min(next.length, Math.max(0, caret - gone.filter((t) => t.end <= caret).reduce((n, t) => n + t.end - t.start, 0))))
  }

  // Draft attachments, Asana links & localStorage persistence
  const [filesAtom] = useState(() => Atom.make<ComposerDraft | null>({ text: "", files: saved?.files ?? [] }))
  const attach = useAttachmentDraft(target.host_id, filesAtom)
  const linking = usesAsana(profile)
  const [links, setLinks] = useState<ExternalLink[]>(saved?.links ?? [])
  const [pickingLink, setPickingLink] = useState(false)
  const hasContent = !!text.trim() || attach.items.length > 0
  const draftJson =
    description.trim() || attach.files.length || links.length || pending
      ? toJson({ v: 2, description, files: [...attach.files], links, ...(pending ? { fanout: pending } : {}) } satisfies Draft)
      : null
  useEffect(() => {
    if (draftJson) localStorage.setItem(draft, draftJson)
    else localStorage.removeItem(draft)
  }, [draft, draftJson])

  // Toggles & multi-repo set
  const agents = canRunAgents(host)
  const [worktreeChoice, setWorktree] = useState<boolean | null>(null)
  const worktree = !!inProject && codeTask && ((worktreeChoice ?? (!!inProject && worktreesOn(inProject))) || fanout || startFrom !== undefined || !!mergesInto)
  const [startPref, setStartPref] = useState(() => localStorage.getItem(startKey(prefId)) === "1")
  const start = agents && startPref
  const setStart = (v: boolean) => {
    setStartPref(v)
    localStorage.setItem(startKey(prefId), v ? "1" : "0")
  }
  const [addAnother, setAddAnother] = useState(() => localStorage.getItem(ADD_ANOTHER_KEY) === "1")
  const changeAddAnother = (v: boolean) => {
    setAddAnother(v)
    localStorage.setItem(ADD_ANOTHER_KEY, v ? "1" : "0")
  }
  const setOk = !!inProject && codeTask && worktree && !fanout && startFrom === undefined && !mergesInto
  const setProjects = useBoard(
    useShallow((s) =>
      setOk && inProject
        ? s.projects.filter((p) => p.host_id === inProject.host_id && p.profile_id === inProject.profile_id && p.id !== inProject.id && worktreesOn(p))
        : [],
    ),
  )
  const [alsoInPicked, setAlsoIn] = useState<ReadonlyArray<string>>([])
  const alsoIn = alsoInPicked.filter((id) => setProjects.some((p) => p.id === id))
  if (alsoIn.length !== alsoInPicked.length) setAlsoIn(alsoIn)
  const toggleAlsoIn = (id: string) => setAlsoIn((ids) => (ids.includes(id) ? ids.filter((x) => x !== id) : ids.length < ALSO_IN_MAX ? [...ids, id] : ids))
  const [alsoInTitle, setAlsoInTitle] = useState("")
  const [alsoInOpenState, setAlsoInOpen] = useState(false)
  const alsoInOpen = setProjects.length > 0 && (alsoInOpenState || alsoIn.length > 0)

  // Submit blocks
  const fanoutBlock = !fanout
    ? null
    : asGroup && !labels.length
      ? "A group task has one agent, so it takes one model."
      : worktree && !inProject.is_git
        ? `${inProject.name} isn't a git repository, so its tasks can't each have their own worktree: pick one model, or make it a scratch task.`
        : null
  const unknownModels = tokens.filter((t) => t.prefix === "!" && t.value === undefined)
  const rank = (id: string) => (id === config ? -1 : configs.findIndex((c) => c.id === id))
  const claimable = (c: ClaudeConfig) =>
    tokens.filter((t) => {
      const w = t.prefix === "!" && t.value !== undefined ? harnessVocab.find((x) => x.word === t.value) : undefined
      const plain = w && (w.word.toLowerCase() === w.harness.model.toLowerCase() || CODEX_MODEL_ALIASES.includes(w.word))
      return (
        !!w && !!w.harness.model && plain && harnessConfigs.find((x) => x.id === w.harness.config)?.agent === agentOf(c) && rank(c.id) < rank(w.harness.config)
      )
    })
  const waitsFor = (c: ClaudeConfig) => unknownModels.length > 0 || claimable(c).length > 0 || (!!pickedEffort && runs.some((h) => h.config === c.id))
  const loadingFor = discovery.loading.filter(waitsFor)
  const failedFor = discovery.failed.filter((f) => waitsFor(f.config))
  const claimed = (cs: ClaudeConfig[]) => [...new Set(cs.flatMap((c) => claimable(c).map((t) => `!${t.word}`)))].join(", ")
  const qualified = (cs: ClaudeConfig[]) =>
    [
      ...new Set(
        cs
          .flatMap((c) => claimable(c))
          .flatMap((t) => {
            const h = harnessOf(t.value)
            const w = h && harnessVocab.find((x) => sameHarness(x.harness, h) && x.word.toLowerCase() !== h.model.toLowerCase())
            return w ? [`!${w.word}`] : []
          }),
      ),
    ].join(", ")
  const unknown = (cs: ClaudeConfig[]) =>
    unknownModels.length
      ? `which ${unknownModels.map((t) => `!${t.word}`).join(", ")} is`
      : claimed(cs)
        ? `whether ${cs.length > 1 ? "they have" : "it has"} ${claimed(cs)} too`
        : `whether ${cs.length > 1 ? "they take" : "it takes"} ${pickedEffort} effort`
  const takeOut = (cs: ClaudeConfig[]) =>
    unknownModels.length ? "it out" : claimed(cs) ? `${claimed(cs)} out, or name its config (${qualified(cs)})` : "the effort out"
  const modelsLoading = loadingFor.length > 0
  const failedConfigs = failedFor.map((f) => f.config)
  const modelsBlock = modelsLoading
    ? `Loading ${loadingFor.map((c) => c.name).join(", ")}'s models, to see ${unknown(loadingFor)}…`
    : failedFor.length
      ? `Couldn't load ${failedConfigs.map((c) => c.name).join(", ")}'s models (${failedFor[0]?.error}), so there's no telling ${unknown(failedConfigs)}: take ${takeOut(failedConfigs)}, or open the dialog again to try again.`
      : null
  const setBlock = alsoIn.length > 0 && !alsoInTitle.trim() ? "A set needs a title." : null
  const submitBlock = fanoutBlock ?? setBlock ?? (modelsLoading ? null : modelsBlock)

  // Completion suggestions & legend
  const suggestions: Record<TokenPrefix, Suggestion[]> = {
    "/": [
      ...typeTabs.map((t) => ({ value: typeWord(t.id), label: t.label, hint: t.hint })),
      ...LABEL_INFO.map((l) => ({ value: l.id, label: `${l.label} label`, hint: l.hint })),
      ...(styleOk ? [{ value: STYLE_WORD, label: "Output style", hint: "How its Claude agent writes its replies" }] : []),
    ],
    "in:": [
      ...(projects ?? []).map((p, i) => ({
        value: placeNames[i] ?? p.key,
        label: p.name,
        hint: hostCount > 1 ? hosts.find((h) => h.id === p.host_id)?.name : undefined,
      })),
      ...(group ? [{ value: GROUP_WORD, label: `Group task (${group})`, hint: "Plans the work across the group's projects" }] : []),
      ...(scratch ? [{ value: NONE_WORD, label: `No project (${scratch.name})`, hint: "A scratch task, with no repository" }] : []),
    ],
    "!": harnessVocab
      .filter((w) => !specific.includes(w))
      .map((w) => ({
        value: w.word,
        label: w.word === DEFAULT_WORD && !pickConfig ? (inherited ? `Default model (${inherited})` : "Default model") : w.label,
        hint: named.length ? "Another ! makes another task from this prompt, with that model" : undefined,
      })),
    "^": [
      { value: DEFAULT_WORD, label: hostSettings?.default_effort ? `Default effort (${hostSettings.default_effort})` : "Default effort" },
      ...effortList.map((e) => ({ value: e, label: `${e} effort` })),
    ],
    "#": depTasks.map((t) => ({ value: depKey(t), label: t.title })),
    "from:": deps
      ? [
          ...fromTasks.map((t) => ({ value: depKey(t), label: t.title, hint: "Stacks it on this task's branch, which its pull request targets" })),
          ...projectBranches
            .filter((b) => !fromTasks.some((t) => t.branch === b.name))
            .map((b) => ({ value: b.name, label: b.remote ? "remote branch" : "branch" })),
        ]
      : [],
    "into:": deps
      ? intoTasks.map((t) => ({ value: depKey(t), label: t.title, hint: "Its work merges into this task's branch, which its pull request targets" }))
      : [],
    [STYLE_PREFIX]: styleOk
      ? [
          ...(inheritedStyle && !BUILT_IN_OUTPUT_STYLES.some((s) => s.name === inheritedStyle.style) ? [{ name: inheritedStyle.style, description: "" }] : []),
          ...BUILT_IN_OUTPUT_STYLES,
        ]
          .filter((s) => holdsStyle(s.name))
          .map((s) => ({
            value: s.name,
            label: [s.name === inheritedStyle?.style ? `The ${inheritedStyle.from}'s` : "", s.description].filter(Boolean).join(" · "),
            hint: s.description || undefined,
          }))
      : [],
  }
  const queryText = completing?.query.toLowerCase() ?? ""
  const matches = completing
    ? [
        ...suggestions[completing.prefix].filter((s) => s.value.toLowerCase() === queryText),
        ...suggestions[completing.prefix].filter((s) => s.value.toLowerCase() !== queryText && s.value.toLowerCase().startsWith(queryText)),
        ...(queryText && completing.prefix !== STYLE_PREFIX
          ? suggestions[completing.prefix].filter((s) => !s.value.toLowerCase().startsWith(queryText) && s.label.toLowerCase().includes(queryText))
          : []),
      ].slice(0, 8)
    : []
  const listOpen = !!completing && matches.length > 0
  const [hl, setHl] = useState(0)
  const lit = Math.min(hl, matches.length - 1)
  const pickSuggestion = (s: Suggestion) => {
    if (!completing) return
    const r = insertCompletion(description, completing, completing.prefix, s.value)
    setHl(0)
    edit(r.text, r.caret)
  }
  const example: Partial<Record<TokenPrefix, string>> = {
    "/": "plan",
    ...(atVocab.length ? { "in:": placeNames[(projects ?? []).findIndex((p) => p.id !== project?.id)] ?? atVocab[0] } : {}),
    "!": modelList[0]?.id ?? DEFAULT_WORD,
    "^": effortList.includes("high") ? "high" : (effortList[0] ?? DEFAULT_WORD),
    ...(deps ? { "#": depTasks[0] ? depKey(depTasks[0]) : `${depProject?.key ?? "T"}-1`, "from:": fromKeys[0] ?? "feature-x" } : {}),
    ...(deps && intoKeys.length ? { "into:": intoKeys[0] } : {}),
    ...(styleOk ? { [STYLE_PREFIX]: "Explanatory" } : {}),
  }
  const help = TOKEN_HELP.filter((h) => example[h.prefix])
  const tokenHint = `Type ${help.map((h, i) => `${i === help.length - 1 && i > 0 ? "or " : ""}${h.prefix.trim()} for ${h.asks}`).join(", ")}.`
  const typePrefix = (prefix: TokenPrefix | "@") => {
    const space = caret > 0 && !/\s/.test(description.charAt(caret - 1)) ? " " : ""
    edit(description.slice(0, caret) + space + prefix + description.slice(caret), caret + space.length + prefix.length)
  }

  // Submission & moving between projects
  const [{ busy }, run] = useAction()
  const [err, setErr] = useState<string | null>(null)
  const [created, setCreated] = useState<{ key: string; title: string } | null>(null)
  const was = useRef({ prefId, ...target })
  const switched = useRef(false)
  const onMove = useRef((_to: { prefId: string; host_id: string; profile_id: string }) => {})
  useLayoutEffect(() => {
    onMove.current = (to) => {
      const from = was.current
      if (from.prefId === to.prefId) return
      was.current = to
      setModel(localStorage.getItem(modelKey(prefId)) ?? "")
      setEffort(asEffort(localStorage.getItem(effortKey(prefId))))
      setConfigPref(localStorage.getItem(configKey(prefId)) ?? "")
      setStartPref(localStorage.getItem(startKey(prefId)) === "1")
      setWorktree(null)
      setAlsoIn([])
      setCreated(null)
      setPending(null)
      switched.current = true
      if (from.host_id !== to.host_id || from.profile_id !== to.profile_id) setLinks([])
      if (from.host_id !== to.host_id) attach.clear()
    }
  })
  const { host_id: hostId, profile_id: profileId } = target
  useEffect(() => onMove.current({ prefId, host_id: hostId, profile_id: profileId }), [prefId, hostId, profileId])

  const [restoring, setRestoring] = useState<{ draft: Draft | null; made: { key: string; title: string } | null } | null>(null)
  const onRestore = useRef((_back: { draft: Draft | null; made: { key: string; title: string } | null }) => {})
  useLayoutEffect(() => {
    onRestore.current = ({ draft: theirs, made }) => {
      setRestoring(null)
      attach.clear()
      setLinks(theirs?.links ?? [])
      setPending(theirs?.fanout ?? null)
      if (theirs?.files.length) attach.restore(theirs.files)
      if (made !== null) setCreated(made)
    }
  })
  useEffect(() => {
    if (restoring) onRestore.current(restoring)
  }, [restoring])

  const [settling, setSettling] = useState(0)
  const [whenLoaded, setWhenLoaded] = useState(false)
  const [describing, setDescribing] = useState(description)
  if (describing !== description) {
    setDescribing(description)
    setWhenLoaded(false)
  }

  const submit = () => {
    if (heldBack) {
      setClosedAt(heldBack.start)
      setSettling(1)
      return
    }
    if (!hasContent || busy || attach.uploading || submitBlock) return
    if (modelsLoading) return setWhenLoaded(true)
    setErr(null)
    const fanoutId = pending ? pending.id : fanout ? newFanoutId() : null
    const shared = fanoutId ? { fanout_id: fanoutId } : {}
    const make = (h: Harness): Effect.Effect<Task, CallError<"tasks.create"> | NoProject, AtomRegistry.AtomRegistry> => {
      const runEffort = pickedEffort && runEfforts(h).includes(pickedEffort) ? pickedEffort : undefined
      const style = styleFor(h)
      const common = {
        ...(labels.length ? { labels } : {}),
        description: withAttachments(text, attach.files),
        start,
        status,
        ...(h.model ? { model: h.model } : {}),
        ...(runEffort ? { effort: runEffort } : {}),
        ...(style !== undefined ? { output_style: style } : {}),
        ...(pickConfig ? { claude_config_id: AgentConfigId.make(h.config) } : {}),
        ...(linking && links.length ? { external_links: links } : {}),
        ...shared,
      }
      if (noProject)
        return mutate("tasks.create", target.host_id, { task: { ...common, profile_id: ProfileId.make(target.profile_id) } }).pipe(
          Effect.map(onHost(target.host_id)),
        )
      if (asGroup && group)
        return mutate("tasks.create", target.host_id, { task: { ...common, profile_id: ProfileId.make(target.profile_id), group } }).pipe(
          Effect.map(onHost(target.host_id)),
        )
      if (!project) return Effect.fail(new NoProject({ message: "Pick a project for it" }))
      return mutate("tasks.create", project.host_id, {
        task: {
          ...common,
          project_id: project.id,
          use_worktree: worktree,
          ...(taskType ? { task_type: taskType } : {}),
          ...(deps && dependsOn.length ? { depends_on: dependsOn } : {}),
          ...(startFrom !== undefined && codeTask ? { start_from: fromTask ? `task:${fromTask.id}` : startFrom } : {}),
          ...(mergesInto ? { merges_into: mergesInto.id } : {}),
          ...(alsoIn.length ? { also_in: alsoIn, title: alsoInTitle.trim(), ...(pen ? { pen } : {}) } : {}),
        },
      }).pipe(Effect.map(onHost(project.host_id)))
    }
    const done = (tasks: Task[], failed: { run: Harness; error: unknown } | null) => {
      if (failed) {
        if (!tasks.length) return setErr(errorText(failed.error))
        const made = runs.slice(0, tasks.length)
        untoken((t) => t.prefix === "!" && made.some((h) => sameHarness(harnessOf(t.value), h)))
        const keys = tasks.map((t) => `${keyPrefix(t, inProject)}-${t.number}`)
        setPending({ id: fanoutId, made: [...(pending?.made ?? []), ...keys], efforts: effortList })
        setErr(`Made ${keys.join(", ")}, but not the one with ${runLabel(failed.run)}: ${errorText(failed.error)}`)
        return
      }
      setPending(null)
      onCreated?.(tasks)
      const only = fanout ? null : runs[0]
      if (only) {
        const m = named.length ? only.model : model
        setModel(m)
        localStorage.setItem(modelKey(prefId), m)
        if (only.config !== config) setConfigPref(only.config)
        if (pickConfig) localStorage.setItem(configKey(prefId), only.config)
      }
      setEffort(pickedEffort)
      localStorage.setItem(effortKey(prefId), pickedEffort)
      if (projects?.length) localStorage.setItem(PROJECT_KEY, prefId)
      localStorage.removeItem(draft)
      setAlsoInTitle("")
      if (!addAnother) return onClose()
      const made = { key: tasks.map((t) => `${keyPrefix(t, inProject)}-${t.number}`).join(", "), title: tasks[0]?.title ?? "" }
      setCreated(made)
      const there = projects?.length ? draftKey(prefId) : draft
      const theirs = there !== draft ? loadDraft(there) : null
      if (projects?.length) {
        setBase({ projectId: project?.id, noProject, asGroup })
        setDraftPref(prefId)
        setSaved(theirs)
      }
      attach.clear()
      if (theirs) {
        edit(theirs.description, theirs.description.length)
        setRestoring({ draft: theirs, made })
      } else {
        const kept = tokens.flatMap((t) => (t.value !== undefined ? [description.slice(t.start, t.end)] : [])).join(" ")
        edit(kept && `${kept} `, kept ? kept.length + 1 : 0)
        setLinks([])
      }
    }
    void run(
      Effect.gen(function* () {
        const tasks: Task[] = []
        for (const h of runs) {
          const made = yield* Effect.exit(make(h))
          if (Exit.isFailure(made)) {
            done(tasks, { run: h, error: Cause.squash(made.cause) })
            return
          }
          tasks.push(made.value)
        }
        done(tasks, null)
      }),
    ).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) setErr(failed)
    })
  }

  const submitNow = useRef(submit)
  const submitLoaded = useRef(() => {})
  useLayoutEffect(() => {
    submitNow.current = submit
    submitLoaded.current = () => {
      setWhenLoaded(false)
      submit()
    }
  })
  const loadedNow = whenLoaded && !modelsLoading
  useEffect(() => {
    if (loadedNow) submitLoaded.current()
  }, [loadedNow])
  useEffect(() => {
    const justSwitched = switched.current
    switched.current = false
    if (!settling) return
    if (justSwitched) return setSettling((n) => n + 1)
    setSettling(0)
    submitNow.current()
  }, [settling])

  const onPickPlace = (choice: PlaceChoice) => {
    const nextBase =
      choice.kind === "project"
        ? { projectId: choice.project.id, noProject: false, asGroup: false }
        : choice.kind === "group"
          ? { projectId: base.projectId ?? initial?.id, noProject: false, asGroup: true }
          : { projectId: base.projectId ?? initial?.id, noProject: true, asGroup: false }
    const nextPref =
      choice.kind === "scratch"
        ? scratchTarget(choice.profile)
        : choice.kind === "group"
          ? groupTarget(baseProject?.host_id ?? initial?.host_id ?? "", choice.group)
          : choice.project.id
    const nextDraftKey = draftKey(nextPref)
    const inTokens = tokens.filter((t) => t.prefix === "in:" && t.value !== undefined)
    const hasInToken = inTokens.length > 0
    const pristine =
      !hasInToken &&
      description === (saved?.description ?? "") &&
      attach.files.length === (saved?.files.length ?? 0) &&
      links.length === (saved?.links?.length ?? 0)
    if (nextDraftKey === draft && !hasInToken) {
      setBase(nextBase)
      focusEditor()
      return
    }
    if (pristine) {
      const theirs = loadDraft(nextDraftKey)
      setBase(nextBase)
      setDraftPref(nextPref)
      setSaved(theirs)
      const nextText = theirs?.description ?? ""
      edit(nextText, nextText.length)
      setRestoring({ draft: theirs, made: null })
      return
    }
    if (nextDraftKey !== draft && loadDraft(nextDraftKey) === null) {
      localStorage.removeItem(draft)
      setDraftPref(nextPref)
    }
    setBase(nextBase)
    setSaved(null)
    if (hasInToken) {
      const nextText = removeTokens(description, inTokens)
      edit(nextText, nextText.length)
    } else {
      focusEditor()
    }
  }

  const where = noProject
    ? scratch?.name
    : asGroup
      ? group
      : `${project?.name}${hostCount > 1 && projects?.some((p) => p.host_id !== project?.host_id) ? ` (${host?.name})` : ""}`
  const selectedPlaceValue =
    noProject && scratch
      ? `scratch:${scratch.host_id}:${scratch.id}`
      : asGroup && group
        ? `group:${group}`
        : project
          ? `p:${project.host_id}:${project.id}`
          : ""

  return {
    projects,
    scratch,
    pen,
    onClose,
    group,
    hostCount,
    placeChoices,
    hasProjectChoice,
    autoOpen,
    selectedPlaceValue,
    onPickPlace,
    where,
    description,
    setDescription,
    input,
    caret,
    setCaret,
    focused,
    setFocused,
    setClosedAt,
    completing,
    found,
    edit,
    focusEditor,
    project,
    typeTabs,
    noProject,
    asGroup,
    target,
    host,
    inProject,
    hostSettings,
    model,
    setModel,
    setEffort,
    configObj,
    ownModels,
    modelList,
    inherited,
    taskType,
    deps,
    depTasks,
    depKey,
    startFrom,
    fromTask,
    fromNote,
    intoKey,
    mergesInto,
    intoNote,
    styleOk,
    outputStyle,
    inheritedStyle,
    tokens,
    pickedEffort,
    dependsOn,
    text,
    labels,
    codeTask,
    noun,
    untoken,
    named,
    runs,
    pending,
    many,
    fanout,
    harnessOf,
    runLabel,
    attach,
    linking,
    links,
    setLinks,
    pickingLink,
    setPickingLink,
    hasContent,
    agents,
    setWorktree,
    worktree,
    start,
    setStart,
    addAnother,
    changeAddAnother,
    setProjects,
    alsoIn,
    setAlsoIn,
    toggleAlsoIn,
    alsoInTitle,
    setAlsoInTitle,
    alsoInOpen,
    setAlsoInOpen,
    fanoutBlock,
    modelsLoading,
    modelsBlock,
    submitBlock,
    matches,
    listOpen,
    setHl,
    lit,
    pickSuggestion,
    example,
    help,
    tokenHint,
    typePrefix,
    busy,
    err,
    created,
    submit,
    whenLoaded,
  }
}
