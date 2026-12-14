import { useMemo, useState } from 'react'
import {
  AlertTriangle,
  PanelsTopLeft,
  Bell,
  ChevronLeft,
  FolderGit2,
  FolderPlus,
  MessageSquarePlus,
  Plus,
  Search,
  Settings,
  SquareTerminal,
  X,
} from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import { Menu, MenuButton, MenuItem, MenuItems, MenuSeparator } from '@headlessui/react'
import { getTaskRows, TaskList, TaskStatus, type TaskRow } from './TaskList'
import { CreateFreeChatModal, CreateTaskModal } from './AgentModals'
import { ProjectTeamModal } from './ProjectTeamModal'
import type { Project } from '../types'
import './Sidebar.css'

function TaskAlerts({ rows, onOpen }: { rows: TaskRow[]; onOpen: (id: string) => void }) {
  const items = rows.filter((row) => row.status === 'waiting_input' || row.status === 'error')
  if (!items.length) return null
  const label = `${items.length} 个会话待处理`
  const icon = (
    <>
      <Bell className="size-4" strokeWidth={1.7} />
      <span aria-hidden="true" className="aio-sidebar-badge">{items.length > 99 ? '99+' : items.length}</span>
    </>
  )
  if (items.length === 1) {
    const { task, statusText } = items[0]
    return (
      <button type="button" className="aio-sidebar-tool" aria-label={label}
        title={`${task.title} · ${statusText}`} onClick={() => onOpen(task.id)}>
        {icon}
      </button>
    )
  }
  return (
    <Menu>
      <MenuButton className="aio-sidebar-tool" aria-label={label} title={label}>{icon}</MenuButton>
      <MenuItems anchor={{ to: 'bottom start', gap: 6, padding: 8 }} modal={false}
        className="aio-menu-surface aio-select-menu !w-64" aria-label="待处理会话">
        <div className="px-2.5 py-2 text-[11.5px] text-[var(--text-secondary)]">{label}</div>
        {items.map(({ task, status, statusText }) => (
          <MenuItem as="button" type="button" key={task.id} className="aio-select-option w-full" onClick={() => onOpen(task.id)}>
            <span className="truncate">{task.title}</span>
            <TaskStatus status={status} statusText={statusText} />
          </MenuItem>
        ))}
      </MenuItems>
    </Menu>
  )
}

