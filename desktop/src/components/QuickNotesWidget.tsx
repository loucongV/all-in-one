import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Check,
  Copy,
  Pencil,
  Pin,
  Plus,
  Search,
  StickyNote,
  Terminal as TerminalIcon,
  Trash2,
  X,
} from 'lucide-react'
import { findLeafByPaneId } from '../modes/terminal/paneTree'
import { resolveContextFromState, useAppStore } from '../stores/appStore'

interface NoteItem {
  id: string
  title: string
  content: string
  pinned?: boolean
  updatedAt: number
}

interface StoredNotes {
  items: NoteItem[]
  scratchpad: string
}

const STORAGE_KEY = 'aio_quick_notes_v1'
const SIZE_STORAGE_KEY = 'aio_quick_notes_size_v2'
const DEFAULT_SIZE = { width: 400, height: 460 }

function migrateScratchpadIntoItems(data: StoredNotes): StoredNotes {
  const scratch = data.scratchpad.trim()
  if (!scratch) return data
  const alreadyHas = data.items.some((it) => it.id === 'n-migrated-scratchpad')
  if (alreadyHas) return { items: data.items, scratchpad: '' }
  const firstLine = scratch.split('\n')[0].trim().slice(0, 32) || '草稿笔记'
  return {
    items: [
      {
        id: 'n-migrated-scratchpad',
        title: firstLine,
        content: scratch,
        updatedAt: Date.now(),
      },
      ...data.items,
    ],
    scratchpad: '',
  }
}

function loadSavedSize(): { width: number; height: number } {
  try {
    const raw = localStorage.getItem(SIZE_STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as { width?: number; height?: number }
      if (
        typeof parsed.width === 'number' &&
        typeof parsed.height === 'number' &&
        parsed.width >= 340 &&
        parsed.height >= 320
      ) {
        return { width: parsed.width, height: parsed.height }
      }
    }
  } catch {
    // ignore
  }
  return DEFAULT_SIZE
}

function loadStoredNotes(): StoredNotes {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<StoredNotes>
      return migrateScratchpadIntoItems({
        items: Array.isArray(parsed.items) ? parsed.items : [],
        scratchpad: typeof parsed.scratchpad === 'string' ? parsed.scratchpad : '',
      })
    }
  } catch {
    // ignore storage errors
  }
  return { items: [], scratchpad: '' }
}

function saveStoredNotes(data: StoredNotes): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(data))
  } catch {
    // ignore storage errors
  }
}

async function copyTextReliable(text: string): Promise<boolean> {
  if (!text) return false
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
      return true
    }
  } catch {
    // fallback below
  }
  try {
    const ta = document.createElement('textarea')
    ta.value = text
    ta.style.position = 'fixed'
    ta.style.left = '-9999px'
    ta.style.top = '0'
    document.body.appendChild(ta)
    ta.focus()
    ta.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(ta)
    return ok
  } catch {
    return false
  }
}

