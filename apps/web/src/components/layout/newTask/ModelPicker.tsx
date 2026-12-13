import { useState } from "react"
import { Input, Select } from "../../ui"

export const pickerClass = "h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px] text-fg outline-none"

export function ModelPicker({
  value,
  onChange,
  inherited,
  options,
  placeholder = "model id, e.g. claude-opus-5-5",
  commitOnBlur = false,
  className = pickerClass,
  title = "Model",
  defaultLabel = "Default model",
}: {
  value: string
  onChange: (v: string) => void
  inherited?: string | null | undefined
  options: { id: string; label: string }[]
  placeholder?: string | undefined
  commitOnBlur?: boolean | undefined
  className?: string | undefined
  title?: string | undefined
  defaultLabel?: string | undefined
}) {
  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState("")
  if (editing) {
    return (
      <Input
        autoFocus
        aria-label={title}
        value={commitOnBlur ? draft : value}
        placeholder={placeholder}
        className="h-7 w-52 font-mono text-[12px]"
        onChange={(e) => (commitOnBlur ? setDraft(e.target.value) : onChange(e.target.value.trim()))}
        onBlur={() => {
          setEditing(false)
          if (commitOnBlur) {
            const v = draft.trim()
            if (v !== value) onChange(v)
          }
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
            e.preventDefault()
            e.currentTarget.blur()
          }
        }}
      />
    )
  }
  return (
    <Select
      className={className}
      title={title}
      value={value}
      onChange={(v) => {
        if (v === "__custom") {
          setDraft(value)
          setEditing(true)
        } else {
          onChange(v)
        }
      }}
    >
      <option value="">{inherited ? `${defaultLabel} (${inherited})` : defaultLabel}</option>
      {options.map((m) => (
        <option key={m.id} value={m.id}>
          {m.label}
        </option>
      ))}
      {value && !options.some((m) => m.id === value) && <option value={value}>{value}</option>}
      <option value="__custom">Specific model…</option>
    </Select>
  )
}