export function Sidebar({ toggleSidebar }: { toggleSidebar: () => void }) {
  const client = useAppStore((s) => s.client)
  const connected = useAppStore((s) => s.connected)
  const hostLabel = useAppStore((s) => s.hostLabel)
  const daemonVersion = useAppStore((s) => s.daemonVersion)
  const daemonPid = useAppStore((s) => s.daemonPid)
  const binaryChanged = useAppStore((s) => s.binaryChanged)
  const activeStructuredRuns = useAppStore((s) => s.activeStructuredRuns)
  const projects = useAppStore((s) => s.projects)
  const tasks = useAppStore((s) => s.tasks)
  const runs = useAppStore((s) => s.runs)
  const activeContextId = useAppStore((s) => s.activeContextId)
  const selectContext = useAppStore((s) => s.selectContext)
  const setTaskViewMode = useAppStore((s) => s.setTaskViewMode)
  const setShowConnectModal = useAppStore((s) => s.setShowConnectModal)
  const setShowControlCenter = useAppStore((s) => s.setShowControlCenter)
  const ensureTerminal = useAppStore((s) => s.ensureTerminal)

  const [query, setQuery] = useState('')
  const [creatingGroup, setCreatingGroup] = useState(false)
  const [showNewFreeChat, setShowNewFreeChat] = useState(false)
  const [showNewProjectTask, setShowNewProjectTask] = useState(false)
  const [newTaskProjectId, setNewTaskProjectId] = useState<string | undefined>(undefined)
  const [teamProject, setTeamProject] = useState<Project | null>(null)
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem('aio_sidebar_width_v2'))
      if (Number.isFinite(saved) && saved >= 176 && saved <= 420) return saved
    } catch {
      // ignore
    }
    return 216
  })
  const [resizing, setResizing] = useState(false)

  const rows = useMemo(() => getTaskRows(tasks, runs), [tasks, runs])
  const openTask = (id: string) => selectContext(`task:${id}`)
  const openAlert = (id: string) => {
    setQuery('')
    setTaskViewMode(id, 'room')
    selectContext(`task:${id}`, 'agent')
  }

  const startResizeSidebar = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault()
    const startX = e.clientX
    const startW = sidebarWidth
    const maxW = Math.max(260, Math.min(420, Math.floor(window.innerWidth * 0.38)))
    setResizing(true)
    const prevCursor = document.body.style.cursor
    const prevSelect = document.body.style.userSelect
    document.body.style.cursor = 'col-resize'
    document.body.style.userSelect = 'none'
    document.body.classList.add('aio-resizing')

    let latestW = startW
    let snappedClosed = false
    const onMove = (ev: MouseEvent) => {
      const raw = startW + (ev.clientX - startX)
      if (raw < 130) {
        snappedClosed = true
        return
      }
      snappedClosed = false
      latestW = Math.max(176, Math.min(maxW, Math.round(raw)))
      setSidebarWidth(latestW)
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.style.cursor = prevCursor
      document.body.style.userSelect = prevSelect
      document.body.classList.remove('aio-resizing')
      setResizing(false)
      if (snappedClosed) {
        toggleSidebar()
        return
      }
      try {
        localStorage.setItem('aio_sidebar_width_v2', String(latestW))
      } catch {
        // ignore
      }
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  const activeTaskObj = activeContextId.startsWith('task:')
    ? tasks.find((t) => t.id === activeContextId.slice(5))
    : undefined
  const defaultNewTaskProjId = activeTaskObj?.project_id ?? projects[0]?.id ?? null

  return (
    <div className="relative flex shrink-0 select-none max-[620px]:fixed max-[620px]:inset-y-0 max-[620px]:left-0 max-[620px]:z-50">
      <aside
        className="aio-sidebar flex shrink-0 flex-col text-xs max-[620px]:max-w-[85vw]"
        style={{ width: sidebarWidth }}
      >
        <div className="flex h-[54px] shrink-0 items-center gap-2 px-3">
          <button type="button" className="aio-sidebar-brand" onClick={() => setShowConnectModal(true)}
            title={`All-in-One · ${hostLabel} (${connected ? '已连接' : '未连接'})`}>
            <span className="relative">
              <img alt="" className="size-6" src="./icon.svg" draggable={false} />
              <span aria-label={connected ? '已连接' : '未连接'}
                className={`aio-sidebar-connection ${connected ? 'bg-emerald-500' : 'bg-rose-500'}`} />
            </span>
            AIO
          </button>
          <TaskAlerts rows={rows} onOpen={openAlert} />
          <Menu>
            <MenuButton type="button" title="新建会话或分组" aria-label="新建会话或分组"
              className="aio-sidebar-tool aio-create-button">
              <Plus className="size-[17px]" strokeWidth={1.8} />
            </MenuButton>
            <MenuItems anchor={{ to: 'bottom end', gap: 4, padding: 8 }} modal={false}
              className="aio-menu-surface aio-select-menu !w-40">
              <MenuItem as="button" className="aio-select-option w-full" onClick={() => { setNewTaskProjectId(undefined); setShowNewProjectTask(true) }}>
                <span className="flex items-center gap-2.5"><FolderGit2 className="size-3.5 opacity-75" />新项目会话</span>
              </MenuItem>
              <MenuItem as="button" className="aio-select-option w-full" onClick={() => setShowNewFreeChat(true)}>
                <span className="flex items-center gap-2.5"><MessageSquarePlus className="size-3.5 opacity-75" />新自由对话</span>
              </MenuItem>
              <MenuSeparator className="my-1 border-t border-[var(--border-subtle)]" />
              <MenuItem as="button" className="aio-select-option w-full" onClick={() => setCreatingGroup(true)}>
                <span className="flex items-center gap-2.5"><FolderPlus className="size-3.5 opacity-75" />新建分组</span>
              </MenuItem>
            </MenuItems>
          </Menu>
        </div>

        <div className="aio-sidebar-search">
          <Search className="size-3.5 shrink-0" strokeWidth={1.8} />
          <input value={query} onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
                e.stopPropagation()
                if (query) setQuery('')
                else e.currentTarget.blur()
              }
            }}
            aria-label="搜索会话、分组或项目" placeholder="搜索会话或分组" title="搜索会话、分组、项目或成员"
            className="min-w-0 flex-1 text-[12px] text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]" />
          {query && (
            <button type="button" aria-label="清空搜索" className="grid size-5 place-items-center rounded hover:bg-[var(--bg-hover)]"
              onClick={() => setQuery('')}>
              <X className="size-3.5" />
            </button>
          )}
        </div>

        <button type="button" disabled={!connected} onClick={() => useAppStore.getState().openBoard('items')}
          className="mx-2 flex h-8 shrink-0 items-center gap-2 rounded-lg px-2 text-[12.5px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] disabled:opacity-50">
          <PanelsTopLeft className="size-4" /> 项目工作台
          <span className="ml-auto text-[11px] text-[var(--text-muted)]">验收与需求</span>
        </button>
        <TaskList key={client?.baseURL} rows={rows} onOpen={openTask} query={query} onClear={() => setQuery('')}
          creatingGroup={creatingGroup} onCloseCreate={() => setCreatingGroup(false)}
          onNewProjectTask={(pid) => { setNewTaskProjectId(pid); setShowNewProjectTask(true) }}
          onManageProjectTeam={(proj) => setTeamProject(proj)} />

        {binaryChanged && (
          <div
            className="mx-2 mb-1.5 flex items-center gap-1.5 rounded-lg border px-2 py-1.5 text-[11px]"
            style={{
              backgroundColor: 'rgba(245, 158, 11, 0.1)',
              borderColor: 'rgba(245, 158, 11, 0.3)',
              color: '#d97706',
            }}
            title={`当前运行版本：${daemonVersion || 'dev'} (PID ${daemonPid}) · 磁盘已有新版后端二进制，当前有 ${activeStructuredRuns} 个活跃 Agent 会话`}
          >
            <AlertTriangle className="size-3.5 shrink-0" />
            <span className="min-w-0 flex-1 truncate font-medium">
              后端新版待生效{activeStructuredRuns > 0 ? ` · ${activeStructuredRuns} 活跃` : ''}
            </span>
          </div>
        )}

        <div className="aio-sidebar-footer">
          <button type="button" title="打开独立 Shell 终端" onClick={() => {
            selectContext('standalone', 'terminal')
            void ensureTerminal('standalone')
          }}>
            <SquareTerminal className="size-[15px]" strokeWidth={1.7} />终端
          </button>
          <button type="button" title={`系统设置 · Daemon ${daemonVersion || 'dev'}`} onClick={() => setShowControlCenter(true)}>
            <Settings className="size-[15px]" strokeWidth={1.7} />设置
          </button>
        </div>

        {showNewProjectTask && (
          <CreateTaskModal
            defaultProjectId={newTaskProjectId ?? defaultNewTaskProjId ?? undefined}
            onClose={() => { setShowNewProjectTask(false); setNewTaskProjectId(undefined) }}
          />
        )}
        {showNewFreeChat && (
          <CreateFreeChatModal onClose={() => setShowNewFreeChat(false)} />
        )}
        {teamProject && (
          <ProjectTeamModal project={teamProject} onClose={() => setTeamProject(null)} />
        )}
      </aside>

      {/* Invisible drag divider + hover-revealed collapse handle right on the edge */}
      <div
        role="separator"
        aria-orientation="vertical"
        onMouseDown={startResizeSidebar}
        onDoubleClick={() => {
          setSidebarWidth(216)
          try {
            localStorage.setItem('aio_sidebar_width_v2', '216')
          } catch {
            // ignore
          }
        }}
        className="group/edge absolute -right-2 inset-y-0 z-20 flex w-4 cursor-col-resize items-center justify-center"
        title="拖拽调整宽度（双击还原）"
      >
        <div
          className="h-full w-[2px] transition-colors"
          style={{ backgroundColor: resizing ? 'var(--accent)' : 'transparent' }}
        />
        <button
          type="button"
          onMouseDown={(e) => e.stopPropagation()}
          onDoubleClick={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation()
            toggleSidebar()
          }}
          className="aio-edge-toggle absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-0 group-hover/edge:opacity-100 focus-visible:opacity-100 max-[620px]:opacity-100"
          title="收起侧栏 (Ctrl/Cmd+B)"
        >
          <ChevronLeft className="h-3 w-3" />
        </button>
      </div>
    </div>
  )
}
