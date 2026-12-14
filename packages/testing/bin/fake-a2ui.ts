import { isObject, parse } from "./lib.ts"

export const FAKE_A2UI_FORM = [
  "Here's a form:",
  "<a2ui>",
  'surface("fake-form")',
  '$/form/title = "A title"',
  'save = Button(Text("Save"), variant="primary", action=Event("save", {title: $/form/title}))',
  'skip = Button(Text("Skip"), action=Event("skip"))',
  'root = Card(Column([Text("**Name the task**"), TextField("Title", $/form/title), Row([save, skip])]))',
  "</a2ui>",
  "Pick one.",
].join("\n")

export const FAKE_A2UI_CHOICE = [
  "Which way?",
  "<a2ui>",
  'surface("fake-choice")',
  'root = Choice("Which approach should I take?", [{label: "Small change", value: "small"}, {label: "Rewrite", value: "rewrite"}], event="approach")',
  "</a2ui>",
].join("\n")

export const FAKE_A2UI_MODAL = [
  "Open it:",
  "<a2ui>",
  'surface("fake-modal")',
  '$/note = ""',
  'open = Button(Text("Details"), action=Event("open"))',
  'save = Button(Text("Save note"), variant="primary", action=Event("note", {note: $/note}))',
  'root = Modal(open, Column([TextField("Note", $/note), save]))',
  "</a2ui>",
].join("\n")

export const fakeA2uiReply = (text: string): string =>
  text.includes("fake-a2ui-choice") ? FAKE_A2UI_CHOICE : text.includes("fake-a2ui-modal") ? FAKE_A2UI_MODAL : FAKE_A2UI_FORM

export const fakeA2uiDone = (action: string): string => {
  const raw = parse(action)
  const parsed = isObject(raw) ? raw : {}
  const surface = typeof parsed.surfaceId === "string" ? parsed.surfaceId : "fake-form"
  const said = JSON.stringify({ name: parsed.name, context: parsed.context }).replaceAll("\\", "\\\\").replaceAll('"', '\\"')
  return ["Done.", "<a2ui>", `surface(${JSON.stringify(surface)}, update=true)`, `root = Card(Text("Got ${said}"))`, "</a2ui>"].join("\n")
}
