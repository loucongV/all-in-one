import type { AgentModelCatalog, DaemonClient } from './daemon'

interface CatalogSnapshot {
  catalog?: AgentModelCatalog
  error?: string
}

export const emptyCatalog: CatalogSnapshot = {}

class ModelCatalogEntry {
  private snapshot = emptyCatalog
  private listeners = new Set<() => void>()
  private expires = 0
  private loading = false

  constructor(private client: DaemonClient, private agent: string) {}

  getSnapshot = () => this.snapshot

  subscribe = (listener: () => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  private publish(snapshot: CatalogSnapshot) {
    this.snapshot = snapshot
    for (const listener of this.listeners) listener()
  }

  async load(retry = false) {
    if (this.loading || (!retry && this.expires > Date.now())) return
    this.loading = true
    if (this.snapshot.error) this.publish({ catalog: this.snapshot.catalog })
    try {
      let catalog = await this.client.listAgentModels(this.agent, retry)
      if (catalog.stale && !retry) {
        this.publish({ catalog })
        catalog = await this.client.listAgentModels(this.agent, true)
      }
      this.publish({ catalog })
      this.expires = Date.now() + (catalog.stale || !catalog.models.length ? 30_000 : 300_000)
    } catch (error) {
      this.publish({
        catalog: this.snapshot.catalog,
        error: error instanceof Error ? error.message : '模型列表加载失败',
      })
      this.expires = Date.now() + 30_000
    } finally {
      this.loading = false
    }
  }
}

const catalogs = new WeakMap<DaemonClient, Map<string, ModelCatalogEntry>>()

export function modelCatalogEntry(client: DaemonClient, agent: string) {
  let cache = catalogs.get(client)
  if (!cache) {
    cache = new Map()
    catalogs.set(client, cache)
  }
  let entry = cache.get(agent)
  if (!entry) {
    entry = new ModelCatalogEntry(client, agent)
    cache.set(agent, entry)
  }
  return entry
}
