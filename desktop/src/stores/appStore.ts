import { create } from 'zustand'
import type { EditorView } from '../modes/editor/editorView'
import {
  DaemonClient,
  resolveInitialEndpoint,
  saveEndpoint,
} from '../services/daemon'
import type {
  AgentInfo,
  AgentPersona,
  AgentQuota,
  ContextKind,
  EndpointConfig,
  FilePreviewTarget,
  InboxItem,
  PanelKey,
  Project,
  Run,
  SSHHostConfig,
  Task,
  TaskGroup,
  TerminalSession,
  ThemeMode,
  WorkspaceContext,
} from '../types'
import {
  applyThemePreset,
  getThemePreset,
  type ThemePresetId,
} from '../theme/presets'
import {
  collectLeaves,
  findLeafByPaneId,
  nextPaneId,
  removePaneNode,
  splitPaneNode,
  updateSplitRatio,
  type PaneNode,
  type SplitDirection,
} from '../modes/terminal/paneTree'

export interface TerminalTab {
  id: string
  title: string
  root: PaneNode
  activePaneId: string
}

export interface ContextLayout {
  showAgent: boolean
  showEditor: boolean
  showTerminal: boolean
  agentEditorRatio: number // horizontal split between Agent (left) and Editor (right)
  topBottomRatio: number // vertical split between Top (Agent+Editor) and Bottom (Terminal)
  soloPanel: PanelKey | null
  terminalPosition: 'bottom' | 'right'
  terminalRightRatio: number
  docRatio: number
  filePreview: FilePreviewTarget | null
  editorView?: EditorView
}

export interface ContextTerminalBucket {
  tabs: TerminalTab[]
  activeTabId: string | null
  zoomedPaneId?: string | null
  searchPaneId?: string | null
}

function savedRatio(key: string, min: number, max: number, fallback: number): number {
  try {
    const saved = Number(localStorage.getItem(key))
    if (saved >= min && saved <= max) return saved
  } catch { /* Storage may be unavailable. */ }
  return fallback
}

function defaultLayoutForKind(kind: ContextKind): ContextLayout {
  let terminalPosition: ContextLayout['terminalPosition'] = 'bottom'
  try {
    if (localStorage.getItem('aio_term_pos_v1') === 'right') terminalPosition = 'right'
  } catch { /* Use the bottom dock. */ }
  return {
    showAgent: kind === 'task',
    showEditor: kind === 'project',
    showTerminal: kind === 'standalone',
    agentEditorRatio: kind === 'task' ? 0.54 : 0.5,
    topBottomRatio: kind === 'standalone' ? 0.65 : 0.68,
    soloPanel: null,
    terminalPosition,
    terminalRightRatio: savedRatio('aio_term_right_ratio_v1', 0.22, 0.82, 0.6),
    docRatio: savedRatio('aio_doc_preview_ratio_v1', 0.25, 0.75, 0.52),
    filePreview: null,
  }
}

export function resolveContextFromState(
  contextId: string,
  projects: Project[],
  tasks: Task[],
  runs: Run[],
  selectedRunByTask: Record<string, string>,
): WorkspaceContext {
  if (contextId.startsWith('task:')) {
    const taskId = contextId.slice(5)
    const task = tasks.find((t) => t.id === taskId)
    if (task) {
      const proj = projects.find((p) => p.id === task.project_id)
      const taskRuns = runs.filter((r) => r.task_id === task.id)
      const activeRun =
        taskRuns.find((r) => r.id === selectedRunByTask[task.id]) ??
        taskRuns.find((r) => r.status === 'running' || r.status === 'waiting_input') ??
        taskRuns[0]
      const isFreeChat = Boolean(task.free_chat || !task.project_id)
      const rootDir = isFreeChat
        ? ''
        : activeRun?.worktree_path || task.worktree_path || proj?.repo_path || ''
      return {
        id: contextId,
        kind: 'task',
        title: task.title,
        subtitle: isFreeChat ? undefined : proj?.name,
        rootDir,
        branch: isFreeChat ? undefined : activeRun?.branch || task.branch,
        projectId: task.project_id,
        taskId: task.id,
      }
    }
  }
  if (contextId.startsWith('project:')) {
    const projectId = contextId.slice(8)
    const proj = projects.find((p) => p.id === projectId)
    if (proj) {
      return {
        id: contextId,
        kind: 'project',
        title: proj.name,
        subtitle: proj.repo_path,
        rootDir: proj.repo_path,
        projectId: proj.id,
      }
    }
  }
  return {
    id: 'standalone',
    kind: 'standalone',
    title: '独立终端 / SSH',
    subtitle: '持久化多标签分屏工作区',
    rootDir: '',
  }
}

