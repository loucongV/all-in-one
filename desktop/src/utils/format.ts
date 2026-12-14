import type { Run } from '../types'

export function isWaitingForAnswer(run: Run): boolean {
  return run.status === 'waiting_input' && run.status_detail === 'approval:user_input'
}

export const ROLE_LABELS: Record<string, string> = {
  lead: '架构',
  backend: '开发',
  qa: 'QA',
  fixer: '排障',
}

export const ROLE_PRESETS: Array<{ role: string; desc: string }> = [
  { role: '产品', desc: '负责需求梳理、方案拆解、竞品分析与验收标准' },
  { role: '架构', desc: '负责技术方案设计、模块边界、代码评审与风险把关' },
  { role: '开发', desc: '负责按方案编写与修改代码、单元测试与问题修复' },
  { role: '前端', desc: '负责交互界面设计、组件实现与样式体验优化' },
  { role: 'QA', desc: '负责测试用例设计、边界验证、回归检查与 Bug 定位' },
  { role: '排障', desc: '负责日志排查、根因定位与最小修复' },
]

export function formatRole(role?: string): string {
  if (!role) return ''
  return ROLE_LABELS[role.toLowerCase()] ?? role
}

export function runLabel(r: Run): string {
  return r.role ? `${formatRole(r.role)} · ${r.agent}` : r.agent
}

export function formatTime(iso?: string): string {
  if (!iso) return ''
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ''
  return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
}

export function formatTokens(n?: number): string {
  if (!n || n <= 0) return '0'
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`
  if (n >= 10_000) return `${Math.round(n / 1_000)}k`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`
  return String(n)
}

export function formatDuration(ms?: number): string {
  if (!ms || ms <= 0) return ''
  if (ms < 1000) return `${ms}ms`
  const sec = ms / 1000
  if (sec < 60) return `${sec.toFixed(1)}s`
  const m = Math.floor(sec / 60)
  const s = Math.round(sec % 60)
  return `${m}m${s}s`
}
