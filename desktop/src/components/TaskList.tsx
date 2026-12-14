import { isWaitingForAnswer } from '../utils/format'
import { useEffect, useMemo, useRef, useState } from 'react'
import { Dialog, DialogBackdrop, DialogPanel, DialogTitle, Menu, MenuButton, MenuItem, MenuItems, MenuSeparator } from '@headlessui/react'
import {
  Check, ChevronRight, Clock3, Ellipsis, Folder, FolderGit2, FolderInput, FolderPlus, Pencil, Pin, PinOff,
  Plus, Search, Trash2, UserPlus, Users, X, type LucideIcon,
} from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import { getThemePreset } from '../theme/presets'
import type { Project, Run, Task, TaskGroup } from '../types'
import { GroupAvatar } from './AgentAvatar'
import { AddAgentToTaskModal } from './AgentModals'

const PINNED = 'pinned'
const FREE_CHAT = 'free_chat'
const UNGROUPED = 'ungrouped'

type Edit =
  | { kind: 'create'; task?: Task }
  | { kind: 'rename' | 'remove'; group: TaskGroup }
  | { kind: 'move' | 'delete' | 'title'; task: Task }

function formatShortTime(iso: string) {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return ''
  if (date.toDateString() === new Date().toDateString()) {
    return date.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
  }
  return `${date.getMonth() + 1}/${date.getDate()}`
}

function Action({ icon: Icon, label, onClick, danger }: {
  icon: LucideIcon; label: string; onClick: () => void; danger?: boolean
}) {
  return (
    <MenuItem as="button" type="button" className="aio-select-option w-full" onClick={onClick}>
      <span className={`flex items-center gap-2.5 ${danger ? 'text-rose-500' : ''}`}>
        <Icon className="size-3.5 opacity-80" />{label}
      </span>
    </MenuItem>
  )
}

function Actions({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <>
      <MenuButton type="button" className="aio-task-actions" aria-label={label} title={label}>
        <Ellipsis className="size-4" />
      </MenuButton>
      <MenuItems anchor={{ to: 'bottom start', gap: 4, padding: 8 }} modal={false}
        className="aio-menu-surface aio-select-menu !w-40" aria-label={label}>
        {children}
      </MenuItems>
    </>
  )
}

function openActions(event: React.MouseEvent<HTMLDivElement>) {
  event.preventDefault()
  event.currentTarget.querySelector<HTMLButtonElement>('.aio-task-actions')?.click()
}

export type TaskRow = {
  task: Task
  runs: Run[]
  statusText: string
  updated: string
  status: 'running' | 'waiting_input' | 'error' | 'idle'
}
type Section = { id: string; name: string; group?: TaskGroup; project?: Project; rows: TaskRow[]; pinnedCount?: number }

// Both the bell and the list summarize work per conversation, even in a team.
export function getTaskRows(tasks: Task[], runs: Run[]): TaskRow[] {
  const members = new Map<string, Run[]>()
  for (const run of runs) {
    const list = members.get(run.task_id)
    if (list) list.push(run)
    else members.set(run.task_id, [run])
  }
  return tasks.map((task) => {
    const agents = members.get(task.id) ?? []
    const updated = agents.reduce((last, r) => Date.parse(r.updated_at) > Date.parse(last) ? r.updated_at : last, task.created_at)
    const status = agents.some((r) => r.status === 'waiting_input') ? 'waiting_input'
      : agents.some((r) => r.status === 'error') ? 'error'
      : agents.some((r) => r.status === 'running' || r.status === 'starting') ? 'running' : 'idle'
    const statusText = agents.some(isWaitingForAnswer) ? '待回答' : statusLabel[status]
    return { task, runs: agents, updated, status, statusText }
  })
}

const statusLabel = { running: '回复中', waiting_input: '待确认', error: '异常', idle: '' }

export function TaskStatus({ status, statusText }: Pick<TaskRow, 'status' | 'statusText'>) {
  if (status === 'idle') return null
  return (
    <span className="aio-task-status" data-status={status} aria-label={statusText}>
      {status === 'running' ? (
        <span className="aio-task-wave" aria-hidden="true"><i /><i /><i /></span>
      ) : status === 'error' ? <span className="size-1.5 rounded-full bg-current" /> : <Clock3 className="size-3" />}
      <span>{statusText}</span>
    </span>
  )
}

