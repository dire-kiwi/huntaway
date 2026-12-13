import { assert, describe, it } from "@effect/vitest"
import { checkTarget, sshArgs } from "./Ssh.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)

describe("an SSH target", () => {
  it("is never an option", () => {
    const refused = checkTarget("-oProxyCommand=touch /tmp/x@y")
    assert.isTrue(typeof refused !== "string" && refused.reason.includes("can't start with -"))
    assert.throws(() => sshArgs("/d", { target: "-oProxyCommand=x@y", ssh_port: 22, remote_port: 7879 }, []), /starts with -/)
    eq(sshArgs("/d", { target: "me@box", ssh_port: 22, remote_port: 7879 }, ["true"]).slice(-2), ["me@box", "true"])
  })
  it("is user@host, trimmed", () => {
    eq([checkTarget("  me@box "), typeof checkTarget("box") === "string", typeof checkTarget("me@box; rm") === "string"], ["me@box", false, false])
  })
  it("is reached with the hub's own key and known hosts, in batch mode, on its port", () => {
    const opts = [
      "IdentitiesOnly=yes",
      "BatchMode=yes",
      "ConnectTimeout=10",
      "ServerAliveInterval=15",
      "ServerAliveCountMax=3",
      "UserKnownHostsFile=/data/ssh/known_hosts",
      "StrictHostKeyChecking=accept-new",
    ]
    eq(sshArgs("/data/ssh", { target: "me@box", ssh_port: 2222, remote_port: 7879 }, ["link"]), [
      "-i",
      "/data/ssh/id_ed25519",
      ...opts.flatMap((o) => ["-o", o]),
      "-p",
      "2222",
      "me@box",
      "link",
    ])
  })
})
