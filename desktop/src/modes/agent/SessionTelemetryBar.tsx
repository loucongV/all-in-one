import { memo, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react'
import {
  ArrowUpRight,
  ChevronDown,
  ChevronUp,
  CircleAlert,
  ExternalLink,
  Globe,
  Loader2,
  Minimize2,
  RefreshCw,
  Search,
  Square,
  X,
} from 'lucide-react'
import { AgentAvatar, AgentBrandIcon, getAgentTone } from '../../components/AgentAvatar'
import type { DaemonClient } from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import type { AgentQuota, Run, RunningService } from '../../types'
import { formatRole, formatTokens as fmtTokens } from '../../utils/format'
import type { LiveRunState } from './LiveActivityTrace'
import { UsageTrendModal, UsageTrendPanel } from './UsageTrendPanel'

function fmtDurationCN(raw: string): string {
  return raw
    .trim()
    .replace(/(\d+)d/g, '$1天')
    .replace(/(\d+)h/g, '$1小时')
    .replace(/(\d+)m/g, '$1分')
    .replace(/(\d+)s/g, '$1秒')
}

function barColorForRemaining(remPct: number): string {
  if (remPct <= 15) return '#ff3b30' // Apple Red
  if (remPct <= 35) return '#ff9500' // Apple Orange
  return '#34c759' // Apple Green
}

function contextBarColor(pct: number): string {
  if (pct >= 80) return '#ff3b30'
  if (pct >= 60) return '#ff9500'
  return '#007aff'
}

function quotaTone(q?: AgentQuota): {
  dot: string
  bg: string
  border: string
  fg: string
  bar: string
} {
  if (!q) {
    return {
      dot: '#86868b',
      bg: 'transparent',
      border: 'var(--border-subtle)',
      fg: 'var(--text-muted)',
      bar: '#86868b',
    }
  }
  const rem = q.remaining_pct
  if (q.state === 'limited' || (typeof rem === 'number' && rem <= 15)) {
    return {
      dot: '#ff3b30',
      bg: 'rgba(255, 59, 48, 0.10)',
      border: 'rgba(255, 59, 48, 0.28)',
      fg: '#d70015',
      bar: '#ff3b30',
    }
  }
  if (q.state === 'low' || (typeof rem === 'number' && rem <= 30)) {
    return {
      dot: '#ff9500',
      bg: 'rgba(255, 149, 0, 0.11)',
      border: 'rgba(255, 149, 0, 0.30)',
      fg: '#b25000',
      bar: '#ff9500',
    }
  }
  return {
    dot: '#34c759',
    bg: 'rgba(52, 199, 89, 0.10)',
    border: 'rgba(52, 199, 89, 0.25)',
    fg: '#1b7f37',
    bar: '#34c759',
  }
}

const AGENT_DISPLAY_NAMES: Record<string, string> = {
  codex: 'Codex',
  agy: 'Antigravity',
  claude: 'Claude Code',
  cursor: 'Cursor',
  kimi: 'Kimi',
  opencode: 'OpenCode',
}

interface ParsedQuotaMeter {
  label: string
  remainingPct: number
  subtext?: string
}

interface ParsedQuotaMeta {
  label: string
  value: string
}

interface ParsedQuotaView {
  displayName: string
  badge: string
  meters: ParsedQuotaMeter[]
  metas: ParsedQuotaMeta[]
  fallbackNote?: string
}

/** Parse raw CLI quota detail strings into clean Apple-style structured meters & Chinese labels */
function parseQuotaView(q: AgentQuota): ParsedQuotaView {
  const key = q.agent.toLowerCase()
  const displayName = AGENT_DISPLAY_NAMES[key] ?? q.agent.toUpperCase()
  const lines = (q.detail || '')
    .split('\n')
    .map((l) => l.replace(/[\u2580-\u259F\u2500-\u257F]/g, '').trim())
    .filter(Boolean)

  const meters: ParsedQuotaMeter[] = []
  const metas: ParsedQuotaMeta[] = []
  let resetHint = ''

  for (const ln of lines) {
    // 1. AGY lines: "Gemini 7d: 10% 剩 (刷新 1d1h35m)" / "Claude/GPT 5h: 100% 剩"
    const agyMatch = /^(.+?)\s+(7d|5h|24h|1d)\s*:\s*(\d+(?:\.\d+)?)%\s*剩(?:\s*\(刷新\s*([^)]+)\))?$/i.exec(ln)
    if (agyMatch) {
      const group = agyMatch[1].trim()
      const win = agyMatch[2].toLowerCase() === '7d' ? '7天限额' : agyMatch[2].toLowerCase() === '5h' ? '5小时限额' : fmtDurationCN(agyMatch[2])
      const pct = Math.max(0, Math.min(100, Math.round(Number(agyMatch[3]))))
      const reset = agyMatch[4] ? `${fmtDurationCN(agyMatch[4])}后刷新` : undefined
      meters.push({ label: `${group} · ${win}`, remainingPct: pct, subtext: reset })
      continue
    }

    // 2. Codex limit line: "7d limit: 100% left (0% used)" or "5h limit: 85% left"
    const codexLimit = /^(\d+[dh])\s+limit:\s*(\d+(?:\.\d+)?)%\s*left(?:\s*\((\d+(?:\.\d+)?)%\s*used\))?/i.exec(ln)
    if (codexLimit) {
      const win = codexLimit[1].toLowerCase() === '7d' ? '7天周期额度' : codexLimit[1].toLowerCase() === '5h' ? '5小时限额' : `${fmtDurationCN(codexLimit[1])}限额`
      const pct = Math.max(0, Math.min(100, Math.round(Number(codexLimit[2]))))
      meters.push({ label: win, remainingPct: pct })
      continue
    }

    // 3. Codex Resets line: "Resets: 2026-12-18 21:55"
    const resetsMatch = /^Resets:\s*(.+)$/i.exec(ln)
    if (resetsMatch) {
      const val = resetsMatch[1].trim().replace(/^\d{4}-/, '')
      resetHint = `${val} 重置`
      continue
    }

    // 4. Codex Credits | Plan: "Credits: 29459 | Plan: prolite"
    if (/Credits:/i.test(ln) || /Plan:/i.test(ln)) {
      const parts = ln.split('|').map((s) => s.trim())
      for (const p of parts) {
        const cm = /^Credits:\s*(.+)$/i.exec(p)
        if (cm) {
          const num = Number(cm[1].replace(/,/g, ''))
          metas.push({ label: '剩余积分', value: Number.isFinite(num) ? num.toLocaleString('en-US') : cm[1] })
          continue
        }
        const pm = /^Plan:\s*(.+)$/i.exec(p)
        if (pm) {
          metas.push({ label: '订阅套餐', value: pm[1] })
        }
      }
      continue
    }

    // 5. Cursor Included: "Included: 0% used (100% left)"
    const curInc = /^Included:\s*(\d+(?:\.\d+)?)%\s*used\s*\((\d+(?:\.\d+)?)%\s*left\)/i.exec(ln)
    if (curInc) {
      meters.push({ label: '套餐包含额度', remainingPct: Math.round(Number(curInc[2])) })
      continue
    }
    const curAuto = /^Auto:\s*(\d+(?:\.\d+)?)%\s*used\s*\|\s*API:\s*(\d+(?:\.\d+)?)%\s*used/i.exec(ln)
    if (curAuto) {
      metas.push({ label: 'Auto 已用', value: `${curAuto[1]}%` })
      metas.push({ label: 'API 已用', value: `${curAuto[2]}%` })
      continue
    }
    const curOnDemand = /^On-Demand:\s*(.+)$/i.exec(ln)
    if (curOnDemand) {
      metas.push({ label: '按量计费', value: curOnDemand[1] })
      continue
    }
    if (/^No monthly limit$/i.test(ln)) {
      metas.push({ label: '月度上限', value: '无限制' })
      continue
    }

    // 6. Claude Code API lines: "grok-4.7-build-fast with xhigh effort · API Usage Billing" / "Estimated cost: $0.0000"
    const costMatch = /^Estimated cost:\s*(.+)$/i.exec(ln)
    if (costMatch) {
      const rawCost = costMatch[1].trim()
      metas.push({ label: '当前估算费用', value: rawCost === '$0.0000' ? '$0.00' : rawCost })
      continue
    }
    if (/API Usage Billing/i.test(ln)) {
      const modelPart = ln.split('·')[0].replace(/\s+with\s+\w+\s+effort/i, '').trim()
      if (modelPart) metas.push({ label: '当前模型', value: modelPart })
      metas.push({ label: '计费模式', value: 'API 按量计费' })
      continue
    }
  }

  // Attach Codex reset time nicely to its first meter if present
  if (resetHint && meters.length > 0 && !meters[0].subtext) {
    meters[0].subtext = resetHint
  }

  // Fallback meter from top-level remaining_pct if no specific windows parsed
  if (meters.length === 0 && typeof q.remaining_pct === 'number') {
    meters.push({
      label: '当前剩余额度',
      remainingPct: Math.max(0, Math.min(100, Math.round(q.remaining_pct))),
      subtext: resetHint || undefined,
    })
  }

  // Clean Chinese badge
  let badge = q.summary || '正常'
  if (key === 'agy' && meters.length > 0) {
    const minPct = Math.min(...meters.map((m) => m.remainingPct))
    badge = minPct <= 20 ? `偏低 · 最低 ${minPct}%` : `剩余 ${minPct}%`
  } else if (key === 'codex' && typeof q.remaining_pct === 'number') {
    badge = `剩余 ${Math.round(q.remaining_pct)}%`
  } else if (key === 'cursor' && typeof q.remaining_pct === 'number') {
    badge = `剩余 ${Math.round(q.remaining_pct)}%`
  } else if (key === 'claude') {
    badge = badge.replace('$0.0000', '$0.00')
  }

  const fallbackNote =
    meters.length === 0 && metas.length === 0
      ? lines.join(' · ') || '实时监听限流状态，运行正常'
      : undefined

  return { displayName, badge, meters, metas, fallbackNote }
}

