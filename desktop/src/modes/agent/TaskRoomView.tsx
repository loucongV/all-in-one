import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import {
  AlertCircle,
  ArrowDown,
  ChevronUp,
  Plus,
  Users,
} from 'lucide-react'
import { AgentAvatar } from '../../components/AgentAvatar'
import { FormattedMarkdown } from '../../components/FormattedMarkdown'
import { isImagePath } from '../../components/ImagePreview'
import type { DaemonClient } from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import { getThemePreset } from '../../theme/presets'
import type {
  AgentProtoEvent,
  RoomMessage,
  Run,
  RunEventsSnapshot,
  TaskRoomPayload,
} from '../../types'
import { formatTime, runLabel } from '../../utils/format'
import {
  LiveActivityTrace,
  LiveApprovalCard,
  projectLiveRunState,
  type LiveRunState,
} from './LiveActivityTrace'
import { RoomComposer, type RoomComposerHandle } from './RoomComposer'
import { QuestionCard } from './QuestionCard'
import { RoomMessageRow } from './RoomMessageRow'
import { SessionTelemetryBar } from './SessionTelemetryBar'

const INITIAL_VISIBLE_MESSAGES = 30
const LOAD_MORE_STEP = 30

interface TaskRoomViewProps {
  client: DaemonClient
  taskId: string
  runs: Run[]
  leadRunId?: string
  worktreePath?: string
  workspaceName?: string
  branch?: string
  membersControl?: ReactNode
  onOpenAddAgent: () => void
}