interface AppState {
  // Connection & host
  endpoint: EndpointConfig | null
  client: DaemonClient | null
  connected: boolean
  connecting: boolean
  hydrated: boolean
  connectError: string | null
  daemonVersion: string
  daemonPid: number
  binaryChanged: boolean
  activeStructuredRuns: number
  hostLabel: string
  showConnectModal: boolean

  // Navigation & layout
  theme: ThemeMode
  terminalFontSize: number
  sidebarOpen: boolean
  activeContextId: string // task:<id> | project:<id> | standalone
  contextLayouts: Record<string, ContextLayout>
  selectedRunByTask: Record<string, string>
  taskViewModeByTask: Record<string, 'room' | 'agent'>
  roomRevision: number
  gitChangeCountByRoot: Record<string, number>
  boardTab: string
  openBoard: (tab: string) => void
  showControlCenter: boolean
  quickNotesOpen: boolean

  // Daemon state
  projects: Project[]
  tasks: Task[]
  taskGroups: TaskGroup[]
  runs: Run[]
  agents: AgentInfo[]
  quotas: AgentQuota[]
  personas: AgentPersona[]
  inbox: InboxItem[]
  sshHosts: SSHHostConfig[]
  terminals: Record<string, TerminalSession>
  ideInstalled: boolean

  // Per-context Terminal tabs & split panes
  contextTerminals: Record<string, ContextTerminalBucket>

  _unsubEvents: (() => void) | null

  // Actions
  bootstrap: () => Promise<void>
  connect: (ep: EndpointConfig, label?: string) => Promise<void>
  refreshAll: () => Promise<void>
  probeQuotas: () => Promise<void>
  setShowControlCenter: (v: boolean) => void
  setQuickNotesOpen: (v: boolean) => void
  setShowConnectModal: (v: boolean) => void
  refreshInbox: () => Promise<void>
  setTheme: (theme: ThemePresetId) => void
  toggleTheme: () => void
  adjustTerminalFontSize: (delta: number) => void
  resetTerminalFontSize: () => void
  toggleSidebar: () => void

  // Context & Panel Layout Actions
  selectContext: (contextId: string, preset?: 'default' | 'terminal' | 'editor' | 'agent') => void
  getContextLayout: (contextId: string) => ContextLayout
  togglePanel: (panel: PanelKey) => Promise<void>
  focusSoloPanel: (panel: PanelKey | null) => Promise<void>
  setLayoutRatios: (patch: Partial<Pick<ContextLayout, 'agentEditorRatio' | 'topBottomRatio' | 'docRatio'>>) => void
  selectRunForTask: (taskId: string, runId: string) => void
  setTaskViewMode: (taskId: string, mode: 'room' | 'agent') => void
  setGitChangeCount: (rootDir: string, count: number) => void
  setIdeInstalled: (installed: boolean) => void
  openFilePreview: (target: FilePreviewTarget, contextId?: string) => void
  closeFilePreview: () => void
  rememberEditor: (contextId: string, view: EditorView) => void

  // Terminal Actions (scoped to active or given context)
  toggleTerminalPosition: () => void
  setTerminalRightRatio: (ratio: number) => void
  ensureTerminal: (contextId: string) => Promise<void>
  createTab: (opts?: { contextId?: string; dir?: string; sshHost?: string; title?: string }) => Promise<void>
  setActiveTab: (contextId: string, tabId: string) => void
  renameTab: (contextId: string, tabId: string, title: string) => Promise<void>
  closeTab: (contextId: string, tabId: string) => Promise<void>
  splitActivePane: (dir: SplitDirection, opts?: { contextId?: string; dir?: string; sshHost?: string }) => Promise<void>
  closePane: (contextId: string, paneId: string) => Promise<void>
  setActivePane: (contextId: string, tabId: string, paneId: string) => void
  setSplitRatio: (contextId: string, tabId: string, splitId: string, ratio: number) => void
  toggleZoomPane: (paneId: string) => void
  setSearchPane: (paneId: string | null) => void
}

interface PersistedNavState {
  activeContextId?: string
  selectedRunByTask?: Record<string, string>
  taskViewModeByTask?: Record<string, 'room' | 'agent'>
  sidebarOpen?: boolean
}

const NAV_STATE_KEY = 'aio_nav_state_v1'

