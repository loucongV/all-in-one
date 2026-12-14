import { Popover, PopoverButton, PopoverPanel } from '@headlessui/react'
import { Check, ChevronDown, Clock3, MessagesSquare, Pencil, Search, Users, X } from 'lucide-react'
import { useMemo, useState } from 'react'
import { AgentBrandIcon } from '../../components/AgentAvatar'
import type { RoomQueueItem, Run, TaskRoomPayload } from '../../types'
import { formatRole, runLabel } from '../../utils/format'

export function RoomAudience({ runs, selected, onChange, discuss, onDiscuss, discussing, maxRounds = 2, onMaxRounds, onNotice }: {
  runs: Run[]
  selected: string[]
  onChange: (ids: string[]) => void
  discuss: boolean
  onDiscuss: (enable: boolean) => void
  discussing: boolean
  maxRounds?: number
  onMaxRounds?: (rounds: number) => void
  onNotice: (msg: string) => void
}) {
  const [query, setQuery] = useState('')
  const eligible = runs.filter((r) => r.status !== 'stopped')
  const selectSingle = (id: string) => {
    onChange([id])
  }
  const toggleMulti = (id: string) => {
    const next = selected.includes(id) ? selected.filter((v) => v !== id) : [...selected, id]
    if (next.length) onChange(next)
  }
  const canDiscuss = (r: Run) => ['agy', 'codex'].includes(r.agent) && r.status !== 'stopped'
  const multiple = selected.length > 1
  const all = eligible.length > 0 && eligible.every((r) => selected.includes(r.id))
  const chosenRuns = runs.filter((r) => selected.includes(r.id))
  const primary = chosenRuns[0] ?? runs[0]
  const enableDiscussion = () => {
    if (discuss || discussing) return onDiscuss(false)
    if (!multiple && eligible.length >= 2 && eligible.filter(canDiscuss).length >= 2) {
      onChange(eligible.filter(canDiscuss).map((r) => r.id))
    } else if (!multiple || runs.some((r) => selected.includes(r.id) && !canDiscuss(r))) {
      return onNotice('请选择至少两位在线的 Codex 或 agy 成员进行团队讨论')
    }
    onDiscuss(true)
  }
  return (
    <div className="flex min-w-0 items-center gap-1">
      <Popover className="min-w-0">
        <PopoverButton
          aria-label="选择收件成员"
          onClick={() => setQuery('')}
          className="aio-audience-button max-w-[180px]"
          aria-pressed={multiple}
          title={
            multiple
              ? `本次将并发唤醒 ${chosenRuns.length} 位成员（${chosenRuns.map(runLabel).join('、')}）`
              : `本次仅发给 ${primary ? runLabel(primary) : '成员'}（单人直达，省 Token）`
          }
        >
          {multiple ? (
            <>
              <Users className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
              <span className="truncate tabular-nums">并发 {chosenRuns.length} 人</span>
            </>
          ) : primary ? (
            <>
              <AgentBrandIcon agent={primary.agent} className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate">{formatRole(primary.role) || primary.agent}</span>
            </>
          ) : (
            <span className="truncate">选择成员</span>
          )}
          <ChevronDown className="h-3 w-3 shrink-0 opacity-70" />
        </PopoverButton>
        <PopoverPanel anchor={{ to: 'top start', gap: 10, padding: 8 }} portal
          className="aio-menu-surface z-[100] w-72 max-w-[calc(100vw-16px)] p-1.5 text-xs text-[var(--text-primary)] outline-none">
          {runs.length > 6 && (
            <label className="mb-1 flex items-center gap-2 border-b border-[var(--border-subtle)] px-2 py-2">
              <Search className="h-3.5 w-3.5 text-[var(--text-muted)]" />
              <input aria-label="筛选对话成员" placeholder="搜索成员" value={query}
                onChange={(e) => setQuery(e.target.value)} className="min-w-0 flex-1 bg-transparent outline-none" />
            </label>
          )}
          <div className="flex items-center justify-between px-2 py-1.5 text-[11px] text-[var(--text-muted)]">
            <span>{multiple ? `已选 ${selected.length} 人并发` : '默认单人直达（省 Token）'}</span>
            <div className="flex items-center gap-2">
              {multiple && primary && (
                <button type="button" className="hover:text-[var(--text-primary)]"
                  onClick={() => selectSingle(primary.id)}>切回单人</button>
              )}
              <button type="button" className="text-[var(--accent)] disabled:opacity-40" disabled={all}
                onClick={() => onChange(eligible.map((r) => r.id))}>全选</button>
            </div>
          </div>
          <div className="max-h-[min(16rem,38dvh)] space-y-0.5 overflow-y-auto overscroll-contain">
            {runs.filter((r) => runLabel(r).toLowerCase().includes(query.trim().toLowerCase())).map((r) => {
              const checked = selected.includes(r.id)
              return (
                <div key={r.id} className="flex items-center gap-1 rounded-lg pr-1 hover:bg-[var(--bg-hover)]">
                  <button type="button"
                    className="flex min-w-0 flex-1 items-center gap-2 px-2 py-2 text-left"
                    title={`点击仅发给 ${runLabel(r)}`}
                    onClick={() => selectSingle(r.id)}>
                    <AgentBrandIcon agent={r.agent} className="h-4 w-4 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">{runLabel(r)}</span>
                  </button>
                  <button type="button" aria-label={`多选 ${runLabel(r)}`} aria-pressed={checked}
                    title={checked ? '取消勾选' : '勾选加入并发'}
                    className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md border transition-colors"
                    style={{
                      borderColor: checked ? 'var(--accent)' : 'var(--border-subtle)',
                      backgroundColor: checked ? 'var(--accent-soft)' : 'transparent',
                      color: checked ? 'var(--accent)' : 'var(--text-muted)',
                    }}
                    onClick={() => toggleMulti(r.id)}>
                    {checked && <Check className="h-3.5 w-3.5" strokeWidth={2.5} />}
                  </button>
                </div>
              )
            })}
          </div>
          {onMaxRounds && (discuss || multiple) && (
            <div className="mt-1 flex items-center justify-between border-t border-[var(--border-subtle)] px-2 pt-2 pb-1 text-[11px] text-[var(--text-muted)]">
              <span>讨论轮次上限</span>
              <div className="flex items-center gap-1">
                {[2, 3, 4].map((n) => (
                  <button key={n} type="button" onClick={() => onMaxRounds(n)}
                    className="rounded px-1.5 py-0.5 font-mono"
                    style={{
                      backgroundColor: maxRounds === n ? 'var(--accent-soft)' : 'transparent',
                      color: maxRounds === n ? 'var(--accent)' : 'var(--text-secondary)',
                    }}>{n}轮</button>
                ))}
              </div>
            </div>
          )}
        </PopoverPanel>
      </Popover>
      <span className="mx-0.5 h-3.5 w-px shrink-0 bg-[var(--border-subtle)] @max-[350px]:hidden" />
      <button type="button" aria-label="团队讨论" aria-pressed={discuss || discussing}
        title={discuss || discussing ? '关闭团队讨论，不再发起下一轮' : `开启团队讨论 · 只读多轮互评（${maxRounds} 轮），随时可结束`}
        className="aio-audience-button shrink-0" onClick={enableDiscussion}>
        <MessagesSquare className="h-3.5 w-3.5" />
        <span className="@max-[460px]:sr-only">{discuss || discussing ? `讨论 ${maxRounds}轮` : '团队讨论'}</span>
      </button>
    </div>
  )
}

