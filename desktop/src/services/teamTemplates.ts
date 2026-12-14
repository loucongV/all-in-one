export interface DraftMember {
  effort?: string
  model?: string
  key: string
  agent: string
  role: string
  roleDesc: string
  isLead: boolean
}

export interface TeamTemplate {
  id: string
  name: string
  members: DraftMember[]
}

const storageKey = (endpoint: string) => 'aio_team_templates_v1:' + endpoint

function validMember(m: DraftMember) {
  return m && typeof m.key === 'string' && typeof m.agent === 'string' && m.agent.length > 0
    && typeof m.role === 'string' && typeof m.roleDesc === 'string' && typeof m.isLead === 'boolean'
    && (m.model === undefined || typeof m.model === 'string')
    && (m.effort === undefined || typeof m.effort === 'string')
}

export function readTemplates(endpoint: string): TeamTemplate[] {
  const data = JSON.parse(localStorage.getItem(storageKey(endpoint)) ?? '[]')
  if (!Array.isArray(data) || !data.every((t) => t && typeof t.id === 'string' && typeof t.name === 'string'
    && Array.isArray(t.members) && t.members.length > 0 && t.members.every(validMember))) {
    throw new Error('模板格式错误')
  }
  return data
}

export function saveTemplates(endpoint: string, templates: TeamTemplate[]) {
  localStorage.setItem(storageKey(endpoint), JSON.stringify(templates))
}
