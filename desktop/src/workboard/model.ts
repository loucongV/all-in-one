export interface Change {
  at: string
  task?: string
  message?: string
  text: string
}
export interface Entry {
  id: string
  kind: string
  title: string
  detail: string
  projects: string[]
  status: string
  priority: string
  version: string
  links?: string[]
  history: Change[]
}
export interface Profile {
  policy: string
  agent: string
  check: string
  start: string
  depends?: string[]
}
export interface Item {
  id: string
  title: string
  project: string
  task: string
  entry?: string
  message: string
  status: string
  policy: string
  workflow: string
  root: string
  result: string
  updated: string
  history: Change[]
  repos: { path: string; branch: string; files?: string[]; commit?: string; pushed?: boolean }[] | null
}
interface Consultation {
  id: string
  topic: string
  mode: string
  task: string
  projects: string[]
  updated: string
  status: string
  replies: { project: string; agent: string; text: string; round: number; error?: boolean }[]
}
export interface Board {
  revision: number
  entries: Entry[]
  items: Item[]
  profiles: Record<string, Profile>
  inquiries: Consultation[]
  services: Record<string, string>
}
export type Mutate = (
  data: {
    action: string
    id?: string
    entry?: Entry
    text?: string
    mode?: string
    policy?: string
    projects?: string[]
    profile?: Profile
  },
  onSuccess?: () => void,
) => Promise<void>

export const workflows: Record<string, string> = {
  develop: '快速开发',
  standard: '开发并评审',
  bugfix: '修复缺陷',
  refactor: '重构',
}

export function selectOptions(values: Record<string, string>) {
  return Object.entries(values).map(([value, label]) => ({ value, label }))
}

export const policies: Record<string, string> = {
  auto: '验证后推送',
  accept: '我验收后推送',
  commit: '仅本地提交',
  local: '仅修改代码',
}
export const kinds: Record<string, string> = {
  feature: '功能',
  bug: '缺陷',
  improvement: '优化',
  debt: '技术债',
  decision: '决策',
  knowledge: '知识',
}
export const states: Record<string, string> = {
  candidate: '待整理',
  backlog: '待规划',
  planned: '已规划',
  building: '开发中',
  acceptance: '待验收',
  delivered: '已交付',
  released: '已发布',
  paused: '暂缓',
  discarded: '已放弃',
  merged: '已合并',
  confirmed: '已确认',
}
export const progress: Record<string, string> = {
  ...states,
  checking: '验证中',
  delivering: '交付中',
  blocked: '需处理',
  committed: '已提交',
  local: '仅本地',
  closed: '已结束',
  running: '咨询中',
  queued: '排队中',
  answered: '已回复',
  interrupted: '已中断',
  incomplete: '未完成',
}
export const modes: Record<string, string> = {
  consult: '项目咨询',
  discuss: '两轮讨论',
  review: '影响评审',
  plan: '版本规划',
}
export const blank: Entry = {
  id: '',
  title: '',
  detail: '',
  projects: [],
  status: 'backlog',
  version: '',
  priority: '',
  kind: 'feature',
  history: [],
}
export const emptyProfile: Profile = { agent: '', check: '', start: '', policy: '' }
