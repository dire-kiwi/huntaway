const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const MAX_FRAME = 16 * 1024 * 1024

export const frame = (message: string): Uint8Array => {
  const body = encoder.encode(message)
  const head = encoder.encode(`Content-Length: ${body.length}\r\n\r\n`)
  const out = new Uint8Array(head.length + body.length)
  out.set(head)
  out.set(body, head.length)
  return out
}

export interface Unframed {
  readonly rest: Uint8Array
  readonly broken: boolean
}

export const UNFRAMED: Unframed = { rest: new Uint8Array(0), broken: false }

const headerEnd = (b: Uint8Array): number => {
  for (let i = 0; i + 3 < b.length; i++) if (b[i] === 13 && b[i + 1] === 10 && b[i + 2] === 13 && b[i + 3] === 10) return i
  return -1
}

export const unframe = (state: Unframed, chunk: Uint8Array): readonly [Unframed, ReadonlyArray<string>] => {
  if (state.broken) return [state, []]
  let rest = new Uint8Array(state.rest.length + chunk.length)
  rest.set(state.rest)
  rest.set(chunk, state.rest.length)
  const messages: Array<string> = []
  for (;;) {
    const end = headerEnd(rest)
    if (end < 0) return [{ rest, broken: rest.length > 8192 }, messages]
    const length = /^content-length:\s*(\d+)\s*$/im.exec(decoder.decode(rest.subarray(0, end)))?.[1]
    const size = length === undefined ? Number.NaN : Number.parseInt(length, 10)
    if (!Number.isSafeInteger(size) || size > MAX_FRAME) return [{ rest: new Uint8Array(0), broken: true }, messages]
    const start = end + 4
    if (rest.length < start + size) return [{ rest, broken: false }, messages]
    messages.push(decoder.decode(rest.subarray(start, start + size)))
    rest = rest.slice(start + size)
  }
}
