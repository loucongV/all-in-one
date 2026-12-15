import { memo, useEffect, useRef, useState } from 'react'
import {
  AlertCircle,
  Brain,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  FileEdit,
  Globe,
  Loader2,
  ShieldAlert,
  Terminal,
  Wrench,
} from 'lucide-react'
import type { AgentProtoEvent, AgentUsage, PendingApproval } from '../../types'
import { formatDuration } from '../../utils/format'

export interface LiveToolBlock {
  id: string
  name: string
  summary: string
  inputText?: string
  output: string
  done: boolean
  isError: boolean
  durationMs?: number
}

export interface CompletedTurnSnapshot {
  incompleteReason?: string
  seq: number
  turnSeq: number
  thinking: string
  tools: LiveToolBlock[]
  streamingText: string
}

export interface LiveRunState {
  turnSeq: number
  busy: boolean
  interrupted: boolean
  thinking: string
  tools: LiveToolBlock[]
  streamingText: string
  errors: string[]
  approvals: PendingApproval[]
  model?: string
  usage?: AgentUsage
  lastCompleted?: CompletedTurnSnapshot
}

const approvalTitles: Record<string, string> = {
  user_input: '请回答问题',
  file_change: '请求修改工作区文件',
  permissions: '请求扩展目录权限',
  command: '请求执行终端命令',
}

// Automatic routing can arrive one token at a time. Keep the private handoff
// out of both the streaming bubble and the temporary completed-reply snapshot.
const routePrefix = 'AIO_ROUTE_msg-'

function isRouteSignal(text: string, partial = false) {
  const value = text.trimStart()
  return value.startsWith(routePrefix) || (partial && value.length > 0 && routePrefix.startsWith(value))
}

