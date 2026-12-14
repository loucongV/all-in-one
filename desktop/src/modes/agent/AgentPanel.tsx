import { AgentModelPicker } from '../../components/AgentModelPicker'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowRightLeft,
  BookMarked,
  Bot,
  Check,
  GitMerge,
  Kanban,
  MessageSquare,
  Minimize2,
  Pencil,
  Plus,
  ShieldCheck,
  Square,
  Star,
  Trash2,
  Users,
  X,
} from 'lucide-react'
import { AdoptModal } from '../../components/AdoptModal'
import { AgentAvatar } from '../../components/AgentAvatar'
import { AddAgentToTaskModal, CreateTaskModal } from '../../components/AgentModals'
import { HandoffModal } from '../../components/HandoffModal'
import { ProjectBoardView } from '../../components/ProjectBoardView'
import { ProjectTeamModal } from '../../components/ProjectTeamModal'
import type { DaemonClient } from '../../services/daemon'
import { modelCatalogEntry } from '../../services/modelCatalog'
import { useAppStore } from '../../stores/appStore'
import { getThemePreset } from '../../theme/presets'
import type { Run, RunStatus, WorkspaceContext } from '../../types'
import { formatRole, isWaitingForAnswer, ROLE_PRESETS } from '../../utils/format'
import { TaskRoomView } from './TaskRoomView'

const STATUS_META: Record<RunStatus, { label: string; dot: string }> = {
  starting: { label: '启动中', dot: 'bg-sky-400 animate-pulse' },
  running: { label: '干活中', dot: 'bg-emerald-500 animate-pulse' },
  waiting_input: { label: '待确认', dot: 'bg-amber-400 animate-pulse' },
  done: { label: '空闲', dot: 'bg-emerald-500/70' },
  error: { label: '异常', dot: 'bg-rose-500' },
  stopped: { label: '空闲', dot: 'bg-zinc-400/70' },
}

interface AgentPanelProps {
  context: WorkspaceContext
  isSolo: boolean
  onToggleSolo: () => void
  onClosePanel: () => void
}

type ModelSettings = { model: string; effort: string }
type ModelSave = { client: DaemonClient; next: ModelSettings }

