// HE-141: every primitive of components/ui in its states, on one page, for comparing with huntaway-widgets' gallery
// (rust/widgets/src/gallery.rs), which lays out the GPUI ones the same, to the pixel: change one and change the other.
// Dev-only: gallery.html is served by `vp dev` and is not in the production build (only index.html is). The pieces
// that take a task (`RunState`, `ResolutionBadge`, `ChecksMark`, `PreviewDot`'s polling) are drawn with their markup.
import { Ban, Bell, CheckCircle2, CircleSlash, CircleX, Copy, Hourglass, Loader2, MonitorPlay, Plus, Settings, Trash2, X } from "lucide-react"
import { useEffect, useRef, useState, type ReactNode } from "react"
import { AsanaIcon } from "../components/task/ExternalLinks"
import { GithubMark } from "../components/settings/GithubRepos"
import { AgentMark } from "../components/ui/AgentIcon"
import { BranchIcon, PrIcon } from "../components/ui/links"
import {
  Button,
  ContextMenu,
  ErrorBox,
  Field,
  Help,
  IconButton,
  Input,
  Kbd,
  Modal,
  ModalFooter,
  NotYet,
  OpenLinkBar,
  RunningDot,
  Select,
  StatusBar,
  StatusIcon,
  Textarea,
  Toggle,
  ToggleField,
} from "../components/ui"
import { ICONS } from "./icons"

/** What's open over the gallery: `?open=select|menu|modal`. */
export type Open = "select" | "menu" | "modal" | null

/** Where the gallery's context menu opens (gallery.rs's `MENU_AT`). */
const MENU_AT = { x: 1080, y: 120 }

function Section({ name, children }: { name: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-2">
      <div className="text-xs font-medium text-faint">{name}</div>
      {children}
    </div>
  )
}

function Buttons({ size, disabled }: { size?: "sm"; disabled?: boolean }) {
  return (
    <div className="flex items-center gap-2">
      <Button variant="primary" size={size} disabled={disabled}>
        Primary
      </Button>
      <Button size={size} disabled={disabled}>
        Secondary
      </Button>
      <Button variant="ghost" size={size} disabled={disabled}>
        Ghost
      </Button>
      <Button variant="danger" size={size} disabled={disabled}>
        Danger
      </Button>
    </div>
  )
}

const noop = () => {}

