import { useMemo } from "react"
import { type HostProfile as Profile, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { DraftAttachments } from "../task/Attachments"
import { asanaLink, AsanaPicker } from "../task/ExternalLinks"
import { Modal } from "../ui"
import { removeTokens } from "./taskTokens"
import { submitBlocks } from "./newTask/blocks"
import { draftKey, groupTarget, loadDraft, scratchTarget } from "./newTask/draft"
import { Editor, Legend } from "./newTask/Editor"
import { Footer } from "./newTask/Footer"
import { Notes } from "./newTask/Notes"
import { AlsoIn } from "./newTask/AlsoIn"
import { OptionsRow } from "./newTask/OptionsRow"
import { ProjectPicker, type PlaceChoice } from "./newTask/ProjectPicker"
import { ReadsAs } from "./newTask/ReadsAs"
import { useAgentChoice } from "./newTask/useAgentChoice"
import { useCompletion } from "./newTask/useCompletion"
import { useDraft } from "./newTask/useDraft"
import { useEditorLayout } from "./newTask/useEditorLayout"
import { useEditorText } from "./newTask/useEditorText"
import { useOptions } from "./newTask/useOptions"
import { useSubmit } from "./newTask/useSubmit"
import { useTokens } from "./newTask/useTokens"
import { useOrigin, useWhere } from "./newTask/useWhere"

/**
 * The new task form. Its options are tokens typed in the description (IA-220): `/plan` its type, `in:IA` where it goes
 * (or `in:group`, `in:none`), `!sonnet` its model (several make a task with each, IA-227), `^high` its effort, `#IA-212`
 * a task to merge first and `from:IA-12` what its worktree starts from. They're taken
 * out of what its agent is given. With none, it goes where the dialog was opened, with the options last picked there.
 */
export function NewTaskModal({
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
}: {
  /** Where it goes. Without one, it can only be a scratch task (`scratch`). */
  project?: Project | undefined
  /** Projects to pick from (`in:` and their key), starting at `project`. Without them the task goes in `project`. */
  projects?: ReadonlyArray<Project> | undefined
  /** The group `projects` are, which offers a group task too: one in no project that plans the group's work (API 34). */
  group?: string | undefined
  /** The profile (on the host its scratch tasks go to) that offers a scratch task in no project too, with no repository (API 47). */
  scratch?: Profile | null | undefined
  onClose: () => void
  status?: Status | undefined
  /** Told of the tasks it makes (on a pen's tab, to put them in the pen). */
  onCreated?: ((tasks: Task[]) => void) | undefined
  /**
   * The pen it goes in (opened on a pen's tab or row), which `onCreated` moves it to. A set across repositories is made
   * in it, as `onCreated` hears only of its lead (HE-120).
   */
  pen?: string | undefined
  /** Open and focus the project picker automatically on mount (global new task button or new task shortcut, HE-161). */
  autoOpenProject?: boolean | undefined
  /** Start at `project` rather than restoring a saved scratch/group target from `PROJECT_KEY`. */
  preferInitial?: boolean | undefined
}) {
  const opened = { initial, projects, groupName, scratch, pen, preferInitial }
  // Where the dialog starts and its draft, the text, where its `in:` (or type) sends it, and what it runs with there.
  const origin = useOrigin(opened)
  const { group, hosts } = origin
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
    if (group) {
      list.push({
        kind: "group",
        group,
        value: `group:${group}`,
        label: `Group task (${group})`,
        hint: "Plans across the group",
      })
    }
    if (scratch) {
      list.push({
        kind: "scratch",
        profile: scratch,
        value: `scratch:${scratch.host_id}:${scratch.id}`,
        label: `No project (${scratch.name})`,
        hint: "Scratch task",
      })
    }
    return list
  }, [projects, group, hosts, hostCount, scratch])
  const hasProjectChoice = placeChoices.length > 1
  const autoOpen = autoOpenProject && hasProjectChoice

  const ed = useEditorText(origin.saved, !autoOpen)
  const place = useWhere(opened, origin, ed)
  const agent = useAgentChoice(place)
  const tok = useTokens(place, agent, ed, origin.saved)
  const kept = useDraft(origin, place, agent, ed, tok)
  const options = useOptions(place, tok)
  const blocks = submitBlocks(place, agent, tok, options)
  const submission = useSubmit({ opened, status, onClose, onCreated, origin, ed, where: place, agent, tok, kept, options, blocks })
  const completion = useCompletion(opened, origin, ed, place, agent, tok)
  const layout = useEditorLayout(ed, completion)

  const { project, noProject, asGroup, host } = place
  const { noun, docType } = tok
  const { attach, pickingLink, setPickingLink, links, setLinks } = kept
  const { description, input, edit, focusEditor } = ed
  const { target } = place
  const { text } = tok
  const { submit } = submission
  const where = noProject
    ? scratch?.name
    : asGroup
      ? docType
        ? `the ${group} group`
        : group
      : `${project?.name}${hostCount > 1 && projects?.some((p) => p.host_id !== project?.host_id) ? ` (${host?.name})` : ""}`

  const selectedPlaceValue =
    noProject && scratch
      ? `scratch:${scratch.host_id}:${scratch.id}`
      : asGroup && group
        ? `group:${group}`
        : project
          ? `p:${project.host_id}:${project.id}`
          : ""

  const onPickPlace = (choice: PlaceChoice) => {
    const nextBase =
      choice.kind === "project"
        ? { projectId: choice.project.id, noProject: false, asGroup: false }
        : choice.kind === "group"
          ? { projectId: origin.base.projectId ?? initial?.id, noProject: false, asGroup: true }
          : { projectId: origin.base.projectId ?? initial?.id, noProject: true, asGroup: false }
    const nextPref =
      choice.kind === "scratch"
        ? scratchTarget(choice.profile)
        : choice.kind === "group"
          ? groupTarget(origin.baseProject?.host_id ?? initial?.host_id ?? "", choice.group)
          : choice.project.id
    const nextDraftKey = draftKey(nextPref)
    const inTokens = tok.tokens.filter((t) => t.prefix === "in:" && t.value !== undefined)
    const hasInToken = inTokens.length > 0
    const pristine =
      !hasInToken &&
      description === (origin.saved?.description ?? "") &&
      attach.files.length === (origin.saved?.files.length ?? 0) &&
      links.length === (origin.saved?.links?.length ?? 0)

    if (nextDraftKey === origin.draft && !hasInToken) {
      origin.setBase(nextBase)
      focusEditor()
      return
    }

    if (pristine) {
      const theirs = loadDraft(nextDraftKey)
      origin.setBase(nextBase)
      origin.setDraftPref(nextPref)
      origin.setSaved(theirs)
      const nextText = theirs?.description ?? ""
      edit(nextText, nextText.length)
      submission.restoreDraft(theirs)
      return
    }

    const targetHasDraft = nextDraftKey !== origin.draft && loadDraft(nextDraftKey) !== null
    if (!targetHasDraft && nextDraftKey !== origin.draft) {
      // Moving non-pristine text to a project with no draft: move the draft to the new key and remove the old one so
      // edits already carried over don't stay behind at the old key.
      localStorage.removeItem(origin.draft)
      origin.setDraftPref(nextPref)
    }
    // If the target already has its own saved draft, keep `draftPref` on the current key (as `in:` tokens do) so the
    // target's saved draft is never overwritten.
    origin.setBase(nextBase)
    origin.setSaved(null)
    if (hasInToken) {
      const nextText = removeTokens(description, inTokens)
      edit(nextText, nextText.length)
    } else {
      focusEditor()
    }
  }

  return (
    <Modal
      title={
        <span>
          New {noun}{" "}
          <span className="font-normal text-muted">
            {asGroup ? "for" : "in"} {where}
          </span>
        </span>
      }
      onClose={onClose}
      // Not while the Asana dialog is open over it, whose Enter (with Ctrl or Cmd too) is its own.
      onSubmit={pickingLink ? undefined : () => submit()}
      width="max-w-xl"
    >
      <form
        className="space-y-3"
        {...attach.dropProps}
        onSubmit={(e) => {
          e.preventDefault()
          submit()
        }}
      >
        {hasProjectChoice && (
          <ProjectPicker choices={placeChoices} selectedValue={selectedPlaceValue} autoOpen={autoOpen} onPick={onPickPlace} onFocusEditor={focusEditor} />
        )}
        <Editor ed={ed} completion={completion} layout={layout} where={place} tok={tok} attach={attach} autoFocus={!autoOpen} />
        <DraftAttachments draft={attach} hostId={target.host_id} />
        <ReadsAs opened={opened} origin={origin} where={place} agent={agent} tok={tok} />
        <Legend completion={completion} />
        <OptionsRow where={place} tok={tok} options={options} agent={agent} kept={kept} ed={ed} />
        <AlsoIn where={place} options={options} pen={pen} />
        <Notes opened={opened} origin={origin} where={place} tok={tok} worktree={options.worktree} blocks={blocks} whenLoaded={submission.whenLoaded} />
        <Footer submission={submission} options={options} tok={tok} kept={kept} blocks={blocks} onClose={onClose} />
      </form>
      {pickingLink && (
        <AsanaPicker
          hostId={target.host_id}
          profileId={target.profile_id}
          linked={links}
          onClose={() => setPickingLink(false)}
          onPick={(t) => {
            setPickingLink(false)
            setLinks((ls) => [...ls, asanaLink(t)])
            // Nothing written yet (tokens aside): the Asana task says what to do.
            const about = [t.name, t.notes.trim()].filter(Boolean).join("\n\n")
            const next = description.trim() ? `${description.trimEnd()}\n\n${about}` : about
            if (!text.trim()) edit(next, next.length)
            else input.current?.focus()
          }}
        />
      )}
    </Modal>
  )
}
