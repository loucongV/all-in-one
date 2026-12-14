import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Menu, MenuButton, MenuItem, MenuItems, MenuSeparator } from '@headlessui/react'
import {
  AlertTriangle,
  Columns2,
  Ellipsis,
  ExternalLink,
  type LucideIcon,
  Maximize2,
  Minimize2,
  PanelBottom,
  PanelRight,
  Plus,
  Rows2,
  Search,
  Server,
  SquareTerminal,
  Terminal as TerminalIcon,
  X,
} from 'lucide-react'
import { useAppStore, type TerminalTab } from '../../stores/appStore'
import type { WorkspaceContext } from '../../types'
import { collectLeaves, findLeafByPaneId, type PaneNode } from './paneTree'
import { XTermView } from './XTermView'

interface TerminalPanelProps {
  context: WorkspaceContext
  isSolo: boolean
  canClosePanel: boolean
  dockPosition?: 'bottom' | 'right'
  onToggleDockPosition?: () => void
  onToggleSolo: () => void
  onClosePanel: () => void
}

interface CloseGuardState {
  kind: 'tab' | 'pane'
  targetId: string
  label: string
  ports: number[]
}

const toolbarButton = [
  'flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-secondary)] transition-colors',
  'hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] aria-expanded:bg-[var(--bg-hover)]',
  'focus-visible:outline-2 focus-visible:outline-[var(--accent-border)]',
].join(' ')

function TerminalAction({ icon: Icon, label, shortcut, onClick }: {
  icon: LucideIcon
  label: string
  shortcut?: string
  onClick: () => void
}) {
  return (
    <MenuItem as="button" type="button" className="aio-select-option w-full" onClick={onClick}>
      <span className="flex items-center gap-2">
        <Icon className="h-3.5 w-3.5 text-[var(--text-secondary)]" aria-hidden="true" />
        {label}
      </span>
      {shortcut && <kbd className="text-[10.5px] text-[var(--text-secondary)]">{shortcut}</kbd>}
    </MenuItem>
  )
}

function openLocalPort(port: number) {
  const url = `http://127.0.0.1:${port}`
  if (window.aioDesktop?.openExternal) {
    void window.aioDesktop.openExternal(url)
  } else {
    window.open(url, '_blank', 'noopener,noreferrer')
  }
}