export function TaskList({ rows, onOpen, query, onClear, creatingGroup, onCloseCreate, onNewProjectTask, onManageProjectTeam }: {
  rows: TaskRow[]
  onOpen: (id: string) => void
  query: string
  onClear: () => void
  creatingGroup: boolean
  onCloseCreate: () => void
  onNewProjectTask?: (projectId: string) => void
  onManageProjectTeam?: (project: Project) => void
}) {
  const client = useAppStore((s) => s.client)
  const groups = useAppStore((s) => s.taskGroups)
  const projects = useAppStore((s) => s.projects)
  const isDark = useAppStore((s) => getThemePreset(s.theme).isDark)
  const activeId = useAppStore((s) => s.activeContextId)
  const refreshAll = useAppStore((s) => s.refreshAll)
  const [edit, setEdit] = useState<Edit | null>(null)
  const [addAgent, setAddAgent] = useState<Task | null>(null)
  const [error, setError] = useState('')
  const [dragOver, setDragOver] = useState('')
  const dragging = useRef<Task | null>(null)
  const foldKey = 'aio_folders_v1:' + client?.baseURL
  const [folded, setFolded] = useState<Set<string>>(() => {
    try { return new Set(JSON.parse(localStorage.getItem(foldKey) || '[]')) } catch { return new Set() }
  })
  const filter = query.trim().toLowerCase()

  const sections = useMemo(() => {
    const pinned: Section = { id: PINNED, name: '已置顶', rows: [] }
    const freeChat: Section = { id: FREE_CHAT, name: '自由对话', rows: [] }
    const ungrouped: Section = { id: UNGROUPED, name: '其他会话', rows: [] }
    const folders = new Map<string, Section>(groups.map((group) => [group.id, { ...group, group, rows: [] }]))
    const projSections = new Map<string, Section>(
      projects.map((project) => ['proj:' + project.id, { id: 'proj:' + project.id, name: project.name, project, rows: [] }]),
    )
    const names = new Map(projects.map((p) => [p.id, p.name]))
    for (const row of rows) {
      const { task, runs: agents } = row
      const folder = folders.get(task.group_id || '')
      const projSec = !task.free_chat && task.project_id ? projSections.get('proj:' + task.project_id) : undefined
      if (filter && ![task.title, names.get(task.project_id), folder?.name,
        ...agents.map((r) => r.agent + ' ' + (r.role || ''))].some((v) => v?.toLowerCase().includes(filter))) continue
      if (task.pinned_at) {
        if (folder) folder.pinnedCount = (folder.pinnedCount || 0) + 1
        else if (projSec) projSec.pinnedCount = (projSec.pinnedCount || 0) + 1
        pinned.rows.push(row)
        continue
      }
      if (folder) {
        folder.rows.push(row)
      } else if (task.free_chat || !task.project_id) {
        freeChat.rows.push(row)
      } else if (projSec) {
        projSec.rows.push(row)
      } else {
        ungrouped.rows.push(row)
      }
    }
    pinned.rows.sort((a, b) => b.task.pinned_at! - a.task.pinned_at!)
    const all = [pinned, freeChat, ...projSections.values(), ...folders.values(), ungrouped]
    return all.filter((s) => s.rows.length || (!filter && (s.group || s.project)))
  }, [rows, groups, projects, filter])

  const fold = (id: string, hide: boolean) => {
    setFolded((prev) => {
      if (prev.has(id) === hide) return prev
      const next = new Set(prev)
      if (hide) next.add(id)
      else next.delete(id)
      return next
    })
  }
  useEffect(() => {
    try { localStorage.setItem(foldKey, JSON.stringify([...folded])) } catch { /* storage disabled */ }
  }, [folded, foldKey])

  const selected = rows.find(({ task }) => activeId === 'task:' + task.id)?.task
  const selectedSection = selected && (selected.pinned_at ? PINNED : selected.group_id || UNGROUPED)
  const previousSelection = useRef(activeId)
  useEffect(() => {
    if (activeId !== previousSelection.current && selectedSection) fold(selectedSection, false)
    previousSelection.current = activeId
  }, [activeId, selectedSection])

  const update = async (task: Task, patch: { pinned?: boolean; group_id?: string }) => {
    if (!client) return
    setError('')
    try {
      const saved = await client.updateTask(task.id, patch)
      fold(saved.pinned_at ? PINNED : saved.group_id || UNGROUPED, false)
      await refreshAll()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  const close = () => {
    setEdit(null)
    onCloseCreate()
  }
  const dialog = creatingGroup ? { kind: 'create' as const } : edit

  return (
    <div className="aio-task-list min-h-0 flex-1 overflow-y-auto">
      {error && (
        <div role="alert" className="flex items-center justify-between gap-1 px-2 py-1 text-rose-500">
          {error}
          <button type="button" aria-label="关闭提示" onClick={() => setError('')}><X className="size-3.5" /></button>
        </div>
      )}
      {sections.length === 0 && (
        <div className="px-3 py-10 text-center text-xs text-[var(--text-muted)]">
          {filter ? '没有匹配的会话' : '点击右上角 + 新建会话'}
        </div>
      )}
      {sections.map(({ id, name, group, project, rows, pinnedCount = 0 }) => {
        const hasHeading = Boolean(groups.length || projects.length || sections.length > 1 || id === PINNED)
        const collapsed = hasHeading && !filter && folded.has(id)
        const activeWorking = rows.some((r) => r.status === 'running')
        return (
          <section key={id} className="aio-task-section" aria-label={name}
            data-drop={dragOver === id || undefined}
            onDragOver={(e) => {
              if (!dragging.current || project || id === FREE_CHAT) return
              e.preventDefault()
              e.dataTransfer.dropEffect = 'move'
              setDragOver(id)
            }}
            onDragLeave={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragOver('')
            }}
            onDrop={(e) => {
              const task = dragging.current
              if (!task || project || id === FREE_CHAT) return
              e.preventDefault()
              setDragOver('')
              dragging.current = null
              void update(task, id === PINNED ? { pinned: true } : { group_id: group?.id || '' })
            }}>
            {hasHeading && (
              <Menu as="div" className="aio-task-heading" onContextMenu={group ? openActions : undefined}>
                <button type="button" className="aio-task-toggle"
                  aria-expanded={!collapsed} disabled={!!filter} title={project ? `${name} · ${project.repo_path}` : name} onClick={() => fold(id, !collapsed)}>
                  {!filter && <ChevronRight className={`size-3 shrink-0 transition-transform ${collapsed ? '' : 'rotate-90'}`} />}
                  {project && <FolderGit2 className="size-3 shrink-0 opacity-70" />}
                  <span className="truncate">{name}</span>
                  {activeWorking && <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" title="有成员正在工作" />}
                  <span className="aio-task-count">{rows.length + pinnedCount}</span>
                </button>
                {project && (
                  <div className="flex shrink-0 items-center gap-0.5 pr-1">
                    {onManageProjectTeam && (
                      <button
                        type="button"
                        onClick={() => onManageProjectTeam(project)}
                        className="rounded p-0.5 text-[var(--text-muted)] opacity-70 hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] hover:opacity-100"
                        title={`管理项目固定团队（当前 ${project.team?.length ?? 0} 人）`}
                      >
                        <Users className="size-3" />
                      </button>
                    )}
                    {onNewProjectTask && (
                      <button
                        type="button"
                        onClick={() => onNewProjectTask(project.id)}
                        className="rounded p-0.5 text-[var(--text-muted)] opacity-70 hover:bg-[var(--bg-hover)] hover:text-[var(--accent)] hover:opacity-100"
                        title={`在 ${project.name} 下新建话题`}
                      >
                        <Plus className="size-3" />
                      </button>
                    )}
                  </div>
                )}
                {group && (
                  <Actions label={`管理分组 ${name}`}>
                    <Action icon={Pencil} label="重命名分组" onClick={() => setEdit({ kind: 'rename', group })} />
                    <Action icon={Trash2} label="删除分组" danger onClick={() => setEdit({ kind: 'remove', group })} />
                  </Actions>
                )}
              </Menu>
            )}
            {!collapsed && rows.length === 0 && (
              <div className="px-2 pb-2 pl-7 text-[11px] text-[var(--text-muted)]">
                {pinnedCount ? '已全部置顶' : project ? '点击右上角 + 新建项目话题' : '拖动会话到这里'}
              </div>
            )}
            {!collapsed && rows.map(({ task, runs: agents, updated, status, statusText }) => {
              const current = activeId === 'task:' + task.id
              const owner = task.pinned_at && task.group_id ? groups.find((g) => g.id === task.group_id) : undefined
              const time = formatShortTime(updated)
              return (
                <Menu as="div" key={task.id} className="aio-task-row" data-active={current || undefined}
                  onContextMenu={openActions} draggable
                  onDragStart={(e) => {
                    dragging.current = task
                    e.dataTransfer.effectAllowed = 'move'
                    e.dataTransfer.setData('application/x-aio-task', task.id)
                  }}
                  onDragEnd={() => { dragging.current = null; setDragOver('') }}>
                  <button type="button" className="aio-task-open" aria-current={current ? 'page' : undefined}
                    aria-label={[task.title, statusText].filter(Boolean).join('，')}
                    title={[task.title, owner?.name, statusText, time].filter(Boolean).join(' · ')}
                    onClick={() => onOpen(task.id)}>
                    <GroupAvatar runs={agents} title={task.title} isDark={isDark} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate">{task.title}</span>
                      {owner && <span className="block truncate text-[11px] font-normal text-[var(--text-secondary)]">{owner.name}</span>}
                    </span>
                    {status === 'idle'
                      ? <time className="aio-task-time" dateTime={updated}>{time}</time>
                      : <TaskStatus status={status} statusText={statusText} />}
                  </button>
                  <Actions label={`会话操作 ${task.title}`}>
                    <Action icon={task.pinned_at ? PinOff : Pin} label={task.pinned_at ? '取消置顶' : '置顶'}
                      onClick={() => void update(task, { pinned: !task.pinned_at })} />
                    <Action icon={FolderInput} label="移至分组" onClick={() => setEdit({ kind: 'move', task })} />
                    <Action icon={Pencil} label="重命名" onClick={() => setEdit({ kind: 'title', task })} />
                    <Action icon={UserPlus} label="拉入新角色" onClick={() => setAddAgent(task)} />
                    <MenuSeparator className="my-1 border-t border-[var(--border-subtle)]" />
                    <Action icon={Trash2} label="删除会话" danger onClick={() => setEdit({ kind: 'delete', task })} />
                  </Actions>
                </Menu>
              )
            })}
          </section>
        )
      })}
      {addAgent && <AddAgentToTaskModal taskId={addAgent.id} taskTitle={addAgent.title} onClose={() => setAddAgent(null)} />}
      {dialog && <TaskDialog key={dialog.kind} edit={dialog} onClose={close}
        onCreate={(task) => setEdit({ kind: 'create', task })}
        onSaved={(id) => { if (id) fold(id, false); onClear(); close() }} />}
    </div>
  )
}

function TaskDialog({ edit, onClose, onSaved, onCreate }: {
  edit: Edit; onClose: () => void; onSaved: (section?: string) => void; onCreate: (task: Task) => void
}) {
  const client = useAppStore((s) => s.client)
  const groups = useAppStore((s) => s.taskGroups)
  const [value, setValue] = useState(edit.kind === 'rename' ? edit.group.name : edit.kind === 'title' ? edit.task.title : '')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const deleting = edit.kind === 'remove' || edit.kind === 'delete'
  const titles = { create: '新建分组', rename: '重命名分组', remove: '删除分组', move: '移至分组', title: '重命名会话', delete: '删除会话' }

  const submit = async (groupId?: string) => {
    if (!client || busy) return
    setBusy(true)
    setError('')
    let section: string | undefined
    try {
      const name = value.trim()
      switch (edit.kind) {
        case 'create': {
          const created = await client.createTaskGroup(name, edit.task?.id)
          section = edit.task?.pinned_at ? PINNED : created.id
          break
        }
        case 'rename':
          await client.renameTaskGroup(edit.group.id, name)
          break
        case 'remove':
          await client.deleteTaskGroup(edit.group.id)
          section = UNGROUPED
          break
        case 'move': {
          const next = await client.updateTask(edit.task.id, { group_id: groupId || '' })
          section = next.pinned_at ? PINNED : next.group_id || UNGROUPED
          break
        }
        case 'title':
          await client.renameTask(edit.task.id, name)
          break
        case 'delete': {
          await client.deleteTask(edit.task.id)
          const state = useAppStore.getState()
          if (state.activeContextId === 'task:' + edit.task.id) {
            const other = state.tasks.find((t) => t.id !== edit.task.id)
            if (other) state.selectContext('task:' + other.id)
            else if (edit.task.project_id) state.selectContext('project:' + edit.task.project_id, 'editor')
            else state.selectContext('standalone', 'terminal')
          }
        }
      }
      await useAppStore.getState().refreshAll()
      onSaved(section)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
      setBusy(false)
    }
  }
  return (
    <Dialog open onClose={() => { if (!busy) onClose() }} className="relative z-[110]">
      <DialogBackdrop className="fixed inset-0 bg-black/25 backdrop-blur-[2px]" />
      <div className="fixed inset-0 flex items-center justify-center p-4">
        <DialogPanel className="aio-modal w-full max-w-[340px] rounded-2xl p-4 text-[13px] text-[var(--text-primary)]">
          <div className="mb-3 flex items-center justify-between">
            <DialogTitle className="text-sm font-semibold">{titles[edit.kind]}</DialogTitle>
            <button type="button" onClick={onClose} disabled={busy} aria-label="关闭"
              className="grid size-6 place-items-center rounded-md text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]"><X className="size-4" /></button>
          </div>
          {edit.kind === 'move' ? (
            <>
              {groups.length > 6 && (
                <label className="mb-2 flex items-center gap-2 rounded-lg bg-[var(--bg-surface)] px-2.5">
                  <Search className="size-3.5 text-[var(--text-secondary)]" />
                  <input data-autofocus className="h-9 min-w-0 flex-1 outline-none" value={value}
                    placeholder="搜索分组" onChange={(e) => setValue(e.target.value)} />
                </label>
              )}
              <div className="max-h-[45dvh] overflow-y-auto">
                {[{ id: '', name: '未分组' }, ...groups].filter((g) => g.name.toLowerCase().includes(value.trim().toLowerCase())).map((group) => (
                  <button key={group.id} type="button" disabled={busy}
                    className="flex min-h-9 w-full items-center gap-2 rounded-lg px-2.5 text-left hover:bg-[var(--bg-hover)]"
                    onClick={() => void submit(group.id)}>
                    <Folder className="size-4 shrink-0 text-[var(--text-secondary)]" />
                    <span className="min-w-0 flex-1 break-words">{group.name}</span>
                    {(edit.task.group_id || '') === group.id && <Check className="size-4 shrink-0 text-[var(--accent)]" />}
                  </button>
                ))}
              </div>
              <button type="button" disabled={busy} onClick={() => onCreate(edit.task)}
                className="mt-2 flex w-full items-center gap-2 border-t border-[var(--border-subtle)] px-2.5 pt-3 text-[var(--accent)]">
                <FolderPlus className="size-4" />新建分组并移入
              </button>
            </>
          ) : (
            <form onSubmit={(e) => { e.preventDefault(); void submit() }}>
              {edit.kind === 'remove' ? (
                <p className="break-words leading-relaxed">删除「{edit.group.name}」后，组内会话将移至未分组，置顶状态保留。</p>
              ) : edit.kind === 'delete' ? (
                <p className="break-words leading-relaxed">确定删除会话「{edit.task.title}」及其关联 Agent 吗？工作目录、分支与需求记录会保留。</p>
              ) : (
                <input data-autofocus placeholder={edit.kind === 'title' ? '会话名称' : '分组名称'} value={value}
                  onFocus={(e) => e.currentTarget.select()} onChange={(e) => setValue(e.target.value)}
                  className="h-9 w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-3 outline-none focus:border-[var(--accent)]" />
              )}
              <div className="mt-4 flex justify-end gap-1.5">
                <button type="button" className="rounded-lg px-3 py-1.5 hover:bg-[var(--bg-hover)]" disabled={busy} onClick={onClose}>取消</button>
                <button type="submit" disabled={busy || (!deleting && !value.trim())}
                  className={`rounded-lg px-3 py-1.5 ${deleting ? 'bg-rose-600 text-white' : 'aio-btn-primary'}`}>
                  {deleting ? '确认删除' : edit.kind === 'create' ? '创建' : '保存'}
                </button>
              </div>
            </form>
          )}
          {error && <p role="alert" className="mt-2 text-xs text-rose-500">{error}</p>}
        </DialogPanel>
      </div>
    </Dialog>
  )
}