function quotaPool(quota: AgentQuota, model = '') {
  if (quota.agent.toLowerCase() !== 'agy') return
  const pools = Array.from((quota.summary || '').matchAll(/\b(G|C|A):(\d+)%/gi))
  if (!pools.length) return
  const names: Record<string, string> = { G: 'Gemini', C: 'Claude/GPT', A: 'Argon' }
  const family = /argon/i.test(model) ? 'A' : /claude|gpt/i.test(model) ? 'C' : /gemini/i.test(model) ? 'G' : ''
  if (family) {
    const match = pools.find((pool) => pool[1].toUpperCase() === family)
    return { name: names[family], remaining: match ? Number(match[2]) : undefined, lowest: false }
  }
  const lowest = pools.reduce((first, second) => Number(first[2]) <= Number(second[2]) ? first : second)
  return { name: names[lowest[1].toUpperCase()], remaining: Number(lowest[2]), lowest: true }
}

function quotaLabel(quota: AgentQuota) {
  const pool = quotaPool(quota)
  const name = pool?.name ?? AGENT_DISPLAY_NAMES[quota.agent.toLowerCase()] ?? quota.agent
  const remaining = pool ? pool.remaining : quota.remaining_pct
  if (remaining === 0) return `${name} 额度已用尽`
  if (typeof remaining === 'number') return `${name} 剩余 ${Math.round(remaining)}%`
  if (quota.state === 'limited') return `${name} 已限流`
  if (quota.state === 'low') return `${name} 额度偏低`
  return `${name} 额度`
}