export function AgentPanel({ context }: AgentPanelProps) {
  const client = useAppStore((s) => s.client)
  const theme = useAppStore((s) => s.theme)
  const projects = useAppStore((s) => s.projects)
  const tasks = useAppStore((s) => s.tasks)
  const runs = useAppStore((s) => s.runs)
  const selectContext = useAppStore((s) => s.selectContext)
  const refreshAll = useAppStore((s) => s.refreshAll)
  const isDark = getThemePreset(theme).isDark

  const [workspaceTab, setWorkspaceTab] = useState<'chat' | 'kanban' | 'memory' | 'collab'>('chat')
  const [showProjectTeam, setShowProjectTeam] = useState(false)
  const [showNewProjTask, setShowNewProjTask] = useState(false)
  const [busyAction, setBusyAction] = useState(false)
  const [actionErr, setActionErr] = useState<string | null>(null)
  const [showAddAgent, setShowAddAgent] = useState(false)
  const [showMembersMenu, setShowMembersMenu] = useState(false)
  const [editingRun, setEditingRun] = useState<Run | null>(null)
  const modelSaves = useRef(new Map<string, ModelSave>())
  const [pendingModels, setPendingModels] = useState<Record<string, ModelSave>>({})
  const [modelError, setModelError] = useState<{ id: string; message: string } | null>(null)
  const [draftRole, setDraftRole] = useState('')
  const [draftRoleDesc, setDraftRoleDesc] = useState('')
  const [draftIsLead, setDraftIsLead] = useState(false)
  const [handoffRun, setHandoffRun] = useState<Run | null>(null)
  const [adoptRun, setAdoptRun] = useState<Run | null>(null)
  const [confirmRemoveRun, setConfirmRemoveRun] = useState<Run | null>(null)

  const taskId = context.taskId ?? ''
  const task = useMemo(() => tasks.find((t) => t.id === taskId), [tasks, taskId])
  const project = useMemo(
    () => (task?.project_id ? projects.find((p) => p.id === task.project_id) : undefined),
    [projects, task?.project_id],
  )
  const leadRunId = task?.lead_run_id ?? ''
  const taskRuns = useMemo(() => runs.filter((r) => r.task_id === taskId), [runs, taskId])
  const workingCount = useMemo(
    () => taskRuns.filter((r) => r.status === 'running' || r.status === 'starting').length,
    [taskRuns],
  )
  const handleOpenAddAgent = useCallback(() => setShowAddAgent(true), [])
  useEffect(() => {
    setWorkspaceTab('chat')
  }, [taskId])

  useEffect(() => {
    if (!client) return
    for (const agent of new Set(taskRuns.map((run) => run.agent))) {
      void modelCatalogEntry(client, agent).load()
    }
  }, [client, taskRuns, showMembersMenu])

  useEffect(() => {
    if (!editingRun) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setEditingRun(null)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [editingRun])

  const openRoleModal = (r: Run) => {
    setShowMembersMenu(false)
    setEditingRun(r)
    setDraftRole(formatRole(r.role))
    setDraftRoleDesc(r.role_desc || '')
    setDraftIsLead(leadRunId === r.id)
  }

  const handleSaveRole = async () => {
    if (!client || !editingRun || busyAction) return
    setBusyAction(true)
    setActionErr(null)
    try {
      await client.updateRun(editingRun.id, {
        role: draftRole.trim(),
        role_desc: draftRoleDesc.trim(),
      })
      const wasLead = leadRunId === editingRun.id
      if (taskId && taskRuns.length > 1 && draftIsLead !== wasLead) {
        await client.updateTask(taskId, {
          lead_run_id: draftIsLead ? editingRun.id : '',
        })
      }
      setEditingRun(null)
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const handleToggleLead = async (runId: string) => {
    if (!client || !taskId || busyAction) return
    setBusyAction(true)
    setActionErr(null)
    try {
      const nextLead = leadRunId === runId ? '' : runId
      await client.updateTask(taskId, { lead_run_id: nextLead })
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const handleChangeModel = async (run: Run, model: string, effort: string) => {
    if (!client) return
    const existing = modelSaves.current.get(run.id)
    const pending = existing?.client === client ? existing : undefined
    const current = pending?.next ?? run
    if (model === (current.model ?? '') && effort === (current.effort ?? '')) return
    const next = { model, effort }
    const save = pending ?? { client, next }
    save.next = next
    setPendingModels((previous) => ({ ...previous, [run.id]: { client, next } }))
    setModelError((previous) => previous?.id === run.id ? null : previous)
    if (pending) return

    modelSaves.current.set(run.id, save)
    while (modelSaves.current.get(run.id) === save && useAppStore.getState().client === client) {
      const requested = save.next
      try {
        const updated = await client.updateRun(run.id, requested)
        if ((updated.model ?? '') !== requested.model || (updated.effort ?? '') !== requested.effort) {
          throw new Error('模型或推理强度未保存，请重试')
        }
        useAppStore.setState((state) => state.client === client
          ? { runs: state.runs.map((member) => member.id === run.id ? { ...member, model: updated.model, effort: updated.effort } : member) }
          : {})
      } catch (err) {
        if (save.next === requested && useAppStore.getState().client === client) {
          setModelError({ id: run.id, message: err instanceof Error ? err.message : '模型保存失败' })
        }
      }
      if (save.next === requested) break
    }
    if (modelSaves.current.get(run.id) === save) {
      modelSaves.current.delete(run.id)
      setPendingModels((previous) => {
        const remaining = { ...previous }
        delete remaining[run.id]
        return remaining
      })
    }
  }

  const handleChangePerm = async (
    run: Run,
    permMode: 'default' | 'auto' | 'plan' | 'yolo',
  ) => {
    if (!client || busyAction || (run.perm_mode || 'default') === permMode) return
    setBusyAction(true)
    setActionErr(null)
    try {
      await client.restartRun(run.id, 'auto', permMode)
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const handleCompactRun = async (runId: string) => {
    if (!client || busyAction) return
    setBusyAction(true)
    setActionErr(null)
    try {
      await client.compactRun(runId)
      setShowMembersMenu(false)
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const handleStopRun = async (runId: string) => {
    if (!client || busyAction) return
    setBusyAction(true)
    setActionErr(null)
    try {
      await client.interruptRun(runId)
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const handleDeleteRun = async (runId: string) => {
    if (!client || busyAction) return
    const remaining = taskRuns.filter((r) => r.id !== runId)
    setBusyAction(true)
    setActionErr(null)
    try {
      await client.deleteRun(runId)
      setConfirmRemoveRun(null)
      if (remaining.length === 0 && context.projectId) {
        selectContext(`project:${context.projectId}`, 'editor')
      }
      await refreshAll()
    } catch (err) {
      setActionErr(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyAction(false)
    }
  }

  const membersMenuContent = taskId ? (
    <div className="relative">
      <button
        type="button"
        onClick={() => setShowMembersMenu((v) => !v)}
        className="flex h-7 w-7 items-center justify-center rounded-full transition-colors hover:bg-[var(--bg-hover)]"
        style={{
          backgroundColor: showMembersMenu ? 'var(--bg-surface, var(--bg-hover))' : 'transparent',
          color: showMembersMenu ? 'var(--text-primary)' : 'var(--text-secondary)',
        }}
        title={`成员与权限管理 (${taskRuns.length})`}
      >
        <Users className="h-3.5 w-3.5" />
      </button>

      {showMembersMenu && (
        <>
          <div className="fixed inset-0 z-30" onClick={() => setShowMembersMenu(false)} />
          <div
            className="aio-menu-surface absolute bottom-8 right-0 z-40 w-76 overflow-hidden p-2 text-xs"
          >
            <div className="mb-1.5 flex items-center justify-between px-1.5">
              <span className="text-[11px] font-medium" style={{ color: 'var(--text-muted)' }}>
                会话成员 ({taskRuns.length})
              </span>
              <button
                type="button"
                onClick={() => {
                  setShowMembersMenu(false)
                  setShowAddAgent(true)
                }}
                className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--accent)' }}
              >
                <Plus className="h-3 w-3" />
                <span>拉入角色</span>
              </button>
            </div>

            {taskRuns.length === 0 ? (
              <div className="px-2 py-4 text-center text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                当前暂无 Agent 成员
              </div>
            ) : (
              <div className="max-h-[min(20rem,55dvh)] space-y-2 overflow-y-auto [scrollbar-gutter:stable]">
                {taskRuns.map((r) => {
                  const st = STATUS_META[r.status] ?? STATUS_META.stopped
                  const isWorking = r.status === 'running' || r.status === 'starting'
                  const curPerm = r.perm_mode || 'default'
                  const isLead = leadRunId === r.id
                  const roleLabel = formatRole(r.role)
                  const pending = pendingModels[r.id]
                  const selection = pending && pending.client === client ? pending.next : r
                  return (
                    <div
                      key={r.id}
                      className="rounded-lg border p-2"
                      style={{
                        backgroundColor: 'var(--bg-canvas)',
                        borderColor: isLead ? 'var(--accent)' : 'var(--border-subtle)',
                      }}
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          <AgentAvatar agent={r.agent} isDark={isDark} size="sm" />
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate text-[12.5px] font-medium" style={{ color: 'var(--text-primary)' }}>
                                {roleLabel ? `${roleLabel} · ${r.agent}` : r.agent}
                              </span>
                              {isLead && (
                                <span
                                  className="inline-flex items-center rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none"
                                  style={{
                                    backgroundColor: 'var(--accent-soft)',
                                    color: 'var(--accent)',
                                  }}
                                >
                                  主责
                                </span>
                              )}
                            </div>
                            <div className="mt-0.5 flex items-center gap-1.5 text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${st.dot}`} />
                              <span>{isWaitingForAnswer(r) ? '待回答' : st.label}</span>
                            </div>
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-0.5">
                          {taskRuns.length > 1 && (
                            <button
                              type="button"
                              disabled={busyAction}
                              onClick={() => void handleToggleLead(r.id)}
                              className="rounded p-1 transition-colors hover:bg-[var(--bg-hover)]"
                              style={{ color: isLead ? '#f59e0b' : 'var(--text-muted)' }}
                              title={isLead ? '取消主责' : '设为本群主责（不 @ 时默认回复并统筹分工）'}
                            >
                              <Star className={`h-3.5 w-3.5 ${isLead ? 'fill-current' : ''}`} />
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => openRoleModal(r)}
                            className="rounded p-1 transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ color: 'var(--text-muted)' }}
                            title="配置角色与职责"
                          >
                            <Pencil className="h-3.5 w-3.5" />
                          </button>
                          {isWorking && (
                            <button
                              type="button"
                              disabled={busyAction}
                              onClick={() => void handleStopRun(r.id)}
                              className="rounded p-1 text-rose-500 transition-colors hover:bg-rose-500/10"
                              title="中断当前执行"
                            >
                              <Square className="h-3 w-3 fill-current" />
                            </button>
                          )}
                          {!isWorking && (r.agent === 'codex' || r.agent === 'agy') && (
                            <button
                              type="button"
                              disabled={busyAction}
                              onClick={() => void handleCompactRun(r.id)}
                              className="rounded p-1 transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-40"
                              style={{ color: 'var(--text-muted)' }}
                              title="压缩此成员上下文（节约 Token，聊天记录完整保留）"
                            >
                              <Minimize2 className="h-3.5 w-3.5" />
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => {
                              setShowMembersMenu(false)
                              setHandoffRun(r)
                            }}
                            className="rounded p-1 transition-colors hover:bg-[var(--bg-hover)]"
                            style={{ color: 'var(--text-muted)' }}
                            title="上下文交接 (Handoff)"
                          >
                            <ArrowRightLeft className="h-3.5 w-3.5" />
                          </button>
                          {r.branch && (
                            <button
                              type="button"
                              onClick={() => {
                                setShowMembersMenu(false)
                                setAdoptRun(r)
                              }}
                              className="rounded p-1 text-emerald-600 transition-colors hover:bg-emerald-500/10 dark:text-emerald-400"
                              title="合并工作树分支 (Adopt)"
                            >
                              <GitMerge className="h-3.5 w-3.5" />
                            </button>
                          )}
                          <button
                            type="button"
                            disabled={busyAction}
                            onClick={() => {
                              setShowMembersMenu(false)
                              if (isWorking) {
                                setConfirmRemoveRun(r)
                              } else {
                                void handleDeleteRun(r.id)
                              }
                            }}
                            className="rounded p-1 transition-colors hover:bg-rose-500/10 hover:text-rose-500"
                            style={{ color: 'var(--text-muted)' }}
                            title="移除此角色"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </div>

                      {r.role_desc && (
                        <button
                          type="button"
                          onClick={() => openRoleModal(r)}
                          className="mt-1.5 block w-full truncate text-left text-[11px] hover:underline"
                          style={{ color: 'var(--text-muted)' }}
                          title={`职责：${r.role_desc}\n点击编辑`}
                        >
                          {r.role_desc}
                        </button>
                      )}

                      <AgentModelPicker
                        inline
                        agent={r.agent}
                        value={selection.model ?? ''}
                        effort={selection.effort}
                        accessibleLabel={`${roleLabel || r.agent} 的模型`}
                        title={r.exec_mode === 'structured' ? '选择后将用于该成员的下一轮对话' : '选择后将在该成员下次启动终端会话时使用'}
                        onChange={(model, effort) => void handleChangeModel(r, model, effort)}
                      />
                      {modelError?.id === r.id && <p role="alert" className="mt-1 text-right text-[11px] text-rose-500">{modelError.message}</p>}

                      {/* Inline Permission Switcher */}
                      <div className="mt-2 flex items-center justify-between gap-1.5">
                        <span className="text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                          权限
                        </span>
                        <div className="grid grid-cols-4 gap-1">
                          {(['default', 'auto', 'plan', 'yolo'] as const).map((m) => {
                            const active = curPerm === m
                            return (
                              <button
                                key={m}
                                type="button"
                                disabled={busyAction}
                                onClick={() => void handleChangePerm(r, m)}
                                className="rounded px-1.5 py-0.5 font-mono text-[10px] font-medium uppercase transition-colors"
                                style={{
                                  backgroundColor: active
                                    ? 'var(--bg-active)'
                                    : 'var(--bg-surface, var(--bg-panel))',
                                  color: active ? 'var(--accent)' : 'var(--text-muted)',
                                }}
                              >
                                {m === 'default' ? 'Def' : m}
                              </button>
                            )
                          })}
                        </div>
                      </div>
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        </>
      )}
    </div>
  ) : null

  return (
    <div className="relative flex h-full flex-col overflow-hidden">
      {actionErr && (
        <div className="flex shrink-0 items-center justify-between border-b border-rose-500/30 bg-rose-500/10 px-4 py-1.5 text-xs text-rose-500">
          <span className="truncate">{actionErr}</span>
          <button type="button" onClick={() => setActionErr(null)} className="opacity-70 hover:opacity-100">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {confirmRemoveRun && (
        <div
          className="flex shrink-0 items-center justify-between gap-2 border-b px-4 py-2 text-xs"
          style={{
            backgroundColor: 'var(--bg-chrome)',
            borderColor: 'rgba(244,63,94,0.3)',
          }}
        >
          <span className="truncate" style={{ color: 'var(--text-primary)' }}>
            「{confirmRemoveRun.agent}」正在执行中，确认移除？
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={busyAction}
              onClick={() => void handleDeleteRun(confirmRemoveRun.id)}
              className="rounded-md bg-rose-500/15 px-2.5 py-1 text-[11px] font-medium text-rose-500 transition hover:bg-rose-500/25"
            >
              确认移除
            </button>
            <button
              type="button"
              onClick={() => setConfirmRemoveRun(null)}
              className="rounded-md px-2 py-1 text-[11px] transition hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-muted)' }}
            >
              取消
            </button>
          </div>
        </div>
      )}

      {/* Slim AIO 2.0 Workspace Header: Breadcrumb + Chat / Kanban / Memory / Collab Tabs */}
      {taskId && (
        <div
          className="flex h-[var(--panel-header-height)] shrink-0 items-center justify-between gap-2 border-b px-3 text-xs"
          style={{ backgroundColor: 'var(--bg-chrome)', borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex min-w-0 items-center gap-1.5">
            {project && (
              <>
                <span className="max-w-[130px] truncate font-medium" style={{ color: 'var(--text-secondary)' }}>
                  {project.name}
                </span>
                <span style={{ color: 'var(--text-muted)' }}>/</span>
              </>
            )}
            <span className="truncate font-semibold" style={{ color: 'var(--text-primary)' }} title={context.title}>
              {context.title}
            </span>
            {workingCount > 0 && (
              <span className="ml-1 inline-flex shrink-0 items-center gap-1 rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10.5px] font-medium text-emerald-600 dark:text-emerald-400">
                <span className="h-1.5 w-1.5 rounded-full bg-emerald-500 animate-pulse" />
                {workingCount} 工作中
              </span>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-1">
            <div
              role="tablist"
              aria-label="项目工作区视图"
              className="flex h-7 items-center rounded-lg p-0.5 text-[11.5px]"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
            >
              {[
                { id: 'chat' as const, label: '对话', icon: MessageSquare },
                { id: 'kanban' as const, label: '看板', icon: Kanban },
                { id: 'memory' as const, label: '记忆', icon: BookMarked },
                { id: 'collab' as const, label: '分工', icon: ShieldCheck },
              ].map((t) => {
                const Icon = t.icon
                const active = workspaceTab === t.id
                return (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => setWorkspaceTab(t.id)}
                    className="inline-flex h-full items-center gap-1 rounded-md px-2 font-medium transition-colors"
                    style={{
                      backgroundColor: active ? 'var(--bg-elevated)' : 'transparent',
                      color: active ? 'var(--text-primary)' : 'var(--text-muted)',
                    }}
                  >
                    <Icon className="h-3 w-3" />
                    <span className="hidden sm:inline">{t.label}</span>
                  </button>
                )
              })}
            </div>
            {project && (
              <button
                type="button"
                onClick={() => setShowProjectTeam(true)}
                title={`配置「${project.name}」固定团队`}
                className="flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-secondary)' }}
              >
                <Users className="h-3.5 w-3.5" />
                <span className="hidden md:inline">团队</span>
              </button>
            )}
          </div>
        </div>
      )}

      {/* Single Unified Structured IM Conversation View + Non-Blocking Project Views */}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {taskId && client ? (
          <>
            <div className={workspaceTab === 'chat' ? 'h-full w-full' : 'hidden'}>
              <TaskRoomView
                key={taskId}
                client={client}
                taskId={taskId}
                runs={taskRuns}
                leadRunId={leadRunId}
                worktreePath={context.rootDir}
                workspaceName={context.subtitle}
                branch={context.branch}
                membersControl={membersMenuContent}
                onOpenAddAgent={handleOpenAddAgent}
              />
            </div>
            {workspaceTab !== 'chat' && (
              <ProjectBoardView
                mode={workspaceTab}
                project={project}
                task={task}
                runs={taskRuns}
                onSwitchToChat={() => setWorkspaceTab('chat')}
                onOpenTeamSettings={project ? () => setShowProjectTeam(true) : undefined}
                onNewProjectTask={project ? () => setShowNewProjTask(true) : undefined}
              />
            )}
          </>
        ) : (
          <div
            className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center"
            style={{ color: 'var(--text-muted)' }}
          >
            <Bot className="h-9 w-9 opacity-30" />
            <div className="text-sm font-medium" style={{ color: 'var(--text-primary)' }}>
              从左侧选择一个会话开始协作
            </div>
          </div>
        )}
      </div>

      {editingRun && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={() => setEditingRun(null)}
        >
          <div
            className="aio-modal w-[440px] max-w-[92vw] overflow-hidden rounded-2xl"
            style={{ backgroundColor: 'var(--bg-elevated)' }}
            onClick={(e) => e.stopPropagation()}
          >
            {/* Header */}
            <div
              className="flex items-center justify-between border-b px-5 py-3.5"
              style={{ borderColor: 'var(--border-subtle)' }}
            >
              <div className="flex items-center gap-2.5">
                <AgentAvatar agent={editingRun.agent} isDark={isDark} size="sm" />
                <div>
                  <div className="text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                    成员角色与职责
                  </div>
                  <div className="font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    {editingRun.agent}
                  </div>
                </div>
              </div>
              <button
                type="button"
                onClick={() => setEditingRun(null)}
                className="rounded-lg p-1.5 transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-secondary)' }}
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            {/* Body */}
            <div className="space-y-4 px-5 py-4 text-xs">
              <div>
                <div className="mb-1.5 text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                  常用角色预设
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {ROLE_PRESETS.map((p) => {
                    const active = draftRole === p.role
                    return (
                      <button
                        key={p.role}
                        type="button"
                        onClick={() => {
                          setDraftRole(p.role)
                          setDraftRoleDesc(p.desc)
                        }}
                        className="rounded-full border px-3 py-1 text-[12px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                        style={{
                          borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                          backgroundColor: active ? 'var(--accent-soft)' : 'var(--bg-canvas)',
                          color: active ? 'var(--accent)' : 'var(--text-secondary)',
                        }}
                      >
                        {p.role}
                      </button>
                    )
                  })}
                </div>
              </div>

              <div>
                <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                  角色名称
                </label>
                <input
                  type="text"
                  autoFocus
                  value={draftRole}
                  onChange={(e) => setDraftRole(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                      e.preventDefault()
                      void handleSaveRole()
                    }
                  }}
                  placeholder="如：产品 / 架构 / 后端开发 / QA（留空则显示模型名）"
                  className="w-full rounded-xl border px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  style={{
                    backgroundColor: 'var(--bg-canvas)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-primary)',
                  }}
                />
              </div>

              <div>
                <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                  职责说明
                </label>
                <textarea
                  rows={4}
                  value={draftRoleDesc}
                  onChange={(e) => setDraftRoleDesc(e.target.value)}
                  placeholder="描述该成员在项目里具体负责什么（如：负责需求拆解、方案评审与验收标准），群内所有成员可见"
                  className="w-full resize-none rounded-xl border px-3 py-2 text-[12.5px] leading-relaxed outline-none focus:border-[var(--accent)]"
                  style={{
                    backgroundColor: 'var(--bg-canvas)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-primary)',
                  }}
                />
              </div>

              {taskRuns.length > 1 && (
                <button
                  type="button"
                  onClick={() => setDraftIsLead((v) => !v)}
                  className="flex w-full items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 text-left transition-colors hover:bg-[var(--bg-hover)]"
                  style={{
                    backgroundColor: draftIsLead ? 'var(--accent-soft)' : 'var(--bg-canvas)',
                    borderColor: draftIsLead ? 'var(--accent)' : 'var(--border-subtle)',
                  }}
                >
                  <div className="min-w-0">
                    <div
                      className="flex items-center gap-1.5 text-[12.5px] font-medium"
                      style={{ color: draftIsLead ? 'var(--accent)' : 'var(--text-primary)' }}
                    >
                      <Star className={`h-3.5 w-3.5 ${draftIsLead ? 'fill-amber-500 text-amber-500' : ''}`} />
                      <span>设为本群主责</span>
                    </div>
                    <div className="mt-0.5 text-[11px]" style={{ color: 'var(--text-muted)' }}>
                      不 @ 时默认由该成员接单并统筹分工，同时承担自己的本职工作
                    </div>
                  </div>
                  <div
                    className="flex h-5 w-9 shrink-0 items-center rounded-full p-0.5 transition-colors"
                    style={{
                      backgroundColor: draftIsLead ? 'var(--accent)' : 'var(--border-strong)',
                      justifyContent: draftIsLead ? 'flex-end' : 'flex-start',
                    }}
                  >
                    <span className="h-4 w-4 rounded-full bg-white shadow-xs" />
                  </div>
                </button>
              )}
            </div>

            {/* Footer */}
            <div
              className="flex items-center justify-end gap-2 border-t px-5 py-3"
              style={{ borderColor: 'var(--border-subtle)' }}
            >
              <button
                type="button"
                onClick={() => setEditingRun(null)}
                className="rounded-lg px-3.5 py-1.5 text-[12.5px] transition-colors hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-secondary)' }}
              >
                取消
              </button>
              <button
                type="button"
                disabled={busyAction}
                onClick={() => void handleSaveRole()}
                className="aio-btn-primary inline-flex items-center gap-1.5 rounded-lg px-4 py-1.5 text-[12.5px] font-medium disabled:opacity-40"
              >
                <Check className="h-3.5 w-3.5" />
                <span>保存配置</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {showAddAgent && taskId && (
        <AddAgentToTaskModal
          taskId={taskId}
          taskTitle={context.title}
          onClose={() => setShowAddAgent(false)}
        />
      )}

      {handoffRun && (
        <HandoffModal
          sourceRun={handoffRun}
          siblingRuns={taskRuns.filter((r) => r.id !== handoffRun.id)}
          onClose={() => setHandoffRun(null)}
        />
      )}

      {adoptRun && taskId && (
        <AdoptModal
          taskId={taskId}
          taskTitle={context.title}
          runs={taskRuns}
          onClose={() => setAdoptRun(null)}
        />
      )}

      {showProjectTeam && project && (
        <ProjectTeamModal project={project} onClose={() => setShowProjectTeam(false)} />
      )}

      {showNewProjTask && project && (
        <CreateTaskModal defaultProjectId={project.id} onClose={() => setShowNewProjTask(false)} />
      )}
    </div>
  )
}
