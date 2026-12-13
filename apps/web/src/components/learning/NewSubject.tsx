import { agentOf, type HostAgentConfig as ClaudeConfig, type HostProfile as Profile, type HostProject as Project } from "@huntaway/client"
import { Effort, ProfileId, ProjectId, SUBJECT_PROJECTS_MAX } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Schema } from "effect"
import { Check, Loader2 } from "lucide-react"
import { useState } from "react"
import { effortOptions, inheritedModel, modelOptions, modelPlaceholder, ownModelPick, useAgentModels } from "../../agents"
import { useBoard } from "../../state/board"
import { isTagged, useMutation } from "../../state/mutation"
import { navigate } from "../../state/route"
import { useAvailableConfigs, useShallow } from "../boardHelpers"
import { ModelPicker } from "../layout/newTask/ModelPicker"
import { Button, ErrorBox, Field, Help, Input, Modal, ModalFooter, Select, SUBMIT_KEYS, Textarea } from "../ui"
import { guideSlug } from "./learning"

export const hasBuilder = (config: ClaudeConfig | undefined): boolean => agentOf(config) === "claude"

export const BUILD_MODEL_HELP =
  "The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only."

export function BuildModelPicker({
  value,
  onChange,
  commitOnBlur,
  className,
}: {
  value: string
  onChange: (model: string) => void
  commitOnBlur?: boolean | undefined
  className?: string | undefined
}) {
  return (
    <ModelPicker
      title="Model for the guide and questions"
      defaultLabel="Same as the thread"
      value={value}
      onChange={onChange}
      options={modelOptions(undefined, null)}
      commitOnBlur={commitOnBlur}
      className={className}
    />
  )
}

const MODEL_CLASS = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[12.5px] text-fg outline-none"
const NO_PROFILES: ReadonlyArray<Profile> = []
const isEffort = Schema.is(Effort)

type Place = { readonly key: string; readonly label: string; readonly host: string } & (
  | { readonly project: Project; readonly profile?: undefined }
  | { readonly profile: Profile; readonly project?: undefined }
)