export function QuickNotesWidget() {
  const client = useAppStore((s) => s.client)
  const quickNotesOpen = useAppStore((s) => s.quickNotesOpen)
  const setQuickNotesOpen = useAppStore((s) => s.setQuickNotesOpen)
  const activeContextId = useAppStore((s) => (s.quickNotesOpen ? s.activeContextId : ''))
  const projects = useAppStore((s) => (s.quickNotesOpen ? s.projects : null))
  const tasks = useAppStore((s) => (s.quickNotesOpen ? s.tasks : null))
  const runs = useAppStore((s) => (s.quickNotesOpen ? s.runs : null))
  const selectedRunByTask = useAppStore((s) => (s.quickNotesOpen ? s.selectedRunByTask : null))
  const contextTerminals = useAppStore((s) => (s.quickNotesOpen ? s.contextTerminals : null))
  const terminals = useAppStore((s) => (s.quickNotesOpen ? s.terminals : null))

  const open = quickNotesOpen
  const setOpen = (v: boolean | ((prev: boolean) => boolean)) => {
    const next = typeof v === 'function' ? v(useAppStore.getState().quickNotesOpen) : v
    setQuickNotesOpen(next)
  }

  const [panelSize, setPanelSize] = useState<{ width: number; height: number }>(() => loadSavedSize())
  const [data, setData] = useState<StoredNotes>(() => loadStoredNotes())

  const [composerOpen, setComposerOpen] = useState(false)
  const [contentInput, setContentInput] = useState('')
  const [editingId, setEditingId] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [copiedId, setCopiedId] = useState<string | null>(null)
  const [sentTermId, setSentTermId] = useState<string | null>(null)

  const contentInputRef = useRef<HTMLTextAreaElement | null>(null)
  const hydratedFromDaemonRef = useRef(false)
  const syncTimerRef = useRef<number | null>(null)

  // Hydrate & merge shared Quick Notes from Go Daemon (~/.aio/quick-notes.json)
  useEffect(() => {
    if (!client) return
    let cancelled = false
    void client
      .getQuickNotes()
      .then((remote) => {
        if (cancelled) return
        setData((local) => {
          const mergedMap = new Map<string, NoteItem>()
          for (const it of remote.items ?? []) {
            mergedMap.set(it.id, {
              id: it.id,
              title: it.title,
              content: it.content,
              pinned: it.pinned,
              updatedAt: it.updated_at || Date.now(),
            })
          }
          for (const it of local.items) {
            const existing = mergedMap.get(it.id)
            if (!existing || it.updatedAt > existing.updatedAt) {
              mergedMap.set(it.id, it)
            }
          }
          hydratedFromDaemonRef.current = true
          return migrateScratchpadIntoItems({
            items: Array.from(mergedMap.values()),
            scratchpad: remote.scratchpad || local.scratchpad,
          })
        })
      })
      .catch(() => {
        hydratedFromDaemonRef.current = true
      })
    return () => {
      cancelled = true
    }
  }, [client])

  useEffect(() => {
    saveStoredNotes(data)
    if (!client || !hydratedFromDaemonRef.current) return
    if (syncTimerRef.current !== null) {
      window.clearTimeout(syncTimerRef.current)
    }
    syncTimerRef.current = window.setTimeout(() => {
      void client
        .saveQuickNotes({
          items: data.items.map((it) => ({
            id: it.id,
            title: it.title,
            content: it.content,
            pinned: Boolean(it.pinned),
            updated_at: it.updatedAt,
          })),
          scratchpad: '',
        })
        .catch(() => {
          // keep local copy on transient failure
        })
    }, 300)
    return () => {
      if (syncTimerRef.current !== null) {
        window.clearTimeout(syncTimerRef.current)
      }
    }
  }, [client, data])

  // Global Alt+N shortcut to toggle Quick Notes popover
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.altKey && !e.metaKey && !e.ctrlKey && e.key.toLowerCase() === 'n') {
        e.preventDefault()
        setOpen((v) => !v)
      } else if (e.key === 'Escape' && open) {
        setOpen(false)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [open])

  const activeTerminal = useMemo(() => {
    if (!open || !projects || !tasks || !runs || !selectedRunByTask || !contextTerminals || !terminals) {
      return null
    }
    const ctx = resolveContextFromState(activeContextId, projects, tasks, runs, selectedRunByTask)
    const bucket = contextTerminals[ctx.id]
    if (!bucket || bucket.tabs.length === 0) return null
    const t = bucket.tabs.find((tb) => tb.id === bucket.activeTabId) ?? bucket.tabs[0]
    const leaf = findLeafByPaneId(t.root, t.activePaneId)
    if (!leaf) return null
    const meta = terminals[leaf.terminalId]
    if (meta && !meta.alive) return null
    return { id: leaf.terminalId, title: meta?.title || t.title }
  }, [open, activeContextId, projects, tasks, runs, selectedRunByTask, contextTerminals, terminals])

  const filteredItems = useMemo(() => {
    const q = query.trim().toLowerCase()
    const list = q
      ? data.items.filter(
          (it) =>
            it.title.toLowerCase().includes(q) || it.content.toLowerCase().includes(q),
        )
      : data.items
    return [...list].sort((a, b) => {
      if (Boolean(a.pinned) !== Boolean(b.pinned)) return a.pinned ? -1 : 1
      return b.updatedAt - a.updatedAt
    })
  }, [data.items, query])

  const showComposer = composerOpen || editingId !== null || data.items.length === 0

  const handleSaveItem = () => {
    const content = contentInput.trim()
    if (!content) return
    const firstLine = content.split('\n')[0].trim()
    const derivedTitle = firstLine.slice(0, 36)

    if (editingId) {
      setData((prev) => ({
        ...prev,
        items: prev.items.map((it) =>
          it.id === editingId
            ? { ...it, title: derivedTitle, content, updatedAt: Date.now() }
            : it,
        ),
      }))
      setEditingId(null)
    } else {
      const next: NoteItem = {
        id: `n-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        title: derivedTitle,
        content,
        updatedAt: Date.now(),
      }
      setData((prev) => ({ ...prev, items: [next, ...prev.items] }))
    }
    setContentInput('')
    setComposerOpen(false)
  }

  const handleCopy = async (id: string, text: string) => {
    const ok = await copyTextReliable(text)
    if (ok) {
      setCopiedId(id)
      window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1500)
    }
  }

  const handlePasteToTerminal = async (id: string, text: string) => {
    if (!client || !activeTerminal) return
    try {
      await client.sendTerminalInput(activeTerminal.id, text, false)
      setSentTermId(id)
      window.setTimeout(() => setSentTermId((cur) => (cur === id ? null : cur)), 1500)
    } catch {
      await handleCopy(id, text)
    }
  }

  const handleTogglePin = (id: string) => {
    setData((prev) => ({
      ...prev,
      items: prev.items.map((it) => (it.id === id ? { ...it, pinned: !it.pinned } : it)),
    }))
  }

  const handleStartEdit = (item: NoteItem) => {
    setEditingId(item.id)
    setComposerOpen(true)
    setContentInput(item.content)
    window.setTimeout(() => contentInputRef.current?.focus(), 20)
  }

  const handleDelete = (id: string) => {
    setData((prev) => ({
      ...prev,
      items: prev.items.filter((it) => it.id !== id),
    }))
    if (editingId === id) {
      setEditingId(null)
      setContentInput('')
    }
  }

  const startResize = (
    e: React.MouseEvent<HTMLDivElement>,
    mode: 'left' | 'top' | 'corner',
  ) => {
    e.preventDefault()
    e.stopPropagation()
    const startX = e.clientX
    const startY = e.clientY
    const startW = panelSize.width
    const startH = panelSize.height
    const maxW = Math.max(380, window.innerWidth - 36)
    const maxH = Math.max(360, window.innerHeight - 92)

    const prevCursor = document.body.style.cursor
    const prevSelect = document.body.style.userSelect
    document.body.style.cursor =
      mode === 'left' ? 'col-resize' : mode === 'top' ? 'row-resize' : 'nwse-resize'
    document.body.style.userSelect = 'none'
    document.body.classList.add('aio-resizing')

    let latest = { width: startW, height: startH }
    const onMove = (ev: MouseEvent) => {
      const nextW =
        mode === 'top'
          ? startW
          : Math.max(340, Math.min(maxW, Math.round(startW + (startX - ev.clientX))))
      const nextH =
        mode === 'left'
          ? startH
          : Math.max(320, Math.min(maxH, Math.round(startH + (startY - ev.clientY))))
      latest = { width: nextW, height: nextH }
      setPanelSize(latest)
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.style.cursor = prevCursor
      document.body.style.userSelect = prevSelect
      document.body.classList.remove('aio-resizing')
      try {
        localStorage.setItem(SIZE_STORAGE_KEY, JSON.stringify(latest))
      } catch {
        // ignore
      }
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  const activeWidth = `${Math.min(panelSize.width, window.innerWidth - 28)}px`
  const activeHeight = `${Math.min(panelSize.height, window.innerHeight - 92)}px`

  return (
    <div className="aio-notes-widget pointer-events-none fixed bottom-5 right-5 z-40 flex flex-col items-end">
      {open && (
        <div
          className="aio-modal pointer-events-auto relative mb-3 flex flex-col overflow-hidden rounded-2xl"
          style={{
            width: activeWidth,
            height: activeHeight,
          }}
        >
          {/* Invisible Resize Handles (top-left corner, left edge, top edge) */}
          <div
            onMouseDown={(e) => startResize(e, 'corner')}
            onDoubleClick={() => {
              setPanelSize(DEFAULT_SIZE)
              try {
                localStorage.setItem(SIZE_STORAGE_KEY, JSON.stringify(DEFAULT_SIZE))
              } catch {
                // ignore
              }
            }}
            className="absolute left-0 top-0 z-20 h-3.5 w-3.5 cursor-nwse-resize"
            title="拖拽左上角缩放（双击还原）"
          />
          <div
            onMouseDown={(e) => startResize(e, 'left')}
            className="absolute bottom-3 left-0 top-3.5 z-10 w-1 cursor-col-resize"
          />
          <div
            onMouseDown={(e) => startResize(e, 'top')}
            className="absolute left-3.5 right-3 top-0 z-10 h-1 cursor-row-resize"
          />

          {/* Pure Unified Header */}
          <div
            className="flex h-11 shrink-0 items-center justify-between gap-2 border-b px-4"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            <div className="flex items-center gap-2">
              <span className="text-[13.5px] font-semibold tracking-tight" style={{ color: 'var(--text-primary)' }}>
                速记本
              </span>
              {data.items.length > 0 && (
                <span className="font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  {data.items.length}
                </span>
              )}
            </div>

            <div className="flex items-center gap-0.5">
              {data.items.length > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    if (showComposer) {
                      setComposerOpen(false)
                      setEditingId(null)
                      setContentInput('')
                    } else {
                      setComposerOpen(true)
                      window.setTimeout(() => contentInputRef.current?.focus(), 20)
                    }
                  }}
                  className="flex h-7 w-7 items-center justify-center rounded-lg transition-colors hover:bg-[var(--bg-hover)]"
                  style={{ color: showComposer ? 'var(--accent)' : 'var(--text-secondary)' }}
                  title={showComposer ? '收起新建' : '记一条新的'}
                >
                  <Plus className="h-4 w-4" />
                </button>
              )}
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="flex h-7 w-7 items-center justify-center rounded-lg transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-muted)' }}
                title="关闭 (Esc / Alt+N)"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>

          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            {/* Seamless Apple Notes / Flomo Writing Card (Zero Divider Stripes) */}
            {showComposer && (
              <div className="shrink-0 p-3 pb-2">
                <div
                  className="aio-composer-card flex flex-col rounded-[18px] px-3.5 pb-2.5 pt-3"
                >
                  <textarea
                    ref={contentInputRef}
                    rows={3}
                    value={contentInput}
                    onChange={(e) => setContentInput(e.target.value)}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                        e.preventDefault()
                        handleSaveItem()
                      }
                    }}
                    placeholder="记点什么…（常用命令、链接或草稿，首行即标题）"
                    className="w-full resize-none bg-transparent text-[13px] leading-[1.65] outline-none placeholder:text-[var(--text-muted)]"
                    style={{ color: 'var(--text-primary)' }}
                  />
                  <div className="mt-1.5 flex items-center justify-end gap-1.5">
                    {(editingId || data.items.length > 0) && (
                      <button
                        type="button"
                        onClick={() => {
                          setEditingId(null)
                          setComposerOpen(false)
                          setContentInput('')
                        }}
                        className="rounded-full px-2.5 py-1 text-[11.5px] transition-colors hover:bg-[var(--bg-hover)]"
                        style={{ color: 'var(--text-muted)' }}
                      >
                        取消
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={!contentInput.trim()}
                      onClick={handleSaveItem}
                      className="aio-btn-primary flex h-7 w-7 items-center justify-center rounded-full"
                      title={editingId ? '更新 (Ctrl+Enter)' : '保存 (Ctrl+Enter)'}
                    >
                      <Check className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            )}

            {/* Recessed macOS Search Pill (when >= 2 items) */}
            {data.items.length >= 2 && (
              <div className="shrink-0 px-3 pb-2 pt-1">
                <div
                  className="flex h-8 items-center gap-1.5 rounded-[10px] px-2.5"
                  style={{ backgroundColor: 'var(--bg-surface, rgba(0,0,0,0.05))' }}
                >
                  <Search className="h-3.5 w-3.5 shrink-0 opacity-50" style={{ color: 'var(--text-muted)' }} />
                  <input
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    placeholder="搜索速记…"
                    className="min-w-0 flex-1 bg-transparent text-[12px] outline-none placeholder:text-[var(--text-muted)]"
                    style={{ color: 'var(--text-primary)' }}
                  />
                  {query && (
                    <button
                      type="button"
                      onClick={() => setQuery('')}
                      className="rounded p-0.5 hover:bg-[var(--bg-hover)]"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>
              </div>
            )}

            {/* Unified Notes List */}
            <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-3 pb-3 pt-1">
              {filteredItems.length === 0 ? (
                <div className="py-10 text-center text-[12px]" style={{ color: 'var(--text-muted)' }}>
                  {data.items.length === 0
                    ? '常用命令、灵感草稿随手记，点击卡片即可一键复制'
                    : '没有匹配的记录'}
                </div>
              ) : (
                filteredItems.map((it) => {
                  const isCopied = copiedId === it.id
                  const isSentTerm = sentTermId === it.id
                  return (
                    <div
                      key={it.id}
                      className="group overflow-hidden rounded-xl border transition-colors hover:border-[var(--border-strong)]"
                      style={{
                        backgroundColor: 'var(--bg-canvas)',
                        borderColor: it.pinned ? 'var(--accent-border)' : 'var(--border-subtle)',
                      }}
                    >
                      <div className="flex items-center justify-between gap-2 px-3 pb-1 pt-2">
                        <div className="flex min-w-0 items-center gap-1.5">
                          {it.pinned && (
                            <Pin className="h-3 w-3 shrink-0" style={{ color: 'var(--accent)' }} />
                          )}
                          <span
                            className="truncate text-[12.5px] font-medium"
                            style={{ color: 'var(--text-primary)' }}
                            title={it.title}
                          >
                            {it.title}
                          </span>
                          {isCopied && (
                            <span className="shrink-0 text-[10.5px] font-medium text-emerald-600">
                              已复制
                            </span>
                          )}
                          {isSentTerm && (
                            <span className="shrink-0 text-[10.5px] font-medium text-emerald-600">
                              已贴入终端
                            </span>
                          )}
                        </div>

                        <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100">
                          <button
                            type="button"
                            onClick={() => void handleCopy(it.id, it.content)}
                            className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ color: isCopied ? '#16a34a' : 'var(--text-secondary)' }}
                            title="复制"
                          >
                            {isCopied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                          </button>
                          {activeTerminal && (
                            <button
                              type="button"
                              onClick={() => void handlePasteToTerminal(it.id, it.content)}
                              className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
                              style={{ color: isSentTerm ? '#16a34a' : 'var(--text-secondary)' }}
                              title={`贴入终端「${activeTerminal.title}」`}
                            >
                              <TerminalIcon className="h-3.5 w-3.5" />
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => handleTogglePin(it.id)}
                            className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ color: it.pinned ? 'var(--accent)' : 'var(--text-muted)' }}
                            title={it.pinned ? '取消置顶' : '置顶'}
                          >
                            <Pin className="h-3 w-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => handleStartEdit(it)}
                            className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ color: 'var(--text-muted)' }}
                            title="编辑"
                          >
                            <Pencil className="h-3 w-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => handleDelete(it.id)}
                            className="flex h-6 w-6 items-center justify-center rounded-md transition-colors hover:bg-rose-500/10 hover:text-rose-500"
                            style={{ color: 'var(--text-muted)' }}
                            title="删除"
                          >
                            <Trash2 className="h-3 w-3" />
                          </button>
                        </div>
                      </div>

                      <button
                        type="button"
                        onClick={() => void handleCopy(it.id, it.content)}
                        className="block w-full px-3 pb-2.5 pt-0.5 text-left text-[12.5px] leading-relaxed transition-colors hover:bg-[var(--bg-hover)]"
                        style={{ color: 'var(--text-secondary)' }}
                        title="点击整块一键复制"
                      >
                        <div className="max-h-32 overflow-y-auto whitespace-pre-wrap break-words">
                          {it.content}
                        </div>
                      </button>
                    </div>
                  )
                })
              )}
            </div>
          </div>
        </div>
      )}

      {/* Comfortable Tactile Apple-Style Floating QuickNotes Trigger (40px) */}
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="pointer-events-auto flex h-10 w-10 items-center justify-center rounded-full border shadow-md backdrop-blur-md transition hover:scale-105 active:scale-95"
        style={{
          backgroundColor: open ? 'var(--accent)' : 'var(--bg-elevated)',
          borderColor: open ? 'var(--accent)' : 'var(--border-subtle)',
          color: open ? '#ffffff' : 'var(--text-secondary)',
        }}
        title="速记本 (Alt+N)"
      >
        <StickyNote className="h-[18px] w-[18px]" />
      </button>
    </div>
  )
}