function quotaPriority(quota: AgentQuota): number {
  if (quota.state === 'limited') return 0
  if (quota.state === 'low' || (quota.remaining_pct ?? 100) <= 20) return 1
  return 2
}

function contextUsage(state?: LiveRunState) {
  const usage = state?.usage
  const cTok = usage?.context_tokens ?? 0
  const cWin = cTok > 0 ? usage?.context_window ?? 0 : 0
  const pct = cWin > 0 ? Math.min(100, Math.round((cTok / cWin) * 100)) : 0
  return { cTok, cWin, pct }
}

function contextDescription({ cTok, cWin }: ReturnType<typeof contextUsage>) {
  if (cWin) return `${fmtTokens(cTok)} / ${fmtTokens(cWin)} tokens`
  return cTok ? `${fmtTokens(cTok)} tokens` : '暂无数据'
}

function memberQuota(quota?: AgentQuota, model?: string) {
  const pool = quota && quotaPool(quota, model)
  const remaining = pool ? pool.remaining : quota?.remaining_pct
  const warning = pool ? (remaining ?? 100) <= 20 : quota && quotaPriority(quota) < 2
  let value = '—'
  if (typeof remaining === 'number') value = `${Math.round(remaining)}%`
  else if (quota?.state === 'limited') value = '限流'
  else if (quota?.state === 'low' && !pool) value = '偏低'
  else if (quota?.detail?.includes('API Usage Billing')) value = '按量'
  return { label: pool?.lowest ? '最低剩余' : '剩余额度', value, warning, pool: pool?.name }
}

const MEMBER_PAGE_SIZE = 12
const telemetryTabs = [
  { id: 'usage', label: '用量' },
  { id: 'quota', label: '额度' },
  { id: 'services', label: '服务' },
  { id: 'trend', label: '7 日趋势' },
] as const
type TelemetryTab = typeof telemetryTabs[number]['id']

interface SessionTelemetryBarProps {
  client: DaemonClient
  runs: Run[]
  liveStates: Record<string, LiveRunState>
  workDir?: string
  isDark: boolean
  runLabel: (r: Run) => string
  onCompacted: (msg: string) => void
}