export function Gallery({ open }: { open: Open }) {
  const [model, setModel] = useState("sonnet")
  const [notifications, setNotifications] = useState(true)
  const [sounds, setSounds] = useState(false)
  const [autoMerge, setAutoMerge] = useState(true)
  const [showUsage, setShowUsage] = useState(true)
  const [restartWindow, setRestartWindow] = useState(false)
  const [menu, setMenu] = useState(open === "menu")
  const [modal, setModal] = useState(open === "modal")
  const root = useRef<HTMLDivElement>(null)

  // As a click would: the help kept open, then the select's list or the menu's submenu opened.
  useEffect(() => {
    const el = root.current
    if (!el) return
    el.querySelector<HTMLButtonElement>('[aria-label="Help: Worktrees"]')?.click()
    if (open === "select") el.querySelector<HTMLButtonElement>('[aria-label="Model"]')?.click()
    if (open === "menu") document.querySelector<HTMLButtonElement>('[role=menu] [aria-haspopup="menu"]')?.click()
  }, [open])

  return (
    <div ref={root} className="flex h-full flex-col gap-5 overflow-hidden bg-bg p-6">
      <div className="text-[15px] font-semibold">Primitives</div>
      <div className="flex items-start gap-8">
        <Section name="Buttons">
          <div className="flex flex-col gap-2">
            <div className="flex items-center gap-2">
              <Buttons />
              <Button variant="primary">
                <Plus size={14} /> New task
              </Button>
            </div>
            <Buttons size="sm" />
            <Buttons disabled />
          </div>
        </Section>
        <Section name="Icon buttons">
          <div className="flex items-center gap-2">
            <IconButton title="Close" aria-label="Close">
              <X size={15} />
            </IconButton>
            <IconButton title="Settings" aria-label="Settings">
              <Settings size={15} />
            </IconButton>
            <IconButton title="Delete" aria-label="Delete">
              <Trash2 size={15} />
            </IconButton>
            <IconButton title="Notifications" aria-label="Notifications" className="bg-white/5 text-fg">
              <Bell size={15} />
            </IconButton>
            <IconButton title="Copy" aria-label="Copy" disabled>
              <Copy size={15} />
            </IconButton>
          </div>
        </Section>
        <Section name="Keys">
          <div className="flex items-center gap-2">
            <Kbd>Ctrl+Enter</Kbd>
            <Kbd>Esc</Kbd>
            <Kbd>Shift+Tab</Kbd>
          </div>
        </Section>
        <Section name="Agents">
          <div className="flex items-center gap-3 text-muted">
            <AgentMark agent="claude" size={16} />
            <AgentMark agent="codex" size={16} />
            <AgentMark agent="acp" size={16} />
            <GithubMark size={16} />
            <AsanaIcon size={16} />
          </div>
        </Section>
      </div>
      <div className="flex items-start gap-8">
        <Section name="Fields">
          <div className="flex w-72 flex-col gap-3">
            <Field label="Name">
              <Input placeholder="A task's title" />
            </Field>
            <Field label="Branch" hint="Made from the title">
              <Input value="ia/he-141" readOnly />
            </Field>
            <Field label="Token" help="The token the server printed.">
              <Input placeholder="token" autoFocus={open === null} />
            </Field>
            <Field label="Brief">
              <Textarea className="block" placeholder="What should it do?" rows={3} />
            </Field>
          </div>
        </Section>
        <Section name="Switches">
          <div className="flex w-56 flex-col gap-3">
            <Toggle checked={notifications} onChange={setNotifications} label="Notifications" />
            <Toggle checked={sounds} onChange={setSounds} label="Sounds" />
            <ToggleField checked={autoMerge} onChange={setAutoMerge} label="Auto-merge" help="Merges once its checks pass." />
            <label className="flex items-center gap-2.5 text-[12.5px]">
              <input type="checkbox" className="accent-accent" checked={showUsage} onChange={(e) => setShowUsage(e.target.checked)} />
              Show usage
            </label>
            <label className="flex items-center gap-2.5 text-[12.5px]">
              <input type="checkbox" className="accent-accent" checked={restartWindow} onChange={(e) => setRestartWindow(e.target.checked)} />
              Restart 5h window
            </label>
          </div>
        </Section>
        <Section name="Select">
          <div className="w-56">
            <Select
              value={model}
              onChange={setModel}
              aria-label="Model"
              className="h-8 w-full rounded-md border border-line bg-panel px-2.5 text-[13px] text-fg"
            >
              <option value="opus">Opus</option>
              <option value="sonnet">Sonnet</option>
              <option value="haiku">Haiku</option>
              <option value="fable" disabled>
                Fable (not on this host)
              </option>
            </Select>
          </div>
        </Section>
        <Section name="Help">
          <div className="h-[150px] w-[360px]">
            <div className="flex items-center gap-1.5">
              <span className="text-xs font-medium text-muted">Worktrees</span>
              <Help label="Worktrees">
                <p>Each task works in a worktree of its own, on a branch named after it.</p>
                <p>
                  Run <code>huntaway token</code> to see it.
                </p>
              </Help>
            </div>
          </div>
        </Section>
      </div>
      <div className="flex items-start gap-8">
        <Section name="Status">
          <div className="flex flex-col gap-2">
            <div className="flex items-center gap-2">
              {(["backlog", "todo", "in_progress", "needs_attention", "in_review", "ready_for_merge", "done"] as const).map((s) => (
                <StatusIcon key={s} status={s} size={14} />
              ))}
            </div>
            <div className="flex items-center gap-2">
              <StatusBar counts={{ in_progress: 3, needs_attention: 1, in_review: 2, ready_for_merge: 1 }} />
            </div>
          </div>
        </Section>
        <Section name="Runs">
          <div className="flex flex-col gap-1.5 text-[11.5px]">
            <div className="flex items-center gap-3">
              <span className="flex items-center gap-1 text-st-progress">
                <RunningDot /> working
              </span>
              <span className="flex items-center gap-1 text-st-progress">
                <RunningDot /> merging
              </span>
              <span className="flex items-center gap-1 whitespace-nowrap text-muted">
                <Hourglass size={11} /> waiting
              </span>
              <span className="flex items-center gap-1 whitespace-nowrap text-muted">
                <MonitorPlay size={11} /> idle
              </span>
            </div>
            <div className="flex items-center gap-3">
              <span className="flex shrink-0 items-center gap-1 text-st-done">
                <CheckCircle2 size={11} /> Done
              </span>
              <span className="flex shrink-0 items-center gap-1 text-amber-300/80">
                <CircleSlash size={11} /> Not done
              </span>
              <span className="flex shrink-0 items-center gap-1 text-faint">
                <Ban size={11} /> Won&apos;t fix
              </span>
            </div>
          </div>
        </Section>
        <Section name="Links">
          <div className="flex items-center gap-3 text-[11.5px] text-faint">
            <a href="http://127.0.0.1:5173/" className="inline-flex shrink-0 items-center gap-1 hover:text-fg">
              <span className="inline-block h-2 w-2 rounded-full bg-emerald-400" />
              <span>preview</span>
            </a>
            <a href="http://127.0.0.1:5174/" className="inline-flex shrink-0 items-center gap-1 hover:text-fg">
              <span className="inline-block h-2 w-2 rounded-full bg-amber-400" />
            </a>
            <PrIcon url="https://github.com/dire-kiwi/huntaway/pull/141" label />
            <BranchIcon branch="ia/he-141" />
            <span className="inline-flex shrink-0 items-center text-red-400">
              <CircleX size={11} />
            </span>
          </div>
        </Section>
        <Section name="Loading">
          <div className="flex items-start gap-3">
            <div className="pt-1">
              <Loader2 size={13} className="animate-spin" />
            </div>
            <ErrorBox>Couldn&apos;t reach the server.</ErrorBox>
            <NotYet what="Analytics" />
          </div>
        </Section>
        <Section name="Scrolling">
          <div className="h-[96px] w-56 overflow-y-auto rounded-md border border-line">
            {[1, 2, 3, 4, 5, 6, 7, 8].map((n) => (
              <div key={n} className="px-3 py-1 text-[13px]">
                Row {n}
              </div>
            ))}
          </div>
        </Section>
      </div>
      <Section name="Link bar">
        <div className="w-[640px]">
          <OpenLinkBar what="page" url="https://example.com/a/long/path?with=query" onDone={noop} />
        </div>
      </Section>
      <Section name="Icons">
        <div className="flex flex-wrap gap-2 text-muted">
          {ICONS.map(([name, Icon]) => (
            <Icon key={name} size={16} />
          ))}
        </div>
      </Section>
      {menu && (
        <ContextMenu
          x={MENU_AT.x}
          y={MENU_AT.y}
          title="TES-12"
          onClose={() => setMenu(false)}
          items={[
            {
              label: "Move to",
              items: [{ label: "To do" }, { label: "In progress", checked: true }, { label: "In review" }, { label: "Done" }],
            },
            { label: "Copy link" },
            { label: "Rename" },
            { label: "Archive", divider: true },
            { label: "Delete", danger: true },
          ]}
        />
      )}
      {modal && (
        <Modal title="Delete TES-12?" onClose={() => setModal(false)} width="max-w-md">
          <div className="space-y-4 text-[13px]">
            <div className="space-y-3 text-muted">
              <p>The task, its thread and its worktree are deleted.</p>
              <p>This can&apos;t be undone.</p>
            </div>
            <ModalFooter className="space-y-3">
              <ErrorBox>The server refused: the task is running.</ErrorBox>
              <div className="flex justify-end gap-2">
                <Button type="button" variant="ghost" onClick={() => setModal(false)}>
                  Cancel
                </Button>
                <Button type="button" variant="danger">
                  Delete
                </Button>
              </div>
            </ModalFooter>
          </div>
        </Modal>
      )}
    </div>
  )
}
