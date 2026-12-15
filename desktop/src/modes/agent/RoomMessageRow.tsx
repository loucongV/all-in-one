import { memo, useMemo, useState } from 'react'
import {
  ArrowRight,
  BookMarked,
  Check,
  Copy,
  FileText,
  Forward,
  PanelRightOpen,
} from 'lucide-react'
import { AgentAvatar } from '../../components/AgentAvatar'
import { Badge, Button } from '../../components/ui'
import { FormattedMarkdown } from '../../components/FormattedMarkdown'
import type { DaemonClient } from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import type { RoomMessage, Run } from '../../types'
import { formatRole, runLabel } from '../../utils/format'
import { LiveActivityTrace } from './LiveActivityTrace'

function findSuggestedHandoffs(content: string, candidates: Run[]): Run[] {
  if (!content || candidates.length === 0 || !content.includes('@')) return []
  const re = /@([\p{L}\p{N}_-]+)/gu
  const seen = new Set<string>()
  const out: Run[] = []
  let match: RegExpExecArray | null
  while ((match = re.exec(content)) !== null) {
    const tok = (match[1] || '').trim().toLowerCase()
    if (!tok) continue
    for (const r of candidates) {
      if (seen.has(r.id)) continue
      const roleRaw = (r.role || '').trim().toLowerCase()
      const roleDisp = formatRole(r.role).trim().toLowerCase()
      const agent = (r.agent || '').trim().toLowerCase()
      if (tok === agent || (roleRaw && tok === roleRaw) || (roleDisp && tok === roleDisp)) {
        seen.add(r.id)
        out.push(r)
      }
    }
  }
  return out
}

const PersistedTrace = memo(function PersistedTrace({
  msgId,
  incomplete,
  thinking,
  tools,
  durationMs,
  onExpand,
}: {
  msgId: string
  incomplete: boolean
  thinking?: string
  tools?: RoomMessage['tools']
  durationMs?: number
  onExpand: () => void
}) {
  const mappedTools = useMemo(
    () =>
      (tools ?? []).map((t, i) => ({
        id: `${msgId}-tool-${i}`,
        name: t.name,
        summary: t.summary ?? '',
        output: t.output ?? '',
        done: true,
        isError: Boolean(t.is_error),
        durationMs: t.duration_ms,
      })),
    [msgId, tools],
  )
  return (
    <LiveActivityTrace
      thinking={thinking ?? ''}
      tools={mappedTools}
      running={false}
      incomplete={incomplete}
      durationMs={durationMs}
      onExpand={onExpand}
    />
  )
})

export interface RoomMessageRowProps {
  message: RoomMessage
  showTimeDivider: boolean
  curTime: string
  runs: Run[]
  isMultiAgent: boolean
  isDark: boolean
  effectiveWorkDir: string
  client: DaemonClient
  onInsertMention: (token: string) => void
  onLightbox: (url: string) => void
  onManualForward: (msgId: string, targetRunId: string, label: string) => void
  onOpenArtifact: (name: string, replyDir?: string) => void
  onExpandTrace: () => void
  onResume?: (message: RoomMessage) => Promise<void>
}

