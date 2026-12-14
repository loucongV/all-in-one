import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  ArrowLeft,
  ArrowRight,
  ArrowRightLeft,
  BookMarked,
  ClipboardList,
  FileText,
  GitBranch,
  Kanban,
  Loader2,
  Pin,
  Plus,
  Search,
  Send,
  ShieldCheck,
  Split,
  Trash2,
  Users,
} from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import type {
  MemoryItem,
  MemoryKind,
  MemoryScope,
  Project,
  ProjectStandardsResponse,
  Run,
  Task,
  TaskAssignment,
  TaskStage,
} from '../types'
import { formatRole, runLabel } from '../utils/format'
import { AgentBrandIcon } from './AgentAvatar'
import { Badge, Button, EmptyState, SelectField, TextArea, TextInput, type BadgeTone } from './ui'

const STAGE_COLUMNS: Array<{ id: TaskStage; label: string; match: TaskStage[]; dotClass: string }> = [
  { id: 'plan', label: '规划中', match: ['plan'], dotClass: 'bg-indigo-500' },
  { id: 'build', label: '进行中', match: ['build'], dotClass: 'bg-sky-500' },
  { id: 'review', label: '待评审与验收', match: ['review', 'approval'], dotClass: 'bg-amber-500' },
  { id: 'done', label: '已完成', match: ['done'], dotClass: 'bg-emerald-500' },
]

const SCOPE_LABELS: Record<MemoryScope, string> = {
  global: '全局规范',
  project: '项目记忆',
  task: '会话记忆',
  member: '角色记忆',
}

const KIND_LABELS: Record<MemoryKind, string> = {
  decision: '已拍板决策',
  architecture: '架构约定',
  rule: '规范约束',
  fact: '业务事实',
  summary: '阶段摘要',
}

const ASSIGN_STATUS: Record<TaskAssignment['status'], { label: string; tone: BadgeTone }> = {
  claimed: { label: '已认领', tone: 'neutral' },
  in_progress: { label: '进行中', tone: 'accent' },
  in_review: { label: '评审中', tone: 'warning' },
  done: { label: '已完成', tone: 'success' },
}

