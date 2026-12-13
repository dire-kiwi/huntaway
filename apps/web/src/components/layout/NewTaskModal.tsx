import { clsx } from "clsx"
import { Check } from "lucide-react"
import { AttachButton, DraftAttachments } from "../task/Attachments"
import { Dictation } from "../task/Dictation"
import { AsanaIcon, asanaLink, AsanaPicker, LinkList } from "../task/ExternalLinks"
import { Button, Input, Modal, ModalFooter, SUBMIT_KEYS, Toggle } from "../ui"
import { Editor, Legend, ReadsAs } from "./newTask/Editor"
import { ProjectPicker } from "./newTask/ProjectPicker"
import { ALSO_IN_MAX, labelList, useNewTask, type NewTaskProps } from "./newTask/useNewTask"

export function NewTaskModal(props: NewTaskProps) {
  const s = useNewTask(props)
  const { asGroup, noProject, inProject, host, hostCount, projects, scratch, pen, target, attach, linking, links, setLinks, pickingLink, setPickingLink } = s
  const { noun, where, taskType, codeTask, labels, fanout, many, runs, pending, deps, dependsOn, startFrom, mergesInto, fromNote, intoNote } = s
  const {
    worktree,
    setWorktree,
    agents,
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
  } = s
  const { fanoutBlock, modelsBlock, modelsLoading, submitBlock, busy, err, created, submit, whenLoaded, hasContent, description, text, edit, input } = s
  const pickedSet = setProjects.filter((p) => alsoIn.includes(p.id))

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
      onClose={props.onClose}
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
        {s.hasProjectChoice && (
          <ProjectPicker
            choices={s.placeChoices}
            selectedValue={s.selectedPlaceValue}
            autoOpen={s.autoOpen}
            onPick={s.onPickPlace}
            onFocusEditor={s.focusEditor}
          />
        )}
        <Editor s={s} />
        <DraftAttachments draft={attach} hostId={target.host_id} />
        <ReadsAs s={s} />
        <Legend s={s} />
        <div className="flex flex-wrap items-center gap-x-5 gap-y-3 pt-1">
          {inProject && codeTask && !fanout && startFrom === undefined && !mergesInto && (
            <Toggle checked={worktree} onChange={setWorktree} label="Own git worktree" />
          )}
          {agents && <Toggle checked={start} onChange={setStart} label="Start agent now" />}
          {setProjects.length > 0 && (
            <Toggle
              checked={alsoInOpen}
              onChange={(v) => {
                setAlsoInOpen(v)
                if (!v) setAlsoIn([])
              }}
              label="Also in other projects"
            />
          )}
          <div className="-my-1 ml-auto flex items-center gap-1">
            {linking && (
              <button
                type="button"
                onClick={() => setPickingLink(true)}
                title="Link the Asana task this is for"
                className="flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-[12px] text-faint hover:bg-white/5 hover:text-fg"
              >
                <AsanaIcon size={13} /> Link Asana task
              </button>
            )}
            <Dictation field={input} onText={edit} />
            <AttachButton draft={attach} label="Attach files" />
          </div>
        </div>
        {linking && links.length > 0 && <LinkList chips links={links} onRemove={(l) => setLinks((ls) => ls.filter((x) => x !== l))} />}
        {alsoInOpen && inProject && (
          <div className="space-y-2 rounded-md border border-line bg-panel px-2.5 py-2" role="group" aria-label="Also in">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="mr-1 text-[12px] text-muted">Also in</span>
              {setProjects.map((p) => {
                const on = alsoIn.includes(p.id)
                const full = alsoIn.length >= ALSO_IN_MAX
                return (
                  <button
                    key={p.id}
                    type="button"
                    aria-pressed={on}
                    disabled={!on && full}
                    title={!on && full ? `A set takes ${ALSO_IN_MAX} other projects at most` : p.repo_path}
                    onClick={() => toggleAlsoIn(p.id)}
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
            {pickedSet.length > 0 && (
              <>
                <Input
                  value={alsoInTitle}
                  onChange={(e) => setAlsoInTitle(e.target.value)}
                  placeholder="The set's title"
                  aria-label="Set title"
                  className="h-7 text-[12.5px]"
                />
                <div className="text-[12px] text-muted">
                  Makes a task in {inProject.name} and in {pickedSet.map((p) => p.name).join(", ")}, with this title and description, all on one branch and in{" "}
                  {pen ? `the ${pen} pen` : "a pen named after it"}. This one leads: only its agent starts, and it works in all of their worktrees.
                </div>
              </>
            )}
          </div>
        )}
        {asGroup && (
          <div className="text-[12px] text-muted">
            In no project: it shows on this group's board, and its agent breaks the work into tasks in {projects?.map((p) => p.name).join(", ")} and follows
            them. It doesn't change the repositories itself.
          </div>
        )}
        {noProject && (
          <div className="text-[12px] text-muted">
            In no project: it shows on the {scratch?.name} board{hostCount > 1 ? ` and runs on ${host?.name}` : ""}. Its agent works in the task's own folder,
            with no repository, and can look across the board and create and start tasks.
          </div>
        )}
        {taskType === "scratch" && inProject && (
          <div className="text-[12px] text-muted">
            Its agent works in the task's own folder and reads the repository without changing it, and can look across the board and create and start tasks.
            There's no worktree, review or merge.
          </div>
        )}
        {labels.length > 0 && (
          <div className="text-[12px] text-muted">
            Besides its other work, its agent makes {labelList(labels)}, publishes {labels.length === 1 ? "it" : "each"} with docs and links it in the thread.
            {labels.includes("plan") && " It publishes the plan first, for you to agree on before it starts the work."}
          </div>
        )}
        {intoNote && <div className="text-[12px] text-muted">{intoNote}</div>}
        {fromNote && <div className="text-[12px] text-muted">{fromNote}</div>}
        {fanout && (
          <div className={clsx("text-[12px]", fanoutBlock ? "text-amber-300" : "text-muted")}>
            {fanoutBlock ??
              (many
                ? `Makes ${runs.length} ${noun}s from this prompt, one with each model${worktree ? ", each in its own worktree" : ""}${pending ? `, with ${pending.made.join(", ")}` : ", so you can compare what they do"}. Their cards say which is which.`
                : `Makes the ${noun} left from this prompt, with ${pending?.made.join(", ") ?? ""}${worktree ? ", in its own worktree" : ""}. Their cards say which is which.`)}
          </div>
        )}
        {modelsBlock && (
          <div className={clsx("text-[12px]", modelsLoading ? "text-muted" : "text-amber-300")}>
            {modelsBlock}
            {whenLoaded && " It's created once they're in."}
          </div>
        )}
        <ModalFooter className="space-y-3">
          {err && <div className="text-xs text-red-400">{err}</div>}
          <div className="-mx-4 flex items-center justify-end gap-2 border-t border-line px-4 pt-4">
            <span className="mr-auto flex min-w-0 items-center gap-3">
              <Toggle checked={addAnother} onChange={changeAddAnother} label="Add another" />
              {created && (
                <span className="truncate text-xs text-muted" title={created.title}>
                  Created {created.key}
                </span>
              )}
            </span>
            <Button type="button" variant="ghost" onClick={props.onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={busy || attach.uploading || !hasContent || !!submitBlock}>
              {many
                ? start && deps && dependsOn.length
                  ? `Create & queue ${runs.length}`
                  : start
                    ? `Create & start ${runs.length}`
                    : `Create ${runs.length} ${noun}s`
                : start && deps && dependsOn.length
                  ? "Create & queue"
                  : start
                    ? "Create & start"
                    : `Create ${noun}`}
              <span className="translate-y-px text-[11px] font-normal text-white/60 touch:hidden">{SUBMIT_KEYS}</span>
            </Button>
          </div>
        </ModalFooter>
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