export const RoomMessageRow = memo(function RoomMessageRow({
  message: m,
  showTimeDivider,
  curTime,
  runs,
  isMultiAgent,
  isDark,
  effectiveWorkDir,
  client,
  onInsertMention,
  onLightbox,
  onManualForward,
  onOpenArtifact,
  onExpandTrace,
  onResume,
}: RoomMessageRowProps) {
  const [resuming, setResuming] = useState(false)
  const [copied, setCopied] = useState(false)
  const [savedMem, setSavedMem] = useState(false)
  const [showForward, setShowForward] = useState(false)

  const handleSaveAsMemory = async () => {
    const app = useAppStore.getState()
    const task = app.tasks.find((t) => t.id === m.task_id)
    const content = (m.summary || m.content || '').trim()
    if (!content) return
    const firstLine = content.split('\n')[0].replace(/^#+\s*/, '').trim().slice(0, 48)
    try {
      await client.saveMemory({
        scope: task?.project_id ? 'project' : 'task',
        kind: 'decision',
        title: firstLine || `${m.sender_label} 的结论`,
        content: content.slice(0, 1200),
        project_id: task?.project_id || undefined,
        task_id: m.task_id || undefined,
        pinned: true,
        source_msg_id: m.id,
      })
      setSavedMem(true)
      window.setTimeout(() => setSavedMem(false), 2000)
    } catch {
      // ignore transient error
    }
  }

  const handleCopy = () => {
    void navigator.clipboard?.writeText(m.content)
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1500)
  }

  const otherRuns = useMemo(
    () => (isMultiAgent ? runs.filter((r) => r.id !== m.sender_run_id) : []),
    [isMultiAgent, runs, m.sender_run_id],
  )

  const suggestedHandoffs = useMemo(
    () => (isMultiAgent && m.kind === 'agent' && !m.incomplete_reason ? findSuggestedHandoffs(m.content, otherRuns) : []),
    [isMultiAgent, m.kind, m.content, m.incomplete_reason, otherRuns],
  )

  if (m.kind === 'system' && m.work_task_id) {
    const taskId = m.work_task_id
    return <button type="button" className="aio-msg-item text-sm text-[var(--accent)]" onClick={() => {
      const app = useAppStore.getState()
      app.selectContext('task:' + taskId, 'agent')
    }}>{m.content} ↗</button>
  }
  if (m.kind === 'system' && m.sender_label === '工作台') {
    const tab = m.content.startsWith('项目助手') ? 'inquiries' : m.content.startsWith('已记录') ? 'entries' : 'items'
    return <div className="aio-msg-item rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-3">
      <button className="mb-1 text-xs font-medium text-[var(--accent)]" onClick={() => useAppStore.getState().openBoard(tab)}>工作台 ↗</button>
      <div className="max-h-72 overflow-auto text-[13px] leading-relaxed whitespace-pre-wrap break-words text-[var(--text-primary)]">{m.content}</div>
    </div>
  }
  if (m.kind === 'system') {
    return (
      <div className="aio-msg-item space-y-2">
        {showTimeDivider && curTime && (
          <div className="text-center font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
            {curTime}
          </div>
        )}
        <div className="flex justify-center">
          <div
            className="max-w-2xl rounded-full px-3 py-1 text-[11.5px]"
            style={{
              backgroundColor: 'var(--bg-surface, var(--bg-panel))',
              color: 'var(--text-muted)',
            }}
          >
            <span className="mr-1.5 font-medium" style={{ color: 'var(--text-secondary)' }}>
              {m.sender_label}
            </span>
            {m.content}
          </div>
        </div>
      </div>
    )
  }

  const isUser = m.kind === 'user'
  const mentionToken = m.sender_role ? formatRole(m.sender_role) : m.sender_agent || m.sender_label

  return (
    <div className="aio-msg-item space-y-3">
      {showTimeDivider && curTime && (
        <div className="py-1 text-center font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
          {curTime}
        </div>
      )}

      {isUser ? (
        <div className="group flex flex-col items-end gap-1">
          {isMultiAgent && m.targets && m.targets.length > 0 && (
            <span className="pr-1 text-[11px]" style={{ color: 'var(--text-muted)' }}>
              @ {m.targets.join(' · ')}
            </span>
          )}
          <div className="aio-user-bubble max-w-[78%] rounded-[20px] rounded-br-[6px] px-4 py-2.5 text-[14.5px] leading-[1.68]">
            {m.images && m.images.length > 0 && (
              <div className="mb-2 flex flex-wrap gap-2">
                {m.images.map((imgPath) => {
                  const url = client.fsImageURL(imgPath, effectiveWorkDir)
                  return (
                    <button
                      key={imgPath}
                      type="button"
                      onClick={() => onLightbox(url)}
                      className="overflow-hidden rounded-lg border transition hover:opacity-90"
                      style={{ borderColor: 'var(--border-subtle)' }}
                      title={imgPath}
                    >
                      <img src={url} alt="attachment" loading="lazy" className="h-24 max-w-44 object-cover" />
                    </button>
                  )
                })}
              </div>
            )}
            {m.content && <div className="whitespace-pre-wrap break-words">{m.content}</div>}
          </div>
          {m.content && (
            <div className="flex items-center gap-1 pr-1 opacity-0 transition-opacity group-hover:opacity-100">
              <button
                type="button"
                onClick={handleCopy}
                className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-muted)' }}
                title="复制"
              >
                {copied ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
              </button>
            </div>
          )}
        </div>
      ) : (
        <div className="group w-full">
          {/* Compact Agent Identity Header */}
          <div className="mb-2 flex items-center gap-2">
            <AgentAvatar
              agent={m.sender_agent}
              label={m.sender_label}
              isDark={isDark}
              size="sm"
              onClick={isMultiAgent ? () => onInsertMention(mentionToken) : undefined}
              title={isMultiAgent ? `点击 @${mentionToken}` : m.sender_label}
            />
            <button
              type="button"
              onClick={() => isMultiAgent && onInsertMention(mentionToken)}
              className={`text-[13px] font-medium ${isMultiAgent ? 'hover:underline' : 'cursor-default'}`}
              style={{ color: 'var(--text-secondary)' }}
            >
              {m.sender_label}
            </button>
            {m.incomplete_reason && <Badge tone="warning">未完成</Badge>}
            {m.discussion_round && (
              <span className="text-[11px] text-[var(--text-muted)]">
                {m.discussion_round === 1 ? '独立观点 · 1/2' : '相互回应 · 2/2'}
              </span>
            )}
          </div>

          {/* Persisted DeepSeek-style Thinking & Steps Trace */}
          {(m.thinking || (m.tools && m.tools.length > 0)) && (
            <PersistedTrace
              msgId={m.id}
              incomplete={Boolean(m.incomplete_reason)}
              thinking={m.thinking}
              tools={m.tools}
              durationMs={m.duration_ms}
              onExpand={onExpandTrace}
            />
          )}

          {/* Boxless Editorial Markdown Directly on Canvas */}
          <div className="w-full">
            <FormattedMarkdown text={m.content} rootDir={effectiveWorkDir} onLightbox={onLightbox} />
          </div>

          {m.incomplete_reason && (
            <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[13px] text-[var(--text-secondary)]">
              <span className="min-w-0 break-words">{m.incomplete_reason}</span>
              {onResume && (
                <Button
                  variant="secondary"
                  size="sm"
                  loading={resuming}
                  onClick={async () => {
                    setResuming(true)
                    try {
                      await onResume(m)
                    } finally {
                      setResuming(false)
                    }
                  }}
                >
                  继续执行
                </Button>
              )}
            </div>
          )}

          {/* Suggested One-Click Handoffs + Artifacts & Hover Actions */}
          <div className="mt-2 flex flex-wrap items-center gap-2">
            {suggestedHandoffs.map((target) => {
              const tok = target.role ? formatRole(target.role) : target.agent
              return (
                <button
                  key={`handoff-${m.id}-${target.id}`}
                  type="button"
                  onClick={() => onManualForward(m.id, target.id, runLabel(target))}
                  className="inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11.5px] font-medium transition-colors hover:brightness-95"
                  style={{
                    backgroundColor: 'var(--accent-soft)',
                    borderColor: 'var(--accent)',
                    color: 'var(--accent)',
                  }}
                  title={`采纳建议，将此轮结论一键交给 ${runLabel(target)} 执行`}
                >
                  <ArrowRight className="h-3 w-3" />
                  <span>交给 @{tok} 执行</span>
                </button>
              )
            })}

            {(m.artifacts ?? [])
              .filter((art) => !/^round-\d+-/.test(art))
              .map((art) => (
                <button
                  key={art}
                  type="button"
                  onClick={() => onOpenArtifact(art, effectiveWorkDir)}
                  className="inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 font-mono text-[11px] transition-colors hover:bg-[var(--bg-hover)]"
                  style={{
                    backgroundColor: 'var(--bg-canvas)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-secondary)',
                  }}
                  title="在右侧文档画布中阅读"
                >
                  <FileText className="h-3 w-3 opacity-70" />
                  <span>{art}</span>
                </button>
              ))}

            <div className="flex items-center gap-1 opacity-0 transition-opacity group-hover:opacity-100">
              <button
                type="button"
                onClick={handleCopy}
                className="flex items-center gap-1 rounded-md px-1.5 py-1 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-muted)' }}
                title="复制"
              >
                {copied ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
                <span>{copied ? '已复制' : '复制'}</span>
              </button>

              <button
                type="button"
                onClick={() => void handleSaveAsMemory()}
                className="flex items-center gap-1 rounded-md px-1.5 py-1 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: savedMem ? 'var(--accent)' : 'var(--text-muted)' }}
                title="沉淀为项目/会话共享记忆，后续新话题自动注入"
              >
                {savedMem ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <BookMarked className="h-3.5 w-3.5" />}
                <span>{savedMem ? '已存记忆' : '存为记忆'}</span>
              </button>

              {m.content.length >= 120 && (
                <button
                  type="button"
                  onClick={() => {
                    const roundArt = (m.artifacts ?? []).find((a) => /^round-\d+-/.test(a))
                    if (roundArt) {
                      onOpenArtifact(roundArt, effectiveWorkDir)
                    } else {
                      useAppStore.getState().openFilePreview({
                        path: `${m.sender_label}.md`,
                        rootDir: effectiveWorkDir,
                        title: `${m.sender_label} 的回复`,
                        inlineContent: m.content,
                      })
                    }
                  }}
                  className="flex items-center gap-1 rounded-md px-1.5 py-1 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                  style={{ color: 'var(--text-muted)' }}
                  title="在右侧分栏画布阅读（带目录大纲）"
                >
                  <PanelRightOpen className="h-3.5 w-3.5" />
                  <span>分栏阅读</span>
                </button>
              )}

              {isMultiAgent && otherRuns.length > 0 && (
                <div className="relative">
                  <button
                    type="button"
                    onClick={() => setShowForward((v) => !v)}
                    className="flex items-center gap-1 rounded-md px-1.5 py-1 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                    style={{ color: 'var(--text-muted)' }}
                  >
                    <Forward className="h-3.5 w-3.5" />
                    <span>转发</span>
                  </button>
                  {showForward && (
                    <div
                      className="aio-menu-surface absolute bottom-8 left-0 z-20 min-w-36 p-1"
                    >
                      {otherRuns.map((target) => (
                        <button
                          key={target.id}
                          type="button"
                          onClick={() => {
                            setShowForward(false)
                            onManualForward(m.id, target.id, runLabel(target))
                          }}
                          className="flex w-full items-center gap-1.5 rounded-lg px-2 py-1.5 text-left text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                          style={{ color: 'var(--text-primary)' }}
                        >
                          <ArrowRight className="h-3 w-3 opacity-60" />
                          <span>{runLabel(target)}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  )
})