export function projectLiveRunState(events: AgentProtoEvent[], idleAtSeq?: number): LiveRunState {
  let turnSeq = 0
  let busy = false
  let activeTurnId: string | undefined
  let interrupted = false
  let thinking = ''
  let streamingText = ''
  let tools: LiveToolBlock[] = []
  let errors: string[] = []
  let model: string | undefined
  let usage: AgentUsage | undefined
  let lastCompleted: CompletedTurnSnapshot | undefined
  const toolMap = new Map<string, LiveToolBlock>()
  const approvalMap = new Map<string, PendingApproval>()

  const resetActiveTurn = () => {
    thinking = ''
    streamingText = ''
    tools = []
    errors = []
    toolMap.clear()
  }

  for (const ev of events) {
    if (ev.model) model = ev.model
    if (ev.usage) {
      const next = ev.usage
      const isAgySummary = ev.agent === 'agy' && !ev.item_id && !next.context_tokens && !next.context_window
      if (isAgySummary && usage) {
        // Preserve per-step context_tokens/context_window; AGY's empty-item_id result event carries cumulative session totals
        usage = {
          ...next,
          context_tokens: usage.context_tokens || usage.input_tokens,
          context_window: usage.context_window,
        }
      } else if (!isAgySummary) {
        usage = {
          ...next,
          context_tokens:
            next.context_tokens ||
            ((next.input_tokens || 0) + (next.cached_tokens || 0) > 0
              ? (next.input_tokens || 0) + (next.cached_tokens || 0)
              : usage?.context_tokens),
          context_window: next.context_window || usage?.context_window || (ev.agent === 'agy' ? 1_000_000 : undefined),
        }
      } else {
        usage = next
      }
    }
    switch (ev.type) {
      case 'user_message':
      case 'turn_start':
        if (ev.type === 'user_message' && busy && ev.turn_id && ev.turn_id === activeTurnId) break
        turnSeq += 1
        activeTurnId = ev.turn_id
        resetActiveTurn()
        interrupted = false
        lastCompleted = undefined
        busy = true
        break
      case 'thinking_delta':
        busy = true
        if (ev.text) thinking += ev.text
        break
      case 'text_delta':
        busy = true
        if (ev.text) streamingText += ev.text
        break
      case 'tool_use': {
        busy = true
        const key = ev.item_id || `tool-${ev.seq}`
        let tb = toolMap.get(key)
        if (!tb) {
          let inputText: string | undefined
          if (ev.tool_input && typeof ev.tool_input === 'object') {
            try {
              inputText = JSON.stringify(ev.tool_input, null, 2)
            } catch {
              inputText = undefined
            }
          }
          tb = {
            id: key,
            name: ev.tool_name || 'tool',
            summary: ev.tool_summary || '',
            inputText,
            output: '',
            done: false,
            isError: false,
          }
          toolMap.set(key, tb)
          tools.push(tb)
        } else if (ev.tool_summary) {
          tb.summary = ev.tool_summary
        }
        break
      }
      case 'tool_output_delta': {
        busy = true
        const key = ev.item_id || ''
        let tb = key ? toolMap.get(key) : tools[tools.length - 1]
        if (!tb && key) {
          tb = {
            id: key,
            name: ev.tool_name || 'shell',
            summary: ev.tool_summary || '',
            output: '',
            done: false,
            isError: false,
          }
          toolMap.set(key, tb)
          tools.push(tb)
        }
        if (tb && ev.text) tb.output += ev.text
        break
      }
      case 'tool_result': {
        const key = ev.item_id || `tool-${ev.seq}`
        let tb = toolMap.get(key)
        if (!tb) {
          tb = {
            id: key,
            name: ev.tool_name || 'tool',
            summary: ev.tool_summary || '',
            output: '',
            done: true,
            isError: Boolean(ev.is_error),
          }
          toolMap.set(key, tb)
          tools.push(tb)
        }
        tb.done = true
        tb.isError = Boolean(ev.is_error)
        if (ev.tool_summary && !tb.summary) tb.summary = ev.tool_summary
        if (ev.tool_output) tb.output = ev.tool_output
        if (ev.duration_ms) tb.durationMs = ev.duration_ms
        break
      }
      case 'approval_request':
        if (ev.approval_id) {
          approvalMap.set(ev.approval_id, {
            id: ev.approval_id,
            run_id: ev.run_id,
            turn_id: ev.turn_id,
            item_id: ev.item_id,
            kind: ev.approval_kind || 'command',
            title: approvalTitles[ev.approval_kind ?? ''] ?? '需要人工确认',
            questions: ev.questions,
            nonblocking: ev.nonblocking,
            detail: ev.approval_detail,
            created_at: ev.timestamp,
          })
        }
        break
      case 'approval_resolved':
        if (ev.approval_id) approvalMap.delete(ev.approval_id)
        break
      case 'error':
        if (ev.error) errors.push(ev.error)
        break
      case 'status':
        if (ev.status === 'compacted') {
          usage = undefined
        }
        break
      case 'turn_complete':
        busy = false
        interrupted = false
        approvalMap.clear()
        // Both complete and partial replies are persisted. Keep one snapshot
        // during the handoff instead of duplicating the reason in a live error.
        if (ev.error && ev.status !== 'incomplete') {
          errors = [ev.error]
          streamingText = ''
          thinking = ''
          tools = []
          lastCompleted = undefined
        } else {
          if (isRouteSignal(ev.text || streamingText)) {
            lastCompleted = undefined
          } else if (streamingText || thinking || tools.length > 0 || ev.status === 'incomplete') {
            lastCompleted = {
              incompleteReason: ev.status === 'incomplete' ? ev.error : undefined,
              seq: ev.seq,
              turnSeq,
              thinking,
              tools: tools.map((t) => ({ ...t, done: true })),
              streamingText,
            }
          }
          resetActiveTurn()
        }
        break
    }
    // A daemon can recover an event log whose last turn never recorded its end.
    // Apply the snapshot at its sequence so later live turns still run normally.
    if (ev.seq === idleAtSeq && busy) {
      busy = false
      interrupted = true
      approvalMap.clear()
      for (const tool of tools) tool.done = true
    }
  }

  return {
    turnSeq,
    busy,
    interrupted,
    thinking,
    tools,
    streamingText: isRouteSignal(streamingText, busy) ? '' : streamingText,
    errors,
    approvals: Array.from(approvalMap.values()),
    model,
    usage,
    lastCompleted,
  }
}

