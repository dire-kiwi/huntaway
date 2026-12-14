import { Context, Effect, Layer, Queue, Schema, Stream } from "effect"
import type { PlatformError } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"

const HELPER = `import os,pty,sys,fcntl,termios,struct,select,signal
cols,rows,argv=int(sys.argv[1]),int(sys.argv[2]),sys.argv[3:]
ws=lambda c,r:fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",max(r,1),max(c,1),0,0))
gr,gw=os.pipe()
pid,fd=pty.fork()
if pid==0:
 try: os.close(gw);os.read(gr,1);os.close(gr);os.execvp(argv[0],argv)
 except Exception as e: sys.stderr.write("starting terminal process: %s\\n"%e)
 os._exit(127)
signal.signal(signal.SIGTERM,lambda *a:(os.close(fd),os._exit(0)))
ws(cols,rows);os.close(gr);os.close(gw)
def wr(f,d):
 while d: d=d[os.write(f,d):]
ins,ctl=[fd,0,3],b""
while True:
 r=select.select(ins,[],[])[0]
 if fd in r:
  try: d=os.read(fd,32768)
  except OSError: d=b""
  if not d: break
  wr(1,d)
 if 0 in r:
  d=os.read(0,32768)
  if not d: break
  try: wr(fd,d)
  except OSError: break
 if 3 in r:
  d=os.read(3,4096)
  if not d: ins.remove(3)
  ctl+=d
  while b"\\n" in ctl:
   line,ctl=ctl.split(b"\\n",1)
   try: ws(*map(int,line.split()));os.kill(pid,signal.SIGWINCH)
   except Exception: pass
os.close(fd)
try: os.waitpid(pid,0)
except OSError: pass`

export class PtyFailed extends Schema.TaggedError<PtyFailed, { readonly brand: unique symbol }>()("PtyFailed", { reason: Schema.String }) {}
export type PtyProcess = {
  readonly output: Stream.Stream<Uint8Array, PtyFailed>
  readonly write: (data: Uint8Array) => Effect.Effect<void>
  readonly resize: (cols: number, rows: number) => Effect.Effect<void>
  readonly exited: Effect.Effect<void>
}
const failed = (e: PlatformError.PlatformError) => new PtyFailed({ reason: e.message })
const encoder = new TextEncoder()

export class Pty extends Context.Service<Pty>()("huntaway-server/terminal/Pty", {
  make: Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const spawn = Effect.fn("Pty.spawn")(function* (
      command: string,
      args: ReadonlyArray<string>,
      options: { readonly env: Readonly<Record<string, string | undefined>>; readonly cols: number; readonly rows: number },
    ) {
      const input = yield* Queue.unbounded<Uint8Array>()
      const control = yield* Queue.unbounded<Uint8Array>()
      const handle = yield* spawner
        .spawn(
          ChildProcess.make("python3", ["-I", "-c", HELPER, String(options.cols), String(options.rows), command, ...args], {
            env: options.env,
            extendEnv: true,
            stdin: Stream.fromQueue(input),
            additionalFds: { fd3: { type: "input", stream: Stream.fromQueue(control) } },
          }),
        )
        .pipe(Effect.mapError(failed))
      yield* handle.stderr.pipe(
        Stream.decodeText(),
        Stream.splitLines,
        Stream.runForEach((line) => (line.trim() === "" ? Effect.void : Effect.logWarning(`terminal: ${line.trim()}`))),
        Effect.ignore,
        Effect.forkScoped,
      )
      return {
        output: handle.stdout.pipe(Stream.mapError(failed)),
        write: (data: Uint8Array) => Effect.asVoid(Queue.offer(input, data)),
        resize: (cols: number, rows: number) => Effect.asVoid(Queue.offer(control, encoder.encode(`${Math.max(cols, 1)} ${Math.max(rows, 1)}\n`))),
        exited: Effect.ignore(handle.exitCode),
      } satisfies PtyProcess
    })
    return { spawn }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
