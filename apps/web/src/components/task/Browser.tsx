import type { HostTask as Task } from "@huntaway/client"
import { clsx } from "clsx"
import { Globe } from "lucide-react"
import { useBoard } from "../../state/board"
import { IconButton } from "../ui"
import { BrowserStream } from "./BrowserStream"
import { BrowserWebview, paneDebugger } from "./BrowserWebview"

export function BrowserButton({ open, onClick }: { open: boolean; onClick: () => void }) {
  return (
    <IconButton
      title={open ? "Close the browser" : "The task's browser, beside the thread"}
      aria-pressed={open}
      className={clsx("border border-line bg-panel", open && "bg-raised! text-fg")}
      onClick={onClick}
    >
      <Globe size={14} />
    </IconButton>
  )
}

export function BrowserPane({ task, visible, onClose }: { task: Task; visible: boolean; onClose: () => void }) {
  const local = useBoard((s) => s.localHostId)
  if (paneDebugger() !== null && task.host_id === local) return <BrowserWebview task={task} onClose={onClose} />
  return visible ? <BrowserStream task={task} onClose={onClose} /> : null
}

export { useBrowserShare } from "./BrowserBar"