function friendlyToolName(name: string): string {
  const low = name.toLowerCase()
  if (low === 'run_command' || low === 'shell' || low === 'exec') return '终端命令'
  if (low === 'web.search' || low === 'web_search' || low === 'search_web') return '联网搜索'
  if (low === 'web.open' || low === 'read_url_content') return '读取网页'
  if (low === 'view_file' || low === 'read_file') return '读取文件'
  if (
    low === 'file_change' ||
    low === 'replace_file_content' ||
    low === 'multi_replace_file_content' ||
    low === 'write_to_file'
  ) {
    return '编辑文件'
  }
  if (low === 'grep_search' || low === 'find_by_name' || low === 'list_dir') return '检索代码'
  return name
}

function toolIcon(name: string) {
  const low = name.toLowerCase()
  if (low.includes('command') || low.includes('shell') || low.includes('bash') || low.includes('exec')) {
    return <Terminal className="h-3 w-3 shrink-0" />
  }
  if (low.includes('file') || low.includes('write') || low.includes('edit') || low.includes('replace')) {
    return <FileEdit className="h-3 w-3 shrink-0" />
  }
  if (low.includes('web') || low.includes('search') || low.includes('browser') || low.includes('url')) {
    return <Globe className="h-3 w-3 shrink-0" />
  }
  return <Wrench className="h-3 w-3 shrink-0" />
}

function summarizeToolGroup(tools: LiveToolBlock[]): string {
  const counts = new Map<string, number>()
  for (const t of tools) {
    const label = friendlyToolName(t.name)
    counts.set(label, (counts.get(label) ?? 0) + 1)
  }
  return Array.from(counts.entries())
    .slice(0, 3)
    .map(([label, n]) => (n > 1 ? `${label} ×${n}` : label))
    .join(' · ')
}

function StepTimelineRow({ tool, onExpand }: { tool: LiveToolBlock; onExpand: () => void }) {
  const [expanded, setExpanded] = useState(false)
  const hasDetails = Boolean(tool.inputText || tool.output)

  return (
    <div className="text-[12px]">
      <button
        type="button"
        aria-expanded={hasDetails ? expanded : undefined}
        onClick={() => {
          if (!hasDetails) return
          if (!expanded) onExpand()
          setExpanded(!expanded)
        }}
        className={`group flex w-full items-center gap-2 rounded-md px-2 py-1 text-left transition-colors ${
          hasDetails ? 'cursor-pointer hover:bg-[var(--bg-hover)]' : 'cursor-default'
        }`}
      >
        <span className="opacity-70" style={{ color: tool.isError ? '#f43f5e' : 'var(--text-secondary)' }}>
          {!tool.done ? (
            <Loader2 className="h-3 w-3 animate-spin text-sky-500" />
          ) : tool.isError ? (
            <AlertCircle className="h-3 w-3 text-rose-500" />
          ) : (
            toolIcon(tool.name)
          )}
        </span>
        <span className="shrink-0 font-medium" style={{ color: 'var(--text-primary)' }}>
          {friendlyToolName(tool.name)}
        </span>
        {tool.summary && (
          <span className="min-w-0 flex-1 truncate font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
            {tool.summary}
          </span>
        )}
        <span className="ml-auto flex shrink-0 items-center gap-1.5 font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
          {tool.durationMs ? <span>{formatDuration(tool.durationMs)}</span> : null}
          {hasDetails && (
            <ChevronRight className={`h-3 w-3 transition-transform ${expanded ? 'rotate-90' : ''}`} />
          )}
        </span>
      </button>

      {expanded && hasDetails && (
        <div className="mb-1.5 ml-6 mt-1 space-y-1.5">
          {tool.inputText && (
            <pre
              className="max-h-36 overflow-auto rounded-lg border p-2 font-mono text-[11px] leading-relaxed"
              style={{
                backgroundColor: 'var(--bg-code, var(--bg-panel))',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-secondary)',
              }}
            >
              {tool.inputText}
            </pre>
          )}
          {tool.output && (
            <pre
              className="max-h-56 overflow-auto whitespace-pre-wrap break-all rounded-lg border p-2 font-mono text-[11px] leading-relaxed"
              style={{
                backgroundColor: 'var(--bg-code, var(--bg-panel))',
                borderColor: tool.isError ? 'rgba(244,63,94,0.3)' : 'var(--border-subtle)',
                color: tool.isError ? '#f43f5e' : 'var(--text-primary)',
              }}
            >
              {tool.output}
            </pre>
          )}
        </div>
      )}
    </div>
  )
}

