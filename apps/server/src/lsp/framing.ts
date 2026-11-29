// The Language Server Protocol's framing over a server's stdio: each JSON-RPC message after a header that gives its
// length in bytes (`Content-Length: 123\r\n\r\n`). A language server's socket carries one message to a text frame, so
// what the server writes is cut into messages here, and what the board writes it is given its header. Pure.

const encoder = new TextEncoder()
const decoder = new TextDecoder()

/** The most one message may hold (the socket's own limit): a header that says more ends the stream. */
export const MAX_FRAME = 16 * 1024 * 1024

/** A message as a language server reads it on its stdin. */
export const frame = (message: string): Uint8Array => {
  const body = encoder.encode(message)
  const head = encoder.encode(`Content-Length: ${body.length}\r\n\r\n`)
  const out = new Uint8Array(head.length + body.length)
  out.set(head)
  out.set(body, head.length)
  return out
}

/** What has been read of a server's output and not yet cut into messages. */
export interface Unframed {
  readonly rest: Uint8Array
  /** The stream can't be read any more (a header without a length, or one too long): nothing more comes of it. */
  readonly broken: boolean
}

export const UNFRAMED: Unframed = { rest: new Uint8Array(0), broken: false }

const SEPARATOR = [13, 10, 13, 10]

const headerEnd = (bytes: Uint8Array): number => {
  for (let i = 0; i + 3 < bytes.length; i++) {
    if (bytes[i] === SEPARATOR[0] && bytes[i + 1] === SEPARATOR[1] && bytes[i + 2] === SEPARATOR[2] && bytes[i + 3] === SEPARATOR[3]) return i
  }
  return -1
}

/** `chunk` added to what was left: the whole messages there are now, and what's left after them. */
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
    const start = end + SEPARATOR.length
    if (rest.length < start + size) return [{ rest, broken: false }, messages]
    messages.push(decoder.decode(rest.subarray(start, start + size)))
    rest = rest.slice(start + size)
  }
}