function loadPersistedNavState(): PersistedNavState {
  const out: PersistedNavState = {}
  try {
    const raw = localStorage.getItem(NAV_STATE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as PersistedNavState
      if (typeof parsed.activeContextId === 'string') out.activeContextId = parsed.activeContextId
      if (parsed.selectedRunByTask && typeof parsed.selectedRunByTask === 'object') {
        out.selectedRunByTask = parsed.selectedRunByTask
      }
      if (parsed.taskViewModeByTask && typeof parsed.taskViewModeByTask === 'object') {
        out.taskViewModeByTask = parsed.taskViewModeByTask
      }
      if (typeof parsed.sidebarOpen === 'boolean') out.sidebarOpen = parsed.sidebarOpen
    }
  } catch {
    // ignore storage errors
  }
  // URL hash takes precedence if present (enables per-tab session pinning & reload restoration)
  try {
    const hash = window.location.hash.replace(/^#/, '')
    if (hash) {
      const params = new URLSearchParams(hash)
      const ctx = params.get('ctx')
      const run = params.get('run')
      const view = params.get('view')
      if (ctx) {
        out.activeContextId = ctx
        if (ctx.startsWith('task:')) {
          const tid = ctx.slice(5)
          if (run) {
            out.selectedRunByTask = { ...(out.selectedRunByTask ?? {}), [tid]: run }
          }
          if (view === 'room' || view === 'agent') {
            out.taskViewModeByTask = { ...(out.taskViewModeByTask ?? {}), [tid]: view }
          }
        }
      }
    }
  } catch {
    // ignore hash errors
  }
  return out
}

function savePersistedNavState(st: Pick<AppState, 'activeContextId' | 'selectedRunByTask' | 'taskViewModeByTask' | 'sidebarOpen'>): void {
  try {
    localStorage.setItem(
      NAV_STATE_KEY,
      JSON.stringify({
        activeContextId: st.activeContextId,
        selectedRunByTask: st.selectedRunByTask,
        taskViewModeByTask: st.taskViewModeByTask,
        sidebarOpen: st.sidebarOpen,
      }),
    )
  } catch {
    // ignore storage errors
  }
  try {
    const params = new URLSearchParams()
    if (st.activeContextId) {
      params.set('ctx', st.activeContextId)
      if (st.activeContextId.startsWith('task:')) {
        const tid = st.activeContextId.slice(5)
        const runId = st.selectedRunByTask[tid]
        const view = st.taskViewModeByTask[tid]
        if (runId) params.set('run', runId)
        if (view) params.set('view', view)
      }
    }
    const nextHash = params.toString() ? `#${params.toString()}` : ''
    if (window.location.hash !== nextHash) {
      window.history.replaceState(null, '', `${window.location.pathname}${window.location.search}${nextHash}`)
    }
  } catch {
    // ignore history API restrictions
  }
}

const initialNav = loadPersistedNavState()

function initialTheme(): ThemeMode {
  try {
    const v = localStorage.getItem('aio_theme_v4')
    if (v) return getThemePreset(v).id
  } catch {
    // ignore
  }
  return 'multica-light'
}

function initialTerminalFontSize(): number {
  try {
    const n = Number(localStorage.getItem('aio_term_font_size'))
    if (Number.isFinite(n) && n >= 10 && n <= 22) return Math.round(n)
  } catch {
    // ignore
  }
  return 14
}

function inferKind(contextId: string): ContextKind {
  if (contextId.startsWith('task:')) return 'task'
  if (contextId.startsWith('project:')) return 'project'
  return 'standalone'
}

function patchLayout(s: AppState, id: string, patch: Partial<ContextLayout>) {
  return { contextLayouts: { ...s.contextLayouts, [id]: { ...s.getContextLayout(id), ...patch } } }
}

// Only implicit first tabs are coalesced. The explicit “+” action always creates a new shell.
const openingTerminals = new Map<string, Promise<void>>()

export const useAppStore = create<AppState>((set, get) => ({
  endpoint: null,
  client: null,
  connected: false,
  connecting: false,
  hydrated: false,
  connectError: null,
  daemonVersion: '',
  daemonPid: 0,
  binaryChanged: false,
  activeStructuredRuns: 0,
  hostLabel: 'Local',
  showConnectModal: false,

  theme: initialTheme(),
  terminalFontSize: initialTerminalFontSize(),
  sidebarOpen: initialNav.sidebarOpen ?? true,
  activeContextId: initialNav.activeContextId ?? 'standalone',
  contextLayouts: {},
  selectedRunByTask: initialNav.selectedRunByTask ?? {},
  taskViewModeByTask: initialNav.taskViewModeByTask ?? {},
  roomRevision: 0,
  gitChangeCountByRoot: {},
  boardTab: '',
  openBoard: (tab) => set({ boardTab: tab }),
  showControlCenter: false,
  quickNotesOpen: false,

  projects: [],
  tasks: [],
  taskGroups: [],
  runs: [],
  agents: [],
  quotas: [],
  personas: [],
  inbox: [],
  sshHosts: [],
  terminals: {},
  ideInstalled: false,

  contextTerminals: {},
  _unsubEvents: null,

  bootstrap: async () => {
    applyThemePreset(get().theme)
    const ep = await resolveInitialEndpoint()
    if (!ep) {
      set({ showConnectModal: true, hydrated: true })
      return
    }
    await get().connect(ep)
  },

  connect: async (ep: EndpointConfig, label?: string) => {
    get()._unsubEvents?.()
    const prev = get()
    const client = new DaemonClient(ep)
    const hostChanged = (label && label !== prev.hostLabel) ||
      (prev.client && (prev.client.baseURL !== client.baseURL || prev.client.token !== client.token))
    if (hostChanged) openingTerminals.clear()
    set({
      connecting: true,
      connectError: null,
      endpoint: ep,
      hostLabel: label ?? get().hostLabel,
      // Reset per-host context view when switching between Local / WSL / Remote SSH daemons
      ...(hostChanged ? { contextTerminals: {}, contextLayouts: {}, activeContextId: 'standalone' } : {}),
    })
    try {
      const h = await client.health()
      saveEndpoint(ep)
      const unsub = client.subscribeEvents(
        (ev) => {
          if (ev.type === 'state_changed' || ev.type === 'run_status' || ev.type === 'terminals_changed') {
            void get().refreshAll()
          }
          if (ev.type === 'room_updated' || ev.type === 'run_status') {
            set((s) => ({ roomRevision: s.roomRevision + 1 }))
          }
        },
        (isOpen) => set({ connected: isOpen }),
      )
      set({
        client,
        connected: true,
        connecting: false,
        connectError: null,
        daemonVersion: h.version ?? 'dev',
        daemonPid: h.pid ?? 0,
        binaryChanged: Boolean(h.binary_changed),
        activeStructuredRuns: h.active_structured_runs ?? 0,
        showConnectModal: false,
        _unsubEvents: unsub,
      })
      await get().refreshAll()

      // Restore daemon terminals into their owning contexts.
      const st = get()
      const liveTerms = Object.values(st.terminals).filter((t) => t.alive)
      const buckets: Record<string, ContextTerminalBucket> = { ...st.contextTerminals }
      for (const t of liveTerms) {
        const ctxId = t.context_id || 'standalone'
        const existing = buckets[ctxId] ?? { tabs: [], activeTabId: null }
        const alreadyPresent = existing.tabs.some((tb) =>
          collectLeaves(tb.root).some((l) => l.terminalId === t.id),
        )
        if (!alreadyPresent) {
          const paneId = nextPaneId()
          const tab: TerminalTab = {
            id: `tab-${t.id}`,
            title: t.title,
            root: { type: 'leaf', paneId, terminalId: t.id },
            activePaneId: paneId,
          }
          buckets[ctxId] = {
            ...existing,
            tabs: [...existing.tabs, tab],
            activeTabId: existing.activeTabId ?? tab.id,
          }
        }
      }

      // Validate persisted activeContextId & selectedRunByTask against live daemon state so reloads
      // land back on the exact session the user was working in.
      const contextStillExists = (ctxId: string): boolean => {
        if (ctxId.startsWith('task:')) {
          const tid = ctxId.slice(5)
          return st.tasks.some((t) => t.id === tid)
        }
        if (ctxId.startsWith('project:')) {
          const pid = ctxId.slice(8)
          return st.projects.some((p) => p.id === pid)
        }
        return false
      }

      let initialCtx = st.activeContextId
      if (!contextStillExists(initialCtx)) {
        const activity = new Map(st.tasks.map((t) => [t.id, Date.parse(t.created_at) || 0]))
        for (const run of st.runs) {
          if (activity.has(run.task_id)) {
            activity.set(run.task_id, Math.max(activity.get(run.task_id)!, Date.parse(run.updated_at) || 0))
          }
        }
        const latest = st.tasks.reduce<Task | undefined>((best, task) =>
          !best || activity.get(task.id)! > activity.get(best.id)! ? task : best, undefined)
        if (latest) {
          initialCtx = `task:${latest.id}`
        } else if (st.projects.length > 0) {
          initialCtx = `project:${st.projects[0].id}`
        } else {
          initialCtx = 'standalone'
        }
      }

      // Drop stale selectedRunByTask entries whose run was deleted.
      const validRunIds = new Set(st.runs.map((r) => r.id))
      const cleanedSelectedRuns: Record<string, string> = {}
      for (const [tid, rid] of Object.entries(st.selectedRunByTask)) {
        if (validRunIds.has(rid)) cleanedSelectedRuns[tid] = rid
      }

      set({
        contextLayouts: { ...st.contextLayouts, [initialCtx]: st.getContextLayout(initialCtx) },
        contextTerminals: buckets,
        activeContextId: initialCtx,
        selectedRunByTask: cleanedSelectedRuns,
        hydrated: true,
      })
      savePersistedNavState(get())

      // If starting in standalone with no live terminal yet, spawn one automatically.
      if (initialCtx === 'standalone') await get().ensureTerminal(initialCtx)
    } catch (err) {
      set({
        connecting: false,
        connected: false,
        hydrated: true,
        connectError: err instanceof Error ? err.message : String(err),
        showConnectModal: true,
      })
    }
  },

  refreshAll: async () => {
    const client = get().client
    if (!client) return
    try {
      const [snap, terms, sshHosts, ideRes, personas, inbox, healthInfo] = await Promise.all([
        client.getState(),
        client.listTerminals(),
        client.listSSHHosts().catch(() => [] as SSHHostConfig[]),
        client.ideStatus().catch(() => null),
        client.listPersonas().catch(() => [] as AgentPersona[]),
        client.getInbox().catch(() => [] as InboxItem[]),
        client.health().catch(() => null),
      ])
      if (client !== get().client) return
      const termMap: Record<string, TerminalSession> = {}
      for (const t of terms) {
        termMap[t.id] = t
      }
      // Release private previews and draft reviews when their owning session disappears.
      const liveContexts = new Set([
        'standalone',
        ...(snap.tasks ?? []).map((task) => 'task:' + task.id),
        ...(snap.projects ?? []).map((project) => 'project:' + project.id),
      ])
      const layouts = Object.entries(get().contextLayouts)
      set({
        contextLayouts: Object.fromEntries(layouts.filter(([id]) => liveContexts.has(id))),
        projects: snap.projects ?? [],
        tasks: snap.tasks ?? [],
        taskGroups: snap.task_groups ?? [],
        runs: snap.runs ?? [],
        agents: snap.agents ?? [],
        quotas: snap.quotas ?? [],
        personas,
        inbox,
        terminals: termMap,
        sshHosts,
        ideInstalled: Boolean(ideRes?.status?.installed),
        ...(healthInfo
          ? {
              daemonVersion: healthInfo.version ?? get().daemonVersion,
              daemonPid: healthInfo.pid ?? get().daemonPid,
              binaryChanged: Boolean(healthInfo.binary_changed),
              activeStructuredRuns: healthInfo.active_structured_runs ?? 0,
            }
          : {}),
      })
    } catch {
      // transient network hiccup
    }
  },

  probeQuotas: async () => {
    const client = get().client
    if (!client) return
    try {
      await client.probeQuota()
      await get().refreshAll()
    } catch {
      // ignore transient probe error
    }
  },

  refreshInbox: async () => {
    const client = get().client
    if (!client) return
    try {
      const inbox = await client.getInbox()
      set({ inbox })
    } catch {
      // ignore transient error
    }
  },

  setShowControlCenter: (v) => set({ showControlCenter: v }),
  setQuickNotesOpen: (v) => set({ quickNotesOpen: v }),
  openFilePreview: (target, contextId = get().activeContextId) =>
    set((s) => patchLayout(s, contextId, { filePreview: target })),
  rememberEditor: (id, editorView) => set((s) =>
    s.contextLayouts[id]?.editorView === editorView ? s : patchLayout(s, id, { editorView })),
  closeFilePreview: () => set((s) => patchLayout(s, s.activeContextId, { filePreview: null })),
  setShowConnectModal: (v) => set({ showConnectModal: v }),
  setTheme: (next) => {
    applyThemePreset(next)
    set({ theme: next })
  },
  toggleTheme: () => {
    const cur = get().theme
    const next: ThemePresetId = cur === 'multica-dark' ? 'multica-light' : 'multica-dark'
    applyThemePreset(next)
    set({ theme: next })
  },
  adjustTerminalFontSize: (delta) =>
    set((s) => {
      const next = Math.max(10, Math.min(22, s.terminalFontSize + delta))
      try {
        localStorage.setItem('aio_term_font_size', String(next))
      } catch {
        // ignore
      }
      return { terminalFontSize: next }
    }),
  resetTerminalFontSize: () => {
    try {
      localStorage.setItem('aio_term_font_size', '14')
    } catch {
      // ignore
    }
    set({ terminalFontSize: 14 })
  },
  toggleSidebar: () => {
    set((s) => ({ sidebarOpen: !s.sidebarOpen }))
    savePersistedNavState(get())
  },

  getContextLayout: (contextId) => {
    return get().contextLayouts[contextId] ?? defaultLayoutForKind(inferKind(contextId))
  },

  selectContext: (contextId, preset = 'default') => {
    const kind = inferKind(contextId)
    set((s) => {
      const cur = s.getContextLayout(contextId)
      let nextLayout = cur
      if (preset === 'terminal') {
        nextLayout = { ...cur, showTerminal: true, soloPanel: 'terminal' }
      } else if (preset === 'editor') {
        nextLayout = { ...cur, showEditor: true, soloPanel: 'editor' }
      } else if (preset === 'agent' && kind === 'task') {
        nextLayout = { ...cur, showAgent: true, soloPanel: 'agent' }
      }
      return {
        activeContextId: contextId,
        contextLayouts: { ...s.contextLayouts, [contextId]: nextLayout },
      }
    })
    savePersistedNavState(get())
  },

  togglePanel: async (panel) => {
    const st = get()
    const ctxId = st.activeContextId
    const kind = inferKind(ctxId)
    if (panel === 'agent' && kind !== 'task') return
    if (panel === 'editor' && kind === 'standalone') return

    const cur = st.getContextLayout(ctxId)
    const isEditorVisible = cur.soloPanel ? cur.soloPanel === 'editor' : cur.showEditor
    const isAgentVisible = cur.soloPanel ? cur.soloPanel === 'agent' : cur.showAgent
    const isTermVisible = cur.soloPanel ? cur.soloPanel === 'terminal' : cur.showTerminal

    let next: ContextLayout = { ...cur }

    if (panel === 'editor') {
      if (isEditorVisible) {
        // Closing code panel returns cleanly to chat (or terminal for non-task contexts).
        next = {
          ...cur,
          showEditor: false,
          showAgent: kind === 'task' ? true : cur.showAgent,
          soloPanel: kind === 'task' ? (cur.showTerminal ? null : 'agent') : null,
        }
      } else {
        // Opening code panel defaults to clean full-width review (zero 3-column cramping).
        next = {
          ...cur,
          showEditor: true,
          soloPanel: 'editor',
        }
      }
    } else if (panel === 'agent') {
      if (cur.soloPanel && cur.soloPanel !== 'agent') {
        next = { ...cur, showAgent: true, soloPanel: 'agent' }
      } else {
        next = { ...cur, showAgent: !isAgentVisible, soloPanel: null }
      }
    } else if (panel === 'terminal') {
      next = { ...cur, showTerminal: !isTermVisible, soloPanel: null }
    }

    // Ensure at least one panel remains visible.
    if (!next.showAgent && !next.showEditor && !next.showTerminal) {
      if (panel === 'agent') next.showAgent = true
      if (panel === 'editor') next.showEditor = true
      if (panel === 'terminal') next.showTerminal = true
    }

    set((s) => ({
      contextLayouts: { ...s.contextLayouts, [ctxId]: next },
    }))

    // Auto-spawn a terminal tab in this context's directory when opening Terminal panel for the first time.
    if (panel === 'terminal' && next.showTerminal) {
      await get().ensureTerminal(ctxId)
    }
  },

  focusSoloPanel: async (panel) => {
    const st = get()
    const ctxId = st.activeContextId
    const kind = inferKind(ctxId)
    if (panel === 'agent' && kind !== 'task') return
    if (panel === 'editor' && kind === 'standalone') return

    const cur = st.getContextLayout(ctxId)
    const nextSolo = cur.soloPanel === panel ? null : panel
    const next: ContextLayout = {
      ...cur,
      soloPanel: nextSolo,
      showAgent: nextSolo === 'agent' ? true : cur.showAgent,
      showEditor: nextSolo === 'editor' ? true : cur.showEditor,
      showTerminal: nextSolo === 'terminal' ? true : cur.showTerminal,
    }
    set((s) => ({
      contextLayouts: { ...s.contextLayouts, [ctxId]: next },
    }))
    if (nextSolo === 'terminal') {
      await get().ensureTerminal(ctxId)
    }
  },

  setLayoutRatios: ({ agentEditorRatio, topBottomRatio, docRatio }) => {
    const patch: Partial<ContextLayout> = {}
    if (agentEditorRatio !== undefined) patch.agentEditorRatio = Math.max(0.2, Math.min(0.8, agentEditorRatio))
    if (topBottomRatio !== undefined) patch.topBottomRatio = Math.max(0.22, Math.min(0.85, topBottomRatio))
    if (docRatio !== undefined) patch.docRatio = Math.max(0.25, Math.min(0.75, docRatio))
    set((s) => patchLayout(s, s.activeContextId, patch))
  },

  toggleTerminalPosition: () => {
    const ctxId = get().activeContextId
    const next = get().getContextLayout(ctxId).terminalPosition === 'bottom' ? 'right' : 'bottom'
    try {
      localStorage.setItem('aio_term_pos_v1', next)
    } catch {
      // ignore
    }
    set((s) => patchLayout(s, ctxId, { terminalPosition: next }))
  },

  setTerminalRightRatio: (ratio) => {
    const clamped = Math.max(0.22, Math.min(0.82, ratio))
    try {
      localStorage.setItem('aio_term_right_ratio_v1', String(clamped))
    } catch {
      // ignore
    }
    set((s) => patchLayout(s, s.activeContextId, { terminalRightRatio: clamped }))
  },

  selectRunForTask: (taskId, runId) => {
    set((s) => ({
      selectedRunByTask: { ...s.selectedRunByTask, [taskId]: runId },
    }))
    savePersistedNavState(get())
  },

  setTaskViewMode: (taskId, mode) => {
    set((s) => ({
      taskViewModeByTask: { ...s.taskViewModeByTask, [taskId]: mode },
    }))
    savePersistedNavState(get())
  },

  setGitChangeCount: (rootDir, count) =>
    set((s) => {
      if (s.gitChangeCountByRoot[rootDir] === count) return s
      return { gitChangeCountByRoot: { ...s.gitChangeCountByRoot, [rootDir]: count } }
    }),

  setIdeInstalled: (installed) => set({ ideInstalled: installed }),

  ensureTerminal: async (contextId) => {
    if (get().contextTerminals[contextId]?.tabs.length) return
    const pending = openingTerminals.get(contextId)
    if (pending) return pending
    const request = get().createTab({ contextId })
    openingTerminals.set(contextId, request)
    try {
      await request
    } finally {
      if (openingTerminals.get(contextId) === request) openingTerminals.delete(contextId)
    }
  },

  createTab: async (opts) => {
    const st = get()
    const client = st.client
    if (!client) return
    const ctxId = opts?.contextId ?? st.activeContextId
    const ctx = resolveContextFromState(ctxId, st.projects, st.tasks, st.runs, st.selectedRunByTask)
    const dir = opts?.dir ?? (ctx.rootDir || undefined)
    // Show the destination now. A slow PTY response must never navigate or reopen a hidden panel.
    if (!st.getContextLayout(ctxId).showTerminal) {
      set((s) => patchLayout(s, ctxId, { showTerminal: true }))
    }
    const term = await client.createTerminal({
      context_id: ctxId,
      dir,
      ssh_host: opts?.sshHost,
      title: opts?.title,
      cols: 120,
      rows: 30,
    })
    const paneId = nextPaneId()
    const tab: TerminalTab = {
      id: `tab-${term.id}`,
      title: term.title,
      root: { type: 'leaf', paneId, terminalId: term.id },
      activePaneId: paneId,
    }
    set((s) => {
      if (s.client !== client) return s
      const bucket = s.contextTerminals[ctxId] ?? { tabs: [], activeTabId: null }
      return {
        terminals: { ...s.terminals, [term.id]: term },
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            tabs: [...bucket.tabs, tab],
            activeTabId: tab.id,
          },
        },
      }
    })
  },

  setActiveTab: (ctxId, tabId) =>
    set((s) => {
      const bucket = s.contextTerminals[ctxId]
      if (!bucket) return s
      return {
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: { ...bucket, activeTabId: tabId, zoomedPaneId: null },
        },
      }
    }),

  renameTab: async (ctxId, tabId, title) => {
    const trimmed = title.trim()
    if (!trimmed) return
    const bucket = get().contextTerminals[ctxId]
    const tab = bucket?.tabs.find((t) => t.id === tabId)
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      return {
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            tabs: cur.tabs.map((t) => (t.id === tabId ? { ...t, title: trimmed } : t)),
          },
        },
      }
    })
    if (tab && tab.root.type === 'leaf' && get().client) {
      try {
        await get().client!.renameTerminal(tab.root.terminalId, trimmed)
      } catch {
        // ignore
      }
    }
  },

  closeTab: async (ctxId, tabId) => {
    const bucket = get().contextTerminals[ctxId]
    const tab = bucket?.tabs.find((t) => t.id === tabId)
    if (!tab) return
    const leaves = collectLeaves(tab.root)
    const client = get().client
    if (client) {
      await Promise.allSettled(leaves.map((l) => client.deleteTerminal(l.terminalId)))
    }
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      const nextTabs = cur.tabs.filter((t) => t.id !== tabId)
      const nextTerms = { ...s.terminals }
      for (const l of leaves) delete nextTerms[l.terminalId]
      const nextActive =
        cur.activeTabId === tabId ? nextTabs[Math.max(0, nextTabs.length - 1)]?.id ?? null : cur.activeTabId
      return {
        terminals: nextTerms,
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            tabs: nextTabs,
            activeTabId: nextActive,
            zoomedPaneId: leaves.some((l) => l.paneId === cur.zoomedPaneId) ? null : cur.zoomedPaneId,
            searchPaneId: leaves.some((l) => l.paneId === cur.searchPaneId) ? null : cur.searchPaneId,
          },
        },
      }
    })
  },

  splitActivePane: async (direction, opts) => {
    const st = get()
    if (!st.client) return
    const ctxId = opts?.contextId ?? st.activeContextId
    const bucket = st.contextTerminals[ctxId]
    const tab = bucket?.tabs.find((t) => t.id === bucket.activeTabId)
    if (!tab) {
      await st.createTab({ contextId: ctxId, dir: opts?.dir, sshHost: opts?.sshHost })
      return
    }
    const activeLeaf = findLeafByPaneId(tab.root, tab.activePaneId)
    const activeTerm = activeLeaf ? st.terminals[activeLeaf.terminalId] : undefined
    const ctx = resolveContextFromState(ctxId, st.projects, st.tasks, st.runs, st.selectedRunByTask)
    const dir = opts?.dir ?? activeTerm?.dir ?? (ctx.rootDir || undefined)
    const newTerm = await st.client.createTerminal({
      context_id: ctxId,
      dir,
      ssh_host: opts?.sshHost,
      cols: 100,
      rows: 28,
    })
    const newPaneId = nextPaneId()
    const nextRoot = splitPaneNode(tab.root, tab.activePaneId, direction, newPaneId, newTerm.id)
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      return {
        terminals: { ...s.terminals, [newTerm.id]: newTerm },
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            zoomedPaneId: null,
            tabs: cur.tabs.map((t) =>
              t.id === tab.id ? { ...t, root: nextRoot, activePaneId: newPaneId } : t,
            ),
          },
        },
      }
    })
  },

  closePane: async (ctxId, paneId) => {
    const st = get()
    const bucket = st.contextTerminals[ctxId]
    const tab = bucket?.tabs.find((t) => findLeafByPaneId(t.root, paneId) !== null)
    if (!tab) return
    const leaf = findLeafByPaneId(tab.root, paneId)
    if (!leaf) return

    const nextRoot = removePaneNode(tab.root, paneId)
    if (!nextRoot) {
      await st.closeTab(ctxId, tab.id)
      return
    }

    if (st.client) {
      void st.client.deleteTerminal(leaf.terminalId).catch(() => {})
    }
    const remaining = collectLeaves(nextRoot)
    const nextActivePane = tab.activePaneId === paneId ? remaining[0].paneId : tab.activePaneId
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      const nextTerms = { ...s.terminals }
      delete nextTerms[leaf.terminalId]
      return {
        terminals: nextTerms,
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            zoomedPaneId: cur.zoomedPaneId === paneId ? null : cur.zoomedPaneId,
            searchPaneId: cur.searchPaneId === paneId ? null : cur.searchPaneId,
            tabs: cur.tabs.map((t) =>
              t.id === tab.id ? { ...t, root: nextRoot, activePaneId: nextActivePane } : t,
            ),
          },
        },
      }
    })
  },

  setActivePane: (ctxId, tabId, paneId) =>
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      return {
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            activeTabId: tabId,
            tabs: cur.tabs.map((t) => (t.id === tabId ? { ...t, activePaneId: paneId } : t)),
          },
        },
      }
    }),

  setSplitRatio: (ctxId, tabId, splitId, ratio) =>
    set((s) => {
      const cur = s.contextTerminals[ctxId]
      if (!cur) return s
      return {
        contextTerminals: {
          ...s.contextTerminals,
          [ctxId]: {
            ...cur,
            tabs: cur.tabs.map((t) =>
              t.id === tabId ? { ...t, root: updateSplitRatio(t.root, splitId, ratio) } : t,
            ),
          },
        },
      }
    }),

  toggleZoomPane: (paneId) =>
    set((s) => {
      const id = s.activeContextId
      const bucket = s.contextTerminals[id]
      if (!bucket) return s
      const zoomedPaneId = bucket.zoomedPaneId === paneId ? null : paneId
      return { contextTerminals: { ...s.contextTerminals, [id]: { ...bucket, zoomedPaneId } } }
    }),

  setSearchPane: (searchPaneId) => set((s) => {
    const id = s.activeContextId
    const bucket = s.contextTerminals[id]
    if (!bucket) return s
    return { contextTerminals: { ...s.contextTerminals, [id]: { ...bucket, searchPaneId } } }
  }),
}))
