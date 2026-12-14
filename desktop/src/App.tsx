import { lazy, Suspense, useEffect, useRef, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import { QuickNotesWidget } from './components/QuickNotesWidget'
import { Sidebar } from './components/Sidebar'
import { WorkspaceCanvas } from './components/WorkspaceCanvas'
import { useAppStore } from './stores/appStore'

const Workboard = lazy(() => import('./workboard/Workboard'))
const ConnectModal = lazy(() =>
  import('./components/ConnectModal').then((m) => ({ default: m.ConnectModal })),
)
const ControlCenterModal = lazy(() =>
  import('./components/ControlCenterModal').then((m) => ({ default: m.ControlCenterModal })),
)
const FilePreviewModal = lazy(() =>
  import('./components/FilePreviewModal').then((m) => ({ default: m.FilePreviewModal })),
)

export function App() {
  const client = useAppStore((s) => s.client)
  const boardTab = useAppStore((s) => s.boardTab)
  const desktopSidebar = useAppStore((s) => s.sidebarOpen)
  const contextId = useAppStore((s) => s.activeContextId)
  const [compact, setCompact] = useState(() => window.matchMedia('(max-width: 620px)').matches)
  const [drawerOpen, setDrawerOpen] = useState(false)
  const sidebarOpen = compact ? drawerOpen : desktopSidebar
  useEffect(() => {
    const media = window.matchMedia('(max-width: 620px)')
    const update = () => setCompact(media.matches)
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
  }, [])
  useEffect(() => { setDrawerOpen(false) }, [contextId, compact])
  const showConnectModal = useAppStore((s) => s.showConnectModal)
  const showControlCenter = useAppStore((s) => s.showControlCenter)
  const filePreview = useAppStore((s) => s.contextLayouts[contextId]?.filePreview)
  const docRatio = useAppStore((s) => s.contextLayouts[contextId]?.docRatio ?? 0.52)
  const setLayoutRatios = useAppStore((s) => s.setLayoutRatios)
  const setShowControlCenter = useAppStore((s) => s.setShowControlCenter)
  const closeFilePreview = useAppStore((s) => s.closeFilePreview)
  const toggleSidebar = () => {
    if (window.matchMedia('(max-width: 620px)').matches) setDrawerOpen((v) => !v)
    else useAppStore.getState().toggleSidebar()
  }
  const bootstrap = useAppStore((s) => s.bootstrap)

  const [docResizing, setDocResizing] = useState(false)
  const mainRowRef = useRef<HTMLDivElement | null>(null)

  const startDocResize = (e: React.MouseEvent) => {
    e.preventDefault()
    const rect = mainRowRef.current?.getBoundingClientRect()
    if (!rect || rect.width <= 0) return
    setDocResizing(true)
    const prevCursor = document.body.style.cursor
    const prevSelect = document.body.style.userSelect
    document.body.style.cursor = 'col-resize'
    document.body.classList.add('aio-resizing')
    document.body.style.userSelect = 'none'
    let latestRatio = docRatio
    let snappedClosed = false
    const onMove = (ev: MouseEvent) => {
      const rightWidth = rect.right - ev.clientX
      if (rightWidth < 140) {
        snappedClosed = true
        return
      }
      snappedClosed = false
      latestRatio = Math.max(0.25, Math.min(0.75, rightWidth / rect.width))
      setLayoutRatios({ docRatio: latestRatio })
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.style.cursor = prevCursor
      document.body.classList.remove('aio-resizing')
      document.body.style.userSelect = prevSelect
      setDocResizing(false)
      if (snappedClosed) {
        closeFilePreview()
        return
      }
      try {
        localStorage.setItem('aio_doc_preview_ratio_v1', String(latestRatio))
      } catch {
        // ignore
      }
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  useEffect(() => {
    void bootstrap()
  }, [bootstrap])

  useEffect(() => {
    const dispatchAction = (action: string) => {
      const st = useAppStore.getState()
      const ctxId = st.activeContextId
      const bucket = st.contextTerminals[ctxId]
      const activeTab = bucket?.tabs.find((t) => t.id === bucket.activeTabId)

      switch (action) {
        case 'mode-agent':
          void st.togglePanel('agent')
          break
        case 'mode-terminal':
          void st.togglePanel('editor')
          break
        case 'mode-editor':
          void st.togglePanel('terminal')
          break
        case 'toggle-sidebar':
          toggleSidebar()
          break
        case 'new-tab':
          void st.createTab({ contextId: ctxId })
          break
        case 'split-right':
          void st.splitActivePane('horizontal', { contextId: ctxId })
          break
        case 'split-down':
          void st.splitActivePane('vertical', { contextId: ctxId })
          break
        case 'close-pane':
          if (activeTab) {
            void st.closePane(ctxId, activeTab.activePaneId)
          }
          break
        case 'find-in-pane':
          if (activeTab) {
            st.setSearchPane(
              bucket.searchPaneId === activeTab.activePaneId ? null : activeTab.activePaneId,
            )
          }
          break
      }
    }

    const unsubElectron = window.aioDesktop?.onShortcut(dispatchAction)

    const onKeyDown = (e: KeyboardEvent) => {
      if (window.aioDesktop?.isElectron) return
      const mod = e.metaKey || e.ctrlKey
      if (mod && e.key.toLowerCase() === 'b') {
        e.preventDefault()
        dispatchAction('toggle-sidebar')
      } else if (e.altKey && !mod && e.key === '1') {
        e.preventDefault()
        void useAppStore.getState().togglePanel('agent')
      } else if (e.altKey && !mod && e.key === '2') {
        e.preventDefault()
        void useAppStore.getState().togglePanel('editor')
      } else if (e.altKey && !mod && e.key === '3') {
        e.preventDefault()
        void useAppStore.getState().togglePanel('terminal')
      } else if (e.altKey && !mod && e.key.toLowerCase() === 't') {
        e.preventDefault()
        dispatchAction('new-tab')
      } else if (mod && e.shiftKey && e.key.toLowerCase() === 'd') {
        e.preventDefault()
        dispatchAction('split-right')
      } else if (mod && e.shiftKey && e.key.toLowerCase() === 'e') {
        e.preventDefault()
        dispatchAction('split-down')
      }
    }

    const preventFileNav = (e: DragEvent) => {
      if (e.dataTransfer?.types?.includes('Files')) {
        e.preventDefault()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    window.addEventListener('dragover', preventFileNav)
    window.addEventListener('drop', preventFileNav)

    return () => {
      unsubElectron?.()
      window.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('dragover', preventFileNav)
      window.removeEventListener('drop', preventFileNav)
    }
  }, [])

  return (
    <div
      className="flex h-screen w-screen overflow-hidden"
      style={{ backgroundColor: 'var(--sidebar-bg)' }}
    >
      {compact && sidebarOpen && (
        <button type="button" className="fixed inset-0 z-40 bg-black/20" aria-label="收起侧栏" onClick={toggleSidebar} />
      )}
      {sidebarOpen && <Sidebar toggleSidebar={toggleSidebar} />}

      <div
        className={`relative flex min-w-0 flex-1 flex-col overflow-hidden ${
          sidebarOpen && !compact ? 'py-2 pr-2 pl-0' : 'p-2'
        }`}
      >
        {!sidebarOpen && !(compact && filePreview) && (
          <div className="group/open fixed inset-y-0 left-0 z-30 flex w-4 items-center">
            <button
              type="button"
              onClick={toggleSidebar}
              className="aio-edge-toggle ml-0.5 rounded-r-full border-l-0 opacity-0 backdrop-blur-md group-hover/open:opacity-100 focus-visible:opacity-100 max-[620px]:opacity-100"
              title="展开会话列表 (Ctrl/Cmd+B)"
            >
              <ChevronRight className="h-3 w-3" />
            </button>
          </div>
        )}
        <main
          ref={mainRowRef}
          className="relative flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-[18px]"
          style={{
            backgroundColor: 'var(--bg-canvas)',
            boxShadow: 'var(--canvas-sheet-shadow, 0 2px 16px rgba(0,0,0,0.045), 0 0 0 0.5px rgba(0,0,0,0.075))',
          }}
        >
          <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
            <WorkspaceCanvas />
          </div>

          {filePreview && client && (
            <>
              <div
                role="separator"
                aria-orientation="vertical"
                data-resizing={docResizing ? 'true' : undefined}
                onMouseDown={startDocResize}
                onDoubleClick={() => {
                  setLayoutRatios({ docRatio: 0.52 })
                  try {
                    localStorage.setItem('aio_doc_preview_ratio_v1', '0.52')
                  } catch {
                    // ignore
                  }
                }}
                className="group/doc-edge aio-resize-gutter aio-resize-gutter-col shrink-0"
                title="拖拽调整文档宽度（双击还原）"
              >
                <button
                  type="button"
                  onMouseDown={(e) => e.stopPropagation()}
                  onDoubleClick={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation()
                    closeFilePreview()
                  }}
                  aria-label="收起文档预览"
                  className="aio-edge-toggle absolute left-1/2 top-1/2 z-20 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-0 group-hover/doc-edge:opacity-100 focus-visible:opacity-100"
                  title="收起文档预览"
                >
                  <ChevronRight className="h-3 w-3" />
                </button>
              </div>
              <div
                className="min-h-0 min-w-[min(320px,100%)] shrink-0 overflow-hidden max-[760px]:absolute max-[760px]:inset-0 max-[760px]:z-20 max-[760px]:!w-full"
                style={{ width: `${docRatio * 100}%` }}
              >
                <Suspense fallback={null}>
                  <FilePreviewModal
                    key={contextId}
                    client={client}
                    target={filePreview}
                    onClose={closeFilePreview}
                  />
                </Suspense>
              </div>
            </>
          )}
        </main>
      </div>

      <Suspense fallback={null}>
        {boardTab && client && <Workboard key={client.baseURL} client={client} tab={boardTab} />}
        {showConnectModal && <ConnectModal />}
        {showControlCenter && (
          <ControlCenterModal onClose={() => setShowControlCenter(false)} />
        )}
      </Suspense>
      <QuickNotesWidget />
    </div>
  )
}
