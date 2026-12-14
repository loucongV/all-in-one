import {
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import {
  ArrowUp,
  Folder,
  ListChecks,
  Loader2,
  Plus,
  Square,
  Terminal as TerminalIcon,
  Users,
  X,
} from 'lucide-react'
import { useRoomDraft } from './roomDraft'
import { AgentAvatar } from '../../components/AgentAvatar'
import type { DaemonClient } from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import { RoomAudience, RoomDeliveryBar, type DeliveryAction } from './RoomAudience'
import type { RoomQueueItem, Run, TaskRoomPayload } from '../../types'
import { formatRole, runLabel } from '../../utils/format'

export interface RoomComposerHandle {
  insertMention: (token: string) => void
  addImageFiles: (files: File[]) => void
}

interface RoomComposerProps {
  client: DaemonClient
  taskId: string
  runs: Run[]
  leadRunId?: string
  defaultRunIds: string[]
  room: TaskRoomPayload | null
  activeRunningIds: string[]
  stoppingRunId: string | null
  worktreePath?: string
  effectiveWorkDir: string
  workspaceName?: string
  branch?: string
  isDark: boolean
  membersControl?: ReactNode
  onOptimisticSend: (tempId: string, content: string, images: string[]) => void
  onOptimisticSettled: (tempId: string) => void
  onMessageSent: (messageId?: string) => Promise<void>
  onInterruptRuns: (runIds: string[]) => void
  onNotice: (msg: string) => void
  onLightbox: (url: string) => void
}

const nativeSizing = typeof CSS !== 'undefined' && CSS.supports('field-sizing', 'content')
const inputClass = 'w-full resize-none bg-transparent px-4 pt-3.5 pb-1.5 text-[14.5px] leading-relaxed outline-none'

export const RoomComposer = memo(
  forwardRef<RoomComposerHandle, RoomComposerProps>(function RoomComposer(
    {
      client,
      taskId,
      runs,
      leadRunId,
      defaultRunIds,
      room,
      activeRunningIds,
      stoppingRunId,
      worktreePath,
      effectiveWorkDir,
      workspaceName,
      branch,
      isDark,
      membersControl,
      onOptimisticSend,
      onOptimisticSettled,
      onMessageSent,
      onInterruptRuns,
      onNotice,
      onLightbox,
    },
    ref,
  ) {
    const gitCount = useAppStore((s) => (worktreePath ? s.gitChangeCountByRoot[worktreePath] ?? 0 : 0))
    const togglePanel = useAppStore((s) => s.togglePanel)

    const [draft, updateDraft] = useRoomDraft(client.baseURL, taskId)
    const { text: composer, images: pendingImages, workflow, policy, sending } = draft
    const [mentionTrigger, setMentionTrigger] = useState<{
      start: number
      end: number
      query: string
    } | null>(null)
    const [mentionIdx, setMentionIdx] = useState(0)
    const mentionListRef = useRef<HTMLDivElement | null>(null)

    const textareaRef = useRef<HTMLTextAreaElement | null>(null)
    const fileInputRef = useRef<HTMLInputElement | null>(null)
    const measureRef = useRef<HTMLTextAreaElement | null>(null)

    const isMultiAgent = runs.length > 1
    const storageKey = 'aio_room_discussion:' + taskId
    const [discussionMode, setDiscussionMode] = useState(() => {
      try { return localStorage.getItem(storageKey) === 'on' } catch { return false }
    })
    const [maxRounds, setMaxRounds] = useState(2)
    // Only the unsent selection is local. Once sent, the room history is authoritative.
    const draftKey = 'aio_room_recipients:' + taskId
    const [selection, setSelection] = useState<string[] | null>(() => {
      try {
        const ids = JSON.parse(sessionStorage.getItem(draftKey) ?? 'null')
        return Array.isArray(ids) && ids.every((id) => typeof id === 'string') ? ids : null
      } catch { return null }
    })
    useEffect(() => {
      try {
        if (selection) sessionStorage.setItem(draftKey, JSON.stringify(selection))
        else sessionStorage.removeItem(draftKey)
      } catch { /* the in-memory selection still works */ }
    }, [selection, draftKey])
    const chosen = selection?.filter((id) => runs.some((r) => r.id === id)) ?? []
    const selected = chosen.length ? chosen : defaultRunIds
    const selectedRuns = runs.filter((r) => selected.includes(r.id))
    const changeMode = (on: boolean) => {
      setDiscussionMode(on)
      try { localStorage.setItem(storageKey, on ? 'on' : 'off') } catch { /* private browsing */ }
    }
    const action = async (op: DeliveryAction, messageId: string, runId?: string) => {
      try {
        await client.roomAction(taskId, op, messageId, runId)
        if (op === 'end_discussion') changeMode(false)
        await onMessageSent()
      } catch (err) {
        onNotice(err instanceof Error ? err.message : String(err))
      }
    }
    const handleEditQueued = async (item: RoomQueueItem) => {
      try {
        await client.roomAction(taskId, 'cancel', item.message_id, item.run_id)
        const restoredText = item.content?.trim() ?? ''
        const restoredImages = item.images ?? []
        if (restoredText || restoredImages.length > 0) {
          updateDraft((current) => ({
            text: [current.text.trim(), restoredText].filter(Boolean).join('\n'),
            images: [...new Set([...current.images, ...restoredImages])],
          }))
        }
        await onMessageSent()
        textareaRef.current?.focus()
      } catch (err) {
        onNotice(err instanceof Error ? err.message : String(err))
        await onMessageSent()
      }
    }
    const changeSelection = (ids: string[]) => {
      setSelection(ids)
      if (ids.length < 2 || runs.some((r) => ids.includes(r.id) && !['agy', 'codex'].includes(r.agent))) changeMode(false)
    }
    const discuss = discussionMode && isMultiAgent
    const ongoing = room?.discussion
    const changeDiscussion = (on: boolean) => {
      if (!on && ongoing) void action('end_discussion', ongoing.message_id)
      else changeMode(on)
    }

    // Resetting the visible textarea to "auto" temporarily enlarges the
    // message viewport and clamps its scroll position on every keystroke.
    const resizeFallback = useCallback(() => {
      const el = textareaRef.current
      const measure = measureRef.current
      if (!el || !measure) return
      const height = Math.min(160, Math.max(44, measure.scrollHeight)) + 'px'
      if (el.style.height !== height) el.style.height = height
    }, [])
    useLayoutEffect(resizeFallback, [composer, resizeFallback])
    useEffect(() => {
      const measure = measureRef.current
      if (!measure || typeof ResizeObserver === 'undefined') return
      const observer = new ResizeObserver(resizeFallback)
      observer.observe(measure)
      return () => observer.disconnect()
    }, [resizeFallback])

    const uploadImageFile = useCallback(
      async (file: File) => {
        updateDraft(({ uploading }) => ({ uploading: uploading + 1 }))
        try {
          const dataURL = await new Promise<string>((resolve, reject) => {
            const reader = new FileReader()
            reader.onload = () => resolve(String(reader.result || ''))
            reader.onerror = () => reject(new Error('读取图片失败'))
            reader.readAsDataURL(file)
          })
          const saved = await client.saveClipboardImage(dataURL, file.type || 'image/png', file.name || '')
          if (saved.path) {
            updateDraft(({ images }) => ({
              images: images.includes(saved.path) ? images : [...images, saved.path],
            }))
          }
        } catch (err) {
          onNotice(`图片上传失败：${err instanceof Error ? err.message : String(err)}`)
        } finally {
          updateDraft(({ uploading }) => ({ uploading: uploading - 1 }))
        }
      },
      [client, onNotice, updateDraft],
    )

    const insertMention = useCallback((token: string) => {
      updateDraft(({ text }) => {
        const prefix = text && !text.endsWith(' ') ? text + ' ' : text
        return { text: `${prefix}@${token} ` }
      })
      textareaRef.current?.focus()
    }, [updateDraft])

    useImperativeHandle(
      ref,
      () => ({
        insertMention,
        addImageFiles: (files: File[]) => {
          for (const f of files) void uploadImageFile(f)
        },
      }),
      [insertMention, uploadImageFile],
    )

    const hasExplicitMention = composer.includes('@') && /@\S+/.test(composer)

    const mentionOptions = useMemo(() => {
      if (!mentionTrigger || runs.length === 0) return []
      const q = mentionTrigger.query.trim().toLowerCase()
      const list: Array<{
        key: string
        token: string
        label: string
        agent?: string
        desc?: string
        isLead?: boolean
        isAll?: boolean
      }> = runs.map((r) => {
        const token = r.role ? formatRole(r.role) : r.agent
        return {
          key: r.id,
          token,
          label: runLabel(r),
          agent: r.agent,
          desc: r.role_desc,
          isLead: leadRunId === r.id,
        }
      })
      if (runs.length > 1) {
        list.push({
          key: '__all__',
          token: '所有人',
          label: '所有人',
          desc: '同时发给群内全部角色',
          isAll: true,
        })
      }
      if (!q) return list
      return list.filter((opt) => {
        const hay = `${opt.token} ${opt.label} ${opt.agent ?? ''} ${opt.isAll ? 'all 全体' : ''}`.toLowerCase()
        return hay.includes(q)
      })
    }, [mentionTrigger, runs, leadRunId])

    const syncMentionTrigger = useCallback(
      (text: string, caretPos: number | null) => {
        if (caretPos === null || runs.length === 0 || !text.includes('@')) {
          setMentionTrigger((prev) => (prev === null ? prev : null))
          return
        }
        const before = text.slice(0, caretPos)
        const m = /(^|[\s\n])@([^\s@]*)$/.exec(before)
        if (!m) {
          setMentionTrigger((prev) => (prev === null ? prev : null))
          return
        }
        const start = caretPos - m[2].length - 1
        const query = m[2]
        setMentionTrigger((prev) => {
          if (prev && prev.start === start && prev.end === caretPos && prev.query === query) {
            return prev
          }
          return { start, end: caretPos, query }
        })
        setMentionIdx(0)
      },
      [runs.length],
    )

    const moveMentionSelection = (direction: number) => {
      const next = (mentionIdx + direction + mentionOptions.length) % mentionOptions.length
      setMentionIdx(next)
      const list = mentionListRef.current
      const option = list?.children[next]
      if (list && option instanceof HTMLElement) {
        const top = option.getBoundingClientRect().top - list.getBoundingClientRect().top
        const bottom = top + option.offsetHeight
        if (top < 0) list.scrollTop += top
        if (bottom > list.clientHeight) list.scrollTop += bottom - list.clientHeight
      }
    }

    const applyMentionChoice = (token: string) => {
      if (!mentionTrigger) return
      const prefix = composer.slice(0, mentionTrigger.start)
      const suffix = composer.slice(mentionTrigger.end)
      const inserted = `${/\S$/.test(prefix) ? ' ' : ''}@${token} `
      const nextText = prefix + inserted + suffix
      const nextCaret = prefix.length + inserted.length
      updateDraft({ text: nextText })
      setMentionTrigger(null)
      setMentionIdx(0)
      requestAnimationFrame(() => {
        const el = textareaRef.current
        if (el) {
          el.focus()
          el.setSelectionRange(nextCaret, nextCaret)
        }
      })
    }

    const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
      const items = e.clipboardData?.items
      if (!items) return
      const imageFiles: File[] = []
      for (const item of Array.from(items)) {
        if (item.kind === 'file' && item.type.startsWith('image/')) {
          const f = item.getAsFile()
          if (f) imageFiles.push(f)
        }
      }
      if (imageFiles.length > 0) {
        e.preventDefault()
        for (const f of imageFiles) void uploadImageFile(f)
      }
    }

    const canSend = (composer.trim().length > 0 || pendingImages.length > 0) && runs.length > 0 && !sending
    const showStop = activeRunningIds.length > 0 && !canSend
    const tokens = hasExplicitMention
      ? new Set(Array.from(composer.matchAll(/@([\p{Script=Han}A-Za-z0-9_-]+)/gu), (m) => m[1].toLowerCase()))
      : null
    const mentioned = tokens ? runs.filter((r) =>
      ['所有人', '全体', 'all', r.agent, r.role, formatRole(r.role), r.id].some((v) => v && tokens.has(v.toLowerCase()))
    ) : []
    const recipients = mentioned.length ? mentioned : selectedRuns
    const busyRecipients = recipients.filter((r) => activeRunningIds.includes(r.id))
    const canQueue = busyRecipients.some((r) => r.agent === 'agy' || r.agent === 'codex')
    const allBusyAgy = busyRecipients.length > 0 && busyRecipients.every((r) => r.agent === 'agy')
    const recipientLabel = selectedRuns.length > 2
      ? `${selectedRuns.length} 位成员`
      : selectedRuns.map((r) => formatRole(r.role) || r.agent).join('、')
    const hint = discuss && selectedRuns.length > 1
      ? `和 ${recipientLabel} 讨论 · 先独立回答，再相互回应`
      : canQueue
        ? allBusyAgy
          ? '继续补充，忙碌的成员将在本轮结束后收到…'
          : '继续补充 · Enter 插话，Tab 排队，Shift + Enter 换行'
        : isMultiAgent ? `发给 ${recipientLabel}，输入 @ 临时点名` : `向 ${recipientLabel} 提问…`

    const handleSend = async (queueIfBusy = false) => {
      const text = composer.trim()
      if ((!text && pendingImages.length === 0) || sending) return
      if (text === '/readonly' || text === '/只读') {
        updateDraft({ text: '', workflow: 'readonly' })
        onNotice('已切换为「只读」模式（仅讨论、分析、评审）')
        return
      }
      if (text === '/auto' || text === '/自动') {
        updateDraft({ text: '', workflow: '' })
        onNotice('已切换为「自动」模式（直接协作执行）')
        return
      }
      if (text === '/board' || text === '/看板') {
        updateDraft({ text: '' })
        useAppStore.getState().openBoard('items')
        return
      }
      const imgs = [...pendingImages]
      const tempId = `opt-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`
      const queuedRunIds = new Set((room?.queue ?? []).map((q) => q.run_id))
      const forceQueue = queueIfBusy || discuss || workflow === 'readonly'
      const willQueueAll = recipients.length > 0 && recipients.every((r) => {
        if (r.agent !== 'agy' && r.agent !== 'codex') return false
        const isBusy = activeRunningIds.includes(r.id)
        const hasQueued = queuedRunIds.has(r.id)
        if (!isBusy && !hasQueued) return false
        if (r.agent === 'codex' && isBusy && !forceQueue) return false
        return true
      })
      updateDraft({ sending: true, text: '', images: [] })
      setMentionTrigger(null)
      if (!willQueueAll) {
        onOptimisticSend(tempId, text, imgs)
      }
      try {
        const res = await client.postRoomMessage(taskId, {
          content: text,
          workflow: workflow || undefined,
          policy: policy || undefined,
          target_run_ids: isMultiAgent && !hasExplicitMention && (selection || room) ? selected : undefined,
          audience_run_ids: isMultiAgent && hasExplicitMention ? selected : undefined,
          discuss: discuss || undefined,
          max_rounds: discuss ? maxRounds : undefined,
          queue_if_busy: queueIfBusy || undefined,
          images: imgs.length > 0 ? imgs : undefined,
        })
        updateDraft({ workflow: '', policy: '' })
        if (discuss) changeMode(false)
        if (res.warnings && res.warnings.length > 0) {
          onNotice(`部分角色派发失败：${res.warnings.join('；')}`)
        }
        await onMessageSent(res.message.id)
        setSelection((current) => current === selection ? null : current)
        if (!willQueueAll) onOptimisticSettled(tempId)
      } catch (err) {
        if (!willQueueAll) onOptimisticSettled(tempId)
        updateDraft((current) => ({
          text: [composer, current.text].filter(Boolean).join('\n'),
          images: [...new Set([...imgs, ...current.images])],
        }))
        onNotice(`发送失败：${err instanceof Error ? err.message : String(err)}`)
      } finally {
        updateDraft({ sending: false })
      }
    }

    return (
      <>
        {/* @Mention Autocomplete Popover */}
        {mentionTrigger && mentionOptions.length > 0 && (
          <div
            className="aio-menu-surface absolute bottom-[calc(100%+8px)] left-2 z-30 w-72 max-w-[calc(100%-16px)] overflow-hidden p-1.5"
          >
            <div className="px-2 py-1 text-[10.5px] font-medium" style={{ color: 'var(--text-muted)' }}>
              选择要 @ 的角色（↑↓ 选择，Enter 确认）
            </div>
            <div ref={mentionListRef} className="max-h-[min(14rem,42dvh)] space-y-0.5 overflow-y-auto overscroll-contain">
              {mentionOptions.map((opt, idx) => {
                const active = idx === (mentionIdx % mentionOptions.length)
                return (
                  <button
                    key={opt.key}
                    type="button"
                    onMouseDown={(e) => {
                      e.preventDefault()
                      applyMentionChoice(opt.token)
                    }}
                    onMouseEnter={() => setMentionIdx(idx)}
                    className="flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left transition-colors"
                    style={{
                      backgroundColor: active ? 'var(--accent-soft)' : 'transparent',
                    }}
                  >
                    {opt.isAll ? (
                      <div
                        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border"
                        style={{
                          backgroundColor: 'var(--bg-surface, var(--bg-panel))',
                          borderColor: 'var(--border-subtle)',
                          color: 'var(--text-secondary)',
                        }}
                      >
                        <Users className="h-3.5 w-3.5" />
                      </div>
                    ) : (
                      <AgentAvatar agent={opt.agent} label={opt.label} isDark={isDark} size="sm" />
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span
                          className="truncate text-[12.5px] font-medium"
                          style={{ color: active ? 'var(--accent)' : 'var(--text-primary)' }}
                        >
                          @{opt.token}
                        </span>
                        {!opt.isAll && opt.agent && opt.token !== opt.agent && (
                          <span className="font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                            {opt.agent}
                          </span>
                        )}
                        {opt.isLead && (
                          <span
                            className="inline-flex items-center gap-0.5 rounded-full px-1.5 py-0.5 text-[9.5px] font-medium leading-none"
                            style={{
                              backgroundColor: 'var(--bg-surface, var(--bg-panel))',
                              color: 'var(--accent)',
                            }}
                          >
                            主责
                          </span>
                        )}
                      </div>
                      {opt.desc && (
                        <div className="truncate text-[11px]" style={{ color: 'var(--text-muted)' }}>
                          {opt.desc}
                        </div>
                      )}
                    </div>
                  </button>
                )
              })}
            </div>
          </div>
        )}

        {room && <RoomDeliveryBar room={room} runs={runs} busy={activeRunningIds} onAction={action} onEdit={handleEditQueued} />}
        <div className="aio-composer-card @container relative flex flex-col rounded-[26px]">
          {pendingImages.length > 0 && (
            <div className="flex shrink-0 flex-wrap gap-2 px-4 pt-3">
              {pendingImages.map((imgPath) => {
                const url = client.fsImageURL(imgPath, effectiveWorkDir)
                return (
                  <div
                    key={imgPath}
                    className="relative overflow-hidden rounded-xl border"
                    style={{ borderColor: 'var(--border-subtle)' }}
                  >
                    <img
                      src={url}
                      alt="attached"
                      onClick={() => onLightbox(url)}
                      className="h-12 w-12 cursor-pointer object-cover"
                    />
                    <button
                      type="button"
                      onClick={() => updateDraft(({ images }) => ({ images: images.filter((p) => p !== imgPath) }))}
                      className="absolute right-0.5 top-0.5 rounded-full bg-black/70 p-0.5 text-white hover:bg-black"
                      title="移除图片"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  </div>
                )
              })}
            </div>
          )}

          <textarea
            ref={textareaRef}
            rows={1}
            value={composer}
            onPaste={handlePaste}
            onChange={(e) => {
              const val = e.target.value
              updateDraft({ text: val })
              syncMentionTrigger(val, e.target.selectionStart)
            }}
            onClick={(e) => {
              if (e.currentTarget.value.includes('@')) {
                syncMentionTrigger(e.currentTarget.value, e.currentTarget.selectionStart)
              }
            }}
            onKeyUp={(e) => {
              if (
                mentionTrigger &&
                (e.key === 'ArrowLeft' || e.key === 'ArrowRight' || e.key === 'Home' || e.key === 'End')
              ) {
                syncMentionTrigger(e.currentTarget.value, e.currentTarget.selectionStart)
              }
            }}
            onBlur={() => {
              window.setTimeout(() => setMentionTrigger(null), 120)
            }}
            onKeyDown={(e) => {
              if (mentionTrigger && mentionOptions.length > 0 && !e.nativeEvent.isComposing) {
                if (e.key === 'ArrowDown') {
                  e.preventDefault()
                  moveMentionSelection(1)
                  return
                }
                if (e.key === 'ArrowUp') {
                  e.preventDefault()
                  moveMentionSelection(-1)
                  return
                }
                if (e.key === 'Enter' || e.key === 'Tab') {
                  e.preventDefault()
                  const picked = mentionOptions[mentionIdx % mentionOptions.length]
                  if (picked) applyMentionChoice(picked.token)
                  return
                }
                if (e.key === 'Escape') {
                  e.preventDefault()
                  setMentionTrigger(null)
                  return
                }
              }
              if (e.key === 'Tab' && !e.shiftKey && !e.nativeEvent.isComposing && canSend && canQueue) {
                e.preventDefault()
                void handleSend(true)
                return
              }
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault()
                setMentionTrigger(null)
                void handleSend()
              }
            }}
            placeholder={runs.length ? hint : '请先添加一位成员…'}
            disabled={runs.length === 0}
            className={inputClass + ' [field-sizing:content] min-h-[44px] max-h-[160px] overflow-y-auto placeholder:text-[var(--text-muted)] disabled:opacity-50'}
            style={{ color: 'var(--text-primary)' }}
          />
          {!nativeSizing && (
            <textarea
              ref={measureRef}
              aria-hidden="true"
              tabIndex={-1}
              readOnly
              rows={1}
              value={composer}
              className={inputClass + ' invisible absolute inset-x-0 top-0 h-0 overflow-hidden'}
            />
          )}

          {/* Unified Bottom Action Bar Inside the Rounded Card */}
          <div className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 px-3 pb-2.5 pt-1">
            {/* Attachments, workflow and recipients */}
            <div className="flex min-w-0 flex-wrap items-center gap-1.5">
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                multiple
                className="hidden"
                onChange={(e) => {
                  const files = Array.from(e.target.files ?? [])
                  for (const f of files) void uploadImageFile(f)
                  e.target.value = ''
                }}
              />
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full transition-colors hover:brightness-95"
                style={{
                  backgroundColor: 'var(--bg-surface, var(--bg-panel))',
                  color: 'var(--text-primary)',
                }}
                title="附带图片（也支持 Ctrl+V 粘贴或拖入）"
              >
                <Plus className="h-4 w-4" />
              </button>

              {isMultiAgent && (
                <RoomAudience runs={runs} selected={selected} onChange={changeSelection}
                  discuss={discuss} discussing={Boolean(ongoing)} maxRounds={maxRounds} onMaxRounds={setMaxRounds}
                  onDiscuss={changeDiscussion} onNotice={onNotice} />
              )}
              <div
                role="group"
                aria-label="消息执行模式"
                className="inline-flex h-7 shrink-0 items-center rounded-full p-0.5 text-[11.5px]"
                style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
              >
                <button
                  type="button"
                  disabled={sending || discuss}
                  onClick={() => updateDraft({ workflow: '', policy: '' })}
                  title="自动模式：直接协作执行，严格遵循成员权限"
                  className="h-full rounded-full px-2.5 font-medium transition-colors disabled:opacity-50"
                  style={{
                    backgroundColor: workflow !== 'readonly' && !discuss ? 'var(--bg-elevated)' : 'transparent',
                    color: workflow !== 'readonly' && !discuss ? 'var(--text-primary)' : 'var(--text-muted)',
                  }}
                >
                  自动
                </button>
                <button
                  type="button"
                  disabled={sending || discuss}
                  onClick={() => updateDraft({ workflow: 'readonly', policy: '' })}
                  title="只读模式：仅讨论、分析或评审，不修改文件或提交"
                  className="h-full rounded-full px-2.5 font-medium transition-colors disabled:opacity-50"
                  style={{
                    backgroundColor: workflow === 'readonly' || discuss ? 'var(--bg-elevated)' : 'transparent',
                    color: workflow === 'readonly' || discuss ? 'var(--accent)' : 'var(--text-muted)',
                  }}
                >
                  只读
                </button>
              </div>
            </div>

            {/* Bottom-Right: Workspace + Members + Shell + Circular Send/Stop */}
            <div className="ml-auto flex shrink-0 items-center gap-1">
              <button type="button" title="工作项与验收" aria-label="工作项与验收"
                className="flex h-7 w-7 items-center justify-center rounded-full text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]"
                onClick={() => useAppStore.getState().openBoard('items')}>
                <ListChecks className="h-3.5 w-3.5" />
              </button>
              {workspaceName && (
                <button
                  type="button"
                  onClick={() => worktreePath && void togglePanel('editor')}
                  className="inline-flex h-7 max-w-[160px] @max-[380px]:hidden items-center gap-1.5 rounded-full px-2 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)] @max-[620px]:max-w-8 @max-[620px]:gap-0"
                  style={{ color: 'var(--text-muted)' }}
                  title={
                    worktreePath
                      ? `工作空间：${workspaceName}\n${worktreePath}${branch ? `\n分支：${branch}` : ''}${gitCount > 0 ? `\n${gitCount} 处变更` : ''}\n点击查看代码与改动 (Alt+2)`
                      : workspaceName
                  }
                >
                  <Folder className="h-3 w-3 shrink-0 opacity-70" />
                  <span className="truncate @max-[620px]:sr-only">{workspaceName}</span>
                  {gitCount > 0 && (
                    <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-blue-500" />
                  )}
                </button>
              )}

              {membersControl}

              <button
                type="button"
                onClick={() => void togglePanel('terminal')}
                className="flex h-7 w-7 items-center justify-center rounded-full transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-secondary)' }}
                title="Shell 终端 (Alt+3)"
              >
                <TerminalIcon className="h-3.5 w-3.5" />
              </button>

              {showStop ? (
                <button
                  type="button"
                  disabled={stoppingRunId !== null}
                  onClick={() => onInterruptRuns(activeRunningIds)}
                  className="ml-1 flex h-8 w-8 items-center justify-center rounded-full transition hover:opacity-90 disabled:opacity-40"
                  style={{
                    backgroundColor: 'var(--text-primary)',
                    color: 'var(--bg-canvas)',
                  }}
                  title="停止生成，并取消这些成员的排队消息"
                >
                  {stoppingRunId ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Square className="h-3 w-3 fill-current" />
                  )}
                </button>
              ) : (
                <button
                  type="button"
                  disabled={!canSend}
                  onClick={() => void handleSend()}
                  className="aio-btn-primary ml-1 flex h-8 w-8 items-center justify-center rounded-full disabled:opacity-25"
                  title={canQueue ? (allBusyAgy ? '加入排队，本轮结束后发送 (Enter)' : '发送补充 (Enter) · 排队到下一轮 (Tab)') : '发送消息 (Enter)'}
                >
                  {sending ? (
                    <Loader2 className="h-4 w-4 animate-spin" />
                  ) : (
                    <ArrowUp className="h-4 w-4" />
                  )}
                </button>
              )}
            </div>
          </div>
        </div>
      </>
    )
  }),
)
