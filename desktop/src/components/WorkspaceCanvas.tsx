import { useMemo, useRef, useState } from 'react'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import { AgentPanel } from '../modes/agent/AgentPanel'
import { LightweightCodePanel } from '../modes/editor/LightweightCodePanel'
import { TerminalPanel } from '../modes/terminal/TerminalPanel'
import { resolveContextFromState, useAppStore } from '../stores/appStore'

type ActiveGutter = 'agent-editor' | 'terminal-right' | 'terminal-bottom' | null

export function WorkspaceCanvas() {
  const hydrated = useAppStore((s) => s.hydrated)
  const activeContextId = useAppStore((s) => s.activeContextId)
  const projects = useAppStore((s) => s.projects)
  const tasks = useAppStore((s) => s.tasks)
  const runs = useAppStore((s) => s.runs)
  const selectedRunByTask = useAppStore((s) => s.selectedRunByTask)
  const activeLayout = useAppStore((s) => s.contextLayouts[activeContextId])
  const getContextLayout = useAppStore((s) => s.getContextLayout)
  const togglePanel = useAppStore((s) => s.togglePanel)
  const focusSoloPanel = useAppStore((s) => s.focusSoloPanel)
  const setLayoutRatios = useAppStore((s) => s.setLayoutRatios)
  const toggleTerminalPosition = useAppStore((s) => s.toggleTerminalPosition)
  const setTerminalRightRatio = useAppStore((s) => s.setTerminalRightRatio)

  const rootRef = useRef<HTMLDivElement | null>(null)
  const topRowRef = useRef<HTMLDivElement | null>(null)
  const [activeGutter, setActiveGutter] = useState<ActiveGutter>(null)

  const ctx = useMemo(
    () => resolveContextFromState(activeContextId, projects, tasks, runs, selectedRunByTask),
    [activeContextId, projects, tasks, runs, selectedRunByTask],
  )

  // Avoid flashing the standalone Terminal splash screen before initial daemon hydration completes
  if (!hydrated) {
    return <div className="h-full w-full" style={{ backgroundColor: 'var(--bg-canvas)' }} />
  }

  const layout = ctx.id === activeContextId && activeLayout ? activeLayout : getContextLayout(ctx.id)
  const { terminalPosition, terminalRightRatio, filePreview } = layout

  const showAgent =
    ctx.kind === 'task' &&
    (layout.soloPanel ? layout.soloPanel === 'agent' : layout.showAgent)
  const showEditor =
    ctx.kind !== 'standalone' &&
    Boolean(ctx.rootDir) &&
    (layout.soloPanel ? layout.soloPanel === 'editor' : layout.showEditor)
  const rawShowTerminal = layout.soloPanel
    ? layout.soloPanel === 'terminal'
    : layout.showTerminal
  const showTerminal = rawShowTerminal || (!showAgent && !showEditor)

  const hasTop = showAgent || showEditor
  const dockRight = hasTop && showTerminal && terminalPosition === 'right'
  const showRightExpandHandle = hasTop && !showTerminal && terminalPosition === 'right' && !filePreview

  const beginDrag = (
    e: React.MouseEvent,
    gutter: Exclude<ActiveGutter, null>,
    cursor: 'col-resize' | 'row-resize',
    onMove: (ev: MouseEvent) => void,
    onDone?: () => void,
  ) => {
    e.preventDefault()
    setActiveGutter(gutter)
    const prevCursor = document.body.style.cursor
    const prevSelect = document.body.style.userSelect
    document.body.style.cursor = cursor
    document.body.style.userSelect = 'none'
    document.body.classList.add('aio-resizing')

    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.style.cursor = prevCursor
      document.body.style.userSelect = prevSelect
      document.body.classList.remove('aio-resizing')
      setActiveGutter(null)
      onDone?.()
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  const startVerticalResize = (e: React.MouseEvent) => {
    const rect = rootRef.current?.getBoundingClientRect()
    if (!rect || rect.height <= 0) return
    beginDrag(e, 'terminal-bottom', 'row-resize', (ev) => {
      setLayoutRatios({ topBottomRatio: (ev.clientY - rect.top) / rect.height })
    })
  }

  const startRightDockResize = (e: React.MouseEvent) => {
    const rect = rootRef.current?.getBoundingClientRect()
    if (!rect || rect.width <= 0) return
    let snappedClosed = false
    beginDrag(
      e,
      'terminal-right',
      'col-resize',
      (ev) => {
        const rightWidth = rect.right - ev.clientX
        if (rightWidth < 120) {
          snappedClosed = true
          return
        }
        snappedClosed = false
        setTerminalRightRatio((ev.clientX - rect.left) / rect.width)
      },
      () => {
        if (snappedClosed) {
          void togglePanel('terminal')
        }
      },
    )
  }

  const startHorizontalResize = (e: React.MouseEvent) => {
    const rect = topRowRef.current?.getBoundingClientRect()
    if (!rect || rect.width <= 0) return
    beginDrag(e, 'agent-editor', 'col-resize', (ev) => {
      setLayoutRatios({ agentEditorRatio: (ev.clientX - rect.left) / rect.width })
    })
  }

  return (
    <div
      ref={rootRef}
      className={`relative flex h-full w-full overflow-hidden ${dockRight ? 'flex-row' : 'flex-col'}`}
    >
      {/* Primary Area: Agent (left) + Editor/Diff (right) */}
      {hasTop && (
        <div
          ref={topRowRef}
          className="flex min-h-0 min-w-0 overflow-hidden"
          style={
            showTerminal
              ? {
                  flexBasis: `${(dockRight ? terminalRightRatio : layout.topBottomRatio) * 100}%`,
                  flexGrow: 0,
                  flexShrink: 0,
                }
              : { flex: 1 }
          }
        >
          {showAgent && (
            <div
              className="min-h-0 min-w-0 overflow-hidden"
              style={
                showEditor
                  ? { flexBasis: `${layout.agentEditorRatio * 100}%`, flexGrow: 0, flexShrink: 0 }
                  : { flex: 1 }
              }
            >
              <AgentPanel
                context={ctx}
                isSolo={layout.soloPanel === 'agent'}
                onToggleSolo={() => void focusSoloPanel('agent')}
                onClosePanel={() => void togglePanel('agent')}
              />
            </div>
          )}

          {showAgent && showEditor && (
            <div
              role="separator"
              aria-orientation="vertical"
              data-resizing={activeGutter === 'agent-editor' ? 'true' : undefined}
              onMouseDown={startHorizontalResize}
              onDoubleClick={() => setLayoutRatios({ agentEditorRatio: 0.54 })}
              className="aio-resize-gutter aio-resize-gutter-col shrink-0"
              title="拖拽调整宽度（双击还原）"
            />
          )}

          {showEditor && (
            <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
              <LightweightCodePanel
                key={JSON.stringify([ctx.id, ctx.rootDir])}
                context={ctx}
                isSolo={layout.soloPanel === 'editor'}
                onToggleSolo={() => void focusSoloPanel('editor')}
                onClosePanel={() => void togglePanel('editor')}
              />
            </div>
          )}
        </div>
      )}

      {/* Draggable Resize Handle (Bottom Dock OR Right Sidebar Dock) */}
      {hasTop && showTerminal && (
        <div
          role="separator"
          aria-orientation={dockRight ? 'vertical' : 'horizontal'}
          data-resizing={
            activeGutter === (dockRight ? 'terminal-right' : 'terminal-bottom') ? 'true' : undefined
          }
          onMouseDown={dockRight ? startRightDockResize : startVerticalResize}
          onDoubleClick={() => {
            if (dockRight) setTerminalRightRatio(0.6)
            else setLayoutRatios({ topBottomRatio: 0.68 })
          }}
          className={
            dockRight
              ? 'group/right-edge aio-resize-gutter aio-resize-gutter-col shrink-0'
              : 'aio-resize-gutter aio-resize-gutter-row shrink-0'
          }
          title={dockRight ? '拖拽调整终端边栏宽度（双击还原）' : '拖拽调整终端高度（双击还原）'}
        >
          {dockRight && (
            <button
              type="button"
              onMouseDown={(e) => e.stopPropagation()}
              onDoubleClick={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                void togglePanel('terminal')
              }}
              aria-label="收起终端边栏"
              className="aio-edge-toggle absolute left-1/2 top-1/2 z-20 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-0 group-hover/right-edge:opacity-100 focus-visible:opacity-100"
              title="收起终端边栏 (Alt+3)"
            >
              <ChevronRight className="h-3 w-3" />
            </button>
          )}
        </div>
      )}

      {/* Context-scoped Terminal (Bottom Dock, Right Sidebar, or Fullscreen) */}
      {showTerminal && (
        <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
          <TerminalPanel
            key={ctx.id}
            context={ctx}
            isSolo={layout.soloPanel === 'terminal'}
            canClosePanel={hasTop || ctx.kind !== 'standalone'}
            dockPosition={terminalPosition}
            onToggleDockPosition={toggleTerminalPosition}
            onToggleSolo={() => void focusSoloPanel('terminal')}
            onClosePanel={() => void togglePanel('terminal')}
          />
        </div>
      )}

      {/* Right Edge Expand Handle when Right Terminal Sidebar is collapsed */}
      {showRightExpandHandle && (
        <div className="group/right-open absolute inset-y-0 right-0 z-20 flex w-4 items-center justify-end">
          <button
            type="button"
            onClick={() => void togglePanel('terminal')}
            aria-label="展开终端边栏"
            className="aio-edge-toggle mr-0.5 rounded-l-full border-r-0 opacity-0 backdrop-blur-md group-hover/right-open:opacity-100 focus-visible:opacity-100"
            title="展开终端边栏 (Alt+3)"
          >
            <ChevronLeft className="h-3 w-3" />
          </button>
        </div>
      )}
    </div>
  )
}
