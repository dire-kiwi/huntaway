// HE-137: where on a guide's page a question is (docs/plan/16-learning.md, "Questions on the guide"). A question keeps
// the passage it was asked about as text, with the words just before it; the page it's on can be published again with
// other words around it, so the passage is looked for each time the page is drawn: in the block that has it after
// those words, else the first block that has it at all. Text is compared without its white space, which a page's
// source and what a browser selects from it don't share.
import { fileRefText, type GuideComment } from "@huntaway/contracts"

/** Text without its white space: what a passage is compared by. */
export const squash = (text: string): string => text.replace(/\s+/g, "")

/** A top-level block of a page, as it's read for placing questions: its text, and the file its editor is on, if it's one. */
export interface Block {
  readonly text: string
  readonly file: string | null
}

type Anchored = Pick<GuideComment, "quote" | "anchor">

/**
 * The block a question is shown under: its editor's, for one asked in an editor (the first on that file); else the
 * block with its passage after the words that came before it, else the first with its passage. Null when the page has
 * it nowhere any more (or it was asked of the page as a whole).
 */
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

/** Each block's questions, in the order asked, and those the page has no place for. */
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

/**
 * Where a passage is in a text: the start and end (in the text's own characters) of the first place its squashed form
 * is found, after `before` when that's found too. Null when it isn't there.
 */
export function find(text: string, quote: string, before = ""): { readonly start: number; readonly end: number } | null {
  const wanted = squash(quote)
  if (wanted === "") return null
  // Each squashed character's place in the text.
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

/** The text nodes under `root`, with where each starts in the text of them all. */
function textNodes(root: Node): ReadonlyArray<{ readonly node: Text; readonly at: number }> {
  const out: Array<{ readonly node: Text; readonly at: number }> = []
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  let at = 0
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    if (!(node instanceof Text)) continue
    out.push({ node, at })
    at += node.data.length
  }
  return out
}

/** The range of a passage in an element's text, if it's there. */
export function rangeIn(root: Element, quote: string, before = ""): Range | null {
  const nodes = textNodes(root)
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

/** How much of what comes before a passage is kept with it. */
const BEFORE = 60

/** What a selection in a block asks about: the passage selected (as much of it as is in the block), and the words just before it. */
export function selected(block: Element, selection: Range): { readonly quote: string; readonly before: string } | null {
  if (!block.contains(selection.startContainer)) return null
  const within = selection.cloneRange()
  if (!block.contains(within.endContainer)) within.setEnd(block, block.childNodes.length)
  const quote = within.toString().trim()
  if (quote === "") return null
  const lead = document.createRange()
  lead.setStart(block, 0)
  lead.setEnd(within.startContainer, within.startOffset)
  return { quote, before: lead.toString().slice(-BEFORE) }
}
