// HE-60: which host answers a plugin's page. A plugin keeps its data per host, keyed by profile, and its paths name the
// profile first (`/docs/<profile id>/d/<slug>/…`, `/notes/<profile id>`): such a page is that profile's host's. Through
// a hub the page's own host is the hub, which has no such profile, so the docs plugin there said "no profile …".
// Here (HE-99) for the web board and the phone app both.

/**
 * The host for the plugin page at `path`: the host of the profile its first segment names (the page's own host first,
 * where two have one id), else the page's own. null while it can't be told yet: the board isn't loaded and no host has
 * shown a profile of that id.
 */
export function pluginHost(
  b: { readonly loaded: boolean; readonly localHostId: string | null; readonly profiles: ReadonlyArray<{ readonly id: string; readonly host_id: string }> },
  path: string,
): string | null {
  const first = path.split("/")[0] ?? ""
  if (first !== "") {
    const of = b.profiles.filter((p) => p.id === first)
    const at = of.find((p) => p.host_id === b.localHostId) ?? of[0]
    if (at !== undefined) return at.host_id
    if (!b.loaded) return null
  }
  return b.localHostId
}

// HE-139: a plugin's page can list what the plugin holds on every host (the docs plugin's documents, from each host the
// board shows): its frame is told the hosts the plugin runs on (`huntaway.hosts()`), with their profiles, and may call
// the plugin on any of them (`huntaway.call(method, payload, { host })`).

/** A host a plugin's frame may call the plugin on, as the frame is told of it. */
export interface PluginPeer {
  readonly id: string
  readonly name: string
  /** The frame's own host (the one its page came from). */
  readonly self: boolean
  /** Its profiles: a plugin keys its data by profile id, and hosts match profiles by name. */
  readonly profiles: ReadonlyArray<{ readonly id: string; readonly name: string }>
}

/**
 * The hosts a frame of a plugin on `self` may call it on (pure): `self` first, then the board's other connected hosts
 * the plugin runs on (`runs`), in the board's order.
 */
export function pluginPeers(
  b: {
    readonly hosts: ReadonlyArray<{ readonly id: string; readonly name: string; readonly connected: boolean }>
    readonly profiles: ReadonlyArray<{ readonly id: string; readonly name: string; readonly host_id: string }>
  },
  self: string,
  runs: (host: string) => boolean,
): ReadonlyArray<PluginPeer> {
  const peer = (id: string, name: string): PluginPeer => ({
    id,
    name,
    self: id === self,
    profiles: b.profiles.filter((p) => p.host_id === id).map((p) => ({ id: p.id, name: p.name })),
  })
  const own = b.hosts.find((h) => h.id === self)
  const others = b.hosts.filter((h) => h.id !== self && h.connected && runs(h.id))
  return [peer(self, own?.name ?? self), ...others.map((h) => peer(h.id, h.name))]
}
