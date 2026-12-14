import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  ArrowUpRight,
  BarChart3,
  Loader2,
  Maximize2,
  RefreshCw,
  TrendingDown,
  TrendingUp,
  X,
} from 'lucide-react'
import { AgentBrandIcon } from '../../components/AgentAvatar'
import type { DaemonClient } from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import type { DailyUsageBucket, TopSessionUsage, UsageTrendReport } from '../../types'

const AGENT_META: Record<string, { name: string; color: string }> = {
  codex: { name: 'Codex', color: '#007aff' },
  agy: { name: 'Antigravity', color: '#af52de' },
  claude: { name: 'Claude Code', color: '#ff9500' },
  cursor: { name: 'Cursor', color: '#30b0c7' },
  kimi: { name: 'Kimi', color: '#ff2d55' },
  opencode: { name: 'OpenCode', color: '#34c759' },
}

function agentDisplay(agent: string): { name: string; color: string } {
  return AGENT_META[agent.toLowerCase()] ?? { name: agent.toUpperCase(), color: '#8e8e93' }
}

function fmtTokens(n?: number): string {
  if (!n || n <= 0) return '0'
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`
  if (n >= 10_000) return `${Math.round(n / 1000)}k`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`
  return String(n)
}

function fmtShortAxis(n: number, metric: 'tokens' | 'turns'): string {
  if (metric === 'turns') return `${Math.round(n)}`
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`
  if (n >= 1_000) return `${Math.round(n / 1_000)}k`
  return String(Math.round(n))
}

interface UsageTrendPanelProps {
  client: DaemonClient | null
  isDark: boolean
  compact?: boolean
  defaultDays?: 7 | 30
  onExpandModal?: () => void
  onNavigateTask?: () => void
}

export function UsageTrendPanel({
  client,
  isDark,
  compact = false,
  defaultDays = 7,
  onExpandModal,
  onNavigateTask,
}: UsageTrendPanelProps) {
  const selectContext = useAppStore((s) => s.selectContext)
  const [days, setDays] = useState<7 | 30>(defaultDays)
  const [metric, setMetric] = useState<'tokens' | 'turns'>('tokens')
  const [report, setReport] = useState<UsageTrendReport | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null)

  const fetchTrend = useCallback(
    async (targetDays: 7 | 30, refresh = false) => {
      if (!client) return
      setLoading(true)
      setError('')
      try {
        const res = await client.getUsageTrend(targetDays, refresh)
        setReport(res)
      } catch (err) {
        setError(err instanceof Error ? err.message : '加载趋势数据失败')
      } finally {
        setLoading(false)
      }
    },
    [client],
  )

  useEffect(() => {
    void fetchTrend(days, false)
  }, [days, fetchTrend])

  // Consistent agent ordering across stacked bars & legend
  const orderedAgents = useMemo(() => {
    if (!report) return [] as string[]
    return report.by_agent.map((a) => a.agent)
  }, [report])

  const daily = report?.daily ?? []
  const values = useMemo(
    () => daily.map((d) => (metric === 'tokens' ? d.total_tokens : d.turns)),
    [daily, metric],
  )
  const maxVal = useMemo(() => Math.max(1, ...values), [values])
  const avgVal = useMemo(() => {
    if (!report) return 0
    return metric === 'tokens' ? report.avg_daily_tokens : report.avg_daily_turns
  }, [report, metric])
  const avgPct = maxVal > 0 && avgVal > 0 ? Math.min(96, Math.round((avgVal / maxVal) * 100)) : 0

  const inspectedDay: DailyUsageBucket | null = useMemo(() => {
    if (hoveredIdx !== null && daily[hoveredIdx]) return daily[hoveredIdx]
    return null
  }, [daily, hoveredIdx])

  const handleJumpTask = (sess: TopSessionUsage) => {
    if (!sess.task_id) return
    selectContext(`task:${sess.task_id}`, 'agent')
    onNavigateTask?.()
  }

  return (
    <div className={compact ? 'space-y-3.5 px-4 py-3.5' : 'space-y-4'}>
      {/* Toolbar: Window + Metric Segmented Controls */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          {/* 7d / 30d Apple Segmented Control */}
          <div
            className="inline-flex rounded-lg p-0.5 text-[11.5px] font-medium"
            style={{ backgroundColor: 'var(--bg-surface)' }}
          >
            {([7, 30] as const).map((d) => (
              <button
                key={d}
                type="button"
                onClick={() => {
                  setHoveredIdx(null)
                  setDays(d)
                }}
                className="rounded-md px-2.5 py-0.5 transition-all"
                style={{
                  backgroundColor: days === d ? 'var(--bg-canvas)' : 'transparent',
                  color: days === d ? 'var(--text-primary)' : 'var(--text-secondary)',
                  boxShadow: days === d ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
                }}
              >
                近 {d} 天
              </button>
            ))}
          </div>

          {/* Token / Turns Toggle */}
          <div
            className="inline-flex rounded-lg p-0.5 text-[11.5px] font-medium"
            style={{ backgroundColor: 'var(--bg-surface)' }}
          >
            {(
              [
                { id: 'tokens', label: 'Token' },
                { id: 'turns', label: '交互轮次' },
              ] as const
            ).map((opt) => (
              <button
                key={opt.id}
                type="button"
                onClick={() => setMetric(opt.id)}
                className="rounded-md px-2.5 py-0.5 transition-all"
                style={{
                  backgroundColor: metric === opt.id ? 'var(--bg-canvas)' : 'transparent',
                  color: metric === opt.id ? 'var(--text-primary)' : 'var(--text-secondary)',
                  boxShadow: metric === opt.id ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
                }}
              >
                {opt.label}
              </button>
            ))}
          </div>
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={loading}
            onClick={() => void fetchTrend(days, true)}
            className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-40"
            style={{ color: 'var(--accent)' }}
          >
            <RefreshCw className={`h-3 w-3 ${loading ? 'animate-spin' : ''}`} />
            <span>刷新</span>
          </button>
          {onExpandModal && (
            <button
              type="button"
              onClick={onExpandModal}
              className="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
              style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
              title="放大查看完整 7 天 / 30 天用量报表"
            >
              <Maximize2 className="h-3 w-3" />
              <span>放大</span>
            </button>
          )}
        </div>
      </div>

      {loading && !report ? (
        <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: 'var(--text-muted)' }}>
          <Loader2 className="h-4 w-4 animate-spin" />
          <span>正在聚合本机 Codex / Antigravity / Claude 用量…</span>
        </div>
      ) : error ? (
        <div className="rounded-xl border px-3.5 py-4 text-center text-[12px] text-red-500" style={{ borderColor: 'var(--border-subtle)' }}>
          {error}
        </div>
      ) : report ? (
        <>
          {/* 1. 4-Card Apple KPI Strip */}
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            {/* Total Tokens */}
            <div
              className="rounded-xl border px-3 py-2.5"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                近 {report.days} 天总 Token
              </div>
              <div className="mt-1 flex items-baseline gap-1.5">
                <span className="font-mono text-[16px] font-bold tabular-nums" style={{ color: 'var(--text-primary)' }}>
                  {fmtTokens(report.total_tokens)}
                </span>
                {typeof report.delta_pct === 'number' && Math.abs(report.delta_pct) <= 999 && (
                  <span
                    className="inline-flex items-center gap-0.5 rounded-full px-1.5 py-0.2 text-[10px] font-semibold"
                    style={{
                      backgroundColor: report.delta_pct > 0 ? 'rgba(255,149,0,0.12)' : 'rgba(52,199,89,0.12)',
                      color: report.delta_pct > 0 ? (isDark ? '#ff9f0a' : '#b25000') : isDark ? '#30d158' : '#1b7f37',
                    }}
                    title={`较前 ${report.days} 天 (${fmtTokens(report.prev_period_total)})`}
                  >
                    {report.delta_pct > 0 ? <TrendingUp className="h-2.5 w-2.5" /> : <TrendingDown className="h-2.5 w-2.5" />}
                    {report.delta_pct > 0 ? '+' : ''}
                    {Math.round(report.delta_pct)}%
                  </span>
                )}
              </div>
              <div className="mt-0.5 text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                日均 {fmtTokens(report.avg_daily_tokens)}
              </div>
            </div>

            {/* Cache Hit Rate */}
            <div
              className="rounded-xl border px-3 py-2.5"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                缓存命中率
              </div>
              <div className="mt-1 font-mono text-[16px] font-bold tabular-nums" style={{ color: '#34c759' }}>
                {report.cache_hit_pct > 0 ? `${report.cache_hit_pct.toFixed(1)}%` : '—'}
              </div>
              <div className="mt-0.5 text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                已复用 {fmtTokens(report.cached_tokens)}
              </div>
            </div>

            {/* Turns & Active Days */}
            <div
              className="rounded-xl border px-3 py-2.5"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                交互轮次
              </div>
              <div className="mt-1 font-mono text-[16px] font-bold tabular-nums" style={{ color: 'var(--text-primary)' }}>
                {report.total_turns}
              </div>
              <div className="mt-0.5 text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                活跃 {report.active_days}/{report.days} 天
              </div>
            </div>

            {/* Top Agent */}
            <div
              className="rounded-xl border px-3 py-2.5"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                主力 Agent
              </div>
              <div className="mt-1 flex items-center gap-1.5">
                {report.top_agent ? (
                  <>
                    <AgentBrandIcon agent={report.top_agent} className="h-4 w-4 shrink-0" />
                    <span className="truncate text-[14px] font-bold" style={{ color: 'var(--text-primary)' }}>
                      {agentDisplay(report.top_agent).name}
                    </span>
                  </>
                ) : (
                  <span className="text-[14px] font-semibold" style={{ color: 'var(--text-muted)' }}>
                    暂无
                  </span>
                )}
              </div>
              <div className="mt-0.5 text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                {report.by_agent[0] ? `占比 ${Math.round(report.by_agent[0].share_pct)}%` : '等待记录'}
              </div>
            </div>
          </div>

          {/* 2. Apple Screen Time Stacked Bar Chart */}
          <div
            className="rounded-xl border px-3.5 py-3"
            style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
          >
            {/* Chart Header + Hover Readout */}
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                  {inspectedDay
                    ? `${inspectedDay.date_label} ${inspectedDay.weekday}${inspectedDay.is_today ? '（今天）' : ''}`
                    : `近 ${report.days} 天${metric === 'tokens' ? ' Token 消耗' : '交互轮次'}趋势`}
                </span>
                {inspectedDay && (
                  <span className="font-mono text-[12px] font-bold tabular-nums" style={{ color: 'var(--accent)' }}>
                    {metric === 'tokens' ? fmtTokens(inspectedDay.total_tokens) : `${inspectedDay.turns} 轮`}
                  </span>
                )}
              </div>

              {/* Hover micro-detail or Legend */}
              {inspectedDay ? (
                <div className="flex flex-wrap items-center gap-2 text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                  {Object.entries(inspectedDay.by_agent)
                    .sort((a, b) => (metric === 'tokens' ? b[1].total_tokens - a[1].total_tokens : b[1].turns - a[1].turns))
                    .map(([ag, ab]) => (
                      <span key={ag} className="inline-flex items-center gap-1">
                        <span className="h-2 w-2 rounded-full" style={{ backgroundColor: agentDisplay(ag).color }} />
                        <span>{agentDisplay(ag).name}</span>
                        <span className="font-mono font-semibold tabular-nums" style={{ color: 'var(--text-primary)' }}>
                          {metric === 'tokens' ? fmtTokens(ab.total_tokens) : `${ab.turns}轮`}
                        </span>
                      </span>
                    ))}
                  {metric === 'tokens' && inspectedDay.total_tokens > 0 && (
                    <span className="hidden text-[10.5px] sm:inline" style={{ color: 'var(--text-muted)' }}>
                      · 缓存 {fmtTokens(inspectedDay.cached_tokens)} · 输出 {fmtTokens(inspectedDay.output_tokens)}
                    </span>
                  )}
                </div>
              ) : (
                <div className="flex flex-wrap items-center gap-2.5 text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                  {orderedAgents.map((ag) => (
                    <span key={ag} className="inline-flex items-center gap-1">
                      <span className="h-2 w-2 rounded-full" style={{ backgroundColor: agentDisplay(ag).color }} />
                      <span>{agentDisplay(ag).name}</span>
                    </span>
                  ))}
                </div>
              )}
            </div>

            {/* Bars Canvas */}
            <div className="relative pt-2">
              <div
                className={`relative flex items-end ${compact ? 'h-28' : 'h-40'} ${days === 7 ? 'gap-3 px-2' : 'gap-1 px-1'}`}
                onMouseLeave={() => setHoveredIdx(null)}
              >
                {/* Horizontal Subtle Guide Lines */}
                <div
                  className="pointer-events-none absolute inset-x-0 top-0 border-t border-dashed opacity-35"
                  style={{ borderColor: 'var(--border-subtle)' }}
                />
                <div
                  className="pointer-events-none absolute inset-x-0 top-1/2 border-t border-dashed opacity-25"
                  style={{ borderColor: 'var(--border-subtle)' }}
                />

                {/* Apple Screen Time Daily Average Dashed Line */}
                {avgPct > 6 && (
                  <div
                    className="pointer-events-none absolute inset-x-0 z-10 border-t border-dashed"
                    style={{
                      bottom: `${avgPct}%`,
                      borderColor: isDark ? 'rgba(10,132,255,0.55)' : 'rgba(0,122,255,0.45)',
                    }}
                  >
                    <span
                      className="absolute -top-4 right-0 rounded px-1 font-mono text-[10px] font-medium"
                      style={{
                        backgroundColor: 'var(--bg-canvas)',
                        color: 'var(--accent)',
                      }}
                    >
                      日均 {fmtShortAxis(avgVal, metric)}
                    </span>
                  </div>
                )}

                {daily.map((d, idx) => {
                  const total = metric === 'tokens' ? d.total_tokens : d.turns
                  const totalPct = total > 0 ? Math.max(4, Math.round((total / maxVal) * 100)) : 0
                  const isHovered = hoveredIdx === idx
                  const dimmed = hoveredIdx !== null && !isHovered

                  // Build stacked segments ordered consistently
                  const segments = orderedAgents
                    .map((ag) => {
                      const ab = d.by_agent[ag]
                      const v = ab ? (metric === 'tokens' ? ab.total_tokens : ab.turns) : 0
                      return { agent: ag, value: v, color: agentDisplay(ag).color }
                    })
                    .filter((seg) => seg.value > 0)

                  return (
                    <div
                      key={d.date}
                      onMouseEnter={() => setHoveredIdx(idx)}
                      className="group relative flex h-full flex-1 flex-col items-center justify-end"
                    >
                      {/* Top value label on 7-day bars */}
                      {days === 7 && total > 0 && (
                        <span
                          className="mb-1 font-mono text-[10px] tabular-nums transition-opacity"
                          style={{
                            color: isHovered ? 'var(--accent)' : 'var(--text-muted)',
                            fontWeight: isHovered ? 600 : 400,
                            opacity: dimmed ? 0.35 : 1,
                          }}
                        >
                          {fmtShortAxis(total, metric)}
                        </span>
                      )}

                      {/* Stacked Rounded Bar */}
                      <div
                        className={`flex w-full flex-col-reverse overflow-hidden transition-all duration-200 ${
                          days === 7 ? 'max-w-[34px] rounded-t-[6px]' : 'rounded-t-[3px]'
                        }`}
                        style={{
                          height: total > 0 ? `${totalPct}%` : '3px',
                          backgroundColor: total > 0 ? 'transparent' : 'var(--bg-surface)',
                          opacity: dimmed ? 0.42 : 1,
                          transform: isHovered && total > 0 ? 'scaleY(1.03)' : 'none',
                          transformOrigin: 'bottom',
                        }}
                      >
                        {segments.map((seg) => (
                          <div
                            key={seg.agent}
                            style={{
                              height: `${(seg.value / total) * 100}%`,
                              backgroundColor: seg.color,
                              minHeight: '2px',
                            }}
                          />
                        ))}
                      </div>
                    </div>
                  )
                })}
              </div>

              {/* X-Axis Labels */}
              <div
                className={`mt-1.5 flex items-center border-t pt-1.5 ${days === 7 ? 'gap-3 px-2' : 'gap-1 px-1'}`}
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                {daily.map((d, idx) => {
                  const showLabel =
                    days === 7 || idx === 0 || idx === daily.length - 1 || idx % 5 === 0 || hoveredIdx === idx
                  return (
                    <div
                      key={d.date}
                      onMouseEnter={() => setHoveredIdx(idx)}
                      className="flex flex-1 flex-col items-center text-center"
                    >
                      {showLabel ? (
                        <>
                          <span
                            className="text-[10.5px] leading-tight"
                            style={{
                              color: d.is_today || hoveredIdx === idx ? 'var(--accent)' : 'var(--text-secondary)',
                              fontWeight: d.is_today || hoveredIdx === idx ? 600 : 400,
                            }}
                          >
                            {days === 7 ? (d.is_today ? '今天' : d.weekday) : d.date_label}
                          </span>
                          {days === 7 && (
                            <span className="font-mono text-[9.5px]" style={{ color: 'var(--text-muted)' }}>
                              {d.date_label}
                            </span>
                          )}
                        </>
                      ) : (
                        <span className="text-[10px] opacity-0">·</span>
                      )}
                    </div>
                  )
                })}
              </div>
            </div>
          </div>

          {/* 3. Bottom Two-Column Breakdown: Agent Distribution + Top Sessions */}
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {/* Left: Agent Share */}
            <div
              className="rounded-xl border p-3"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="mb-2.5 text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                各 Agent 消耗分布
              </div>
              {report.by_agent.length === 0 ? (
                <div className="py-4 text-center text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                  暂无消耗记录
                </div>
              ) : (
                <div className="space-y-2.5">
                  {report.by_agent.map((item) => {
                    const meta = agentDisplay(item.agent)
                    return (
                      <div key={item.agent}>
                        <div className="mb-1 flex items-center justify-between gap-2 text-[11.5px]">
                          <div className="flex min-w-0 items-center gap-1.5">
                            <AgentBrandIcon agent={item.agent} className="h-3.5 w-3.5 shrink-0" />
                            <span className="truncate font-medium" style={{ color: 'var(--text-primary)' }}>
                              {meta.name}
                            </span>
                            {item.cache_hit_pct > 0 && (
                              <span
                                className="rounded px-1 py-0.2 text-[10px]"
                                style={{ backgroundColor: 'var(--bg-panel)', color: 'var(--text-muted)' }}
                              >
                                缓存 {Math.round(item.cache_hit_pct)}%
                              </span>
                            )}
                          </div>
                          <div className="flex shrink-0 items-center gap-1.5 font-mono tabular-nums">
                            <span className="font-semibold" style={{ color: 'var(--text-primary)' }}>
                              {item.total_tokens > 0 ? fmtTokens(item.total_tokens) : `${item.turns} 轮`}
                            </span>
                            <span className="text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              {Math.round(item.share_pct)}%
                            </span>
                          </div>
                        </div>
                        <div className="h-1.5 w-full overflow-hidden rounded-full" style={{ backgroundColor: 'var(--bg-surface)' }}>
                          <div
                            className="h-full rounded-full transition-all duration-300"
                            style={{
                              width: `${Math.max(item.share_pct > 0 ? 4 : 0, Math.min(100, item.share_pct))}%`,
                              backgroundColor: meta.color,
                            }}
                          />
                        </div>
                      </div>
                    )
                  })}
                </div>
              )}
            </div>

            {/* Right: Top Token-Consuming Sessions */}
            <div
              className="rounded-xl border p-3"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            >
              <div className="mb-2.5 flex items-center justify-between">
                <span className="text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                  高消耗会话 Top {Math.min(5, report.top_sessions.length || 5)}
                </span>
                <span className="text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                  点击可直达会话
                </span>
              </div>
              {report.top_sessions.length === 0 ? (
                <div className="py-4 text-center text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                  暂无会话记录
                </div>
              ) : (
                <div className="space-y-1">
                  {report.top_sessions.slice(0, compact ? 4 : 6).map((sess) => {
                    const clickable = Boolean(sess.task_id)
                    return (
                      <button
                        key={sess.id}
                        type="button"
                        disabled={!clickable}
                        onClick={() => handleJumpTask(sess)}
                        className={`flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left transition-colors ${
                          clickable ? 'cursor-pointer hover:bg-[var(--bg-hover)]' : 'cursor-default'
                        }`}
                      >
                        <div className="flex min-w-0 items-center gap-2">
                          <AgentBrandIcon agent={sess.agent} className="h-3.5 w-3.5 shrink-0" />
                          <div className="min-w-0">
                            <div className="truncate text-[12px] font-medium" style={{ color: 'var(--text-primary)' }}>
                              {sess.title}
                            </div>
                            <div className="truncate text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              {sess.project_name} · {sess.turns} 轮
                            </div>
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          <span className="font-mono text-[12px] font-semibold tabular-nums" style={{ color: 'var(--text-primary)' }}>
                            {sess.total_tokens > 0 ? fmtTokens(sess.total_tokens) : `${sess.turns}轮`}
                          </span>
                          {clickable && <ArrowUpRight className="h-3 w-3" style={{ color: 'var(--text-muted)' }} />}
                        </div>
                      </button>
                    )
                  })}
                </div>
              )}
            </div>
          </div>
        </>
      ) : null}
    </div>
  )
}

interface UsageTrendModalProps {
  open: boolean
  client: DaemonClient | null
  isDark: boolean
  onClose: () => void
}

export function UsageTrendModal({ open, client, isDark, onClose }: UsageTrendModalProps) {
  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onClose])

  if (!open) return null

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/35 p-4 backdrop-blur-[3px]"
      onClick={onClose}
    >
      <div
        className="aio-modal flex max-h-[85vh] w-full max-w-[780px] flex-col overflow-hidden rounded-2xl"
        style={{ backgroundColor: 'var(--bg-elevated)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex items-center gap-2">
            <BarChart3 className="h-4 w-4" style={{ color: 'var(--accent)' }} />
            <h3 className="text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
              用量趋势与消耗统计
            </h3>
            <span className="text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
              本机 Codex · Antigravity · Claude 自动聚合
            </span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-full p-1 transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-muted)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="overflow-y-auto p-5">
          <UsageTrendPanel
            client={client}
            isDark={isDark}
            compact={false}
            defaultDays={7}
            onNavigateTask={onClose}
          />
        </div>
      </div>
    </div>
  )
}