export function ProjectBoardView({
  mode,
  project,
  task,
  runs,
  onSwitchToChat,
  onOpenTeamSettings,
  onNewProjectTask,
}: {
  mode: 'kanban' | 'memory' | 'collab'
  project?: Project
  task?: Task
  runs: Run[]
  onSwitchToChat: () => void
  onOpenTeamSettings?: () => void
  onNewProjectTask?: () => void
}) {
  const client = useAppStore((s) => s.client)
  const tasks = useAppStore((s) => s.tasks)
  const allRuns = useAppStore((s) => s.runs)
  const selectContext = useAppStore((s) => s.selectContext)
  const setTaskViewMode = useAppStore((s) => s.setTaskViewMode)
  const refreshAll = useAppStore((s) => s.refreshAll)

  // --- Memory & Standards state ---
  const [memories, setMemories] = useState<MemoryItem[]>([])
  const [standardsInfo, setStandardsInfo] = useState<ProjectStandardsResponse | null>(null)
  const [loadingStandards, setLoadingStandards] = useState(false)
  const [memScope, setMemScope] = useState<'' | MemoryScope>('')
  const [memQuery, setMemQuery] = useState('')
  const [loadingMem, setLoadingMem] = useState(false)
  const [memTitle, setMemTitle] = useState('')
  const [memContent, setMemContent] = useState('')
  const [memNewScope, setMemNewScope] = useState<MemoryScope>(project ? 'project' : 'global')
  const [memNewKind, setMemNewKind] = useState<MemoryKind>('decision')
  const [memNewRole, setMemNewRole] = useState('')
  const [memNewPinned, setMemNewPinned] = useState(true)
  const [savingMem, setSavingMem] = useState(false)

  // --- Collab / Assignment state ---
  const [assignments, setAssignments] = useState<TaskAssignment[]>([])
  const [loadingAsg, setLoadingAsg] = useState(false)
  const [asgTitle, setAsgTitle] = useState('')
  const [asgScope, setAsgScope] = useState('')
  const [asgOwner, setAsgOwner] = useState(runs[0]?.id ?? '')
  const [handoffFrom, setHandoffFrom] = useState(runs[0]?.id ?? '')
  const [handoffTo, setHandoffTo] = useState(runs[1]?.id ?? runs[0]?.id ?? '')
  const [handoffSummary, setHandoffSummary] = useState('')
  const [handoffNext, setHandoffNext] = useState('')
  const [handoffReadOnly, setHandoffReadOnly] = useState(false)

  const [busyId, setBusyId] = useState('')
  const [notice, setNotice] = useState('')

  useEffect(() => {
    if (runs.length && !runs.some((r) => r.id === asgOwner)) setAsgOwner(runs[0].id)
    if (runs.length && !runs.some((r) => r.id === handoffFrom)) setHandoffFrom(runs[0].id)
    if (runs.length && !runs.some((r) => r.id === handoffTo)) setHandoffTo(runs[1]?.id ?? runs[0].id)
  }, [runs, asgOwner, handoffFrom, handoffTo])

  const loadMemories = useCallback(async () => {
    if (!client) return
    setLoadingMem(true)
    try {
      const list = await client.listMemories({
        scope: memScope || undefined,
        q: memQuery.trim() || undefined,
      })
      // Keep items relevant to global or this project/task when viewing all
      const filtered = list.filter((it) => {
        if (it.scope === 'global') return true
        if (it.scope === 'project') return !project || it.project_id === project.id
        if (it.scope === 'task') return !task || it.task_id === task.id
        if (it.scope === 'member') return !project || !it.project_id || it.project_id === project.id
        return true
      })
      setMemories(filtered)
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setLoadingMem(false)
    }
  }, [client, memScope, memQuery, project, task])

  const loadAssignments = useCallback(async () => {
    if (!client || !task) return
    setLoadingAsg(true)
    try {
      setAssignments(await client.listAssignments(task.id))
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setLoadingAsg(false)
    }
  }, [client, task])

  const loadStandards = useCallback(async () => {
    if (!client || !project) {
      setStandardsInfo(null)
      return
    }
    setLoadingStandards(true)
    try {
      setStandardsInfo(await client.getProjectStandards(project.id))
    } catch {
      setStandardsInfo(null)
    } finally {
      setLoadingStandards(false)
    }
  }, [client, project])

  useEffect(() => {
    if (mode === 'memory') {
      void loadMemories()
      void loadStandards()
    }
    if (mode === 'collab') void loadAssignments()
  }, [mode, loadMemories, loadStandards, loadAssignments])

  const projectTasks = useMemo(() => {
    if (!project) return tasks.filter((t) => !t.free_chat)
    return tasks.filter((t) => t.project_id === project.id && !t.free_chat)
  }, [tasks, project])

  const runsByTask = useMemo(() => {
    const map = new Map<string, Run[]>()
    for (const r of allRuns) {
      const list = map.get(r.task_id)
      if (list) list.push(r)
      else map.set(r.task_id, [r])
    }
    return map
  }, [allRuns])

  const moveStage = async (t: Task, stage: TaskStage) => {
    if (!client) return
    setBusyId(t.id)
    setNotice('')
    try {
      await client.setTaskStage(t.id, stage)
      await refreshAll()
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusyId('')
    }
  }

  const quickReview = async (t: Task) => {
    if (!client) return
    setBusyId('rev-' + t.id)
    setNotice('')
    try {
      await client.triggerCrossReview(t.id, { mode: 'review' })
      await refreshAll()
      setTaskViewMode(t.id, 'room')
      selectContext('task:' + t.id, 'agent')
      onSwitchToChat()
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusyId('')
    }
  }

  const handleCreateMemory = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || savingMem || (!memTitle.trim() && !memContent.trim())) return
    setSavingMem(true)
    setNotice('')
    try {
      await client.saveMemory({
        scope: memNewScope,
        kind: memNewKind,
        title: memTitle.trim(),
        content: memContent.trim(),
        project_id: memNewScope === 'project' || memNewScope === 'task' || memNewScope === 'member' ? project?.id : undefined,
        task_id: memNewScope === 'task' ? task?.id : undefined,
        role: memNewScope === 'member' ? memNewRole.trim() || 'backend' : undefined,
        pinned: memNewPinned,
      })
      setMemTitle('')
      setMemContent('')
      await loadMemories()
      setNotice('已保存记忆，将在下次对话按需精简注入团队成员')
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setSavingMem(false)
    }
  }

  const handleClaim = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || !task || !asgTitle.trim() || !asgOwner) return
    setBusyId('claim')
    setNotice('')
    try {
      await client.claimAssignment(task.id, {
        title: asgTitle.trim(),
        scope: asgScope.trim(),
        owner_run_id: asgOwner,
      })
      setAsgTitle('')
      setAsgScope('')
      await loadAssignments()
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusyId('')
    }
  }

  const handleHandoff = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || !task || !handoffTo) return
    setBusyId('handoff')
    setNotice('')
    try {
      await client.sendHandoffCard(task.id, {
        from_run_id: handoffFrom || undefined,
        to_run_id: handoffTo,
        summary: handoffSummary.trim(),
        next_step: handoffNext.trim(),
        read_only: handoffReadOnly,
      })
      setHandoffSummary('')
      setHandoffNext('')
      onSwitchToChat()
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusyId('')
    }
  }

  const handleIsolate = async (run: Run) => {
    if (!client || !task) return
    setBusyId('iso-' + run.id)
    setNotice('')
    try {
      const updated = await client.isolateRunWorktree(task.id, run.id)
      await refreshAll()
      setNotice(`已为 ${runLabel(updated)} 分配独立分支：${updated.branch}`)
    } catch (ex) {
      setNotice(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusyId('')
    }
  }

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden" style={{ backgroundColor: 'var(--bg-canvas)' }}>
      {notice && (
        <div
          className="flex shrink-0 items-center justify-between gap-2 border-b px-4 py-2 text-xs"
          style={{
            backgroundColor: 'var(--accent-soft)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--accent)',
          }}
        >
          <span>{notice}</span>
          <button type="button" className="underline" onClick={() => setNotice('')}>
            知道了
          </button>
        </div>
      )}

      {mode === 'kanban' && (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-4">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div>
              <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                <Kanban className="h-4 w-4 text-[var(--accent)]" />
                <span>{project ? `${project.name} · 项目态势看板` : '全部项目态势看板'}</span>
              </div>
              <p className="mt-0.5 text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                非阻塞观察与交付面板：随时巡检成员进度、一键拉交叉评审或调整阶段，永不拦截日常对话。
              </p>
            </div>
            <div className="flex items-center gap-2">
              {project && onOpenTeamSettings && (
                <button
                  type="button"
                  onClick={onOpenTeamSettings}
                  className="inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-[12px] font-medium hover:bg-[var(--bg-hover)]"
                  style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                >
                  <Users className="h-3.5 w-3.5" />
                  固定团队 ({project.team?.length ?? 0})
                </button>
              )}
              <button
                type="button"
                onClick={() => useAppStore.getState().openBoard('items')}
                className="inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-[12px] font-medium hover:bg-[var(--bg-hover)]"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
              >
                <ClipboardList className="h-3.5 w-3.5" />
                验收与工作项
              </button>
              {onNewProjectTask && (
                <button
                  type="button"
                  onClick={onNewProjectTask}
                  className="aio-btn-primary inline-flex items-center gap-1 rounded-lg px-3 py-1.5 text-[12px] font-medium"
                >
                  <Plus className="h-3.5 w-3.5" />
                  新建任务
                </button>
              )}
            </div>
          </div>

          <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 overflow-y-auto md:grid-cols-2 xl:grid-cols-4">
            {STAGE_COLUMNS.map((col, colIdx) => {
              const colTasks = projectTasks.filter((t) => {
                const st: TaskStage = t.stage || 'build'
                return col.match.includes(st)
              })
              return (
                <div
                  key={col.id}
                  className="flex min-h-[200px] flex-col rounded-xl border p-2.5"
                  style={{
                    backgroundColor: 'var(--bg-surface, var(--bg-panel))',
                    borderColor: 'var(--border-subtle)',
                  }}
                >
                  <div className="mb-2.5 flex items-center justify-between px-1">
                    <div className="flex items-center gap-1.5 text-[12px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                      <span className={`h-2 w-2 rounded-full ${col.dotClass}`} />
                      <span>{col.label}</span>
                    </div>
                    <span className="rounded-full px-1.5 py-0.5 font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                      {colTasks.length}
                    </span>
                  </div>

                  <div className="flex-1 space-y-2 overflow-y-auto">
                    {colTasks.length === 0 ? (
                      <div className="py-8 text-center text-[11px]" style={{ color: 'var(--text-muted)' }}>
                        暂无任务
                      </div>
                    ) : (
                      colTasks.map((t) => {
                        const tRuns = runsByTask.get(t.id) ?? []
                        const activeCount = tRuns.filter((r) => r.status === 'running' || r.status === 'starting').length
                        const isCurrent = task?.id === t.id
                        return (
                          <div
                            key={t.id}
                            className="space-y-2 rounded-xl border p-2.5 transition-colors"
                            style={{
                              backgroundColor: 'var(--bg-canvas)',
                              borderColor: isCurrent ? 'var(--accent)' : 'var(--border-subtle)',
                            }}
                          >
                            <div className="flex items-start justify-between gap-2">
                              <button
                                type="button"
                                onClick={() => {
                                  setTaskViewMode(t.id, 'room')
                                  selectContext('task:' + t.id, 'agent')
                                  onSwitchToChat()
                                }}
                                className="min-w-0 flex-1 text-left text-[12.5px] font-medium hover:text-[var(--accent)]"
                                style={{ color: 'var(--text-primary)' }}
                              >
                                {t.title}
                              </button>
                              {activeCount > 0 && (
                                <span className="shrink-0 rounded-full bg-emerald-500/15 px-1.5 py-0.5 text-[10px] font-medium text-emerald-600 dark:text-emerald-400">
                                  {activeCount} 工作中
                                </span>
                              )}
                            </div>

                            {t.branch && (
                              <div className="flex items-center gap-1 truncate font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                                <GitBranch className="h-3 w-3 shrink-0" />
                                <span className="truncate">{t.branch}</span>
                              </div>
                            )}

                            <div className="flex flex-wrap items-center justify-between gap-1.5 pt-1">
                              <div className="flex items-center gap-1">
                                {tRuns.slice(0, 4).map((r) => (
                                  <span
                                    key={r.id}
                                    title={`${runLabel(r)} (${r.perm_mode || 'default'})`}
                                    className="inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10px]"
                                    style={{
                                      borderColor: 'var(--border-subtle)',
                                      color: 'var(--text-secondary)',
                                    }}
                                  >
                                    <AgentBrandIcon agent={r.agent} className="h-3 w-3" />
                                    <span>{formatRole(r.role) || r.agent}</span>
                                  </span>
                                ))}
                              </div>

                              <div className="flex items-center gap-0.5">
                                {colIdx > 0 && (
                                  <button
                                    type="button"
                                    disabled={busyId === t.id}
                                    title={`移到「${STAGE_COLUMNS[colIdx - 1].label}」`}
                                    onClick={() => void moveStage(t, STAGE_COLUMNS[colIdx - 1].id)}
                                    className="rounded p-1 hover:bg-[var(--bg-hover)]"
                                    style={{ color: 'var(--text-muted)' }}
                                  >
                                    <ArrowLeft className="h-3 w-3" />
                                  </button>
                                )}
                                {col.id !== 'done' && (
                                  <button
                                    type="button"
                                    disabled={busyId === 'rev-' + t.id}
                                    title="基于真实 Diff 一键拉交叉评审"
                                    onClick={() => void quickReview(t)}
                                    className="rounded px-1.5 py-0.5 text-[10.5px] font-medium hover:bg-[var(--bg-hover)]"
                                    style={{ color: 'var(--accent)' }}
                                  >
                                    {busyId === 'rev-' + t.id ? '评审中…' : '评审'}
                                  </button>
                                )}
                                {colIdx < STAGE_COLUMNS.length - 1 && (
                                  <button
                                    type="button"
                                    disabled={busyId === t.id}
                                    title={`推进到「${STAGE_COLUMNS[colIdx + 1].label}」`}
                                    onClick={() => void moveStage(t, STAGE_COLUMNS[colIdx + 1].id)}
                                    className="rounded p-1 hover:bg-[var(--bg-hover)]"
                                    style={{ color: 'var(--text-muted)' }}
                                  >
                                    <ArrowRight className="h-3 w-3" />
                                  </button>
                                )}
                              </div>
                            </div>
                          </div>
                        )
                      })
                    )}
                  </div>
                </div>
              )
            })}
          </div>
        </div>
      )}

      {mode === 'memory' && (
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                <BookMarked className="h-4 w-4 text-[var(--accent)]" />
                <span>四层共享记忆（全局 / 项目 / 会话 / 角色）</span>
              </div>
              <p className="mt-0.5 text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                只沉淀已确认决策、架构约定与核心规则；按需精简注入并自动去重，不灌全量闲聊、不浪费 Token。
              </p>
            </div>
            <div className="flex items-center gap-1.5">
              <div
                className="flex items-center gap-1.5 rounded-lg border px-2 py-1"
                style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
              >
                <Search className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                <input
                  value={memQuery}
                  onChange={(e) => setMemQuery(e.target.value)}
                  placeholder="搜索记忆…"
                  className="w-32 bg-transparent text-[12px] outline-none"
                  style={{ color: 'var(--text-primary)' }}
                />
              </div>
            </div>
          </div>

          {project && (
            <div
              className="space-y-2 rounded-xl border p-3"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[12px] font-semibold text-[var(--text-primary)]">
                  <FileText className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
                  <span>项目仓库规范（自动同步注入）</span>
                  <Badge tone={standardsInfo && standardsInfo.sources.length > 0 ? 'success' : 'neutral'}>
                    {loadingStandards ? '扫描中…' : `${standardsInfo?.sources.length ?? 0} 份生效`}
                  </Badge>
                </div>
                {onOpenTeamSettings && (
                  <Button variant="secondary" size="xs" onClick={onOpenTeamSettings}>
                    编辑项目规范
                  </Button>
                )}
              </div>
              {standardsInfo && standardsInfo.sources.length > 0 ? (
                <div className="flex flex-wrap gap-1.5">
                  {standardsInfo.sources.map((src) => (
                    <Badge key={src.rel_path} tone={src.source === 'custom' ? 'accent' : 'neutral'} title={src.abs_path}>
                      <span className="font-mono">{src.rel_path}</span>
                    </Badge>
                  ))}
                </div>
              ) : (
                <div className="text-[11px] text-[var(--text-muted)]">
                  暂未发现 <code className="font-mono">AGENTS.md</code> / <code className="font-mono">docs/UI-SYSTEM.md</code> 等仓库规范文件，可点击右侧补充。
                </div>
              )}
              {standardsInfo?.standards_note && (
                <div className="rounded-lg bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[11.5px] text-[var(--text-secondary)]">
                  {standardsInfo.standards_note}
                </div>
              )}
            </div>
          )}

          <form
            onSubmit={(e) => void handleCreateMemory(e)}
            className="space-y-2 rounded-xl border p-3"
            style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
          >
            <div className="flex flex-wrap items-center gap-2">
              <div className="w-[155px]">
                <SelectField
                  label="记忆层级"
                  compact
                  value={memNewScope}
                  onChange={(v) => setMemNewScope(v as MemoryScope)}
                  className="w-full max-w-none"
                  options={[
                    ...(project ? [{ value: 'project', label: `项目记忆（${project.name}）` }] : []),
                    ...(task ? [{ value: 'task', label: '会话记忆（当前话题）' }] : []),
                    { value: 'global', label: '全局规范（所有项目）' },
                    { value: 'member', label: '角色记忆（按角色）' },
                  ]}
                />
              </div>

              <div className="w-[120px]">
                <SelectField
                  label="记忆类型"
                  compact
                  value={memNewKind}
                  onChange={(v) => setMemNewKind(v as MemoryKind)}
                  className="w-full max-w-none"
                  options={Object.entries(KIND_LABELS).map(([k, label]) => ({ value: k, label }))}
                />
              </div>

              {memNewScope === 'member' && (
                <TextInput
                  compact
                  value={memNewRole}
                  onChange={(e) => setMemNewRole(e.target.value)}
                  placeholder="角色名（如 qa / backend）"
                  className="w-36"
                />
              )}

              <TextInput
                compact
                value={memTitle}
                onChange={(e) => setMemTitle(e.target.value)}
                placeholder="标题（例如：消息默认单人直达）"
                className="min-w-[180px] flex-1"
              />

              <label className="inline-flex cursor-pointer items-center gap-1 text-[11.5px]" style={{ color: 'var(--text-secondary)' }}>
                <input type="checkbox" checked={memNewPinned} onChange={(e) => setMemNewPinned(e.target.checked)} />
                置顶注入
              </label>
            </div>
            <div className="flex gap-2">
              <TextArea
                rows={2}
                compact
                value={memContent}
                onChange={(e) => setMemContent(e.target.value)}
                placeholder="填写精简结论、架构约定或必须遵守的规则…"
                className="min-w-0 flex-1 resize-none"
              />
              <Button
                type="submit"
                variant="primary"
                loading={savingMem}
                disabled={!memTitle.trim() && !memContent.trim()}
                className="self-end"
              >
                {savingMem ? '保存中…' : '沉淀记忆'}
              </Button>
            </div>
          </form>

          <div className="flex flex-wrap items-center gap-1.5">
            {([['', '全部'], ['project', '项目记忆'], ['task', '会话记忆'], ['member', '角色记忆'], ['global', '全局规范']] as const).map(
              ([id, label]) => (
                <button
                  key={id || 'all'}
                  type="button"
                  onClick={() => setMemScope(id)}
                  className="rounded-full border px-2.5 py-1 text-[11.5px] font-medium transition-colors"
                  style={{
                    borderColor: memScope === id ? 'var(--accent)' : 'var(--border-subtle)',
                    backgroundColor: memScope === id ? 'var(--accent-soft)' : 'transparent',
                    color: memScope === id ? 'var(--accent)' : 'var(--text-secondary)',
                  }}
                >
                  {label}
                </button>
              ),
            )}
          </div>

          {loadingMem ? (
            <div className="flex items-center gap-2 py-8 text-[var(--text-muted)]">
              <Loader2 className="h-4 w-4 animate-spin" />
              加载记忆中…
            </div>
          ) : memories.length === 0 ? (
            <EmptyState className="py-10">
              暂无匹配的共享记忆，在上方沉淀第一条项目决策或规范吧
            </EmptyState>
          ) : (
            <div className="space-y-2">
              {memories.map((item) => (
                <div
                  key={item.id}
                  className="flex items-start justify-between gap-3 rounded-xl border p-3"
                  style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span
                        className="rounded-full px-2 py-0.5 text-[10.5px] font-medium"
                        style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
                      >
                        {SCOPE_LABELS[item.scope]}
                        {item.role ? ` · ${item.role}` : ''}
                      </span>
                      <span
                        className="rounded-full border px-2 py-0.5 text-[10.5px]"
                        style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-muted)' }}
                      >
                        {KIND_LABELS[item.kind] ?? item.kind}
                      </span>
                      <span className="text-[12.5px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                        {item.title}
                      </span>
                    </div>
                    {item.content && (
                      <p className="whitespace-pre-wrap text-[12px] leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
                        {item.content}
                      </p>
                    )}
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      title={item.pinned ? '取消置顶' : '置顶优先注入'}
                      onClick={async () => {
                        if (!client) return
                        await client.saveMemory({ ...item, pinned: !item.pinned })
                        await loadMemories()
                      }}
                      className="rounded-md p-1.5 hover:bg-[var(--bg-hover)]"
                      style={{ color: item.pinned ? 'var(--accent)' : 'var(--text-muted)' }}
                    >
                      <Pin className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      title="删除记忆"
                      onClick={async () => {
                        if (!client) return
                        await client.deleteMemory(item.id)
                        await loadMemories()
                      }}
                      className="rounded-md p-1.5 text-rose-500 hover:bg-rose-500/10"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {mode === 'collab' && task && (
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4 text-xs">
          {/* Section 1: Atomic Subtask Claiming & Parallel Worktrees */}
          <section className="space-y-2.5">
            <div>
              <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                <ShieldCheck className="h-4 w-4 text-[var(--accent)]" />
                <span>分工认领与防冲突（Worktree 并行隔离）</span>
              </div>
              <p className="mt-0.5 text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                同一范围同一时间只允许一位成员认领；需要并行写代码时，可为任意成员一键分配独立 Git Worktree 分支。
              </p>
            </div>

            <form
              onSubmit={(e) => void handleClaim(e)}
              className="flex flex-wrap items-center gap-2 rounded-xl border p-3"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
            >
              <TextInput
                compact
                value={asgTitle}
                onChange={(e) => setAsgTitle(e.target.value)}
                placeholder="分工任务（例如：重构侧边栏项目树）"
                className="min-w-[180px] flex-1"
              />
              <TextInput
                compact
                value={asgScope}
                onChange={(e) => setAsgScope(e.target.value)}
                placeholder="模块/路径范围（防重校验）"
                className="w-44"
              />
              <div className="w-[150px]">
                <SelectField
                  label="负责成员"
                  compact
                  value={asgOwner}
                  onChange={setAsgOwner}
                  className="w-full max-w-none"
                  options={runs.map((r) => ({ value: r.id, label: runLabel(r) }))}
                />
              </div>
              <Button
                type="submit"
                variant="primary"
                size="sm"
                loading={busyId === 'claim'}
                disabled={!asgTitle.trim() || !asgOwner}
              >
                原子认领
              </Button>
            </form>

            {loadingAsg ? (
              <div className="py-4 text-[var(--text-muted)]">加载分工中…</div>
            ) : assignments.length === 0 ? (
              <EmptyState className="py-5">暂无显式分工认领记录</EmptyState>
            ) : (
              <div className="space-y-1.5">
                {assignments.map((a) => {
                  const meta = ASSIGN_STATUS[a.status]
                  return (
                    <div
                      key={a.id}
                      className="flex flex-wrap items-center justify-between gap-2 rounded-xl border px-3 py-2"
                      style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className="font-medium" style={{ color: 'var(--text-primary)' }}>
                            {a.title}
                          </span>
                          <Badge tone={meta.tone}>{meta.label}</Badge>
                          {a.scope && (
                            <span className="rounded bg-[var(--bg-canvas)] px-1.5 py-0.5 font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                              {a.scope}
                            </span>
                          )}
                          <span className="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                            · {a.owner_label}
                          </span>
                        </div>
                        {a.branch && (
                          <div className="mt-0.5 flex items-center gap-1 font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                            <GitBranch className="h-3 w-3" />
                            {a.branch}
                          </div>
                        )}
                      </div>
                      <div className="flex items-center gap-1.5">
                        <div className="w-[96px]">
                          <SelectField
                            label="分工状态"
                            compact
                            value={a.status}
                            className="w-full max-w-none"
                            onChange={async (val) => {
                              if (!client) return
                              await client.updateAssignment(task.id, a.id, {
                                status: val as TaskAssignment['status'],
                              })
                              await loadAssignments()
                            }}
                            options={Object.entries(ASSIGN_STATUS).map(([k, v]) => ({ value: k, label: v.label }))}
                          />
                        </div>
                        <Button
                          variant="ghost"
                          size="xs"
                          aria-label="删除分工"
                          title="删除分工"
                          onClick={async () => {
                            if (!client) return
                            await client.deleteAssignment(task.id, a.id)
                            await loadAssignments()
                          }}
                          className="text-rose-500 hover:bg-rose-500/10"
                          icon={<Trash2 className="h-3.5 w-3.5" />}
                        />
                      </div>
                    </div>
                  )
                })}
              </div>
            )}

            {/* Per-member worktree isolation strip */}
            {project?.is_git_repo && runs.length > 0 && (
              <div className="space-y-1.5 pt-1">
                <div className="text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                  成员工作空间隔离状态
                </div>
                <div className="grid gap-2 sm:grid-cols-2">
                  {runs.map((r) => (
                    <div
                      key={r.id}
                      className="flex items-center justify-between gap-2 rounded-xl border px-3 py-2"
                      style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5 font-medium" style={{ color: 'var(--text-primary)' }}>
                          <AgentBrandIcon agent={r.agent} className="h-3.5 w-3.5 shrink-0" />
                          <span className="truncate">{runLabel(r)}</span>
                        </div>
                        <div className="truncate font-mono text-[10.5px]" style={{ color: 'var(--text-muted)' }}>
                          {r.branch || '直连目录'}
                        </div>
                      </div>
                      <button
                        type="button"
                        disabled={busyId === 'iso-' + r.id}
                        onClick={() => void handleIsolate(r)}
                        className="inline-flex shrink-0 items-center gap-1 rounded-lg border px-2 py-1 text-[11px] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                        style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                        title="为该成员分配全新独立 Git Worktree，避免并行写代码互相覆盖"
                      >
                        <Split className="h-3 w-3" />
                        {busyId === 'iso-' + r.id ? '创建中…' : '独立 Worktree'}
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </section>

          {/* Section 2: Lightweight Handoff Card */}
          <section className="space-y-2.5 border-t pt-4" style={{ borderColor: 'var(--border-subtle)' }}>
            <div>
              <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
                <ArrowRightLeft className="h-4 w-4 text-[var(--accent)]" />
                <span>发送轻量交接卡（自动附带真实 Diff，省 Token）</span>
              </div>
              <p className="mt-0.5 text-[11.5px]" style={{ color: 'var(--text-muted)' }}>
                只传递目标、已完成摘要和真实 Git 变更清单，不把整段历史闲聊灌给接棒成员。
              </p>
            </div>

            <form
              onSubmit={(e) => void handleHandoff(e)}
              className="space-y-2.5 rounded-xl border p-3"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
            >
              <div className="flex flex-wrap items-center gap-2">
                <span style={{ color: 'var(--text-muted)' }}>交出方</span>
                <div className="w-[140px]">
                  <SelectField
                    label="交出方"
                    compact
                    value={handoffFrom}
                    onChange={setHandoffFrom}
                    className="w-full max-w-none"
                    options={runs.map((r) => ({ value: r.id, label: runLabel(r) }))}
                  />
                </div>
                <ArrowRight className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                <span style={{ color: 'var(--text-muted)' }}>接棒方</span>
                <div className="w-[140px]">
                  <SelectField
                    label="接棒方"
                    compact
                    value={handoffTo}
                    onChange={setHandoffTo}
                    className="w-full max-w-none"
                    options={runs.map((r) => ({ value: r.id, label: runLabel(r) }))}
                  />
                </div>
                <label className="ml-auto inline-flex cursor-pointer items-center gap-1 text-[11.5px]" style={{ color: 'var(--text-secondary)' }}>
                  <input type="checkbox" checked={handoffReadOnly} onChange={(e) => setHandoffReadOnly(e.target.checked)} />
                  接棒仅只读评审
                </label>
              </div>
              <TextInput
                compact
                value={handoffSummary}
                onChange={(e) => setHandoffSummary(e.target.value)}
                placeholder="已完成摘要（例如：后端四层记忆接口与单元测试已完成）"
              />
              <div className="flex gap-2">
                <TextInput
                  compact
                  value={handoffNext}
                  onChange={(e) => setHandoffNext(e.target.value)}
                  placeholder="交给接棒方的下一步目标（例如：请审查接口契约并接通前端界面）"
                  className="min-w-0 flex-1"
                />
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  loading={busyId === 'handoff'}
                  disabled={!handoffTo}
                  icon={<Send className="h-3.5 w-3.5" />}
                >
                  发送交接卡
                </Button>
              </div>
            </form>
          </section>
        </div>
      )}
    </div>
  )
}