export function TaskRoomView({
  client,
  taskId,
  runs,
  leadRunId,
  worktreePath,
  workspaceName,
  branch,
  membersControl,
  onOpenAddAgent,
}: TaskRoomViewProps) {
  const roomRevision = useAppStore((s) => s.roomRevision)
  const theme = useAppStore((s) => s.theme)
  const isDark = getThemePreset(theme).isDark

  const [room, setRoom] = useState<TaskRoomPayload | null>(null)
  const [optimisticMsgs, setOptimisticMsgs] = useState<RoomMessage[]>([])
  const [loading, setLoading] = useState(true)
  const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE_MESSAGES)
  const [lightboxURL, setLightboxURL] = useState<string | null>(null)
  useEffect(() => {
    if (!lightboxURL) return
    const close = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.stopImmediatePropagation()
      setLightboxURL(null)
    }
    window.addEventListener('keydown', close, true)
    return () => window.removeEventListener('keydown', close, true)
  }, [lightboxURL])
  const [stoppingRunId, setStoppingRunId] = useState<string | null>(null)
  const [resolvingApprovalId, setResolvingApprovalId] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)

  const [liveStates, setLiveStates] = useState<Record<string, LiveRunState>>({})
  const subscriptions = useRef(new Map<string, () => void>())
  // Track the highest turn_complete seq already committed into room.messages per run
  // so the live bubble stays mounted until room.messages commits in the exact same React render.
  const [settledSeqByRun, setSettledSeqByRun] = useState<Record<string, number>>({})

  const scrollRef = useRef<HTMLDivElement | null>(null)
  const contentRef = useRef<HTMLDivElement | null>(null)
  const composerRef = useRef<RoomComposerHandle | null>(null)
  const followBottomRef = useRef(true)
  const lastScrollTopRef = useRef(0)
  const touchYRef = useRef<number | null>(null)
  const showJumpBottomRef = useRef(false)
  const [showJumpBottom, setShowJumpBottom] = useState(false)
  const prependAnchorRef = useRef<{ scrollHeight: number; scrollTop: number } | null>(null)

  const pauseFollowing = useCallback(() => {
    followBottomRef.current = false
  }, [])

  const updateJumpButton = useCallback((visible: boolean) => {
    if (showJumpBottomRef.current === visible) return
    showJumpBottomRef.current = visible
    setShowJumpBottom(visible)
  }, [])

  const scrollToBottom = useCallback(() => {
    const el = scrollRef.current
    if (!el) return
    followBottomRef.current = true
    el.scrollTop = el.scrollHeight
    lastScrollTopRef.current = el.scrollTop
    updateJumpButton(false)
  }, [updateJumpButton])

  const effectiveWorkDir = worktreePath || runs[0]?.worktree_path || (room?.task.id === taskId && room.task.worktree_path) || ''
  const memberDirs = useMemo(() => new Map(runs.map((r) => [r.id, r.worktree_path])), [runs])
  const isMultiAgent = runs.length > 1

  const pendingTransfer = useRef<string | undefined>(undefined)
  const activeTaskIdRef = useRef(taskId)
  activeTaskIdRef.current = taskId
  const activeClientRef = useRef(client)
  activeClientRef.current = client

  const fetchRoom = useMemo(() => {
    let inFlight: Promise<void> | undefined
    let dirty = false
    const completions = new Map<string, number>()
    return (settled?: { runId: string; seq: number }) => {
      if (settled) completions.set(settled.runId, Math.max(completions.get(settled.runId) ?? 0, settled.seq))
      dirty = true
      if (inFlight) return inFlight
      const isCurrent = () => activeTaskIdRef.current === taskId && activeClientRef.current === client
      const refresh = async () => {
        while (dirty && isCurrent()) {
          dirty = false
          const batch = new Map(completions)
          try {
            const data = await client.getTaskRoom(taskId)
            if (!isCurrent() || data.task?.id !== taskId) return
            const target = pendingTransfer.current && data.messages?.find(
              (message) => message.work_task_id && message.reply_to === pendingTransfer.current,
            )?.work_task_id
            if (target) {
              const app = useAppStore.getState()
              await app.refreshAll()
              if (isCurrent() && useAppStore.getState().activeContextId === 'task:' + taskId) {
                pendingTransfer.current = undefined
                app.selectContext('task:' + target, 'agent')
                return
              }
            }
            setRoom((prev) => {
              if (prev && prev.task?.id === data.task?.id) {
                const prevMsgs = prev.messages ?? []
                const nextMsgs = data.messages ?? []
                if (prevMsgs.length === nextMsgs.length) {
                  const pLast = prevMsgs[prevMsgs.length - 1]
                  const nLast = nextMsgs[nextMsgs.length - 1]
                  if (
                    JSON.stringify(prev.queue) === JSON.stringify(data.queue) &&
                    JSON.stringify(prev.discussion) === JSON.stringify(data.discussion) &&
                    JSON.stringify(prev.default_run_ids) === JSON.stringify(data.default_run_ids) &&
                    pLast?.id === nLast?.id &&
                    pLast?.content === nLast?.content &&
                    (pLast?.thinking ?? '') === (nLast?.thinking ?? '') &&
                    (pLast?.tools?.length ?? 0) === (nLast?.tools?.length ?? 0)
                  ) {
                    return prev
                  }
                }
              }
              return data
            })
            if (batch.size > 0) {
              for (const [id, seq] of batch) if (completions.get(id) === seq) completions.delete(id)
              setSettledSeqByRun((prev) => {
                const next = { ...prev }
                for (const [id, seq] of batch) next[id] = Math.max(next[id] ?? 0, seq)
                return next
              })
            }
          } catch {
            // Retry on the next room update.
          } finally {
            if (isCurrent()) setLoading(false)
          }
        }
      }
      inFlight = refresh().finally(() => { inFlight = undefined })
      return inFlight
    }
  }, [client, taskId])

  useEffect(() => {
    activeTaskIdRef.current = taskId
    pendingTransfer.current = undefined
    setRoom(null)
    setLoading(true)
    setOptimisticMsgs([])
    setVisibleCount(INITIAL_VISIBLE_MESSAGES)
    setLiveStates({})
    setSettledSeqByRun({})
    followBottomRef.current = true
    lastScrollTopRef.current = 0
    touchYRef.current = null
    updateJumpButton(false)
    prependAnchorRef.current = null
    void fetchRoom()
  }, [taskId, client, fetchRoom, updateJumpButton])

  // Subscribe to real-time structured protocol events for every structured-capable run
  const structuredRunKey = runs
    .filter((r) => r.exec_mode === 'structured' || r.agent === 'codex' || r.agent === 'agy')
    .map((r) => r.id)
    .sort()
    .join(',')

  useEffect(() => {
    const active = subscriptions.current
    return () => {
      for (const stop of active.values()) stop()
      active.clear()
    }
  }, [client, taskId])

  useEffect(() => {
    const ids = new Set(structuredRunKey.split(',').filter(Boolean))
    for (const [rid, stop] of subscriptions.current) {
      if (ids.has(rid)) continue
      stop()
      subscriptions.current.delete(rid)
      setLiveStates((prev) => {
        const next = { ...prev }
        delete next[rid]
        return next
      })
    }
    for (const rid of ids) {
      if (subscriptions.current.has(rid)) continue
      let disposed = false
      let unsubscribe: (() => void) | undefined
      let frame = 0
      let idleSeq = 0
      let lastSeq = 0
      subscriptions.current.set(rid, () => {
        disposed = true
        unsubscribe?.()
        cancelAnimationFrame(frame)
      })
      const seqMap = new Map<number, AgentProtoEvent>()
      const publish = () => {
        if (disposed || frame) return
        frame = requestAnimationFrame(() => {
          frame = 0
          const sorted = Array.from(seqMap.values()).sort((a, b) => a.seq - b.seq)
          const state = projectLiveRunState(sorted, idleSeq)
          setLiveStates((prev) => ({ ...prev, [rid]: state }))
        })
      }
      let lastUsageEv: AgentProtoEvent | null = null
      const mergeEvents = (incoming: AgentProtoEvent[]) => {
        if (disposed || incoming.length === 0) return
        let changed = false
        let resetBoundary = 0
        for (const ev of incoming) {
          lastSeq = Math.max(lastSeq, ev.seq)
          if (ev.usage && (!lastUsageEv || ev.seq > lastUsageEv.seq)) {
            const isAgySummary = ev.agent === 'agy' && !ev.item_id && !ev.usage.context_tokens && !ev.usage.context_window
            if (!isAgySummary || !lastUsageEv) {
              lastUsageEv = ev
            }
          }
          if (ev.type === 'turn_start' && ev.seq > resetBoundary) {
            resetBoundary = ev.seq
          }
          if (!seqMap.has(ev.seq)) {
            seqMap.set(ev.seq, ev)
            changed = true
          }
        }
        if (!changed) return
        // Trim historical turns from live memory so 4,000+ event sessions stay O(current_turn)
        if (resetBoundary > 0 && seqMap.size > 200) {
          for (const k of seqMap.keys()) {
            if (k < resetBoundary && (!lastUsageEv || k !== lastUsageEv.seq)) {
              seqMap.delete(k)
            }
          }
        }
        publish()
      }

      const reconcileIdle = (snap: RunEventsSnapshot) => {
        if (disposed || snap.busy || !snap.last_seq || snap.pending_approvals?.length) return
        if (idleSeq < snap.last_seq) {
          idleSeq = snap.last_seq
          publish()
        }
      }

      void client
        .getRunEvents(rid, 0, true)
        .then((snap) => {
          if (disposed) return
          reconcileIdle(snap)
          const snapEvents = snap.events ?? []
          // Any turn_complete already present in the initial snapshot is already persisted in room.jsonl
          let maxCompletedSeq = 0
          for (const ev of snapEvents) {
            if (ev.type === 'turn_complete' && ev.seq > maxCompletedSeq) {
              maxCompletedSeq = ev.seq
            }
          }
          if (maxCompletedSeq > 0) {
            setSettledSeqByRun((prev) =>
              (prev[rid] ?? 0) >= maxCompletedSeq ? prev : { ...prev, [rid]: maxCompletedSeq },
            )
          }
          mergeEvents(snapEvents)
          lastSeq = snap.last_seq || 0
          let reconnecting = false
          unsubscribe = client.subscribeRunEvents(rid, snap.last_seq || 0, (ev) => {
            mergeEvents([ev])
            if (ev.type === 'turn_complete') {
              void fetchRoom({ runId: rid, seq: ev.seq })
            }
          }, (connected) => {
            if (connected && reconnecting) {
              void client.getRunEvents(rid, lastSeq).then((current) => {
                reconcileIdle(current)
                mergeEvents(current.events ?? [])
              }).catch(() => {})
            }
            reconnecting = !connected
          })
        })
        .catch(() => {
          // ignore transient error
        })
    }

  }, [client, structuredRunKey, fetchRoom])

  useEffect(() => {
    if (roomRevision > 0) {
      void fetchRoom()
    }
  }, [roomRevision, fetchRoom])

  const serverMessages = room?.task?.id === taskId ? (room.messages ?? []) : []
  const messages = useMemo(() => {
    if (optimisticMsgs.length === 0) return serverMessages
    // Drop any optimistic message once the persisted user message with matching content arrives
    const recentServer = serverMessages.slice(-6)
    const pending = optimisticMsgs.filter(
      (opt) =>
        !recentServer.some(
          (sm) =>
            sm.kind === 'user' &&
            sm.content === opt.content &&
            (sm.images?.length ?? 0) === (opt.images?.length ?? 0),
        ),
    )
    if (pending.length === 0) return serverMessages
    return [...serverMessages, ...pending]
  }, [serverMessages, optimisticMsgs])

  const msgCount = messages.length
  const hiddenCount = Math.max(0, msgCount - visibleCount)

  const answered = useMemo(() => new Set(messages.map((m) => m.reply_to).filter(Boolean)), [messages])
  const visibleMessages = useMemo(() => {
    if (messages.length <= visibleCount) return messages
    return messages.slice(messages.length - visibleCount)
  }, [messages, visibleCount])

  const loadOlderMessages = useCallback(() => {
    const el = scrollRef.current
    if (el) {
      prependAnchorRef.current = {
        scrollHeight: el.scrollHeight,
        scrollTop: el.scrollTop,
      }
    }
    setVisibleCount((c) => c + LOAD_MORE_STEP)
  }, [])

  // Preserve exact scroll offset after prepending older messages
  useLayoutEffect(() => {
    const anchor = prependAnchorRef.current
    const el = scrollRef.current
    if (!anchor || !el) return
    prependAnchorRef.current = null
    const delta = el.scrollHeight - anchor.scrollHeight
    if (delta > 0) {
      el.scrollTop = anchor.scrollTop + delta
      lastScrollTopRef.current = el.scrollTop
    }
  }, [visibleMessages.length])

  const syncScrollPosition = useCallback(() => {
    const el = scrollRef.current
    if (!el || prependAnchorRef.current) return
    const curTop = el.scrollTop
    const dist = el.scrollHeight - curTop - el.clientHeight

    if (followBottomRef.current && dist > 1) {
      el.scrollTop = el.scrollHeight
    }
    lastScrollTopRef.current = el.scrollTop
    updateJumpButton(!followBottomRef.current && dist > 1)
  }, [updateJumpButton])

  const handleScroll = useCallback(() => {
    const el = scrollRef.current
    if (el && el.scrollTop > lastScrollTopRef.current && el.scrollHeight - el.scrollTop - el.clientHeight <= 2) {
      followBottomRef.current = true
    }
    syncScrollPosition()
    if (el && !followBottomRef.current && el.scrollTop < 72 && hiddenCount > 0 && !prependAnchorRef.current) {
      loadOlderMessages()
    }
  }, [hiddenCount, loadOlderMessages, syncScrollPosition])

  const flashNotice = useCallback((msg: string) => {
    setNotice(msg)
    window.setTimeout(() => setNotice((cur) => (cur === msg ? null : cur)), 3200)
  }, [])

  const handleCompacted = useCallback(
    (msg: string) => {
      flashNotice(msg)
      void fetchRoom()
    },
    [flashNotice, fetchRoom],
  )

  const hasPendingHandoff = useCallback(
    (runId: string, st?: LiveRunState): boolean => {
      const done = st?.lastCompleted
      if (!done) return false
      if ((settledSeqByRun[runId] ?? 0) >= done.seq) return false
      // If roomRevision already delivered the persisted message before fetchRoom settled, suppress immediately
      const tail = serverMessages.slice(-4)
      const trimmed = done.streamingText.trim()
      if (
        trimmed &&
        tail.some(
          (m) => m.kind === 'agent' && m.sender_run_id === runId && m.content.trim() === trimmed,
        )
      ) {
        return false
      }
      return true
    },
    [settledSeqByRun, serverMessages],
  )

  const liveVisibleRuns = useMemo(() => {
    return runs.filter((r) => {
      const st = liveStates[r.id]
      if (st?.interrupted && !st.busy) return false
      if (st && (st.busy || st.approvals.length > 0 || st.errors.length > 0)) return true
      if (hasPendingHandoff(r.id, st)) return true
      return r.status === 'running' || r.status === 'starting' || r.status === 'waiting_input'
    })
  }, [runs, liveStates, hasPendingHandoff])

  const hasStreamContent = messages.length > 0 || liveVisibleRuns.length > 0
  useLayoutEffect(() => {
    const inner = contentRef.current
    if (!inner) return
    syncScrollPosition()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(syncScrollPosition)
    ro.observe(inner)
    if (scrollRef.current) ro.observe(scrollRef.current)
    return () => ro.disconnect()
  }, [loading, hasStreamContent, taskId, syncScrollPosition])

  const activeRunningIds = useMemo(() => {
    return liveVisibleRuns
      .filter((r) => {
        const st = liveStates[r.id]
        return st?.busy || (!st?.interrupted && (r.status === 'running' || r.status === 'starting'))
      })
      .map((r) => r.id)
  }, [liveVisibleRuns, liveStates])

  const defaultRunIds = useMemo(() => {
    const current = room?.task.id === taskId ? room : null
    const active = runs.filter((r) => r.status !== 'stopped')
    const ids = new Set(active.map((r) => r.id))
    const defaults = current?.default_run_ids?.filter((id) => ids.has(id))
    if (defaults?.length) return defaults
    // Older daemons don't expose default_run_ids.
    const reverse = current?.messages?.slice().reverse()
    const last = reverse?.find((m) => m.kind === 'user')
    const previous = last?.target_run_ids?.filter((id) => ids.has(id))
    if (previous && previous.length > 1) return previous
    if (leadRunId && ids.has(leadRunId)) return [leadRunId]
    const recent = reverse?.find((m) => m.sender_run_id && ids.has(m.sender_run_id))
    const fallback = previous?.[0] ?? recent?.sender_run_id ?? active[0]?.id ?? runs[0]?.id
    return fallback ? [fallback] : []
  }, [taskId, room, runs, leadRunId])

  const handleInsertMention = useCallback((token: string) => {
    composerRef.current?.insertMention(token)
  }, [])

  const handleDrop = useCallback((e: React.DragEvent<HTMLDivElement>) => {
    const files = Array.from(e.dataTransfer?.files ?? []).filter((f) => f.type.startsWith('image/'))
    if (files.length === 0) return
    e.preventDefault()
    composerRef.current?.addImageFiles(files)
  }, [])

  const handleOptimisticSend = useCallback(
    (tempId: string, content: string, images: string[]) => {
      scrollToBottom()
      const optMsg: RoomMessage = {
        id: tempId,
        task_id: taskId,
        round: room?.relay?.round ?? 0,
        kind: 'user',
        sender_label: '你',
        content,
        images: images.length > 0 ? images : undefined,
        created_at: new Date().toISOString(),
      }
      setOptimisticMsgs((prev) => [...prev, optMsg])
    },
    [taskId, room?.relay?.round, scrollToBottom],
  )

  const handleOptimisticSettled = useCallback((tempId: string) => {
    setOptimisticMsgs((prev) => prev.filter((m) => m.id !== tempId))
  }, [])

  const handleInterruptRuns = useCallback(
    (runIds: string[]) => {
      if (runIds.length === 0) return
      setStoppingRunId(runIds[0])
      void Promise.all(
        runIds.map((rid) =>
          client.interruptRun(rid).catch((err) => {
            flashNotice(`停止失败：${err instanceof Error ? err.message : String(err)}`)
          }),
        ),
      ).finally(() => setStoppingRunId(null))
    },
    [client, flashNotice],
  )

  const handleApproval = async (
    runId: string,
    approvalId: string,
    decision: 'accept' | 'acceptForSession' | 'decline',
  ) => {
    setResolvingApprovalId(approvalId)
    try {
      await client.respondRunApproval(runId, approvalId, decision)
    } catch (err) {
      flashNotice(`审批处理失败：${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setResolvingApprovalId(null)
    }
  }

  const handleResume = useCallback(
    async (message: RoomMessage) => {
      try {
        const result = await client.resumeIncompleteTurn(message)
        if (result.warnings?.length) flashNotice(result.warnings.join('，'))
        scrollToBottom()
      } catch (err) {
        flashNotice(err instanceof Error ? err.message : String(err))
      } finally {
        await fetchRoom()
      }
    },
    [client, fetchRoom, flashNotice, scrollToBottom],
  )

  const handleManualForward = useCallback(
    (msgId: string, targetRunId: string, label: string) => {
      void client
        .manualRelayMessage(taskId, { message_id: msgId, target_run_id: targetRunId })
        .then(async () => {
          await fetchRoom()
          flashNotice(`已转发给 ${label}`)
        })
        .catch((err) => {
          flashNotice(`转发失败：${err instanceof Error ? err.message : String(err)}`)
        })
    },
    [client, taskId, fetchRoom, flashNotice],
  )

  const openArtifact = useCallback(
    (name: string, replyDir?: string) => {
      if (room?.artifacts_dir && isImagePath(name)) {
        useAppStore.getState().openFilePreview({ path: name, rootDir: room.artifacts_dir })
        return
      }
      void client
        .readTaskArtifact(taskId, name)
        .then((res) => {
          const app = useAppStore.getState()
          if (app.client !== client || !app.tasks.some((task) => task.id === taskId)) return
          app.openFilePreview({
            path: res.path || name,
            // Saved replies keep the sender's link base, independent of their archive location.
            rootDir: /^round-\d+-/.test(name) ? replyDir : undefined,
            title: res.name || name,
            inlineContent: res.content,
          }, 'task:' + taskId)
        })
        .catch((err) => {
          const app = useAppStore.getState()
          if (app.client === client && app.activeContextId === 'task:' + taskId) {
            flashNotice(`无法读取文档：${err instanceof Error ? err.message : String(err)}`)
          }
        })
    },
    [client, taskId, flashNotice, room?.artifacts_dir],
  )

  return (
    <div
      className="relative flex h-full min-h-0 flex-col overflow-hidden"
      style={{ backgroundColor: 'var(--bg-canvas)' }}
    >
      {/* Main Unified Structured Stream (DeepSeek-style Centered Reading Rail) */}
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        tabIndex={0}
        onKeyDown={(e) => {
          if (['ArrowUp', 'PageUp', 'Home'].includes(e.key) || (e.key === ' ' && e.shiftKey)) pauseFollowing()
        }}
        onPointerDown={(e) => {
          const el = e.currentTarget
          if (e.pointerType === 'mouse' && e.clientX >= el.getBoundingClientRect().left + el.clientWidth) pauseFollowing()
        }}
        onWheel={(event) => {
          if (event.deltaY < 0 && !event.ctrlKey && event.currentTarget.scrollTop > 0) pauseFollowing()
        }}
        onTouchStart={(event) => { touchYRef.current = event.touches[0]?.clientY ?? null }}
        onTouchMove={(event) => {
          const currentY = event.touches[0]?.clientY
          if (currentY == null || event.touches.length !== 1) return
          if (touchYRef.current !== null && currentY > touchYRef.current && event.currentTarget.scrollTop > 0) pauseFollowing()
          touchYRef.current = currentY
        }}
        onDragOver={(e) => e.preventDefault()}
        onDrop={handleDrop}
        className="min-h-0 flex-1 overflow-y-auto px-6 pb-4 pt-5"
        style={{ overflowAnchor: showJumpBottom ? 'auto' : 'none' }}
      >
        {loading && messages.length === 0 ? (
          <div className="py-12 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
            加载对话记录…
          </div>
        ) : messages.length === 0 && liveVisibleRuns.length === 0 ? (
          <div className="mx-auto flex h-full max-w-lg flex-col items-center justify-center py-12 text-center">
            <div
              className="mb-3 flex h-10 w-10 items-center justify-center rounded-xl border"
              style={{ backgroundColor: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
            >
              <Users className="h-5 w-5" style={{ color: 'var(--text-secondary)' }} />
            </div>
            <p className="text-sm font-medium" style={{ color: 'var(--text-primary)' }}>
              {isMultiAgent ? '项目群聊已就绪' : runs[0] ? `${runLabel(runs[0])} 已就绪` : '会话已就绪'}
            </p>
            <p className="mt-1.5 text-xs leading-relaxed" style={{ color: 'var(--text-muted)' }}>
              {isMultiAgent
                ? '直接在下方发消息或用 @角色 指派任务，群内上下文自动同步。'
                : '直接在下方发消息即可开始协作，支持 Ctrl+V 粘贴或拖入截图。'}
            </p>
            {runs.length < 2 && (
              <button
                type="button"
                onClick={onOpenAddAgent}
                className="mt-4 flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs transition-colors hover:bg-[var(--bg-hover)]"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-primary)' }}
              >
                <Plus className="h-3.5 w-3.5" />
                拉入其他角色（如 QA / 架构）
              </button>
            )}
          </div>
        ) : (
          <div ref={contentRef} className="mx-auto w-full max-w-[820px] space-y-6 pb-2">
            {/* Progressive History Loader (keeps DOM tiny even in 600+ message rooms) */}
            {hiddenCount > 0 && (
              <div className="flex justify-center pt-1">
                <button
                  type="button"
                  onClick={loadOlderMessages}
                  className="inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-[12px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                  style={{
                    backgroundColor: 'var(--bg-elevated)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-secondary)',
                  }}
                >
                  <ChevronUp className="h-3.5 w-3.5 opacity-75" />
                  <span>
                    加载更早的 {Math.min(LOAD_MORE_STEP, hiddenCount)} 条消息（还有 {hiddenCount} 条历史）
                  </span>
                </button>
              </div>
            )}

            {visibleMessages.map((m: RoomMessage, idx) => {
              const prevTime = idx > 0 ? formatTime(visibleMessages[idx - 1].created_at) : ''
              const curTime = formatTime(m.created_at)
              const showTimeDivider = idx === 0 || (curTime !== '' && curTime !== prevTime)
              if (m.questions?.length) {
                return (
                  <QuestionCard key={m.id} agent={m.sender_label} questions={m.questions} nonblocking
                    answered={answered.has(m.id)}
                    unavailable={!runs.some((r) => r.id === m.sender_run_id && r.status !== 'stopped')}
                    onAnswer={async (answers) => {
                      const res = await client.answerRoomQuestion(taskId, m.id, answers)
                      if (!res.saved) flashNotice('回答已发出，但未能保存到对话，请勿重复提交。')
                      else if (res.queued) flashNotice('回答已加入队列')
                      void fetchRoom()
                    }} />
                )
              }
              return (
                <RoomMessageRow
                  key={m.id}
                  message={m}
                  showTimeDivider={showTimeDivider}
                  curTime={curTime}
                  runs={runs}
                  isMultiAgent={isMultiAgent}
                  isDark={isDark}
                  effectiveWorkDir={memberDirs.get(m.sender_run_id ?? '') || effectiveWorkDir}
                  client={client}
                  onInsertMention={handleInsertMention}
                  onLightbox={setLightboxURL}
                  onManualForward={handleManualForward}
                  onResume={
                    m.can_resume && m.id === messages.at(-1)?.id &&
                    runs.some((run) => run.id === m.sender_run_id && run.status === 'error') &&
                    !room?.queue?.some((item) => item.run_id === m.sender_run_id)
                      ? handleResume
                      : undefined
                  }
                  onOpenArtifact={openArtifact}
                  onExpandTrace={pauseFollowing}
                />
              )
            })}

            {/* Live In-Flight Agent Replies (atomic 1-for-1 handoff with persisted room.messages) */}
            {liveVisibleRuns.map((r) => {
              const st = liveStates[r.id]
              const handoff = !st?.busy && hasPendingHandoff(r.id, st) ? st?.lastCompleted : undefined
              const isRunning = !handoff && activeRunningIds.includes(r.id) && !st?.approvals.some((a) => !a.nonblocking)
              const thinkingText = handoff ? handoff.thinking : (st?.thinking ?? '')
              const toolsList = handoff ? handoff.tools : (st?.tools ?? [])
              const answerText = handoff ? handoff.streamingText : (st?.streamingText ?? '')
              const label = runLabel(r)
              const traceKey = handoff ? `turn-${handoff.turnSeq}` : `turn-${st?.turnSeq ?? 0}`
              return (
                <div key={`live-${r.id}`} className="w-full">
                  <div className="mb-2 flex items-center gap-2 text-[13px]" style={{ color: 'var(--text-muted)' }}>
                    <AgentAvatar agent={r.agent} label={label} isDark={isDark} size="sm" />
                    <span className="font-medium" style={{ color: 'var(--text-secondary)' }}>
                      {label}
                    </span>
                    {st?.model && <span className="font-mono text-[10.5px] opacity-70">{st.model}</span>}
                  </div>

                  <LiveActivityTrace
                    key={traceKey}
                    thinking={thinkingText}
                    tools={toolsList}
                    running={isRunning}
                    incomplete={Boolean(handoff?.incompleteReason)}
                    onExpand={pauseFollowing}
                  />

                  {answerText && (
                    <div className="w-full">
                      <FormattedMarkdown text={answerText} rootDir={r.worktree_path || effectiveWorkDir} onLightbox={setLightboxURL} />
                    </div>
                  )}

                  {handoff?.incompleteReason && (
                    <div className="mt-2 text-[13px] text-[var(--text-secondary)]">{handoff.incompleteReason}</div>
                  )}
                  {st?.errors && st.errors.length > 0 && (
                    <div className="mt-2 rounded-xl border border-rose-500/30 bg-rose-500/8 px-3 py-2 text-xs text-rose-500">
                      {st.errors.map((err, i) => (
                        <div key={i} className="flex items-start gap-2">
                          <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                          <span className="whitespace-pre-wrap break-words">{err}</span>
                        </div>
                      ))}
                    </div>
                  )}

                  {st?.approvals.map((appr) => appr.kind === 'user_input' ? (
                    <QuestionCard key={appr.id} agent={label} questions={appr.questions ?? []}
                      nonblocking={appr.nonblocking}
                      onAnswer={async (answers) => { await client.answerRunQuestion(r.id, appr.id, answers) }} />
                  ) : (
                    <LiveApprovalCard
                      key={appr.id}
                      approval={appr}
                      agentLabel={label}
                      resolving={resolvingApprovalId === appr.id}
                      onResolve={(decision) => void handleApproval(r.id, appr.id, decision)}
                    />
                  ))}
                </div>
              )
            })}
          </div>
        )}
      </div>

      {/* Transient Feedback Notice */}
      {notice && (
        <div className="px-6 pb-1.5">
          <div
            className="mx-auto w-full max-w-[820px] rounded-xl border px-3 py-1.5 text-[11.5px]"
            style={{
              backgroundColor: 'var(--bg-chrome)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-secondary)',
            }}
          >
            {notice}
          </div>
        </div>
      )}

      {/* DeepSeek / Qwen-Style Centered Rounded Composer Card (Isolated State!) */}
      <div
        className="shrink-0 px-6 pb-4 pt-1 max-[620px]:pl-2 max-[620px]:pr-5"
        onDragOver={(e) => e.preventDefault()}
        onDrop={handleDrop}
      >
        <div className="relative mx-auto w-full max-w-[820px]">
          <SessionTelemetryBar
            client={client}
            runs={runs}
            liveStates={liveStates}
            workDir={effectiveWorkDir}
            isDark={isDark}
            runLabel={runLabel}
            onCompacted={handleCompacted}
          />

          {showJumpBottom && (
            <button
              type="button"
              onClick={scrollToBottom}
              className="absolute -top-11 right-2 z-20 flex h-8 w-8 items-center justify-center rounded-full border shadow-md transition hover:scale-105 active:scale-95"
              style={{
                backgroundColor: 'var(--bg-elevated)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
              title="回到底部"
            >
              <ArrowDown className="h-4 w-4" />
            </button>
          )}

          <RoomComposer
            key={taskId}
            ref={composerRef}
            client={client}
            taskId={taskId}
            runs={runs}
            leadRunId={leadRunId}
            defaultRunIds={defaultRunIds}
            room={room?.task.id === taskId ? room : null}
            activeRunningIds={activeRunningIds}
            stoppingRunId={stoppingRunId}
            worktreePath={worktreePath}
            effectiveWorkDir={effectiveWorkDir}
            workspaceName={workspaceName}
            branch={branch}
            isDark={isDark}
            membersControl={membersControl}
            onOptimisticSend={handleOptimisticSend}
            onOptimisticSettled={handleOptimisticSettled}
            onMessageSent={async (id) => {
              if (id && room && !room.task.project_id) pendingTransfer.current = id
              await fetchRoom()
            }}
            onInterruptRuns={handleInterruptRuns}
            onNotice={flashNotice}
            onLightbox={setLightboxURL}
          />
        </div>
      </div>

      {/* Image Lightbox */}
      {lightboxURL && (
        <div
          onClick={() => setLightboxURL(null)}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-6"
        >
          <img
            src={lightboxURL}
            alt="preview"
            onClick={(e) => e.stopPropagation()}
            className="max-h-[90vh] max-w-[90vw] rounded-xl border object-contain shadow-2xl"
            style={{ borderColor: 'var(--border-strong)' }}
          />
        </div>
      )}
    </div>
  )
}