export const SessionTelemetryBar = memo(function SessionTelemetryBar({
  client,
  runs,
  liveStates,
  workDir,
  isDark,
  runLabel,
  onCompacted,
}: SessionTelemetryBarProps) {
  const quotas = useAppStore((s) => s.quotas)
  const probeQuotas = useAppStore((s) => s.probeQuotas)
  const detailsId = useId()
  const rootRef = useRef<HTMLDivElement>(null)
  const panelRef = useRef<HTMLDivElement>(null)
  const [activeTab, setActiveTab] = useState<TelemetryTab | null>(null)
  const expanded = activeTab !== null
  const [memberLimit, setMemberLimit] = useState(MEMBER_PAGE_SIZE)
  const [memberQuery, setMemberQuery] = useState('')
  const [trendModalOpen, setTrendModalOpen] = useState(false)
  const [probing, setProbing] = useState(false)
  const [compactingId, setCompactingId] = useState<string | null>(null)
  const [services, setServices] = useState<RunningService[]>([])
  const [loadingServices, setLoadingServices] = useState(false)
  const [stoppingPid, setStoppingPid] = useState<number | null>(null)

  useEffect(() => {
    if (!expanded) return
    const trigger = document.activeElement
    const dismissOutside = (event: Event) => {
      if (event.target instanceof Node && !rootRef.current?.contains(event.target)) setActiveTab(null)
    }
    const handleEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      setActiveTab(null)
      if (trigger instanceof HTMLElement) trigger.focus({ preventScroll: true })
    }
    panelRef.current?.focus({ preventScroll: true })
    document.addEventListener('pointerdown', dismissOutside)
    document.addEventListener('focusin', dismissOutside)
    document.addEventListener('keydown', handleEscape)
    return () => {
      document.removeEventListener('pointerdown', dismissOutside)
      document.removeEventListener('focusin', dismissOutside)
      document.removeEventListener('keydown', handleEscape)
    }
  }, [expanded])

  const refreshServices = useCallback(async () => {
    setLoadingServices(true)
    try {
      const list = await client.listServices(workDir)
      setServices((prev) => {
        const prevKey = prev.map((s) => `${s.pid}:${s.port}:${s.in_project}`).join('|')
        const nextKey = list.map((s) => `${s.pid}:${s.port}:${s.in_project}`).join('|')
        return prevKey === nextKey ? prev : list
      })
    } catch {
      // ignore transient error
    } finally {
      setLoadingServices(false)
    }
  }, [client, workDir])

  useEffect(() => {
    void refreshServices()
    const timer = window.setInterval(() => {
      if (!document.hidden) void refreshServices()
    }, 8000)
    return () => window.clearInterval(timer)
  }, [refreshServices])

  const handleStopService = async (svc: RunningService) => {
    if (stoppingPid !== null) return
    setStoppingPid(svc.pid)
    try {
      await client.stopService(svc.pid)
      onCompacted(`已停止服务 ${svc.name} (:${svc.port})`)
      window.setTimeout(() => void refreshServices(), 450)
    } catch (err) {
      onCompacted(`停止服务失败：${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setStoppingPid(null)
    }
  }

  const showMembers = runs.length <= 2
  const { peakContext, sessionTotalTokens } = useMemo(() => {
    let peakContext: (ReturnType<typeof contextUsage> & { run: Run }) | undefined
    let sessionTotalTokens = 0
    for (const run of runs) {
      const state = liveStates[run.id]
      const usage = state?.usage
      if (!usage) continue
      sessionTotalTokens += usage.total_tokens || (usage.input_tokens || 0) + (usage.output_tokens || 0)
      if (showMembers) continue
      const context = contextUsage(state)
      if (context.cTok > 0 && (!peakContext || context.pct > peakContext.pct ||
          (context.pct === peakContext.pct && context.cTok > peakContext.cTok))) {
        peakContext = { ...context, run }
      }
    }
    return { peakContext, sessionTotalTokens }
  }, [runs, liveStates, showMembers])

  const { allSortedQuotas, quota } = useMemo(() => {
    const roomOrder = new Map(runs.map((run, index) => [run.agent.toLowerCase(), showMembers ? index : 0]))
    const allSortedQuotas = [...quotas].sort((a, b) => {
      const left = roomOrder.get(a.agent.toLowerCase()) ?? runs.length
      const right = roomOrder.get(b.agent.toLowerCase()) ?? runs.length
      if (left !== right) return left - right
      return quotaPriority(a) - quotaPriority(b) ||
        (a.remaining_pct ?? 101) - (b.remaining_pct ?? 101) || a.agent.localeCompare(b.agent)
    })
    const quota = showMembers ? undefined : allSortedQuotas.find((item) => roomOrder.has(item.agent.toLowerCase()))
    return { allSortedQuotas, quota }
  }, [quotas, runs, showMembers])

  if (runs.length === 0) return null

  const query = memberQuery.trim().toLowerCase()
  const matchingRuns = expanded && query && runs.length > MEMBER_PAGE_SIZE
    ? runs.filter((run) => [runLabel(run), run.agent, liveStates[run.id]?.model || run.model]
      .some((value) => value?.toLowerCase().includes(query)))
    : runs
  const quotaWarning = quota && quotaPriority(quota) < 2
  const quotaText = quota && quotaLabel(quota)
  const contextValue = peakContext?.cWin ? `${peakContext.pct}%` : `${fmtTokens(peakContext?.cTok)} tokens`
  const contextTitle = peakContext
    ? `上下文占用最高 · ${runLabel(peakContext.run)} · ${contextDescription(peakContext)}`
    : '本会话用量'
  const service = services[0]
  const toggleTab = (tab: TelemetryTab) => setActiveTab((current) => current === tab ? null : tab)

  const handleProbe = async (e: React.MouseEvent) => {
    e.stopPropagation()
    if (probing) return
    setProbing(true)
    try {
      await probeQuotas()
    } finally {
      setProbing(false)
    }
  }

  const handleCompact = async (r: Run) => {
    if (compactingId) return
    setCompactingId(r.id)
    try {
      const res = await client.compactRun(r.id)
      onCompacted(res.message || `已压缩 ${runLabel(r)} 上下文`)
    } catch (err) {
      onCompacted(`压缩失败：${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setCompactingId(null)
    }
  }

  return (
    <div ref={rootRef} className="aio-session-telemetry relative mb-1.5">
      {expanded && (
        <div
          id={detailsId}
          ref={panelRef}
          tabIndex={-1}
          role="region"
          aria-label="会话详情"
          className="aio-telemetry-panel absolute inset-x-0 bottom-full z-30 mb-2 flex max-h-[min(28rem,50dvh)] flex-col overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-xs shadow-[var(--composer-shadow)] outline-none"
        >
          <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3">
            <div className="aio-no-scrollbar flex min-w-0 gap-3 overflow-x-auto px-1">
              {telemetryTabs.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setActiveTab(tab.id)}
                  aria-pressed={activeTab === tab.id}
                  className="shrink-0 border-b-2 border-transparent px-1 py-2.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] aria-pressed:border-[var(--text-primary)] aria-pressed:font-medium aria-pressed:text-[var(--text-primary)]"
                >
                  {tab.label}
                </button>
              ))}
            </div>

            <button
              type="button"
              onClick={() => setActiveTab(null)}
              aria-label="关闭会话详情"
              className="shrink-0 rounded-md p-1 text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div key={activeTab} className="min-h-0 overflow-y-auto overscroll-contain">
            {activeTab === 'trend' && (
              <UsageTrendPanel
                client={client}
                isDark={isDark}
                compact
                onExpandModal={() => {
                  setActiveTab(null)
                  setTrendModalOpen(true)
                }}
                onNavigateTask={() => setActiveTab(null)}
              />
            )}
            {activeTab === 'usage' && (
              <div className="px-4 py-3.5">
                <div className="mb-2.5 flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                  <span className="text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                    {runs.length} 位成员 · 共 {fmtTokens(sessionTotalTokens)} tokens
                  </span>
                  {runs.some((run) => run.agent === 'codex') && (
                    <span className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                      Codex 上下文达 80% 时自动压缩
                    </span>
                  )}
                </div>

                {runs.length > MEMBER_PAGE_SIZE && (
                  <label className="mb-2.5 flex items-center gap-2 rounded-lg border border-[var(--border-subtle)] px-2.5 py-1.5 text-[12px] text-[var(--text-secondary)] focus-within:border-[var(--accent-border)]">
                    <Search className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                    <input
                      type="search"
                      aria-label="搜索成员"
                      placeholder="搜索成员、Agent 或模型"
                      className="min-w-0 flex-1 bg-transparent outline-none"
                      value={memberQuery}
                      onChange={(event) => {
                        setMemberQuery(event.target.value)
                        setMemberLimit(MEMBER_PAGE_SIZE)
                      }}
                    />
                  </label>
                )}

                <div className="aio-telemetry-members">
                  {matchingRuns.slice(0, memberLimit).map((r) => {
                    const st = liveStates[r.id]
                    const model = r.model || st?.model
                    const u = st?.usage
                    const { cTok, cWin, pct } = contextUsage(st)
                    const total = u ? u.total_tokens || (u.input_tokens || 0) + (u.output_tokens || 0) : 0
                    const inp = u?.input_tokens || 0
                    const cached = u?.cached_tokens || 0
                    const out = u?.output_tokens || 0
                    const think = u?.thinking_tokens || 0
                    const cacheHitPct = inp > 0 && cached > 0 ? Math.min(100, Math.round((cached / inp) * 100)) : 0
                    const isWorking = st?.busy || r.status === 'running' || r.status === 'starting'

                    return (
                      <div
                        key={r.id}
                        className="min-w-0 rounded-xl border p-3"
                        style={{
                          backgroundColor: 'var(--bg-canvas)',
                          borderColor: 'var(--border-subtle)',
                        }}
                      >
                        <div className="mb-2.5 flex items-center justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-2" title={runLabel(r)}>
                            <AgentAvatar agent={r.agent} label={runLabel(r)} isDark={isDark} size="sm" />
                            <div className="min-w-0">
                              <span className="block truncate text-[13px] font-medium text-[var(--text-primary)]">
                                {runLabel(r)}
                              </span>
                              {model && (
                                <span className="block truncate text-[11px] text-[var(--text-secondary)]" title={model}>
                                  {model}
                                </span>
                              )}
                            </div>
                          </div>

                          {!isWorking && r.agent === 'codex' && (
                            <button
                              type="button"
                              disabled={compactingId !== null}
                              onClick={() => void handleCompact(r)}
                              className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-1 text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                              title="压缩上下文"
                            >
                              {compactingId === r.id ? (
                                <Loader2 className="h-3 w-3 animate-spin" />
                              ) : (
                                <Minimize2 className="h-3 w-3" />
                              )}
                              <span>{compactingId === r.id ? '压缩中…' : '压缩'}</span>
                            </button>
                          )}
                        </div>

                        {/* Context Window Bar */}
                        <div className="mb-2.5">
                          <div className="mb-1 flex items-center justify-between text-[11.5px]">
                            <span style={{ color: 'var(--text-secondary)' }}>
                              {r.agent === 'agy' ? '上下文估算 · agy 自主管理' : '当前上下文'}
                            </span>
                            <span className="font-mono font-semibold tabular-nums" style={{ color: 'var(--text-primary)' }}>
                              {cTok > 0
                                ? cWin > 0
                                  ? `${fmtTokens(cTok)} / ${fmtTokens(cWin)} · ${pct}%`
                                  : `${fmtTokens(cTok)} tokens`
                                : '暂无数据'}
                            </span>
                          </div>
                          {cWin > 0 && (
                            <div className="h-1.5 w-full overflow-hidden rounded-full" style={{ backgroundColor: 'var(--bg-surface)' }}>
                              <div
                                className="h-full rounded-full transition-all duration-300"
                                style={{ width: `${Math.max(3, pct)}%`, backgroundColor: contextBarColor(pct) }}
                              />
                            </div>
                          )}
                        </div>

                        <dl className="grid grid-cols-4 gap-2 tabular-nums">
                          {[
                            ['累计', fmtTokens(total)],
                            ['输入', fmtTokens(inp)],
                            ['输出', fmtTokens(out)],
                            ['思考', fmtTokens(think)],
                          ].map(([label, value]) => (
                            <div key={label}>
                              <dt className="text-[11px] text-[var(--text-secondary)]">{label}</dt>
                              <dd className="mt-0.5 truncate font-medium text-[var(--text-primary)]" title={value}>{value}</dd>
                            </div>
                          ))}
                        </dl>
                        {cacheHitPct > 0 && <div className="mt-1.5 text-[11px] text-[var(--text-secondary)]">输入缓存命中率 {cacheHitPct}%</div>}
                      </div>
                    )
                  })}
                </div>
                {matchingRuns.length === 0 && <p className="py-2 text-[var(--text-muted)]">未找到匹配的成员</p>}
                {memberLimit < matchingRuns.length && (
                  <button type="button" className="mt-2 rounded-lg px-1.5 py-1 text-xs hover:bg-[var(--bg-hover)]" style={{ color: 'var(--accent)' }}
                    onClick={() => setMemberLimit((limit) => limit + MEMBER_PAGE_SIZE)}>
                    显示更多成员（还有 {matchingRuns.length - memberLimit} 位）
                  </button>
                )}
              </div>
            )}
            {activeTab === 'services' && (
              <div className="px-4 py-3.5">
                <div className="mb-2.5 flex items-center justify-between">
                  <div className="flex items-center gap-1.5">
                    <Globe className="h-3.5 w-3.5" style={{ color: '#34c759' }} />
                    <span className="text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                      运行中的服务
                    </span>
                    {services.length > 0 && (
                      <span
                        className="rounded-full px-1.5 py-0.5 font-mono text-[10.5px] font-medium"
                        style={{ backgroundColor: 'rgba(52,199,89,0.12)', color: isDark ? '#30d158' : '#1b7f37' }}
                      >
                        {services.length}
                      </span>
                    )}
                  </div>
                  <button
                    type="button"
                    disabled={loadingServices}
                    onClick={() => void refreshServices()}
                    className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-40"
                    style={{ color: 'var(--accent)' }}
                  >
                    <RefreshCw className={`h-3 w-3 ${loadingServices ? 'animate-spin' : ''}`} />
                    <span>刷新</span>
                  </button>
                </div>

                {services.length === 0 ? (
                  <div className="py-2 text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                    当前未检测到监听端口的开发服务（Agent 启动 Vite / Node / Java / Go / Python 服务后将自动显示）
                  </div>
                ) : (
                  <div className="space-y-1.5">
                    {services.map((svc) => (
                      <div
                        key={`${svc.pid}-${svc.port}`}
                        className="flex items-center justify-between gap-3 rounded-xl border px-3 py-2"
                        style={{
                          backgroundColor: 'var(--bg-canvas)',
                          borderColor: svc.in_project ? 'rgba(52,199,89,0.32)' : 'var(--border-subtle)',
                        }}
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="h-2 w-2 shrink-0 rounded-full bg-emerald-500" />
                            <span className="text-[12.5px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                              {svc.name}
                            </span>
                            <span
                              className="rounded-md px-1.5 py-0.5 font-mono text-[11px] font-semibold"
                              style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
                            >
                              :{svc.port}
                            </span>
                            {svc.in_project && (
                              <span
                                className="rounded-full px-1.5 py-0.5 text-[10px] font-medium"
                                style={{ backgroundColor: 'rgba(52,199,89,0.12)', color: isDark ? '#30d158' : '#1b7f37' }}
                              >
                                当前项目
                              </span>
                            )}
                            {!svc.in_project && svc.project_name && (
                              <span className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                                {svc.project_name}
                              </span>
                            )}
                            <span className="font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              PID {svc.pid}
                            </span>
                          </div>
                          {svc.command && (
                            <div className="mt-0.5 truncate font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              {svc.command}
                            </div>
                          )}
                        </div>

                        <div className="flex shrink-0 items-center gap-1.5">
                          <a
                            href={svc.url}
                            target="_blank"
                            rel="noopener noreferrer"
                            className="inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ borderColor: 'var(--border-subtle)', color: 'var(--accent)' }}
                            title={`打开 ${svc.url}`}
                          >
                            <span>打开</span>
                            <ExternalLink className="h-3 w-3" />
                          </a>
                          <button
                            type="button"
                            disabled={stoppingPid === svc.pid}
                            onClick={() => void handleStopService(svc)}
                            className="inline-flex items-center gap-1 rounded-full border px-2 py-1 text-[11px] font-medium transition-colors hover:bg-rose-500/10 disabled:opacity-40"
                            style={{ borderColor: 'var(--border-subtle)', color: isDark ? '#ff6961' : '#d70015' }}
                            title={`停止进程 PID ${svc.pid}`}
                          >
                            {stoppingPid === svc.pid ? (
                              <Loader2 className="h-3 w-3 animate-spin" />
                            ) : (
                              <Square className="h-2.5 w-2.5 fill-current" />
                            )}
                            <span>停止</span>
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}
            {activeTab === 'quota' && (
              <div className="px-4 py-3.5">
                <div className="mb-2.5 flex items-center justify-between">
                  <span className="text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                    账号剩余额度
                  </span>
                  <button
                    type="button"
                    disabled={probing}
                    onClick={(e) => void handleProbe(e)}
                    className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-40"
                    style={{ color: 'var(--accent)' }}
                  >
                    <RefreshCw className={`h-3 w-3 ${probing ? 'animate-spin' : ''}`} />
                    <span>{probing ? '刷新中…' : '刷新额度'}</span>
                  </button>
                </div>

                {allSortedQuotas.length === 0 ? (
                  <div className="py-4 text-center text-[12px]" style={{ color: 'var(--text-muted)' }}>
                    暂无额度数据，点击右上角「刷新额度」立即获取
                  </div>
                ) : (
                  <div className="aio-telemetry-members">
                    {allSortedQuotas.map((q) => {
                      const tone = quotaTone(q)
                      const parsed = parseQuotaView(q)
                      return (
                        <div
                          key={q.agent}
                          className="flex flex-col justify-between rounded-xl border p-3"
                          style={{
                            backgroundColor: 'var(--bg-canvas)',
                            borderColor: q.state === 'low' || q.state === 'limited' ? tone.border : 'var(--border-subtle)',
                          }}
                        >
                          <div>
                            {/* Card Title + Status Pill */}
                            <div className="mb-2.5 flex items-center justify-between gap-2">
                              <div className="flex items-center gap-2">
                                <AgentAvatar agent={q.agent} isDark={isDark} size="sm" />
                                <span className="text-[13px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                                  {parsed.displayName}
                                </span>
                              </div>
                              <span
                                className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-semibold"
                                style={{
                                  backgroundColor: tone.bg,
                                  color: isDark ? tone.bar : tone.fg,
                                }}
                              >
                                <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: tone.dot }} />
                                <span>{parsed.badge}</span>
                              </span>
                            </div>

                            {/* Structured Individual Quota Window Bars */}
                            {parsed.meters.length > 0 && (
                              <div className="space-y-2">
                                {parsed.meters.map((m) => (
                                  <div key={m.label}>
                                    <div className="mb-1 flex items-center justify-between gap-2 text-[11.5px]">
                                      <span className="truncate" style={{ color: 'var(--text-secondary)' }}>
                                        {m.label}
                                      </span>
                                      <div className="flex shrink-0 items-center gap-1.5">
                                        {m.subtext && (
                                          <span className="text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                                            {m.subtext}
                                          </span>
                                        )}
                                        <span
                                          className="font-mono font-semibold tabular-nums"
                                          style={{
                                            color:
                                              m.remainingPct <= 15
                                                ? '#d70015'
                                                : m.remainingPct <= 35
                                                  ? '#b25000'
                                                  : 'var(--text-primary)',
                                          }}
                                        >
                                          {m.remainingPct}%
                                        </span>
                                      </div>
                                    </div>
                                    <div
                                      className="h-1.5 w-full overflow-hidden rounded-full"
                                      style={{ backgroundColor: 'var(--bg-surface)' }}
                                    >
                                      <div
                                        className="h-full rounded-full transition-all duration-300"
                                        style={{
                                          width: `${Math.max(m.remainingPct > 0 ? 4 : 0, m.remainingPct)}%`,
                                          backgroundColor: barColorForRemaining(m.remainingPct),
                                        }}
                                      />
                                    </div>
                                  </div>
                                ))}
                              </div>
                            )}

                            {parsed.fallbackNote && (
                              <div className="text-[11.5px] leading-relaxed" style={{ color: 'var(--text-muted)' }}>
                                {parsed.fallbackNote}
                              </div>
                            )}
                          </div>

                          {/* Clean Metadata Key-Value Chips */}
                          {parsed.metas.length > 0 && (
                            <div
                              className={`flex flex-wrap gap-1.5 ${parsed.meters.length > 0 ? 'mt-2.5 border-t pt-2' : ''}`}
                              style={{ borderColor: 'var(--border-subtle)' }}
                            >
                              {parsed.metas.map((meta) => (
                                <span
                                  key={`${meta.label}-${meta.value}`}
                                  className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[11px]"
                                  style={{ backgroundColor: 'var(--bg-panel)' }}
                                >
                                  <span style={{ color: 'var(--text-muted)' }}>{meta.label}</span>
                                  <span className="font-mono font-medium" style={{ color: 'var(--text-primary)' }}>
                                    {meta.value}
                                  </span>
                                </span>
                              ))}
                            </div>
                          )}
                        </div>
                      )
                    })}
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      <UsageTrendModal
        open={trendModalOpen}
        client={client}
        isDark={isDark}
        onClose={() => setTrendModalOpen(false)}
      />

      <div className="aio-telemetry-summary" data-members={showMembers ? runs.length : undefined}>
        {showMembers && (
          <div className="aio-telemetry-agents">
            {runs.map((run) => {
              const state = liveStates[run.id]
              const usage = contextUsage(state)
              const context = usage.cWin ? `${usage.pct}%` : usage.cTok ? fmtTokens(usage.cTok) : '—'
              const model = run.model || state?.model
              const account = quotas.find((item) => item.agent.toLowerCase() === run.agent.toLowerCase())
              const balance = memberQuota(account, model)
              const tone = getAgentTone(run.agent)
              const label = runLabel(run)
              const quotaTitle = [label, balance.pool, `${balance.label} ${balance.value}`].filter(Boolean).join(' · ')
              return (
                <div className="aio-telemetry-agent" key={run.id} role="group" aria-label={label}>
                  <span className="aio-telemetry-identity" title={[label, model].filter(Boolean).join(' · ')}>
                    <span style={{ color: isDark ? tone.darkFg : tone.lightFg }}>
                      <AgentBrandIcon agent={run.agent} className="h-3.5 w-3.5" />
                    </span>
                    <span className="truncate">{formatRole(run.role) || run.agent}</span>
                  </span>
                  <button
                    type="button"
                    className="aio-telemetry-control aio-member-context"
                    title={`${label} · 上下文 ${contextDescription(usage)}`}
                    aria-label={`${label} 上下文 ${context}`}
                    aria-expanded={activeTab === 'usage'}
                    aria-controls={expanded ? detailsId : undefined}
                    onClick={() => toggleTab('usage')}
                  >
                    <span>上下文</span>
                    <span className="aio-telemetry-value" data-warning={usage.pct >= 75 || undefined}>{context}</span>
                  </button>
                  <button
                    type="button"
                    className="aio-telemetry-control aio-member-quota"
                    title={quotaTitle}
                    aria-label={quotaTitle}
                    aria-expanded={activeTab === 'quota'}
                    aria-controls={expanded ? detailsId : undefined}
                    onClick={() => toggleTab('quota')}
                  >
                    <span>{balance.label}</span>
                    <span className="aio-telemetry-value" data-warning={balance.warning || undefined}>{balance.value}</span>
                  </button>
                </div>
              )
            })}
          </div>
        )}
        <button
          type="button"
          className={`aio-telemetry-control aio-telemetry-usage${showMembers ? ' aio-session-total' : ''}`}
          title={contextTitle}
          aria-expanded={activeTab === 'usage'}
          aria-controls={expanded ? detailsId : undefined}
          onClick={() => toggleTab('usage')}
        >
          {peakContext && (
            <>
              {peakContext.cWin > 0 && (
                <span className="aio-context-ring" aria-hidden="true"
                  style={{
                    background: `conic-gradient(currentColor ${peakContext.pct}%, var(--border-strong) 0)`,
                    color: peakContext.pct >= 75 ? 'var(--telemetry-warning)' : 'var(--text-secondary)',
                  }}
                />
              )}
              <span className="aio-context-label">上下文</span>
              <span className="aio-telemetry-value">{contextValue}</span>
              <span className="aio-telemetry-separator" aria-hidden="true">·</span>
            </>
          )}
          <span className={peakContext ? 'aio-telemetry-total' : 'truncate'}>{fmtTokens(sessionTotalTokens)} tokens</span>
        </button>

        {quota && (
          <button
            type="button"
            className="aio-telemetry-control aio-telemetry-quota"
            data-warning={quotaWarning || undefined}
            title={`${AGENT_DISPLAY_NAMES[quota.agent.toLowerCase()] ?? quota.agent} · ${quota.summary || '查看账号额度'}`}
            aria-label={`查看额度，${quotaText}`}
            aria-expanded={activeTab === 'quota'}
            aria-controls={expanded ? detailsId : undefined}
            onClick={() => toggleTab('quota')}
          >
            {quotaWarning && <CircleAlert className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />}
            <span className="truncate">{quotaText}</span>
          </button>
        )}

        <div className="aio-telemetry-actions">
          {services.length > 1 ? (
            <button
              type="button"
              className="aio-telemetry-control aio-telemetry-services"
              aria-expanded={activeTab === 'services'}
              aria-controls={expanded ? detailsId : undefined}
              onClick={() => toggleTab('services')}
            >
              <span className="aio-service-dot" />
              <span>{services.length} 个服务</span>
            </button>
          ) : service && (
            <a
              href={service.url}
              target="_blank"
              rel="noopener noreferrer"
              className="aio-telemetry-control aio-telemetry-services"
              title={`打开 ${service.name} :${service.port}`}
            >
              <span className="aio-service-dot" />
              <span className="aio-service-name truncate">{service.name}</span>
              <span>:{service.port}</span>
              <ArrowUpRight className="h-3 w-3 shrink-0" aria-hidden="true" />
            </a>
          )}
          <button
            type="button"
            aria-expanded={expanded}
            aria-controls={expanded ? detailsId : undefined}
            aria-label={expanded ? '收起会话详情' : '展开会话详情'}
            className="aio-telemetry-control aio-telemetry-toggle"
            onClick={() => setActiveTab(expanded ? null : 'usage')}
          >
            <span>{expanded ? '收起' : '详情'}</span>
            {expanded ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronUp className="h-3.5 w-3.5" />}
          </button>
        </div>
      </div>
    </div>
  )
}, (prev, next) => {
  if (prev.client !== next.client || prev.runs !== next.runs ||
      prev.workDir !== next.workDir || prev.isDark !== next.isDark || prev.runLabel !== next.runLabel ||
      prev.onCompacted !== next.onCompacted) return false
  // Streaming text and tool output don't change the metrics displayed by this bar.
  return next.runs.every(({ id }) => {
    const a = prev.liveStates[id], b = next.liveStates[id]
    if (a === b) return true
    if (a?.busy !== b?.busy || a?.model !== b?.model) return false
    const x = a?.usage, y = b?.usage
    return x === y || (x?.total_tokens === y?.total_tokens && x?.input_tokens === y?.input_tokens &&
      x?.output_tokens === y?.output_tokens && x?.cached_tokens === y?.cached_tokens &&
      x?.thinking_tokens === y?.thinking_tokens && x?.context_window === y?.context_window &&
      x?.context_tokens === y?.context_tokens)
  })
})
