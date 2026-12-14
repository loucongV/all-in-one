import type { AgentModelCatalog } from '../services/daemon'

type Level = { value: string; model: string; effort: string }

export interface ModelChoice {
  value: string
  label: string
  initial: Level
  levels: Level[]
}

// These CLIs encode the effort in the executable model ID. Keep the original
// ID on every level so that old selections and flags such as Fast round-trip.
function variantOf(agent: string, id: string, label: string) {
  if (agent !== 'agy' && agent !== 'cursor') return
  const match = /^(.*)-(none|minimal|low|medium|high|xhigh|max|ultra)((?:-(?:fast|thinking))*)$/i.exec(id)
  if (!match) return
  const [, name, level, suffix] = match
  if (agent === 'agy' && !label.toLowerCase().endsWith('('+level.toLowerCase()+')')) return
  const familyLabel = agent === 'agy'
    ? label.replace(/\s*\([^()]+\)$/, '')
    : label.replace(/\s+(?:Extra High|XHigh|Minimal|Low|Medium|High|Max|Ultra|None)\b/i, '')
  return { base: name + suffix, label: familyLabel, level: level.toLowerCase() }
}

const levelsInOrder = ['', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']

export function modelChoices(agent: string, catalog: AgentModelCatalog): ModelChoice[] {
  const families = new Map<string, { id: string; label: string; level: string }[]>()
  const entries = catalog.models.map((id) => {
    const label = catalog.labels?.[id] || id
    const variant = variantOf(agent, id, label)
    if (variant) {
      const members = families.get(variant.base) ?? []
      members.push({ id, label: variant.label, level: variant.level })
      families.set(variant.base, members)
    }
    return { id, label, base: variant?.base ?? id }
  })
  const available = new Set(catalog.models)
  const added = new Set<string>()
  const choices: ModelChoice[] = []
  for (const { id, label, base } of entries) {
    const variants = families.get(base)
    if (variants && (variants.length > 1 || available.has(base))
      && new Set(variants.map((v) => v.level)).size === variants.length) {
      if (added.has(base)) continue
      added.add(base)
      const levels = variants.map((v) => ({ value: v.level, model: v.id, effort: '' }))
      if (available.has(base)) levels.unshift({ value: '', model: base, effort: '' })
      const initial = levels[0]
      levels.sort((a, b) => levelsInOrder.indexOf(a.value) - levelsInOrder.indexOf(b.value))
      choices.push({ value: base, label: catalog.labels?.[base] || variants[0].label, initial, levels })
    } else {
      const levels = (catalog.efforts?.[id] ?? []).map((effort) => ({ value: effort, model: id, effort }))
      const native = { value: '', model: id, effort: '' }
      const recommended = levels.find((l) => l.effort === catalog.default_efforts?.[id])
      if (levels.length) levels.unshift(native)
      choices.push({ value: id, label, initial: recommended ?? native, levels })
    }
  }
  return choices
}
