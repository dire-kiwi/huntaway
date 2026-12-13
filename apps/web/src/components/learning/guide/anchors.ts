import { fileRefText, type GuideComment } from "@huntaway/contracts"

export const squash = (text: string): string => text.replace(/\s+/g, "")

export interface Block {
  readonly text: string
  readonly file: string | null
}

type Anchored = Pick<GuideComment, "quote" | "anchor">

export function blockOf(blocks: ReadonlyArray<Block>, comment: Anchored): number | null {
  const file = comment.anchor.file
  if (file !== undefined) {
    const at = blocks.findIndex((b) => b.file === fileRefText(file))
    return at < 0 ? null : at
  }
  const quote = squash(comment.quote)
  if (quote === "") return null
  const texts = blocks.map((b) => (b.file === null ? squash(b.text) : ""))
  const before = squash(comment.anchor.before ?? "")
  const exact = before === "" ? -1 : texts.findIndex((t) => t.includes(before + quote))
  const at = exact >= 0 ? exact : texts.findIndex((t) => t.includes(quote))
  return at < 0 ? null : at
}

export function place<C extends Anchored>(
  blocks: ReadonlyArray<Block>,
  comments: ReadonlyArray<C>,
): { readonly byBlock: ReadonlyMap<number, ReadonlyArray<C>>; readonly rest: ReadonlyArray<C> } {
  const byBlock = new Map<number, Array<C>>()
  const rest: Array<C> = []
  for (const comment of comments) {
    const at = blockOf(blocks, comment)
    if (at === null) rest.push(comment)
    else byBlock.set(at, [...(byBlock.get(at) ?? []), comment])
  }
  return { byBlock, rest }
}

export function find(text: string, quote: string, before = ""): { readonly start: number; readonly end: number } | null {
  const wanted = squash(quote)
  if (wanted === "") return null
  const places: Array<number> = []
  let squashed = ""
  for (let i = 0; i < text.length; i++) {
    const ch = text.charAt(i)
    if (/\s/.test(ch)) continue
    places.push(i)
    squashed += ch
  }
  const lead = squash(before)
  const exact = lead === "" ? -1 : squashed.indexOf(lead + wanted)
  const at = exact >= 0 ? exact + lead.length : squashed.indexOf(wanted)
  const first = places[at]
  const last = places[at + wanted.length - 1]
  return at < 0 || first === undefined || last === undefined ? null : { start: first, end: last + 1 }
}

export function rangeIn(root: Element, quote: string, before = ""): Range | null {
  const nodes: Array<{ readonly node: Text; readonly at: number }> = []
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  let at = 0
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    if (!(node instanceof Text)) continue
    nodes.push({ node, at })
    at += node.data.length
  }
  const found = find(nodes.map((n) => n.node.data).join(""), quote, before)
  if (found === null) return null
  const start = nodes.findLast((n) => n.at <= found.start)
  const end = nodes.findLast((n) => n.at < found.end)
  if (start === undefined || end === undefined) return null
  const range = document.createRange()
  range.setStart(start.node, found.start - start.at)
  range.setEnd(end.node, found.end - end.at)
  return range
}

export function selected(block: Element, selection: Range): { readonly quote: string; readonly before: string } | null {
  if (!block.contains(selection.startContainer)) return null
  const within = selection.cloneRange()
  if (!block.contains(within.endContainer)) within.setEnd(block, block.childNodes.length)
  const quote = within.toString().trim()
  if (quote === "") return null
  const lead = document.createRange()
  lead.setStart(block, 0)
  lead.setEnd(within.startContainer, within.startOffset)
  return { quote, before: lead.toString().slice(-60) }
}