export function NewSubjectModal({
  projects,
  profiles = NO_PROFILES,
  onClose,
}: {
  projects: ReadonlyArray<Project>
  profiles?: ReadonlyArray<Profile> | undefined
  onClose: () => void
}) {
  const hosts = useBoard((s) => s.hosts)
  const places: ReadonlyArray<Place> = [
    ...profiles.map((p): Place => ({
      key: `none:${p.host_id}:${p.id}`,
      label: `No project${profiles.length > 1 ? ` (${hosts.find((h) => h.id === p.host_id)?.name ?? p.host_id})` : ""}`,
      host: p.host_id,
      profile: p,
    })),
    ...projects.map((p): Place => ({ key: `${p.host_id}:${p.id}`, label: p.name, host: p.host_id, project: p })),
  ]
  const [placeKey, setPlaceKey] = useState(() => places[0]?.key ?? "")
  const place = places.find((p) => p.key === placeKey)
  const project = place?.project
  const [name, setName] = useState("")
  const [scope, setScope] = useState("")
  const [existing, setExisting] = useState(false)
  const [guide, setGuide] = useState("")
  const host = place?.host ?? ""
  const profileId = project?.profile_id ?? place?.profile?.id ?? ""
  const config = useAvailableConfigs(host, profileId, project)[0]
  const models = useAgentModels(host, config)
  const profileModel = useBoard((s) => s.profiles.find((p) => p.host_id === host && p.id === profileId)?.default_model)
  const hostModel = useBoard((s) => s.hostSettings[host]?.default_model)
  const hostEffort = useBoard((s) => s.hostSettings[host]?.default_effort)
  const [model, setModel] = useState("")
  const [buildModel, setBuildModel] = useState("")
  const [effort, setEffort] = useState("")
  const efforts = effortOptions(config, models, model)
  const others = useBoard(useShallow((s) => s.projects.filter((p) => p.host_id === host && p.profile_id === profileId && p.id !== project?.id)))
  const [picked, setPicked] = useState<ReadonlyArray<string>>([])
  const reads = others.filter((p) => picked.includes(p.id))
  const full = reads.length >= SUBJECT_PROJECTS_MAX
  const builds = hasBuilder(config)
  const [{ busy, error, failure }, create] = useMutation("learning.create")
  const slug = guideSlug(guide)
  const ready = !!place && name.trim() !== "" && (!existing || slug !== "") && !busy
  const submit = () => {
    if (!ready) return
    const of = place.project ? { project_id: ProjectId.make(place.project.id) } : { profile_id: ProfileId.make(place.profile.id) }
    void create(place.host, {
      subject: {
        ...of,
        name: name.trim(),
        scope: scope.trim(),
        guide: existing ? slug : null,
        model: (builds ? model : ownModelPick(model, models)) || null,
        build_model: (builds && buildModel) || null,
        effort: isEffort(effort) && efforts.includes(effort) ? effort : null,
        projects: reads.map((p) => ProjectId.make(p.id)),
      },
    }).then((exit) => {
      if (!Exit.isSuccess(exit)) return
      if (place.project) navigate({ name: "learn", projectId: place.project.id, subject: exit.value.id })
      else navigate({ name: "profileLearn", profile: place.profile.name, subject: exit.value.id })
    })
  }
  const said = isTagged(failure, "Conflict")
    ? project
      ? `${project.name} has a subject called that already.`
      : "You have a subject called that already."
    : error

  return (
    <Modal title="New subject" onClose={onClose} onSubmit={submit} width="max-w-lg">
      <div className="space-y-4">
        {places.length > 1 && (
          <Field
            label="Project"
            help="A subject of a project is learnt from its repository: the agent reads the code, and checks your answers against it. One of no project is anything else you'd like to learn: the agent finds and reads sources for it."
          >
            <Select value={placeKey} onChange={setPlaceKey} aria-label="Project" className="w-full">
              {places.map((p) => (
                <option key={p.key} value={p.key}>
                  {p.label}
                </option>
              ))}
            </Select>
          </Field>
        )}
        <Field
          label="Name"
          help={
            project
              ? "One part of the project, small enough to learn in a few sittings: “Roadbook: the language”, not “Roadbook”. Its thread is called this too."
              : "One subject, small enough to learn in a few sittings: “Rocket engines: the turbopump”, not “Rocket engines”. Its thread is called this too."
          }
        >
          <Input
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={project ? "Roadbook: the language" : "Rocket engines: the turbopump"}
          />
        </Field>
        <Field
          label="What it should cover, and what for"
          help="In your own words: what's in and what's out, and what you want to be able to do afterwards. The agent proposes objectives from it, and you can correct them before it writes anything."
        >
          <Textarea
            rows={4}
            value={scope}
            onChange={(e) => setScope(e.target.value)}
            placeholder={
              project
                ? "I want to read and write charts, and review what agents write. Not the viewer."
                : "I want to follow why engines use different cycles, and what limits a pump. Not the nozzle or the propellants."
            }
          />
        </Field>
        <div className="space-y-2">
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium text-muted">Docs to work from</span>
            <Help label="Docs to work from">
              The agent writes the subject&apos;s guide and publishes it on the subject&apos;s page: what it does, how it works, the real files in editors (for
              a project&apos;s subject) or worked examples from its sources, and the objectives. If a Docs document already covers the subject, give its link or
              its slug: the agent reads it first and works from it.
            </Help>
          </div>
          <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label="Docs to work from">
            {(
              [
                [false, "None"],
                [true, "A Docs document"],
              ] as const
            ).map(([on, label]) => (
              <button
                key={label}
                type="button"
                role="radio"
                aria-checked={existing === on}
                onClick={() => setExisting(on)}
                className={clsx(
                  "rounded-full border px-3 py-1 text-[12.5px]",
                  existing === on ? "border-accent bg-accent/15 text-fg" : "border-line text-muted hover:text-fg",
                )}
              >
                {label}
              </button>
            ))}
          </div>
          {existing && (
            <Input
              aria-label="The document's link or slug"
              value={guide}
              onChange={(e) => setGuide(e.target.value)}
              placeholder="A link to the document, or its slug"
            />
          )}
        </div>
        <div className="grid grid-cols-2 gap-3 narrow:grid-cols-1">
          <Field
            label="Thread's model"
            help="The model you talk with in the subject's thread: it asks the questions, marks your answers and says what was right. A fast one keeps a sitting moving. Change it later beside the thread's message box."
          >
            <ModelPicker
              title="Thread's model"
              value={model}
              onChange={setModel}
              options={modelOptions(config, models)}
              placeholder={modelPlaceholder(config)}
              inherited={inheritedModel(config, models, project?.model, profileModel, hostModel)}
              className={MODEL_CLASS}
            />
          </Field>
          <Field label="Thread's effort" help="How hard the thread's model thinks before it answers. Change it later beside the thread's message box.">
            <Select value={effort} onChange={setEffort} aria-label="Thread's effort" className={MODEL_CLASS}>
              <option value="">{hostEffort ? `Default effort (${hostEffort})` : "Default effort"}</option>
              {efforts.map((e) => (
                <option key={e} value={e}>
                  {e}
                </option>
              ))}
            </Select>
          </Field>
          {builds && (
            <Field label="Guide and questions" help={BUILD_MODEL_HELP}>
              <BuildModelPicker value={buildModel} onChange={setBuildModel} className={MODEL_CLASS} />
            </Field>
          )}
        </div>
        {others.length > 0 && (
          <div className="space-y-2">
            <div className="flex items-center gap-1.5">
              <span className="text-xs font-medium text-muted">{project ? "Other projects to read" : "Projects to read"}</span>
              <span className="text-xs text-faint">optional</span>
              <Help label="Projects to read">
                Projects whose code the agent reads too: where the subject is used, or examples of it. It reads them and never changes them. None is fine: the
                subject&apos;s own project, if it has one, is read anyway.
              </Help>
            </div>
            <div className="flex flex-wrap gap-1.5" role="group" aria-label="Projects to read">
              {others.map((p) => {
                const on = picked.includes(p.id)
                return (
                  <button
                    key={p.id}
                    type="button"
                    aria-pressed={on}
                    disabled={!on && full}
                    title={!on && full ? `A subject reads ${SUBJECT_PROJECTS_MAX} other projects at most` : p.repo_path}
                    onClick={() => setPicked((ids) => (ids.includes(p.id) ? ids.filter((x) => x !== p.id) : [...ids, p.id]))}
                    className={clsx(
                      "inline-flex h-6 max-w-56 items-center gap-1 rounded-md border px-1.5 text-[12px] disabled:opacity-40",
                      on ? "border-accent/50 bg-accent/15 text-fg" : "border-line text-muted hover:border-line-strong hover:text-fg",
                    )}
                  >
                    {on && <Check size={11} className="shrink-0 text-accent" />}
                    <span className="shrink-0 font-mono text-[11px] text-faint">{p.key}</span>
                    <span className="truncate">{p.name}</span>
                  </button>
                )
              })}
            </div>
          </div>
        )}
        <ModalFooter className="space-y-3">
          {said && <ErrorBox>{said}</ErrorBox>}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button variant="primary" disabled={!ready} onClick={submit} title={`Make it and start its thread (${SUBMIT_KEYS})`}>
              {busy && <Loader2 size={13} className="animate-spin" />} Start learning
            </Button>
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}