export type DeliveryAction = 'end_discussion' | 'cancel' | 'send_now' | 'interrupt_and_send'

export function RoomDeliveryBar({ room, runs, busy, onAction, onEdit }: {
  room: TaskRoomPayload
  runs: Run[]
  busy: string[]
  onAction: (action: DeliveryAction, messageId: string, runId?: string) => void
  onEdit?: (item: RoomQueueItem) => void
}) {
  const d = room.discussion
  const queue = room.queue ?? []
  const messages = useMemo(() => {
    if (!room.queue?.length) return null
    const ids = new Set(room.queue.map((q) => q.message_id))
    return new Map(room.messages?.filter((m) => ids.has(m.id)).map((m) => [m.id, m]))
  }, [room])
  if (!d && !queue.length) return null
  const seen = new Set<string>()
  const byId = new Map(runs.map((r) => [r.id, r]))
  const msgCount = new Map<string, number>()
  for (const q of queue) {
    msgCount.set(q.message_id, (msgCount.get(q.message_id) ?? 0) + 1)
  }
  const totalRounds = d?.max_rounds && d.max_rounds > 0 ? d.max_rounds : 2
  return (
    <div className="aio-delivery-bar mx-2 mb-1 max-h-28 overflow-y-auto text-xs text-[var(--text-secondary)]" aria-live="polite">
      {d && (
        <div className="flex items-center gap-2 px-1 py-1.5">
          <MessagesSquare className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
          <span className="min-w-0 flex-1 truncate">{d.round === 1 ? '独立观点' : '相互回应'} · 第 {d.round}/{totalRounds} 轮 · 已答 {d.answered}/{d.total}</span>
          <button type="button" onClick={() => onAction('end_discussion', d.message_id)}
            title="保留当前回复，不再发起下一轮" className="hover:text-[var(--accent)]">结束讨论</button>
        </div>
      )}
      {queue.map((q) => {
        const run = byId.get(q.run_id)
        const first = !seen.has(q.run_id)
        seen.add(q.run_id)
        const message = messages?.get(q.message_id)
        const content = q.content ?? message?.content ?? ''
        const imageCount = q.images?.length ?? message?.images?.length ?? 0
        const text = content || (imageCount > 1 ? `图片消息 (${imageCount})` : '图片消息')
        const label = run ? formatRole(run.role) || run.agent : '已移除成员'
        const running = busy.includes(q.run_id)
        const canEdit = Boolean(q.deferred && onEdit && (msgCount.get(q.message_id) ?? 0) === 1)
        return (
          <div key={q.message_id + q.run_id} className="flex items-center gap-2 px-1 py-1">
            <Clock3 className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
            <span className="max-w-[35%] truncate">{label} · {q.held ? '待确认' : '已排队'}</span>
            <span className="min-w-0 flex-1 truncate text-[var(--text-muted)]" title={text}>{text}</span>
            {first && run && (
              <button type="button" className="shrink-0 text-[var(--accent)] hover:underline"
                onClick={() => onAction(running ? 'interrupt_and_send' : 'send_now', q.message_id, q.run_id)}>
                {running ? '中断并发送' : '立即发送'}
              </button>
            )}
            {canEdit && onEdit && (
              <button type="button" className="rounded-md p-1 hover:bg-[var(--bg-hover)]" title="放回输入框编辑" aria-label="编辑排队消息"
                onClick={() => onEdit(q)}>
                <Pencil className="h-3.5 w-3.5" />
              </button>
            )}
            <button type="button" className="rounded-md p-1 hover:bg-[var(--bg-hover)]" title="取消排队" aria-label="取消排队"
              onClick={() => onAction('cancel', q.message_id, q.run_id)}>
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        )
      })}
    </div>
  )
}