export const LiveActivityTrace = memo(function LiveActivityTrace({
  thinking,
  tools,
  running,
  incomplete = false,
  defaultOpen = false,
  autoCollapse = false,
  durationMs,
  onExpand,
}: {
  thinking: string
  tools: LiveToolBlock[]
  running: boolean
  incomplete?: boolean
  defaultOpen?: boolean
  autoCollapse?: boolean
  durationMs?: number
  onExpand: () => void
}) {
  const [open, setOpen] = useState(defaultOpen && !autoCollapse)
  const [elapsedSec, setElapsedSec] = useState(0)
  const userToggledRef = useRef(false)

  useEffect(() => {
    if (autoCollapse && !userToggledRef.current) {
      setOpen(false)
    }
  }, [autoCollapse])

  useEffect(() => {
    if (!running) {
      setElapsedSec(0)
      return
    }
    const startedAt = Date.now()
    setElapsedSec(0)
    const timer = window.setInterval(() => {
      setElapsedSec(Math.floor((Date.now() - startedAt) / 1000))
    }, 1000)
    return () => window.clearInterval(timer)
  }, [running])

  const liveElapsedText =
    running && elapsedSec >= 3
      ? elapsedSec >= 60
        ? ` · ${Math.floor(elapsedSec / 60)}m${String(elapsedSec % 60).padStart(2, '0')}s`
        : ` · ${elapsedSec}s`
      : ''

  const activeTool = [...tools].reverse().find((t) => !t.done)
  const hasThinking = Boolean(thinking.trim())

  if (!hasThinking && tools.length === 0) {
    if (!running) return null
    return (
      <div
        className="mb-2 inline-flex items-center gap-2 rounded-full border px-3 py-1 text-[12.5px]"
        style={{
          backgroundColor: 'var(--bg-surface, var(--bg-panel))',
          borderColor: 'var(--border-subtle)',
          color: 'var(--text-secondary)',
        }}
      >
        <Loader2 className="h-3.5 w-3.5 animate-spin" style={{ color: 'var(--accent)' }} />
        <span>
          {elapsedSec >= 15 ? '等待模型响应…' : '思考中…'}
          {liveElapsedText && (
            <span className="font-mono text-[11.5px] tabular-nums opacity-75">{liveElapsedText}</span>
          )}
        </span>
      </div>
    )
  }

  const durLabel =
    durationMs && durationMs >= 1000 && durationMs <= 3_600_000
      ? `（用时 ${Math.round(durationMs / 1000)} 秒）`
      : ''
  const summaryText = incomplete
    ? `执行记录 · ${tools.length} 次工具调用${durLabel}`
    : activeTool
      ? `正在${friendlyToolName(activeTool.name)}${activeTool.summary ? ` · ${activeTool.summary}` : '…'}${liveElapsedText}`
      : running
        ? tools.length > 0
          ? `思考中 · 已执行 ${tools.length} 步${liveElapsedText}…`
          : `正在深度思考${liveElapsedText}…`
        : tools.length > 0 && hasThinking
          ? `已深度思考并执行 ${tools.length} 步${durLabel}`
          : tools.length > 0
            ? `已执行 ${tools.length} 个步骤 · ${summarizeToolGroup(tools)}${durLabel}`
            : `已深度思考${durLabel}`

  return (
    <div className="mb-2.5">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          userToggledRef.current = true
          if (!open) onExpand()
          setOpen((v) => !v)
        }}
        className="group inline-flex max-w-full items-center gap-1.5 rounded-full border px-3 py-1 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
        style={{
          backgroundColor: 'var(--bg-surface, var(--bg-panel))',
          borderColor: 'var(--border-subtle)',
          color: 'var(--text-secondary)',
        }}
      >
        {incomplete ? (
          <AlertCircle className="h-3.5 w-3.5 shrink-0" />
        ) : running || activeTool ? (
          <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin" style={{ color: 'var(--accent)' }} />
        ) : hasThinking ? (
          <Brain className="h-3.5 w-3.5 shrink-0 opacity-75" style={{ color: 'var(--text-secondary)' }} />
        ) : (
          <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-emerald-500/80" />
        )}
        <span className="truncate font-medium">{summaryText}</span>
        {open ? (
          <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60" />
        ) : (
          <ChevronRight className="h-3.5 w-3.5 shrink-0 opacity-60" />
        )}
      </button>

      {open && (
        <div
          className="ml-2 mt-2 space-y-1.5 border-l-2 pl-3.5"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          {hasThinking && (
            <div
              className="max-h-72 overflow-y-auto whitespace-pre-wrap text-[12.5px] leading-[1.7]"
              style={{ color: 'var(--text-muted)' }}
            >
              {thinking.trim()}
            </div>
          )}
          {tools.length > 0 && (
            <div className="space-y-0.5 pt-0.5">
              {tools.map((t) => (
                <StepTimelineRow key={t.id} tool={t} onExpand={onExpand} />
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  )
})

export function LiveApprovalCard({
  approval,
  agentLabel,
  resolving,
  onResolve,
}: {
  approval: PendingApproval
  agentLabel: string
  resolving: boolean
  onResolve: (decision: 'accept' | 'acceptForSession' | 'decline') => void
}) {
  return (
    <div className="mt-2 rounded-xl border border-amber-500/35 bg-amber-500/8 p-3.5 text-xs">
      <div className="mb-2 flex items-center gap-2 font-semibold text-amber-600 dark:text-amber-400">
        <ShieldAlert className="h-4 w-4 shrink-0" />
        <span>
          {agentLabel} · {approval.title}
        </span>
      </div>
      {approval.detail && (
        <pre
          className="mb-3 max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-lg border p-2.5 font-mono text-[11.5px]"
          style={{
            backgroundColor: 'var(--bg-canvas)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-primary)',
          }}
        >
          {approval.detail}
        </pre>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={resolving}
          onClick={() => onResolve('accept')}
          className="rounded-lg bg-emerald-600 px-3 py-1.5 text-[11.5px] font-medium text-white transition hover:bg-emerald-500 disabled:opacity-50"
        >
          允许本次
        </button>
        <button
          type="button"
          disabled={resolving}
          onClick={() => onResolve('acceptForSession')}
          className="rounded-lg border px-3 py-1.5 text-[11.5px] font-medium transition hover:bg-[var(--bg-hover)] disabled:opacity-50"
          style={{ borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
        >
          本会话自动允许
        </button>
        <button
          type="button"
          disabled={resolving}
          onClick={() => onResolve('decline')}
          className="rounded-lg px-3 py-1.5 text-[11.5px] font-medium text-rose-500 transition hover:bg-rose-500/10 disabled:opacity-50"
        >
          拒绝
        </button>
      </div>
    </div>
  )
}