export function TerminalPanel({
  context,
  isSolo,
  canClosePanel,
  dockPosition = 'bottom',
  onToggleDockPosition,
  onToggleSolo,
  onClosePanel,
}: TerminalPanelProps) {
  const client = useAppStore((s) => s.client)
  const theme = useAppStore((s) => s.theme)
  const contextTerminals = useAppStore((s) => s.contextTerminals)
  const terminals = useAppStore((s) => s.terminals)
  const sshHosts = useAppStore((s) => s.sshHosts)
  const createTab = useAppStore((s) => s.createTab)
  const setActiveTab = useAppStore((s) => s.setActiveTab)
  const renameTab = useAppStore((s) => s.renameTab)
  const closeTab = useAppStore((s) => s.closeTab)
  const splitActivePane = useAppStore((s) => s.splitActivePane)
  const closePane = useAppStore((s) => s.closePane)
  const setActivePane = useAppStore((s) => s.setActivePane)
  const setSplitRatio = useAppStore((s) => s.setSplitRatio)
  const toggleZoomPane = useAppStore((s) => s.toggleZoomPane)
  const setSearchPane = useAppStore((s) => s.setSearchPane)

  const [editingTabId, setEditingTabId] = useState<string | null>(null)
  const [draftTitle, setDraftTitle] = useState('')
  const [oscTitles, setOscTitles] = useState<Record<string, string>>({})
  const [portsByTermId, setPortsByTermId] = useState<Record<string, number[]>>({})
  const [closeGuard, setCloseGuard] = useState<CloseGuardState | null>(null)

  const bucket = contextTerminals[context.id] ?? { tabs: [], activeTabId: null }
  const { tabs, zoomedPaneId = null, searchPaneId = null } = bucket
  const activeTab = tabs.find((t) => t.id === bucket.activeTabId) ?? tabs[0] ?? null
  const activeTabRef = useRef<HTMLDivElement>(null)
  const movePanel = canClosePanel && !isSolo ? onToggleDockPosition : undefined
  const isDesktop = window.aioDesktop?.isElectron
  const isMac = isDesktop ? window.aioDesktop?.platform === 'darwin' : /Mac/.test(navigator.platform)
  const modifier = isMac ? 'Cmd' : 'Ctrl'

  useEffect(() => {
    activeTabRef.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [activeTab?.id])

  const allTermIdsKey = useMemo(() => {
    const ids: string[] = []
    for (const t of tabs) {
      for (const leaf of collectLeaves(t.root)) {
        if (terminals[leaf.terminalId]?.alive !== false) {
          ids.push(leaf.terminalId)
        }
      }
    }
    return ids.join(',')
  }, [tabs, terminals])

  // Lightweight port polling for alive terminals in this context (zero polling when empty).
  useEffect(() => {
    if (!client || !allTermIdsKey) {
      setPortsByTermId({})
      return
    }
    const ids = allTermIdsKey.split(',').filter(Boolean)
    let cancelled = false
    const poll = async () => {
      const results = await Promise.all(
        ids.map(async (id) => {
          try {
            const ports = await client.sessionPorts(id)
            return [id, ports] as const
          } catch {
            return [id, [] as number[]] as const
          }
        }),
      )
      if (cancelled) return
      const next: Record<string, number[]> = {}
      for (const [id, ports] of results) {
        if (ports.length > 0) next[id] = ports
      }
      setPortsByTermId((prev) => {
        const prevKeys = Object.keys(prev)
        const nextKeys = Object.keys(next)
        if (
          prevKeys.length === nextKeys.length &&
          nextKeys.every((k) => {
            const a = prev[k]
            const b = next[k]
            return a && b && a.length === b.length && a.every((v, i) => v === b[i])
          })
        ) {
          return prev
        }
        return next
      })
    }
    void poll()
    const timer = window.setInterval(() => void poll(), 4000)
    return () => {
      cancelled = true
      window.clearInterval(timer)
    }
  }, [client, allTermIdsKey])

  const requestCloseTab = useCallback(
    async (tab: TerminalTab) => {
      if (!client) {
        await closeTab(context.id, tab.id)
        return
      }
      const leaves = collectLeaves(tab.root)
      const portSet = new Set<number>()
      await Promise.all(
        leaves.map(async (l) => {
          try {
            const ps = await client.sessionPorts(l.terminalId)
            for (const p of ps) portSet.add(p)
          } catch {
            // ignore
          }
        }),
      )
      const ports = Array.from(portSet).sort((a, b) => a - b)
      if (ports.length > 0) {
        setCloseGuard({ kind: 'tab', targetId: tab.id, label: tab.title, ports })
        return
      }
      await closeTab(context.id, tab.id)
    },
    [client, closeTab, context.id],
  )

  const requestClosePane = useCallback(
    async (paneId: string, terminalId: string, label: string) => {
      if (!client) {
        await closePane(context.id, paneId)
        return
      }
      try {
        const ports = await client.sessionPorts(terminalId)
        if (ports.length > 0) {
          setCloseGuard({ kind: 'pane', targetId: paneId, label, ports })
          return
        }
      } catch {
        // ignore
      }
      await closePane(context.id, paneId)
    },
    [client, closePane, context.id],
  )

  const confirmCloseGuard = async () => {
    if (!closeGuard) return
    const target = closeGuard
    setCloseGuard(null)
    if (target.kind === 'tab') {
      await closeTab(context.id, target.targetId)
    } else {
      await closePane(context.id, target.targetId)
    }
  }

  if (!client) {
    return (
      <div className="flex h-full items-center justify-center text-xs" style={{ color: 'var(--text-muted)' }}>
        等待连接 aio daemon…
      </div>
    )
  }

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Context-scoped Terminal Tab & Split Bar */}
      <div
        className="flex h-[var(--panel-header-height)] shrink-0 items-center gap-1 border-b px-2.5"
        style={{ backgroundColor: 'var(--bg-chrome)', borderColor: 'var(--border-subtle)' }}
      >
        <div
          className="aio-no-scrollbar flex min-w-0 items-center gap-1 overflow-x-auto"
          onWheel={(event) => {
            if (!event.ctrlKey && !event.shiftKey && !event.deltaX) {
              event.currentTarget.scrollLeft += event.deltaY
            }
          }}
        >
          {tabs.map((tab) => {
            const isActive = activeTab?.id === tab.id
            const leaves = collectLeaves(tab.root)
            const paneCount = leaves.length
            const firstLeaf = leaves[0]
            const meta = firstLeaf ? terminals[firstLeaf.terminalId] : undefined
            const isSSH = Boolean(meta?.ssh_host)
            const osc = firstLeaf ? oscTitles[firstLeaf.terminalId] : undefined
            const tabPorts = Array.from(
              new Set(leaves.flatMap((l) => portsByTermId[l.terminalId] ?? [])),
            ).sort((a, b) => a - b)

            return (
              <div
                key={tab.id}
                ref={isActive ? activeTabRef : undefined}
                onClick={() => setActiveTab(context.id, tab.id)}
                onDoubleClick={() => {
                  setEditingTabId(tab.id)
                  setDraftTitle(tab.title)
                }}
                className="aio-terminal-tab group flex h-7 max-w-[240px] shrink-0 cursor-pointer items-center gap-1.5 rounded-lg pl-2 pr-1 text-xs transition-colors"
                aria-current={isActive || undefined}
                title={osc ? `${tab.title} — ${osc}` : tab.title}
              >
                {isSSH ? (
                  <Server className="h-3.5 w-3.5 shrink-0 text-[var(--text-secondary)]" />
                ) : (
                  <SquareTerminal className="h-3.5 w-3.5 shrink-0 text-[var(--text-secondary)]" />
                )}
                {editingTabId === tab.id ? (
                  <input
                    autoFocus
                    value={draftTitle}
                    onChange={(e) => setDraftTitle(e.target.value)}
                    onBlur={() => {
                      void renameTab(context.id, tab.id, draftTitle)
                      setEditingTabId(null)
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        void renameTab(context.id, tab.id, draftTitle)
                        setEditingTabId(null)
                      } else if (e.key === 'Escape') {
                        setEditingTabId(null)
                      }
                    }}
                    onClick={(e) => e.stopPropagation()}
                    className="w-24 border-b border-[var(--accent)] bg-transparent outline-none"
                  />
                ) : (
                  <span className="truncate font-medium">{tab.title}</span>
                )}
                {paneCount > 1 && (
                  <span className="text-[10px] tabular-nums text-[var(--text-secondary)]" title={`${paneCount} 个窗格`}>
                    {paneCount}
                  </span>
                )}
                {tabPorts.slice(0, 2).map((port) => (
                  <button
                    key={port}
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation()
                      openLocalPort(port)
                    }}
                    className="flex shrink-0 items-center gap-1 rounded px-1 text-[10.5px] tabular-nums text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                    title={`检测到监听端口 :${port}，点击在浏览器打开`}
                  >
                    <span className="h-1.5 w-1.5 rounded-full bg-emerald-500" />
                    :{port}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation()
                    void requestCloseTab(tab)
                  }}
                  className="flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-md text-[var(--text-secondary)] opacity-0 transition hover:bg-[var(--border-subtle)] hover:text-[var(--text-primary)] group-hover:opacity-100 focus-visible:opacity-100 [@media(hover:none)]:opacity-100"
                  title="关闭标签页"
                  aria-label={`关闭标签页 · ${tab.title}`}
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            )
          })}
        </div>
        <button
          type="button"
          onClick={() => void createTab({ contextId: context.id })}
          className={toolbarButton}
          aria-label="新建终端标签页"
          title={`在 ${context.title} 新建终端标签页 (${isDesktop ? modifier : 'Alt'}+T)`}
        >
          <Plus className="h-3.5 w-3.5" />
        </button>

        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {(activeTab || movePanel) && (
            <Menu>
              <MenuButton type="button" className={toolbarButton} title="更多终端操作" aria-label="更多终端操作">
                <Ellipsis className="h-4 w-4" />
              </MenuButton>
              <MenuItems
                anchor={{ to: 'bottom end', gap: 5, padding: 8 }}
                modal={false}
                className="aio-menu-surface aio-select-menu"
              >
                {activeTab && (
                  <>
                    <TerminalAction
                      icon={Search}
                      label={searchPaneId === activeTab.activePaneId ? '关闭搜索' : '搜索输出'}
                      shortcut={isDesktop ? `${modifier}+F` : `${modifier}+Shift+F`}
                      onClick={() => setSearchPane(searchPaneId === activeTab.activePaneId ? null : activeTab.activePaneId)}
                    />
                    <TerminalAction
                      icon={Columns2}
                      label="向右分屏"
                      shortcut={isDesktop ? `${modifier}+D` : `${modifier}+Shift+D`}
                      onClick={() => void splitActivePane('horizontal', { contextId: context.id })}
                    />
                    <TerminalAction
                      icon={Rows2}
                      label="向下分屏"
                      shortcut={isDesktop ? `${modifier}+Shift+D` : `${modifier}+Shift+E`}
                      onClick={() => void splitActivePane('vertical', { contextId: context.id })}
                    />
                  </>
                )}
                {movePanel && (
                  <>
                    {activeTab && <MenuSeparator className="mx-1 my-1 border-t border-[var(--border-subtle)]" />}
                    <TerminalAction
                      icon={dockPosition === 'bottom' ? PanelRight : PanelBottom}
                      label={dockPosition === 'bottom' ? '移动到右侧' : '移动到底部'}
                      onClick={movePanel}
                    />
                  </>
                )}
              </MenuItems>
            </Menu>
          )}
          <button
            type="button"
            onClick={onToggleSolo}
            className={toolbarButton}
            title={isSolo ? '还原多面板布局' : '全屏聚焦终端'}
          >
            {isSolo ? (
              <Minimize2 className="h-3.5 w-3.5 text-sky-400" />
            ) : (
              <Maximize2 className="h-3.5 w-3.5" />
            )}
          </button>
          {canClosePanel && (
            <button
              type="button"
              onClick={onClosePanel}
              className={toolbarButton}
              title="隐藏终端面板"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      </div>

      {/* Active Listening Port Close Guard Banner */}
      {closeGuard && (
        <div
          className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1.5 text-[11px]"
          style={{
            backgroundColor: 'rgba(245, 158, 11, 0.1)',
            borderColor: 'rgba(245, 158, 11, 0.3)',
            color: 'var(--text-primary)',
          }}
        >
          <span className="flex items-center gap-1.5">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-amber-400" />
            <span>
              端口护航：<strong>{closeGuard.label}</strong> 正在监听{' '}
              <span className="font-mono text-amber-300">
                {closeGuard.ports.map((p) => `:${p}`).join(' · ')}
              </span>
              ，关闭将终止对应服务进程。
            </span>
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={() => void confirmCloseGuard()}
              className="rounded bg-rose-500/90 px-2.5 py-0.5 text-[11px] font-medium text-white transition hover:bg-rose-500"
            >
              仍要关闭
            </button>
            <button
              type="button"
              onClick={() => setCloseGuard(null)}
              className="rounded border px-2 py-0.5 text-[11px] transition hover:bg-white/10"
              style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
            >
              取消
            </button>
          </div>
        </div>
      )}

      {/* Main Split Canvas */}
      <div className="relative flex-1 overflow-hidden">
        {!activeTab ? (
          <div className="flex h-full flex-col items-center justify-center gap-4 p-6">
            <div className="flex flex-col items-center gap-1.5 text-center">
              <div
                className="mb-1 flex h-11 w-11 items-center justify-center rounded-xl border"
                style={{ backgroundColor: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
              >
                <TerminalIcon className="h-5 w-5 text-emerald-400" />
              </div>
              <h3 className="text-sm font-semibold" style={{ color: 'var(--text-primary)' }}>
                {context.kind === 'standalone' ? '独立持久化终端工作区' : `${context.title} 终端`}
              </h3>
              <p className="max-w-md text-xs leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
                {context.rootDir
                  ? `新建终端自动定位到 ${context.rootDir} · 支持智能 Ctrl+C、截图贴入、监听端口护航与任意分屏。`
                  : '支持多标签、递归分屏、智能 Ctrl+C、截图贴入、监听端口护航及 ~/.ssh/config 一键直连。'}
              </p>
            </div>
            <div className="flex flex-wrap items-center justify-center gap-2">
              <button
                type="button"
                onClick={() => void createTab({ contextId: context.id })}
                className="aio-btn-primary flex items-center gap-1.5 rounded-lg px-4 py-2 text-xs"
              >
                <Plus className="h-3.5 w-3.5" />
                新建终端
              </button>
              {context.kind === 'standalone' &&
                sshHosts.slice(0, 6).map((h) => (
                  <button
                    key={h.alias}
                    type="button"
                    onClick={() =>
                      void createTab({
                        contextId: 'standalone',
                        sshHost: h.alias,
                        title: `ssh ${h.alias}`,
                      })
                    }
                    className="flex items-center gap-1.5 rounded-lg border px-3 py-2 text-xs transition hover:border-[var(--accent-border)] hover:bg-[var(--bg-hover)]"
                    style={{ backgroundColor: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
                  >
                    <Server className="h-3.5 w-3.5 text-sky-400" />
                    <span className="font-medium">{h.alias}</span>
                    {h.host_name && (
                      <span className="font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
                        {h.host_name}
                      </span>
                    )}
                  </button>
                ))}
            </div>
          </div>
        ) : (
          tabs.map((tab) => {
            const visible = tab.id === activeTab.id
            const zoomedLeaf =
              visible && zoomedPaneId ? findLeafByPaneId(tab.root, zoomedPaneId) : null
            return (
              <div
                key={tab.id}
                className="absolute inset-0"
                style={{
                  visibility: visible ? 'visible' : 'hidden',
                  pointerEvents: visible ? 'auto' : 'none',
                }}
              >
                <PaneNodeView
                  contextId={context.id}
                  tab={tab}
                  node={zoomedLeaf ?? tab.root}
                  isRootSingle={tab.root.type === 'leaf'}
                  visible={visible}
                  client={client}
                  theme={theme}
                  terminals={terminals}
                  oscTitles={oscTitles}
                  portsByTermId={portsByTermId}
                  zoomedPaneId={zoomedPaneId}
                  searchPaneId={searchPaneId}
                  onFocusPane={(paneId) => setActivePane(context.id, tab.id, paneId)}
                  onRatioChange={(splitId, ratio) => setSplitRatio(context.id, tab.id, splitId, ratio)}
                  onClosePane={(paneId, termId, label) => void requestClosePane(paneId, termId, label)}
                  onToggleZoom={toggleZoomPane}
                  onOpenSearch={(paneId) => setSearchPane(paneId)}
                  onCloseSearch={() => setSearchPane(null)}
                  onSplitRight={() => void splitActivePane('horizontal', { contextId: context.id })}
                  onSplitDown={() => void splitActivePane('vertical', { contextId: context.id })}
                  onTitleChange={(termId, nextTitle) =>
                    setOscTitles((prev) => (prev[termId] === nextTitle ? prev : { ...prev, [termId]: nextTitle }))
                  }
                />
              </div>
            )
          })
        )}
      </div>
    </div>
  )
}

interface PaneNodeViewProps {
  contextId: string
  tab: TerminalTab
  node: PaneNode
  isRootSingle: boolean
  visible: boolean
  client: NonNullable<ReturnType<typeof useAppStore.getState>['client']>
  theme: ReturnType<typeof useAppStore.getState>['theme']
  terminals: ReturnType<typeof useAppStore.getState>['terminals']
  oscTitles: Record<string, string>
  portsByTermId: Record<string, number[]>
  zoomedPaneId: string | null
  searchPaneId: string | null
  onFocusPane: (paneId: string) => void
  onRatioChange: (splitId: string, ratio: number) => void
  onClosePane: (paneId: string, terminalId: string, label: string) => void
  onToggleZoom: (paneId: string) => void
  onOpenSearch: (paneId: string) => void
  onCloseSearch: () => void
  onSplitRight: () => void
  onSplitDown: () => void
  onTitleChange: (terminalId: string, title: string) => void
}

function PaneNodeView({
  contextId,
  tab,
  node,
  isRootSingle,
  visible,
  client,
  theme,
  terminals,
  oscTitles,
  portsByTermId,
  zoomedPaneId,
  searchPaneId,
  onFocusPane,
  onRatioChange,
  onClosePane,
  onToggleZoom,
  onOpenSearch,
  onCloseSearch,
  onSplitRight,
  onSplitDown,
  onTitleChange,
}: PaneNodeViewProps) {
  const containerRef = useRef<HTMLDivElement | null>(null)

  if (node.type === 'leaf') {
    const isFocused = tab.activePaneId === node.paneId
    const meta = terminals[node.terminalId]
    const alive = meta ? meta.alive : true
    const isZoomed = zoomedPaneId === node.paneId
    const oscTitle = oscTitles[node.terminalId]
    const paneTitle = oscTitle || meta?.title || node.terminalId
    const ports = portsByTermId[node.terminalId] ?? []

    return (
      <div
        className="flex h-full w-full flex-col overflow-hidden"
        style={{
          outline: !isRootSingle && isFocused ? '1px solid var(--border-active)' : 'none',
          outlineOffset: '-1px',
        }}
      >
        {!isRootSingle && (
          <div
            onMouseDown={() => onFocusPane(node.paneId)}
            className="flex h-6 shrink-0 items-center justify-between gap-2 border-b px-2 text-[11px]"
            style={{
              backgroundColor: 'var(--bg-chrome)',
              borderColor: 'var(--border-subtle)',
              color: isFocused ? 'var(--text-primary)' : 'var(--text-muted)',
            }}
          >
            <div className="flex min-w-0 items-center gap-1.5">
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${alive ? 'bg-emerald-400' : 'bg-slate-500'}`} />
              <span className="truncate font-mono text-[10.5px]">{paneTitle}</span>
              {ports.map((p) => (
                <button
                  key={p}
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation()
                    openLocalPort(p)
                  }}
                  className="flex shrink-0 items-center gap-0.5 rounded bg-emerald-500/15 px-1 font-mono text-[9px] text-emerald-300 hover:bg-emerald-500/25"
                  title={`打开 http://127.0.0.1:${p}`}
                >
                  :{p}
                  <ExternalLink className="h-2.5 w-2.5" />
                </button>
              ))}
            </div>
            <div className="flex shrink-0 items-center gap-0.5">
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation()
                  if (!isFocused) onFocusPane(node.paneId)
                  onToggleZoom(node.paneId)
                }}
                className="rounded p-0.5 hover:bg-white/10"
                title={isZoomed ? '还原分屏' : '放大此窗格'}
              >
                {isZoomed ? <Minimize2 className="h-3 w-3" /> : <Maximize2 className="h-3 w-3" />}
              </button>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation()
                  onClosePane(node.paneId, node.terminalId, paneTitle)
                }}
                className="rounded p-0.5 hover:bg-rose-500/20 hover:text-rose-400"
                title="关闭此窗格"
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          </div>
        )}

        <div className="min-h-0 flex-1">
          <XTermView
            client={client}
            key={node.paneId}
            pane={node}
            theme={theme}
            rootDir={meta?.dir || ''}
            focused={visible && isFocused}
            searchOpen={visible && searchPaneId === node.paneId}
            onOpenSearch={() => onOpenSearch(node.paneId)}
            onCloseSearch={onCloseSearch}
            onFocus={() => onFocusPane(node.paneId)}
            onSplitRight={() => {
              onFocusPane(node.paneId)
              onSplitRight()
            }}
            onSplitDown={() => {
              onFocusPane(node.paneId)
              onSplitDown()
            }}
            onTitleChange={(t) => onTitleChange(node.terminalId, t)}
          />
        </div>
      </div>
    )
  }

  const isHorizontal = node.direction === 'horizontal'
  const startResize = (e: React.MouseEvent) => {
    e.preventDefault()
    const rect = containerRef.current?.getBoundingClientRect()
    if (!rect) return
    document.body.classList.add('aio-resizing')
    document.body.style.userSelect = 'none'
    const onMove = (moveEv: MouseEvent) => {
      const nextRatio = isHorizontal
        ? (moveEv.clientX - rect.left) / rect.width
        : (moveEv.clientY - rect.top) / rect.height
      onRatioChange(node.splitId, nextRatio)
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.classList.remove('aio-resizing')
      document.body.style.userSelect = ''
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  return (
    <div
      ref={containerRef}
      className={`flex h-full w-full overflow-hidden ${isHorizontal ? 'flex-row' : 'flex-col'}`}
    >
      <div
        className="min-h-0 min-w-0 overflow-hidden"
        style={{ flexBasis: `${node.ratio * 100}%`, flexGrow: 0, flexShrink: 0 }}
      >
        <PaneNodeView
          contextId={contextId}
          tab={tab}
          node={node.first}
          isRootSingle={false}
          visible={visible}
          client={client}
          theme={theme}
          terminals={terminals}
          oscTitles={oscTitles}
          portsByTermId={portsByTermId}
          zoomedPaneId={zoomedPaneId}
          searchPaneId={searchPaneId}
          onFocusPane={onFocusPane}
          onRatioChange={onRatioChange}
          onClosePane={onClosePane}
          onToggleZoom={onToggleZoom}
          onOpenSearch={onOpenSearch}
          onCloseSearch={onCloseSearch}
          onSplitRight={onSplitRight}
          onSplitDown={onSplitDown}
          onTitleChange={onTitleChange}
        />
      </div>
      <div
        onMouseDown={startResize}
        className={`aio-resize-gutter shrink-0 ${
          isHorizontal ? 'aio-resize-gutter-col' : 'aio-resize-gutter-row'
        }`}
      />
      <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
        <PaneNodeView
          contextId={contextId}
          tab={tab}
          node={node.second}
          isRootSingle={false}
          visible={visible}
          client={client}
          theme={theme}
          terminals={terminals}
          oscTitles={oscTitles}
          portsByTermId={portsByTermId}
          zoomedPaneId={zoomedPaneId}
          searchPaneId={searchPaneId}
          onFocusPane={onFocusPane}
          onRatioChange={onRatioChange}
          onClosePane={onClosePane}
          onToggleZoom={onToggleZoom}
          onOpenSearch={onOpenSearch}
          onCloseSearch={onCloseSearch}
          onSplitRight={onSplitRight}
          onSplitDown={onSplitDown}
          onTitleChange={onTitleChange}
        />
      </div>
    </div>
  )
}
